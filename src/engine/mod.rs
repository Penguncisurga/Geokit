pub mod gdal;
pub mod preflight;

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use serde::Serialize;
use serde_json::{json, Value};
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tempfile::Builder;

static OVERWRITE_ENABLED: AtomicBool = AtomicBool::new(false);
static VERBOSE_ENABLED: AtomicBool = AtomicBool::new(false);
static QUIET_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_overwrite(enabled: bool) {
    OVERWRITE_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn overwrite_enabled() -> bool {
    OVERWRITE_ENABLED.load(Ordering::Relaxed)
        || env::var("GEOKIT_OVERWRITE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
}

pub fn set_verbose(enabled: bool) {
    VERBOSE_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn verbose_enabled() -> bool {
    VERBOSE_ENABLED.load(Ordering::Relaxed)
        || env::var("GEOKIT_VERBOSE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
}

pub fn set_quiet(enabled: bool) {
    QUIET_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn quiet_enabled() -> bool {
    QUIET_ENABLED.load(Ordering::Relaxed)
        || env::var("GEOKIT_QUIET")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
}

/// Whether a payload's `layer` must be confined to `GEOKIT_WORKSPACE_ROOT` (audit R2). For
/// `map_style` it is a layer name matched inside the .aprx, never opened as a file, so a group
/// name such as `Grup\Layer` must not be refused. Other payloads (`map_add_layer` sends an
/// absolute dataset path) are confined whenever the value is an explicit path.
fn payload_layer_is_path(action: Option<&str>, layer: &str) -> bool {
    action != Some("map_style") && crate::gis::is_explicit_path_arg(layer)
}

fn enrich_payload<T: Serialize>(payload: &T) -> Result<Value> {
    let mut val = serde_json::to_value(payload)?;
    if let Some(obj) = val.as_object_mut() {
        obj.entry("overwrite")
            .or_insert_with(|| Value::Bool(overwrite_enabled()));
        // Enforce GEOKIT_WORKSPACE_ROOT confinement at the engine layer too (audit S2)
        if env::var("GEOKIT_WORKSPACE_ROOT")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
        {
            const PAYLOAD_PATH_KEYS: &[&str] = &[
                "input",
                "out",
                "out_dir",
                "aoi",
                "sea",
                "overlay",
                "mask",
                "dem",
                "zones",
                "table",
                "extent",
                "near_layer",
                "points",
                "raster",
                "reference",
                "inventory",
                "score",
                "band_a",
                "band_b",
                "gcp",
                "multiband",
                "polygon_out",
                "pour_point",
                "inset_layer",
                "inset_petunjuk",
                "lyr",
                "lyrx",
                "lyr_file",
                "template",
                "mxd",
                "aprx",
            ];
            for k in PAYLOAD_PATH_KEYS {
                if let Some(p) = obj.get(*k).and_then(|v| v.as_str()) {
                    if !p.trim().is_empty() {
                        crate::gis::validate_within_workspace_root(Path::new(p))?;
                    }
                }
            }
            let action = obj.get("action").and_then(|v| v.as_str());
            if let Some(layer_val) = obj.get("layer").and_then(|v| v.as_str()) {
                if payload_layer_is_path(action, layer_val) {
                    crate::gis::validate_within_workspace_root(Path::new(layer_val.trim()))?;
                }
            }
            for multi_key in ["inputs", "rasters"] {
                if let Some(v) = obj.get(multi_key) {
                    if let Some(arr) = v.as_array() {
                        for item in arr {
                            if let Some(p) = item.as_str() {
                                if !p.trim().is_empty() {
                                    crate::gis::validate_within_workspace_root(Path::new(p))?;
                                }
                            }
                        }
                    } else if let Some(csv) = v.as_str() {
                        for tok in crate::gis::csv_path_tokens(csv) {
                            crate::gis::validate_within_workspace_root(Path::new(tok))?;
                        }
                    }
                }
            }
            if let Some(arr) = obj.get("weighted_inputs").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(pair) = item.as_array() {
                        if let Some(p) = pair.first().and_then(|v| v.as_str()) {
                            if !p.trim().is_empty() {
                                crate::gis::validate_within_workspace_root(Path::new(p))?;
                            }
                        }
                    } else if let Some(s) = item.as_str() {
                        for tok in crate::gis::csv_path_tokens(s) {
                            crate::gis::validate_within_workspace_root(Path::new(tok))?;
                        }
                    }
                }
            }
            if let Some(arr) = obj.get("args").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if crate::gis::is_path_like_arg(s) {
                            crate::gis::validate_within_workspace_root(Path::new(s.trim()))?;
                        }
                    }
                }
            }
        }
    }
    Ok(val)
}

pub const DEFAULT_ARCMAP_DAEMON_PORT: u16 = 9878;
pub const DEFAULT_ARCPY_DAEMON_PORT: u16 = 9879;

pub fn arcmap_daemon_port() -> u16 {
    env::var("GEOKIT_ARCMAP_DAEMON_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_ARCMAP_DAEMON_PORT)
}

pub fn arcpy_daemon_port() -> u16 {
    env::var("GEOKIT_ARCPY_DAEMON_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_ARCPY_DAEMON_PORT)
}

fn daemon_disabled() -> bool {
    env::var("GEOKIT_NO_DAEMON")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

pub fn geokit_home_dir() -> Option<PathBuf> {
    env::var("USERPROFILE")
        .or_else(|_| env::var("HOME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|h| PathBuf::from(h).join(".geokit"))
}

/// 64 lowercase hex chars from the OS CSPRNG (audit S3/S11; replaces the old SipHash mix).
fn generate_hex_token_64() -> Option<String> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).ok()?;
    Some(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn read_token(tok_path: &Path) -> Option<String> {
    let t = std::fs::read_to_string(tok_path).ok()?;
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Windows: grant the current user, then drop inherited ACEs (Unix uses mode 0600).
/// Inheritance is only removed after the grant succeeded, and the default ACL is
/// restored if the file still ends up unreadable, so the owner is never locked out.
#[cfg(windows)]
fn restrict_to_current_user(path: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(user) = env::var("USERNAME") else {
        return;
    };
    let principal = match env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!(r"{domain}\{user}"),
        _ => user,
    };
    let system_root = env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let icacls = Path::new(&system_root).join("System32").join("icacls.exe");
    let run = |args: &[&str]| {
        Command::new(&icacls)
            .arg(path)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    if run(&["/grant:r", &format!("{principal}:F")]) {
        run(&["/inheritance:r"]);
    }
    if std::fs::read(path).is_err() {
        run(&["/reset"]);
    }
}

#[cfg(not(windows))]
fn restrict_to_current_user(_path: &Path) {}

/// Reads `tok_path`, or creates it atomically with a fresh token. An existing token
/// (written by an ArcMap/Pro server or another CLI process) is never overwritten.
fn get_or_create_token_at(tok_path: &Path) -> Option<String> {
    if let Some(t) = read_token(tok_path) {
        return Some(t);
    }
    // A 0-byte file left by a writer that died between create and write would lock
    // everyone out; once it is clearly stale, remove it and start over.
    if let Ok(meta) = std::fs::metadata(tok_path) {
        let stale = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(10));
        if meta.len() == 0 && stale {
            let _ = std::fs::remove_file(tok_path);
        }
    }
    std::fs::create_dir_all(tok_path.parent()?).ok()?;
    let tok = generate_hex_token_64()?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(tok_path) {
        Ok(mut f) => {
            f.write_all(format!("{tok}\n").as_bytes()).ok()?;
            drop(f);
            restrict_to_current_user(tok_path);
            Some(tok)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_token(tok_path),
        Err(_) => None,
    }
}

/// Returns the per-user localhost auth token (`GEOKIT_AUTH_TOKEN` or `~/.geokit/token`),
/// creating `~/.geokit/token` automatically if it does not exist yet.
pub fn get_or_create_local_token() -> Option<String> {
    if let Ok(env_tok) = env::var("GEOKIT_AUTH_TOKEN") {
        let t = env_tok.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    get_or_create_token_at(&geokit_home_dir()?.join("token"))
}

/// Translates common cryptic ArcPy / ArcMap / GDAL error codes into actionable hints.
pub fn translate_arcpy_hint(stderr: &str) -> Option<&'static str> {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("000210") {
        return Some("Cannot create output (ERROR 000210): check if the file is open/locked in ArcMap/ArcGIS Pro, or pass `--overwrite` if replacing an existing dataset.");
    }
    if lower.contains("000732") {
        return Some("Input dataset does not exist or is not supported (ERROR 000732): verify the file path and run `geokit audit` to check for missing shapefile sidecars.");
    }
    if lower.contains("000824")
        || lower.contains("spatial analyst") && lower.contains("not licensed")
    {
        return Some("Spatial Analyst extension is not licensed or unavailable (ERROR 000824): enable Spatial Analyst in ArcMap/ArcGIS Pro Extensions, or switch to `--engine gdal` where supported.");
    }
    if lower.contains("010474") {
        return Some("Overlapping/invalid RemapRange values (ERROR 010474): ensure reclass range boundaries are strictly ascending without inverted intervals.");
    }
    if lower.contains("000539") {
        return Some("Field calculation syntax or null-value error (ERROR 000539): inspect attribute values with `geokit gp values` and guard against NULL values.");
    }
    if lower.contains("000358") {
        return Some("Invalid SQL WHERE expression (ERROR 000358): check field quoting and string literals for Shapefile vs File Geodatabase syntax.");
    }
    if lower.contains("000865") || lower.contains("000258") {
        return Some("Output already exists or parameter path is invalid (ERROR 000865/000258): pass `--overwrite` explicitly or choose a new `--out` path.");
    }
    if lower.contains("000622") || lower.contains("out of memory") {
        return Some("Tool execution ran out of memory (ERROR 000622): use 64-bit ArcGIS Pro / ArcGISx64 Background Geoprocessing, clip to AOI first, or use `--engine gdal`.");
    }
    if lower.contains("no raster store is configurated") {
        return Some("Relative raster path rejected by ArcMap (ERROR 999999): pass an absolute path or update to GeoKit >= 2.6.1 which auto-normalizes paths.");
    }
    if lower.contains("999999") {
        return Some("Generic ArcPy internal error (ERROR 999999): inspect geometry validity (`geokit gp repair`), shorten output filename/path, and check `~/.geokit/logs/geokit.log`.");
    }
    None
}

/// Appends diagnostic details to `~/.geokit/logs/geokit.log` (auto-rotated at 2 MB).
pub fn append_diagnostic_log(context: &str, details: &str) {
    if details.trim().is_empty() {
        return;
    }
    let Some(home) = geokit_home_dir() else {
        return;
    };
    let log_dir = home.join("logs");
    if std::fs::create_dir_all(&log_dir).is_err() {
        return;
    }
    let log_path = log_dir.join("geokit.log");
    if let Ok(meta) = std::fs::metadata(&log_path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = std::fs::rename(&log_path, log_dir.join("geokit.log.1"));
        }
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut fh) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = writeln!(fh, "=== [{ts}] {context} ===\n{details}\n");
    }
}

pub fn daemon_send(
    port: u16,
    payload: &Value,
    read_timeout: Option<Duration>,
) -> Option<Result<Value>> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(80)).ok()?;
    let _ = stream.set_read_timeout(read_timeout);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut req_val = payload.clone();
    if let (Some(obj), Some(tok)) = (req_val.as_object_mut(), get_or_create_local_token()) {
        obj.entry("token").or_insert_with(|| json!(tok));
    }

    let line = match serde_json::to_string(&req_val) {
        Ok(s) => s,
        Err(e) => {
            return Some(Err(anyhow::anyhow!(
                "Failed to serialize daemon payload: {e}"
            )))
        }
    };
    if let Err(e) = writeln!(stream, "{line}").and_then(|_| stream.flush()) {
        return Some(Err(anyhow::anyhow!(
            "Failed to write to geokit daemon on port {port}: {e}"
        )));
    }

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    if let Err(e) = reader.read_line(&mut resp_line) {
        return Some(Err(anyhow::anyhow!(
            "Failed to read response from geokit daemon on port {port}: {e}"
        )));
    }
    if resp_line.trim().is_empty() {
        return Some(Err(anyhow::anyhow!(
            "Empty response from geokit daemon on port {port}"
        )));
    }
    match serde_json::from_str::<Value>(resp_line.trim()) {
        Ok(v) => Some(Ok(v)),
        Err(e) => Some(Err(anyhow::anyhow!(
            "Invalid JSON from geokit daemon on port {port}: {e}"
        ))),
    }
}

pub fn ping_daemon(port: u16) -> Option<Value> {
    match daemon_send(
        port,
        &json!({ "action": "__ping__" }),
        Some(Duration::from_secs(2)),
    ) {
        Some(Ok(v)) if v.get("ok").and_then(|b| b.as_bool()).unwrap_or(false) => Some(v),
        _ => None,
    }
}

pub fn stop_daemon(port: u16) -> bool {
    matches!(
        daemon_send(
            port,
            &json!({ "action": "__shutdown__" }),
            Some(Duration::from_secs(3))
        ),
        Some(Ok(_))
    )
}

fn try_run_via_daemon<T: Serialize>(port: u16, label: &str, payload: &T) -> Option<Result<()>> {
    if daemon_disabled() {
        return None;
    }
    let val = match enrich_payload(payload) {
        Ok(v) => v,
        Err(_) => return None,
    };
    let resp = match daemon_send(port, &val, None)? {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "[geokit] Warning: {label} daemon on port {port} interrupted ({e}); falling back to direct subprocess..."
            );
            append_diagnostic_log(&format!("daemon-fallback:{label}"), &e.to_string());
            return None;
        }
    };
    if let Some(out) = resp.get("stdout").and_then(|s| s.as_str()) {
        // Same as the subprocess path, where --quiet sends the runner's stdout to null.
        if !out.is_empty() && !quiet_enabled() {
            print!("{out}");
            let _ = std::io::stdout().flush();
        }
    }
    let err_str = resp.get("stderr").and_then(|s| s.as_str()).unwrap_or("");
    if !err_str.is_empty() {
        eprint!("{err_str}");
        let _ = std::io::stderr().flush();
    }
    let code = resp.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
    if code == 0 {
        Some(Ok(()))
    } else {
        append_diagnostic_log(&format!("daemon:{label}:exit-{code}"), err_str);
        if let Some(hint) = translate_arcpy_hint(err_str) {
            eprintln!("Hint: {hint}");
        }
        Some(Err(anyhow::anyhow!(
            "{label} hot-worker exited with status code {code}"
        )))
    }
}

fn resolve_pro_python_exe(propy: &Path) -> Option<PathBuf> {
    if let Some(scripts_dir) = propy.parent() {
        if let Some(python_dir) = scripts_dir.parent() {
            let direct = python_dir
                .join("envs")
                .join("arcgispro-py3")
                .join("python.exe");
            if direct.is_file() {
                return Some(direct);
            }
        }
    }
    None
}

pub fn start_daemon(
    backend: ResolvedBackend,
    override_propy: Option<&Path>,
    override_arcmap: Option<&Path>,
    idle_minutes: u32,
) -> Result<Value> {
    let (port, script_name, script_src, engine_label) = match backend {
        ResolvedBackend::Arcmap => (
            arcmap_daemon_port(),
            "geokit_daemon_arcmap.py",
            ARCMAP_RUNNER_SCRIPT,
            "ArcMap 10.x",
        ),
        ResolvedBackend::Arcgis => (
            arcpy_daemon_port(),
            "geokit_daemon_arcgis.py",
            ARCPY_RUNNER_SCRIPT,
            "ArcGIS Pro",
        ),
        ResolvedBackend::Gdal => {
            bail!("GDAL starts in <0.1s natively and does not need a warm daemon. Pass `--engine arcmap` or `--engine arcgis`.");
        }
    };

    if let Some(existing) = ping_daemon(port) {
        return Ok(existing);
    }

    let script_path = std::env::temp_dir().join(script_name);
    std::fs::write(&script_path, script_src)
        .with_context(|| format!("Failed to write {}", script_path.display()))?;

    let mut cmd = match backend {
        ResolvedBackend::Arcmap => {
            let py = if let Some(custom) = override_arcmap {
                custom.exists().then(|| custom.to_path_buf())
            } else if let Ok(env_path) = env::var("GEOKIT_ARCMAP_PYTHON") {
                let p = PathBuf::from(env_path);
                p.exists().then_some(p)
            } else {
                find_default_arcmap_python()
            };
            let Some(python_exe) = py else {
                bail!("ArcMap 10.x Python (python.exe) was not found.");
            };
            let mut c = Command::new(python_exe);
            c.env("PYTHONIOENCODING", "utf-8")
                .arg(&script_path)
                .arg("--serve")
                .arg(port.to_string())
                .arg("--idle-minutes")
                .arg(idle_minutes.to_string());
            c
        }
        ResolvedBackend::Arcgis => {
            let env_info = detect_arcgis(override_propy);
            let Some(propy) = env_info.arcgis_pro_propy else {
                bail!("ArcGIS Pro (propy.bat) was not found.");
            };
            if let Some(py_exe) = resolve_pro_python_exe(&propy) {
                let mut c = Command::new(py_exe);
                c.env("PYTHONIOENCODING", "utf-8")
                    .env("PYTHONUTF8", "1")
                    .arg(&script_path)
                    .arg("--serve")
                    .arg(port.to_string())
                    .arg("--idle-minutes")
                    .arg(idle_minutes.to_string());
                c
            } else {
                let mut c = Command::new("cmd");
                c.env("PYTHONIOENCODING", "utf-8")
                    .env("PYTHONUTF8", "1")
                    .arg("/C")
                    .arg(&propy)
                    .arg(&script_path)
                    .arg("--serve")
                    .arg(port.to_string())
                    .arg("--idle-minutes")
                    .arg(idle_minutes.to_string());
                c
            }
        }
        ResolvedBackend::Gdal => unreachable!(),
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW (0x08000000) | DETACHED_PROCESS (0x00000008)
        cmd.creation_flags(0x08000000 | 0x00000008);
    }

    let started = Instant::now();
    cmd.spawn()
        .with_context(|| format!("Failed to spawn {engine_label} warm worker daemon"))?;

    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        if let Some(mut info) = ping_daemon(port) {
            if let Some(obj) = info.as_object_mut() {
                obj.insert(
                    "warmup_sec".into(),
                    json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0),
                );
            }
            return Ok(info);
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    bail!(
        "{engine_label} daemon did not respond on 127.0.0.1:{port} within 40s. Check your ArcGIS license/installation with `geokit doctor`."
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineBackend {
    Auto,
    Arcgis,
    Arcmap,
    Gdal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedBackend {
    Arcgis,
    Arcmap,
    Gdal,
}

/// Resolves `--engine auto` with priority: ArcGIS Pro -> ArcMap 10.x -> GDAL.
pub fn resolve_backend(
    backend: EngineBackend,
    override_propy: Option<&Path>,
    override_arcmap: Option<&Path>,
) -> ResolvedBackend {
    match backend {
        EngineBackend::Arcgis => ResolvedBackend::Arcgis,
        EngineBackend::Arcmap => ResolvedBackend::Arcmap,
        EngineBackend::Gdal => ResolvedBackend::Gdal,
        EngineBackend::Auto => {
            let env_info = detect_arcgis(override_propy);
            if env_info.arcgis_pro_propy.is_some() {
                ResolvedBackend::Arcgis
            } else if override_arcmap.map(|p| p.exists()).unwrap_or(false)
                || env_info.arcmap_python.is_some()
            {
                ResolvedBackend::Arcmap
            } else if gdal::detect_gdal().is_available() {
                ResolvedBackend::Gdal
            } else {
                ResolvedBackend::Arcgis
            }
        }
    }
}

/// Parts of the ArcGIS Pro runner, in order; `arcpy_runner.py` is their concatenation.
#[cfg(test)]
const ARCPY_RUNNER_PARTS: [&str; 15] = [
    "01_core.py",
    "02_vector_layout.py",
    "03_raster_hydro_gp.py",
    "04_map_convert_qa.py",
    "05_attributes.py",
    "06_raster_tools.py",
    "07_vector_tools.py",
    "08_topology_raster.py",
    "09_change_cn.py",
    "10_usle_criteria_insar.py",
    "11_flood_exposure.py",
    "12_model.py",
    "12a_benchmark.py",
    "12b_qa_standard.py",
    "13_dispatch_daemon.py",
];
const ARCPY_RUNNER_SCRIPT: &str = concat!(
    include_str!("../../scripts/arcpy_runner/01_core.py"),
    include_str!("../../scripts/arcpy_runner/02_vector_layout.py"),
    include_str!("../../scripts/arcpy_runner/03_raster_hydro_gp.py"),
    include_str!("../../scripts/arcpy_runner/04_map_convert_qa.py"),
    include_str!("../../scripts/arcpy_runner/05_attributes.py"),
    include_str!("../../scripts/arcpy_runner/06_raster_tools.py"),
    include_str!("../../scripts/arcpy_runner/07_vector_tools.py"),
    include_str!("../../scripts/arcpy_runner/08_topology_raster.py"),
    include_str!("../../scripts/arcpy_runner/09_change_cn.py"),
    include_str!("../../scripts/arcpy_runner/10_usle_criteria_insar.py"),
    include_str!("../../scripts/arcpy_runner/11_flood_exposure.py"),
    include_str!("../../scripts/arcpy_runner/12_model.py"),
    include_str!("../../scripts/arcpy_runner/12a_benchmark.py"),
    include_str!("../../scripts/arcpy_runner/12b_qa_standard.py"),
    include_str!("../../scripts/arcpy_runner/13_dispatch_daemon.py"),
);
/// Parts of the ArcMap 10.x runner, in order; `arcmap_runner.py` is their concatenation.
#[cfg(test)]
const ARCMAP_RUNNER_PARTS: [&str; 9] = [
    "01_core.py",
    "02_vector_layout.py",
    "03_raster_hydro_gp.py",
    "04_qa_attributes.py",
    "05_layout_raster_math.py",
    "06_vector_ops.py",
    "07_topo_raster_change.py",
    "08_flood_exposure.py",
    "09_dispatch_daemon.py",
];
const ARCMAP_RUNNER_SCRIPT: &str = concat!(
    include_str!("../../scripts/arcmap_runner/01_core.py"),
    include_str!("../../scripts/arcmap_runner/02_vector_layout.py"),
    include_str!("../../scripts/arcmap_runner/03_raster_hydro_gp.py"),
    include_str!("../../scripts/arcmap_runner/04_qa_attributes.py"),
    include_str!("../../scripts/arcmap_runner/05_layout_raster_math.py"),
    include_str!("../../scripts/arcmap_runner/06_vector_ops.py"),
    include_str!("../../scripts/arcmap_runner/07_topo_raster_change.py"),
    include_str!("../../scripts/arcmap_runner/08_flood_exposure.py"),
    include_str!("../../scripts/arcmap_runner/09_dispatch_daemon.py"),
);

#[derive(Debug, Clone, Serialize)]
pub struct ArcGisEnvironment {
    pub arcgis_pro_propy: Option<PathBuf>,
    pub arcmap_python: Option<PathBuf>,
    pub active_source: Option<String>,
}

/// Auto-detects ArcGIS Pro (`propy.bat`) and ArcGIS Desktop 10.x (`python.exe`) installations.
pub fn detect_arcgis(override_propy: Option<&Path>) -> ArcGisEnvironment {
    let mut active_source = None;

    let arcgis_pro_propy = if let Some(custom) = override_propy {
        if custom.exists() {
            active_source = Some("CLI --propy flag".to_string());
            Some(custom.to_path_buf())
        } else {
            None
        }
    } else if let Ok(env_path) = env::var("GEOKIT_PROPY") {
        let p = PathBuf::from(env_path);
        if p.exists() {
            active_source = Some("GEOKIT_PROPY env var".to_string());
            Some(p)
        } else {
            None
        }
    } else {
        find_default_propy().inspect(|_| {
            active_source = Some("Auto-detected ArcGIS Pro".to_string());
        })
    };

    let arcmap_python = find_default_arcmap_python();

    ArcGisEnvironment {
        arcgis_pro_propy,
        arcmap_python,
        active_source,
    }
}

fn find_default_propy() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\ArcGIS\Pro\bin\Python\Scripts\propy.bat"),
        PathBuf::from(r"C:\Program Files\ArcGIS Pro\ArcGISPro\bin\Python\Scripts\propy.bat"),
    ];

    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local_app_data).join(r"Programs\ArcGIS\Pro\bin\Python\Scripts\propy.bat"),
        );
    }

    candidates.into_iter().find(|p| p.exists())
}

fn find_default_arcmap_python() -> Option<PathBuf> {
    let versions = ["10.8", "10.7", "10.6", "10.5", "10.4", "10.3"];
    // Prefer 64-bit Background Geoprocessing Python over 32-bit for large raster/vector memory headroom
    for ver in versions {
        let p64 = PathBuf::from(format!(r"C:\Python27\ArcGISx64{ver}\python.exe"));
        if p64.exists() {
            return Some(p64);
        }
    }
    for ver in versions {
        let p = PathBuf::from(format!(r"C:\Python27\ArcGIS{ver}\python.exe"));
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Returns true if `path` is an `.mxd` file OR a directory containing `.mxd` files (and no `.aprx`).
pub fn is_mxd_target(path: &Path) -> bool {
    if path.is_file() {
        return path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("mxd"))
            .unwrap_or(false);
    }
    if path.is_dir() {
        let mut has_mxd = false;
        let mut has_aprx = false;
        for entry in walkdir::WalkDir::new(path).into_iter().flatten() {
            if !entry.file_type().is_file() {
                continue;
            }
            if let Some(ext) = entry.path().extension().and_then(|e| e.to_str()) {
                if ext.eq_ignore_ascii_case("mxd") {
                    has_mxd = true;
                } else if ext.eq_ignore_ascii_case("aprx") {
                    has_aprx = true;
                }
            }
        }
        return has_mxd && !has_aprx;
    }
    false
}

/// Resolves a path to an absolute string without Windows `\\?\` UNC prefix (which ArcPy rejects).
pub fn abs_string(p: &Path) -> String {
    std::fs::canonicalize(p)
        .unwrap_or_else(|_| {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(p))
                    .unwrap_or_else(|_| p.to_path_buf())
            }
        })
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string()
}

/// Runs the embedded `arcpy_runner.py` script in a single ArcGIS Pro Python session
/// with the given JSON payload.
pub fn run_arcpy_job<T: Serialize>(override_propy: Option<&Path>, payload: &T) -> Result<()> {
    let enriched = enrich_payload(payload)?;
    let action_name = enriched
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    if verbose_enabled() && !quiet_enabled() {
        eprintln!("[geokit:verbose] Dispatching ArcGIS Pro action='{action_name}'");
    }
    if let Some(res) = try_run_via_daemon(arcpy_daemon_port(), "ArcGIS", payload) {
        return res;
    }

    let env_info = detect_arcgis(override_propy);
    let Some(propy) = env_info.arcgis_pro_propy else {
        bail!(
            "ArcGIS Pro (propy.bat) was not found.\n\
             Hint: Install ArcGIS Pro or pass `--propy <path-to-propy.bat>` / set `GEOKIT_PROPY`.\n\
             Run `geokit doctor` to inspect your environment."
        );
    };
    if verbose_enabled() && !quiet_enabled() {
        eprintln!("[geokit:verbose] Spawning propy: {}", propy.display());
    }

    let script_file = Builder::new()
        .prefix("geokit_arcpy_")
        .suffix(".py")
        .tempfile()
        .context("Failed to create temporary arcpy runner script")?;
    std::fs::write(script_file.path(), ARCPY_RUNNER_SCRIPT)
        .context("Failed to write temporary arcpy runner script")?;

    let payload_file = Builder::new()
        .prefix("geokit_payload_")
        .suffix(".json")
        .tempfile()
        .context("Failed to create temporary payload file")?;
    let json_str = serde_json::to_string_pretty(&enriched)?;
    std::fs::write(payload_file.path(), json_str)
        .context("Failed to write temporary payload file")?;

    let stdout_mode = if quiet_enabled() {
        Stdio::null()
    } else {
        Stdio::inherit()
    };
    let status = if cfg!(target_os = "windows")
        && propy
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"))
            .unwrap_or(false)
    {
        Command::new("cmd")
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .arg("/C")
            .arg(&propy)
            .arg(script_file.path())
            .arg(payload_file.path())
            .stdin(Stdio::null())
            .stdout(stdout_mode)
            .stderr(Stdio::inherit())
            .status()
            .with_context(|| format!("Failed to invoke {}", propy.display()))?
    } else {
        Command::new(&propy)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .arg(script_file.path())
            .arg(payload_file.path())
            .stdin(Stdio::null())
            .stdout(stdout_mode)
            .stderr(Stdio::inherit())
            .status()
            .with_context(|| format!("Failed to invoke {}", propy.display()))?
    };

    if !status.success() {
        bail!(
            "ArcGIS geoprocessing exited with status code {:?}",
            status.code()
        );
    }

    Ok(())
}

/// Runs the embedded `arcmap_runner.py` script in an ArcMap 10.x (Python 2.7) session.
pub fn run_arcmap_job<T: Serialize>(
    override_arcmap_python: Option<&Path>,
    payload: &T,
) -> Result<()> {
    if verbose_enabled() && !quiet_enabled() {
        if let Ok(v) = enrich_payload(payload) {
            let act = v
                .get("action")
                .and_then(|a| a.as_str())
                .unwrap_or("unknown");
            eprintln!("[geokit:verbose] Dispatching ArcMap 10.x action='{act}'");
        }
    }
    if let Some(res) = try_run_via_daemon(arcmap_daemon_port(), "ArcMap", payload) {
        return res;
    }

    let py = if let Some(custom) = override_arcmap_python {
        if custom.exists() {
            Some(custom.to_path_buf())
        } else {
            None
        }
    } else if let Ok(env_path) = env::var("GEOKIT_ARCMAP_PYTHON") {
        let p = PathBuf::from(env_path);
        p.exists().then_some(p)
    } else {
        find_default_arcmap_python()
    };

    let Some(python_exe) = py else {
        bail!(
            "ArcMap 10.x Python (python.exe) was not found.\n\
             Hint: Install ArcGIS Desktop 10.x or set `GEOKIT_ARCMAP_PYTHON`.\n\
             Run `geokit doctor` to inspect your environment."
        );
    };

    let script_file = Builder::new()
        .prefix("geokit_arcmap_")
        .suffix(".py")
        .tempfile()
        .context("Failed to create temporary arcmap runner script")?;
    std::fs::write(script_file.path(), ARCMAP_RUNNER_SCRIPT)
        .context("Failed to write temporary arcmap runner script")?;

    let payload_file = Builder::new()
        .prefix("geokit_payload_")
        .suffix(".json")
        .tempfile()
        .context("Failed to create temporary payload file")?;
    let json_str = serde_json::to_string_pretty(&enrich_payload(payload)?)?;
    std::fs::write(payload_file.path(), json_str)
        .context("Failed to write temporary payload file")?;

    let status = Command::new(&python_exe)
        .env("PYTHONIOENCODING", "utf-8")
        .arg(script_file.path())
        .arg(payload_file.path())
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("Failed to invoke {}", python_exe.display()))?;

    if !status.success() {
        bail!(
            "ArcMap geoprocessing exited with status code {:?}",
            status.code()
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcpy_runner_embeds_every_part_in_order() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/arcpy_runner");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".py"))
            .collect();
        on_disk.sort();
        assert_eq!(
            on_disk, ARCPY_RUNNER_PARTS,
            "update ARCPY_RUNNER_PARTS and the concat! list"
        );
        let joined: String = ARCPY_RUNNER_PARTS
            .iter()
            .map(|n| std::fs::read_to_string(dir.join(n)).unwrap())
            .collect();
        assert_eq!(joined, ARCPY_RUNNER_SCRIPT);
        assert!(ARCPY_RUNNER_SCRIPT.contains("\nHANDLERS = {"));
        assert!(ARCPY_RUNNER_SCRIPT.trim_end().ends_with("main()"));
    }

    #[test]
    fn arcmap_runner_embeds_every_part_in_order() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/arcmap_runner");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".py"))
            .collect();
        on_disk.sort();
        assert_eq!(
            on_disk, ARCMAP_RUNNER_PARTS,
            "update ARCMAP_RUNNER_PARTS and the concat! list"
        );
        let joined: String = ARCMAP_RUNNER_PARTS
            .iter()
            .map(|n| std::fs::read_to_string(dir.join(n)).unwrap())
            .collect();
        assert_eq!(joined, ARCMAP_RUNNER_SCRIPT);
        assert!(ARCMAP_RUNNER_SCRIPT.contains("\nHANDLERS = {"));
        assert!(ARCMAP_RUNNER_SCRIPT.trim_end().ends_with("main()"));
    }

    #[test]
    fn map_style_layer_is_a_toc_name_not_a_path_r2() {
        // `map style` matches `layer` against layer names in the .aprx: never a file.
        assert!(!payload_layer_is_path(Some("map_style"), r"Grup\Layer"));
        assert!(!payload_layer_is_path(
            Some("map_style"),
            "02 Turunan/Indeks"
        ));
        // `map add-layer` sends the absolute dataset path: still confined.
        assert!(payload_layer_is_path(
            Some("map_add_layer"),
            r"D:\luar\jalan.shp"
        ));
        assert!(payload_layer_is_path(None, r"..\jalan.shp"));
        assert!(!payload_layer_is_path(Some("map_add_layer"), "Jalan"));
    }

    #[test]
    fn test_local_token_is_random_hex_s3() {
        let a = generate_hex_token_64().expect("OS CSPRNG available");
        let b = generate_hex_token_64().expect("OS CSPRNG available");
        for t in [&a, &b] {
            assert_eq!(t.len(), 64, "token must be 64 chars: {t}");
            assert!(t
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
        assert_ne!(a, b, "two tokens must differ");
    }

    #[test]
    fn test_local_token_file_is_created_once_and_never_overwritten_s3() {
        let home = tempfile::tempdir().unwrap();
        let tok_path = home.path().join(".geokit").join("token");

        let first = get_or_create_token_at(&tok_path).expect("token created");
        assert_eq!(first.len(), 64);
        assert_eq!(std::fs::read_to_string(&tok_path).unwrap().trim(), first);
        assert_eq!(
            get_or_create_token_at(&tok_path).as_deref(),
            Some(first.as_str())
        );

        // A stale 0-byte file (writer died mid-way) is replaced; a fresh one is left alone.
        let empty = std::fs::File::create(&tok_path).unwrap();
        assert_eq!(get_or_create_token_at(&tok_path), None);
        empty
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        drop(empty);
        let recovered = get_or_create_token_at(&tok_path).expect("stale empty file recovered");
        assert_eq!(recovered.len(), 64);

        // A token written by an ArcMap/Pro server (or an older CLI) is reused as-is.
        std::fs::write(&tok_path, "server-written-token\n").unwrap();
        assert_eq!(
            get_or_create_token_at(&tok_path).as_deref(),
            Some("server-written-token")
        );
    }

    #[test]
    fn test_translate_arcpy_hint_matches_common_codes() {
        assert!(
            translate_arcpy_hint("ERROR 000210: Cannot create output foo.shp")
                .unwrap()
                .contains("--overwrite")
        );
        assert!(
            translate_arcpy_hint("ERROR 000824: The tool is not licensed.")
                .unwrap()
                .contains("Spatial Analyst")
        );
        assert!(translate_arcpy_hint("ERROR 010474: Invalid remap range")
            .unwrap()
            .contains("RemapRange"));
        assert!(
            translate_arcpy_hint("ERROR 999999: No raster store is configurated")
                .unwrap()
                .contains("absolute path")
        );
        assert!(translate_arcpy_hint("OK Reclassified raster -> out.tif").is_none());
    }
}
