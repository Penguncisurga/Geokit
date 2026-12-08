use super::*;
use clap::Parser;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    a: UnitHydrographArgs,
}

fn args(s: &str) -> UnitHydrographArgs {
    let v = std::iter::once("x").chain(s.split_whitespace());
    Cli::try_parse_from(v).unwrap().a
}

#[test]
fn every_method_needs_its_flags_and_refuses_others() {
    let e = check_args(&args("--method scs --area-km2 120 --dt-h 0.5 --tc-h 4"))
        .unwrap_err()
        .to_string();
    assert!(e.contains("--shape"), "{e}");
    let e = check_args(&args(
        "--method scs --area-km2 120 --dt-h 0.5 --tc-h 4 --shape table13 --tb-ratio 10",
    ))
    .unwrap_err()
    .to_string();
    assert!(e.contains("--tb-ratio is not used"), "{e}");
    let e = check_args(&args(
        "--method itb1 --area-km2 725 --dt-h 0.5 --river-km 40 --ct 1 --cp 1 --tb-ratio 20",
    ))
    .unwrap_err()
    .to_string();
    assert!(e.contains("--lag"), "{e}");
    let e = check_args(&args(
        "--method itb1 --area-km2 725 --dt-h 0.5 --river-km 40 --ct 1 --cp 1 --tb-ratio 20 --lag snyder --shape-beta 1",
    ))
    .unwrap_err()
    .to_string();
    assert!(e.contains("--shape-beta is not used"), "{e}");
    let e = check_args(&args(
        "--method nakayasu --area-km2 120 --dt-h 0.25 --river-km 18 --runoff-c 1.2 --t03-alpha 2 --tb-ratio 20",
    ))
    .unwrap_err()
    .to_string();
    assert!(e.contains("at most 1"), "{e}");
    let e = check_args(&args(
        "--method scs --area-km2 0 --dt-h 0.5 --tc-h 4 --shape table13",
    ))
    .unwrap_err()
    .to_string();
    assert!(e.contains("--area-km2"), "{e}");
}

#[test]
fn volume_check_fails_by_default_and_normalize_passes() {
    // Tb = 2 Tp cuts most of the Nakayasu recession.
    let a = args(
        "--method nakayasu --area-km2 120 --dt-h 0.25 --river-km 18 --runoff-c 1 --t03-alpha 2 --tb-ratio 2",
    );
    check_args(&a).unwrap();
    let e = build_payload(&a, None).unwrap_err().to_string();
    assert!(e.contains("tolerance is 5%"), "{e}");
    let a = args(
        "--method nakayasu --area-km2 120 --dt-h 0.25 --river-km 18 --runoff-c 1 --t03-alpha 2 --tb-ratio 2 --normalize-volume",
    );
    let p = build_payload(&a, None).unwrap();
    assert!(p["volume"]["error"].as_f64().unwrap().abs() < 1e-12);
    assert!(p["volume"]["raw_error"].as_f64().unwrap() < -0.05);
    assert_eq!(p["volume"]["tolerance"], 0.005);
}

#[test]
fn payload_with_hyetograph_and_tabel_lb1_defaults() {
    let a = args(
        "--method itb2 --area-km2 725 --dt-h 0.5 --river-km 40 --ct 1 --cp 1 --tb-ratio 20 --lag nakayasu --hyetograph h.csv --baseflow-m3s 2",
    );
    check_args(&a).unwrap();
    let rain =
        parse_hyetograph("\u{feff}T_H;P_EFF_MM\n0,5;10\n1;0\n1,5;5,5\n", "p_eff_mm").unwrap();
    assert_eq!(rain, vec![10.0, 0.0, 5.5]);
    let p = build_payload(&a, Some(&rain)).unwrap();
    assert_eq!(p["parameters"]["alpha"], 2.5);
    assert_eq!(p["parameters"]["beta"], 0.72);
    let uh = p["unit_hydrograph"].as_array().unwrap();
    let q = p["flood_hydrograph"]["q"].as_array().unwrap();
    assert_eq!(q.len(), uh.len() + 2);
    assert_eq!(q[0][1], 2.0);
    let u1 = uh[1][1].as_f64().unwrap();
    assert!((q[1][1].as_f64().unwrap() - (2.0 + 10.0 * u1)).abs() < 1e-12);
    assert!(p["warnings"][0].as_str().unwrap().contains("calibration"));
    let csv = report::render_csv(&p);
    assert!(
        csv.starts_with("T_H,U_M3S_PER_MM,Q_M3S\n0.0,0.0,2.0\n"),
        "{csv}"
    );
    assert!(parse_hyetograph("P_EFF_MM\n-1\n", "P_EFF_MM").is_err());
    assert!(parse_hyetograph("RAIN\n1\n", "P_EFF_MM").is_err());
}

#[test]
fn baseflow_needs_a_hyetograph() {
    let a =
        args("--method scs --area-km2 120 --dt-h 0.5 --tc-h 4 --shape triangular --baseflow-m3s 1");
    assert!(check_args(&a).is_err());
}
