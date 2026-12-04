//! Integration tests for `geokit hydro usle` (CLI and MCP stdio).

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

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

const FACTOR_ARGS: [&str; 8] = [
    "--k-field",
    "K",
    "--ls-field",
    "LS",
    "--c-field",
    "C",
    "--p-field",
    "P",
];

/// R 960, K 0.25, C 0.125, P 1: A = 30 * LS, all exact in binary. LS picks A on the class
/// boundaries 15, 60, 180, 480 and solum 91, 90, 60, 30 on the solum boundaries.
fn write_units(path: &Path) {
    fs::write(
        path,
        "\u{feff}ID;DAS;AREA_HA;R;K;LS;C;P;SOLUM\r\n\
         u1;Hulu;10;960;0,25;0,5;0,125;1;91\r\n\
         u2;Hulu;20;960;0,25;2;0,125;1;90\r\n\
         u3;Hilir;5;960;0,25;6;0,125;1;60\r\n\
         u4;Hilir;8;960;0,25;16;0,125;1;30\r\n\
         u5;Hilir;2;960;0,25;0,25;0,125;1;10\r\n",
    )
    .unwrap();
}

fn run_json(args: &[&str]) -> Value {
    let out = geokit_bin().args(args).arg("--json").output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn usle_cli_classes_tbe_and_sediment_per_subbasin() {
    let dir = tempdir().unwrap();
    let units = dir.path().join("lahan.csv");
    write_units(&units);
    let u = units.to_str().unwrap();
    let mut args = vec!["hydro", "usle", u, "--r-field", "R"];
    args.extend(FACTOR_ARGS);
    args.extend([
        "--solum-field",
        "SOLUM",
        "--subbasin-field",
        "DAS",
        "--id-field",
        "ID",
        "--sdr",
        "vanoni",
    ]);
    let v = run_json(&args);

    let rows = v["units"].as_array().unwrap();
    let want = [
        ("u1", 15.0, "II", "Dalam >90", "R-I"),
        ("u2", 60.0, "III", "Sedang 60-90", "B-III"),
        ("u3", 180.0, "IV", "Sedang 60-90", "SB-IV"),
        ("u4", 480.0, "V", "Dangkal 30-60", "SB-IV"),
        ("u5", 7.5, "I", "Sangat dangkal <30", "B-III"),
    ];
    for (row, (id, a, class, solum, tbe)) in rows.iter().zip(want) {
        assert_eq!(row["id"], id);
        close(num(&row["a_t_ha_yr"]), a, id);
        assert_eq!(row["erosion_class"], class, "{id}");
        assert_eq!(row["solum_class"], solum, "{id}");
        assert_eq!(row["tbe"], tbe, "{id}");
    }
    // Erosion: 150 + 1200 + 900 + 3840 + 15 t/yr over 45 ha.
    close(num(&v["summary"]["erosion_t_yr"]), 6105.0, "erosion");
    close(num(&v["summary"]["area_ha"]), 45.0, "area");
    close(
        num(&v["summary"]["mean_a_t_ha_yr"]),
        6105.0 / 45.0,
        "mean A",
    );
    let tbe: Vec<(String, f64)> = v["tbe"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["tbe"].as_str().unwrap().to_string(), num(&r["area_ha"])))
        .collect();
    assert_eq!(
        tbe,
        [
            ("SR-0".to_string(), 0.0),
            ("R-I".into(), 10.0),
            ("S-II".into(), 0.0),
            ("B-III".into(), 22.0),
            ("SB-IV".into(), 13.0)
        ]
    );

    // Vanoni per sub-catchment, bulk density 1.2: mm = SY_ha / 12.
    let sed = v["sediment"]["subbasins"].as_array().unwrap();
    assert_eq!(v["sediment"]["method"], "vanoni");
    for (row, (name, ha, e)) in sed
        .iter()
        .zip([("Hilir", 15.0, 4755.0), ("Hulu", 30.0, 1350.0)])
    {
        let sdr = 0.4724 * (ha / 100.0_f64).powf(-0.125);
        assert_eq!(row["subbasin"], name);
        close(num(&row["erosion_t_yr"]), e, name);
        close(num(&row["sdr"]), sdr, name);
        close(num(&row["sediment_yield_t_yr"]), e * sdr, name);
        close(num(&row["soil_loss_mm_yr"]), e * sdr / ha / 12.0, name);
    }
}

#[test]
fn usle_cli_r_from_rainfall_csv_reports_and_no_default_sdr() {
    let dir = tempdir().unwrap();
    let units = dir.path().join("lahan.csv");
    write_units(&units);
    let rain = dir.path().join("hujan.csv");
    let months = [
        "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
    ];
    let mut text = String::from("MONTH,RAIN_CM\n");
    for (i, m) in months.iter().enumerate() {
        text.push_str(&format!("{m},{}\n", 10 + i));
    }
    fs::write(&rain, &text).unwrap();
    let want_r: f64 = (0..12).map(|i| 2.21 * f64::from(10 + i).powf(1.36)).sum();

    let out = dir.path().join("hasil");
    let mut args = vec![
        "hydro",
        "usle",
        units.to_str().unwrap(),
        "--r-csv",
        rain.to_str().unwrap(),
        "--r-method",
        "lenvain",
        "--out",
        out.to_str().unwrap(),
    ];
    args.extend(FACTOR_ARGS);
    let v = run_json(&args);
    close(num(&v["r"]["value"]), want_r, "R lenvain");
    close(
        num(&v["units"][0]["a_t_ha_yr"]),
        (want_r * 1000.0).round() / 1000.0 * 0.25 * 0.5 * 0.125,
        "A u1",
    );
    assert!(v["sediment"].is_null() && v["tbe"].is_null());
    let notes = v["provenance"]["notes"].to_string();
    assert!(notes.contains("--sdr vanoni|boyce|usda"), "{notes}");
    assert!(notes.contains("10 years"), "{notes}");
    for ext in ["csv", "md", "json"] {
        assert!(out.join(format!("usle.{ext}")).is_file(), "usle.{ext}");
    }
    let csv = fs::read_to_string(out.join("usle.csv")).unwrap();
    assert!(
        csv.starts_with("ID,AREA_HA,R,K,LS,C,P,A_T_HA_YR,EROSION_CLASS,EROSION_T_YR\n"),
        "{csv}"
    );
    let md = fs::read_to_string(out.join("usle.md")).unwrap();
    assert!(md.contains("## Erosion classes") && md.contains("## Provenance"));

    // Bols needs RAIN_DAYS and MAXP_CM.
    let mut args = vec![
        "hydro",
        "usle",
        units.to_str().unwrap(),
        "--r-csv",
        rain.to_str().unwrap(),
        "--r-method",
        "bols",
    ];
    args.extend(FACTOR_ARGS);
    let o = geokit_bin().args(&args).output().unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("RAIN_DAYS"));
}

#[test]
fn usle_cli_refuses_bad_factors_and_missing_r() {
    let dir = tempdir().unwrap();
    let units = dir.path().join("lahan.csv");
    let u = units.to_str().unwrap();
    let fail = |body: &str, extra: &[&str]| -> String {
        fs::write(&units, body).unwrap();
        let mut args = vec!["hydro", "usle", u];
        args.extend(extra);
        args.extend(FACTOR_ARGS);
        let o = geokit_bin().args(&args).output().unwrap();
        assert!(!o.status.success(), "{body}");
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let head = "AREA_HA,R,K,LS,C,P\n";
    let err = fail(&format!("{head}1,1000,0.2,1,1.5,1\n"), &["--r-field", "R"]);
    assert!(err.contains("C = 1.5 is above 1"), "{err}");
    let err = fail(&format!("{head}1,1000,0.2,-1,0.5,1\n"), &["--r-field", "R"]);
    assert!(err.contains("must be >= 0"), "{err}");
    let err = fail(&format!("{head}1,1000,,1,0.5,1\n"), &["--r-field", "R"]);
    assert!(err.contains("'K' is missing or empty"), "{err}");
    let err = fail(&format!("{head}1,1000,0.2,1,0.5,1\n"), &[]);
    assert!(err.contains("Give R"), "{err}");
    let err = fail(
        &format!("{head}1,1000,0.2,1,0.5,1\n"),
        &["--r", "1000", "--sdr", "usda", "--bulk-density", "0"],
    );
    assert!(err.contains("--bulk-density"), "{err}");

    // K above the P.32/2009 range is computed but flagged.
    fs::write(&units, format!("{head}1,1000,0.9,1,0.5,1\n")).unwrap();
    let mut args = vec!["hydro", "usle", u, "--r-field", "R"];
    args.extend(FACTOR_ARGS);
    let v = run_json(&args);
    assert!(v["provenance"]["notes"]
        .to_string()
        .contains("K above 0.69"));
}

#[test]
fn usle_cli_polygons_take_area_from_geometry() {
    let dir = tempdir().unwrap();
    let lu = dir.path().join("lahan.geojson");
    let sq = |x0: f64, w: f64| {
        let y0 = 9_200_000.0;
        serde_json::json!([[
            [x0, y0],
            [x0 + w, y0],
            [x0 + w, y0 + 100.0],
            [x0, y0 + 100.0],
            [x0, y0]
        ]])
    };
    let feat = |ls: f64, ring: Value| {
        serde_json::json!({"type": "Feature",
            "properties": {"K": 0.25, "LS": ls, "C": 0.125, "P": 1},
            "geometry": {"type": "Polygon", "coordinates": ring}})
    };
    let doc = serde_json::json!({
        "type": "FeatureCollection",
        "crs": {"type": "name", "properties": {"name": "EPSG:32749"}},
        "features": [feat(2.0, sq(400_000.0, 100.0)), feat(16.0, sq(401_000.0, 200.0))]
    });
    fs::write(&lu, doc.to_string()).unwrap();
    let mut args = vec![
        "hydro",
        "usle",
        lu.to_str().unwrap(),
        "--r",
        "960",
        "--sdr",
        "boyce",
    ];
    args.extend(FACTOR_ARGS);
    let v = run_json(&args);
    close(num(&v["units"][0]["area_ha"]), 1.0, "area 1");
    close(num(&v["units"][1]["area_ha"]), 2.0, "area 2");
    close(num(&v["summary"]["erosion_t_yr"]), 60.0 + 960.0, "erosion");
    let row = &v["sediment"]["subbasins"][0];
    assert_eq!(row["subbasin"], "(all units)");
    close(num(&row["sdr"]), 0.375 * 0.03_f64.powf(-0.2382), "boyce");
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
fn usle_over_mcp_readonly_and_workspace_root() {
    let dir = tempdir().unwrap();
    let units = dir.path().join("lahan.csv");
    write_units(&units);
    let j = |p: &Path| serde_json::to_string(p.to_str().unwrap()).unwrap();
    let (u_j, out_j) = (j(&units), j(&dir.path().join("hasil")));
    let base = format!(
        r#""action":"usle","input":{u_j},"r":960,"k_field":"K","ls_field":"LS","c_field":"C","p_field":"P","solum_field":"SOLUM","sdr":"usda","bulk_density":1.3"#
    );
    let calls = vec![
        format!("{{{base}}}"),
        format!("{{{base},\"out\":{out_j}}}"),
        r#"{"action":"usle"}"#.to_string(),
    ];
    let res = mcp_calls(&[("GEOKIT_MCP_READONLY", "1")], &calls);
    assert_eq!(res.len(), 3);
    assert_eq!(res[0]["result"]["isError"], false, "{}", res[0]);
    let text = res[0]["result"]["content"][0]["text"].as_str().unwrap();
    let v: Value = serde_json::from_str(text).unwrap();
    close(num(&v["summary"]["erosion_t_yr"]), 6105.0, "erosion");
    assert_eq!(v["sediment"]["method"], "usda");
    close(num(&v["sediment"]["bulk_density_g_cm3"]), 1.3, "bd");
    assert_eq!(res[1]["result"]["isError"], true);
    assert!(!dir.path().join("hasil").exists());
    assert_eq!(res[2]["result"]["isError"], true);
    assert!(res[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("input"));

    // A rainfall CSV outside GEOKIT_WORKSPACE_ROOT is refused before the CLI runs.
    let outside = tempdir().unwrap();
    let rain = outside.path().join("hujan.csv");
    fs::write(&rain, "MONTH,RAIN_CM\n").unwrap();
    let root = dir.path().to_str().unwrap().to_string();
    let calls = vec![format!(
        r#"{{"action":"usle","input":{u_j},"r_csv":{},"r_method":"lenvain","k_field":"K","ls_field":"LS","c_field":"C","p_field":"P"}}"#,
        j(&rain)
    )];
    let res = mcp_calls(&[("GEOKIT_WORKSPACE_ROOT", root.as_str())], &calls);
    assert_eq!(res[0]["result"]["isError"], true, "{}", res[0]);
    assert!(res[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("GEOKIT_WORKSPACE_ROOT"));
}

/// Raster mode checks that run before ArcGIS starts (no ArcGIS needed, safe on CI).
#[test]
fn usle_raster_mode_validates_before_arcgis_runs() {
    let dir = tempdir().unwrap();
    let ls = dir.path().join("ls.tif");
    fs::write(&ls, b"not read before the checks").unwrap();
    let dem = dir.path().join("dem.tif");
    fs::write(&dem, b"not read before the checks").unwrap();
    let units = dir.path().join("lahan.csv");
    write_units(&units);
    let (ls_s, dem_s, units_s) = (
        ls.to_str().unwrap(),
        dem.to_str().unwrap(),
        units.to_str().unwrap(),
    );
    let err = |extra: &[&str]| {
        let out = geokit_bin()
            .args(["--engine", "arcgis", "hydro", "usle"])
            .args(extra)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{extra:?} should fail");
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    let grid = ["--ls", ls_s, "--r", "960", "--k", "0.25", "--p", "1"];

    let e = geokit_bin()
        .args(["--engine", "arcmap", "hydro", "usle"])
        .args(grid)
        .args(["--c", "0.1"])
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&e.stderr).to_string();
    assert!(e.contains("runs on ArcGIS Pro"), "{e}");

    let e = err(&grid);
    assert!(e.contains("needs --c"), "{e}");
    let e = err(&[&grid[..], &["--c", "0,1", "--c-field", "C"]].concat());
    assert!(e.contains("--c is a number"), "{e}");
    let e = err(&[&grid[..], &["--c", units_s]].concat());
    assert!(e.contains("--c-field"), "{e}");
    let e = err(&[&grid[..], &["--c", "1.5"]].concat());
    assert!(e.contains("C = 1.5 is above 1"), "{e}");
    let e = err(&[&grid[..], &["--c", "0.1", "--ls-field", "LS"]].concat());
    assert!(e.contains("--ls-field is for land units"), "{e}");
    let e = err(&[&grid[..], &["--c", "0.1", "--id-field", "ID"]].concat());
    assert!(e.contains("--id-field is for land units"), "{e}");
    let e = err(&[
        "--ls", units_s, "--r", "960", "--k", "0.25", "--c", "0.1", "--p", "1",
    ]);
    assert!(e.contains("--ls must be a raster"), "{e}");
    let e = err(&[
        "--dem", dem_s, "--r", "960", "--k", "0.25", "--c", "0.1", "--p", "1",
    ]);
    assert!(e.contains("--slope-length"), "{e}");
    let missing = dir.path().join("tidak_ada.tif");
    let e = err(&[&grid[..], &["--c", missing.to_str().unwrap()]].concat());
    assert!(e.contains("does not exist"), "{e}");

    // Land units do not take the raster flags, and still need their attributes.
    let e = err(&[units_s, "--r", "960", "--k", "0.25"]);
    assert!(e.contains("for the raster mode"), "{e}");
    let e = err(&[units_s, "--r", "960", "--ls-field", "LS"]);
    assert!(e.contains("need --k-field"), "{e}");
    let e = err(&[units_s, "--ls", ls_s]);
    assert!(e.contains("cannot be used with"), "{e}");

    // Erosion index: T > 0, --soil-depth needs --t, raster mode only.
    let e = err(&[&grid[..], &["--c", "0.1", "--t", "0"]].concat());
    assert!(e.contains("T = 0 must be > 0"), "{e}");
    let e = err(&[&grid[..], &["--c", "0.1", "--soil-depth", "120"]].concat());
    assert!(e.contains("--t"), "{e}");
    let e = err(&[units_s, "--r", "960", "--t", "5"]);
    assert!(e.contains("for the raster mode"), "{e}");

    // --aoi: raster mode only, must exist.
    let e = err(&[units_s, "--r", "960", "--aoi", units_s]);
    assert!(e.contains("--aoi"), "{e}");
    let no_aoi = dir.path().join("das_tidak_ada.shp");
    let e = err(&[
        &grid[..],
        &["--c", "0.1", "--aoi", no_aoi.to_str().unwrap()],
    ]
    .concat());
    assert!(e.contains("does not exist"), "{e}");

    // Safe Mode: an existing A raster is refused before ArcGIS runs.
    let ras = dir.path().join("raster");
    fs::create_dir_all(&ras).unwrap();
    fs::write(ras.join("usle_a_ton_ha_yr.tif"), b"old").unwrap();
    let e = err(&[
        &grid[..],
        &["--c", "0.1", "--raster-out", ras.to_str().unwrap()],
    ]
    .concat());
    assert!(e.contains("--overwrite"), "{e}");
    assert_eq!(fs::read(ras.join("usle_a_ton_ha_yr.tif")).unwrap(), b"old");

    // GEOKIT_WORKSPACE_ROOT covers factor layers and --raster-out.
    let outside = tempdir().unwrap();
    let c_out = outside.path().join("c.tif");
    fs::write(&c_out, b"x").unwrap();
    for extra in [
        vec!["--c", c_out.to_str().unwrap()],
        vec!["--c", "0.1", "--aoi", c_out.to_str().unwrap()],
        vec![
            "--c",
            "0.1",
            "--raster-out",
            outside.path().to_str().unwrap(),
        ],
    ] {
        let res = geokit_bin()
            .env("GEOKIT_WORKSPACE_ROOT", dir.path())
            .args(["--engine", "arcgis", "hydro", "usle"])
            .args(grid)
            .args(&extra)
            .output()
            .unwrap();
        assert!(!res.status.success());
        let e = String::from_utf8_lossy(&res.stderr).to_string();
        assert!(e.contains("GEOKIT_WORKSPACE_ROOT"), "{e}");
    }

    // MCP: numbers reach the CLI checks; raster_out is a write under GEOKIT_MCP_READONLY;
    // a factor path outside GEOKIT_WORKSPACE_ROOT is refused, a number is not a path.
    let j = |p: &Path| serde_json::to_string(p.to_str().unwrap()).unwrap();
    let base = format!(
        r#""action":"usle","engine":"arcgis","ls":{},"r":960,"k":0.25,"p":"1""#,
        j(&ls)
    );
    let res = mcp_calls(
        &[("GEOKIT_MCP_READONLY", "1")],
        &[
            format!(r#"{{{base},"c":1.5}}"#),
            format!(
                r#"{{{base},"c":0.1,"raster_out":{}}}"#,
                j(&dir.path().join("baru"))
            ),
        ],
    );
    let text = |r: &Value| {
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(res[0]["result"]["isError"], true, "{}", res[0]);
    assert!(text(&res[0]).contains("C = 1.5 is above 1"), "{}", res[0]);
    assert_eq!(res[1]["result"]["isError"], true, "{}", res[1]);
    assert!(text(&res[1]).contains("GEOKIT_MCP_READONLY"), "{}", res[1]);
    let root = dir.path().to_str().unwrap().to_string();
    let res = mcp_calls(
        &[("GEOKIT_WORKSPACE_ROOT", root.as_str())],
        &[
            format!(r#"{{{base},"c":{}}}"#, j(&c_out)),
            format!(r#"{{{base},"c":"0,1","sdr":"usda","bulk_density":-1}}"#),
        ],
    );
    assert!(
        text(&res[0]).contains("GEOKIT_WORKSPACE_ROOT"),
        "{}",
        res[0]
    );
    assert!(
        text(&res[1]).contains("--bulk-density must be > 0"),
        "{}",
        res[1]
    );
}
