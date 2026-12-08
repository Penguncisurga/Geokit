//! Golden values recomputed independently in Python/numpy from the SNI 2415:2016 formulas.
use super::*;

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} vs {b}");
}

fn param(uh: &Uh, name: &str) -> f64 {
    uh.params.iter().find(|p| p.0 == name).unwrap().1
}

#[test]
fn snyder_matches_worked_example_a31() {
    let s = SnyderIn {
        area: 725.0,
        l: 40.0,
        lc: 17.5,
        ct: 1.10,
        cp: 0.69,
        n: 0.30,
        tb_ratio: 20.0,
    };
    let uh = snyder(&s, 1.0);
    close(param(&uh, "tp_h"), 7.85094793, 1e-8);
    close(param(&uh, "qp_l_s_km2"), 24.16905597, 1e-8);
    close(param(&uh, "te_h"), 1.42744508, 1e-8);
    close(param(&uh, "Tp_h"), 8.2440866634, 1e-9);
    close(uh.qp, 17.5225655770, 1e-9);
    // A.3.1 gives Qp for h = 25.4 mm: 445.07 m3/s.
    close(uh.qp * 25.4, 445.07316566, 1e-6);
    close(param(&uh, "lambda"), 0.71730645, 1e-8);
    close(param(&uh, "a"), 0.8317736468, 1e-9);
    close(uh.q[8], 17.4922756331, 1e-9);
    assert_eq!(uh.q.len(), 166);
    close(uh.volume_error(), 0.00254453, 1e-7);
    assert!(!uh.analytic);
}

#[test]
fn nakayasu_catalog_case_continuous_boundary() {
    let s = NakayasuIn {
        area: 120.0,
        l: 18.0,
        c: 1.0,
        alpha: 2.0,
        tb_ratio: 20.0,
    };
    let uh = nakayasu(&s, 0.25);
    close(param(&uh, "Tg_h"), 1.444, 1e-12);
    close(param(&uh, "Tp_h"), 2.3104, 1e-12);
    close(param(&uh, "T03_h"), 2.888, 1e-12);
    close(uh.qp, 9.3080749412, 1e-9);
    close(uh.q[4], 1.2474141010, 1e-9);
    close(uh.q[16], 4.6020790997, 1e-9);
    close(uh.volume_error(), -0.01008933, 1e-7);
    // Continuous at Tp + T0.3 and at Tp + 2.5 T0.3 (0.3 and 0.09 of Qp from both sides).
    let tp = param(&uh, "Tp_h");
    let t03 = param(&uh, "T03_h");
    for (t, r) in [(tp + t03, 0.3), (tp + 2.5 * t03, 0.09)] {
        let s2 = |x: f64| 0.3f64.powf((x - tp + 0.5 * t03) / (1.5 * t03));
        close(s2(t), r, 1e-12);
    }
    close(nakayasu_tg(10.0), 0.21 * 10f64.powf(0.7), 1e-12);
}

#[test]
fn itb_shapes_conserve_volume() {
    let cases = [
        (
            Method::Itb1,
            Lag::Snyder,
            7.6789205686,
            1.6131270254,
            16.2579866797,
            12.2829034166,
        ),
        (
            Method::Itb2,
            Lag::Snyder,
            7.6789205686,
            1.2852424354,
            20.4056425225,
            6.9811158797,
        ),
        (
            Method::Itb1,
            Lag::Nakayasu,
            4.5552,
            2.8222442834,
            15.6651101852,
            15.5809690674,
        ),
        (
            Method::Itb2,
            Lag::Nakayasu,
            4.5552,
            2.0612871035,
            21.4481367470,
            20.0104644490,
        ),
    ];
    for (m, lag, tp, a_hss, qp, q10) in cases {
        let (a1, a2, b) = itb_defaults(lag);
        let s = ItbIn {
            area: 725.0,
            l: 40.0,
            lag,
            ct: 1.0,
            cp: 1.0,
            alpha: if m == Method::Itb1 { a1 } else { a2 },
            beta: b,
            tb_ratio: 20.0,
        };
        let uh = itb(m, &s, 0.5);
        close(param(&uh, "Tp_h"), tp, 1e-9);
        close(param(&uh, "A_HSS"), a_hss, 1e-9);
        close(uh.qp, qp, 1e-8);
        close(uh.q[10], q10, 1e-8);
        close(uh.volume_error(), 0.0, 1e-12);
        assert!(uh.analytic);
    }
}

#[test]
fn scs_table13_and_triangle() {
    let uh = scs(120.0, 4.0, 0.5, ScsShape::Table13);
    close(param(&uh, "Tp_h"), 2.65, 1e-12);
    close(uh.qp, 9.4188679245, 1e-9);
    close(uh.q[3], 5.1075144179, 1e-9);
    assert_eq!(uh.q.len(), 28);
    close(uh.volume_error(), 0.01446006, 1e-7);
    assert!(!uh.analytic);
    let tri = scs(120.0, 4.0, 0.5, ScsShape::Triangular);
    close(tri.q[7], 7.6097982746, 1e-9);
    assert_eq!(tri.q.len(), 16);
    close(tri.volume_error(), -0.00380387, 1e-7);
    assert!(tri.analytic);
    close(scs_ratio(1.05), 0.99, 1e-12);
    assert_eq!(scs_ratio(5.01), 0.0);
}

#[test]
fn normalize_and_convolve() {
    let mut uh = scs(120.0, 4.0, 0.5, ScsShape::Table13);
    let k = normalize(&mut uh);
    close(k, 1.0 / 1.01446006, 1e-7);
    close(uh.volume_error(), 0.0, 1e-12);
    let q = convolve(&[0.0, 1.0, 3.0, 1.0], &[1.0, 2.0], 0.5);
    assert_eq!(q, vec![0.5, 1.5, 5.5, 7.5, 2.5]);
}
