//! Integration tests for `geokit hydro cn` (CLI and MCP stdio).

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
    assert!((a - b).abs() <= 1e-3, "{what}: got {a}, want {b}");
}

/// NEH-630 eq. 10-11 / 10-12, Ia = 0.2 S.
fn q_mm(p: f64, cn: f64) -> f64 {
    let s = 25400.0 / cn - 254.0;
    let ia = 0.2 * s;
    if p > ia {
        (p - ia).powi(2) / (p - ia + s)
    } else {
        0.0
    }
}

fn square(x0: f64, w: f64, h: f64) -> Value {
    let y0 = 9_200_000.0;
    serde_json::json!([
        [x0, y0],
        [x0 + w, y0],
        [x0 + w, y0 + h],
        [x0, y0 + h],
        [x0, y0]
    ])
}

/// Sawah C 1 ha, Permukiman D 2 ha with a 0.25 ha hole, Hutan Mangrove Sekunder B/D 1 ha,
/// Awan 0.5 ha, in UTM 49S.
fn write_land_units(path: &Path) {
    let hole = serde_json::json!([
        [401_050.0, 9_200_025.0],
        [401_050.0, 9_200_075.0],
        [401_100.0, 9_200_075.0],
        [401_100.0, 9_200_025.0],
        [401_050.0, 9_200_025.0]
    ]);
    let feat = |pl: &str, hsg: &str, rings: Vec<Value>| {
        serde_json::json!({"type": "Feature", "properties": {"PL": pl, "HSG": hsg},
            "geometry": {"type": "Polygon", "coordinates": rings}})
    };
    let doc = serde_json::json!({
        "type": "FeatureCollection",
        "crs": {"type": "name", "properties": {"name": "EPSG:32749"}},
        "features": [
            feat("Sawah", "C", vec![square(400_000.0, 100.0, 100.0)]),
            feat("Permukiman", "D", vec![square(401_000.0, 200.0, 100.0), hole]),
            feat("Hutan Mangrove Sekunder", "B/D", vec![square(402_000.0, 100.0, 100.0)]),
            feat("Awan", "", vec![square(403_000.0, 100.0, 50.0)]),
        ]
    });
    fs::write(path, doc.to_string()).unwrap();
}

fn write_lookup(path: &Path) {
    // Excel in an Indonesian locale: BOM and ';'.
    fs::write(
        path,
        "\u{feff}class;a;b;c;d;source\r\nHutan Mangrove Sekunder;36;60;73;79;uji lookup\r\n",
    )
    .unwrap();
}

const CLASS_ARGS: [&str; 9] = [
    "--rain-mm",
    "100",
    "--lulc-field",
    "PL",
    "--hsg-field",
    "HSG",
    "--preset",
    "klhk-tr55",
    "--json",
];

#[test]
fn cn_cli_preset_lookup_composite_wetland_range_and_safe_mode() {
    let dir = tempdir().unwrap();
    let lu = dir.path().join("lahan.geojson");
    let lk = dir.path().join("cn_lahan_basah.csv");
    write_land_units(&lu);
    write_lookup(&lk);

    // Mangrove has no default CN: refused with its area and the --lookup hint.
    let res = geokit_bin()
        .args(["hydro", "cn", lu.to_str().unwrap()])
        .args(CLASS_ARGS)
        .args(["--dual-hsg", "undrained"])
        .output()
        .unwrap();
    assert!(!res.status.success());
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(
        err.contains("Hutan Mangrove Sekunder")
            && err.contains("1.00 ha")
            && err.contains("--lookup"),
        "{err}"
    );

    // Dual group B/D needs --dual-hsg.
    let res = geokit_bin()
        .args(["hydro", "cn", lu.to_str().unwrap()])
        .args(CLASS_ARGS)
        .args(["--lookup", lk.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!res.status.success());
    assert!(String::from_utf8_lossy(&res.stderr).contains("--dual-hsg"));

    let out = dir.path().join("hasil");
    let run = |extra: &[&str]| {
        geokit_bin()
            .args(["hydro", "cn", lu.to_str().unwrap()])
            .args(CLASS_ARGS)
            .args(["--lookup", lk.to_str().unwrap(), "--dual-hsg", "undrained"])
            .args(["--out", out.to_str().unwrap()])
            .args(extra)
            .output()
            .unwrap()
    };
    let res = run(&[]);
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let p: Value = serde_json::from_slice(&res.stdout).unwrap();
    let s = &p["summary"];
    close(
        s["area_ha"].as_f64().unwrap(),
        3.75,
        "area (hole removed, cloud excluded)",
    );
    close(s["excluded_area_ha"].as_f64().unwrap(), 0.5, "cloud");
    // (79*1 + 92*1.75 + 85*1) / 3.75 = 86.667
    let cn = 325.0 / 3.75;
    close(s["cn_composite"].as_f64().unwrap(), cn, "composite CN");
    close(
        s["q_composite_mm"].as_f64().unwrap(),
        q_mm(100.0, cn),
        "Q composite",
    );
    let qd = (q_mm(100.0, 79.0) + 1.75 * q_mm(100.0, 92.0) + q_mm(100.0, 85.0)) / 3.75;
    close(s["q_distributed_mm"].as_f64().unwrap(), qd, "Q distributed");

    let classes = p["classes"].as_array().unwrap();
    let mangrove = classes
        .iter()
        .find(|c| c["class"] == "Hutan Mangrove Sekunder")
        .unwrap();
    assert_eq!(mangrove["hsg"], "D");
    assert_eq!(mangrove["source"], "uji lookup");
    let sawah = classes.iter().find(|c| c["class"] == "Sawah").unwrap();
    assert_eq!(sawah["cn_ii"].as_f64(), Some(85.0));
    assert!(sawah["source"].as_str().unwrap().contains("SNI 2415:2016"));

    // Wetland/paddy share and the CN-source sensitivity (Krisnayanti: mangrove 100, sawah C 78).
    let w = &p["wetland"];
    close(
        w["area_pct"].as_f64().unwrap(),
        200.0 / 3.75,
        "wetland share",
    );
    let kris = w["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "krisnayanti_2021")
        .unwrap();
    close(
        kris["cn_composite"].as_f64().unwrap(),
        339.0 / 3.75,
        "Krisnayanti composite",
    );
    let range = w["q_composite_range_mm"].as_array().unwrap();
    assert!(range[0].as_f64().unwrap() < range[1].as_f64().unwrap());

    let notes = p["provenance"]["notes"].to_string();
    assert!(
        notes.contains("DRAFT ASSUMPTION") && notes.contains("0.50 ha of cloud"),
        "{notes}"
    );
    assert!(p["provenance"]["method_source"]
        .as_str()
        .unwrap()
        .contains("Engineering Handbook Part 630"));

    let csv = fs::read_to_string(out.join("curve_number.csv")).unwrap();
    assert!(
        csv.starts_with("class,hsg,area_ha,area_pct,cn_ii,cn,q_mm,wetland,source"),
        "{csv}"
    );
    let md = fs::read_to_string(out.join("curve_number.md")).unwrap();
    assert!(
        md.contains("krisnayanti_2021") && md.contains("## Provenance"),
        "{md}"
    );

    // Safe Mode: a second run refuses to overwrite and leaves the report untouched.
    let before = fs::read_to_string(out.join("curve_number.json")).unwrap();
    let dup = run(&["--arc", "3"]);
    assert!(!dup.status.success());
    assert!(String::from_utf8_lossy(&dup.stderr).contains("--overwrite"));
    assert_eq!(
        fs::read_to_string(out.join("curve_number.json")).unwrap(),
        before
    );
    let again = run(&["--arc", "3", "--overwrite"]);
    assert!(
        again.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&again.stderr)
    );
}

#[test]
fn cn_cli_csv_with_cn_field_arc_iii_and_ia_ratio_note() {
    let dir = tempdir().unwrap();
    let csv = dir.path().join("unit.csv");
    fs::write(&csv, "ID,CN,LUAS\n1,70,2\n2,90,2\n").unwrap();
    let md = dir.path().join("cn.md");
    let res = geokit_bin()
        .args(["hydro", "cn", csv.to_str().unwrap(), "--rain-mm", "50"])
        .args(["--cn-field", "CN", "--area-field", "LUAS", "--arc", "3"])
        .args([
            "--ia-ratio",
            "0.05",
            "--out",
            md.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let p: Value = serde_json::from_slice(&res.stdout).unwrap();
    close(
        p["summary"]["cn_ii_composite"].as_f64().unwrap(),
        80.0,
        "CN II",
    );
    // NEH-630 Table 10-1: CN II 80 -> ARC III 91.
    close(
        p["summary"]["cn_composite"].as_f64().unwrap(),
        91.0,
        "CN III",
    );
    assert!(p["wetland"].is_null());
    assert!(p["provenance"]["notes"]
        .to_string()
        .contains("differs from 0.2"));
    assert!(md.is_file());
    assert!(
        !dir.path().join("cn.csv").exists(),
        "a single .md target writes only that file"
    );

    // Missing area column and non-CN values are refused.
    let res = geokit_bin()
        .args([
            "hydro",
            "cn",
            csv.to_str().unwrap(),
            "--rain-mm",
            "50",
            "--cn-field",
            "CN",
        ])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&res.stderr).contains("AREA_HA"));
    fs::write(&csv, "CN,AREA_HA\n120,1\n").unwrap();
    let res = geokit_bin()
        .args([
            "hydro",
            "cn",
            csv.to_str().unwrap(),
            "--rain-mm",
            "50",
            "--cn-field",
            "CN",
        ])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&res.stderr).contains("(0, 100]"));
}

#[test]
fn cn_cli_refuses_unprojected_vectors_and_paths_outside_workspace_root() {
    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let wgs = root.path().join("wgs.geojson");
    fs::write(
        &wgs,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"CN":80},"geometry":{"type":"Polygon","coordinates":[[[110,-7],[110.1,-7],[110.1,-7.1],[110,-7]]]}}]}"#,
    )
    .unwrap();
    let res = geokit_bin()
        .args([
            "hydro",
            "cn",
            wgs.to_str().unwrap(),
            "--rain-mm",
            "80",
            "--cn-field",
            "CN",
        ])
        .output()
        .unwrap();
    assert!(!res.status.success());
    assert!(String::from_utf8_lossy(&res.stderr).contains("needs metres"));

    let lu = root.path().join("lahan.geojson");
    write_land_units(&lu);
    let lk_in = root.path().join("lk.csv");
    write_lookup(&lk_in);
    let lk_out = outside.path().join("lk.csv");
    write_lookup(&lk_out);
    let out = outside.path().join("hasil");
    for extra in [
        vec!["--lookup", lk_out.to_str().unwrap()],
        vec![
            "--out",
            out.to_str().unwrap(),
            "--lookup",
            lk_in.to_str().unwrap(),
        ],
    ] {
        let res = geokit_bin()
            .env("GEOKIT_WORKSPACE_ROOT", root.path())
            .args(["hydro", "cn", lu.to_str().unwrap()])
            .args(CLASS_ARGS)
            .args(["--dual-hsg", "drained"])
            .args(&extra)
            .output()
            .unwrap();
        assert!(!res.status.success());
        assert!(String::from_utf8_lossy(&res.stderr).contains("GEOKIT_WORKSPACE_ROOT"));
    }
    assert!(!out.exists(), "nothing may be created outside the root");
}

/// Sends geokit_hydro tools/call requests to `geokit mcp`; one parsed response per request.
fn mcp_calls(env: &[(&str, &str)], calls: &[String]) -> Vec<Value> {
    let mut cmd = geokit_bin();
    cmd.arg("mcp");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let lines: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(i, args)| {
            format!(
                r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"geokit_hydro","arguments":{args}}}}}"#,
                i + 1
            )
        })
        .collect();
    let writer = std::thread::spawn(move || {
        for l in lines {
            writeln!(stdin, "{l}").unwrap();
        }
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn cn_over_mcp_readonly_workspace_root_and_validation() {
    let dir = tempdir().unwrap();
    let lu = dir.path().join("lahan.geojson");
    let lk = dir.path().join("lk.csv");
    write_land_units(&lu);
    write_lookup(&lk);
    let j = |p: &Path| serde_json::to_string(p.to_str().unwrap()).unwrap();
    let (lu_j, lk_j, out_j) = (j(&lu), j(&lk), j(&dir.path().join("hasil")));
    let base = format!(
        r#""action":"cn","input":{lu_j},"rain_mm":100,"lulc_field":"PL","hsg_field":"HSG","preset":"klhk-tr55","lookup":{lk_j},"dual_hsg":"undrained""#
    );

    let calls = vec![
        // Read-only (no out): allowed under GEOKIT_MCP_READONLY.
        format!("{{{base},\"arc\":2}}"),
        // Writes a report: blocked in read-only mode.
        format!("{{{base},\"out\":{out_j}}}"),
        // Missing rain_mm.
        format!(r#"{{"action":"cn","input":{lu_j},"cn_field":"CN"}}"#),
    ];
    let res = mcp_calls(&[("GEOKIT_MCP_READONLY", "1")], &calls);
    assert_eq!(res.len(), 3);
    assert_eq!(res[0]["result"]["isError"], false, "{}", res[0]);
    let text = res[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("\"cn_composite\": 86.667"), "{text}");
    assert_eq!(res[1]["result"]["isError"], true);
    assert!(res[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("GEOKIT_MCP_READONLY"));
    assert!(!dir.path().join("hasil").exists());
    assert_eq!(res[2]["result"]["isError"], true);
    assert!(res[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("rain_mm"));

    // A lookup outside GEOKIT_WORKSPACE_ROOT is refused before the CLI runs.
    let outside = tempdir().unwrap();
    let lk_out = outside.path().join("lk.csv");
    write_lookup(&lk_out);
    let root = dir.path().to_str().unwrap().to_string();
    let calls = vec![
        format!(
            r#"{{"action":"cn","input":{lu_j},"rain_mm":100,"lulc_field":"PL","hsg_field":"HSG","preset":"klhk-tr55","lookup":{},"dual_hsg":"undrained"}}"#,
            j(&lk_out)
        ),
        format!("{{{base},\"out\":{out_j}}}"),
    ];
    let res = mcp_calls(&[("GEOKIT_WORKSPACE_ROOT", root.as_str())], &calls);
    assert_eq!(res[0]["result"]["isError"], true, "{}", res[0]);
    assert!(res[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("GEOKIT_WORKSPACE_ROOT"));
    assert_eq!(res[1]["result"]["isError"], false, "{}", res[1]);
    assert!(dir.path().join("hasil").join("curve_number.json").is_file());
}

/// Raster mode checks that run before ArcGIS starts (no ArcGIS needed, safe on CI).
#[test]
fn cn_raster_mode_validates_before_arcgis_runs() {
    let dir = tempdir().unwrap();
    let lc = dir.path().join("tutupan.tif");
    fs::write(&lc, b"not read before the checks").unwrap();
    let hsg = dir.path().join("tanah.geojson");
    write_land_units(&hsg);
    let lk = dir.path().join("lk.csv");
    write_lookup(&lk);
    let base = |extra: &[&str]| {
        let mut c = geokit_bin();
        c.args(["hydro", "cn", lc.to_str().unwrap(), "--rain-mm", "100"])
            .args(["--preset", "klhk-tr55", "--lookup", lk.to_str().unwrap()])
            .args(extra);
        c.output().unwrap()
    };
    let err = |o: std::process::Output| String::from_utf8_lossy(&o.stderr).to_string();

    let e = err(base(&[]));
    assert!(e.contains("needs --hsg-layer"), "{e}");
    let e = err(geokit_bin()
        .args([
            "hydro",
            "cn",
            lc.to_str().unwrap(),
            "--rain-mm",
            "100",
            "--cn-field",
            "CN",
        ])
        .output()
        .unwrap());
    assert!(e.contains("--cn-field is for vector"), "{e}");
    let hsg_s = hsg.to_str().unwrap();
    let e = err(base(&["--engine", "arcmap", "--hsg-layer", hsg_s]));
    assert!(e.contains("runs on ArcGIS Pro"), "{e}");
    let e = err(base(&["--engine", "arcgis", "--hsg-layer", hsg_s]));
    assert!(e.contains("pass --hsg-field"), "{e}");

    // Safe Mode: an existing cn.tif is refused before ArcGIS runs.
    let ras = dir.path().join("raster");
    fs::create_dir_all(&ras).unwrap();
    fs::write(ras.join("cn.tif"), b"old").unwrap();
    let e = err(base(&[
        "--engine",
        "arcgis",
        "--hsg-layer",
        hsg_s,
        "--hsg-field",
        "HSG",
        "--raster-out",
        ras.to_str().unwrap(),
    ]));
    assert!(e.contains("--overwrite"), "{e}");
    assert_eq!(fs::read(ras.join("cn.tif")).unwrap(), b"old");

    // A vector input does not take raster options.
    let e = err(geokit_bin()
        .args(["hydro", "cn", hsg_s, "--rain-mm", "100", "--cn-field", "CN"])
        .args(["--raster-out", ras.to_str().unwrap()])
        .output()
        .unwrap());
    assert!(e.contains("for a land-cover raster input"), "{e}");

    // GEOKIT_WORKSPACE_ROOT covers --hsg-layer and --raster-out.
    let outside = tempdir().unwrap();
    let hsg_out = outside.path().join("tanah.geojson");
    write_land_units(&hsg_out);
    for extra in [
        vec![
            "--hsg-layer",
            hsg_out.to_str().unwrap(),
            "--hsg-field",
            "HSG",
        ],
        vec![
            "--hsg-layer",
            hsg_s,
            "--hsg-field",
            "HSG",
            "--raster-out",
            outside.path().to_str().unwrap(),
        ],
    ] {
        let res = geokit_bin()
            .env("GEOKIT_WORKSPACE_ROOT", dir.path())
            .args([
                "--engine",
                "arcgis",
                "hydro",
                "cn",
                lc.to_str().unwrap(),
                "--rain-mm",
                "100",
            ])
            .args(["--preset", "klhk-tr55", "--lookup", lk.to_str().unwrap()])
            .args(&extra)
            .output()
            .unwrap();
        assert!(!res.status.success());
        assert!(err(res).contains("GEOKIT_WORKSPACE_ROOT"));
    }

    // MCP: raster_out makes cn a write, refused under GEOKIT_MCP_READONLY.
    let j = |p: &Path| serde_json::to_string(p.to_str().unwrap()).unwrap();
    let res = mcp_calls(
        &[("GEOKIT_MCP_READONLY", "1")],
        &[format!(
            r#"{{"action":"cn","input":{},"rain_mm":100,"preset":"klhk-tr55","hsg_layer":{},"hsg_field":"HSG","raster_out":{}}}"#,
            j(&lc),
            j(&hsg),
            j(&dir.path().join("baru"))
        )],
    );
    assert_eq!(res[0]["result"]["isError"], true, "{}", res[0]);
    assert!(res[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("GEOKIT_MCP_READONLY"));
}
