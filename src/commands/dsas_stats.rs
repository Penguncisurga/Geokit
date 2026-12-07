//! Shoreline change statistics per transect, after USGS DSAS (Himmelstoss et al. 2018, 2021,
//! 2024). Formulas follow the GeoKit parameter catalog `pesisir/dsas_usgs.toml`.

use serde::Serialize;

/// One shoreline crossing a transect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observation {
    /// Decimal year of the shoreline.
    pub year: f64,
    /// Signed distance from the baseline along the transect (m).
    pub dist_m: f64,
    /// Positional uncertainty of the shoreline (m, > 0).
    pub unc_m: f64,
}

/// Statistics of one transect. Rates in m/yr, distances in m; `None` when the transect has
/// too few shorelines for that statistic (2 for SCE/NSM/EPR, 3 for the regressions).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct TransectStats {
    pub n_shore: usize,
    pub sce_m: Option<f64>,
    pub nsm_m: Option<f64>,
    pub epr_myr: Option<f64>,
    pub epr_unc: Option<f64>,
    pub eci_myr: Option<f64>,
    pub lrr_myr: Option<f64>,
    pub lse_m: Option<f64>,
    pub lse_slope_se: Option<f64>,
    pub lci_myr: Option<f64>,
    pub lr2: Option<f64>,
    pub wlr_myr: Option<f64>,
    pub wse: Option<f64>,
    pub wlr_slope_se: Option<f64>,
    pub wci_myr: Option<f64>,
    pub wr2: Option<f64>,
}

/// Change class of a transect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ChangeClass {
    Akresi,
    Stabil,
    Abrasi,
}

impl ChangeClass {
    pub fn label(self) -> &'static str {
        match self {
            ChangeClass::Akresi => "Akresi",
            ChangeClass::Stabil => "Stabil",
            ChangeClass::Abrasi => "Abrasi",
        }
    }
}

pub fn transect_stats(obs: &[Observation], confidence_pct: f64) -> TransectStats {
    let mut o: Vec<Observation> = obs.to_vec();
    o.sort_by(|a, b| {
        a.year
            .partial_cmp(&b.year)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                a.dist_m
                    .partial_cmp(&b.dist_m)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    let n = o.len();
    let mut s = TransectStats {
        n_shore: n,
        ..TransectStats::default()
    };
    if n < 2 {
        return s;
    }
    let (oldest, youngest) = (o[0], o[n - 1]);
    let (lo, hi) = o
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v.dist_m), hi.max(v.dist_m))
        });
    s.sce_m = Some(hi - lo);
    let nsm = youngest.dist_m - oldest.dist_m;
    s.nsm_m = Some(nsm);
    let span = youngest.year - oldest.year;
    if span > 0.0 {
        let unc = (oldest.unc_m.powi(2) + youngest.unc_m.powi(2)).sqrt() / span;
        s.epr_myr = Some(nsm / span);
        s.epr_unc = Some(unc);
        s.eci_myr = Some(unc * z_critical(confidence_pct));
    }
    if n < 3 {
        return s;
    }
    let t = t_critical(confidence_pct, (n - 2) as f64);
    let ones = vec![1.0; n];
    if let Some(fit) = fit_line(&o, &ones) {
        s.lrr_myr = Some(fit.slope);
        s.lse_m = Some(fit.se_estimate);
        s.lse_slope_se = Some(fit.se_slope);
        s.lci_myr = Some(fit.se_slope * t);
        s.lr2 = fit.r2;
    }
    let weights: Vec<f64> = o.iter().map(|v| 1.0 / (v.unc_m * v.unc_m)).collect();
    if let Some(fit) = fit_line(&o, &weights) {
        s.wlr_myr = Some(fit.slope);
        s.wse = Some(fit.se_estimate);
        s.wlr_slope_se = Some(fit.se_slope);
        s.wci_myr = Some(fit.se_slope * t);
        s.wr2 = fit.r2;
    }
    s
}

struct LineFit {
    slope: f64,
    se_estimate: f64,
    se_slope: f64,
    r2: Option<f64>,
}

/// Weighted least squares of distance on year (all weights 1 = ordinary least squares).
fn fit_line(o: &[Observation], w: &[f64]) -> Option<LineFit> {
    let n = o.len() as f64;
    let sw: f64 = w.iter().sum();
    let xbar = o.iter().zip(w).map(|(v, w)| w * v.year).sum::<f64>() / sw;
    let ybar = o.iter().zip(w).map(|(v, w)| w * v.dist_m).sum::<f64>() / sw;
    let sxx: f64 = o
        .iter()
        .zip(w)
        .map(|(v, w)| w * (v.year - xbar).powi(2))
        .sum();
    if sxx.is_nan() || sxx <= 0.0 {
        return None;
    }
    let sxy: f64 = o
        .iter()
        .zip(w)
        .map(|(v, w)| w * (v.year - xbar) * (v.dist_m - ybar))
        .sum();
    let slope = sxy / sxx;
    let intercept = ybar - slope * xbar;
    let ss_res: f64 = o
        .iter()
        .zip(w)
        .map(|(v, w)| w * (v.dist_m - (slope * v.year + intercept)).powi(2))
        .sum();
    let ss_tot: f64 = o
        .iter()
        .zip(w)
        .map(|(v, w)| w * (v.dist_m - ybar).powi(2))
        .sum();
    let se_estimate = (ss_res / (n - 2.0)).sqrt();
    Some(LineFit {
        slope,
        se_estimate,
        se_slope: se_estimate / sxx.sqrt(),
        r2: (ss_tot > 0.0).then(|| 1.0 - ss_res / ss_tot),
    })
}

/// The rate used to classify a transect, and its threshold: LRR against LCI with 3+ shorelines,
/// EPR against EPRunc with 2.
pub fn classify(s: &TransectStats) -> Option<(ChangeClass, f64)> {
    let (rate, threshold) = match (s.lrr_myr, s.lci_myr, s.epr_myr, s.epr_unc) {
        (Some(r), Some(ci), _, _) => (r, ci),
        (_, _, Some(r), Some(u)) => (r, u),
        _ => return None,
    };
    let class = if rate.abs() <= threshold {
        ChangeClass::Stabil
    } else if rate > 0.0 {
        ChangeClass::Akresi
    } else {
        ChangeClass::Abrasi
    };
    Some((class, rate))
}

/// Two-tailed Student-t critical value t_(alpha/2, df) for a confidence level in percent.
pub fn t_critical(confidence_pct: f64, df: f64) -> f64 {
    let alpha = 1.0 - confidence_pct / 100.0;
    // P(|T| > t) = I_(df / (df + t^2))(df / 2, 1 / 2)
    let tail = |t: f64| inc_beta(df / 2.0, 0.5, df / (df + t * t));
    invert_decreasing(tail, alpha)
}

/// Two-tailed standard normal critical value z for a confidence level in percent.
pub fn z_critical(confidence_pct: f64) -> f64 {
    let alpha = 1.0 - confidence_pct / 100.0;
    // P(|Z| > z) = erfc(z / sqrt 2) = Q(1/2, z^2 / 2)
    invert_decreasing(|z| gamma_q(0.5, z * z / 2.0), alpha)
}

/// Solves f(x) = target for x >= 0, where f falls from 1 at x = 0 towards 0.
fn invert_decreasing(f: impl Fn(f64) -> f64, target: f64) -> f64 {
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    while f(hi) > target && hi < 1e12 {
        lo = hi;
        hi *= 2.0;
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if f(mid) > target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// ln Gamma(x) for x > 0 (Lanczos, g = 7, n = 9).
fn ln_gamma(x: f64) -> f64 {
    const C: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let x = x - 1.0;
    let mut a = C[0];
    for (i, c) in C.iter().enumerate().skip(1) {
        a += c / (x + i as f64);
    }
    let t = x + 7.5;
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

const EPS: f64 = 1e-15;
const FPMIN: f64 = 1e-300;
const MAX_ITER: usize = 500;

/// Regularized incomplete beta function I_x(a, b) (continued fraction, Lentz).
fn inc_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front =
        (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        front * beta_cf(a, b, x) / a
    } else {
        1.0 - front * beta_cf(b, a, 1.0 - x) / b
    }
}

fn beta_cf(a: f64, b: f64, x: f64) -> f64 {
    let (qab, qap, qam) = (a + b, a + 1.0, a - 1.0);
    let clamp = |v: f64| if v.abs() < FPMIN { FPMIN } else { v };
    let mut c = 1.0;
    let mut d = 1.0 / clamp(1.0 - qab * x / qap);
    let mut h = d;
    for m in 1..=MAX_ITER {
        let m = m as f64;
        let m2 = 2.0 * m;
        let aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 / clamp(1.0 + aa * d);
        c = clamp(1.0 + aa / c);
        h *= d * c;
        let aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 / clamp(1.0 + aa * d);
        c = clamp(1.0 + aa / c);
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < EPS {
            break;
        }
    }
    h
}

/// Regularized upper incomplete gamma function Q(a, x).
pub(crate) fn gamma_q(a: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 1.0;
    }
    let front = (-x + a * x.ln() - ln_gamma(a)).exp();
    if x < a + 1.0 {
        // Series for P(a, x).
        let (mut ap, mut del) = (a, 1.0 / a);
        let mut sum = del;
        for _ in 0..MAX_ITER {
            ap += 1.0;
            del *= x / ap;
            sum += del;
            if del.abs() < sum.abs() * EPS {
                break;
            }
        }
        1.0 - sum * front
    } else {
        // Continued fraction for Q(a, x).
        let clamp = |v: f64| if v.abs() < FPMIN { FPMIN } else { v };
        let mut b = x + 1.0 - a;
        let mut c = 1.0 / FPMIN;
        let mut d = 1.0 / b;
        let mut h = d;
        for i in 1..=MAX_ITER {
            let an = -(i as f64) * (i as f64 - a);
            b += 2.0;
            d = 1.0 / clamp(an * d + b);
            c = clamp(b + an / c);
            let del = d * c;
            h *= del;
            if (del - 1.0).abs() < EPS {
                break;
            }
        }
        front * h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64, what: &str) {
        assert!(
            (a - b).abs() <= tol,
            "{what}: got {a}, want {b} (tol {tol})"
        );
    }

    fn golden() -> Vec<Observation> {
        [
            (2000.0, 120.0, 5.0),
            (2005.0, 112.0, 5.0),
            (2015.0, 95.0, 3.0),
            (2020.0, 88.0, 2.0),
        ]
        .iter()
        .map(|&(year, dist_m, unc_m)| Observation {
            year,
            dist_m,
            unc_m,
        })
        .collect()
    }

    /// `dsas_usgs.toml` [golden_test], tolerance 1e-4.
    #[test]
    fn matches_catalog_golden_test() {
        let s = transect_stats(&golden(), 95.0);
        let tol = 1e-4;
        assert_eq!(s.n_shore, 4);
        close(s.sce_m.unwrap(), 32.0, tol, "SCE");
        close(s.nsm_m.unwrap(), -32.0, tol, "NSM");
        close(s.epr_myr.unwrap(), -1.6, tol, "EPR");
        close(s.epr_unc.unwrap(), 0.269258, tol, "EPRunc");
        close(s.lrr_myr.unwrap(), -1.62, tol, "LRR");
        close(s.lse_m.unwrap(), 0.570088, tol, "LSE");
        close(s.lse_slope_se.unwrap(), 0.036056, tol, "SE_m");
        close(s.lr2.unwrap(), 0.999010, tol, "LR2");
        close(s.wlr_myr.unwrap(), -1.596704, tol, "WLR");
        close(s.wse.unwrap(), 0.203612, tol, "WSE");
        close(s.wlr_slope_se.unwrap(), 0.046579, tol, "SE_mw");
        close(s.wr2.unwrap(), 0.998301, tol, "WR2");
        // Confidence intervals: SE * t_(alpha/2, n-2) and EPRunc * z.
        let t = t_critical(95.0, 2.0);
        close(
            s.lci_myr.unwrap(),
            s.lse_slope_se.unwrap() * t,
            1e-12,
            "LCI",
        );
        close(
            s.wci_myr.unwrap(),
            s.wlr_slope_se.unwrap() * t,
            1e-12,
            "WCI",
        );
        close(
            s.eci_myr.unwrap(),
            s.epr_unc.unwrap() * z_critical(95.0),
            1e-12,
            "ECI",
        );
    }

    #[test]
    fn order_of_observations_does_not_matter() {
        let mut obs = golden();
        obs.reverse();
        obs.swap(0, 2);
        assert_eq!(transect_stats(&obs, 95.0), transect_stats(&golden(), 95.0));
    }

    #[test]
    fn minimum_shoreline_counts() {
        let two = &golden()[..2];
        let s = transect_stats(two, 95.0);
        assert_eq!(s.n_shore, 2);
        assert!(s.epr_myr.is_some() && s.nsm_m.is_some() && s.sce_m.is_some());
        assert!(s.lrr_myr.is_none() && s.wlr_myr.is_none() && s.lci_myr.is_none());
        let one = transect_stats(&golden()[..1], 95.0);
        assert_eq!(one.n_shore, 1);
        assert!(one.sce_m.is_none() && one.epr_myr.is_none());
        assert_eq!(transect_stats(&[], 95.0).n_shore, 0);
    }

    #[test]
    fn same_year_shorelines_give_no_rate() {
        let obs = [
            Observation {
                year: 2010.0,
                dist_m: 10.0,
                unc_m: 5.0,
            },
            Observation {
                year: 2010.0,
                dist_m: 14.0,
                unc_m: 5.0,
            },
        ];
        let s = transect_stats(&obs, 95.0);
        close(s.sce_m.unwrap(), 4.0, 1e-12, "SCE");
        assert!(s.epr_myr.is_none(), "no time span, no rate");
    }

    #[test]
    fn exact_line_has_zero_error_and_r2_one() {
        let obs: Vec<Observation> = (0..4)
            .map(|i| Observation {
                year: 2000.0 + 5.0 * i as f64,
                dist_m: 50.0 + 2.0 * 5.0 * i as f64,
                unc_m: 4.0,
            })
            .collect();
        let s = transect_stats(&obs, 95.0);
        close(s.lrr_myr.unwrap(), 2.0, 1e-12, "LRR");
        close(s.lse_m.unwrap(), 0.0, 1e-9, "LSE");
        close(s.lr2.unwrap(), 1.0, 1e-12, "LR2");
        close(s.wlr_myr.unwrap(), 2.0, 1e-12, "WLR");
        assert_eq!(classify(&s).unwrap().0, ChangeClass::Akresi);
    }

    #[test]
    fn classification_uses_lrr_or_epr() {
        let s = transect_stats(&golden(), 95.0);
        let (c, rate) = classify(&s).unwrap();
        assert_eq!(c, ChangeClass::Abrasi);
        close(rate, -1.62, 1e-9, "rate is LRR");
        // Two shorelines whose change is within the uncertainty: stable.
        let obs = [
            Observation {
                year: 2000.0,
                dist_m: 10.0,
                unc_m: 10.0,
            },
            Observation {
                year: 2010.0,
                dist_m: 11.0,
                unc_m: 10.0,
            },
        ];
        let s = transect_stats(&obs, 95.0);
        assert_eq!(classify(&s).unwrap().0, ChangeClass::Stabil);
        assert!(classify(&transect_stats(&obs[..1], 95.0)).is_none());
    }

    #[test]
    fn critical_values_match_tables() {
        close(t_critical(95.0, 2.0), 4.302653, 1e-5, "t 95% df2");
        close(t_critical(95.0, 10.0), 2.228139, 1e-5, "t 95% df10");
        close(t_critical(90.0, 1.0), 6.313752, 1e-5, "t 90% df1");
        close(t_critical(99.0, 5.0), 4.032143, 1e-5, "t 99% df5");
        close(z_critical(95.0), 1.959964, 1e-5, "z 95%");
        close(z_critical(90.0), 1.644854, 1e-5, "z 90%");
        close(z_critical(99.0), 2.575829, 1e-5, "z 99%");
    }
}
