//! Integration tests for `geokit hydro rainfall` (CLI and MCP stdio).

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
    assert!((a - b).abs() <= 1e-6, "{what}: got {a}, want {b}");
}

const CRS: &str = r#""crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:EPSG::32749"}}"#;

/// A 1000 m square catchment; W and E split it in half, OUT lies far east (weight 0).
fn write_inputs(dir: &Path) {
    let (x0, y0) = (400_000.0, 9_100_000.0);
    let pt = |id: &str, x: f64| {
        format!(
            r#"{{"type":"Feature","properties":{{"KODE":"{id}"}},"geometry":{{"type":"Point","coordinates":[{},{}]}}}}"#,
            x0 + x,
            y0 + 500.0
        )
    };
    fs::write(
        dir.join("stations.geojson"),
        format!(
            r#"{{"type":"FeatureCollection",{CRS},"features":[{},{},{}]}}"#,
            pt("W", 200.0),
            pt("E", 800.0),
            pt("OUT", 2000.0)
        ),
    )
    .unwrap();
    fs::write(
        dir.join("das.geojson"),
        format!(
            r#"{{"type":"FeatureCollection",{CRS},"features":[{{"type":"Feature","properties":{{}},"geometry":{{"type":"Polygon","coordinates":[[[{x0},{y0}],[{x1},{y0}],[{x1},{y1}],[{x0},{y1}],[{x0},{y0}]]]}}}}]}}"#,
            x1 = x0 + 1000.0,
            y1 = y0 + 1000.0
        ),
    )
    .unwrap();
    // Row 2: E missing. Row 3: only OUT missing (weight 0). Row 4: 9999 = missing code.
    fs::write(
        dir.join("hujan.csv"),
        "DATE,W,E,OUT\n2024-01,10,20,30\n2024-02,10,,40\n2024-03,4,6,\n2024-04,9999,5,5\n",
    )
    .unwrap();
}

fn run(dir: &Path, extra: &[&str]) -> std::process::Output {
    geokit_bin()
        .current_dir(dir)
        .args([
            "hydro",
            "rainfall",
            "hujan.csv",
            "--stations",
            "stations.geojson",
        ])
        .args([
            "--id-field",
            "KODE",
            "--catchment",
            "das.geojson",
            "--cell",
            "10",
        ])
        .args(["--na", "9999"])
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn rainfall_weights_rows_and_flagged_fill() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());

    // Without --fill: a row with a missing weighted station has no value.
    let o = run(dir.path(), &["--json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let j: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j["grid"]["points"], 10_000);
    let w: Vec<f64> = j["weights"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["weight"].as_f64().unwrap())
        .collect();
    assert_eq!(w, vec![0.5, 0.5, 0.0]);
    let rows = j["rows"].as_array().unwrap();
    close(rows[0]["p_mm"].as_f64().unwrap(), 15.0, "row 1");
    assert!(rows[1]["p_mm"].is_null());
    assert_eq!(rows[1]["missing"][0], "E");
    close(
        rows[2]["p_mm"].as_f64().unwrap(),
        5.0,
        "row 3 (OUT has weight 0)",
    );
    assert!(rows[3]["p_mm"].is_null(), "9999 is a missing code");
    assert_eq!(j["summary"]["values_filled"], 0);

    // With --fill nws-quadrant: E (row 2) from W (west, 600 m) and OUT (east, 1200 m):
    // weights 1/600^2 : 1/1200^2 = 4 : 1 -> (4*10 + 40) / 5 = 16; areal 0.5*10 + 0.5*16 = 13.
    let o = run(dir.path(), &["--fill", "nws-quadrant", "--out", "hasil"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let j: Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("hasil/rainfall.json")).unwrap())
            .unwrap();
    let rows = j["rows"].as_array().unwrap();
    close(rows[1]["p_mm"].as_f64().unwrap(), 13.0, "row 2 filled");
    assert_eq!(rows[1]["filled"][0], "E");
    let f = &j["filled"][0];
    close(f["value_mm"].as_f64().unwrap(), 16.0, "E estimate");
    assert_eq!(f["references"].as_array().unwrap().len(), 2);
    // Row 4: W missing, filled from E (east) and OUT (east, farther, same quadrant): E only.
    close(rows[3]["p_mm"].as_f64().unwrap(), 5.0, "row 4 filled");
    // OUT (weight 0) is never filled.
    assert!(j["filled"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["station"] != "OUT"));
    for name in [
        "rainfall_areal.csv",
        "rainfall_weights.csv",
        "rainfall_filled.csv",
        "rainfall.md",
    ] {
        assert!(dir.path().join("hasil").join(name).is_file(), "{name}");
    }
    let filled_csv = fs::read_to_string(dir.path().join("hasil/rainfall_filled.csv")).unwrap();
    assert!(
        filled_csv.contains("2024-02,E,16.000,nws-quadrant"),
        "{filled_csv}"
    );
    // The input CSV is never changed.
    assert!(fs::read_to_string(dir.path().join("hujan.csv"))
        .unwrap()
        .contains("2024-02,10,,40"));

    // Safe Mode: a second run refuses to overwrite the reports.
    let again = run(dir.path(), &["--fill", "nws-quadrant", "--out", "hasil"]);
    assert!(!again.status.success());
}

#[test]
fn rainfall_refuses_mismatched_inputs() {
    let dir = tempdir().unwrap();
    write_inputs(dir.path());
    let csv = |text: &str| fs::write(dir.path().join("hujan.csv"), text).unwrap();

    csv("DATE,W,E,OUT,X\n2024-01,1,2,3,4\n");
    let o = run(dir.path(), &[]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no station"),
        "unknown column"
    );

    csv("DATE,W,E\n2024-01,1,2\n");
    let o = run(dir.path(), &[]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("OUT"),
        "station without column"
    );

    csv("DATE,W,E,OUT\n2024-01,1,2,3\n");
    let o = geokit_bin()
        .current_dir(dir.path())
        .args([
            "hydro",
            "rainfall",
            "hujan.csv",
            "--stations",
            "stations.geojson",
        ])
        .args(["--id-field", "KODE", "--catchment", "das.geojson"])
        .output()
        .unwrap();
    assert!(!o.status.success(), "--cell is required");
}

#[test]
fn rainfall_over_mcp() {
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
        "params": { "name": "geokit_hydro", "arguments": {
            "action": "rainfall", "input": "hujan.csv", "stations": "stations.geojson",
            "id_field": "KODE", "catchment": "das.geojson", "cell": 10, "na": "9999",
            "fill": "nws-quadrant" } }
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
    close(j["rows"][1]["p_mm"].as_f64().unwrap(), 13.0, "MCP row 2");
}
