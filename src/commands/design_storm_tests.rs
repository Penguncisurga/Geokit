//! Golden cases from SNI 2415:2016 Lampiran B.1-B.3 (n = 28), recomputed exactly; where the
//! standard's printed value is a misprint the test says so.

use super::*;

/// Lampiran B.3 annual maximum rainfall (mm), n = 28.
pub(super) const B3: [f64; 28] = [
    269.0, 323.0, 364.0, 247.0, 302.0, 301.0, 284.0, 276.0, 265.0, 269.0, 332.0, 264.0, 288.0,
    379.0, 316.0, 326.0, 374.0, 291.0, 338.26, 209.8, 463.11, 298.03, 405.5, 490.18, 488.0, 429.72,
    357.95, 415.96,
];
const NP: [f64; 3] = [0.8, 0.98, 0.99]; // T = 5, 50, 100

fn close(a: f64, b: f64, tol: f64, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
}

#[test]
fn b3_moments_match_the_standard() {
    let m = moments(&B3);
    close(m.mean, 334.518, 1e-3, "mean");
    close(m.sd, 73.468, 1e-3, "sd");
    close(m.skew, 0.7002, 1e-4, "skew"); // printed 0.70
    let logs: Vec<f64> = B3.iter().map(|v| v.log10()).collect();
    let l = moments(&logs);
    close(l.mean, 2.51474, 1e-5, "log mean");
    close(l.sd, 0.092633, 1e-6, "log sd");
    close(l.skew, 0.27218, 1e-5, "log skew");
}

#[test]
fn normal_and_chi_square_quantiles_are_exact() {
    close(norm_ppf(0.8), 0.841621, 1e-6, "z 0.8"); // B.3.1 prints 0.085 (misprint)
    close(norm_ppf(0.98), 2.053749, 1e-6, "z 0.98");
    close(norm_ppf(0.99), 2.326348, 1e-6, "z 0.99");
    close(norm_ppf(0.5), 0.0, 1e-12, "z 0.5");
    close(chi2_ppf(1.0, 0.95), 3.841459, 1e-6, "chi2 1");
    close(chi2_ppf(2.0, 0.95), 5.991465, 1e-6, "chi2 2");
}

/// Tabel 3 "Standar Gamma W" is the gamma quantile with shape b and scale 1. The cells checked
/// here agree; three printed cells are misprints and the exact values are asserted instead.
#[test]
fn gamma_w_matches_tabel_3_and_its_errata() {
    let b = 4.0 / 0.7f64.powi(2); // B.3.5: Cs 0.70 -> b 8.163
    for (np, w) in NP.iter().zip([10.42, 15.04, 16.231]) {
        close(gamma_ppf(b, *np), w, 6e-3, "B.3.5 w");
    }
    close(
        gamma_ppf(3.0, 0.7),
        3.6156,
        1e-4,
        "b 3 np 0.7 (printed 2.6156)",
    );
    close(
        gamma_ppf(6.0, 0.11),
        3.2398,
        1e-4,
        "b 6 np 0.11 (printed 2.1519)",
    );
    close(
        gamma_ppf(0.5, 0.9),
        1.3528,
        1e-4,
        "column printed b 0,3 is b 0.5",
    );
}

#[test]
fn quantiles_of_the_b3_example() {
    let x = |d: Dist| -> Vec<f64> {
        let f = fit(d, &B3).unwrap();
        NP.iter().map(|p| f.quantile(*p)).collect()
    };
    // B.3.6, K = 0.7797 Y - 0.45 with the exact Y.
    for (v, g) in x(Dist::Gumbel).iter().zip([387.3786, 524.9721, 564.9676]) {
        close(*v, g, 1e-3, "gumbel");
    }
    // B.3.3 with the cube root of Pers. (13) (the example takes a square root: phi 1.119).
    for (v, g) in x(Dist::LogNormal3).iter().zip([391.96, 511.26, 542.90]) {
        close(*v, g, 0.01, "log-normal 3");
    }
    let m = moments(&B3);
    for (v, p) in x(Dist::Normal).iter().zip(NP) {
        close(*v, m.mean + m.sd * norm_ppf(p), 1e-9, "normal");
    }
    // Pearson III: X = mean + s (w - b) / sqrt(b), the form of Pers. (18)-(21).
    let b = 4.0 / (m.skew * m.skew);
    for (v, p) in x(Dist::PearsonIii).iter().zip(NP) {
        close(
            *v,
            m.mean + m.sd * (gamma_ppf(b, p) - b) / b.sqrt(),
            1e-6,
            "pearson",
        );
    }
}

#[test]
fn cdf_and_quantile_are_inverse_for_every_distribution() {
    for d in DISTS {
        let f = fit(d, &B3).unwrap();
        for p in [0.05, 0.5, 0.8, 0.99] {
            close(f.cdf(f.quantile(p)), p, 1e-9, d.key());
        }
    }
}

#[test]
fn negative_skew_pearson_mirrors_the_gamma() {
    let flipped: Vec<f64> = B3.iter().map(|v| 1000.0 - v).collect();
    let up = fit(Dist::PearsonIii, &B3).unwrap();
    let down = fit(Dist::PearsonIii, &flipped).unwrap();
    close(
        down.quantile(0.2),
        1000.0 - up.quantile(0.8),
        1e-6,
        "mirror",
    );
    assert!(fit(Dist::LogNormal3, &flipped).is_err());
}

#[test]
fn goodness_of_fit_statistics() {
    let f = fit(Dist::Normal, &B3).unwrap();
    let chi = chi_square(&f, &B3);
    assert!(chi >= 0.0);
    // Five classes of E = 5.6 each: the counts must add up to n.
    let ks = ks_statistic(&f, &B3);
    assert!(ks > 0.0 && ks < 1.0);
    assert_eq!(Dist::Gumbel.n_params(), 2);
    assert_eq!(Dist::LogPearsonIii.n_params(), 3);
}

#[test]
fn ks_table_interpolation() {
    close(ks_critical(28, 0.05).unwrap(), 0.252, 1e-12, "n 28");
    close(ks_critical(25, 0.01).unwrap(), 0.32, 1e-12, "n 25");
    close(
        ks_critical(60, 0.05).unwrap(),
        1.36 / 60f64.sqrt(),
        1e-12,
        "n 60",
    );
    assert!(ks_critical(4, 0.05).is_none());
    assert!(ks_critical(20, 0.03).is_none());
}

#[test]
fn outlier_bounds_use_the_kn_table() {
    close(
        interpolate(&KN_TABLE, 52.0).unwrap(),
        2.7824,
        1e-12,
        "kn 52",
    );
    let (kn, low, high) = outlier_bounds(&B3).unwrap();
    close(kn, 2.534, 1e-12, "kn 28"); // B.1 example uses 2.591 (n 32)
    assert!(low < 209.8 && high > 490.18);
    assert!(outlier_bounds(&B3[..9]).is_none());
}

#[test]
fn mononobe_intensity() {
    close(mononobe(100.0, 24.0), 100.0 / 24.0, 1e-12, "24 h");
    close(
        mononobe(100.0, 1.0),
        100.0 / 24.0 * 24f64.powf(2.0 / 3.0),
        1e-12,
        "1 h",
    );
}

/// Near-zero skew gives a huge b; the quantile must stay exact up to the guard (scipy values).
#[test]
fn gamma_quantile_holds_for_large_shapes() {
    close(gamma_ppf(2500.0, 0.99), 2617.785919065, 1e-6, "b 2500");
    close(gamma_ppf(1e6, 0.99), 1002327.81840276, 1e-3, "b 1e6");
    let mut flat = B3.to_vec();
    flat.extend(B3.iter().map(|v| 1000.0 - v)); // symmetric: skew 0
    assert!(fit(Dist::PearsonIii, &flat).unwrap_err().contains("skew"));
}
