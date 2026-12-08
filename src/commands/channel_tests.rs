//! Golden values recomputed independently in Python from KP-03 and Permen PU 12/2014.
use super::*;

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} vs {b}");
}

fn single(b: f64, m: f64, n_bed: f64, n_bank: f64, slope: f64) -> Section {
    Section {
        b,
        m,
        n_bed,
        n_bank,
        slope,
        floodplain: None,
    }
}

#[test]
fn trapezoid_manning_case5() {
    let f = single(2.0, 1.0, 0.015, 0.015, 0.002).flow(1.2);
    close(f.area, 3.84, 1e-12);
    close(f.perimeter, 5.39411255, 1e-8);
    close(f.radius, 0.71188726, 1e-8);
    close(f.v, 2.37701115, 1e-8);
    close(f.q, 9.12772282, 1e-8);
    close(f.n, 0.015, 1e-12);
}

#[test]
fn kp03_mixed_roughness_case6() {
    let f = single(1.5, 1.0, 1.0 / 70.0, 1.0 / 60.0, 0.001).flow(1.0);
    close(1.0 / f.n, 63.04385389, 1e-7);
    close(f.radius, 0.57757701, 1e-8);
    close(f.v, 1.38266198, 1e-8);
    close(f.q, 3.45665494, 1e-8);
    close(f.fr, 0.52233068, 1e-8);
    assert_eq!(froude_class(f.fr), "subcritical-stable");
    assert_eq!(freeboard(f.q), (0.60, 0.25));
}

#[test]
fn economic_rectangle_case7() {
    let f = single(1.6, 0.0, 0.013, 0.013, 0.0025).flow(0.8);
    close(f.v, 2.08801355, 1e-8);
    close(f.q, 2.67265735, 1e-8);
}

#[test]
fn compound_subsections_rise_with_depth() {
    let s = Section {
        floodplain: Some(Floodplain {
            bank_height: 1.5,
            width: 12.0,
            n: 0.05,
        }),
        ..single(2.0, 1.0, 0.015, 0.015, 0.001)
    };
    for (h, q) in [(1.5, 9.861175), (1.55, 10.707385), (1.8, 15.978881)] {
        close(s.flow(h).q, q, 1e-6);
    }
    let h = s.normal_depth(10.707385).unwrap();
    close(h, 1.55, 1e-6);
}

#[test]
fn freeboard_boundaries_and_froude_classes() {
    assert_eq!(freeboard(0.49), (0.40, 0.20));
    assert_eq!(freeboard(0.5), (0.50, 0.20));
    assert_eq!(freeboard(7.0), (0.75, 0.30));
    assert_eq!(freeboard(15.0), (1.00, 0.50));
    assert_eq!(froude_class(0.55), "standing-waves");
    assert_eq!(froude_class(1.41), "supercritical");
    close(n_mixed(&[(1.0, 0.02), (3.0, 0.02)]), 0.02, 1e-15);
}
