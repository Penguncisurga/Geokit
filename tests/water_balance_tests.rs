//! Integration tests for `geokit hydro water-balance` (CLI and MCP stdio).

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

/// Catalog golden test (`water_balance_mock_tm.toml` [mock.golden_test]) written the way
/// Excel saves it in an Indonesian locale: UTF-8 BOM, ';' separator, ',' decimals.
fn write_golden_csv(path: &Path) {
    let text = "\u{feff}MONTH;P_MM;PET_MM;RAIN_DAYS\r\nJan (basah);300,0;120;18\r\nJul (kering);40;150;4\r\nOkt (isi ulang);200;130;12\r\n";
    fs::write(path, text).unwrap();
}

const GOLDEN_ARGS: [&str; 14] = [
    "--method",
    "mock",
    "--area-km2",
    "100",
    "--m-pct",
    "30",
    "--smc",
    "200",
    "--infiltration",
    "0.4",
    "--recession",
    "0.6",
    "--v-init",
    "100",
];

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() <= 1e-3, "{what}: got {a}, want {b}");
}

#[test]
fn water_balance_cli_mock_golden_reports_and_safe_mode() {
    let dir = tempdir().unwrap();
    let csv = dir.path().join("hujan.csv");
    write_golden_csv(&csv);
    let out = dir.path().join("hasil");

    let res = geokit_bin()
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args(GOLDEN_ARGS)
        .args(["--out", out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out.join("water_balance.json")).unwrap()).unwrap();
    let months = report["months"].as_array().unwrap();
    assert_eq!(months.len(), 3);
    for (m, (tro, q)) in months
        .iter()
        .zip([(162.40, 6.0633), (47.04, 1.7563), (30.40, 1.1350)])
    {
        close(m["tro_mm"].as_f64().unwrap(), tro, "TRO");
        close(m["q_m3s"].as_f64().unwrap(), q, "Q");
    }
    // Three months are too few for Q80 / Q90 (Weibull rank outside the record).
    assert!(report["summary"]["q80_m3s"].is_null());
    let by_month = report["dependable_by_month"].as_array().unwrap();
    let names: Vec<&str> = by_month
        .iter()
        .map(|m| m["month"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Jan", "Jul", "Oct"]);
    assert!(by_month
        .iter()
        .all(|m| m["years"] == 1 && m["q80_m3s"].is_null()));
    let notes = report["provenance"]["notes"].to_string();
    assert!(notes.contains("SNI 6738:2015 Pasal 4.1a"), "{notes}");
    assert!(notes.contains("Jan (1)"), "{notes}");
    assert!(report["provenance"]["method_source"]
        .as_str()
        .unwrap()
        .contains("Mock"));
    // SM_init was not given, so the report says it was left at a starting value.
    assert!(notes.contains("SM_init"), "{notes}");
    assert!(!notes.contains("SMC (200 mm)"), "SMC was given: {notes}");

    let csv_out = fs::read_to_string(out.join("water_balance.csv")).unwrap();
    assert!(
        csv_out.starts_with("MONTH,DAYS,P_MM,RAIN_DAYS,EP_MM"),
        "{csv_out}"
    );
    assert!(
        csv_out.contains("Okt (isi ulang),31,200,12,130,118.3"),
        "{csv_out}"
    );
    let md = fs::read_to_string(out.join("water_balance.md")).unwrap();
    assert!(
        md.contains("## Provenance") && md.contains("F.J. Mock (1973)"),
        "{md}"
    );

    // Safe Mode: a second run refuses to overwrite, and leaves the report untouched.
    let before = fs::read_to_string(out.join("water_balance.json")).unwrap();
    let dup = geokit_bin()
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args(["--method", "mock", "--area-km2", "50"])
        .args(["--out", out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!dup.status.success());
    assert!(String::from_utf8_lossy(&dup.stderr).contains("--overwrite"));
    assert_eq!(
        fs::read_to_string(out.join("water_balance.json")).unwrap(),
        before
    );

    let again = geokit_bin()
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args(["--method", "mock", "--area-km2", "50", "--overwrite"])
        .args(["--out", out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        again.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&again.stderr)
    );
}

#[test]
fn water_balance_cli_single_file_tm_and_errors() {
    let dir = tempdir().unwrap();
    let csv = dir.path().join("tm.csv");
    fs::write(
        &csv,
        "MONTH,P_MM,PET_MM\nM1,40,140\nM2,20,120\nM3,250,100\n",
    )
    .unwrap();
    let md = dir.path().join("neraca.md");

    let res = geokit_bin()
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args([
            "--method",
            "thornthwaite",
            "--whc",
            "150",
            "--out",
            md.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(md.is_file());
    assert!(
        !dir.path().join("water_balance.csv").exists(),
        "only the named file is written"
    );
    let text = fs::read_to_string(&md).unwrap();
    assert!(
        text.contains("Thornthwaite") && text.contains("No discharge is computed"),
        "{text}"
    );

    // Mock without RAIN_DAYS or area: clear errors, exit 1, nothing written.
    let no_area = geokit_bin()
        .args([
            "hydro",
            "water-balance",
            csv.to_str().unwrap(),
            "--method",
            "mock",
        ])
        .output()
        .unwrap();
    assert!(!no_area.status.success());
    assert!(String::from_utf8_lossy(&no_area.stderr).contains("--area-km2"));
    // Labels without a month name: the number of days is unknown.
    let no_len = geokit_bin()
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args(["--method", "mock", "--area-km2", "10"])
        .output()
        .unwrap();
    assert!(!no_len.status.success());
    assert!(String::from_utf8_lossy(&no_len.stderr).contains("DAYS_IN_MONTH"));
    // Real month labels but no RAIN_DAYS column.
    let named = dir.path().join("bulan.csv");
    fs::write(&named, "MONTH,P_MM,PET_MM\nJan,40,140\nFeb,20,120\n").unwrap();
    let no_days = geokit_bin()
        .args(["hydro", "water-balance", named.to_str().unwrap()])
        .args(["--method", "mock", "--area-km2", "10"])
        .output()
        .unwrap();
    assert!(!no_days.status.success());
    assert!(String::from_utf8_lossy(&no_days.stderr).contains("RAIN_DAYS"));
    let bad_param = geokit_bin()
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args(["--method", "thornthwaite", "--whc", "0"])
        .output()
        .unwrap();
    assert!(!bad_param.status.success());
    assert!(String::from_utf8_lossy(&bad_param.stderr).contains("--whc"));
}

#[test]
fn water_balance_cli_respects_workspace_root() {
    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let csv = root.path().join("hujan.csv");
    write_golden_csv(&csv);
    let out = outside.path().join("hasil");

    let res = geokit_bin()
        .env("GEOKIT_WORKSPACE_ROOT", root.path())
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args(GOLDEN_ARGS)
        .args(["--out", out.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!res.status.success());
    assert!(String::from_utf8_lossy(&res.stderr).contains("GEOKIT_WORKSPACE_ROOT"));
    assert!(!out.exists(), "nothing may be created outside the root");

    // Input outside the root is refused as well.
    let csv_out = outside.path().join("hujan.csv");
    write_golden_csv(&csv_out);
    let res = geokit_bin()
        .env("GEOKIT_WORKSPACE_ROOT", root.path())
        .args(["hydro", "water-balance", csv_out.to_str().unwrap()])
        .args(GOLDEN_ARGS)
        .output()
        .unwrap();
    assert!(!res.status.success());
}

/// Sends tools/call requests to `geokit mcp` and returns one parsed response per request.
fn mcp_calls(env: &[(&str, &str)], calls: &[String]) -> Vec<serde_json::Value> {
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
fn water_balance_over_mcp_readonly_and_validation() {
    let dir = tempdir().unwrap();
    let csv = dir.path().join("hujan.csv");
    write_golden_csv(&csv);
    let csv_json = serde_json::to_string(csv.to_str().unwrap()).unwrap();
    let out_json = serde_json::to_string(dir.path().join("hasil").to_str().unwrap()).unwrap();

    let calls = vec![
        // Read-only (no out): allowed under GEOKIT_MCP_READONLY, returns the JSON result.
        format!(
            r#"{{"action":"water-balance","input":{csv_json},"method":"mock","area_km2":100,"m_pct":30,"smc":200,"infiltration":0.4,"recession":0.6,"v_init":100}}"#
        ),
        // Writes a report: blocked in read-only mode.
        format!(
            r#"{{"action":"water-balance","input":{csv_json},"method":"mock","area_km2":100,"out":{out_json}}}"#
        ),
        // Missing method.
        format!(r#"{{"action":"water-balance","input":{csv_json}}}"#),
    ];
    let res = mcp_calls(&[("GEOKIT_MCP_READONLY", "1")], &calls);
    assert_eq!(res.len(), 3);

    assert_eq!(res[0]["result"]["isError"], false, "{}", res[0]);
    let text = res[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("\"q_m3s\"") && text.contains("6.063"),
        "{text}"
    );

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
        .contains("method"));

    // Without read-only mode the report is written; DEM actions still require dem/out.
    let calls = vec![
        format!(
            r#"{{"action":"water-balance","input":{csv_json},"method":"mock","area_km2":100,"out":{out_json}}}"#
        ),
        r#"{"action":"basin"}"#.to_string(),
    ];
    let res = mcp_calls(&[], &calls);
    assert_eq!(res[0]["result"]["isError"], false, "{}", res[0]);
    assert!(dir
        .path()
        .join("hasil")
        .join("water_balance.json")
        .is_file());
    assert_eq!(res[1]["result"]["isError"], true);
    assert!(res[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("dem"));
}

/// Q80/Q90 per calendar month (SNI 6738:2015 discrete mode) agree with ranking each month's
/// discharges from the monthly table; 12 years need no short-record note.
#[test]
fn water_balance_reports_dependable_flow_per_calendar_month() {
    let dir = tempdir().unwrap();
    let csv = dir.path().join("hujan12.csv");
    let mut text = String::from("MONTH,P_MM,PET_MM,RAIN_DAYS\n");
    for y in 2010..2022 {
        for m in 1..=12u32 {
            // Wet Nov-Apr, dry Jun-Sep, varying by year.
            let wet = matches!(m, 11 | 12 | 1..=4);
            let p = if wet {
                250 + (y - 2010) * 13 % 90
            } else {
                40 + (y * m as i32) % 70
            };
            let rd = if wet { 16 } else { 5 };
            text.push_str(&format!("{y}-{m:02},{p},140,{rd}\n"));
        }
    }
    fs::write(&csv, text).unwrap();
    let res = geokit_bin()
        .args(["hydro", "water-balance", csv.to_str().unwrap()])
        .args(GOLDEN_ARGS)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&res.stdout).unwrap();
    let months = report["months"].as_array().unwrap();
    let by_month = report["dependable_by_month"].as_array().unwrap();
    assert_eq!(by_month.len(), 12);
    for (i, row) in by_month.iter().enumerate() {
        assert_eq!(row["years"], 12);
        let mut q: Vec<f64> = months
            .iter()
            .filter(|m| {
                m["month"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!("-{:02}", i + 1))
            })
            .map(|m| m["q_m3s"].as_f64().unwrap())
            .collect();
        q.sort_by(|a, b| b.partial_cmp(a).unwrap());
        // n = 12: P80 -> rank 10.4, P90 -> rank 11.7 (Weibull m/(n+1), linear interpolation)
        let at = |r: f64| q[r as usize - 1] + (q[r as usize] - q[r as usize - 1]) * r.fract();
        close(row["q80_m3s"].as_f64().unwrap(), at(10.4), "Q80 per month");
        close(row["q90_m3s"].as_f64().unwrap(), at(11.7), "Q90 per month");
    }
    let notes = report["provenance"]["notes"].to_string();
    assert!(
        !notes.contains("Pasal 4.1a"),
        "12 years need no note: {notes}"
    );
    assert!(notes.contains("Pasal 6.2"), "{notes}");
}
