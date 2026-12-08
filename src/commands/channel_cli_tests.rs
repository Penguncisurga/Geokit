use super::*;
use clap::Parser;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    a: ChannelArgs,
}

fn args(s: &str) -> ChannelArgs {
    let v = std::iter::once("x").chain(s.split_whitespace());
    Cli::try_parse_from(v).unwrap().a
}

fn err(s: &str) -> String {
    build_payload(&args(s)).unwrap_err().to_string()
}

#[test]
fn section_flags_are_checked() {
    assert!(
        err("--shape trapezoid --slope 0.001 --depth-m 1 --width-m 1.5 --manning-n 0.015")
            .contains("--side-slope")
    );
    assert!(
        err("--shape rectangular --slope 0.001 --depth-m 1 --manning-n 0.015")
            .contains("--economic")
    );
    assert!(err(
        "--shape rectangular --slope 0.001 --depth-m 1 --width-m 2 --side-slope 1 --manning-n 0.015"
    )
    .contains("not used"));
    assert!(
        err("--shape trapezoid --slope 0.001 --depth-m 1 --width-m 1.5 --side-slope 1")
            .contains("roughness")
    );
    assert!(err(
        "--shape triangle --slope 0.001 --depth-m 1 --side-slope 1 --n-bed 0.02 --n-bank 0.02"
    )
    .contains("no bottom"));
    assert!(err(
        "--shape trapezoid --slope 0 --depth-m 1 --width-m 1 --side-slope 1 --manning-n 0.02"
    )
    .contains("--slope"));
    assert!(err("--shape trapezoid --slope 0.001 --depth-m 1 --width-m 1 --side-slope 1 --manning-n 0.02 --h-range 1:0.5:0.1")
        .contains("--h-range"));
    let c = Cli::try_parse_from(
        "x --shape trapezoid --slope 0.001 --depth-m 1 --width-m 1 --side-slope 1 --manning-n 0.02 --strickler-k 50"
            .split_whitespace(),
    );
    assert!(c.is_err());
}

#[test]
fn kp03_case_with_freeboard_and_design_discharge() {
    let p = build_payload(&args(
        "--shape trapezoid --slope 0.001 --depth-m 1 --width-m 1.5 --side-slope 1 --n-bed 0.0142857142857142857 --n-bank 0.0166666666666666667 --lining lined --design-q-m3s 3 --v-max 2",
    ))
    .unwrap();
    let q = p["flow"]["q_m3s"].as_f64().unwrap();
    assert!((q - 3.45665494).abs() < 1e-7, "{q}");
    assert_eq!(p["checks"]["freeboard"]["f_m"], 0.60);
    assert_eq!(p["checks"]["freeboard"]["f1_m"], 0.25);
    assert_eq!(p["checks"]["design"]["capacity_ok"], true);
    let hn = p["checks"]["design"]["normal_depth_m"].as_f64().unwrap();
    assert!(hn > 0.8 && hn < 1.0, "{hn}");
    assert!(p["warnings"].as_array().unwrap().is_empty());
}

#[test]
fn economic_rectangle_and_warnings() {
    let p = build_payload(&args(
        "--shape rectangular --economic --slope 0.0025 --depth-m 0.8 --strickler-k 76.923076923076923 --v-min 0.6 --v-max 2 --design-q-m3s 3",
    ))
    .unwrap();
    assert_eq!(p["section"]["b_m"], 1.6);
    let w: Vec<&str> = p["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(w.iter().any(|s| s.contains("above --v-max")), "{w:?}");
    assert!(w.iter().any(|s| s.contains("above the capacity")), "{w:?}");
    assert!(w.iter().any(|s| s.contains("standing waves")), "{w:?}");
}

#[test]
fn compound_rating_curve_is_monotonic_and_csv() {
    let p = build_payload(&args(
        "--shape trapezoid --slope 0.001 --depth-m 1.8 --width-m 2 --side-slope 1 --manning-n 0.015 --floodplain-width 12 --bank-height 1.5 --n-fp 0.05 --h-range 1.4:1.8:0.05 --strict",
    ))
    .unwrap();
    let rows = p["rating_curve"].as_array().unwrap();
    assert_eq!(rows.len(), 9);
    assert!(rows.iter().all(|r| r["non_monotonic"] == false));
    let q = p["flow"]["q_m3s"].as_f64().unwrap();
    assert!((q - 15.978881).abs() < 1e-6);
    let csv = report::render_csv(&p);
    assert!(csv.starts_with("H_M,AREA_M2,PERIMETER_M,TOP_WIDTH_M,R_M,N_EQ,V_MS,Q_M3S,FROUDE,FROUDE_CLASS,NON_MONOTONIC\n"));
    assert_eq!(csv.lines().count(), 10);
}

#[test]
fn range_parsing() {
    assert_eq!(parse_range("0.5:1:0.25").unwrap(), vec![0.5, 0.75, 1.0]);
    assert!(parse_range("0.5:1").is_err());
    assert!(parse_range("a:1:0.1").is_err());
}
