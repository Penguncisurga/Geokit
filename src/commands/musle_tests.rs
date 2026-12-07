//! Golden cases from `referensi_parameter/erosi_limpasan/musle.toml`, recomputed by hand.

use super::*;

fn args(k: f64, k_unit: KUnit) -> MusleArgs {
    MusleArgs {
        events: None,
        q_mm: None,
        qp: None,
        area_ha: 120.0,
        k,
        k_unit,
        ls: 1.8,
        c: 0.15,
        p: 0.60,
        col_id: "EVENT".into(),
        col_q: "Q_MM".into(),
        col_qp: "QP_M3S".into(),
        out: None,
        json: true,
    }
}

fn event(q_mm: f64, qp_m3s: f64) -> Event {
    Event {
        id: "e".into(),
        q_mm,
        qp_m3s,
    }
}

/// musle.toml case 2 (SWAT+ ero_ysed.f90): Q 25 mm, A 120 ha, qp 8.5 m3/s, K_SI 0.04, LS 1.8,
/// C 0.15, P 0.60 -> V 30000 m3, K_US 0.30372058; with CFRG 0.58860497 (10 % rock) the catalog
/// gives 364.21486233 t, so without CFRG Y = 364.21486233 / 0.58860497 = 618.7764 t.
#[test]
fn swat_case_without_rock_fragments() {
    let f = check_factors(&args(0.04, KUnit::Si)).unwrap();
    assert!((f.k_us - 0.30372058).abs() < 1e-8);
    let e = event(25.0, 8.5);
    assert_eq!(volume_m3(e.q_mm, f.area_ha), 30000.0);
    let y = sediment_t(&e, &f);
    assert!((y * 0.58860497 - 364.21486233).abs() < 1e-5, "{y}");
    assert!((y - 618.7763969).abs() < 1e-6, "{y}");
}

/// musle.toml case 1: Williams' US example Q 100 acre-ft, qp 500 cfs, K_US 0.30, LS 2, C 0.25,
/// P 1 -> 5540.84435973 t with 11.8 (5532.66 t by exact unit conversion of 95). V = 123348.18 m3
/// is given here as 10 mm over 1233.48183755 ha.
#[test]
fn williams_case_in_si() {
    let mut a = args(0.30, KUnit::Us);
    (a.area_ha, a.ls, a.c, a.p) = (1233.48183755, 2.0, 0.25, 1.0);
    let f = check_factors(&a).unwrap();
    let y = sediment_t(&event(10.0, 500.0 * 0.0283168466), &f);
    assert!((y - 5540.84435973).abs() < 1e-4, "{y}");
}

#[test]
fn no_runoff_gives_no_sediment_and_mismatch_is_refused() {
    let f = check_factors(&args(0.3, KUnit::Us)).unwrap();
    assert_eq!(sediment_t(&event(0.0, 0.0), &f), 0.0);
    assert!(check_event(&event(0.0, 0.0)).is_ok());
    assert!(check_event(&event(10.0, 0.0)).is_err());
    assert!(check_event(&event(-1.0, 1.0)).is_err());
}

#[test]
fn factor_ranges_are_checked() {
    let mut a = args(0.3, KUnit::Us);
    a.c = 1.2;
    assert!(check_factors(&a).unwrap_err().to_string().contains("--c"));
    let mut a = args(0.0, KUnit::Us);
    a.k = 0.0;
    assert!(check_factors(&a).unwrap_err().to_string().contains("--k"));
}

#[test]
fn events_csv_both_separators_and_refusals() {
    let ev = parse_events(
        "EVENT,Q_MM,QP_M3S\nb1,25,8.5\nb2,0,0\n",
        "EVENT",
        "Q_MM",
        "QP_M3S",
    )
    .unwrap();
    assert_eq!(ev.len(), 2);
    assert_eq!(
        ev[0],
        Event {
            id: "b1".into(),
            q_mm: 25.0,
            qp_m3s: 8.5
        }
    );
    let ev = parse_events("\u{feff}kejadian;q;qp\nA;12,5;3,2\n", "Kejadian", "Q", "QP").unwrap();
    assert_eq!(ev[0].q_mm, 12.5);
    assert!(
        parse_events("EVENT,Q_MM\nb1,2\n", "EVENT", "Q_MM", "QP_M3S")
            .unwrap_err()
            .to_string()
            .contains("QP_M3S")
    );
    assert!(parse_events(
        "EVENT,Q_MM,QP_M3S\nb1,1,1\nb1,2,2\n",
        "EVENT",
        "Q_MM",
        "QP_M3S"
    )
    .unwrap_err()
    .to_string()
    .contains("twice"));
}

#[test]
fn payload_warns_outside_calibration_sizes_and_keeps_units() {
    let mut a = args(0.04, KUnit::Si);
    a.area_ha = 5000.0;
    let f = check_factors(&a).unwrap();
    let p = build_payload(&a, &f, &[event(25.0, 8.5)]);
    assert!(p["warning"].as_str().unwrap().contains("1773"));
    assert_eq!(p["catchment"]["k_unit"], "si");
    assert!(render_markdown(&p).contains("WARNING"));
    assert!(render_csv(&p).starts_with("EVENT,Q_MM,QP_M3S"));
    let a = args(0.04, KUnit::Si);
    let p = build_payload(&a, &check_factors(&a).unwrap(), &[event(25.0, 8.5)]);
    assert!(p["warning"].is_null());
}
