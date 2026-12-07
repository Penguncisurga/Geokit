//! Integration tests for `geokit model overlay`: every config check runs before ArcGIS Pro.

use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::tempdir;

fn geokit_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_geokit"));
    cmd.env_remove("GEOKIT_WORKSPACE_ROOT")
        .env_remove("GEOKIT_MCP_READONLY")
        .env_remove("GEOKIT_OVERWRITE");
    cmd
}

const CONFIG: &str = r#"
grid = "dem.tif"
[classes]
source = "test"
breaks = [ { name = "Rendah", min = 1.0 }, { name = "Tinggi", min = 2.0, max = 3.0 } ]
[[criterion]]
name = "lereng"
raster = "lereng.tif"
weight = 0.6
weight_source = "test"
scores = [ { min = 0, max = 15, score = 1 }, { min = 15, score = 3 } ]
score_source = "test"
[[criterion]]
name = "geologi"
polygon = "geologi.shp"
field = "FORMASI"
weight = 0.4
weight_source = "test"
scores = [ { value = "Qa", score = 1 }, { value = "Tmb", score = 3 } ]
score_source = "test"
"#;

/// Placeholder inputs: the checks below stop before any of them is opened.
fn write_inputs(dir: &Path, config: &str) {
    for f in ["dem.tif", "lereng.tif", "geologi.shp", "geologi.geojson"] {
        fs::write(dir.join(f), b"x").unwrap();
    }
    fs::write(dir.join("overlay.toml"), config).unwrap();
}

fn run(dir: &Path) -> (bool, String) {
    let out = geokit_bin()
        .current_dir(dir)
        .args([
            "model",
            "overlay",
            "--config",
            "overlay.toml",
            "--out",
            "hasil",
        ])
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn overlay_refuses_bad_configs_before_arcgis() {
    let cases = [
        (CONFIG.replace("weight = 0.4", "weight = 0.3"), "sum to"),
        (
            CONFIG.replacen("score_source = \"test\"", "score_source = \"\"", 1),
            "score_source",
        ),
        (
            CONFIG.replace("{ min = 15, score = 3 }", "{ min = 14, score = 3 }"),
            "overlap",
        ),
        (
            CONFIG.replace("polygon = \"geologi.shp\"", "polygon = \"geologi.geojson\""),
            "GeoJSON",
        ),
        (CONFIG.replace("field = \"FORMASI\"\n", ""), "needs field"),
        (
            CONFIG.replace("min = 1.0 }", "min = 1.0, max = 2.0 }"),
            "only the top class",
        ),
        (
            CONFIG.replace("grid = \"dem.tif\"", "grid = \"tidak_ada.tif\""),
            "does not exist",
        ),
    ];
    for (config, want) in cases {
        let dir = tempdir().unwrap();
        write_inputs(dir.path(), &config);
        let (ok, err) = run(dir.path());
        assert!(!ok, "expected a refusal containing '{want}'");
        assert!(err.contains(want), "want '{want}' in: {err}");
        assert!(!dir.path().join("hasil").exists(), "nothing may be written");
    }
}

#[test]
fn overlay_refuses_existing_outputs_without_overwrite() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path(), CONFIG);
    fs::create_dir(dir.path().join("hasil")).unwrap();
    fs::write(dir.path().join("hasil").join("overlay.md"), b"old").unwrap();
    let (ok, err) = run(dir.path());
    assert!(!ok);
    assert!(err.to_lowercase().contains("overwrite"), "{err}");
    assert_eq!(
        fs::read(dir.path().join("hasil").join("overlay.md")).unwrap(),
        b"old"
    );
}

fn mcp_call(dir: &Path, root: Option<&Path>, arguments: Value) -> Value {
    let mut cmd = geokit_bin();
    if let Some(r) = root {
        cmd.env("GEOKIT_WORKSPACE_ROOT", r);
    }
    let mut child = cmd
        .current_dir(dir)
        .args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let req = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "geokit_model", "arguments": arguments } });
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{req}").unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    serde_json::from_str(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn overlay_over_mcp_checks_paths_inside_the_config() {
    let outer = tempdir().unwrap();
    let root = outer.path().join("kerja");
    fs::create_dir(&root).unwrap();
    // A grid outside the workspace root, reached from inside the config.
    fs::write(outer.path().join("luar.tif"), b"x").unwrap();
    write_inputs(
        &root,
        &CONFIG.replace("grid = \"dem.tif\"", "grid = \"../luar.tif\""),
    );

    let line = mcp_call(
        &root,
        Some(&root),
        serde_json::json!({ "action": "overlay", "config": "overlay.toml" }),
    );
    assert_eq!(line["result"]["isError"], true, "{line}");
    assert!(line.to_string().contains("config, out"), "{line}");

    let line = mcp_call(
        &root,
        Some(&root),
        serde_json::json!({ "action": "overlay", "config": "overlay.toml", "out": "hasil" }),
    );
    assert_eq!(line["result"]["isError"], true, "{line}");
    assert!(line.to_string().contains("GEOKIT_WORKSPACE_ROOT"), "{line}");
    assert!(!root.join("hasil").exists());
}
