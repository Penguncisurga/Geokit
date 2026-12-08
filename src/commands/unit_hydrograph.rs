//! Synthetic unit hydrographs of SNI 2415:2016 for 1 mm of effective rain: SCS (Pasal 5.4.2.3,
//! Tabel 13), Snyder-Alexeyev (Pers. 76-84, A.3.1), ITB-1 and ITB-2 (Lampiran F B.1) and
//! Nakayasu (Lampiran F B.2). Ordinates are in m3/s per mm at a uniform step `dt` in hours.
//! The command part is in `unit_hydrograph_cli.rs`.

/// SCS dimensionless unit hydrograph, SNI 2415:2016 Tabel 13: (t/Tp, q/qp).
pub const SCS_TABLE13: [(f64, f64); 28] = [
    (0.0, 0.0),
    (0.1, 0.015),
    (0.2, 0.075),
    (0.3, 0.16),
    (0.4, 0.28),
    (0.5, 0.43),
    (0.6, 0.60),
    (0.7, 0.77),
    (0.8, 0.89),
    (0.9, 0.97),
    (1.0, 1.00),
    (1.1, 0.98),
    (1.2, 0.92),
    (1.3, 0.84),
    (1.4, 0.75),
    (1.5, 0.66),
    (1.6, 0.56),
    (1.8, 0.42),
    (2.0, 0.32),
    (2.2, 0.24),
    (2.4, 0.18),
    (2.6, 0.13),
    (2.8, 0.098),
    (3.0, 0.075),
    (3.5, 0.036),
    (4.0, 0.018),
    (4.5, 0.009),
    (5.0, 0.004),
];
/// SCS peak factor per mm: C = 2.08 per cm (Pasal 5.4.2.3).
pub const SCS_C_PER_MM: f64 = 0.208;
/// SCS lag tp = 0.6 Tc.
pub const SCS_LAG_RATIO: f64 = 0.6;
/// SCS triangular base Tb = 2.67 Tp.
pub const SCS_TRIANGLE_BASE: f64 = 2.67;
/// Volume tolerance of shapes that conserve 1 mm by construction, and of any normalized one.
pub const TOL_ANALYTIC: f64 = 0.005;
/// Volume tolerance of the raw empirical formulas (owner decision UH-2).
pub const TOL_RAW: f64 = 0.05;
/// m3 of 1 mm over 1 km2.
const M3_PER_MM_KM2: f64 = 1000.0;
const S_PER_H: f64 = 3600.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Method {
    Scs,
    Nakayasu,
    Snyder,
    Itb1,
    Itb2,
}

impl Method {
    pub fn key(self) -> &'static str {
        match self {
            Method::Scs => "scs",
            Method::Nakayasu => "nakayasu",
            Method::Snyder => "snyder",
            Method::Itb1 => "itb1",
            Method::Itb2 => "itb2",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ScsShape {
    Table13,
    Triangular,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Lag {
    Snyder,
    Nakayasu,
}

/// A unit hydrograph on a uniform grid.
#[derive(Debug, Clone)]
pub struct Uh {
    pub dt: f64,
    /// m3/s per mm of effective rain, at t = k dt.
    pub q: Vec<f64>,
    /// Named intermediate values (hours, m3/s, dimensionless).
    pub params: Vec<(&'static str, f64)>,
    /// Peak of the formula before any normalization, m3/s per mm.
    pub qp: f64,
    /// Volume the hydrograph should carry, m3.
    pub target_m3: f64,
    /// Shape conserves volume by construction (tolerance 0.5%), else raw empirical (5%).
    pub analytic: bool,
}

impl Uh {
    pub fn volume_m3(&self) -> f64 {
        trapezoid(&self.q, self.dt) * S_PER_H
    }
    pub fn volume_error(&self) -> f64 {
        self.volume_m3() / self.target_m3 - 1.0
    }
}

pub fn trapezoid(y: &[f64], dx: f64) -> f64 {
    if y.len() < 2 {
        return 0.0;
    }
    dx * (y.iter().sum::<f64>() - 0.5 * (y[0] + y[y.len() - 1]))
}

/// Number of steps that reach `tb` (ceil, tolerant to rounding).
fn steps(tb: f64, dt: f64) -> usize {
    (tb / dt - 1e-9).ceil().max(1.0) as usize
}

fn grid(tb: f64, dt: f64, f: impl Fn(f64) -> f64) -> Vec<f64> {
    (0..=steps(tb, dt)).map(|k| f(k as f64 * dt)).collect()
}

/// Linear interpolation in Tabel 13; 0 beyond 5 Tp.
pub fn scs_ratio(x: f64) -> f64 {
    let last = SCS_TABLE13[SCS_TABLE13.len() - 1];
    if x <= 0.0 || x > last.0 {
        return 0.0;
    }
    let i = SCS_TABLE13.iter().position(|p| p.0 >= x).unwrap_or(0);
    let (a, b) = (SCS_TABLE13[i - 1], SCS_TABLE13[i]);
    a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0)
}

/// SCS: Tp = tr/2 + 0.6 Tc, qp = 0.208 A / Tp; tr = dt.
pub fn scs(area: f64, tc: f64, dt: f64, shape: ScsShape) -> Uh {
    let tp = SCS_LAG_RATIO * tc;
    let big_tp = dt / 2.0 + tp;
    let qp = SCS_C_PER_MM * area / big_tp;
    let (tb, q) = match shape {
        ScsShape::Table13 => {
            let tb = SCS_TABLE13[SCS_TABLE13.len() - 1].0 * big_tp;
            (tb, grid(tb, dt, |t| qp * scs_ratio(t / big_tp)))
        }
        ScsShape::Triangular => {
            let tb = SCS_TRIANGLE_BASE * big_tp;
            let f = |t: f64| {
                if t <= big_tp {
                    qp * t / big_tp
                } else {
                    (qp * (tb - t) / (tb - big_tp)).max(0.0)
                }
            };
            (tb, grid(tb, dt, f))
        }
    };
    Uh {
        dt,
        q,
        params: vec![("tp_h", tp), ("Tp_h", big_tp), ("Tb_h", tb), ("qp_m3s", qp)],
        qp,
        target_m3: M3_PER_MM_KM2 * area,
        analytic: shape == ScsShape::Triangular,
    }
}

/// Snyder lag, peak and Alexeyev shape (Pers. 76-81, A.3.1); tR = dt.
pub struct SnyderIn {
    pub area: f64,
    pub l: f64,
    pub lc: f64,
    pub ct: f64,
    pub cp: f64,
    pub n: f64,
    pub tb_ratio: f64,
}

pub fn snyder(s: &SnyderIn, dt: f64) -> Uh {
    let tp = s.ct * (s.l * s.lc).powf(s.n);
    let qp_spec = 275.0 * s.cp / tp;
    let te = tp / 5.5;
    // Pers. (80) prints 0.5 (tR - te); the worked example A.3.1 uses 0.5 tR.
    let big_tp = if te > dt {
        tp + 0.25 * (dt - te) + 0.5 * dt
    } else {
        tp + 0.5 * dt
    };
    let qp = qp_spec * s.area / M3_PER_MM_KM2;
    let lambda = qp * big_tp * S_PER_H / (M3_PER_MM_KM2 * s.area);
    let a = 1.32 * lambda * lambda + 0.15 * lambda + 0.045;
    let tb = s.tb_ratio * big_tp;
    let q = grid(tb, dt, |t| {
        let x = t / big_tp;
        if x <= 0.0 {
            0.0
        } else {
            qp * 10f64.powf(-a * (1.0 - x).powi(2) / x)
        }
    });
    Uh {
        dt,
        q,
        params: vec![
            ("tp_h", tp),
            ("qp_l_s_km2", qp_spec),
            ("te_h", te),
            ("Tp_h", big_tp),
            ("lambda", lambda),
            ("a", a),
            ("Tb_h", tb),
            ("qp_m3s", qp),
        ],
        qp,
        target_m3: M3_PER_MM_KM2 * s.area,
        analytic: false,
    }
}

/// Nakayasu (B11-B20), Tg by B13, the continuous boundary Tp + 2.5 T0.3 (owner decision UH-3).
pub struct NakayasuIn {
    pub area: f64,
    pub l: f64,
    pub c: f64,
    pub alpha: f64,
    pub tb_ratio: f64,
}

pub fn nakayasu_tg(l: f64) -> f64 {
    if l < 15.0 {
        0.21 * l.powf(0.7)
    } else {
        0.4 + 0.058 * l
    }
}

pub fn nakayasu(s: &NakayasuIn, dt: f64) -> Uh {
    let tg = nakayasu_tg(s.l);
    let tr = 0.75 * tg;
    let big_tp = tg + 0.8 * tr;
    let t03 = s.alpha * tg;
    let qp = s.c * s.area / (3.6 * (0.3 * big_tp + t03));
    let f = |t: f64| {
        if t <= big_tp {
            qp * (t / big_tp).powf(2.4)
        } else if t <= big_tp + t03 {
            qp * 0.3f64.powf((t - big_tp) / t03)
        } else if t <= big_tp + 2.5 * t03 {
            qp * 0.3f64.powf((t - big_tp + 0.5 * t03) / (1.5 * t03))
        } else {
            qp * 0.3f64.powf((t - big_tp + 1.5 * t03) / (2.0 * t03))
        }
    };
    let tb = s.tb_ratio * big_tp;
    Uh {
        dt,
        q: grid(tb, dt, f),
        params: vec![
            ("Tg_h", tg),
            ("Tr_h", tr),
            ("Tp_h", big_tp),
            ("T03_h", t03),
            ("Tb_h", tb),
            ("qp_m3s", qp),
        ],
        qp,
        target_m3: s.c * M3_PER_MM_KM2 * s.area,
        analytic: false,
    }
}

/// ITB-1 / ITB-2 (Lampiran F B.1); Tr = dt.
pub struct ItbIn {
    pub area: f64,
    pub l: f64,
    pub lag: Lag,
    pub ct: f64,
    pub cp: f64,
    /// alpha and beta; Tabel LB.1 values when the user gives none.
    pub alpha: f64,
    pub beta: f64,
    pub tb_ratio: f64,
}

/// Tabel LB.1: (ITB-1 alpha, ITB-2 alpha, ITB-2 beta) for a lag formula.
pub fn itb_defaults(lag: Lag) -> (f64, f64, f64) {
    match lag {
        Lag::Snyder => (1.5, 2.5, 1.0),
        Lag::Nakayasu => (0.62, 2.5, 0.72),
    }
}

/// (tp, Tp) by B1 + B4 (Snyder) or B2 + B5 (Nakayasu).
pub fn itb_times(lag: Lag, l: f64, ct: f64, tr: f64) -> (f64, f64) {
    match lag {
        Lag::Snyder => {
            let tp = ct * 0.81225 * l.powf(0.6);
            (tp, tp + 0.5 * tr)
        }
        Lag::Nakayasu => {
            let tp = ct
                * if l < 15.0 {
                    0.21 * l.powf(0.7)
                } else {
                    0.527 + 0.058 * l
                };
            (tp, 1.6 * tp)
        }
    }
}

pub fn itb(m: Method, s: &ItbIn, dt: f64) -> Uh {
    let (tp, big_tp) = itb_times(s.lag, s.l, s.ct, dt);
    let (alpha, beta, cp) = (s.alpha, s.beta, s.cp);
    let shape = move |x: f64| -> f64 {
        if m == Method::Itb1 {
            if x <= 0.0 {
                0.0
            } else {
                (2.0 - x - 1.0 / x).exp().powf(alpha * cp)
            }
        } else if x <= 1.0 {
            x.max(0.0).powf(alpha)
        } else {
            // SNI B8: exp(1 - t^(beta Cp)).
            (1.0 - x.powf(beta * cp)).exp()
        }
    };
    let tb = s.tb_ratio * big_tp;
    let q_dimless = grid(tb, dt, |t| shape(t / big_tp));
    let a_hss = trapezoid(&q_dimless, dt / big_tp);
    let qp = s.area / (3.6 * big_tp * a_hss);
    Uh {
        dt,
        q: q_dimless.iter().map(|v| qp * v).collect(),
        params: vec![
            ("tp_h", tp),
            ("Tp_h", big_tp),
            ("Tb_h", tb),
            ("alpha", alpha),
            ("beta", if m == Method::Itb2 { beta } else { f64::NAN }),
            ("A_HSS", a_hss),
            ("qp_m3s", qp),
        ],
        qp,
        target_m3: M3_PER_MM_KM2 * s.area,
        analytic: true,
    }
}

/// Scales the ordinates so the volume is exactly the target; returns the factor.
pub fn normalize(uh: &mut Uh) -> f64 {
    let k = uh.target_m3 / uh.volume_m3();
    uh.q.iter_mut().for_each(|v| *v *= k);
    k
}

/// Direct runoff by convolution of effective rain per step (mm) with the UH, plus baseflow.
pub fn convolve(uh: &[f64], rain: &[f64], baseflow: f64) -> Vec<f64> {
    let n = uh.len() + rain.len() - 1;
    let mut q = vec![baseflow; n];
    for (i, p) in rain.iter().enumerate() {
        for (j, u) in uh.iter().enumerate() {
            q[i + j] += p * u;
        }
    }
    q
}

#[cfg(test)]
#[path = "unit_hydrograph_tests.rs"]
mod tests;
