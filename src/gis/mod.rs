pub mod bundle;
pub mod dbf_append;
pub mod gcp;
pub mod scanner;
pub mod sensors;
pub mod shp;
pub mod shp_projected;
pub mod vector_read;

use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Reads a UTF-8 text file and strips any leading UTF-8 BOM (`\u{FEFF}`) commonly written by
/// Windows Notepad, PowerShell 5.1 `Set-Content -Encoding UTF8`, or Excel UTF-8 CSV exports.
pub fn read_text_no_bom(path: &Path) -> Result<String> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read {}", path.display()))?;
    if let Some(stripped) = raw.strip_prefix('\u{feff}') {
        Ok(stripped.to_string())
    } else {
        Ok(raw)
    }
}

fn strip_win_verbatim_prefix(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    p
}

/// Lexically normalizes a path by resolving `.` and `..` components without touching the disk.
fn lexical_normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(pref) => out.push(pref.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                // Only pop a Normal component so we never pop past RootDir/Prefix
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

fn clean_norm_path(p: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(p) {
        return strip_win_verbatim_prefix(canon);
    }
    // For not-yet-existing outputs (or paths containing `..`), lexically normalize first,
    // then canonicalize the deepest existing ancestor and re-append the non-existent tail.
    let lex = lexical_normalize(p);
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur: &Path = &lex;
    while !cur.exists() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    let mut base = if cur.exists() {
        std::fs::canonicalize(cur)
            .map(strip_win_verbatim_prefix)
            .unwrap_or_else(|_| cur.to_path_buf())
    } else {
        cur.to_path_buf()
    };
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    strip_win_verbatim_prefix(base)
}

/// Guardrail preventing destructive filesystem commands (`clean`, `organize`, `sanitize`)
/// from running on a drive root, OS system directory, bare user home root, or outside
/// `GEOKIT_WORKSPACE_ROOT` (when configured).
pub fn validate_safe_workspace_dir(path: &Path) -> Result<()> {
    let norm = clean_norm_path(path);

    // 1. Block filesystem / drive roots (e.g. C:\, D:\, /)
    if norm.parent().is_none() {
        bail!(
            "Refusing destructive workspace operation on filesystem root '{}'. Target a specific project subfolder.",
            norm.display()
        );
    }

    // 2. Block OS system directories
    let norm_lower = norm.to_string_lossy().to_ascii_lowercase();
    let trimmed = norm_lower.trim_end_matches(['\\', '/']);

    #[cfg(windows)]
    {
        let drive_prefix = if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
            &trimmed[..2]
        } else {
            ""
        };
        if !drive_prefix.is_empty() {
            let blocked_rel = [
                r"\windows",
                r"\program files",
                r"\program files (x86)",
                r"\programdata",
                r"\system volume information",
                r"\$recycle.bin",
            ];
            for rel in blocked_rel {
                let full = format!("{drive_prefix}{rel}");
                if trimmed == full || trimmed.starts_with(&format!("{full}\\")) {
                    bail!(
                        "Refusing destructive workspace operation inside protected OS directory '{}'.",
                        norm.display()
                    );
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        let blocked = [
            "/etc", "/usr", "/bin", "/sbin", "/lib", "/var", "/boot", "/proc", "/sys", "/dev",
            "/system", "/library",
        ];
        for b in blocked {
            if trimmed == b || trimmed.starts_with(&format!("{b}/")) {
                bail!(
                    "Refusing destructive workspace operation inside protected OS directory '{}'.",
                    norm.display()
                );
            }
        }
    }

    // 3. Block bare user home directory itself (subfolders inside home are allowed)
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let home_norm = clean_norm_path(Path::new(&home));
        let home_lower = home_norm.to_string_lossy().to_ascii_lowercase();
        if trimmed == home_lower.trim_end_matches(['\\', '/']) {
            bail!(
                "Refusing destructive workspace operation directly on user home root '{}'. Target a specific project subfolder.",
                norm.display()
            );
        }
    }

    // 4. Enforce optional GEOKIT_WORKSPACE_ROOT confinement
    validate_within_workspace_root(&norm)?;

    Ok(())
}

/// Enforces optional `GEOKIT_WORKSPACE_ROOT` confinement for any target path.
pub fn validate_within_workspace_root(path: &Path) -> Result<()> {
    let Ok(root_env) = std::env::var("GEOKIT_WORKSPACE_ROOT") else {
        return Ok(());
    };
    if root_env.trim().is_empty() {
        return Ok(());
    }
    let allowed_root = clean_norm_path(Path::new(root_env.trim()));
    let target = clean_norm_path(path);

    #[cfg(windows)]
    let ok = {
        let root_comps: Vec<String> = allowed_root
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect();
        let target_comps: Vec<String> = target
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect();
        target_comps.len() >= root_comps.len() && target_comps[..root_comps.len()] == root_comps[..]
    };
    #[cfg(not(windows))]
    let ok = target.starts_with(&allowed_root);

    if !ok {
        bail!(
            "Path '{}' is outside GEOKIT_WORKSPACE_ROOT ('{}').",
            target.display(),
            allowed_root.display()
        );
    }
    Ok(())
}

/// File extensions (and container suffixes) that mark a free-form argument as a dataset path.
const PATH_LIKE_EXTENSIONS: &[&str] = &[
    "shp", "shx", "dbf", "prj", "gdb", "gpkg", "geojson", "json", "kml", "kmz", "gpx", "fgb",
    "csv", "txt", "xls", "xlsx", "tif", "tiff", "img", "jp2", "png", "jpg", "jpeg", "asc", "dem",
    "nc", "las", "laz", "lyr", "lyrx", "mxd", "aprx", "pyt", "tbx", "atbx", "sde", "dwg", "dxf",
    "pdf",
];

/// Decide whether a free-form argument (e.g. a `gp run` / `live run-gp` positional arg) is a
/// filesystem path that must be confined to `GEOKIT_WORKSPACE_ROOT`. Expressions
/// (`!POP! / !AREA!`), SQL (`NAME = 'A/B'`), dates (`1/1/2020`) and linear units are not paths;
/// absolute paths, `..` segments, known GIS file extensions and existing files are — regardless
/// of `=` or an `in_memory` prefix.
pub fn is_path_like_arg(arg: &str) -> bool {
    path_like(arg, true)
}

/// Like [`is_path_like_arg`] but without the "file exists in cwd" fallback (audit N5): for values
/// that are usually names, such as a TOC layer, a bare `Jalan` must not be treated as a path just
/// because a file of that name happens to sit in the current folder. Absolute paths, `..`,
/// separators and GIS extensions still count.
pub fn is_explicit_path_arg(arg: &str) -> bool {
    path_like(arg, false)
}

fn path_like(arg: &str, check_exists: bool) -> bool {
    let s = arg.trim();
    if s.is_empty() || s.starts_with("http://") || s.starts_with("https://") {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split(['\\', '/']).collect();
    let has_parent_segment = segments.contains(&"..");
    // In-memory workspaces are only exempt in their exact form, never with traversal.
    let in_memory = ["in_memory\\", "in_memory/", "memory\\", "memory/"]
        .iter()
        .any(|p| lower.starts_with(p));
    if in_memory && !has_parent_segment {
        return false;
    }
    let bytes = s.as_bytes();
    let is_absolute = s.starts_with("\\\\")
        || s.starts_with('/')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'));
    let has_gis_extension = segments.iter().any(|seg| {
        seg.rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && PATH_LIKE_EXTENSIONS.contains(&ext))
    });
    is_absolute
        || has_parent_segment
        || has_gis_extension
        || runner_treats_as_relative_path(s, std::env::current_dir().ok().as_deref())
        || (check_exists && Path::new(s).exists())
}

/// Mirror of steps 4-5 of the Python runners' `_maybe_absolutize_gp_arg` (audit N3, R1): which
/// args with `\` or `/` the runner resolves as a path relative to the caller cwd (`base`), so they
/// must be confined too. Existing files are left to the `exists` fallback of [`path_like`], `..`
/// and GIS extensions to its other checks. Where the runner's answer depends on the disk and
/// `base` is unknown, this answers `true` (superset invariant). Keep in sync with
/// `scripts/arcpy_runner/` / `arcmap_runner.py`.
fn runner_treats_as_relative_path(s: &str, base: Option<&Path>) -> bool {
    // An explicit `./` prefix is always a path for the runners, even with `(`, `+` or spaces.
    if s.starts_with("./") || s.starts_with(".\\") {
        return true;
    }
    // Expressions (step 1) and keywords or values with spaces, `(`, `)` or `+` (step 5) are
    // passed through by the runners.
    const PASS_THROUGH_CHARS: &[char] = &[
        '!', '=', '\'', '"', ';', '<', '>', '*', '[', ']', '(', ')', '+',
    ];
    let has_sep = s.contains('\\') || s.contains('/');
    if !has_sep
        || s.starts_with('-')
        || s.contains(PASS_THROUGH_CHARS)
        || s.contains(char::is_whitespace)
    {
        return false;
    }
    if s.contains('\\') {
        return true;
    }
    // Drive-relative (`D:hasil/out`) resolves against that drive's own cwd: always confine.
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    // `/` only: a digit-only date (`1/1/2020`) is passed through, and so is any other arg whose
    // parent folder does not exist under the caller cwd (`POP/AREA`, `ALL/NONE`).
    if s.split('/')
        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    let Some(base) = base else {
        return true;
    };
    // Like `os.path.normpath`, `components()` drops a trailing `/` and `.` (`hasil/` -> `hasil`,
    // whose parent is `base` itself).
    let normalized: PathBuf = Path::new(s).components().collect();
    normalized
        .parent()
        .is_none_or(|parent| base.join(parent).is_dir())
}

/// Split a comma-separated path list (e.g. `rasters`, or weighted-sum `a.tif:0.5,b.tif:0.5`)
/// into path tokens, stripping a trailing `:weight` without cutting a Windows drive (`C:\...`).
pub fn csv_path_tokens(csv: &str) -> Vec<&str> {
    csv.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| match t.rfind(':') {
            Some(idx) if idx > 1 && t[idx + 1..].trim().parse::<f64>().is_ok() => t[..idx].trim(),
            _ => t,
        })
        .collect()
}

/// Safe Mode guard for native Rust output writers (P1-DS4):
/// 1. Enforces optional `GEOKIT_WORKSPACE_ROOT`.
/// 2. Always refuses to overwrite any input file (even when `overwrite == true`),
///    including shapefile companion sidecars (`.shx`, `.dbf`, `.prj`).
/// 3. When `overwrite == false`, refuses if `out` (or any `.shp` sidecar) already exists.
pub fn check_safe_output_path(out: &Path, inputs: &[&Path], overwrite: bool) -> Result<()> {
    let out_norm = clean_norm_path(out);
    validate_within_workspace_root(&out_norm)?;

    let is_shp = out
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("shp"))
        .unwrap_or(false);

    let mut candidate_paths = vec![out.to_path_buf()];
    if is_shp {
        for ext in ["shx", "dbf", "prj"] {
            candidate_paths.push(out.with_extension(ext));
        }
    }

    let norm_key = |p: &Path| -> String {
        let s = clean_norm_path(p).to_string_lossy().to_string();
        #[cfg(windows)]
        {
            s.to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        {
            s
        }
    };

    let input_keys: Vec<String> = inputs.iter().map(|p| norm_key(p)).collect();
    for cand in &candidate_paths {
        let ckey = norm_key(cand);
        if input_keys.iter().any(|ik| ik == &ckey) {
            bail!(
                "Refusing to overwrite input file '{}' (output path equals input).",
                cand.display()
            );
        }
    }

    if !overwrite {
        if out.exists() {
            bail!(
                "Output already exists: '{}'. Pass --overwrite to replace it.",
                out.display()
            );
        }
        if is_shp {
            for ext in ["shx", "dbf", "prj"] {
                let sidecar = out.with_extension(ext);
                if sidecar.exists() {
                    bail!(
                        "Output shapefile sidecar already exists: '{}'. Pass --overwrite to replace it.",
                        sidecar.display()
                    );
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GisCategory {
    Vector,
    Raster,
    Geodatabase,
    Project,
    Tabular,
}

pub const VECTOR_PRIMARY_EXTS: &[&str] = &[
    "shp", "gpkg", "geojson", "kml", "kmz", "gpx", "gml", "dxf", "dwg", "fgb",
];

pub const RASTER_PRIMARY_EXTS: &[&str] = &[
    "tif", "tiff", "img", "jp2", "ecw", "asc", "dem", "bil", "bip", "bsq", "nc", "hdf",
];

pub const PROJECT_EXTS: &[&str] = &[
    "aprx", "mxd", "qgz", "qgs", "mpk", "mpkx", "ppkx", "lyrx", "lyr",
];

pub const TABULAR_EXTS: &[&str] = &["csv", "xlsx", "xls"];

pub const SHAPEFILE_REQUIRED_EXTS: &[&str] = &["shp", "shx", "dbf"];

pub const SHAPEFILE_SIDECAR_EXTS: &[&str] = &[
    "shp", "shx", "dbf", "prj", "cpg", "sbn", "sbx", "fbn", "fbx", "ain", "aih", "ixs", "mxs",
    "atx", "qix", "xml",
];

pub const RASTER_SIDECAR_SUFFIXES: &[&str] = &[
    ".aux.xml", ".ovr", ".rrd", ".vat.dbf", ".vat.cpg", ".xml", ".tfw", ".tifw", ".jgw", ".jpw",
    ".wld", ".prj", ".stx", ".ers", ".hdr",
];

/// Checks whether a GIS dataset stem is ArcGIS/GDB-safe (lowercase ASCII alphanumeric + underscore,
/// not starting with a digit, no spaces or illegal symbols).
pub fn is_gis_safe_name(stem: &str) -> bool {
    if stem.is_empty() {
        return false;
    }
    let first = stem.chars().next().unwrap();
    if first.is_ascii_digit() || first == '_' {
        return false;
    }
    stem.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !stem.contains("__")
        && !stem.ends_with('_')
}

/// Converts an arbitrary GIS file stem into a clean, ArcGIS-safe `snake_case` stem.
pub fn sanitize_gis_name(stem: &str) -> String {
    let mut out = String::with_capacity(stem.len());
    let mut prev_underscore = false;

    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }

    while out.ends_with('_') {
        out.pop();
    }

    if out.is_empty() {
        return "layer".to_string();
    }

    if out.chars().next().unwrap().is_ascii_digit() {
        out.insert_str(0, "l_");
    }

    out
}

/// Parses either a standard decimal degree string (e.g. `"-7.003333"`, `"110.4083"`)
/// or a Degrees-Minutes-Seconds (DMS / DM) coordinate string such as:
/// - `7°00'12"S`, `110°24'30.5"E`
/// - `7° 00' 12" LS`, `110° 24' 30" BT` (Indonesian hemisphere abbreviations: LU/LS/BT/BB)
/// - `S 7° 0' 12"`, `7 00 12 S`, `7°30'N`
pub fn parse_dms_or_decimal(raw: &str) -> Option<f64> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    // Fast path: plain decimal number (also allow single comma decimal like "-7,0033")
    if let Ok(v) = trimmed.parse::<f64>() {
        return v.is_finite().then_some(v);
    }
    if !trimmed.contains('°')
        && !trimmed.contains('\'')
        && !trimmed.contains(' ')
        && trimmed.matches(',').count() == 1
    {
        if let Ok(v) = trimmed.replace(',', ".").parse::<f64>() {
            return v.is_finite().then_some(v);
        }
    }

    let upper = trimmed.to_ascii_uppercase();
    // Detect hemisphere tokens (both English N/S/E/W and Indonesian LU/LS/BT/BB/U/T/B)
    let mut sign: Option<f64> = None;
    let alpha_tokens: Vec<String> = upper
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect();
    for tok in &alpha_tokens {
        match tok.as_str() {
            "S" | "W" | "LS" | "BB" | "B" => sign = Some(-1.0),
            "N" | "E" | "LU" | "BT" | "U" | "T" => {
                if sign.is_none() {
                    sign = Some(1.0);
                }
            }
            _ => return None,
        }
    }

    // Extract numeric components (degrees, optional minutes, optional seconds)
    let mut nums: Vec<f64> = Vec::new();
    let mut buf = String::new();
    let chars: Vec<char> = trimmed.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_digit()
            || ch == '.'
            || (ch == ','
                && !buf.is_empty()
                && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit()))
            || ((ch == '-' || ch == '+') && buf.is_empty() && nums.is_empty())
        {
            buf.push(if ch == ',' { '.' } else { ch });
        } else if !buf.is_empty() {
            let v: f64 = buf.parse().ok()?;
            nums.push(v);
            buf.clear();
        }
    }
    if !buf.is_empty() {
        let v: f64 = buf.parse().ok()?;
        nums.push(v);
    }

    if nums.is_empty() || nums.len() > 3 {
        return None;
    }
    // Must either have DMS symbols, hemisphere indicator, or 2-3 parts
    let has_dms_hint = trimmed.contains('°')
        || trimmed.contains('\'')
        || trimmed.contains('′')
        || trimmed.contains('″')
        || !alpha_tokens.is_empty()
        || nums.len() >= 2;
    if !has_dms_hint {
        return None;
    }

    let deg_raw = nums[0];
    let deg_abs = deg_raw.abs();
    let min = if nums.len() >= 2 { nums[1] } else { 0.0 };
    let sec = if nums.len() == 3 { nums[2] } else { 0.0 };
    if !(0.0..60.0).contains(&min) || !(0.0..60.0).contains(&sec) || deg_abs > 180.0 {
        return None;
    }
    let eff_sign = if let Some(s) = sign {
        s
    } else if deg_raw < 0.0 || trimmed.starts_with('-') {
        -1.0
    } else {
        1.0
    };
    let dec = eff_sign * (deg_abs + min / 60.0 + sec / 3600.0);
    dec.is_finite().then_some(dec)
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if ch == '"' && cur.is_empty() {
            in_quotes = true;
        } else if ch == ',' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    fields.push(cur);
    fields
}

fn quote_csv_cell(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Inspects a CSV file's `x_field` and `y_field` columns for DMS coordinates.
/// If any row contains DMS notation (e.g. `7°00'12"S`), writes a temporary normalized CSV
/// with decimal degrees and returns `Ok(Some(temp_file))` so GDAL/ArcGIS/ArcMap all accept it.
/// Returns `Ok(None)` when all coordinates are already plain decimals.
pub fn preprocess_dms_csv(
    input_csv: &Path,
    x_field: &str,
    y_field: &str,
) -> Result<Option<tempfile::NamedTempFile>> {
    let raw = std::fs::read_to_string(input_csv)?;
    let mut lines = raw.lines();
    let Some(header_line) = lines.next() else {
        return Ok(None);
    };
    let headers = split_csv_line(header_line.trim_start_matches('\u{feff}'));
    let x_idx = headers
        .iter()
        .position(|h| h.trim().eq_ignore_ascii_case(x_field));
    let y_idx = headers
        .iter()
        .position(|h| h.trim().eq_ignore_ascii_case(y_field));
    let (Some(xi), Some(yi)) = (x_idx, y_idx) else {
        return Ok(None);
    };

    let mut converted_rows: Vec<Vec<String>> = Vec::new();
    let mut any_dms = false;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let mut cells = split_csv_line(line);
        for &idx in &[xi, yi] {
            if let Some(cell) = cells.get_mut(idx) {
                let t = cell.trim();
                if !t.is_empty() && t.parse::<f64>().is_err() {
                    if let Some(dec) = parse_dms_or_decimal(t) {
                        *cell = format!("{dec:.7}");
                        any_dms = true;
                    }
                }
            }
        }
        converted_rows.push(cells);
    }

    if !any_dms {
        return Ok(None);
    }

    let mut tmp = tempfile::Builder::new()
        .prefix("geokit_dms_")
        .suffix(".csv")
        .tempfile()?;
    use std::io::Write;
    let header_out = headers
        .iter()
        .map(|h| quote_csv_cell(h.trim()))
        .collect::<Vec<_>>()
        .join(",");
    writeln!(tmp, "{header_out}")?;
    for row in converted_rows {
        let line_out = row
            .iter()
            .map(|c| quote_csv_cell(c))
            .collect::<Vec<_>>()
            .join(",");
        writeln!(tmp, "{line_out}")?;
    }
    tmp.flush()?;
    Ok(Some(tmp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_like_args_are_detected() {
        for s in [
            r"D:\outside\out=1.shp",
            "C:/data/dem.tif",
            r"\\server\share\roads.shp",
            r"..\escaped.shp",
            r"sub\..\..\x.shp",
            r"in_memoryX\..\..\x.shp",
            r"in_memory\..\..\x.shp",
            "evil.shp",
            r"proyek.gdb\batas_desa",
            "hasil.GPKG",
            // N3: extension-less relative paths that the runners absolutize against the caller cwd
            r"outputs\roads_buf",
            // `src` exists in the crate root, so the runners resolve this `/`-only arg (R1)
            "src/klip_desa",
            // N2: names the runners now absolutize must stay confined (superset invariant)
            "roads (1).shp",
            "a+b.shp",
            "./out (1)",
            r".\a+b",
            // R1 regressions: still confined after the `/` rule was narrowed
            r"D:hasil\out",
            "D:hasil/out",
            r"in_memory\..\..\evil.shp",
        ] {
            assert!(is_path_like_arg(s), "expected path-like: {s}");
            assert!(is_explicit_path_arg(s), "expected explicit path: {s}");
        }
    }

    #[test]
    fn slash_only_args_need_an_existing_parent_folder_r1() {
        let base = tempfile::tempdir().unwrap();
        assert!(!runner_treats_as_relative_path(
            "hasil/klip_desa",
            Some(base.path())
        ));
        std::fs::create_dir(base.path().join("hasil")).unwrap();
        for s in [
            "hasil/klip_desa",
            // normpath drops the trailing `/` and `.`: the parent is the base folder itself
            "hasil/",
            "hasil/.",
            r"outputs\roads_buf",
        ] {
            assert!(
                runner_treats_as_relative_path(s, Some(base.path())),
                "expected runner path: {s}"
            );
        }
        // Without a known base folder every `/` arg stays confined (superset invariant).
        assert!(runner_treats_as_relative_path("POP/AREA", None));
    }

    #[test]
    fn layer_names_are_not_paths_even_if_a_file_exists_n5() {
        // `cargo test` runs in the crate root, where `Cargo.toml` exists (no GIS extension).
        assert!(Path::new("Cargo.toml").exists());
        assert!(
            is_path_like_arg("Cargo.toml"),
            "gp args keep the exists fallback"
        );
        assert!(
            !is_explicit_path_arg("Cargo.toml"),
            "a layer name must not become a path just because a file exists"
        );
        for s in ["Jalan", "Batas Desa", "roads (1)"] {
            assert!(!is_explicit_path_arg(s), "expected layer name: {s}");
        }
        let abs = std::env::current_dir().unwrap().join("Cargo.toml");
        assert!(is_explicit_path_arg(&abs.to_string_lossy()));
    }

    #[test]
    fn expression_args_are_not_paths() {
        for s in [
            "!POP! / !AREA!",
            "NAME = 'A/B'",
            "1/1/2020",
            "Shape_Area > 5",
            "10 Meters",
            r"in_memory\tmp_buf",
            "memory/tmp_buf",
            "https://example.com/a.shp",
            "PYTHON3",
            "#",
            // R1: keywords and values with `/` that the runners pass through unchanged
            "POP/AREA",
            "ALL/NONE",
            "12/25/2020 10:30:00",
            "Shape_Area [m2]/x",
        ] {
            assert!(!is_path_like_arg(s), "expected NOT path-like: {s}");
        }
    }

    #[test]
    fn csv_path_tokens_strip_weights_but_keep_drives() {
        assert_eq!(
            csv_path_tokens(r"C:\a.tif:0.4, D:\b.tif:0.6 ,, c.tif"),
            vec![r"C:\a.tif", r"D:\b.tif", "c.tif"]
        );
    }

    #[test]
    fn test_parse_dms_or_decimal() {
        let lat = parse_dms_or_decimal(r#"7°00'12"S"#).unwrap();
        assert!((lat - (-7.0033333)).abs() < 1e-5, "got {lat}");

        let lon = parse_dms_or_decimal(r#"110°24'30"E"#).unwrap();
        assert!((lon - 110.4083333).abs() < 1e-5, "got {lon}");

        let indo_ls = parse_dms_or_decimal(r#"6° 58' 30" LS"#).unwrap();
        assert!((indo_ls - (-6.975)).abs() < 1e-5, "got {indo_ls}");

        let indo_bt = parse_dms_or_decimal(r#"110° 25' 12" BT"#).unwrap();
        assert!((indo_bt - 110.42).abs() < 1e-5, "got {indo_bt}");

        let space_dms = parse_dms_or_decimal("7 30 00 S").unwrap();
        assert!((space_dms - (-7.5)).abs() < 1e-5, "got {space_dms}");

        let plain = parse_dms_or_decimal("-6.98765").unwrap();
        assert!((plain - (-6.98765)).abs() < 1e-9);

        assert!(parse_dms_or_decimal("not_a_coord").is_none());
    }

    #[test]
    fn test_sanitize_gis_name() {
        assert_eq!(sanitize_gis_name("Batas Desa 2024"), "batas_desa_2024");
        assert_eq!(
            sanitize_gis_name("01-Jalan Utama (Fix)!.shp"),
            "l_01_jalan_utama_fix_shp"
        );
        assert_eq!(sanitize_gis_name("sungai__utama"), "sungai_utama");
        assert_eq!(sanitize_gis_name("___"), "layer");
        assert_eq!(sanitize_gis_name("2025_dem"), "l_2025_dem");
    }

    #[test]
    fn test_is_gis_safe_name() {
        assert!(is_gis_safe_name("batas_desa_2024"));
        assert!(!is_gis_safe_name("Batas Desa"));
        assert!(!is_gis_safe_name("01_jalan"));
        assert!(!is_gis_safe_name("jalan__utama"));
        assert!(!is_gis_safe_name("jalan-utama"));
    }
}
