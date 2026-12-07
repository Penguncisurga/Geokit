//! `geokit hydro design-storm`, the computing part: frequency analysis of annual maximum
//! rainfall by SNI 2415:2016 Pasal 5.1 (six distributions of Pasal 5.1.3, Chi-Square and
//! Kolmogorov-Smirnov), the K_n outlier test of Lampiran B.1 and Mononobe intensities
//! (Lampiran E, Pers. A1). Standard normal and gamma quantiles are computed exactly instead of
//! read from Tabel 3 and 4 (owner decision 2026-12-07; the tables carry misprints).

use super::dsas_stats::gamma_q;

/// Kolmogorov-Smirnov critical values, SNI 2415:2016 Tabel 1 (hlm. 10): n and the values for
/// alpha 0.20, 0.10, 0.05, 0.01.
pub const KS_TABLE: [(f64, [f64; 4]); 10] = [
    (5.0, [0.45, 0.51, 0.56, 0.67]),
    (10.0, [0.32, 0.37, 0.41, 0.49]),
    (15.0, [0.27, 0.30, 0.34, 0.40]),
    (20.0, [0.23, 0.26, 0.29, 0.36]),
    (25.0, [0.21, 0.24, 0.27, 0.32]),
    (30.0, [0.19, 0.22, 0.24, 0.29]),
    (35.0, [0.18, 0.20, 0.23, 0.27]),
    (40.0, [0.17, 0.19, 0.21, 0.25]),
    (45.0, [0.16, 0.18, 0.20, 0.24]),
    (50.0, [0.15, 0.17, 0.19, 0.23]),
];
/// Tabel 1, n > 50: critical value = coefficient / sqrt(n).
pub const KS_LARGE_N: [f64; 4] = [1.07, 1.22, 1.36, 1.63];
/// Significance levels of Tabel 1, in column order.
pub const ALPHAS: [f64; 4] = [0.20, 0.10, 0.05, 0.01];

/// Outlier test K_n by sample size, SNI 2415:2016 Lampiran B.1 (hlm. 50).
pub const KN_TABLE: [(f64, f64); 55] = [
    (10.0, 2.036),
    (11.0, 2.088),
    (12.0, 2.134),
    (13.0, 2.175),
    (14.0, 2.213),
    (15.0, 2.247),
    (16.0, 2.279),
    (17.0, 2.309),
    (18.0, 2.335),
    (19.0, 2.361),
    (20.0, 2.385),
    (21.0, 2.408),
    (22.0, 2.429),
    (23.0, 2.448),
    (24.0, 2.467),
    (25.0, 2.486),
    (26.0, 2.502),
    (27.0, 2.519),
    (28.0, 2.534),
    (29.0, 2.549),
    (30.0, 2.563),
    (31.0, 2.577),
    (32.0, 2.591),
    (33.0, 2.604),
    (34.0, 2.616),
    (35.0, 2.628),
    (36.0, 2.639),
    (37.0, 2.650),
    (38.0, 2.661),
    (39.0, 2.671),
    (40.0, 2.682),
    (41.0, 2.692),
    (42.0, 2.700),
    (43.0, 2.710),
    (44.0, 2.719),
    (45.0, 2.727),
    (46.0, 2.736),
    (47.0, 2.744),
    (48.0, 2.753),
    (49.0, 2.760),
    (50.0, 2.768),
    (55.0, 2.804),
    (60.0, 2.837),
    (65.0, 2.866),
    (70.0, 2.893),
    (75.0, 2.917),
    (80.0, 2.940),
    (85.0, 2.961),
    (90.0, 2.981),
    (95.0, 3.000),
    (100.0, 3.017),
    (110.0, 3.049),
    (120.0, 3.078),
    (130.0, 3.104),
    (140.0, 3.129),
];

/// Chi-Square classes, SNI 2415:2016 hlm. 9 ("k diambil = 5").
pub const CHI_CLASSES: usize = 5;
/// Gumbel frequency factor K = 0.7797 Y - 0.45 (Lampiran B.3.6; Pers. 6 rounds it to 0.78).
pub const GUMBEL_A: f64 = 0.7797;
pub const GUMBEL_B: f64 = 0.45;
/// Smallest |skew| for Pearson III (b = 4 / skew^2 <= 1e6, where the gamma quantile is still
/// exact); below it the distribution is practically the normal one.
pub const SKEW_MIN: f64 = 0.002;

/// Linear interpolation in a table of (x, y) sorted by x; None outside it.
pub fn interpolate(table: &[(f64, f64)], x: f64) -> Option<f64> {
    let first = table.first()?;
    let last = table.last()?;
    if x < first.0 || x > last.0 {
        return None;
    }
    let i = table.iter().position(|(tx, _)| *tx >= x)?;
    if table[i].0 == x || i == 0 {
        return Some(table[i].1);
    }
    let ((x0, y0), (x1, y1)) = (table[i - 1], table[i]);
    Some(y0 + (y1 - y0) * (x - x0) / (x1 - x0))
}

/// Critical K-S value of Tabel 1 for `n` at `alpha` (one of ALPHAS); linear between rows.
pub fn ks_critical(n: usize, alpha: f64) -> Option<f64> {
    let col = ALPHAS.iter().position(|a| (a - alpha).abs() < 1e-12)?;
    let n = n as f64;
    if n > 50.0 {
        return Some(KS_LARGE_N[col] / n.sqrt());
    }
    let rows: Vec<(f64, f64)> = KS_TABLE.iter().map(|(m, v)| (*m, v[col])).collect();
    interpolate(&rows, n)
}

/// Sample statistics as used in SNI 2415:2016 Lampiran B.3: mean, standard deviation with
/// n - 1 (Pers. 8), skewness n S3 / ((n-1)(n-2) s^3) (gives the 0.70 of B.3), and kurtosis as
/// the moment ratio m4 / m2^2 (the value 3 of the normal and 5.4 of Gumbel in Pasal 5.1.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moments {
    pub n: usize,
    pub mean: f64,
    pub sd: f64,
    pub skew: f64,
    pub kurtosis: f64,
}

pub fn moments(x: &[f64]) -> Moments {
    let n = x.len() as f64;
    let mean = x.iter().sum::<f64>() / n;
    let pow = |k: i32| x.iter().map(|v| (v - mean).powi(k)).sum::<f64>();
    let (s2, s3, s4) = (pow(2), pow(3), pow(4));
    let sd = (s2 / (n - 1.0)).sqrt();
    let skew = n * s3 / ((n - 1.0) * (n - 2.0) * sd.powi(3));
    let kurtosis = (s4 / n) / (s2 / n).powi(2);
    Moments {
        n: x.len(),
        mean,
        sd,
        skew,
        kurtosis,
    }
}

/// Standard normal CDF, from erfc(x) = Q(1/2, x^2).
pub fn norm_cdf(z: f64) -> f64 {
    let tail = 0.5 * gamma_q(0.5, z * z / 2.0);
    if z < 0.0 {
        tail
    } else {
        1.0 - tail
    }
}

/// Inverts a non-decreasing CDF on [lo, hi] by bisection (to the f64 resolution).
fn invert(cdf: impl Fn(f64) -> f64, p: f64, mut lo: f64, mut hi: f64) -> f64 {
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if cdf(mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
        if hi - lo <= f64::EPSILON * hi.abs().max(1.0) {
            break;
        }
    }
    0.5 * (lo + hi)
}

/// Standard normal quantile (the Y of Tabel 4, computed).
pub fn norm_ppf(p: f64) -> f64 {
    invert(norm_cdf, p, -40.0, 40.0)
}

/// Gamma CDF with shape b and scale 1.
pub fn gamma_cdf(b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        0.0
    } else {
        1.0 - gamma_q(b, x)
    }
}

/// Standard gamma quantile, the w of Tabel 3 (shape b, scale 1), computed.
pub fn gamma_ppf(b: f64, p: f64) -> f64 {
    let mut hi = b.max(1.0);
    while gamma_cdf(b, hi) < p {
        hi *= 2.0;
    }
    invert(|x| gamma_cdf(b, x), p, 0.0, hi)
}

/// Chi-square quantile with `df` degrees of freedom.
pub fn chi2_ppf(df: f64, p: f64) -> f64 {
    2.0 * gamma_ppf(df / 2.0, p)
}

/// The six distributions of SNI 2415:2016 Pasal 5.1.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Dist {
    Normal,
    #[value(name = "log-normal-2")]
    LogNormal2,
    #[value(name = "log-normal-3")]
    LogNormal3,
    Gumbel,
    PearsonIii,
    LogPearsonIii,
}

pub const DISTS: [Dist; 6] = [
    Dist::Normal,
    Dist::LogNormal2,
    Dist::LogNormal3,
    Dist::Gumbel,
    Dist::PearsonIii,
    Dist::LogPearsonIii,
];

impl Dist {
    pub fn key(self) -> &'static str {
        match self {
            Dist::Normal => "normal",
            Dist::LogNormal2 => "log-normal-2",
            Dist::LogNormal3 => "log-normal-3",
            Dist::Gumbel => "gumbel",
            Dist::PearsonIii => "pearson-iii",
            Dist::LogPearsonIii => "log-pearson-iii",
        }
    }
    /// Parameters estimated from the data (p of df = k - p - 1).
    pub fn n_params(self) -> usize {
        match self {
            Dist::Normal | Dist::LogNormal2 | Dist::Gumbel => 2,
            _ => 3,
        }
    }
}

/// A fitted distribution: its CDF and quantile in data units.
#[derive(Debug, Clone, Copy)]
pub enum Fitted {
    /// mean, sd; `log` = on log10 of the data
    Normal { mu: f64, sigma: f64, log: bool },
    /// X = a + c exp(K y), Pers. 12-16 (C = sigma / sqrt(phi (phi - 1)), as Lampiran B.3.3 uses)
    LogNormal3 { a: f64, c: f64, k: f64 },
    /// X = u + alpha Y_reduced, from K = 0.7797 Y - 0.45 (alpha = 0.7797 s, u = mean - 0.45 s)
    Gumbel { u: f64, alpha: f64 },
    /// X = c + a w (Pers. 18); a carries the sign of the skew; `log` = on log10 of the data
    Pearson { a: f64, b: f64, c: f64, log: bool },
}

/// Fits a distribution by the moments of Pasal 5.1.5; Err explains why it cannot be fitted.
pub fn fit(d: Dist, x: &[f64]) -> Result<Fitted, String> {
    let logs: Vec<f64> = x.iter().map(|v| v.log10()).collect();
    match d {
        Dist::Normal | Dist::LogNormal2 => {
            let m = moments(if d == Dist::Normal { x } else { &logs });
            Ok(Fitted::Normal {
                mu: m.mean,
                sigma: m.sd,
                log: d == Dist::LogNormal2,
            })
        }
        Dist::LogNormal3 => {
            let m = moments(x);
            if m.skew <= 0.0 {
                return Err(format!(
                    "skewness {:.4} is not above 0 (Pers. 12 needs it)",
                    m.skew
                ));
            }
            let u = 1.0 + m.skew * m.skew / 2.0;
            let r = (u * u - 1.0).sqrt();
            let phi = (u + r).cbrt() + (u - r).cbrt() - 1.0;
            let c = m.sd / (phi * (phi - 1.0)).sqrt();
            Ok(Fitted::LogNormal3 {
                a: m.mean - c * phi.sqrt(),
                c,
                k: phi.ln().sqrt(),
            })
        }
        Dist::Gumbel => {
            let m = moments(x);
            Ok(Fitted::Gumbel {
                u: m.mean - GUMBEL_B * m.sd,
                alpha: GUMBEL_A * m.sd,
            })
        }
        Dist::PearsonIii | Dist::LogPearsonIii => {
            let log = d == Dist::LogPearsonIii;
            let m = moments(if log { &logs } else { x });
            if m.skew.abs() < SKEW_MIN {
                return Err(format!(
                    "skewness {:.4} is below {SKEW_MIN} in size; b = 4 / skew^2 is too large (use normal)",
                    m.skew
                ));
            }
            let b = 4.0 / (m.skew * m.skew);
            let a = (m.sd * m.sd / b).sqrt().copysign(m.skew);
            Ok(Fitted::Pearson {
                a,
                b,
                c: m.mean - a * b,
                log,
            })
        }
    }
}

impl Fitted {
    /// Non-exceedance probability of the value x.
    pub fn cdf(&self, x: f64) -> f64 {
        match *self {
            Fitted::Normal { mu, sigma, log } => {
                let v = if log { x.log10() } else { x };
                norm_cdf((v - mu) / sigma)
            }
            Fitted::LogNormal3 { a, c, k } => {
                if x <= a {
                    0.0
                } else {
                    norm_cdf(((x - a) / c).ln() / k)
                }
            }
            Fitted::Gumbel { u, alpha } => (-(-(x - u) / alpha).exp()).exp(),
            Fitted::Pearson { a, b, c, log } => {
                let v = if log { x.log10() } else { x };
                let w = (v - c) / a;
                if a > 0.0 {
                    gamma_cdf(b, w)
                } else {
                    1.0 - gamma_cdf(b, w)
                }
            }
        }
    }

    /// Value with non-exceedance probability np = 1 - 1/T.
    pub fn quantile(&self, np: f64) -> f64 {
        match *self {
            Fitted::Normal { mu, sigma, log } => {
                let v = mu + sigma * norm_ppf(np);
                if log {
                    10f64.powf(v)
                } else {
                    v
                }
            }
            Fitted::LogNormal3 { a, c, k } => a + c * (k * norm_ppf(np)).exp(),
            Fitted::Gumbel { u, alpha } => u + alpha * (-(-np.ln()).ln()),
            Fitted::Pearson { a, b, c, log } => {
                let w = gamma_ppf(b, if a > 0.0 { np } else { 1.0 - np });
                let v = c + a * w;
                if log {
                    10f64.powf(v)
                } else {
                    v
                }
            }
        }
    }
}

/// Chi-Square of Pers. (1) with 5 equal-probability classes (bounds at the 20/40/60/80 %
/// quantiles of the fitted distribution, E_i = n / 5).
pub fn chi_square(f: &Fitted, x: &[f64]) -> f64 {
    let k = CHI_CLASSES as f64;
    let mut observed = [0usize; CHI_CLASSES];
    for v in x {
        let class = ((f.cdf(*v) * k).floor() as usize).min(CHI_CLASSES - 1);
        observed[class] += 1;
    }
    let e = x.len() as f64 / k;
    observed.iter().map(|o| (*o as f64 - e).powi(2) / e).sum()
}

/// Kolmogorov-Smirnov D of Pers. (2)-(4): data sorted ascending, P_empirical = m / (n + 1).
pub fn ks_statistic(f: &Fitted, x: &[f64]) -> f64 {
    let mut s = x.to_vec();
    s.sort_by(f64::total_cmp);
    let n1 = s.len() as f64 + 1.0;
    s.iter()
        .enumerate()
        .map(|(i, v)| (f.cdf(*v) - (i as f64 + 1.0) / n1).abs())
        .fold(0.0, f64::max)
}

/// Outlier bounds of Lampiran B.1 on ln of the data: exp(mean_ln +/- K_n sd_ln); None when
/// n is outside the K_n table (10-140).
pub fn outlier_bounds(x: &[f64]) -> Option<(f64, f64, f64)> {
    let kn = interpolate(&KN_TABLE, x.len() as f64)?;
    let ln: Vec<f64> = x.iter().map(|v| v.ln()).collect();
    let m = moments(&ln);
    Some((kn, (m.mean - kn * m.sd).exp(), (m.mean + kn * m.sd).exp()))
}

/// Mononobe intensity in mm/h, Lampiran E Pers. (A1): I = (R24 / 24) (24 / t)^(2/3).
pub fn mononobe(r24: f64, t_hours: f64) -> f64 {
    (r24 / 24.0) * (24.0 / t_hours).powf(2.0 / 3.0)
}

#[cfg(test)]
#[path = "design_storm_tests.rs"]
mod tests;
