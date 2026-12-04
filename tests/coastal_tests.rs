//! Integration tests for `geokit coastal shoreline` (CLI and MCP stdio).

use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::tempdir;

fn geokit_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_geokit"));
    cmd.env_remove("GEOKIT_WORKSPACE_ROOT")
        .env_remove("GEOKIT_MCP_READONLY")
        .env_remove("GEOKIT_OVERWRITE");
    cmd
}

const Y0: f64 = 9_230_000.0;

fn line_geojson(path: &Path, epsg: Option<u32>, lines: &[Vec<[f64; 2]>], props: Value) {
    let feats: Vec<Value> = lines
        .iter()
        .map(|l| json!({"type": "Feature", "properties": props, "geometry": {"type": "LineString", "coordinates": l}}))
        .collect();
    let mut fc = json!({"type": "FeatureCollection", "features": feats});
    if let Some(e) = epsg {
        fc["crs"] =
            json!({"type": "name", "properties": {"name": format!("urn:ogc:def:crs:EPSG::{e}")}});
    }
    fs::write(path, fc.to_string()).unwrap();
}

/// Eastward baseline (sea to the south = right side) and four parallel shorelines whose
/// distances are the catalog golden test: 120, 112, 95 and 88 m (`dsas_usgs.toml`).
fn golden_coast(dir: &Path) -> (PathBuf, String) {
    let base = dir.join("baseline.geojson");
    line_geojson(
        &base,
        Some(32749),
        &[vec![[430_000.0, Y0], [431_000.0, Y0]]],
        json!({}),
    );
    let mut items = Vec::new();
    for (year, d, unc) in [
        (2000, 120.0, 5.0),
        (2005, 112.0, 5.0),
        (2015, 95.0, 3.0),
        (2020, 88.0, 2.0),
    ] {
        let p = dir.join(format!("garis_{year}.geojson"));
        line_geojson(
            &p,
            Some(32749),
            &[vec![[429_900.0, Y0 - d], [431_100.0, Y0 - d]]],
            json!({}),
        );
        items.push(format!("{}:{year}-01-01:{unc}", p.display()));
    }
    (base, items.join(","))
}

fn shoreline_cmd(base: &Path, items: &str, out: &Path) -> Command {
    let mut c = geokit_bin();
    c.args(["coastal", "shoreline", "--baseline", base.to_str().unwrap()])
        .args([
            "--shorelines",
            items,
            "--spacing-m",
            "250",
            "--length-m",
            "500",
        ])
        .args(["--out", out.to_str().unwrap()]);
    c
}

fn close(v: &Value, want: f64, what: &str) {
    let got = v.as_f64().unwrap_or(f64::NAN);
    assert!((got - want).abs() <= 1e-4, "{what}: got {got}, want {want}");
}

#[test]
fn shoreline_golden_coast_outputs_and_safe_mode() {
    let dir = tempdir().unwrap();
    let (base, items) = golden_coast(dir.path());
    let out = dir.path().join("hasil");
    let res = shoreline_cmd(&base, &items, &out)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let report: Value = serde_json::from_slice(&res.stdout).unwrap();
    assert_eq!(report["summary"]["transects"], 5);
    assert_eq!(report["summary"]["abrasi"], 5);
    assert_eq!(report["summary"]["abrasi_pct"], 100.0);
    close(
        &report["summary"]["mean_abrasion_myr"],
        -1.62,
        "mean abrasion = LRR",
    );

    let tr: Value =
        serde_json::from_str(&fs::read_to_string(out.join("transects_stats.geojson")).unwrap())
            .unwrap();
    assert_eq!(
        tr["crs"]["properties"]["name"],
        "urn:ogc:def:crs:EPSG::32749"
    );
    let feats = tr["features"].as_array().unwrap();
    assert_eq!(feats.len(), 5);
    for f in feats {
        let p = &f["properties"];
        assert_eq!(p["N_SHORE"], 4);
        close(&p["SCE_M"], 32.0, "SCE");
        close(&p["NSM_M"], -32.0, "NSM");
        close(&p["EPR_MYR"], -1.6, "EPR");
        close(&p["EPR_UNC"], 0.269258, "EPRunc");
        close(&p["LRR_MYR"], -1.62, "LRR");
        close(&p["LSE_M"], 0.570088, "LSE");
        close(&p["LR2"], 0.999010, "LR2");
        close(&p["WLR_MYR"], -1.596704, "WLR");
        close(&p["WSE"], 0.203612, "WSE");
        close(&p["WR2"], 0.998301, "WR2");
        assert_eq!(p["KELAS"], "Abrasi");
        // Transect runs from the baseline 500 m to the south.
        let c = f["geometry"]["coordinates"].as_array().unwrap();
        close(&c[0][1], Y0, "start y");
        close(&c[1][1], Y0 - 500.0, "end y");
    }
    let pts: Value =
        serde_json::from_str(&fs::read_to_string(out.join("intersections.geojson")).unwrap())
            .unwrap();
    assert_eq!(pts["features"].as_array().unwrap().len(), 20);

    for f in [
        "transects_stats.shp",
        "transects_stats.shx",
        "transects_stats.dbf",
        "transects_stats.prj",
    ] {
        assert!(out.join(f).is_file(), "{f}");
    }
    assert!(fs::read_to_string(out.join("transects_stats.prj"))
        .unwrap()
        .contains("UTM_Zone_49S"));
    let md = fs::read_to_string(out.join("shoreline_summary.md")).unwrap();
    assert!(
        md.contains("2018-1179") && md.contains("positive = accretion"),
        "{md}"
    );
    let csv = fs::read_to_string(out.join("shoreline_summary.csv")).unwrap();
    assert!(
        csv.starts_with("ITEM,VALUE\n") && csv.contains("abrasi,5"),
        "{csv}"
    );

    // Safe Mode: a second run is refused and leaves the outputs untouched.
    let before = fs::read_to_string(out.join("transects_stats.geojson")).unwrap();
    let dup = shoreline_cmd(&base, &items, &out).output().unwrap();
    assert!(!dup.status.success());
    assert!(String::from_utf8_lossy(&dup.stderr).contains("--overwrite"));
    assert_eq!(
        fs::read_to_string(out.join("transects_stats.geojson")).unwrap(),
        before
    );
    let again = shoreline_cmd(&base, &items, &out)
        .arg("--overwrite")
        .output()
        .unwrap();
    assert!(
        again.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&again.stderr)
    );
}

#[test]
fn shoreline_input_errors_are_clear() {
    let dir = tempdir().unwrap();
    let (base, items) = golden_coast(dir.path());
    let out = dir.path().join("hasil");
    let err = |c: &mut Command| {
        let r = c.output().unwrap();
        assert!(!r.status.success());
        String::from_utf8_lossy(&r.stderr).to_string()
    };

    // Degrees (no crs member) are refused.
    let wgs = dir.path().join("wgs.geojson");
    line_geojson(&wgs, None, &[vec![[110.0, -7.0], [110.1, -7.0]]], json!({}));
    let e = err(&mut shoreline_cmd(&wgs, &items, &out));
    assert!(
        e.contains("degrees") && e.contains("geokit gp project"),
        "{e}"
    );

    // A shoreline in another UTM zone is refused.
    let other = dir.path().join("zona50.geojson");
    line_geojson(
        &other,
        Some(32750),
        &[vec![[429_900.0, Y0 - 50.0], [431_100.0, Y0 - 50.0]]],
        json!({}),
    );
    let mixed = format!("{items},{}:2022-01-01", other.display());
    let e = err(&mut shoreline_cmd(&base, &mixed, &out));
    assert!(e.contains("same CRS"), "{e}");

    // One date only.
    let one = items.split(',').next().unwrap().to_string();
    let e = err(&mut shoreline_cmd(&base, &one, &out));
    assert!(e.contains("at least 2"), "{e}");

    // Ambiguous day-first date.
    let bad = items.replacen("2000-01-01", "01/01/2000", 1);
    assert!(err(&mut shoreline_cmd(&base, &bad, &out)).contains("Invalid shoreline"));
    assert!(!out.exists(), "failed runs create nothing");
}

#[test]
fn shoreline_dir_mode_reads_dates_and_uncertainty_from_attributes() {
    let dir = tempdir().unwrap();
    let base = dir.path().join("baseline.geojson");
    line_geojson(
        &base,
        Some(32749),
        &[vec![[430_000.0, Y0], [431_000.0, Y0]]],
        json!({}),
    );
    let lines = dir.path().join("garis");
    fs::create_dir_all(&lines).unwrap();
    line_geojson(
        &lines.join("a.geojson"),
        Some(32749),
        &[vec![[429_900.0, Y0 - 100.0], [431_100.0, Y0 - 100.0]]],
        json!({"TANGGAL": "2010-01-01", "UNC": 4.0}),
    );
    line_geojson(
        &lines.join("b.geojson"),
        Some(32749),
        &[vec![[429_900.0, Y0 - 140.0], [431_100.0, Y0 - 140.0]]],
        json!({"TANGGAL": "20200101"}),
    );
    let out = dir.path().join("hasil");
    let res = geokit_bin()
        .args(["coastal", "shoreline", "--baseline", base.to_str().unwrap()])
        .args([
            "--shorelines-dir",
            lines.to_str().unwrap(),
            "--date-field",
            "tanggal",
            "--unc-field",
            "UNC",
        ])
        .args([
            "--spacing-m",
            "500",
            "--length-m",
            "300",
            "--default-unc-m",
            "3",
        ])
        .args(["--out", out.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let report: Value = serde_json::from_slice(&res.stdout).unwrap();
    // Moved 40 m seaward in 10 years: +4 m/yr, EPRunc = sqrt(4^2 + 3^2) / 10 = 0.5.
    assert_eq!(report["summary"]["akresi"], 3);
    close(&report["summary"]["mean_accretion_myr"], 4.0, "EPR");
    let notes = report["provenance"]["notes"].to_string();
    assert!(
        notes.contains("3 m used for") && notes.contains("b.geojson"),
        "{notes}"
    );
    let tr: Value =
        serde_json::from_str(&fs::read_to_string(out.join("transects_stats.geojson")).unwrap())
            .unwrap();
    let p = &tr["features"][0]["properties"];
    close(&p["EPR_UNC"], 0.5, "EPRunc");
    assert!(p["LRR_MYR"].is_null(), "two shorelines: no regression");
}

#[test]
fn shoreline_respects_workspace_root() {
    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let (base, items) = golden_coast(root.path());
    let out = outside.path().join("hasil");
    let r = shoreline_cmd(&base, &items, &out)
        .env("GEOKIT_WORKSPACE_ROOT", root.path())
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("GEOKIT_WORKSPACE_ROOT"));
    assert!(!out.exists());
    // A shoreline outside the root is refused too.
    let (_, outside_items) = golden_coast(outside.path());
    let r = shoreline_cmd(&base, &outside_items, &root.path().join("hasil"))
        .env("GEOKIT_WORKSPACE_ROOT", root.path())
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(!root.path().join("hasil").exists());
}

#[test]
fn shoreline_over_mcp() {
    let dir = tempdir().unwrap();
    let (base, items) = golden_coast(dir.path());
    let out = dir.path().join("hasil");
    let args = json!({
        "action": "shoreline", "baseline": base.to_str().unwrap(), "shorelines": items,
        "spacing_m": 250, "length_m": 500, "out": out.to_str().unwrap(),
    });
    let calls = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "geokit_coastal", "arguments": args}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "geokit_coastal", "arguments": {"action": "shoreline"}}}),
    ];
    let mut child = geokit_bin()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let lines: Vec<String> = calls.iter().map(|c| c.to_string()).collect();
    let writer = std::thread::spawn(move || {
        for l in lines {
            writeln!(stdin, "{l}").unwrap();
        }
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let res: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(res.len(), 2);
    assert_eq!(res[0]["result"]["isError"], false, "{}", res[0]);
    let text = res[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("\"abrasi\": 5"), "{text}");
    assert!(out.join("transects_stats.shp").is_file());
    assert_eq!(res[1]["result"]["isError"], true);

    // Read-only mode blocks it (it always writes).
    let mut child = geokit_bin()
        .arg("mcp")
        .env("GEOKIT_MCP_READONLY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let line = calls[0].to_string();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || writeln!(stdin, "{line}").unwrap());
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let r: Value = serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim()).unwrap();
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("GEOKIT_MCP_READONLY"));
}
