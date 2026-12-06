//! Integration tests for `geokit model validate` (CLI and MCP stdio).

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

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() <= 1e-9, "{what}: got {a}, want {b}");
}

const CRS: &str = r#""crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:EPSG::32749"}}"#;
const X0: f64 = 400_000.0;
const Y0: f64 = 9_100_000.0;

fn rect(class: &str, xa: f64, xb: f64) -> String {
    let (a, b, y1) = (X0 + xa, X0 + xb, Y0 + 1000.0);
    format!(
        r#"{{"type":"Feature","properties":{{"KELAS":"{class}"}},"geometry":{{"type":"Polygon","coordinates":[[[{a},{Y0}],[{b},{Y0}],[{b},{y1}],[{a},{y1}],[{a},{Y0}]]]}}}}"#
    )
}

fn point(id: &str, x: f64, y: f64) -> String {
    format!(
        r#"{{"type":"Feature","properties":{{"ID":"{id}"}},"geometry":{{"type":"Point","coordinates":[{},{}]}}}}"#,
        X0 + x,
        Y0 + y
    )
}

fn collection(features: &[String]) -> String {
    format!(
        r#"{{"type":"FeatureCollection",{CRS},"features":[{}]}}"#,
        features.join(",")
    )
}

/// Chung & Fabbri (2003) Figure 2 in a 1000 m square: Tinggi 15 %, Sedang 15 %,
/// Rendah 70 % of the area; 6 / 2 / 2 events, plus one event outside the map.
fn write_inputs(dir: &Path) {
    let classes = [
        rect("Tinggi", 0.0, 150.0),
        rect("Sedang", 150.0, 300.0),
        rect("Rendah", 300.0, 1000.0),
    ];
    fs::write(dir.join("kelas.geojson"), collection(&classes)).unwrap();
    let mut pts: Vec<String> = (0..6)
        .map(|i| point(&format!("T{i}"), 75.0, 100.0 + 100.0 * i as f64))
        .collect();
    pts.push(point("S1", 225.0, 300.0));
    pts.push(point("S2", 225.0, 600.0));
    pts.push(point("R1", 600.0, 300.0));
    pts.push(point("R2", 800.0, 600.0));
    pts.push(point("LUAR", 1500.0, 500.0));
    fs::write(dir.join("longsor.geojson"), collection(&pts)).unwrap();
}

fn run(dir: &Path, extra: &[&str]) -> std::process::Output {
    geokit_bin()
        .current_dir(dir)
        .args([
            "model",
            "validate",
            "kelas.geojson",
            "--class-field",
            "KELAS",
        ])
        .args(["--class-order", "Rendah,Sedang,Tinggi"])
        .args(["--inventory", "longsor.geojson", "--id-field", "ID"])
        .args(extra)
        .output()
        .unwrap()
}

fn class_values(j: &Value, key: &str) -> Vec<f64> {
    j["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c[key].as_f64().unwrap())
        .collect()
}

#[test]
fn validate_figure_2_golden_and_reports() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());
    let o = run(
        dir.path(),
        &["--expect", "high", "--inventory-use", "none", "--json"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["curve"], "prediction-rate");
    let names: Vec<&str> = j["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["class"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Tinggi", "Sedang", "Rendah"], "heaviest first");
    let r = class_values(&j, "ratio_of_effectiveness");
    close(r[0], 4.0, "Tinggi");
    close(r[1], 0.2 / 0.15, "Sedang");
    close(r[2], 0.2 / 0.7, "Rendah");
    assert_eq!(j["classes"][0]["effectiveness"], "effective");
    assert_eq!(j["classes"][1]["effectiveness"], "not significant");
    let s = &j["summary"];
    assert_eq!(s["events_total"], 11);
    assert_eq!(s["events_in_classes"], 10);
    assert_eq!(s["events_outside"], 1);
    assert_eq!(j["events_outside"][0]["event"], "LUAR");
    close(s["area_ha"].as_f64().unwrap(), 100.0, "area");
    let auc = 0.15 * 0.6 / 2.0 + 0.15 * (0.6 + 0.8) / 2.0 + 0.7 * (0.8 + 1.0) / 2.0;
    close(s["auc"].as_f64().unwrap(), auc, "AUC");
    close(class_values(&j, "cum_area")[1], 0.3, "cum area");

    // Reports to a folder; Safe Mode refuses a second run.
    let o = run(
        dir.path(),
        &[
            "--expect",
            "high",
            "--inventory-use",
            "fitted",
            "--out",
            "hasil",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    for name in ["validate.csv", "validate.md", "validate.json"] {
        assert!(dir.path().join("hasil").join(name).is_file(), "{name}");
    }
    let md = fs::read_to_string(dir.path().join("hasil/validate.md")).unwrap();
    assert!(md.contains("success-rate"), "{md}");
    let again = run(
        dir.path(),
        &[
            "--expect",
            "high",
            "--inventory-use",
            "fitted",
            "--out",
            "hasil",
        ],
    );
    assert!(!again.status.success(), "Safe Mode");
}

#[test]
fn validate_expect_low_reverses_the_curve() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());
    let o = run(
        dir.path(),
        &["--expect", "low", "--inventory-use", "none", "--json"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["classes"][0]["class"], "Rendah");
    // Curve (0,0) -> (0.7,0.2) -> (0.85,0.4) -> (1,1).
    let auc = 0.7 * 0.2 / 2.0 + 0.15 * (0.2 + 0.4) / 2.0 + 0.15 * (0.4 + 1.0) / 2.0;
    close(j["summary"]["auc"].as_f64().unwrap(), auc, "AUC low");
}

#[test]
fn validate_counts_overlaps_apart_and_refuses_bad_input() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());
    // An extra Rendah polygon over part of Tinggi: T0 (y = 100) falls in both.
    let mut classes = vec![
        rect("Tinggi", 0.0, 150.0),
        rect("Sedang", 150.0, 300.0),
        rect("Rendah", 300.0, 1000.0),
    ];
    let lap = format!(
        r#"{{"type":"Feature","properties":{{"KELAS":"Rendah"}},"geometry":{{"type":"Polygon","coordinates":[[[{a},{b}],[{c},{b}],[{c},{d}],[{a},{d}],[{a},{b}]]]}}}}"#,
        a = X0,
        b = Y0,
        c = X0 + 150.0,
        d = Y0 + 150.0
    );
    classes.push(lap);
    fs::write(dir.path().join("kelas.geojson"), collection(&classes)).unwrap();
    let o = run(
        dir.path(),
        &["--expect", "high", "--inventory-use", "none", "--json"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["summary"]["events_in_overlap"], 1);
    assert_eq!(j["events_in_overlap"][0]["event"], "T0");
    assert_eq!(j["summary"]["events_in_classes"], 9);

    // A class missing from --class-order is refused and named.
    classes.push(rect("Ekstrem", 2000.0, 2100.0));
    fs::write(dir.path().join("kelas.geojson"), collection(&classes)).unwrap();
    let o = run(dir.path(), &["--expect", "high", "--inventory-use", "none"]);
    assert!(!o.status.success());
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("Ekstrem"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    // --inventory-use is required.
    write_inputs(dir.path());
    let o = run(dir.path(), &["--expect", "high"]);
    assert!(!o.status.success(), "--inventory-use is required");
}

/// Checks of the ArcGIS Pro path that run before ArcGIS starts (safe on CI).
#[test]
fn validate_pro_path_checks_before_arcgis() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());
    let err = |o: std::process::Output| {
        assert!(!o.status.success());
        String::from_utf8_lossy(&o.stderr).to_string()
    };
    let base = ["--expect", "high", "--inventory-use", "none"];

    let mut args = base.to_vec();
    args.extend(["--inventory-mode", "area"]);
    let e = err(run(dir.path(), &args));
    assert!(
        e.contains("--inventory-mode is for a polygon inventory"),
        "{e}"
    );

    let e = err(geokit_bin()
        .current_dir(dir.path())
        .args(["model", "validate", "kelas.geojson"])
        .args(["--class-order", "Rendah,Sedang,Tinggi"])
        .args(["--inventory", "longsor.geojson"])
        .args(base)
        .output()
        .unwrap());
    assert!(e.contains("--class-field is required"), "{e}");

    let mut args = base.to_vec();
    args.extend(["--score", "tidak_ada.tif"]);
    let e = err(run(dir.path(), &args));
    assert!(e.contains("Input does not exist"), "{e}");

    // A raster class map with an existing report: Safe Mode refuses before ArcGIS runs.
    fs::write(dir.path().join("kelas.tif"), b"not read before the checks").unwrap();
    fs::write(dir.path().join("hasil.md"), "old").unwrap();
    let e = err(geokit_bin()
        .current_dir(dir.path())
        .args(["model", "validate", "kelas.tif"])
        .args(["--class-order", "1,2,3", "--inventory", "longsor.geojson"])
        .args(base)
        .args(["--out", "hasil.md"])
        .output()
        .unwrap());
    assert!(e.contains("already exists"), "{e}");
}

#[test]
fn validate_over_mcp() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());
    let mut child = geokit_bin()
        .current_dir(dir.path())
        .args(["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let req = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "geokit_model", "arguments": {
            "action": "validate", "input": "kelas.geojson", "class_field": "KELAS",
            "class_order": "Rendah,Sedang,Tinggi", "inventory": "longsor.geojson",
            "expect": "high", "inventory_use": "none", "id_field": "ID" } }
    });
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{req}").unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let line: Value = serde_json::from_str(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(line["result"]["isError"], false, "{line}");
    let j: Value =
        serde_json::from_str(line["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    close(
        j["classes"][0]["ratio_of_effectiveness"].as_f64().unwrap(),
        4.0,
        "MCP Tinggi",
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
fn validate_over_mcp_pro_keys() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());
    let base = serde_json::json!({ "action": "validate", "input": "kelas.geojson",
        "class_field": "KELAS", "class_order": "Rendah,Sedang,Tinggi",
        "inventory": "longsor.geojson", "expect": "high", "inventory_use": "none" });

    // inventory_mode reaches the CLI, which refuses it for points.
    let mut a = base.clone();
    a["inventory_mode"] = "area".into();
    let line = mcp_call(dir.path(), None, a);
    assert_eq!(line["result"]["isError"], true, "{line}");
    assert!(
        line.to_string()
            .contains("--inventory-mode is for a polygon inventory"),
        "{line}"
    );

    // score is a path for geokit_model and stays inside GEOKIT_WORKSPACE_ROOT.
    let root = dir.path().join("kerja");
    fs::create_dir_all(&root).unwrap();
    let mut a = base.clone();
    a["score"] = dir.path().join("skor.tif").display().to_string().into();
    let line = mcp_call(dir.path(), Some(&root), a);
    assert_eq!(line["result"]["isError"], true, "{line}");
    assert!(line.to_string().contains("GEOKIT_WORKSPACE_ROOT"), "{line}");
}
