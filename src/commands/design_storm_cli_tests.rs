use super::*;

const B3: [f64; 28] = [
    269.0, 323.0, 364.0, 247.0, 302.0, 301.0, 284.0, 276.0, 265.0, 269.0, 332.0, 264.0, 288.0,
    379.0, 316.0, 326.0, 374.0, 291.0, 338.26, 209.8, 463.11, 298.03, 405.5, 490.18, 488.0, 429.72,
    357.95, 415.96,
];

fn args(dist: Dist) -> DesignStormArgs {
    DesignStormArgs {
        data: PathBuf::from("rain.csv"),
        dist,
        alpha: 0.05,
        return_periods: vec![5.0, 50.0, 100.0],
        durations_h: vec![1.0, 24.0],
        col_year: "YEAR".into(),
        col_value: "RMAX_MM".into(),
        out: None,
        json: true,
    }
}

fn rows(x: &[f64]) -> Vec<(i64, f64)> {
    x.iter()
        .enumerate()
        .map(|(i, v)| (1990 + i as i64, *v))
        .collect()
}

#[test]
fn series_csv_both_separators_and_refusals() {
    let r = parse_series(
        "\u{feff}YEAR,RMAX_MM\n2001,120.5\n2002,98\n",
        "year",
        "rmax_mm",
    )
    .unwrap();
    assert_eq!(r, vec![(2001, 120.5), (2002, 98.0)]);
    let r = parse_series("tahun;hujan\n2001;120,5\n", "Tahun", "Hujan").unwrap();
    assert_eq!(r[0].1, 120.5);
    let err = |t: &str| parse_series(t, "YEAR", "RMAX_MM").unwrap_err().to_string();
    assert!(err("YEAR,RMAX_MM\n2001,1\n2001,2\n").contains("twice"));
    assert!(err("YEAR,RMAX_MM\n2001,0\n").contains("above 0"));
    assert!(err("YEAR,R\n2001,1\n").contains("RMAX_MM"));
    assert!(err("YEAR,RMAX_MM\nabc,1\n").contains("not a year"));
}

#[test]
fn arguments_are_checked() {
    let mut a = args(Dist::Gumbel);
    assert!(check_args(&a, 28).is_ok());
    assert!(check_args(&a, 9)
        .unwrap_err()
        .to_string()
        .contains("at least 10"));
    a.alpha = 0.03;
    assert!(check_args(&a, 28)
        .unwrap_err()
        .to_string()
        .contains("--alpha"));
    let mut a = args(Dist::Gumbel);
    a.return_periods = vec![1.0];
    assert!(check_args(&a, 28).is_err());
}

#[test]
fn payload_of_the_b3_series() {
    let p = build_payload(&args(Dist::Gumbel), &rows(&B3)).unwrap();
    assert_eq!(p["n_years"], 28);
    assert_eq!(p["distributions"].as_array().unwrap().len(), 6);
    let r5 = p["design_rainfall"][0]["r24_mm"].as_f64().unwrap();
    assert!((r5 - 387.3786).abs() < 1e-3, "{r5}");
    let i24 = p["idf_mononobe"][0]["intensities"][1]["intensity_mm_h"]
        .as_f64()
        .unwrap();
    assert!((i24 - r5 / 24.0).abs() < 1e-9);
    assert_eq!(p["outliers"]["kn"], 2.534);
    let gumbel = &p["distributions"][3];
    assert_eq!(gumbel["chi_square"]["df"], 2);
    assert!((gumbel["ks"]["critical"].as_f64().unwrap() - 0.252).abs() < 1e-12);
    assert!(p["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|w| !w.as_str().unwrap().contains("years")));
    let md = report::render_markdown(&p);
    assert!(md.contains("| gumbel |"));
    assert!(report::render_csv(&p).starts_with("T_YEARS,R24_MM,I_1.0H_MM_H,I_24.0H_MM_H\n5.0,"));
}

#[test]
fn short_series_warns_and_unfittable_choice_is_refused() {
    let p = build_payload(&args(Dist::Normal), &rows(&B3[..15])).unwrap();
    assert!(p["warnings"][0].as_str().unwrap().contains("15 years"));
    let flipped: Vec<f64> = B3.iter().map(|v| 1000.0 - v).collect();
    let err = build_payload(&args(Dist::LogNormal3), &rows(&flipped)).unwrap_err();
    assert!(err.to_string().contains("log-normal-3"));
}
