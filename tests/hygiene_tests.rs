use std::fs;
use std::process::Command;
use tempfile::tempdir;

fn geokit_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_geokit"))
}

#[test]
fn test_audit_organize_sanitize_clean_workflow() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // Create a messy shapefile bundle (with spaces & uppercase)
    fs::write(root.join("01 Batas Desa.shp"), b"shp").unwrap();
    fs::write(root.join("01 Batas Desa.shx"), b"shx").unwrap();
    fs::write(root.join("01 Batas Desa.dbf"), b"dbf").unwrap();
    fs::write(root.join("01 Batas Desa.prj"), b"prj").unwrap();
    fs::write(root.join("01 Batas Desa.shp.xml"), b"xml").unwrap();

    // Create a raster + sidecar
    fs::write(root.join("DEM Wilayah.tif"), b"tif").unwrap();
    fs::write(root.join("DEM Wilayah.tfw"), b"tfw").unwrap();

    // Create a File Geodatabase folder with an internal .lock file
    let gdb = root.join("Data Proyek.gdb");
    fs::create_dir(&gdb).unwrap();
    fs::write(gdb.join("a00000001.gdbtable"), b"table").unwrap();
    fs::write(gdb.join("a00000001.lock"), b"lock").unwrap();

    // 1. Audit JSON
    let audit_out = geokit_bin()
        .args(["audit", root.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(audit_out.status.success());
    let audit_json: serde_json::Value = serde_json::from_slice(&audit_out.stdout).unwrap();
    assert_eq!(audit_json["datasets"].as_array().unwrap().len(), 3);
    assert_eq!(audit_json["lock_files"].as_array().unwrap().len(), 1);

    // 2. Sanitize (actual run)
    let san_out = geokit_bin()
        .args(["sanitize", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(san_out.status.success());
    assert!(root.join("l_01_batas_desa.shp").exists());
    assert!(root.join("l_01_batas_desa.dbf").exists());
    assert!(root.join("l_01_batas_desa.shp.xml").exists());
    assert!(root.join("dem_wilayah.tif").exists());
    assert!(root.join("dem_wilayah.tfw").exists());
    assert!(root.join("data_proyek.gdb").is_dir());

    // 3. Organize
    let org_out = geokit_bin()
        .args(["organize", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(org_out.status.success());
    assert!(root.join("01_Vector").join("l_01_batas_desa.shp").exists());
    assert!(root.join("01_Vector").join("l_01_batas_desa.dbf").exists());
    assert!(root.join("02_Raster").join("dem_wilayah.tif").exists());
    assert!(root.join("02_Raster").join("dem_wilayah.tfw").exists());
    assert!(root.join("03_Geodatabase").join("data_proyek.gdb").is_dir());

    // 4. Clean: default Safe Mode protects .gdb internal .lock files!
    let gdb_lock = root
        .join("03_Geodatabase")
        .join("data_proyek.gdb")
        .join("a00000001.lock");
    let loose_tmp = root.join("scratch.tmp");
    fs::write(&loose_tmp, b"tmp").unwrap();

    let clean_safe = geokit_bin()
        .args(["clean", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(clean_safe.status.success());
    assert!(!loose_tmp.exists(), "loose .tmp must be cleaned");
    assert!(
        gdb_lock.exists(),
        "default clean must NOT delete .lock inside .gdb without --include-gdb-locks"
    );

    // Explicit --include-gdb-locks removes .gdb lock while preserving .gdbtable
    let clean_gdb = geokit_bin()
        .args(["clean", root.to_str().unwrap(), "--include-gdb-locks"])
        .output()
        .unwrap();
    assert!(clean_gdb.status.success());
    assert!(!gdb_lock.exists());
    // Ensure gdb internal table was untouched
    assert!(root
        .join("03_Geodatabase")
        .join("data_proyek.gdb")
        .join("a00000001.gdbtable")
        .exists());
}

#[test]
fn test_init_and_custom_config_organize() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let init_out = geokit_bin()
        .args(["init", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(init_out.status.success());
    let cfg_path = root.join("geokit.toml");
    assert!(cfg_path.is_file());

    fs::write(
        &cfg_path,
        r#"
[folders]
vector = "SHP_Data"
raster = "IMG_Data"
"#,
    )
    .unwrap();

    fs::write(root.join("sungai.shp"), b"shp").unwrap();
    fs::write(root.join("sungai.dbf"), b"dbf").unwrap();
    fs::write(root.join("dem.tif"), b"tif").unwrap();

    let org_out = geokit_bin()
        .args(["organize", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(org_out.status.success());
    assert!(root.join("SHP_Data").join("sungai.shp").exists());
    assert!(root.join("SHP_Data").join("sungai.dbf").exists());
    assert!(root.join("IMG_Data").join("dem.tif").exists());
}

#[test]
fn test_mcp_server_stdio_handshake_and_tools() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = geokit_bin()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"geokit_doctor","arguments":{{}}}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":4,"method":"prompts/list","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":5,"method":"prompts/get","params":{{"name":"peta_kerawanan","arguments":{{"folder":"D:\\Proyek"}}}}}}"#
        )
        .unwrap();
    });

    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(output.status.success());

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout_str
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 5);

    let init_resp: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "geokit");

    let list_resp: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 28);

    let call_resp: serde_json::Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(call_resp["result"]["isError"], false);

    let prompts_resp: serde_json::Value = serde_json::from_str(lines[3]).unwrap();
    let prompts = prompts_resp["result"]["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 3);

    let prompt_get: serde_json::Value = serde_json::from_str(lines[4]).unwrap();
    let prompt_text = prompt_get["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(prompt_text.contains("D:\\Proyek"));
    assert!(prompt_text.contains("classify"));
}

#[test]
fn test_organize_ignores_plain_json_but_moves_geojson() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::write(root.join("package.json"), b"{}").unwrap();
    fs::write(root.join("batas.geojson"), b"{}").unwrap();

    let org_out = geokit_bin()
        .args(["organize", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(org_out.status.success());

    // Plain .json must remain untouched in root
    assert!(root.join("package.json").exists());
    assert!(!root.join("01_Vector").join("package.json").exists());
    // .geojson must be organized into 01_Vector
    assert!(root.join("01_Vector").join("batas.geojson").exists());
}

#[test]
fn test_toolbox_create_and_pipeline_run() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. Generate a ModelBuilder-ready Python Toolbox (.pyt)
    let pyt = root.join("DAS_Tools.pyt");
    let tb_out = geokit_bin()
        .args([
            "toolbox",
            "create",
            "GeoKit_DAS",
            "--out",
            pyt.to_str().unwrap(),
            "--template",
            "das",
        ])
        .output()
        .unwrap();
    assert!(tb_out.status.success());
    let pyt_content = fs::read_to_string(&pyt).unwrap();
    assert!(pyt_content.contains("class Toolbox"));
    assert!(pyt_content.contains("DelineateWatershedTool"));

    // 2. Generate and dry-run + execute a declarative pipeline.toml
    let pipe = root.join("pipeline.toml");
    let init_out = geokit_bin()
        .args(["pipeline", "init", "--out", pipe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(init_out.status.success());
    assert!(pipe.is_file());

    let dry_out = geokit_bin()
        .args(["pipeline", "run", pipe.to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    assert!(dry_out.status.success());

    let exec_out = geokit_bin()
        .current_dir(root)
        .args(["pipeline", "run", pipe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(exec_out.status.success());
}

#[test]
fn test_report_markdown_html_and_json() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::write(root.join("batas_desa.shp"), b"shp").unwrap();
    fs::write(root.join("batas_desa.shx"), b"shx").unwrap();
    fs::write(root.join("batas_desa.dbf"), b"dbf").unwrap();
    fs::write(root.join("batas_desa.prj"), b"prj").unwrap();
    fs::write(root.join("dem_kendal.tif"), b"tif").unwrap();

    let md_path = root.join("inventory.md");
    let html_path = root.join("inventory.html");
    let json_path = root.join("inventory.json");

    let md_out = geokit_bin()
        .args([
            "report",
            root.to_str().unwrap(),
            "--out",
            md_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(md_out.status.success());
    let md = fs::read_to_string(&md_path).unwrap();
    assert!(md.contains("batas_desa.shp"));
    assert!(md.contains("dem_kendal.tif"));

    let html_out = geokit_bin()
        .args([
            "report",
            root.to_str().unwrap(),
            "--out",
            html_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(html_out.status.success());
    let html = fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("<html"));
    assert!(html.contains("batas_desa.shp"));

    let json_out = geokit_bin()
        .args([
            "report",
            root.to_str().unwrap(),
            "--out",
            json_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(json_out.status.success());
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
    assert!(parsed["datasets"].as_array().unwrap().len() >= 2);
}

#[test]
fn test_gp_summary_and_webmap_native() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let geojson_path = root.join("kerawanan.geojson");
    let sample = r#"{
      "type": "FeatureCollection",
      "features": [
        {
          "type": "Feature",
          "properties": { "KELAS": "Rendah", "AREA_HA": 120.5 },
          "geometry": { "type": "Polygon", "coordinates": [[[110.1,-7.0],[110.2,-7.0],[110.2,-6.9],[110.1,-6.9],[110.1,-7.0]]] }
        },
        {
          "type": "Feature",
          "properties": { "KELAS": "Tinggi", "AREA_HA": 279.5 },
          "geometry": { "type": "Polygon", "coordinates": [[[110.2,-7.0],[110.3,-7.0],[110.3,-6.9],[110.2,-6.9],[110.2,-7.0]]] }
        }
      ]
    }"#;
    fs::write(&geojson_path, sample).unwrap();

    let md_out = root.join("rekap.md");
    let sum_res = geokit_bin()
        .args([
            "gp",
            "summary",
            geojson_path.to_str().unwrap(),
            "--group-by",
            "KELAS",
            "--out",
            md_out.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        sum_res.status.success(),
        "summary stderr: {}",
        String::from_utf8_lossy(&sum_res.stderr)
    );
    let sum_json: serde_json::Value =
        serde_json::from_slice(&sum_res.stdout).expect("valid summary JSON");
    assert_eq!(sum_json["total_features"], 2);
    assert_eq!(sum_json["total_area"], 400.0);
    let md_text = fs::read_to_string(&md_out).unwrap();
    assert!(md_text.contains("Rendah"));
    assert!(md_text.contains("Tinggi"));
    assert!(md_text.contains("400.00"));

    let html_out = root.join("peta.html");
    let wm_res = geokit_bin()
        .args([
            "webmap",
            geojson_path.to_str().unwrap(),
            "--field",
            "KELAS",
            "--title",
            "Uji WebMap",
            "--out",
            html_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        wm_res.status.success(),
        "webmap stderr: {}",
        String::from_utf8_lossy(&wm_res.stderr)
    );
    let html_text = fs::read_to_string(&html_out).unwrap();
    assert!(html_text.contains("leaflet"));
    assert!(html_text.contains("Uji WebMap"));
    assert!(html_text.contains("Tinggi"));
}

#[test]
fn test_install_pro_bridge_extracts_script_and_pyt() {
    let dir = tempdir().unwrap();
    let out_dir = dir.path().join("pro_bridge");

    let res = geokit_bin()
        .args([
            "live",
            "install-pro-bridge",
            "--out",
            out_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "install-pro-bridge stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    let py_path = out_dir.join("geokit_pro_bridge.py");
    let pyt_path = out_dir.join("GeoKit_Live_Bridge.pyt");
    assert!(py_path.is_file(), "geokit_pro_bridge.py missing");
    assert!(pyt_path.is_file(), "GeoKit_Live_Bridge.pyt missing");
    let layout_path = out_dir.join("geokit_pro_layout.py");
    let layout_src = fs::read_to_string(&layout_path).expect("geokit_pro_layout.py missing");
    assert!(layout_src.contains("def build_perkabig_layout("));

    let py_src = fs::read_to_string(&py_path).unwrap();
    assert!(py_src.contains("def start_bridge("));
    assert!(py_src.contains("ArcGISProject"));

    let pyt_src = fs::read_to_string(&pyt_path).unwrap();
    assert!(pyt_src.contains("StartGeoKitBridge"));
    assert!(pyt_src.contains("StopGeoKitBridge"));
}

#[test]
fn test_daemon_status_json_offline() {
    let res = geokit_bin()
        .args(["daemon", "status", "--json"])
        .env("GEOKIT_ARCMAP_DAEMON_PORT", "19878")
        .env("GEOKIT_ARCPY_DAEMON_PORT", "19879")
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "daemon status stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&res.stdout).expect("valid daemon status JSON");
    assert_eq!(parsed["arcmap"]["port"], 19878);
    assert_eq!(parsed["arcmap"]["running"], false);
    assert_eq!(parsed["arcgis"]["port"], 19879);
    assert_eq!(parsed["arcgis"]["running"], false);
}

#[test]
fn test_webmap_and_gp_summary_escape_xss_payloads() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let geojson_path = root.join("xss.geojson");
    let sample = r#"{
      "type": "FeatureCollection",
      "features": [
        {
          "type": "Feature",
          "properties": {
            "KELAS": "</script><img src=x onerror=alert(1)>",
            "NOTE": "<b>evil</b>",
            "AREA_HA": 42.5
          },
          "geometry": {
            "type": "Polygon",
            "coordinates": [[[110,-7],[111,-7],[111,-6],[110,-6],[110,-7]]]
          }
        }
      ]
    }"#;
    fs::write(&geojson_path, sample).unwrap();

    // 1. WebMap HTML escaping & script-tag breakout guard
    let wm_out = root.join("xss_map.html");
    let wm_res = geokit_bin()
        .args([
            "webmap",
            geojson_path.to_str().unwrap(),
            "--field",
            "KELAS",
            "--title",
            "Test </script><script>alert(2)</script>",
            "--out",
            wm_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        wm_res.status.success(),
        "webmap stderr: {}",
        String::from_utf8_lossy(&wm_res.stderr)
    );
    let wm_html = fs::read_to_string(&wm_out).unwrap();
    assert!(
        !wm_html.contains("</script><script>alert(2)"),
        "raw title script breakout must be escaped"
    );
    assert!(
        !wm_html.contains("</script><img src=x"),
        "raw JSON </script> breakout must be escaped"
    );
    assert!(wm_html.contains("<\\/script>"));
    assert!(wm_html.contains("function escHtml("));

    // 2. gp summary HTML escaping
    let sum_out = root.join("xss_summary.html");
    let sum_res = geokit_bin()
        .args([
            "gp",
            "summary",
            geojson_path.to_str().unwrap(),
            "--group-by",
            "KELAS",
            "--out",
            sum_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        sum_res.status.success(),
        "gp summary stderr: {}",
        String::from_utf8_lossy(&sum_res.stderr)
    );
    let sum_html = fs::read_to_string(&sum_out).unwrap();
    assert!(
        !sum_html.contains("<img src=x onerror=alert(1)>"),
        "raw HTML payload must be escaped in gp summary HTML"
    );
    assert!(sum_html.contains("&lt;img src=x onerror=alert(1)&gt;"));
}

#[test]
fn test_fetch_osm_safe_mode_refuses_overwrite_without_flag() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let existing = root.join("osm_road.geojson");
    fs::write(&existing, r#"{"sentinel":"keep-me"}"#).unwrap();

    let res = geokit_bin()
        .args([
            "fetch",
            "osm",
            "--bbox",
            "110.1,-7.05,110.2,-6.95",
            "--layers",
            "road",
            "--out",
            root.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !res.status.success(),
        "Safe Mode must refuse to overwrite existing osm_road.geojson without --overwrite"
    );
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        stderr.contains("Output already exists"),
        "unexpected stderr: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&existing).unwrap(),
        r#"{"sentinel":"keep-me"}"#
    );
}

#[test]
fn test_clean_blocks_protected_root_and_workspace_confinement() {
    let root_path = if cfg!(windows) { r"C:\" } else { "/" };
    let res_root = geokit_bin().args(["clean", root_path]).output().unwrap();
    assert!(!res_root.status.success());
    let stderr_root = String::from_utf8_lossy(&res_root.stderr);
    assert!(
        stderr_root.contains("filesystem root"),
        "expected root block error, got: {stderr_root}"
    );

    let allowed = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let res_outside = geokit_bin()
        .args(["clean", outside.path().to_str().unwrap()])
        .env("GEOKIT_WORKSPACE_ROOT", allowed.path())
        .output()
        .unwrap();
    assert!(!res_outside.status.success());
    let stderr_out = String::from_utf8_lossy(&res_outside.stderr);
    assert!(
        stderr_out.contains("GEOKIT_WORKSPACE_ROOT"),
        "expected confinement error, got: {stderr_out}"
    );
}

#[test]
fn test_fetch_bbox_validation_and_dem_tile_cap() {
    let dir = tempdir().unwrap();
    let out_s = dir.path().to_str().unwrap();

    // Malformed token must fail (never silently skipped!)
    let bad_tok = geokit_bin()
        .args(["fetch", "osm", "--bbox", "110,bad,111,-6", "--out", out_s])
        .output()
        .unwrap();
    assert!(!bad_tok.status.success());

    // Inverted min/max must fail
    let inv = geokit_bin()
        .args(["fetch", "osm", "--bbox", "111,-6,110,-7", "--out", out_s])
        .output()
        .unwrap();
    assert!(!inv.status.success());

    // Out-of-WGS84-range must fail
    let oor = geokit_bin()
        .args(["fetch", "osm", "--bbox", "200,-7,201,-6", "--out", out_s])
        .output()
        .unwrap();
    assert!(!oor.status.success());

    // Huge DEM bbox exceeding --max-tiles must fail fast offline
    let huge = geokit_bin()
        .args([
            "fetch",
            "dem",
            "--bbox",
            "100,-10,120,5",
            "--max-tiles",
            "4",
            "--out",
            out_s,
        ])
        .output()
        .unwrap();
    assert!(!huge.status.success());
    let stderr = String::from_utf8_lossy(&huge.stderr);
    assert!(
        stderr.contains("exceeding --max-tiles"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn test_mcp_readonly_mode_blocks_mutating_and_allows_readonly() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = tempdir().unwrap();
    let root_json = serde_json::to_string(dir.path().to_str().unwrap()).unwrap();

    let mut child = geokit_bin()
        .arg("mcp")
        .env("GEOKIT_MCP_READONLY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"geokit_doctor","arguments":{{}}}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"geokit_clean","arguments":{{"path":{root_json}}}}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"geokit_clean","arguments":{{"path":{root_json},"dry_run":true}}}}}}"#
        )
        .unwrap();
    });

    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(output.status.success());

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout_str
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 3);

    let r1: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(r1["result"]["isError"], false);

    let r2: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(r2["result"]["isError"], true);
    assert!(r2["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("GEOKIT_MCP_READONLY"));

    let r3: serde_json::Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(r3["result"]["isError"], false);
}

#[test]
fn test_doctor_json_reports_version_and_bridges() {
    let res = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    assert!(res.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&res.stdout).expect("valid doctor JSON");
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
    assert!(parsed["bridges"]["live_bridge_port"].as_u64().is_some());
    assert!(parsed["bridges"]["arcmap_daemon_port"].as_u64().is_some());
    assert!(parsed["bridges"]["arcgis_daemon_port"].as_u64().is_some());
}

#[test]
fn test_mcp_tools_schema_contract_integrity() {
    use std::collections::HashSet;
    use std::io::Write;
    use std::process::Stdio;

    let mut child = geokit_bin()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{{}}}}"#
        )
        .unwrap();
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(output.status.success());

    let line = String::from_utf8_lossy(&output.stdout);
    let resp: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 28);

    let mut seen_names = HashSet::new();
    for tool in tools {
        let name = tool["name"].as_str().expect("tool name");
        assert!(
            seen_names.insert(name.to_string()),
            "duplicate MCP tool: {name}"
        );
        assert!(
            !tool["description"].as_str().unwrap_or("").is_empty(),
            "empty description on {name}"
        );
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "invalid schema type on {name}");
        let props = schema["properties"].as_object().expect("properties object");
        if let Some(req) = schema.get("required").and_then(|v| v.as_array()) {
            for r in req {
                let rk = r.as_str().unwrap();
                assert!(
                    props.contains_key(rk),
                    "MCP tool {name} requires '{rk}' which is missing from properties"
                );
            }
        }
    }
}

#[test]
fn test_golden_gdal_project_safe_mode_and_roundtrip() {
    // Only run end-to-end GDAL round-trip when GDAL/ogr2ogr is available (e.g. CI Ubuntu & local QGIS)
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    assert!(doc.status.success());
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    if doc_json["gdal"]["ogr2ogr"].is_null() {
        return;
    }

    let dir = tempdir().unwrap();
    let root = dir.path();
    let src_gj = root.join("golden_square.geojson");
    let sample = r#"{
      "type": "FeatureCollection",
      "features": [
        {
          "type": "Feature",
          "properties": { "KELAS": "Sedang", "AREA_HA": 100.0 },
          "geometry": {
            "type": "Polygon",
            "coordinates": [[[110.20, -7.00], [110.21, -7.00], [110.21, -6.99], [110.20, -6.99], [110.20, -7.00]]]
          }
        }
      ]
    }"#;
    fs::write(&src_gj, sample).unwrap();

    // 1. Reproject WGS84 -> UTM 49S (EPSG:32749) into Shapefile via GDAL
    let utm_shp = root.join("golden_utm49s.shp");
    let proj_ok = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "project",
            src_gj.to_str().unwrap(),
            "--epsg",
            "32749",
            "--out",
            utm_shp.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        proj_ok.status.success(),
        "GDAL project failed: {}",
        String::from_utf8_lossy(&proj_ok.stderr)
    );
    assert!(utm_shp.is_file());
    assert!(root.join("golden_utm49s.prj").is_file());

    // 2. Safe Mode: re-running WITHOUT --overwrite MUST fail cleanly
    let proj_dup = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "project",
            src_gj.to_str().unwrap(),
            "--epsg",
            "32749",
            "--out",
            utm_shp.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !proj_dup.status.success(),
        "GDAL Safe Mode must refuse overwriting existing shapefile without --overwrite"
    );

    // 3. Re-running WITH --overwrite succeeds
    let proj_ow = geokit_bin()
        .args([
            "--overwrite",
            "--engine",
            "gdal",
            "gp",
            "project",
            src_gj.to_str().unwrap(),
            "--epsg",
            "32749",
            "--out",
            utm_shp.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        proj_ow.status.success(),
        "GDAL --overwrite failed: {}",
        String::from_utf8_lossy(&proj_ow.stderr)
    );

    // 4. Round-trip SHP -> GeoJSON via GDAL and verify native gp summary preserves attributes
    let rt_gj = root.join("roundtrip.geojson");
    let conv_ok = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "convert",
            utm_shp.to_str().unwrap(),
            "--to",
            "geojson",
            "--out",
            rt_gj.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        conv_ok.status.success(),
        "GDAL convert failed: {}",
        String::from_utf8_lossy(&conv_ok.stderr)
    );
    let sum = geokit_bin()
        .args([
            "gp",
            "summary",
            rt_gj.to_str().unwrap(),
            "--group-by",
            "KELAS",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(sum.status.success());
    let sum_json: serde_json::Value = serde_json::from_slice(&sum.stdout).unwrap();
    assert_eq!(sum_json["total_features"], 1);
    assert_eq!(sum_json["total_area"], 100.0);
}

#[test]
fn test_webmap_klhk_23_class_preset_embedded() {
    let dir = tempdir().unwrap();
    let gj = dir.path().join("tutupan.geojson");
    fs::write(
        &gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"TUTUPAN":"Hutan Lahan Kering Primer","AREA_HA":50.0},"geometry":{"type":"Polygon","coordinates":[[[110.1,-7.0],[110.2,-7.0],[110.2,-6.9],[110.1,-6.9],[110.1,-7.0]]]}}]}"#,
    )
    .unwrap();
    let html_out = dir.path().join("klhk_map.html");
    let res = geokit_bin()
        .args([
            "webmap",
            gj.to_str().unwrap(),
            "--field",
            "TUTUPAN",
            "--preset",
            "klhk",
            "--out",
            html_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(res.status.success());
    let html = fs::read_to_string(&html_out).unwrap();
    assert!(html.contains("KLHK_RULES"));
    assert!(html.contains("#00441B"));
    assert!(html.contains("hutan lahan kering primer"));
}

#[test]
fn test_gp_export_table_native_csv_and_safe_mode() {
    let dir = tempdir().unwrap();
    let gj = dir.path().join("desa.geojson");
    fs::write(
        &gj,
        r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": { "DESA": "Mekar, Jaya", "AREA_HA": 125.5 },
              "geometry": { "type": "Point", "coordinates": [110.2, -7.0] }
            },
            {
              "type": "Feature",
              "properties": { "DESA": "Sari \"Utara\"", "AREA_HA": 80.0 },
              "geometry": { "type": "Point", "coordinates": [110.3, -7.0] }
            }
          ]
        }"#,
    )
    .unwrap();

    let csv_out = dir.path().join("desa.csv");
    let res = geokit_bin()
        .args([
            "gp",
            "export-table",
            gj.to_str().unwrap(),
            "--out",
            csv_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "export-table stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let csv = fs::read_to_string(&csv_out).unwrap();
    assert!(csv.contains("\"Mekar, Jaya\""));
    assert!(csv.contains("\"Sari \"\"Utara\"\"\""));
    assert!(csv.contains("125.5"));

    // Safe Mode must refuse overwrite without --overwrite
    let dup = geokit_bin()
        .args([
            "gp",
            "export-table",
            gj.to_str().unwrap(),
            "--out",
            csv_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!dup.status.success());
}

#[test]
fn test_gdal_select_flatten_explode_and_split() {
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    if doc_json["gdal"]["ogr2ogr"].is_null() {
        return;
    }

    let dir = tempdir().unwrap();
    let root = dir.path();
    let src_gj = root.join("wilayah.geojson");
    fs::write(
        &src_gj,
        r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": { "WILAYAH": "Kota A", "SKOR": 5 },
              "geometry": {
                "type": "MultiPolygon",
                "coordinates": [
                  [[[110.10, -7.00, 12.0], [110.12, -7.00, 12.0], [110.12, -6.98, 12.0], [110.10, -6.98, 12.0], [110.10, -7.00, 12.0]]],
                  [[[110.15, -7.00, 15.0], [110.17, -7.00, 15.0], [110.17, -6.98, 15.0], [110.15, -6.98, 15.0], [110.15, -7.00, 15.0]]]
                ]
              }
            },
            {
              "type": "Feature",
              "properties": { "WILAYAH": "Kota B", "SKOR": 2 },
              "geometry": {
                "type": "Polygon",
                "coordinates": [[[110.20, -7.00, 5.0], [110.22, -7.00, 5.0], [110.22, -6.98, 5.0], [110.20, -6.98, 5.0], [110.20, -7.00, 5.0]]]
              }
            }
          ]
        }"#,
    )
    .unwrap();

    // 1. Select by SQL WHERE
    let sel_out = root.join("kota_a_only.geojson");
    let r_sel = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "select",
            src_gj.to_str().unwrap(),
            "--where",
            "SKOR >= 4",
            "--out",
            sel_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        r_sel.status.success(),
        "select stderr: {}",
        String::from_utf8_lossy(&r_sel.stderr)
    );
    let sel_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&sel_out).unwrap()).unwrap();
    assert_eq!(sel_val["features"].as_array().unwrap().len(), 1);

    // 2. Flatten 2D (Drop Z)
    let flat_out = root.join("flat_2d.geojson");
    let r_flat = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "flatten-2d",
            src_gj.to_str().unwrap(),
            "--out",
            flat_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        r_flat.status.success(),
        "flatten-2d stderr: {}",
        String::from_utf8_lossy(&r_flat.stderr)
    );
    let flat_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&flat_out).unwrap()).unwrap();
    let first_pt = &flat_val["features"][0]["geometry"]["coordinates"][0][0][0];
    assert_eq!(
        first_pt.as_array().unwrap().len(),
        2,
        "Z coordinate must be stripped"
    );

    // 3. Explode MultiPolygon -> Singlepart (2 original features -> 3 singlepart polygons!)
    let exp_out = root.join("exploded.geojson");
    let r_exp = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "explode",
            flat_out.to_str().unwrap(),
            "--out",
            exp_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        r_exp.status.success(),
        "explode stderr: {}",
        String::from_utf8_lossy(&r_exp.stderr)
    );
    let exp_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&exp_out).unwrap()).unwrap();
    assert_eq!(exp_val["features"].as_array().unwrap().len(), 3);

    // 4. Split by WILAYAH -> kota_a.shp + kota_b.shp
    let split_dir = root.join("by_wilayah");
    let r_split = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "split",
            flat_out.to_str().unwrap(),
            "--field",
            "WILAYAH",
            "--out",
            split_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        r_split.status.success(),
        "split stderr: {}",
        String::from_utf8_lossy(&r_split.stderr)
    );
    assert!(split_dir.join("kota_a.shp").is_file());
    assert!(split_dir.join("kota_b.shp").is_file());
}

#[test]
fn test_gdal_xy2shp_dms_and_gpx_convert() {
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    if doc_json["gdal"]["ogr2ogr"].is_null() {
        return;
    }

    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. CSV with DMS coordinates (English + Indonesian LS/BT) -> GeoJSON via xy2shp
    let csv_path = root.join("stasiun_dms.csv");
    fs::write(
        &csv_path,
        "NAMA,LON,LAT,CH_MM\n\
         Stasiun A,\"110°24'30\"\"E\",\"7°00'12\"\"S\",2450\n\
         Stasiun B,\"110° 25' 12\"\" BT\",\"6° 58' 30\"\" LS\",2100\n",
    )
    .unwrap();

    let pts_gj = root.join("stasiun.geojson");
    let r_xy = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "xy2shp",
            csv_path.to_str().unwrap(),
            "--x-field",
            "LON",
            "--y-field",
            "LAT",
            "--epsg",
            "4326",
            "--out",
            pts_gj.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        r_xy.status.success(),
        "xy2shp DMS stderr: {}",
        String::from_utf8_lossy(&r_xy.stderr)
    );
    let gj_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&pts_gj).unwrap()).unwrap();
    let feats = gj_val["features"].as_array().unwrap();
    assert_eq!(feats.len(), 2);
    let c0 = feats[0]["geometry"]["coordinates"].as_array().unwrap();
    assert!((c0[0].as_f64().unwrap() - 110.4083333).abs() < 1e-4);
    assert!((c0[1].as_f64().unwrap() - (-7.0033333)).abs() < 1e-4);
    let c1 = feats[1]["geometry"]["coordinates"].as_array().unwrap();
    assert!((c1[0].as_f64().unwrap() - 110.42).abs() < 1e-4);
    assert!((c1[1].as_f64().unwrap() - (-6.975)).abs() < 1e-4);

    // 2. GPX waypoints -> GeoJSON via `gp convert`
    let gpx_path = root.join("survey_gps.gpx");
    fs::write(
        &gpx_path,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1" creator="GeoKitTest" xmlns="http://www.topografix.com/GPX/1/1">
  <wpt lat="-7.0123" lon="110.4150"><name>BM-01</name></wpt>
  <wpt lat="-7.0250" lon="110.4320"><name>BM-02</name></wpt>
</gpx>"#,
    )
    .unwrap();

    let gpx_gj = root.join("survey_gps.geojson");
    let r_gpx = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "gp",
            "convert",
            gpx_path.to_str().unwrap(),
            "--to",
            "geojson",
            "--out",
            gpx_gj.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        r_gpx.status.success(),
        "gpx convert stderr: {}",
        String::from_utf8_lossy(&r_gpx.stderr)
    );
    let gpx_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&gpx_gj).unwrap()).unwrap();
    assert_eq!(gpx_val["features"].as_array().unwrap().len(), 2);
}

#[test]
fn test_pipeline_resume_and_run_log() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let pipe = root.join("resume_test.toml");
    // Step 1 succeeds (doctor), Step 2 fails because target folder doesn't exist yet
    let missing_dir = root.join("created_later");
    let missing_s = missing_dir.to_str().unwrap().replace('\\', "/");
    fs::write(
        &pipe,
        format!(
            "name = \"Resume Test\"\n\
             [[steps]]\n\
             name = \"Check doctor\"\n\
             args = [\"doctor\", \"--json\"]\n\
             [[steps]]\n\
             name = \"Audit target\"\n\
             args = [\"audit\", \"{missing_s}\"]\n"
        ),
    )
    .unwrap();

    // First run: step 1 succeeds, step 2 fails -> checkpoint state file must persist
    let r1 = geokit_bin()
        .args(["pipeline", "run", pipe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!r1.status.success());
    let state_file = root.join("resume_test.toml.state.json");
    assert!(
        state_file.is_file(),
        "state checkpoint must be written on failure"
    );

    // Fix the missing folder and run with --resume -> step 1 skipped, step 2 succeeds, state file cleaned up
    fs::create_dir_all(&missing_dir).unwrap();
    let r2 = geokit_bin()
        .args(["pipeline", "run", pipe.to_str().unwrap(), "--resume"])
        .output()
        .unwrap();
    assert!(
        r2.status.success(),
        "resume stderr: {}",
        String::from_utf8_lossy(&r2.stderr)
    );
    let out2 = String::from_utf8_lossy(&r2.stdout);
    assert!(
        out2.contains("SKIP"),
        "step 1 should be skipped on --resume: {out2}"
    );
    assert!(
        !state_file.exists(),
        "state file must be removed once pipeline completes"
    );

    let has_log = fs::read_dir(root)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("pipeline-run-"));
    assert!(has_log, "pipeline-run-<ts>.log must be created");
}

#[test]
fn test_gdal_raster_georef_with_rmse_report() {
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    if doc_json["gdal"]["gdal_translate"].is_null() || doc_json["gdal"]["gdalwarp"].is_null() {
        return;
    }

    let dir = tempdir().unwrap();
    let root = dir.path();

    // Write a tiny 4x4 binary PGM (P5) image (natively supported by GDAL PNM driver)
    let pgm = root.join("scan.pgm");
    let mut pgm_bytes = b"P5\n4 4\n255\n".to_vec();
    pgm_bytes.extend_from_slice(&[
        10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160,
    ]);
    fs::write(&pgm, pgm_bytes).unwrap();

    // QGIS .points format GCPs (negative sourceY)
    let pts = root.join("scan.points");
    fs::write(
        &pts,
        "#CRS: EPSG:32749\n\
         mapX,mapY,sourceX,sourceY,enable\n\
         400000,9250000,0,0,1\n\
         400040,9250000,4,0,1\n\
         400000,9249960,0,-4,1\n\
         400040,9249960,4,-4,1\n",
    )
    .unwrap();

    let out_tif = root.join("scan_georef.tif");
    let rep_json = root.join("scan_rmse.json");
    let res = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "raster",
            "georef",
            pgm.to_str().unwrap(),
            "--gcp",
            pts.to_str().unwrap(),
            "--epsg",
            "32749",
            "--out",
            out_tif.to_str().unwrap(),
            "--report",
            rep_json.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "georef stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(out_tif.is_file());
    let rep: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&rep_json).unwrap()).unwrap();
    assert_eq!(rep["count"], 4);
    assert!(rep["total_rmse"].as_f64().unwrap() < 1e-6);
}

#[test]
fn test_raster_index_input_validation_and_gdal_composite_band_order() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // Multi-band-only index without --multiband must fail early (before any engine is spawned)
    let evi = geokit_bin()
        .args([
            "raster",
            "index",
            "--type",
            "evi",
            "--band-a",
            "a.tif",
            "--band-b",
            "b.tif",
            "--out",
            root.join("evi.tif").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!evi.status.success());
    assert!(String::from_utf8_lossy(&evi.stderr).contains("--multiband"));

    // Unknown sensor / preset are rejected with helpful messages
    let ppm = root.join("stack.ppm");
    let mut bytes = b"P6\n2 2\n255\n".to_vec();
    bytes.extend_from_slice(&[10, 100, 200, 20, 110, 210, 30, 120, 220, 40, 130, 230]);
    fs::write(&ppm, bytes).unwrap();
    let bad_sensor = geokit_bin()
        .args([
            "raster",
            "composite",
            ppm.to_str().unwrap(),
            "--sensor",
            "hubble",
            "--out",
            root.join("x.tif").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad_sensor.status.success());
    assert!(String::from_utf8_lossy(&bad_sensor.stderr).contains("Unknown sensor"));

    // Real GDAL composite: remap a 3-band stack so output band 1 == input band 3
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    let (Some(translate), Some(gdalinfo)) = (
        doc_json["gdal"]["gdal_translate"].as_str(),
        doc_json["gdal"]["gdalinfo"].as_str(),
    ) else {
        return;
    };
    let _ = translate;
    let out_tif = root.join("rgb.tif");
    let res = geokit_bin()
        .args([
            "--engine",
            "gdal",
            "raster",
            "composite",
            ppm.to_str().unwrap(),
            "--sensor",
            "landsat8",
            "--preset",
            "true-color",
            "--bands",
            "red=3,green=2,blue=1",
            "--out",
            out_tif.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "composite stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let info = std::process::Command::new(gdalinfo)
        .args(["-json", "-mm", out_tif.to_str().unwrap()])
        .output()
        .unwrap();
    let info_json: serde_json::Value = serde_json::from_slice(&info.stdout).unwrap();
    let bands = info_json["bands"].as_array().unwrap();
    assert_eq!(bands.len(), 3);
    assert_eq!(bands[0]["computedMin"].as_f64().unwrap(), 200.0);
    assert_eq!(bands[0]["computedMax"].as_f64().unwrap(), 230.0);
    assert_eq!(bands[2]["computedMin"].as_f64().unwrap(), 10.0);
}

#[test]
fn test_accuracy_cli_and_gp_change_preflight() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. Classified GeoJSON polygon -> geokit accuracy sample
    let poly_gj = root.join("classified.geojson");
    fs::write(
        &poly_gj,
        r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": { "KELAS": "Hutan" },
              "geometry": { "type": "Polygon", "coordinates": [[[110.0, -7.0], [110.05, -7.0], [110.05, -6.95], [110.0, -6.95], [110.0, -7.0]]] }
            },
            {
              "type": "Feature",
              "properties": { "KELAS": "Sawah" },
              "geometry": { "type": "Polygon", "coordinates": [[[110.06, -7.0], [110.10, -7.0], [110.10, -6.95], [110.06, -6.95], [110.06, -7.0]]] }
            }
          ]
        }"#,
    )
    .unwrap();

    let sample_dir = root.join("samples");
    let s_out = geokit_bin()
        .args([
            "accuracy",
            "sample",
            poly_gj.to_str().unwrap(),
            "--field",
            "KELAS",
            "--total",
            "12",
            "--min-per-class",
            "5",
            "--seed",
            "7",
            "--out",
            sample_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        s_out.status.success(),
        "accuracy sample stderr: {}",
        String::from_utf8_lossy(&s_out.stderr)
    );
    let prefix = sample_dir.join("validation_points");
    assert!(prefix.with_extension("shp").is_file());
    assert!(prefix.with_extension("dbf").is_file());
    assert!(prefix.with_extension("prj").is_file());
    assert!(prefix.with_extension("kml").is_file());
    assert!(prefix.with_extension("geojson").is_file());
    assert!(prefix.with_extension("csv").is_file());

    // 2. Confusion matrix + RMSE + ROC on synthetic validation CSV
    let val_csv = root.join("validation.csv");
    fs::write(
        &val_csv,
        "PRED_CLS,REF_CLS,DEM_Z,GPS_Z,PROB,LONGSOR\n\
         Hutan,Hutan,100.0,100.0,0.92,1\n\
         Hutan,Hutan,102.0,101.0,0.85,1\n\
         Sawah,Sawah,50.0,51.0,0.20,0\n\
         Sawah,Hutan,52.0,52.0,0.65,1\n\
         Pemukiman,Pemukiman,25.0,25.0,0.10,0\n",
    )
    .unwrap();

    let mat_md = root.join("matrix.md");
    let m_out = geokit_bin()
        .args([
            "accuracy",
            "matrix",
            val_csv.to_str().unwrap(),
            "--pred",
            "PRED_CLS",
            "--ref-field",
            "REF_CLS",
            "--out",
            mat_md.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        m_out.status.success(),
        "accuracy matrix stderr: {}",
        String::from_utf8_lossy(&m_out.stderr)
    );
    let mj: serde_json::Value = serde_json::from_slice(&m_out.stdout).unwrap();
    assert!((mj["overall_accuracy_pct"].as_f64().unwrap() - 80.0).abs() < 1e-6);
    assert!(mat_md.is_file());

    let r_out = geokit_bin()
        .args([
            "accuracy",
            "rmse",
            val_csv.to_str().unwrap(),
            "--pred",
            "DEM_Z",
            "--ref",
            "GPS_Z",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(r_out.status.success());
    let rj: serde_json::Value = serde_json::from_slice(&r_out.stdout).unwrap();
    assert!(rj["rmse"].as_f64().unwrap() > 0.0);
    assert!(rj["le90"].as_f64().unwrap() > 0.0);

    let roc_out = geokit_bin()
        .args([
            "accuracy",
            "roc",
            val_csv.to_str().unwrap(),
            "--score",
            "PROB",
            "--label",
            "LONGSOR",
            "--positive",
            "1",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(roc_out.status.success());
    let rocj: serde_json::Value = serde_json::from_slice(&roc_out.stdout).unwrap();
    assert!((rocj["auc"].as_f64().unwrap() - 1.0).abs() < 1e-9);

    // 3. `gp change` preflight must catch missing field in native shapefile before ArcPy starts
    let missing_field = geokit_bin()
        .args([
            "--engine",
            "arcgis",
            "gp",
            "change",
            prefix.with_extension("shp").to_str().unwrap(),
            prefix.with_extension("shp").to_str().unwrap(),
            "--field-t1",
            "NON_EXISTENT",
            "--out",
            root.join("chg.shp").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!missing_field.status.success());
    assert!(String::from_utf8_lossy(&missing_field.stderr).contains("NON_EXISTENT"));

    // 4. C4/PRE-3: field typos (t1 and t2) and a locked output are reported together
    let locked = root.join("chg2.shp");
    fs::write(root.join("chg2.shp.HOST.1.sr.lock"), b"").unwrap();
    let both = geokit_bin()
        .args([
            "--engine",
            "arcgis",
            "gp",
            "change",
            poly_gj.to_str().unwrap(),
            poly_gj.to_str().unwrap(),
            "--field-t1",
            "KLEAS",
            "--out",
            locked.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!both.status.success());
    let err = String::from_utf8_lossy(&both.stderr);
    assert!(err.contains("3 problems found before running"), "{err}");
    assert!(err.contains("Did you mean 'KELAS'?") && err.contains("Available fields: KELAS"));
    assert!(err.contains("locked"));
}

#[test]
fn test_survey_blocks_and_gcp_cli() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let aoi = root.join("survey_aoi.geojson");
    fs::write(
        &aoi,
        r#"{
          "type": "FeatureCollection",
          "features": [{
            "type": "Feature",
            "properties": { "NAMA": "TestAOI" },
            "geometry": {
              "type": "Polygon",
              "coordinates": [[[110.0, -7.0], [110.025, -7.0], [110.025, -6.975], [110.0, -6.975], [110.0, -7.0]]]
            }
          }]
        }"#,
    )
    .unwrap();

    let blk_dir = root.join("blocks");
    let b_out = geokit_bin()
        .args([
            "survey",
            "blocks",
            aoi.to_str().unwrap(),
            "--block-ha",
            "50",
            "--split-kml",
            "--out",
            blk_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        b_out.status.success(),
        "survey blocks stderr: {}",
        String::from_utf8_lossy(&b_out.stderr)
    );
    let bj: serde_json::Value = serde_json::from_slice(&b_out.stdout).unwrap();
    assert!(bj["block_count"].as_u64().unwrap() >= 4);
    assert!(blk_dir.join("flight_blocks.shp").is_file());
    assert!(blk_dir.join("flight_blocks.kml").is_file());
    assert!(blk_dir.join("blocks_kml").join("BLOK_01.kml").is_file());

    let gcp_dir = root.join("gcp");
    let g_out = geokit_bin()
        .args([
            "survey",
            "gcp",
            aoi.to_str().unwrap(),
            "--gcp-count",
            "6",
            "--icp-count",
            "3",
            "--margin-m",
            "30",
            "--out",
            gcp_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        g_out.status.success(),
        "survey gcp stderr: {}",
        String::from_utf8_lossy(&g_out.stderr)
    );
    let gj: serde_json::Value = serde_json::from_slice(&g_out.stdout).unwrap();
    assert_eq!(gj["gcp_count"], 6);
    assert_eq!(gj["icp_count"], 3);
    assert!(gcp_dir.join("survey_gcp_icp.shp").is_file());
    assert!(gcp_dir.join("survey_gcp_icp.kml").is_file());
}

#[test]
fn test_live_atlas_cli_validation_and_mock_tcp_bridge() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    // 1. Missing required args must fail cleanly
    let bad = geokit_bin().args(["live", "atlas"]).output().unwrap();
    assert!(!bad.status.success());

    // 2. End-to-end wire protocol test against an ephemeral local mock bridge
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let cap_clone = Arc::clone(&captured);

    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let req: serde_json::Value = serde_json::from_str(&line).unwrap();
        *cap_clone.lock().unwrap() = Some(req);
        let resp = serde_json::json!({
            "ok": true,
            "layer": "Batas_Kecamatan",
            "field": "WADMKC",
            "format": "pdf",
            "dpi": 300,
            "total_values": 2,
            "exported_count": 2,
            "skipped_count": 0,
            "error_count": 0,
            "exported": [
                {"value": "Area_A", "out": "atlas/peta_Area_A.pdf", "scale": 25000},
                {"value": "Area_B", "out": "atlas/peta_Area_B.pdf", "scale": 50000}
            ]
        });
        let msg = format!("{}\n", resp);
        stream.write_all(msg.as_bytes()).unwrap();
        stream.flush().unwrap();
    });

    let dir = tempdir().unwrap();
    let out_dir = dir.path().join("atlas_out");
    let out = geokit_bin()
        .args([
            "live",
            "atlas",
            "Batas_Kecamatan",
            "--field",
            "WADMKC",
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--format",
            "pdf",
            "--dpi",
            "300",
            "--scale",
            "auto",
            "--region-prefix",
            "KECAMATAN",
            "--file-prefix",
            "peta_",
            "--isolate",
            "--limit",
            "2",
            "--port",
            &port.to_string(),
        ])
        .output()
        .unwrap();
    handle.join().unwrap();

    assert!(
        out.status.success(),
        "live atlas failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let resp_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(resp_json["exported_count"], 2);

    let req = captured
        .lock()
        .unwrap()
        .clone()
        .expect("mock bridge received request");
    assert_eq!(req["action"], "atlas_export");
    assert_eq!(req["layer"], "Batas_Kecamatan");
    assert_eq!(req["field"], "WADMKC");
    assert_eq!(req["format"], "pdf");
    assert_eq!(req["dpi"], 300);
    assert_eq!(req["scale"], "auto");
    assert_eq!(req["region_prefix"], "KECAMATAN");
    assert_eq!(req["file_prefix"], "peta_");
    assert_eq!(req["isolate"], true);
    assert_eq!(req["limit"], 2);
    assert_eq!(req["overwrite"], false);
}

#[test]
fn test_fetch_sentinel_landsat_and_worldcover_end_to_end_mock_http() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    // Spin up an ephemeral local HTTP server mocking STAC search, Planetary Computer SAS, and COG asset bytes
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let base_srv = base.clone();

    let srv = thread::spawn(move || {
        // Serve up to 8 requests (search-only + sentinel search+band + landsat sas+search+band + worldcover tile)
        for _ in 0..7 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req_str = String::from_utf8_lossy(&buf[..n]);
            let first_line = req_str.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("/");

            let (ctype, body): (&str, Vec<u8>) = if path == "/stac/sentinel" {
                let j = serde_json::json!({
                    "type": "FeatureCollection",
                    "features": [
                        {
                            "id": "S2B_20240915_CLEAR",
                            "properties": { "datetime": "2024-09-15T02:55:00Z", "eo:cloud_cover": 2.4, "platform": "sentinel-2b" },
                            "assets": {
                                "red": { "href": format!("{base_srv}/assets/s2_red.tif") },
                                "nir": { "href": format!("{base_srv}/assets/s2_nir.tif") }
                            }
                        },
                        {
                            "id": "S2A_20240901_CLOUDY",
                            "properties": { "datetime": "2024-09-01T02:55:00Z", "eo:cloud_cover": 9.8, "platform": "sentinel-2a" },
                            "assets": {
                                "red": { "href": format!("{base_srv}/assets/s2_red.tif") }
                            }
                        }
                    ]
                });
                ("application/json", j.to_string().into_bytes())
            } else if path == "/sas/landsat" {
                (
                    "application/json",
                    r#"{"token":"se=2027-01-01&sig=mock_sas_ok"}"#.as_bytes().to_vec(),
                )
            } else if path == "/stac/landsat" {
                let j = serde_json::json!({
                    "type": "FeatureCollection",
                    "features": [
                        {
                            "id": "LC09_L2SP_120065_20240820",
                            "properties": { "datetime": "2024-08-20T02:45:00Z", "eo:cloud_cover": 4.1, "platform": "landsat-9" },
                            "assets": {
                                "lwir11": { "href": format!("{base_srv}/assets/l9_lwir11.tif") }
                            }
                        }
                    ]
                });
                ("application/json", j.to_string().into_bytes())
            } else if path.starts_with("/assets/l9_lwir11.tif?se=2027-01-01&sig=mock_sas_ok")
                || path == "/assets/s2_red.tif"
                || path == "/v200/2021/map/ESA_WorldCover_10m_2021_v200_S09E108_Map.tif"
            {
                ("image/tiff", b"II*\0mock_cog_payload_bytes".to_vec())
            } else {
                let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found";
                let _ = stream.write_all(resp.as_bytes());
                continue;
            };

            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });

    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. Sentinel search-only (1 request)
    let s_search = geokit_bin()
        .env("GEOKIT_SENTINEL_STAC_URL", format!("{base}/stac/sentinel"))
        .args([
            "fetch",
            "sentinel",
            "--bbox",
            "110.1,-7.1,110.3,-6.9",
            "--start",
            "2024-01-01",
            "--end",
            "2024-12-31",
            "--max-cloud",
            "10",
            "--bands",
            "B04,B08",
            "--search-only",
            "--json",
            "--out",
            root.join("s2_search").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        s_search.status.success(),
        "sentinel search failed: {}",
        String::from_utf8_lossy(&s_search.stderr)
    );
    let sj: serde_json::Value = serde_json::from_slice(&s_search.stdout).unwrap();
    assert_eq!(sj["scenes"][0]["id"], "S2B_20240915_CLEAR");

    // 2. Sentinel download (2 requests: STAC search + red band)
    let s2_out = root.join("s2_dl");
    let s_dl = geokit_bin()
        .env("GEOKIT_SENTINEL_STAC_URL", format!("{base}/stac/sentinel"))
        .args([
            "fetch",
            "sentinel",
            "--bbox",
            "110.1,-7.1,110.3,-6.9",
            "--bands",
            "red",
            "--json",
            "--out",
            s2_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        s_dl.status.success(),
        "sentinel download failed: {}",
        String::from_utf8_lossy(&s_dl.stderr)
    );
    assert!(s2_out.join("S2B_20240915_CLEAR").join("red.tif").is_file());
    assert!(s2_out.join("stac_manifest.json").is_file());

    // 3. Landsat download with anonymous SAS signing (3 requests: SAS + STAC search + signed asset)
    let l_out = root.join("l9_dl");
    let l_dl = geokit_bin()
        .env("GEOKIT_LANDSAT_STAC_URL", format!("{base}/stac/landsat"))
        .env("GEOKIT_LANDSAT_SAS_URL", format!("{base}/sas/landsat"))
        .args([
            "fetch",
            "landsat",
            "--bbox",
            "110.1,-7.1,110.3,-6.9",
            "--bands",
            "lst",
            "--json",
            "--out",
            l_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        l_dl.status.success(),
        "landsat download failed: {}",
        String::from_utf8_lossy(&l_dl.stderr)
    );
    assert!(l_out
        .join("LC09_L2SP_120065_20240820")
        .join("lwir11.tif")
        .is_file());

    // 4. ESA WorldCover 10m download (1 request) + legend manifest
    let wc_out = root.join("wc_dl");
    let wc_dl = geokit_bin()
        .env("GEOKIT_WORLDCOVER_BASE_URL", &base)
        .args([
            "fetch",
            "worldcover",
            "--bbox",
            "110.1,-7.1,110.3,-6.9",
            "--year",
            "2021",
            "--json",
            "--out",
            wc_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        wc_dl.status.success(),
        "worldcover download failed: {}",
        String::from_utf8_lossy(&wc_dl.stderr)
    );
    assert!(wc_out.join("worldcover_2021_S09E108.tif").is_file());
    assert!(wc_out.join("worldcover_manifest.json").is_file());
    let wcj: serde_json::Value = serde_json::from_slice(&wc_dl.stdout).unwrap();
    assert_eq!(wcj["classes"]["10"], "Tree cover");
    assert_eq!(wcj["classes"]["95"], "Mangroves");

    srv.join().unwrap();
}

#[test]
fn test_model_ahp_cli_and_update_check_mock_http() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. Consistent AHP from --criteria + --pairs -> JSON + Markdown report + weighted-sum/calc-field snippets
    let md_out = root.join("ahp_report.md");
    let ahp_ok = geokit_bin()
        .args([
            "model",
            "ahp",
            "--criteria",
            "Slope,Rainfall,Soil,LandCover",
            "--pairs",
            "Slope:Rainfall=2,Slope:Soil=4,Slope:LandCover=3,Rainfall:Soil=2,Rainfall:LandCover=2,Soil:LandCover=1/2",
            "--rasters",
            "slope.tif,rain.tif,soil.tif,lc.tif",
            "--fields",
            "S_LR,S_CH,S_TN,S_PL",
            "--strict",
            "--json",
            "--out",
            md_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        ahp_ok.status.success(),
        "model ahp failed: {}",
        String::from_utf8_lossy(&ahp_ok.stderr)
    );
    let aj: serde_json::Value = serde_json::from_slice(&ahp_ok.stdout).unwrap();
    assert_eq!(aj["consistent"], true);
    assert!(aj["cr"].as_f64().unwrap() < 0.05);
    assert!(aj["weighted_sum_inputs"]
        .as_str()
        .unwrap()
        .contains("slope.tif:"));
    assert!(aj["calc_field_expr"].as_str().unwrap().contains("* S_LR"));
    assert!(md_out.is_file());

    // 2. Inconsistent AHP with --strict MUST fail cleanly
    let ahp_bad = geokit_bin()
        .args([
            "model",
            "ahp",
            "--criteria",
            "A,B,C",
            "--pairs",
            "A:B=5,B:C=5,A:C=1/5",
            "--strict",
        ])
        .output()
        .unwrap();
    assert!(!ahp_bad.status.success());

    // 3. CSV matrix input round-trip
    let csv_mat = root.join("ahp.csv");
    fs::write(
        &csv_mat,
        "Criterion,Slope,Rain,Soil\nSlope,1,2,4\nRain,1/2,1,2\nSoil,1/4,1/2,1\n",
    )
    .unwrap();
    let ahp_csv = geokit_bin()
        .args([
            "model",
            "ahp",
            "--matrix",
            csv_mat.to_str().unwrap(),
            "--strict",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(ahp_csv.status.success());
    let cj: serde_json::Value = serde_json::from_slice(&ahp_csv.stdout).unwrap();
    assert_eq!(cj["consistent"], true);
    assert!(cj["cr"].as_f64().unwrap() < 1e-6);

    // 4. `geokit update --check --json` against ephemeral local mock GitHub Releases API
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = serde_json::json!({
                "tag_name": "v9.9.9",
                "html_url": "https://github.com/Penguncisurga/Geokit/releases/tag/v9.9.9",
                "assets": [
                    { "name": "geokit-windows-x86_64.exe", "browser_download_url": "https://example.com/win.exe" },
                    { "name": "geokit-linux-x86_64", "browser_download_url": "https://example.com/linux" },
                    { "name": "geokit-macos-arm64", "browser_download_url": "https://example.com/mac" },
                    { "name": "SHA256SUMS.txt", "browser_download_url": "https://example.com/SHA256SUMS.txt" }
                ]
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    let upd = geokit_bin()
        .env(
            "GEOKIT_UPDATE_API_URL",
            format!("http://127.0.0.1:{port}/latest"),
        )
        .args(["update", "--check", "--json"])
        .output()
        .unwrap();
    assert!(
        upd.status.success(),
        "update --check failed: {}",
        String::from_utf8_lossy(&upd.stderr)
    );
    srv.join().unwrap();
    let uj: serde_json::Value = serde_json::from_slice(&upd.stdout).unwrap();
    assert_eq!(uj["update_available"], true);
    assert_eq!(uj["latest_version"], "v9.9.9");
    assert_eq!(uj["asset_available"], true);
}

#[test]
fn test_audit_hardening_pipeline_resume_hash_and_stac_completeness_and_worldcover_magic() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. P1 Pipeline --resume MUST reject when a previously completed step was modified
    let pipe = root.join("audit_pipe.toml");
    fs::write(
        &pipe,
        r#"
name = "Audit Resume Integrity"

[[steps]]
name = "Step 1"
args = ["doctor", "--json"]

[[steps]]
name = "Step 2 fails"
args = ["audit", "nonexistent_dir_xyz_999"]
"#,
    )
    .unwrap();

    let run1 = geokit_bin()
        .args(["pipeline", "run", pipe.to_str().unwrap(), "--no-hot"])
        .output()
        .unwrap();
    assert!(!run1.status.success());
    assert!(root.join("audit_pipe.toml.state.json").is_file());

    // Edit Step 1 (index 0, which is recorded as completed) -> --resume MUST fail!
    fs::write(
        &pipe,
        r#"
name = "Audit Resume Integrity"

[[steps]]
name = "Step 1 MODIFIED"
args = ["audit", "."]

[[steps]]
name = "Step 2 fixed"
args = ["doctor", "--json"]
"#,
    )
    .unwrap();
    let bad_resume = geokit_bin()
        .args([
            "pipeline",
            "run",
            pipe.to_str().unwrap(),
            "--resume",
            "--no-hot",
        ])
        .output()
        .unwrap();
    assert!(!bad_resume.status.success());
    let stderr_r = String::from_utf8_lossy(&bad_resume.stderr);
    assert!(
        stderr_r.contains("changed or was reordered"),
        "Expected resume tamper error, got: {stderr_r}"
    );

    // 2. P1 STAC missing bands rejected by default, allowed explicitly with --allow-partial (ok=false, partial=true)
    //    + WorldCover corrupt local tile auto re-downloaded cleanly
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let base_srv = base.clone();

    let srv = thread::spawn(move || {
        // 4 requests: STAC incomplete reject + STAC allow-partial + red asset + WorldCover valid GeoTIFF
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req_str = String::from_utf8_lossy(&buf[..n]);
            let path = req_str
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");
            let (ctype, body): (&str, Vec<u8>) = if path == "/stac/incomplete" {
                let j = serde_json::json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "id": "S2A_PARTIAL_ONLY",
                        "properties": { "datetime": "2024-09-01T02:55:00Z", "eo:cloud_cover": 1.0, "platform": "sentinel-2a" },
                        "assets": { "red": { "href": format!("{base_srv}/assets/red.tif") } }
                    }]
                });
                ("application/json", j.to_string().into_bytes())
            } else if path == "/assets/red.tif"
                || path == "/v200/2021/map/ESA_WorldCover_10m_2021_v200_S09E108_Map.tif"
            {
                ("image/tiff", b"II*\0valid_geotiff_header_bytes".to_vec())
            } else {
                let r = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found";
                let _ = stream.write_all(r.as_bytes());
                continue;
            };
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });

    // Strict default rejects scene missing requested 'nir' band
    let s_reject = geokit_bin()
        .env(
            "GEOKIT_SENTINEL_STAC_URL",
            format!("{base}/stac/incomplete"),
        )
        .args([
            "fetch",
            "sentinel",
            "--bbox",
            "110.1,-7.1,110.3,-6.9",
            "--bands",
            "red,nir",
            "--out",
            root.join("s_reject").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!s_reject.status.success());
    assert!(String::from_utf8_lossy(&s_reject.stderr).contains("missing: [nir]"));

    // With --allow-partial, succeeds and explicitly marks partial=true, ok=false, missing_bands=["nir"]
    let s_part_dir = root.join("s_partial");
    let s_part = geokit_bin()
        .env(
            "GEOKIT_SENTINEL_STAC_URL",
            format!("{base}/stac/incomplete"),
        )
        .args([
            "fetch",
            "sentinel",
            "--bbox",
            "110.1,-7.1,110.3,-6.9",
            "--bands",
            "red,nir",
            "--allow-partial",
            "--json",
            "--out",
            s_part_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        s_part.status.success(),
        "partial fetch failed: {}",
        String::from_utf8_lossy(&s_part.stderr)
    );
    let pj: serde_json::Value = serde_json::from_slice(&s_part.stdout).unwrap();
    assert_eq!(pj["partial"], true);
    assert_eq!(pj["ok"], false);
    assert_eq!(pj["scenes"][0]["missing_bands"][0], "nir");

    // Pre-seed a corrupt WorldCover file -> must detect invalid GeoTIFF magic and re-download cleanly!
    let wc_dir = root.join("wc_corrupt");
    fs::create_dir_all(&wc_dir).unwrap();
    let wc_tile = wc_dir.join("worldcover_2021_S09E108.tif");
    fs::write(&wc_tile, b"NOT_A_TIFF_GARBAGE").unwrap();
    let wc_ok = geokit_bin()
        .env("GEOKIT_WORLDCOVER_BASE_URL", &base)
        .args([
            "fetch",
            "worldcover",
            "--bbox",
            "110.1,-7.1,110.3,-6.9",
            "--year",
            "2021",
            "--json",
            "--out",
            wc_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        wc_ok.status.success(),
        "worldcover recovery failed: {}",
        String::from_utf8_lossy(&wc_ok.stderr)
    );
    assert!(fs::read(&wc_tile).unwrap().starts_with(b"II*\0"));

    srv.join().unwrap();
}

#[test]
fn test_pipeline_to_pyt_and_graph_exports() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let pipe = root.join("workflow.toml");
    fs::write(
        &pipe,
        r#"
name = "Hazard Mapping Pipeline"

[[steps]]
name = "Fetch DEM"
args = ["fetch", "dem", "--aoi", "./aoi.shp", "--out", "./work/dem.tif"]

[[steps]]
name = "Compute Terrain"
args = ["raster", "terrain", "./work/dem.tif", "--out", "./work/slope.tif"]

[[steps]]
name = "Export Webmap"
args = ["webmap", "./work/hazard.shp", "--out", "./out/map.html"]
"#,
    )
    .unwrap();

    // 1. Export ModelBuilder .pyt + Safe Mode refusal on overwrite
    let pyt_out = root.join("HazardWorkflow.pyt");
    let st_pyt = geokit_bin()
        .args([
            "pipeline",
            "to-pyt",
            pipe.to_str().unwrap(),
            "--out",
            pyt_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        st_pyt.status.success(),
        "pipeline to-pyt failed: {}",
        String::from_utf8_lossy(&st_pyt.stderr)
    );
    let pyt_txt = fs::read_to_string(&pyt_out).unwrap();
    assert!(pyt_txt.contains("class Toolbox(object):"));
    assert!(pyt_txt.contains("class RunGeoKitPipeline(object):"));

    let st_dup = geokit_bin()
        .args([
            "pipeline",
            "to-pyt",
            pipe.to_str().unwrap(),
            "--out",
            pyt_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!st_dup.status.success());

    // 2. Graph to stdout (Mermaid), .md, .svg, and .html
    let g_stdout = geokit_bin()
        .args([
            "pipeline",
            "graph",
            pipe.to_str().unwrap(),
            "--direction",
            "LR",
        ])
        .output()
        .unwrap();
    assert!(g_stdout.status.success());
    let mmd = String::from_utf8_lossy(&g_stdout.stdout);
    assert!(mmd.contains("flowchart LR"));
    assert!(mmd.contains("dem.tif"));

    let md_out = root.join("flow.md");
    let svg_out = root.join("flow.svg");
    let html_out = root.join("flow.html");
    for dst in [&md_out, &svg_out, &html_out] {
        let res = geokit_bin()
            .args([
                "pipeline",
                "graph",
                pipe.to_str().unwrap(),
                "--out",
                dst.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "graph {} failed: {}",
            dst.display(),
            String::from_utf8_lossy(&res.stderr)
        );
        assert!(dst.is_file());
    }
    assert!(fs::read_to_string(&svg_out).unwrap().contains("<svg"));
    assert!(fs::read_to_string(&html_out)
        .unwrap()
        .contains("Download SVG"));
}

#[test]
fn test_db_push_and_pull_dry_run_redacts_password_and_validates_identifiers() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let vec_dir = root.join("layers");
    fs::create_dir_all(&vec_dir).unwrap();
    let gj1 = vec_dir.join("Batas Desa (2024).geojson");
    let gj2 = vec_dir.join("Jalan Utama.geojson");
    let sample_gj = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"NAMA":"A"},"geometry":{"type":"Point","coordinates":[110.2,-7.0]}}]}"#;
    fs::write(&gj1, sample_gj).unwrap();
    fs::write(&gj2, sample_gj).unwrap();

    let secret_dsn = "postgresql://gis_admin:TopSecretPass99@db.example.local:5432/geodb";

    // 1. Batch folder push --dry-run --json MUST redact password and sanitize table names
    let push_out = geokit_bin()
        .args([
            "db",
            "push",
            vec_dir.to_str().unwrap(),
            "--dsn",
            secret_dsn,
            "--schema",
            "spatial",
            "--srid",
            "32749",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        push_out.status.success(),
        "db push dry-run failed: {}",
        String::from_utf8_lossy(&push_out.stderr)
    );
    let stdout_str = String::from_utf8_lossy(&push_out.stdout);
    let stderr_str = String::from_utf8_lossy(&push_out.stderr);
    assert!(!stdout_str.contains("TopSecretPass99"));
    assert!(!stderr_str.contains("TopSecretPass99"));
    let pj: serde_json::Value = serde_json::from_str(&stdout_str).unwrap();
    assert_eq!(pj["count"], 2);
    assert_eq!(pj["layers"][0]["target"], "spatial.batas_desa_2024");
    assert_eq!(pj["layers"][1]["target"], "spatial.jalan_utama");

    // 2. Reject SQL-injection schema identifier
    let bad_schema = geokit_bin()
        .args([
            "db",
            "push",
            gj1.to_str().unwrap(),
            "--dsn",
            secret_dsn,
            "--schema",
            "public; DROP TABLE users",
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(!bad_schema.status.success());

    // 3. Pull --dry-run --json into multi-layer .gpkg & Safe Mode blocks existing file
    let gpkg_out = root.join("export.gpkg");
    let pull_ok = geokit_bin()
        .env("GEOKIT_PG_DSN", secret_dsn)
        .args([
            "db",
            "pull",
            "--tables",
            "batas_desa,sungai",
            "--out",
            gpkg_out.to_str().unwrap(),
            "--to",
            "gpkg",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        pull_ok.status.success(),
        "db pull dry-run failed: {}",
        String::from_utf8_lossy(&pull_ok.stderr)
    );
    let pull_stdout = String::from_utf8_lossy(&pull_ok.stdout);
    assert!(!pull_stdout.contains("TopSecretPass99"));
    let plj: serde_json::Value = serde_json::from_str(&pull_stdout).unwrap();
    assert_eq!(plj["count"], 2);

    // Pre-create export.gpkg -> Safe Mode without --overwrite MUST fail
    fs::write(&gpkg_out, b"existing").unwrap();
    let pull_safe_fail = geokit_bin()
        .env("GEOKIT_PG_DSN", secret_dsn)
        .args([
            "db",
            "pull",
            "--tables",
            "batas_desa",
            "--out",
            gpkg_out.to_str().unwrap(),
            "--to",
            "gpkg",
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(!pull_safe_fail.status.success());
}

#[test]
fn test_hydro_flood_inundation_and_gp_exposure_preflight() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. flood-inundation rejects bad --levels cleanly before spawning Python
    let fake_dem = root.join("dem.tif");
    fs::write(&fake_dem, b"II*\0dummy").unwrap();
    let sea = root.join("laut.shp");
    fs::write(&sea, b"dummy").unwrap();
    let flood = |sea_arg: &str, levels: &str| {
        geokit_bin()
            .args([
                "hydro",
                "flood-inundation",
                fake_dem.to_str().unwrap(),
                "--sea",
                sea_arg,
                "--levels",
                levels,
                "--out",
                root.join("flood_out").to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    let bad_lv = flood(sea.to_str().unwrap(), "0.5,not_a_number");
    assert!(!bad_lv.status.success());
    assert!(String::from_utf8_lossy(&bad_lv.stderr).contains("Invalid water level"));

    // T10: the sea is required and must exist; nothing reaches Python otherwise
    let no_sea = geokit_bin()
        .args(["hydro", "flood-inundation", fake_dem.to_str().unwrap()])
        .args(["--out", root.join("flood_out").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!no_sea.status.success());
    assert!(String::from_utf8_lossy(&no_sea.stderr).contains("--sea"));
    let missing = flood(root.join("tidak_ada.shp").to_str().unwrap(), "0.5");
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Sea file does not exist"));
    assert!(!root.join("flood_out").exists());

    // 2. gp exposure preflight rejects missing hazard field & out-of-range damage ratios
    let aoi = root.join("aoi.geojson");
    fs::write(
        &aoi,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"KELAS":"Tinggi"},"geometry":{"type":"Polygon","coordinates":[[[110.0,-7.0],[110.01,-7.0],[110.01,-6.99],[110.0,-6.99],[110.0,-7.0]]]}}]}"#,
    )
    .unwrap();
    let sample_dir = root.join("pts");
    let gen = geokit_bin()
        .args([
            "survey",
            "blocks",
            aoi.to_str().unwrap(),
            "--cols",
            "1",
            "--rows",
            "1",
            "--out",
            sample_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(gen.status.success());
    let shp = sample_dir.join("flight_blocks.shp");

    let bad_field = geokit_bin()
        .args([
            "gp",
            "exposure",
            shp.to_str().unwrap(),
            "--assets",
            shp.to_str().unwrap(),
            "--hazard-field",
            "NO_SUCH_FIELD",
            "--out",
            root.join("exp_out.shp").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad_field.status.success());
    assert!(String::from_utf8_lossy(&bad_field.stderr).contains("NO_SUCH_FIELD"));

    let bad_ratio = geokit_bin()
        .args([
            "gp",
            "exposure",
            shp.to_str().unwrap(),
            "--assets",
            shp.to_str().unwrap(),
            "--hazard-field",
            "BLOK_ID",
            "--damage-ratios",
            "BLOK_01=1.5",
            "--out",
            root.join("exp_out2.shp").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad_ratio.status.success());
    assert!(String::from_utf8_lossy(&bad_ratio.stderr).contains("between 0.0 and 1.0"));
}

#[test]
fn test_agri_eudr_check_population_and_slope_guide_native_rust() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // 1. EUDR check: 1 valid polygon (>4 ha, 6 decimals), 1 valid point (<=4 ha),
    //    1 invalid point (>4 ha), 1 bowtie self-intersecting polygon, 1 plot overlapping peat >= 3m
    let plots_gj = root.join("plots.geojson");
    fs::write(
        &plots_gj,
        r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": { "PLOT_ID": "BLK_OK", "PRODUCER": "Koperasi Makmur" },
              "geometry": {
                "type": "Polygon",
                "coordinates": [[[110.100000, -7.000000], [110.103000, -7.000000], [110.103000, -6.997000], [110.100000, -6.997000], [110.100000, -7.000000]]]
              }
            },
            {
              "type": "Feature",
              "properties": { "PLOT_ID": "PT_SMALL", "PRODUCER": "Petani A", "Area": 2.5 },
              "geometry": { "type": "Point", "coordinates": [110.120000, -7.000000] }
            },
            {
              "type": "Feature",
              "properties": { "PLOT_ID": "PT_TOO_BIG", "PRODUCER": "Petani B", "Area": 6.2 },
              "geometry": { "type": "Point", "coordinates": [110.130000, -7.000000] }
            },
            {
              "type": "Feature",
              "properties": { "PLOT_ID": "BLK_BOWTIE", "PRODUCER": "Petani C" },
              "geometry": {
                "type": "Polygon",
                "coordinates": [[[110.140000, -7.000000], [110.142000, -6.998000], [110.142000, -7.000000], [110.140000, -6.998000], [110.140000, -7.000000]]]
              }
            },
            {
              "type": "Feature",
              "properties": { "PLOT_ID": "BLK_PEAT", "PRODUCER": "PT Sawit" },
              "geometry": {
                "type": "Polygon",
                "coordinates": [[[110.160000, -7.000000], [110.162000, -7.000000], [110.162000, -6.998000], [110.160000, -6.998000], [110.160000, -7.000000]]]
              }
            }
          ]
        }"#,
    )
    .unwrap();

    // Peat layer: 1 shallow polygon (1.5m, allowed) + 1 deep protected polygon (3.5m >= 3.0m per PP 57/2016)
    let peat_gj = root.join("gambut.geojson");
    fs::write(
        &peat_gj,
        r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": { "DEPTH_M": 1.5 },
              "geometry": {
                "type": "Polygon",
                "coordinates": [[[110.100000, -7.000000], [110.103000, -7.000000], [110.103000, -6.997000], [110.100000, -6.997000], [110.100000, -7.000000]]]
              }
            },
            {
              "type": "Feature",
              "properties": { "DEPTH_M": 3.5 },
              "geometry": {
                "type": "Polygon",
                "coordinates": [[[110.160500, -7.000000], [110.162000, -7.000000], [110.162000, -6.998000], [110.160500, -6.998000], [110.160500, -7.000000]]]
              }
            }
          ]
        }"#,
    )
    .unwrap();

    let eudr_dir = root.join("eudr_out");
    let eudr_res = geokit_bin()
        .args([
            "agri",
            "eudr-check",
            plots_gj.to_str().unwrap(),
            "--exclude",
            peat_gj.to_str().unwrap(),
            "--peat-depth-field",
            "DEPTH_M",
            "--out",
            eudr_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        eudr_res.status.success(),
        "eudr-check failed: {}",
        String::from_utf8_lossy(&eudr_res.stderr)
    );
    let ej: serde_json::Value = serde_json::from_slice(&eudr_res.stdout).unwrap();
    assert_eq!(ej["total_plots"], 5);
    assert_eq!(ej["compliant_plots"], 2); // BLK_OK (1.5m peat ignored) & PT_SMALL (<=4 ha)
    assert_eq!(ej["failed_plots"], 3); // PT_TOO_BIG, BLK_BOWTIE, BLK_PEAT (>=3.0m peat)
    assert_eq!(ej["overall_compliant"], false);
    assert!(eudr_dir.join("eudr_ready.geojson").is_file());
    assert!(eudr_dir.join("eudr_audit_report.md").is_file());
    assert!(eudr_dir.join("eudr_audit_report.csv").is_file());
    let ready_gj: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(eudr_dir.join("eudr_ready.geojson")).unwrap())
            .unwrap();
    assert_eq!(ready_gj["features"].as_array().unwrap().len(), 2);
    assert_eq!(
        ready_gj["features"][0]["properties"]["ProducerName"],
        "Koperasi Makmur"
    );

    // --strict must exit non-zero on non-compliant dataset
    let strict_res = geokit_bin()
        .args([
            "agri",
            "eudr-check",
            plots_gj.to_str().unwrap(),
            "--strict",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!strict_res.status.success());

    // 2. Plantation population: PPKS sawit preset with river buffer exclusion (PP 38/2011) + reserve
    let clean_block = root.join("blok_sawit.geojson");
    fs::write(
        &clean_block,
        r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": { "BLOK": "AFD-01" },
              "geometry": {
                "type": "Polygon",
                "coordinates": [[[110.000000, 0.000000], [110.008983, 0.000000], [110.008983, 0.009044], [110.000000, 0.009044], [110.000000, 0.000000]]]
              }
            }
          ]
        }"#,
    )
    .unwrap();
    let river_gj = root.join("sungai.geojson");
    fs::write(
        &river_gj,
        r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": { "NAMA": "Sungai Utama" },
              "geometry": {
                "type": "LineString",
                "coordinates": [[110.000000, 0.004522], [110.008983, 0.004522]]
              }
            }
          ]
        }"#,
    )
    .unwrap();
    let pop_md = root.join("pop_report.md");
    let pop_res = geokit_bin()
        .args([
            "agri",
            "population",
            clean_block.to_str().unwrap(),
            "--commodity",
            "sawit",
            "--exclude",
            river_gj.to_str().unwrap(),
            "--buffer-preset",
            "sungai-besar",
            "--unproductive-pct",
            "5",
            "--reserve-pct",
            "10",
            "--out",
            pop_md.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        pop_res.status.success(),
        "population failed: {}",
        String::from_utf8_lossy(&pop_res.stderr)
    );
    let pj: serde_json::Value = serde_json::from_slice(&pop_res.stdout).unwrap();
    let gross_ha = pj["totals"]["gross_ha"].as_f64().unwrap();
    let excl_ha = pj["totals"]["excluded_ha"].as_f64().unwrap();
    let eff_ha = pj["totals"]["effective_ha"].as_f64().unwrap();
    let trees = pj["totals"]["trees"].as_u64().unwrap();
    let seedlings = pj["totals"]["seedlings_with_reserve"].as_u64().unwrap();
    assert!((gross_ha - 100.0).abs() < 1.0, "gross_ha={gross_ha}");
    assert!(
        (excl_ha - 20.0).abs() < 1.5,
        "100m*2*1000m river buffer ~20 ha, got {excl_ha}"
    );
    assert!((eff_ha - (gross_ha - excl_ha) * 0.95).abs() < 0.1);
    assert!(trees > 10_000 && trees < 11_500, "trees={trees}");
    assert!(seedlings >= ((trees as f64) * 1.10) as u64);
    assert!(pop_md.is_file());

    // 3. Slope guide: Permentan 47/2006 on ESRI ASCII Grid (.asc) + custom breaks on CSV
    let slope_asc = root.join("slope.asc");
    fs::write(
        &slope_asc,
        "ncols 4\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 100\nNODATA_value -9999\n5 12 20 35\n45 -9999 10 50\n",
    )
    .unwrap();
    let sg_res = geokit_bin()
        .args(["agri", "slope-guide", slope_asc.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        sg_res.status.success(),
        "slope-guide failed: {}",
        String::from_utf8_lossy(&sg_res.stderr)
    );
    let sj: serde_json::Value = serde_json::from_slice(&sg_res.stdout).unwrap();
    assert_eq!(sj["total_observations"], 7); // 1 NODATA excluded
    assert!((sj["total_area_ha"].as_f64().unwrap() - 7.0).abs() < 1e-4);
    let classes = sj["classes"].as_array().unwrap();
    assert_eq!(classes.len(), 5);
    assert_eq!(classes[0]["count"], 1); // 5%
    assert_eq!(classes[1]["count"], 2); // 12%, 10%
    assert_eq!(classes[2]["count"], 1); // 20%
    assert_eq!(classes[3]["count"], 1); // 35%
    assert_eq!(classes[4]["count"], 2); // 45%, 50%

    // 4. MCP tool `geokit_agri` read-only call over stdio
    use std::io::Write;
    use std::process::Stdio;
    let mut child = geokit_bin()
        .args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call",
        "params": {
            "name": "geokit_agri",
            "arguments": {
                "action": "population",
                "input": clean_block.to_str().unwrap(),
                "commodity": "kopi-arabika"
            }
        }
    });
    let writer = std::thread::spawn(move || {
        writeln!(stdin, "{req}").unwrap();
    });
    let mcp_out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(mcp_out.status.success());
    let mcp_resp: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&mcp_out.stdout).trim()).unwrap();
    assert_eq!(mcp_resp["result"]["isError"], false);
    let txt = mcp_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(txt.contains("kopi-arabika") && txt.contains("2000"));
}

#[test]
fn test_v2171_hardening_mcp_overwrite_bom_confinement_and_eudr_precision() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = tempdir().unwrap();
    let root = dir.path();
    let outside = tempdir().unwrap();

    // 1. UTF-8 BOM resilience across geokit.toml, pipeline.toml, model ahp .json, gp summary .geojson, & agri eudr-check
    let bom = "\u{feff}";
    fs::write(
        root.join("geokit.toml"),
        format!("{bom}[defaults]\nepsg = 32749\n"),
    )
    .unwrap();
    let pipe_toml = root.join("pipe_bom.toml");
    fs::write(
        &pipe_toml,
        format!("{bom}name = \"BOM Pipeline\"\n[[steps]]\nname = \"s1\"\nargs = [\"doctor\"]\n"),
    )
    .unwrap();
    let graph_out = root.join("pipe.mmd");
    let g_res = geokit_bin()
        .current_dir(root)
        .args([
            "pipeline",
            "graph",
            pipe_toml.to_str().unwrap(),
            "--out",
            graph_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        g_res.status.success(),
        "BOM pipeline.toml/geokit.toml failed: {}",
        String::from_utf8_lossy(&g_res.stderr)
    );

    let ahp_json = root.join("ahp_bom.json");
    fs::write(
        &ahp_json,
        format!("{bom}{{\"criteria\":[\"A\",\"B\"],\"pairs\":{{\"A:B\":2}}}}"),
    )
    .unwrap();
    let ahp_out = root.join("ahp_out.md");
    fs::write(&ahp_out, "pre-existing").unwrap();

    let bom_gj = root.join("bom_plots.geojson");
    fs::write(
        &bom_gj,
        format!(
            "{bom}{{\"type\":\"FeatureCollection\",\"features\":[\
              {{\"type\":\"Feature\",\"properties\":{{\"PLOT_ID\":\"P6\",\"KELAS\":\"A\",\"Area\":2.0}},\"geometry\":{{\"type\":\"Point\",\"coordinates\":[111.600000,-2.500000]}}}},\
              {{\"type\":\"Feature\",\"properties\":{{\"PLOT_ID\":\"P3\",\"KELAS\":\"A\",\"Area\":2.0}},\"geometry\":{{\"type\":\"Point\",\"coordinates\":[111.601,-2.502]}}}}\
            ]}}"
        ),
    )
    .unwrap();

    // gp summary must parse UTF-8 BOM GeoJSON cleanly
    let sum_res = geokit_bin()
        .args([
            "gp",
            "summary",
            bom_gj.to_str().unwrap(),
            "--group-by",
            "KELAS",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        sum_res.status.success(),
        "BOM gp summary failed: {}",
        String::from_utf8_lossy(&sum_res.stderr)
    );

    // agri eudr-check: P6 (111.600000) must have 0 warnings (PASS), P3 (111.601) must warn LOW_PRECISION
    let eudr_res = geokit_bin()
        .args(["agri", "eudr-check", bom_gj.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(eudr_res.status.success());
    let ej: serde_json::Value = serde_json::from_slice(&eudr_res.stdout).unwrap();
    assert_eq!(ej["plots"][0]["status"], "PASS");
    assert_eq!(ej["plots"][0]["min_decimals"], 6);
    assert_eq!(ej["plots"][1]["status"], "PASS_WITH_WARNINGS");
    assert_eq!(ej["plots"][1]["min_decimals"], 3);

    // 2. MCP regression checks:
    //    (a) geokit_model with overwrite:true must NOT crash with duplicate --overwrite
    //    (b) geokit_db push dry_run with overwrite:true and table:"batas_desa" under GEOKIT_WORKSPACE_ROOT succeeds
    //    (c) geokit_raster with polygon_out outside GEOKIT_WORKSPACE_ROOT is BLOCKED
    let mut child = geokit_bin()
        .args(["mcp"])
        .env("GEOKIT_WORKSPACE_ROOT", root)
        // S10: overwrite through MCP needs the operator's switch.
        .env("GEOKIT_MCP_ALLOW_OVERWRITE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let req1 = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "geokit_model",
            "arguments": {
                "action": "ahp",
                "matrix": ahp_json.to_str().unwrap(),
                "out": ahp_out.to_str().unwrap(),
                "overwrite": true
            }
        }
    });
    let req2 = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "geokit_db",
            "arguments": {
                "action": "push",
                "input": bom_gj.to_str().unwrap(),
                "dsn": "postgresql://u:p@localhost:5432/gis",
                "table": "batas_desa",
                "dry_run": true,
                "overwrite": true
            }
        }
    });
    let req3 = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "geokit_raster",
            "arguments": {
                "action": "index",
                "input": bom_gj.to_str().unwrap(),
                "out": root.join("ndvi.tif").to_str().unwrap(),
                "polygon_out": outside.path().join("escaped.shp").to_str().unwrap()
            }
        }
    });
    let writer = std::thread::spawn(move || {
        writeln!(stdin, "{req1}").unwrap();
        writeln!(stdin, "{req2}").unwrap();
        writeln!(stdin, "{req3}").unwrap();
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(out.status.success());

    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[0]["result"]["isError"], false,
        "geokit_model overwrite:true failed: {}",
        lines[0]
    );
    assert_eq!(
        lines[1]["result"]["isError"], false,
        "geokit_db push dry_run with table + overwrite failed: {}",
        lines[1]
    );
    assert_eq!(
        lines[2]["result"]["isError"], true,
        "geokit_raster polygon_out outside workspace must be blocked: {}",
        lines[2]
    );
    assert!(lines[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("GEOKIT_WORKSPACE_ROOT"));
}

#[test]
fn test_gdal_isolates_foreign_proj_lib_env_on_path_gdal() {
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    assert!(doc.status.success());
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    let Some(ogr_str) = doc_json["gdal"]["ogr2ogr"].as_str() else {
        return;
    };
    let ogr_dir = std::path::Path::new(ogr_str).parent().unwrap();
    let cur_path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![ogr_dir.to_path_buf()];
    paths.extend(std::env::split_paths(&cur_path));
    let new_path = std::env::join_paths(paths).unwrap();

    let dir = tempdir().unwrap();
    let src_gj = dir.path().join("p03_src.geojson");
    fs::write(
        &src_gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"ID":1},"geometry":{"type":"Point","coordinates":[110.2,-7.0]}}]}"#,
    )
    .unwrap();
    let out_shp = dir.path().join("p03_utm49s.shp");

    // Poison PROJ_LIB and PROJ_DATA with a bogus foreign directory while ogr2ogr is on PATH
    let res = geokit_bin()
        .env("PATH", &new_path)
        .env("PROJ_LIB", dir.path().join("foreign_postgis_proj"))
        .env("PROJ_DATA", dir.path().join("foreign_postgis_proj"))
        .args([
            "--engine",
            "gdal",
            "gp",
            "project",
            src_gj.to_str().unwrap(),
            "--epsg",
            "32749",
            "--out",
            out_shp.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "GDAL project must ignore foreign PROJ_LIB/PROJ_DATA (P0-3): {}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(out_shp.is_file());
}

#[test]
fn test_gp_geojson_auto_engine_routes_cleanly_p04() {
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    assert!(doc.status.success());
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    if doc_json["gdal"]["ogr2ogr"].is_null() {
        return;
    }

    let dir = tempdir().unwrap();
    let src_gj = dir.path().join("aoi_p04.geojson");
    fs::write(
        &src_gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"ID":1},"geometry":{"type":"Polygon","coordinates":[[[110.1,-7.0],[110.2,-7.0],[110.2,-6.9],[110.1,-6.9],[110.1,-7.0]]]}}]}"#,
    )
    .unwrap();
    let out_shp = dir.path().join("converted_auto.shp");

    // Default `--engine auto` (NOT `--engine gdal`) must succeed on .geojson even when ArcGIS Pro is installed!
    let res = geokit_bin()
        .args([
            "gp",
            "convert",
            src_gj.to_str().unwrap(),
            "--to",
            "shp",
            "--out",
            out_shp.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "gp convert .geojson failed under default auto engine (P0-4): {}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(out_shp.is_file());
}

#[test]
fn test_workspace_root_blocks_dotdot_traversal_and_mcp_bypass_s2() {
    use std::io::Write;
    use std::process::Stdio;

    let ws_parent = tempdir().unwrap();
    let ws = ws_parent.path().join("workspace");
    let sibling = ws_parent.path().join("workspace_evil");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&sibling).unwrap();

    let in_gj = ws.join("in.geojson");
    fs::write(
        &in_gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"ID":1},"geometry":{"type":"Point","coordinates":[110.2,-7.0]}}]}"#,
    )
    .unwrap();

    // Traversal targeting a not-yet-existing output via `..` (previously bypassed canonicalize!)
    let escaped_dotdot = ws.join("sub").join("..").join("..").join("escaped_out.md");
    let escaped_sibling = sibling.join("spoofed.md");
    let escaped_arg = ws.join("..").join("outside.shp");

    let mut child = geokit_bin()
        .args(["mcp"])
        .env("GEOKIT_WORKSPACE_ROOT", &ws)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let req1 = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "geokit_report",
            "arguments": { "path": ws.to_str().unwrap(), "out": escaped_dotdot.to_str().unwrap() }
        }
    });
    let req2 = serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {
            "name": "geokit_report",
            "arguments": { "path": ws.to_str().unwrap(), "out": escaped_sibling.to_str().unwrap() }
        }
    });
    let req3 = serde_json::json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {
            "name": "geokit_gp",
            "arguments": { "action": "run", "tool": "CopyFeatures_management", "args": [in_gj.to_str().unwrap(), escaped_arg.to_str().unwrap()] }
        }
    });
    let req4 = serde_json::json!({
        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {
            "name": "geokit_model",
            "arguments": { "action": "ahp", "criteria": "A,B", "pairs": "A:B=2", "rasters": format!("{},{}", in_gj.display(), escaped_arg.display()) }
        }
    });
    let writer = std::thread::spawn(move || {
        writeln!(stdin, "{req1}").unwrap();
        writeln!(stdin, "{req2}").unwrap();
        writeln!(stdin, "{req3}").unwrap();
        writeln!(stdin, "{req4}").unwrap();
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(out.status.success());

    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    for (idx, resp) in lines.iter().enumerate() {
        assert_eq!(
            resp["result"]["isError"],
            true,
            "S2 escape case #{} MUST be blocked: {}",
            idx + 1,
            resp
        );
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("GEOKIT_WORKSPACE_ROOT"),
            "Expected GEOKIT_WORKSPACE_ROOT error on case #{}: {}",
            idx + 1,
            resp
        );
    }
}

#[test]
fn test_mcp_gp_run_args_cannot_bypass_workspace_root_m1() {
    use std::io::Write;
    use std::process::Stdio;

    let ws_parent = tempdir().unwrap();
    let ws = ws_parent.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();
    let in_shp = ws.join("in.shp");
    fs::write(&in_shp, b"shp").unwrap();

    // Each arg previously slipped past the `=` / `in_memory` / no-separator exemptions.
    let outside_eq = ws_parent.path().join("out=1.shp");
    let bypass_args = [
        outside_eq.to_str().unwrap().to_string(),
        r"in_memoryX\..\..\escaped.shp".to_string(),
        "evil.shp".to_string(), // relative: resolves against the server cwd (outside the workspace)
    ];

    let mut child = geokit_bin()
        .args(["mcp"])
        .current_dir(ws_parent.path())
        .env("GEOKIT_WORKSPACE_ROOT", &ws)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let reqs: Vec<serde_json::Value> = bypass_args
        .iter()
        .enumerate()
        .map(|(i, a)| {
            serde_json::json!({
                "jsonrpc": "2.0", "id": i + 1, "method": "tools/call",
                "params": { "name": "geokit_gp", "arguments": {
                    "action": "run", "tool": "CopyFeatures_management",
                    "args": [in_shp.to_str().unwrap(), a]
                } }
            })
        })
        .collect();
    let writer = std::thread::spawn(move || {
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(out.status.success());

    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), bypass_args.len());
    for (resp, arg) in lines.iter().zip(bypass_args.iter()) {
        let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(
            resp["result"]["isError"] == true && text.contains("GEOKIT_WORKSPACE_ROOT"),
            "M1: gp run arg {arg:?} MUST be blocked by workspace confinement: {resp}"
        );
    }
}

#[test]
fn test_workspace_root_enforced_in_gdal_engine_payload_and_fetch_m3() {
    let doc = geokit_bin().args(["doctor", "--json"]).output().unwrap();
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    let has_gdal = !doc_json["gdal"]["ogr2ogr"].is_null();
    let has_pro = !doc_json["arcgis"]["arcgis_pro_propy"].is_null();

    let ws_parent = tempdir().unwrap();
    let ws = ws_parent.path().join("workspace");
    let outside = ws_parent.path().join("outside");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let in_gj = ws.join("in.geojson");
    fs::write(
        &in_gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"ID":1},"geometry":{"type":"Point","coordinates":[110.2,-7.0]}}]}"#,
    )
    .unwrap();

    let run = |args: &[&str]| {
        geokit_bin()
            .args(args)
            .current_dir(ws_parent.path())
            .env("GEOKIT_WORKSPACE_ROOT", &ws)
            .output()
            .unwrap()
    };
    let assert_blocked = |label: &str, out: &std::process::Output| {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !out.status.success() && text.contains("GEOKIT_WORKSPACE_ROOT"),
            "M3 {label}: write outside GEOKIT_WORKSPACE_ROOT must be refused: {text}"
        );
    };

    // 1. GDAL engine output (no MCP layer involved)
    if has_gdal {
        let out_shp = outside.join("escaped.shp");
        let o = run(&[
            "gp",
            "convert",
            in_gj.to_str().unwrap(),
            "--to",
            "shp",
            "--out",
            out_shp.to_str().unwrap(),
            "--engine",
            "gdal",
        ]);
        assert_blocked("gdal convert", &o);
        assert!(!out_shp.exists(), "M3: GDAL wrote outside the workspace");
    }

    // 2. ArcGIS payload key not covered before (`reference`)
    if has_pro {
        let in_tif = ws.join("a.tif");
        fs::write(&in_tif, b"tif").unwrap();
        let o = run(&[
            "raster",
            "align",
            in_tif.to_str().unwrap(),
            "--ref",
            outside.join("ref.tif").to_str().unwrap(),
            "--out",
            ws.join("aligned.tif").to_str().unwrap(),
            "--engine",
            "arcgis",
        ]);
        assert_blocked("arcgis payload reference", &o);
    }

    // 3. fetch output directory — must be refused before any network access
    let fetch_out = outside.join("dem");
    let o = run(&[
        "fetch",
        "dem",
        "--bbox",
        "110.30,-7.25,110.31,-7.24",
        "--out",
        fetch_out.to_str().unwrap(),
    ]);
    assert_blocked("fetch dem", &o);
    assert!(
        !fetch_out.exists(),
        "M3: fetch created a directory outside the workspace"
    );
}

#[test]
fn test_mcp_readonly_blocks_fake_dry_run_on_mutating_tools_s4() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = tempdir().unwrap();
    let root = dir.path();
    let in_gj = root.join("in.geojson");
    fs::write(
        &in_gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"ID":1},"geometry":{"type":"Point","coordinates":[110.2,-7.0]}}]}"#,
    )
    .unwrap();
    let rep_out = root.join("sneaky_report.md");

    let mut child = geokit_bin()
        .args(["mcp"])
        .env("GEOKIT_MCP_READONLY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // 1. geokit_gp clip with dry_run:true MUST be blocked in read-only mode
    let r1 = serde_json::json!({
        "jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"geokit_gp","arguments":{"action":"clip","input":in_gj.to_str().unwrap(),"aoi":in_gj.to_str().unwrap(),"out":root.join("out.shp").to_str().unwrap(),"dry_run":true}}
    });
    // 2. geokit_report with dry_run:true MUST be blocked and NOT write file
    let r2 = serde_json::json!({
        "jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"name":"geokit_report","arguments":{"path":root.to_str().unwrap(),"out":rep_out.to_str().unwrap(),"dry_run":true}}
    });
    // 3. geokit_clean with dry_run:true genuinely supports --dry-run -> ALLOWED
    let r3 = serde_json::json!({
        "jsonrpc":"2.0","id":3,"method":"tools/call",
        "params":{"name":"geokit_clean","arguments":{"path":root.to_str().unwrap(),"dry_run":true}}
    });
    let writer = std::thread::spawn(move || {
        writeln!(stdin, "{r1}").unwrap();
        writeln!(stdin, "{r2}").unwrap();
        writeln!(stdin, "{r3}").unwrap();
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(out.status.success());

    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"]["isError"], true);
    assert!(lines[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("GEOKIT_MCP_READONLY"));
    assert_eq!(lines[1]["result"]["isError"], true);
    assert!(
        !rep_out.exists(),
        "geokit_report must not bypass read-only via dry_run:true"
    );
    assert_eq!(lines[2]["result"]["isError"], false);
}

#[test]
fn test_native_writers_enforce_safe_mode_and_sidecars_p1_ds4() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let poly_gj = root.join("aoi.geojson");
    fs::write(
        &poly_gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"KELAS":"Hutan"},"geometry":{"type":"Polygon","coordinates":[[[110.0,-7.0],[110.02,-7.0],[110.02,-7.02],[110.0,-7.02],[110.0,-7.0]]]}}]}"#,
    )
    .unwrap();

    // 1. webmap refuses to overwrite existing HTML without --overwrite
    let html_out = root.join("map.html");
    fs::write(&html_out, "precious existing html").unwrap();
    let wm_blocked = geokit_bin()
        .args([
            "webmap",
            poly_gj.to_str().unwrap(),
            "--out",
            html_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !wm_blocked.status.success(),
        "webmap should refuse existing output in Safe Mode"
    );
    assert_eq!(
        fs::read_to_string(&html_out).unwrap(),
        "precious existing html"
    );

    // webmap succeeds with --overwrite
    let wm_ok = geokit_bin()
        .args([
            "--overwrite",
            "webmap",
            poly_gj.to_str().unwrap(),
            "--out",
            html_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        wm_ok.status.success(),
        "webmap --overwrite failed: {}",
        String::from_utf8_lossy(&wm_ok.stderr)
    );

    // webmap refuses out == input even with --overwrite
    let wm_self = geokit_bin()
        .args([
            "--overwrite",
            "webmap",
            poly_gj.to_str().unwrap(),
            "--out",
            poly_gj.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !wm_self.status.success(),
        "webmap must refuse overwriting its own input"
    );

    // 2. report refuses to overwrite existing report without --overwrite
    let rep_out = root.join("inv.md");
    fs::write(&rep_out, "existing inventory").unwrap();
    let rep_blocked = geokit_bin()
        .args([
            "report",
            root.to_str().unwrap(),
            "--out",
            rep_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !rep_blocked.status.success(),
        "report should refuse existing output in Safe Mode"
    );
    assert_eq!(fs::read_to_string(&rep_out).unwrap(), "existing inventory");

    let rep_ok = geokit_bin()
        .args([
            "--overwrite",
            "report",
            root.to_str().unwrap(),
            "--out",
            rep_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rep_ok.status.success(),
        "report --overwrite failed: {}",
        String::from_utf8_lossy(&rep_ok.stderr)
    );

    // 3. accuracy sample detects pre-existing .dbf sidecar even if .shp itself does not exist
    let orphan_dbf = root.join("pts.dbf");
    fs::write(&orphan_dbf, b"existing_dbf_sidecar").unwrap();
    let acc_blocked = geokit_bin()
        .args([
            "accuracy",
            "sample",
            poly_gj.to_str().unwrap(),
            "--field",
            "KELAS",
            "--total",
            "5",
            "--out",
            root.join("pts.shp").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !acc_blocked.status.success(),
        "accuracy sample must refuse when .dbf sidecar already exists in Safe Mode"
    );
    assert!(
        String::from_utf8_lossy(&acc_blocked.stderr)
            .to_ascii_lowercase()
            .contains("sidecar"),
        "stderr should mention sidecar: {}",
        String::from_utf8_lossy(&acc_blocked.stderr)
    );
    assert_eq!(fs::read(&orphan_dbf).unwrap(), b"existing_dbf_sidecar");
}

#[test]
fn test_clean_exits_nonzero_when_deletion_fails_p1_ds7() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let locked_tmp = root.join("locked.tmp");
    fs::write(&locked_tmp, b"temp").unwrap();

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Hold exclusive handle (share_mode = 0) so fs::remove_file fails with sharing violation
        let _guard = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked_tmp)
            .unwrap();

        let out = geokit_bin()
            .args(["clean", root.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "geokit clean must exit non-zero when a clutter file fails to delete"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Failed to remove 1 clutter file"),
            "unexpected clean stderr: {stderr}"
        );
    }
}

#[test]
fn test_organize_blocks_traversal_in_project_geokit_toml_folders_l6() {
    // Both separators must be refused on every OS.
    for target in ["..\\\\escaped_out", "../escaped_out"] {
        assert_organize_refuses_folder_target(target);
    }
}

fn assert_organize_refuses_folder_target(target: &str) {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let proj = root.join("proj");
    fs::create_dir_all(&proj).unwrap();

    let shp = proj.join("batas.shp");
    fs::write(&shp, b"shp").unwrap();
    fs::write(proj.join("batas.shx"), b"shx").unwrap();
    fs::write(proj.join("batas.dbf"), b"dbf").unwrap();
    fs::write(
        proj.join("geokit.toml"),
        format!("[folders]\nvector = \"{target}\"\n"),
    )
    .unwrap();

    let out = geokit_bin()
        .args(["organize", proj.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "L6: organize must refuse path traversal in [folders] of geokit.toml ({target})"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.to_ascii_lowercase().contains("traversal"),
        "unexpected organize stderr: {stderr}"
    );
    assert!(shp.is_file(), "source file must remain untouched");
    assert!(
        !root.join("escaped_out").exists(),
        "escape folder must not be created"
    );
}

/// Sends MCP `tools/call` requests to a fresh `geokit mcp` and returns (isError, text) per call.
/// The child runs inside `home` (an empty temp dir), so if a gate ever regresses, a
/// tool that slips through can only touch that dir: ArcGIS may be installed locally.
fn mcp_calls(
    home: &std::path::Path,
    envs: &[(&str, &str)],
    calls: &[serde_json::Value],
) -> Vec<(bool, String)> {
    use std::io::Write;
    use std::process::Stdio;

    let mut cmd = geokit_bin();
    cmd.arg("mcp")
        .current_dir(home)
        .env("USERPROFILE", home)
        .env("HOME", home)
        .env_remove("GEOKIT_MCP_ALLOW_RUN_GP")
        .env_remove("GEOKIT_MCP_READONLY")
        .env_remove("GEOKIT_WORKSPACE_ROOT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let reqs: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(i, args)| {
            serde_json::json!({
                "jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": args
            })
            .to_string()
        })
        .collect();
    let writer = std::thread::spawn(move || {
        for r in reqs {
            writeln!(stdin, "{r}").unwrap();
        }
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            (
                v["result"]["isError"].as_bool().unwrap_or(false),
                v["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

#[test]
fn test_mcp_blocks_dangerous_gp_run_and_allows_opt_in_s5() {
    use serde_json::json;

    let home = tempdir().unwrap();
    let ws = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let outside_shp = outside.path().join("x.shp").to_string_lossy().to_string();
    let gp = |tool: &str, args: &[&str]| json!({"name": "geokit_gp", "arguments": {"action": "run", "tool": tool, "args": args}});
    let live = |tool: &str| json!({"name": "geokit_live", "arguments": {"action": "run-gp", "tool": tool, "args": []}});

    // Default: dangerous tools are refused before anything runs, with a way out.
    // Confined to the empty `home` dir: a regression could only touch that dir.
    let home_root = [("GEOKIT_WORKSPACE_ROOT", home.path().to_str().unwrap())];
    let blocked = [
        gp("Delete_management", &["a.shp"]),
        live("ImportToolbox"),
        gp("CalculateField_management", &["a.shp", "F", "x"]),
        gp("TruncateTable", &["t"]),
        gp("RemoveJoin_management", &["lyr"]),
        live("ExecuteSQL"),
        gp("calculatevalue", &["1"]),
    ];
    for (i, (is_err, text)) in mcp_calls(home.path(), &home_root, &blocked)
        .iter()
        .enumerate()
    {
        assert!(*is_err, "call {i} should be refused: {text}");
        assert!(
            text.contains("GEOKIT_MCP_ALLOW_RUN_GP=1") && text.contains("calc-field"),
            "call {i}: refusal must explain the alternative and the opt-in: {text}"
        );
    }

    // Names the runners would still normalise (control chars they strip, module paths)
    // are refused outright, so the deny-list cannot be dodged by spelling (review HIGH 1).
    let odd = [
        gp("\u{1f}Delete_management", &["a.shp"]),
        gp("Delete_management ", &["a.shp"]),
        live("management.Delete"),
    ];
    for (i, (is_err, text)) in mcp_calls(home.path(), &home_root, &odd).iter().enumerate() {
        assert!(*is_err, "odd name {i} should be refused: {text}");
        assert!(
            text.contains("GEOKIT_MCP_ALLOW_RUN_GP=1"),
            "odd name {i}: {text}"
        );
    }

    // A pipeline step cannot smuggle a denied tool past the gate (review HIGH 2).
    fs::write(
        home.path().join("p.toml"),
        r#"[[steps]]
name = "rm"
args = ["gp", "run", "Delete_management", "a.shp"]
continue_on_error = true

[[steps]]
name = "live"
args = ["live", "run-gp", "ImportToolbox"]
"#,
    )
    .unwrap();
    let res = mcp_calls(
        home.path(),
        &home_root,
        &[json!({"name": "geokit_pipeline", "arguments": {"action": "run", "file": "p.toml"}})],
    );
    assert!(
        res[0].0,
        "pipeline with a denied step must fail: {:?}",
        res[0]
    );
    assert!(
        res[0].1.contains("GEOKIT_MCP_ALLOW_RUN_GP=1") && !res[0].1.contains("completed ->"),
        "pipeline steps must be refused, not run: {:?}",
        res[0]
    );

    // Every refused call is audited with the requested ArcPy tool.
    let log = fs::read_to_string(home.path().join(".geokit/logs/mcp_audit.jsonl")).unwrap();
    assert!(log.contains(r#""gp_tool":"Delete_management""#), "{log}");
    assert!(log.contains(r#""gp_tool":"ImportToolbox""#), "{log}");

    // A harmless tool passes the gate (stopped here by workspace confinement instead,
    // so nothing actually runs).
    let ws_env = [("GEOKIT_WORKSPACE_ROOT", ws.path().to_str().unwrap())];
    let res = mcp_calls(
        home.path(),
        &ws_env,
        &[gp(
            "Buffer_analysis",
            &[&outside_shp, "out.shp", "10 Meters"],
        )],
    );
    assert!(
        res[0].0 && !res[0].1.contains("GEOKIT_MCP_ALLOW_RUN_GP"),
        "{:?}",
        res[0]
    );

    // Opt-in skips the deny-list but READONLY and workspace confinement still apply.
    let res = mcp_calls(
        home.path(),
        &[
            ("GEOKIT_MCP_ALLOW_RUN_GP", "1"),
            ("GEOKIT_MCP_READONLY", "1"),
            home_root[0],
        ],
        &[gp("Delete_management", &["a.shp"])],
    );
    assert!(
        res[0].0 && res[0].1.contains("GEOKIT_MCP_READONLY"),
        "{:?}",
        res[0]
    );
    assert!(
        !res[0].1.contains("GEOKIT_MCP_ALLOW_RUN_GP"),
        "{:?}",
        res[0]
    );
    let res = mcp_calls(
        home.path(),
        &[("GEOKIT_MCP_ALLOW_RUN_GP", "true"), ws_env[0]],
        &[gp("Delete_management", &[&outside_shp])],
    );
    assert!(
        res[0].0 && !res[0].1.contains("GEOKIT_MCP_ALLOW_RUN_GP"),
        "{:?}",
        res[0]
    );
}

/// Mock ArcMap/Pro live bridge: answers every JSON line with `resp` until `conns`
/// connections were accepted (bare TCP probes without a request are ignored).
fn spawn_mock_bridge(resp: serde_json::Value, conns: usize) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(conns).flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let mut s = stream;
            let _ = s.write_all(format!("{resp}\n").as_bytes());
        }
    });
    port
}

#[test]
fn test_live_ping_and_doctor_warn_on_bridge_version_mismatch() {
    let home = tempdir().unwrap();
    let cli = env!("CARGO_PKG_VERSION");
    let ping = |port: u16| {
        geokit_bin()
            .args(["live", "ping", "--port", &port.to_string()])
            .env("USERPROFILE", home.path())
            .env("HOME", home.path())
            .output()
            .unwrap()
    };

    // Add-in from before 2.19 (no bridge_version): JSON flags it, stderr says what to do.
    let old = spawn_mock_bridge(serde_json::json!({"ok": true, "app": "ArcMap"}), 1);
    let out = ping(old);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON on stdout");
    assert_eq!(v["bridge_version"], serde_json::Value::Null);
    assert_eq!(v["bridge_version_mismatch"], true);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("[WARN]") && err.contains("install-addin") && err.contains("RESTART"),
        "{err}"
    );

    // A different version is a mismatch too.
    let other = spawn_mock_bridge(
        serde_json::json!({"ok": true, "app": "ArcGIS Pro", "bridge_version": "0.0.1"}),
        1,
    );
    let v: serde_json::Value = serde_json::from_slice(&ping(other).stdout).unwrap();
    assert_eq!(v["bridge_version"], "0.0.1");
    assert_eq!(v["bridge_version_mismatch"], true);

    // Matching version: no warning.
    let same = spawn_mock_bridge(
        serde_json::json!({"ok": true, "app": "ArcMap", "bridge_version": cli}),
        1,
    );
    let out = ping(same);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["bridge_version_mismatch"], false);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("[WARN]"));

    // Same version, code from another build: flagged by the fingerprint.
    let other_build = spawn_mock_bridge(
        serde_json::json!({"ok": true, "app": "ArcGIS Pro", "bridge_version": cli,
                           "bridge_fingerprint": "0000000000000000"}),
        1,
    );
    let out = ping(other_build);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["bridge_version_mismatch"], true);
    assert_eq!(v["bridge_code_differs"], true);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("code differs") && err.contains("install-pro-bridge"),
        "{err}"
    );

    // Same version and the fingerprint of the copy in this binary: no warning.
    let src = fs::read_to_string("scripts/arcgis_pro_live_bridge.py").unwrap();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in src.replace("\r\n", "\n").bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let this_build = spawn_mock_bridge(
        serde_json::json!({"ok": true, "app": "ArcGIS Pro", "bridge_version": cli,
                           "bridge_fingerprint": format!("{h:016x}")}),
        1,
    );
    let out = ping(this_build);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["bridge_code_differs"], false);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("[WARN]"));

    // doctor --json reports it for a running bridge (probe + ping = 2 connections).
    let old = spawn_mock_bridge(serde_json::json!({"ok": true, "app": "ArcMap"}), 2);
    let out = geokit_bin()
        .args(["doctor", "--json"])
        .env("GEOKIT_LIVE_PORT", old.to_string())
        .env("USERPROFILE", home.path())
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["bridges"]["live_bridge_running"], true);
    assert_eq!(v["bridges"]["bridge_version"], serde_json::Value::Null);
    assert_eq!(v["bridges"]["bridge_version_mismatch"], true);
}

#[test]
fn test_native_writers_respect_workspace_root_m3_residual() {
    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let r = |name: &str| root.path().join(name).to_string_lossy().to_string();
    let o = |name: &str| outside.path().join(name).to_string_lossy().to_string();
    fs::write(
        root.path().join("in.geojson"),
        r#"{"type":"FeatureCollection","features":[]}"#,
    )
    .unwrap();

    let cases: Vec<(&str, Vec<String>, String)> = vec![
        (
            "toolbox create",
            vec![
                "toolbox".into(),
                "create".into(),
                "T".into(),
                "--out".into(),
                o("t.pyt"),
            ],
            o("t.pyt"),
        ),
        (
            "model ahp --out",
            vec![
                "model".into(),
                "ahp".into(),
                "--criteria".into(),
                "A,B".into(),
                "--pairs".into(),
                "A:B=2".into(),
                "--out".into(),
                o("ahp.md"),
            ],
            o("ahp.md"),
        ),
        (
            "gp export-table",
            vec![
                "gp".into(),
                "export-table".into(),
                r("in.geojson"),
                "--out".into(),
                o("t.csv"),
            ],
            o("t.csv"),
        ),
        (
            "gp summary --out",
            vec![
                "gp".into(),
                "summary".into(),
                r("in.geojson"),
                "--group-by".into(),
                "K".into(),
                "--out".into(),
                o("s.md"),
            ],
            o("s.md"),
        ),
        (
            "raster georef --report",
            vec![
                "--engine".into(),
                "gdal".into(),
                "raster".into(),
                "georef".into(),
                r("scan.tif"),
                "--gcp".into(),
                r("scan.points"),
                "--epsg".into(),
                "32749".into(),
                "--out".into(),
                r("geo.tif"),
                "--report".into(),
                o("rmse.json"),
            ],
            o("rmse.json"),
        ),
        (
            "agri eudr-check --out <dir>",
            vec![
                "agri".into(),
                "eudr-check".into(),
                r("in.geojson"),
                "--out".into(),
                o("eudr"),
            ],
            o("eudr"),
        ),
        (
            "init",
            vec!["init".into(), outside.path().to_string_lossy().to_string()],
            o("geokit.toml"),
        ),
    ];
    for (label, args, target) in cases {
        let out = geokit_bin()
            .args(&args)
            .env("GEOKIT_WORKSPACE_ROOT", root.path())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{label}: must be refused");
        assert!(
            err.contains("outside GEOKIT_WORKSPACE_ROOT"),
            "{label}: {err}"
        );
        assert!(
            !std::path::Path::new(&target).exists(),
            "{label}: wrote {target}"
        );
    }

    // organize outside the root stays refused (validate_safe_workspace_dir; the new
    // move_path / move_bundle_atomic checks are defense in depth behind it).
    let messy = outside.path().join("messy");
    fs::create_dir_all(&messy).unwrap();
    fs::write(
        messy.join("roads.geojson"),
        r#"{"type":"FeatureCollection","features":[]}"#,
    )
    .unwrap();
    let out = geokit_bin()
        .args(["organize", messy.to_str().unwrap()])
        .env("GEOKIT_WORKSPACE_ROOT", root.path())
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "organize outside root must be refused"
    );
    assert!(
        messy.join("roads.geojson").exists(),
        "organize moved a file outside the root"
    );
}

/// Mock live bridge that answers `resp` and records every request line it receives.
fn spawn_recording_bridge(
    resp: serde_json::Value,
    conns: usize,
) -> (u16, std::sync::mpsc::Receiver<serde_json::Value>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(conns).flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
                let _ = tx.send(v);
            }
            let mut s = stream;
            let _ = s.write_all(format!("{resp}\n").as_bytes());
        }
    });
    (port, rx)
}

#[test]
fn test_live_add_into_group_and_group_layers_requests() {
    let home = tempdir().unwrap();
    let ndvi = home.path().join("ndvi.tif");
    std::fs::write(&ndvi, b"x").unwrap();
    let recv = |rx: &std::sync::mpsc::Receiver<serde_json::Value>| {
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("bridge got a request")
    };

    // CLI: `live add <file> --group "02 Turunan/Indeks Satelit"`
    let (port, rx) = spawn_recording_bridge(serde_json::json!({"ok": true}), 1);
    let out = geokit_bin()
        .args(["live", "add"])
        .arg(&ndvi)
        .args([
            "--group",
            "02 Turunan/Indeks Satelit",
            "--port",
            &port.to_string(),
        ])
        .env("USERPROFILE", home.path())
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let req = recv(&rx);
    assert_eq!(req["action"], "add_layer");
    assert_eq!(req["group"], "02 Turunan/Indeks Satelit");

    // CLI: `live group "05 Hasil" --layer a --layer b`
    let (port, rx) = spawn_recording_bridge(serde_json::json!({"ok": true}), 1);
    let out = geokit_bin()
        .args([
            "live",
            "group",
            "05 Hasil",
            "--layer",
            "kelas_multibahaya.tif",
        ])
        .args(["--layer", "bahaya_dominan.tif", "--port", &port.to_string()])
        .env("USERPROFILE", home.path())
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let req = recv(&rx);
    assert_eq!(req["action"], "group_layers");
    assert_eq!(req["group"], "05 Hasil");
    assert_eq!(
        req["layers"],
        serde_json::json!(["kelas_multibahaya.tif", "bahaya_dominan.tif"])
    );

    // MCP: geokit_live action=group (layers array) and action=add with group.
    let (port, rx) = spawn_recording_bridge(serde_json::json!({"ok": true}), 2);
    let port_s = port.to_string();
    let res = mcp_calls(
        home.path(),
        &[("GEOKIT_LIVE_PORT", port_s.as_str())],
        &[
            serde_json::json!({"name": "geokit_live", "arguments": {
                "action": "group", "group": "00 Batas", "layers": ["aoi_semarang_utm"]
            }}),
            serde_json::json!({"name": "geokit_live", "arguments": {
                "action": "add", "path": ndvi.to_string_lossy(), "group": "02 Turunan"
            }}),
        ],
    );
    assert!(res.iter().all(|(is_err, _)| !is_err), "{res:?}");
    let req = recv(&rx);
    assert_eq!(req["action"], "group_layers");
    assert_eq!(req["group"], "00 Batas");
    assert_eq!(req["layers"], serde_json::json!(["aoi_semarang_utm"]));
    let req = recv(&rx);
    assert_eq!(req["action"], "add_layer");
    assert_eq!(req["group"], "02 Turunan");
}

#[test]
fn test_live_add_manifest_sends_tree_bottom_up_with_top_inserts() {
    let home = tempdir().unwrap();
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    for f in ["a.tif", "b.tif", "c.tif", "d.tif"] {
        std::fs::write(data.join(f), b"x").unwrap();
    }
    let manifest = home.path().join("peta.json");
    std::fs::write(
        &manifest,
        serde_json::json!({
            "layers": [
                { "group": "05 Hasil", "visible": true, "layers": [
                    { "path": "data/a.tif", "name": "A", "style": { "mode": "unique", "field": "Value" } },
                    { "path": "data/b.tif" }
                ]},
                { "group": "00 Batas", "layers": [
                    { "group": "Sub", "layers": [ { "path": "data/c.tif" } ] }
                ]},
                { "path": "data/d.tif", "visible": false }
            ]
        })
        .to_string(),
    )
    .unwrap();

    let (port, rx) = spawn_recording_bridge(serde_json::json!({"ok": true}), 9);
    let out = geokit_bin()
        .args(["live", "add-manifest"])
        .arg(&manifest)
        .args(["--port", &port.to_string()])
        .env("USERPROFILE", home.path())
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reqs: Vec<serde_json::Value> = (0..9)
        .map(|_| {
            rx.recv_timeout(std::time::Duration::from_secs(10))
                .expect("request")
        })
        .collect();
    let summary: Vec<String> = reqs
        .iter()
        .map(|r| {
            let path = r["path"].as_str().map(|p| {
                std::path::Path::new(p)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            });
            format!(
                "{} {} {}",
                r["action"].as_str().unwrap(),
                r["group"].as_str().or(r["layer"].as_str()).unwrap_or("-"),
                path.unwrap_or_else(|| "-".into())
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            "add_layer - d.tif",
            "order_layer d.tif -",
            "group_layers 00 Batas -",
            "group_layers 00 Batas/Sub -",
            "add_layer 00 Batas/Sub c.tif",
            "group_layers 05 Hasil -",
            "add_layer 05 Hasil b.tif",
            "add_layer 05 Hasil a.tif",
            r"style_layer 05 Hasil\A -",
        ]
    );
    // Inserts into groups go to the top, so bottom-up processing keeps the file order.
    assert_eq!(reqs[4]["position"], "top");
    assert_eq!(reqs[0]["visible"], false);
    assert_eq!(reqs[5]["visible"], true);
    assert_eq!(reqs[7]["name"], "A");
    assert_eq!(reqs[8]["mode"], "unique");
    assert_eq!(reqs[8]["field"], "Value");
}

#[test]
fn test_mcp_toc_layer_names_pass_root_gate_but_add_layer_paths_do_not_r2() {
    use serde_json::json;
    // cwd (`home`) is outside the workspace root, as for an MCP server started from a client.
    let home = tempdir().unwrap();
    let root = tempdir().unwrap();
    let (port, rx) = spawn_recording_bridge(json!({"ok": true, "name": "Layer"}), 1);
    let port_s = port.to_string();
    let envs = [
        ("GEOKIT_WORKSPACE_ROOT", root.path().to_str().unwrap()),
        ("GEOKIT_LIVE_PORT", port_s.as_str()),
    ];
    // Never created: `map` refuses a missing .aprx before ArcPy could start.
    let aprx = root.path().join("peta.aprx");
    let outside_shp = home.path().join("jalan.shp");
    let group_layer = r"Grup\Layer";
    let res = mcp_calls(
        home.path(),
        &envs,
        &[
            json!({"name": "geokit_live",
                   "arguments": {"action": "layer-info", "layer": group_layer}}),
            json!({"name": "geokit_map_links",
                   "arguments": {"action": "style", "input": aprx, "layer": group_layer,
                                 "field": "KELAS"}}),
            json!({"name": "geokit_map_links",
                   "arguments": {"action": "add-layer", "input": aprx, "layer": outside_shp}}),
            // Relative, without a separator: resolved against the cwd, so outside the root too.
            json!({"name": "geokit_map_links",
                   "arguments": {"action": "add-layer", "input": aprx, "layer": "jalan.shp"}}),
        ],
    );
    assert_eq!(res.len(), 4, "{res:?}");
    for (i, (_, text)) in res[..2].iter().enumerate() {
        assert!(
            !text.contains("GEOKIT_WORKSPACE_ROOT"),
            "TOC layer name #{i} was refused by the root gate: {text}"
        );
    }
    let req = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("layer-info reached the bridge");
    assert_eq!(req["action"], "layer_info");
    assert_eq!(req["layer"], group_layer);
    for (i, (is_error, text)) in res[2..].iter().enumerate() {
        assert!(
            *is_error && text.contains("outside GEOKIT_WORKSPACE_ROOT"),
            "add-layer path #{i} outside the root must be refused: {text}"
        );
    }
}

#[test]
fn test_mcp_live_add_paths_stay_inside_root_r2_followup() {
    use serde_json::json;
    // cwd (`home`) is outside the root. Every bridge request goes to the recording mock on
    // GEOKIT_LIVE_PORT, never to a real ArcMap/Pro, and is checked afterwards.
    let home = tempdir().unwrap();
    let root = tempdir().unwrap();
    let outside_shp = home.path().join("luar.shp");
    fs::write(&outside_shp, b"x").unwrap();
    let inside_shp = root.path().join("dalam.shp");
    fs::write(&inside_shp, b"x").unwrap();
    let outside_manifest = home.path().join("luar.json");
    fs::write(
        &outside_manifest,
        json!({ "layers": [{ "path": outside_shp }] }).to_string(),
    )
    .unwrap();
    // A manifest inside the root whose items point outside it: absolute, and `..` relative.
    let home_name = home.path().file_name().unwrap().to_str().unwrap();
    let sneaky_manifest = root.path().join("peta.json");
    fs::write(
        &sneaky_manifest,
        json!({ "layers": [
            { "path": outside_shp },
            { "path": format!("../{home_name}/luar.shp") },
        ] })
        .to_string(),
    )
    .unwrap();

    let (port, rx) = spawn_recording_bridge(json!({"ok": true, "added": "x"}), 16);
    let port_s = port.to_string();
    let envs = [
        ("GEOKIT_WORKSPACE_ROOT", root.path().to_str().unwrap()),
        ("GEOKIT_LIVE_PORT", port_s.as_str()),
    ];
    let live =
        |arguments: serde_json::Value| json!({"name": "geokit_live", "arguments": arguments});
    let group_layer = r"Grup\Layer";
    let res = mcp_calls(
        home.path(),
        &envs,
        &[
            // 0-3: paths outside the root, smuggled in as the positional arg
            live(json!({"action": "add", "layer": outside_shp})),
            live(json!({"action": "add-manifest", "layer": outside_manifest})),
            live(json!({"action": "add", "pattern": outside_shp})),
            // 3: a manifest inside the root whose items point outside it
            live(json!({"action": "add-manifest", "path": sneaky_manifest})),
            // 4: control, a dataset inside the root still loads
            live(json!({"action": "add", "path": inside_shp})),
            // 5-7: TOC layer names inside a group still pass the gate
            live(json!({"action": "layer-info", "layer": group_layer})),
            live(json!({"action": "style", "layer": group_layer})),
            live(json!({"action": "visible", "layer": group_layer, "show": false})),
        ],
    );
    assert_eq!(res.len(), 8, "{res:?}");
    for (i, (is_error, text)) in res[..4].iter().enumerate() {
        assert!(
            *is_error && text.contains("outside GEOKIT_WORKSPACE_ROOT"),
            "call #{i}: a path outside the root must be refused: {text}"
        );
    }
    for (i, (is_error, text)) in res[4..].iter().enumerate() {
        assert!(
            !*is_error && !text.contains("GEOKIT_WORKSPACE_ROOT"),
            "call #{}: must pass the root gate: {text}",
            i + 4
        );
    }
    let reqs: Vec<serde_json::Value> = rx.try_iter().collect();
    let outside = home.path().to_string_lossy().to_ascii_lowercase();
    for r in &reqs {
        let path = r["path"].as_str().unwrap_or_default().to_ascii_lowercase();
        assert!(
            !path.starts_with(&outside),
            "the bridge was asked to load data outside the root: {r}"
        );
    }
    let actions: Vec<&str> = reqs.iter().filter_map(|r| r["action"].as_str()).collect();
    assert_eq!(
        actions,
        ["add_layer", "layer_info", "style_layer", "set_visibility"],
        "{reqs:?}"
    );
}

#[test]
fn test_mcp_live_run_gp_args_cannot_be_smuggled_past_root_r2_followup() {
    use serde_json::json;
    // The dispatch passes `layer` and `pattern` positionally before `tool` / `args`, so for
    // run-gp they become the tool name or GP arguments that the MCP `args` check never sees.
    let home = tempdir().unwrap();
    let root = tempdir().unwrap();
    let outside_shp = home.path().join("luar.shp");
    let inside_out = root.path().join("buf.shp");
    let (port, rx) = spawn_recording_bridge(json!({"ok": true}), 4);
    let port_s = port.to_string();
    let envs = [
        ("GEOKIT_WORKSPACE_ROOT", root.path().to_str().unwrap()),
        ("GEOKIT_LIVE_PORT", port_s.as_str()),
    ];
    let run_gp = |extra: serde_json::Value| {
        let mut a = json!({"action": "run-gp"});
        a.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"name": "geokit_live", "arguments": a})
    };
    let res = mcp_calls(
        home.path(),
        &envs,
        &[
            run_gp(json!({"layer": "Buffer_analysis", "pattern": outside_shp,
                          "args": [inside_out, "10 Meters"]})),
            run_gp(json!({"layer": "Buffer_analysis",
                          "args": [outside_shp, inside_out, "10 Meters"]})),
            // S5 still applies to a tool name smuggled in through `layer`.
            run_gp(json!({"layer": "Delete_management", "args": [inside_out]})),
            // control: everything inside the root
            run_gp(json!({"tool": "Buffer_analysis", "args": [inside_out, "10 Meters"]})),
        ],
    );
    assert_eq!(res.len(), 4, "{res:?}");
    for (i, (is_error, text)) in res[..2].iter().enumerate() {
        assert!(
            *is_error && text.contains("outside GEOKIT_WORKSPACE_ROOT"),
            "call #{i}: a GP arg outside the root must be refused: {text}"
        );
    }
    assert!(
        res[2].0 && res[2].1.contains("Blocked ArcPy tool"),
        "{:?}",
        res[2]
    );
    assert!(!res[3].0, "control must run: {:?}", res[3]);
    let reqs: Vec<serde_json::Value> = rx.try_iter().collect();
    assert_eq!(
        reqs.len(),
        1,
        "only the control may reach the bridge: {reqs:?}"
    );
    assert_eq!(reqs[0]["tool"], "Buffer_analysis");
}

#[test]
fn test_overwrite_gates_and_pipeline_step_checks_s7_s10() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let gj = root.join("batas.geojson");
    fs::write(
        &gj,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[110.2,-7.0]}}]}"#,
    )
    .unwrap();
    let dsn = "PG:host=localhost dbname=gis";
    let push = |extra: &[&str], mcp: bool, allow: bool| {
        let mut c = geokit_bin();
        c.env_remove("GEOKIT_OVERWRITE")
            .env_remove("GEOKIT_MCP_CHILD")
            .env_remove("GEOKIT_MCP_ALLOW_OVERWRITE");
        if mcp {
            c.env("GEOKIT_MCP_CHILD", "1");
        }
        if allow {
            c.env("GEOKIT_MCP_ALLOW_OVERWRITE", "1");
        }
        c.args(extra)
            .args(["db", "push", gj.to_str().unwrap(), "--dsn", dsn])
            .args(["--dry-run", "--json"])
            .output()
            .unwrap()
    };

    // S10: --overwrite alone no longer turns `db push` into a table drop.
    let o = push(&["--overwrite"], false, false);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["mode"], "fail", "{j}");

    // S10: under MCP, overwrite and --mode overwrite need the operator's switch.
    for extra in [&["--overwrite"][..], &[][..]] {
        let mode_args: &[&str] = if extra.is_empty() {
            &["--mode", "overwrite"]
        } else {
            &[]
        };
        let run = |allow| {
            let mut c = geokit_bin();
            c.env_remove("GEOKIT_OVERWRITE")
                .env_remove("GEOKIT_MCP_ALLOW_OVERWRITE")
                .env("GEOKIT_MCP_CHILD", "1");
            if allow {
                c.env("GEOKIT_MCP_ALLOW_OVERWRITE", "1");
            }
            c.args(extra)
                .args(["db", "push", gj.to_str().unwrap(), "--dsn", dsn])
                .args(mode_args)
                .args(["--dry-run", "--json"])
                .output()
                .unwrap()
        };
        let refused = run(false);
        assert!(!refused.status.success(), "{extra:?} {mode_args:?}");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("GEOKIT_MCP_ALLOW_OVERWRITE=1"));
        let allowed = run(true);
        assert!(
            allowed.status.success(),
            "{}",
            String::from_utf8_lossy(&allowed.stderr)
        );
    }
    // No overwrite requested: under MCP nothing is gated.
    assert!(push(&[], true, false).status.success());

    // S7: forbidden step arguments are refused before anything runs, even on --dry-run.
    for (args, needle) in [
        (r#"["update"]"#, "`update` cannot run"),
        (
            r#"["--engine", "gdal", "daemon", "start"]"#,
            "`daemon` cannot run",
        ),
        (r#"["pipeline", "run", "x.toml"]"#, "`pipeline` cannot run"),
        (
            r#"["--propy=C:/x/propy.bat", "doctor"]"#,
            "--propy is not allowed",
        ),
        (
            r#"["gp", "run", "--propy", "p.bat"]"#,
            "--propy is not allowed",
        ),
    ] {
        let pipe = root.join("p.toml");
        fs::write(&pipe, format!("[[steps]]\nname = \"bad\"\nargs = {args}\n")).unwrap();
        let o = geokit_bin()
            .args(["pipeline", "run", pipe.to_str().unwrap(), "--dry-run"])
            .output()
            .unwrap();
        assert!(!o.status.success(), "{args}");
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(e.contains(needle), "{args}: {e}");
    }
    let pipe = root.join("ok.toml");
    fs::write(&pipe, "[[steps]]\nname = \"ok\"\nargs = [\"doctor\"]\n").unwrap();
    let o = geokit_bin()
        .args(["pipeline", "run", pipe.to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
