//! `geokit hydro water-balance`: monthly catchment water balance, 100% native Rust.
//!
//! Formulas follow the parameter catalog `water_balance_mock_tm.toml`:
//! - F.J. Mock (1973), FAO/UNDP Bogor (KP-01 PUPR): limited ET, soil moisture, groundwater
//!   storage and total runoff converted to discharge (m3/s).
//! - Thornthwaite & Mather (1957): APWL / soil-moisture bookkeeping (surplus and deficit).

use anyhow::{bail, Result};
use serde::Serialize;

pub use super::water_balance_csv::{month_from_label, parse_monthly_csv, Columns};

/// F.J. Mock parameters (catchment-specific, to be calibrated against observed discharge).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct MockParams {
    /// Exposed surface in percent (0..100).
    pub m_pct: f64,
    /// Soil moisture capacity SMC (mm, > 0).
    pub smc: f64,
    /// Infiltration coefficient i (0..1).
    pub infiltration: f64,
    /// Groundwater recession factor k (0..1).
    pub recession: f64,
    /// Soil moisture at the start of the first month (mm, 0..SMC).
    pub sm_init: f64,
    /// Groundwater storage at the start of the first month (mm, >= 0).
    pub v_init: f64,
}

/// Thornthwaite–Mather parameters.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct TmParams {
    /// Water holding capacity WHC (mm, > 0).
    pub whc: f64,
    /// Soil moisture storage at the start of the first month (mm, 0..WHC).
    pub st_init: f64,
}

/// One month of input.
#[derive(Debug, Clone, PartialEq)]
pub struct MonthInput {
    pub label: String,
    pub days: Option<f64>,
    pub p_mm: f64,
    pub pet_mm: f64,
    pub rain_days: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MockRow {
    pub month: String,
    pub days: f64,
    pub p_mm: f64,
    pub rain_days: f64,
    pub ep_mm: f64,
    pub ea_mm: f64,
    pub sm_mm: f64,
    pub ws_mm: f64,
    pub i_mm: f64,
    pub v_mm: f64,
    pub bf_mm: f64,
    pub dro_mm: f64,
    pub tro_mm: f64,
    pub q_m3s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TmRow {
    pub month: String,
    pub p_mm: f64,
    pub pe_mm: f64,
    pub apwl_mm: f64,
    pub st_mm: f64,
    pub dst_mm: f64,
    pub ae_mm: f64,
    pub def_mm: f64,
    pub sur_mm: f64,
}

fn check_range(name: &str, v: f64, lo: f64, hi: f64) -> Result<()> {
    if !(lo..=hi).contains(&v) {
        bail!("{name} must be between {lo} and {hi} (got {v}).");
    }
    Ok(())
}

pub fn validate_mock_params(p: &MockParams, area_km2: f64) -> Result<()> {
    if !(area_km2.is_finite() && area_km2 > 0.0) {
        bail!("--area-km2 must be > 0 (got {area_km2}).");
    }
    check_range("--m-pct", p.m_pct, 0.0, 100.0)?;
    if !(p.smc.is_finite() && p.smc > 0.0) {
        bail!("--smc (SMC) must be > 0 mm (got {}).", p.smc);
    }
    check_range("--infiltration", p.infiltration, 0.0, 1.0)?;
    check_range("--recession", p.recession, 0.0, 1.0)?;
    if !(0.0..=p.smc).contains(&p.sm_init) {
        bail!(
            "--sm-init must be between 0 and --smc {} mm (got {}).",
            p.smc,
            p.sm_init
        );
    }
    if !(p.v_init.is_finite() && p.v_init >= 0.0) {
        bail!("--v-init must be >= 0 mm (got {}).", p.v_init);
    }
    Ok(())
}

pub fn validate_tm_params(p: &TmParams) -> Result<()> {
    if !(p.whc.is_finite() && p.whc > 0.0) {
        bail!("--whc (WHC) must be > 0 mm (got {}).", p.whc);
    }
    if !(p.st_init > 0.0 && p.st_init <= p.whc) {
        bail!(
            "--st-init must be > 0 and <= --whc {} mm (got {}).",
            p.whc,
            p.st_init
        );
    }
    Ok(())
}

/// Checks P and PET of one month (shared by both methods).
fn validate_month(m: &MonthInput) -> Result<()> {
    if !(m.p_mm.is_finite() && m.p_mm >= 0.0) {
        bail!(
            "Month '{}': rainfall must be >= 0 mm (got {}).",
            m.label,
            m.p_mm
        );
    }
    if !(m.pet_mm.is_finite() && m.pet_mm >= 0.0) {
        bail!(
            "Month '{}': PET must be >= 0 mm (got {}).",
            m.label,
            m.pet_mm
        );
    }
    if let Some(d) = m.days {
        if !(d > 0.0 && d <= 31.0) {
            bail!(
                "Month '{}': DAYS_IN_MONTH must be > 0 and <= 31 (got {d}).",
                m.label
            );
        }
    }
    Ok(())
}

pub fn simulate_mock(months: &[MonthInput], p: &MockParams, area_km2: f64) -> Result<Vec<MockRow>> {
    validate_mock_params(p, area_km2)?;
    let mut sm_prev = p.sm_init;
    let mut v_prev = p.v_init;
    let mut rows = Vec::with_capacity(months.len());
    for m in months {
        validate_month(m)?;
        let Some(days) = m.days else {
            bail!(
                "Month '{}': cannot tell the number of days; add a DAYS_IN_MONTH column or use a month label such as 2020-02, 2 or Feb.",
                m.label
            );
        };
        let Some(n) = m.rain_days else {
            bail!(
                "Month '{}': F.J. Mock needs the number of rain days (RAIN_DAYS column, or --col-days).",
                m.label
            );
        };
        if !(0.0..=days).contains(&n) {
            bail!(
                "Month '{}': RAIN_DAYS must be between 0 and {days} (got {n}).",
                m.label
            );
        }
        // Limited evapotranspiration.
        let de_frac = ((p.m_pct / 20.0) * (18.0 - n) / 100.0).max(0.0);
        let ea = m.pet_mm - m.pet_mm * de_frac;
        // Soil moisture balance.
        let s_diff = m.p_mm - ea;
        let (sm, ws) = if s_diff >= 0.0 {
            let dsm = s_diff.min(p.smc - sm_prev);
            (sm_prev + dsm, s_diff - dsm)
        } else {
            ((sm_prev + s_diff).max(0.0), 0.0)
        };
        // Infiltration, groundwater storage and runoff.
        let i = p.infiltration * ws;
        let v = p.recession * v_prev + 0.5 * (1.0 + p.recession) * i;
        let bf = i - (v - v_prev);
        let dro = ws - i;
        let tro = bf + dro;
        let q = tro * area_km2 * 1000.0 / (days * 86400.0);
        rows.push(MockRow {
            month: m.label.clone(),
            days,
            p_mm: m.p_mm,
            rain_days: n,
            ep_mm: m.pet_mm,
            ea_mm: ea,
            sm_mm: sm,
            ws_mm: ws,
            i_mm: i,
            v_mm: v,
            bf_mm: bf,
            dro_mm: dro,
            tro_mm: tro,
            q_m3s: q,
        });
        sm_prev = sm;
        v_prev = v;
    }
    Ok(rows)
}

pub fn simulate_tm(months: &[MonthInput], p: &TmParams) -> Result<Vec<TmRow>> {
    validate_tm_params(p)?;
    let whc = p.whc;
    let mut st_prev = p.st_init;
    let mut apwl_prev = if st_prev >= whc {
        0.0
    } else {
        whc * (st_prev / whc).ln()
    };
    let mut rows = Vec::with_capacity(months.len());
    for m in months {
        validate_month(m)?;
        let (pp, pe) = (m.p_mm, m.pet_mm);
        let (apwl, st, sur) = if pp < pe {
            let apwl = apwl_prev + (pp - pe);
            (apwl, whc * (apwl / whc).exp(), 0.0)
        } else {
            let tmp = st_prev + pp - pe;
            if tmp >= whc {
                (0.0, whc, tmp - whc)
            } else {
                (whc * (tmp / whc).ln(), tmp, 0.0)
            }
        };
        let dst = st - st_prev;
        // Dry: AE = P + |dST|; wet: AE = PE. Both close P = AE + dST + SUR.
        let ae = if pp < pe { pp - dst } else { pe };
        rows.push(TmRow {
            month: m.label.clone(),
            p_mm: pp,
            pe_mm: pe,
            apwl_mm: apwl,
            st_mm: st,
            dst_mm: dst,
            ae_mm: ae,
            def_mm: pe - ae,
            sur_mm: sur,
        });
        st_prev = st;
        apwl_prev = apwl;
    }
    Ok(rows)
}

/// Flow equalled or exceeded `exceed_pct` percent of the time (Weibull P = m / (N + 1)).
/// Flows are ranked in descending order; between two ranks the value is interpolated
/// linearly. Returns `None` when the exceedance lies outside the record's plotting positions.
pub fn dependable_flow(flows: &[f64], exceed_pct: f64) -> Option<f64> {
    let mut q: Vec<f64> = flows.iter().copied().filter(|v| v.is_finite()).collect();
    if q.is_empty() {
        return None;
    }
    q.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let n = q.len();
    let rank = exceed_pct / 100.0 * (n as f64 + 1.0);
    if !(1.0..=n as f64).contains(&rank) {
        return None;
    }
    let lo = rank.floor() as usize;
    let frac = rank - lo as f64;
    if frac == 0.0 || lo == n {
        return Some(q[lo - 1]);
    }
    Some(q[lo - 1] + (q[lo] - q[lo - 1]) * frac)
}

/// Dependable flow of one calendar month across the years of the record
/// (SNI 6738:2015 Pasal 6.2, discrete mode).
#[derive(Debug, Clone, PartialEq)]
pub struct MonthlyDependable {
    /// Calendar month, 1 = January.
    pub month: usize,
    /// Number of values (years) for this month.
    pub years: usize,
    pub q80: Option<f64>,
    pub q90: Option<f64>,
}

/// Q80 and Q90 per calendar month: the flows of each month are ranked across years
/// (SNI 6738:2015 Pasal 6.2), with the same Weibull rule as [`dependable_flow`].
/// `flows` pairs each value with its calendar month (1-12); months without data are left out.
pub fn dependable_flow_by_month(flows: &[(usize, f64)]) -> Vec<MonthlyDependable> {
    (1..=12)
        .filter_map(|month| {
            let q: Vec<f64> = flows
                .iter()
                .filter(|(m, _)| *m == month)
                .map(|(_, v)| *v)
                .collect();
            (!q.is_empty()).then(|| MonthlyDependable {
                month,
                years: q.len(),
                q80: dependable_flow(&q, 80.0),
                q90: dependable_flow(&q, 90.0),
            })
        })
        .collect()
}

/// Evapotranspiration the soil could not supply, per month (mm).
///
/// The catalog's Mock formulas take Ea from Ep and the exposed surface only; when a dry month
/// empties the soil (SM clipped at 0), Ea is not reduced. The water balance of the whole record
/// then misses exactly this amount: P = Ea + dSM + dV + TRO - unmet. Returns the months where
/// it happens and their unmet Ea.
pub fn mock_unmet_ea(rows: &[MockRow], sm_init: f64) -> Vec<(String, f64)> {
    let mut sm_prev = sm_init;
    let mut out = Vec::new();
    for r in rows {
        let short = -(sm_prev + (r.p_mm - r.ea_mm));
        if short > 1e-9 {
            out.push((r.month.clone(), short));
        }
        sm_prev = r.sm_mm;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_unmet_ea_accounts_for_the_record_balance() {
        // Dry season that empties a small soil store: Ea is not limited by the catalog formulas.
        let p = MockParams {
            m_pct: 0.0,
            smc: 50.0,
            infiltration: 0.4,
            recession: 0.6,
            sm_init: 50.0,
            v_init: 20.0,
        };
        let months = vec![
            month("Jun", 30.0, 10.0, Some(2.0), 120.0),
            month("Jul", 31.0, 5.0, Some(1.0), 130.0),
            month("Agu", 31.0, 200.0, Some(15.0), 110.0),
        ];
        let rows = simulate_mock(&months, &p, 10.0).unwrap();
        let unmet = mock_unmet_ea(&rows, p.sm_init);
        // Jun: 50 + (10 - 120) = -60 -> 60 mm unmet; Jul: 0 + (5 - 130) -> 125 mm unmet.
        assert_eq!(unmet.len(), 2);
        close(unmet[0].1, 60.0, 1e-9, "Jun unmet");
        close(unmet[1].1, 125.0, 1e-9, "Jul unmet");
        let total_unmet: f64 = unmet.iter().map(|u| u.1).sum();
        let sum = |f: fn(&MockRow) -> f64| rows.iter().map(f).sum::<f64>();
        let d_sm = rows.last().unwrap().sm_mm - p.sm_init;
        let d_v = rows.last().unwrap().v_mm - p.v_init;
        close(
            sum(|r| r.p_mm),
            sum(|r| r.ea_mm) + d_sm + d_v + sum(|r| r.tro_mm) - total_unmet,
            1e-9,
            "record balance",
        );
        // The catalog golden test never empties the soil.
        let golden = vec![
            month("Jan", 31.0, 300.0, Some(18.0), 120.0),
            month("Jul", 31.0, 40.0, Some(4.0), 150.0),
        ];
        let g = simulate_mock(&golden, &golden_mock_params(), 100.0).unwrap();
        assert!(mock_unmet_ea(&g, 200.0).is_empty());
    }

    fn close(a: f64, b: f64, tol: f64, what: &str) {
        assert!(
            (a - b).abs() <= tol,
            "{what}: got {a}, want {b} (tol {tol})"
        );
    }

    fn month(label: &str, days: f64, p: f64, n: Option<f64>, pet: f64) -> MonthInput {
        MonthInput {
            label: label.into(),
            days: Some(days),
            p_mm: p,
            pet_mm: pet,
            rain_days: n,
        }
    }

    fn golden_mock_params() -> MockParams {
        MockParams {
            m_pct: 30.0,
            smc: 200.0,
            infiltration: 0.40,
            recession: 0.60,
            sm_init: 200.0,
            v_init: 100.0,
        }
    }

    /// `water_balance_mock_tm.toml` [mock.golden_test]: three chained months, tol 1e-3.
    #[test]
    fn mock_matches_catalog_golden_test() {
        let months = vec![
            month("Jan (basah)", 31.0, 300.0, Some(18.0), 120.0),
            month("Jul (kering)", 31.0, 40.0, Some(4.0), 150.0),
            month("Okt (isi ulang)", 31.0, 200.0, Some(12.0), 130.0),
        ];
        // [Ea, SM, WS, I, V, BF, DRO, TRO, Q]
        let want = [
            [
                120.00, 200.00, 180.00, 72.00, 117.60, 54.40, 108.00, 162.40, 6.0633,
            ],
            [
                118.50, 121.50, 0.00, 0.00, 70.56, 47.04, 0.00, 47.04, 1.7563,
            ],
            [
                118.30, 200.00, 3.20, 1.28, 43.36, 28.48, 1.92, 30.40, 1.1350,
            ],
        ];
        let rows = simulate_mock(&months, &golden_mock_params(), 100.0).unwrap();
        assert_eq!(rows.len(), 3);
        for (r, w) in rows.iter().zip(want.iter()) {
            let got = [
                r.ea_mm, r.sm_mm, r.ws_mm, r.i_mm, r.v_mm, r.bf_mm, r.dro_mm, r.tro_mm, r.q_m3s,
            ];
            for (name, (g, e)) in ["Ea", "SM", "WS", "I", "V", "BF", "DRO", "TRO", "Q"]
                .iter()
                .zip(got.iter().zip(w.iter()))
            {
                close(*g, *e, 1e-3, &format!("{} {name}", r.month));
            }
            // Mass balance: TRO == BF + DRO, and WS == I + DRO.
            close(r.tro_mm, r.bf_mm + r.dro_mm, 1e-9, "TRO = BF + DRO");
            close(r.ws_mm, r.i_mm + r.dro_mm, 1e-9, "WS = I + DRO");
        }
    }

    /// `water_balance_mock_tm.toml` [thornthwaite_mather.golden_test]: tol 1e-4.
    #[test]
    fn tm_matches_catalog_golden_test() {
        let months = vec![
            month("M1 (kering)", 31.0, 40.0, None, 140.0),
            month("M2 (kering)", 31.0, 20.0, None, 120.0),
            month("M3 (basah penuh)", 31.0, 250.0, None, 100.0),
        ];
        // [APWL, ST, dST, AE, DEF, SUR]
        let want = [
            [-100.0000, 77.0126, -72.9874, 112.9874, 27.0126, 0.0000],
            [-200.0000, 39.5396, -37.4730, 57.4730, 62.5270, 0.0000],
            [0.0000, 150.0000, 110.4604, 100.0000, 0.0000, 39.5396],
        ];
        let p = TmParams {
            whc: 150.0,
            st_init: 150.0,
        };
        let rows = simulate_tm(&months, &p).unwrap();
        for (r, w) in rows.iter().zip(want.iter()) {
            let got = [r.apwl_mm, r.st_mm, r.dst_mm, r.ae_mm, r.def_mm, r.sur_mm];
            for (name, (g, e)) in ["APWL", "ST", "dST", "AE", "DEF", "SUR"]
                .iter()
                .zip(got.iter().zip(w.iter()))
            {
                close(*g, *e, 1e-4, &format!("{} {name}", r.month));
            }
            close(
                r.p_mm,
                r.ae_mm + r.dst_mm + r.sur_mm,
                1e-9,
                "P = AE + dST + SUR",
            );
            close(r.pe_mm, r.ae_mm + r.def_mm, 1e-9, "PE = AE + DEF");
        }
    }

    #[test]
    fn tm_partial_recharge_and_mass_balance_over_a_year() {
        // Partial wet month: ST_prev + P - PE < WHC, so APWL = WHC * ln(ST / WHC).
        let p = TmParams {
            whc: 150.0,
            st_init: 60.0,
        };
        let rows = simulate_tm(&[month("A", 30.0, 120.0, None, 100.0)], &p).unwrap();
        close(rows[0].st_mm, 80.0, 1e-9, "ST partial");
        close(
            rows[0].apwl_mm,
            150.0 * (80.0f64 / 150.0).ln(),
            1e-9,
            "APWL partial",
        );
        close(rows[0].sur_mm, 0.0, 1e-12, "SUR partial");

        // A year of mixed months keeps both balances closed in every month.
        let ps = [
            310.0, 280.0, 250.0, 180.0, 120.0, 60.0, 30.0, 25.0, 70.0, 160.0, 240.0, 300.0,
        ];
        let pes = [
            110.0, 105.0, 115.0, 120.0, 125.0, 130.0, 140.0, 145.0, 140.0, 130.0, 115.0, 110.0,
        ];
        let months: Vec<MonthInput> = ps
            .iter()
            .zip(pes.iter())
            .enumerate()
            .map(|(i, (p, e))| month(&format!("M{}", i + 1), 30.0, *p, None, *e))
            .collect();
        let rows = simulate_tm(
            &months,
            &TmParams {
                whc: 150.0,
                st_init: 150.0,
            },
        )
        .unwrap();
        for r in &rows {
            close(r.p_mm, r.ae_mm + r.dst_mm + r.sur_mm, 1e-9, &r.month);
            close(r.pe_mm, r.ae_mm + r.def_mm, 1e-9, &r.month);
            assert!(
                r.st_mm >= 0.0 && r.st_mm <= 150.0 + 1e-9,
                "{} ST in range",
                r.month
            );
            assert!(r.ae_mm <= r.pe_mm + 1e-9, "{} AE <= PE", r.month);
        }
    }

    #[test]
    fn mock_requires_rain_days_and_days() {
        let p = golden_mock_params();
        let no_n = vec![month("Jan", 31.0, 300.0, None, 120.0)];
        let err = simulate_mock(&no_n, &p, 100.0).unwrap_err().to_string();
        assert!(err.contains("RAIN_DAYS") && err.contains("Jan"), "{err}");
        let mut no_days = month("Bulan X", 31.0, 300.0, Some(10.0), 120.0);
        no_days.days = None;
        let err = simulate_mock(&[no_days], &p, 100.0)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("DAYS_IN_MONTH") && err.contains("Bulan X"),
            "{err}"
        );
    }

    #[test]
    fn parameter_bounds_are_enforced() {
        let ok = golden_mock_params();
        assert!(validate_mock_params(&ok, 100.0).is_ok());
        for (bad, area, key) in [
            (MockParams { m_pct: 101.0, ..ok }, 100.0, "m"),
            (MockParams { m_pct: -1.0, ..ok }, 100.0, "m"),
            (MockParams { smc: 0.0, ..ok }, 100.0, "SMC"),
            (
                MockParams {
                    infiltration: 1.2,
                    ..ok
                },
                100.0,
                "infiltration",
            ),
            (
                MockParams {
                    recession: -0.1,
                    ..ok
                },
                100.0,
                "recession",
            ),
            (
                MockParams {
                    sm_init: 250.0,
                    ..ok
                },
                100.0,
                "sm-init",
            ),
            (MockParams { v_init: -1.0, ..ok }, 100.0, "v-init"),
            (ok, 0.0, "area"),
            (
                MockParams {
                    smc: f64::NAN,
                    ..ok
                },
                100.0,
                "SMC",
            ),
        ] {
            let err = validate_mock_params(&bad, area).unwrap_err().to_string();
            assert!(err.contains(key), "{key}: {err}");
        }
        assert!(validate_tm_params(&TmParams {
            whc: 150.0,
            st_init: 150.0
        })
        .is_ok());
        assert!(validate_tm_params(&TmParams {
            whc: 0.0,
            st_init: 0.0
        })
        .is_err());
        assert!(validate_tm_params(&TmParams {
            whc: 150.0,
            st_init: 151.0
        })
        .is_err());

        let p = golden_mock_params();
        for bad in [
            month("Neg", 31.0, -1.0, Some(10.0), 120.0),
            month("NegPet", 31.0, 10.0, Some(10.0), -5.0),
            month("Days", 31.0, 10.0, Some(32.0), 120.0),
            month("Len", 40.0, 10.0, Some(10.0), 120.0),
        ] {
            assert!(
                simulate_mock(std::slice::from_ref(&bad), &p, 100.0).is_err(),
                "{}",
                bad.label
            );
        }
    }

    /// SNI 6738:2015 Lampiran A: 20 years (1982-2001) x 12 months, Tabel A.1.1 (m3/s).
    const SNI_6738_A11: [[f64; 12]; 20] = [
        [
            118.0, 63.9, 77.2, 155.0, 39.6, 23.9, 14.2, 9.1, 8.2, 6.2, 9.8, 92.2,
        ],
        [
            104.0, 117.0, 116.0, 127.0, 99.3, 32.4, 16.3, 6.7, 2.2, 28.5, 94.5, 69.6,
        ],
        [
            138.0, 136.0, 104.0, 140.0, 109.0, 41.9, 23.1, 30.8, 117.0, 101.0, 80.3, 138.0,
        ],
        [
            116.0, 118.0, 84.6, 115.0, 78.0, 93.2, 54.2, 18.1, 39.1, 68.8, 40.2, 100.0,
        ],
        [
            110.0, 74.4, 210.0, 146.0, 62.0, 73.8, 59.9, 44.7, 72.5, 82.5, 144.0, 64.8,
        ],
        [
            73.5, 84.2, 122.0, 111.0, 54.0, 43.7, 20.0, 6.3, 7.0, 24.0, 58.4, 117.0,
        ],
        [
            184.0, 169.0, 106.0, 101.0, 143.0, 48.2, 15.3, 13.6, 12.4, 52.9, 78.9, 165.0,
        ],
        [
            76.0, 131.0, 69.7, 165.0, 122.0, 51.5, 32.9, 41.4, 34.4, 44.2, 64.3, 132.0,
        ],
        [
            67.7, 136.0, 87.6, 92.7, 63.6, 57.5, 26.9, 31.7, 24.8, 13.3, 22.3, 108.0,
        ],
        [
            71.8, 64.1, 155.0, 123.0, 43.8, 42.9, 29.0, 5.7, 6.9, 6.3, 115.0, 96.7,
        ],
        [
            138.0, 126.0, 173.0, 171.0, 90.2, 50.6, 34.0, 28.6, 42.7, 81.7, 97.6, 141.0,
        ],
        [
            77.4, 51.8, 164.0, 106.0, 67.4, 45.9, 13.8, 23.8, 15.2, 17.8, 56.7, 128.0,
        ],
        [
            173.0, 166.0, 149.0, 167.0, 68.7, 41.1, 7.2, 5.3, 6.0, 9.2, 35.3, 46.8,
        ],
        [
            92.4, 79.2, 123.0, 111.0, 69.6, 74.8, 65.2, 11.8, 19.1, 32.5, 103.0, 66.6,
        ],
        [
            99.9, 89.0, 97.9, 111.0, 39.0, 27.6, 27.0, 19.1, 28.6, 45.5, 184.0, 128.0,
        ],
        [
            88.2, 56.7, 55.6, 72.6, 72.5, 14.1, 9.6, 8.4, 6.4, 8.8, 14.1, 37.0,
        ],
        [
            56.1, 156.0, 174.0, 181.0, 92.2, 80.9, 129.0, 39.4, 37.1, 76.9, 129.0, 96.1,
        ],
        [
            118.0, 83.9, 113.0, 113.0, 96.2, 37.1, 17.3, 10.6, 8.8, 41.4, 106.0, 106.0,
        ],
        [
            125.0, 81.8, 35.2, 43.0, 81.0, 79.3, 44.8, 79.9, 25.1, 132.0, 176.0, 42.0,
        ],
        [
            120.0, 116.0, 103.0, 194.0, 102.0, 65.4, 19.4, 33.3, 31.1, 115.0, 226.0, 83.7,
        ],
    ];

    #[test]
    fn dependable_flow_matches_sni_6738_2015_annex_a() {
        // Continuous mode (Pasal 6.1), n = 240, Weibull m/(n+1): Q80 27.12, Q90 13.33.
        // The printed Tabel A.1.2 (27.60 / 13.60) ranks with m/n, contrary to Persamaan (1).
        let all: Vec<f64> = SNI_6738_A11.iter().flatten().copied().collect();
        close(
            dependable_flow(&all, 80.0).unwrap(),
            27.12,
            1e-3,
            "continuous Q80",
        );
        close(
            dependable_flow(&all, 90.0).unwrap(),
            13.33,
            1e-3,
            "continuous Q90",
        );
        // Discrete mode per calendar month (Pasal 6.2, Tabel A.2.1), n = 20, Weibull m/21.
        let expected: [(f64, f64); 12] = [
            (74.000, 68.110),  // Jan
            (66.160, 57.420),  // Feb
            (78.680, 57.010),  // Mar
            (102.000, 74.610), // Apr
            (55.600, 40.020),  // Mei
            (33.340, 24.270),  // Jun
            (14.420, 10.020),  // Jul
            (7.040, 5.760),    // Agust
            (6.920, 6.040),    // Sep
            (10.020, 6.550),   // Oct
            (36.280, 14.920),  // Nov
            (65.160, 42.480),  // Des
        ];
        let pairs: Vec<(usize, f64)> = SNI_6738_A11
            .iter()
            .flat_map(|year| year.iter().enumerate().map(|(i, q)| (i + 1, *q)))
            .collect();
        let by_month = dependable_flow_by_month(&pairs);
        assert_eq!(by_month.len(), 12);
        for (got, (q80, q90)) in by_month.iter().zip(expected) {
            assert_eq!(got.years, 20, "month {}", got.month);
            close(
                got.q80.unwrap(),
                q80,
                1e-3,
                &format!("Q80 month {}", got.month),
            );
            close(
                got.q90.unwrap(),
                q90,
                1e-3,
                &format!("Q90 month {}", got.month),
            );
        }
    }

    #[test]
    fn dependable_flow_by_month_skips_empty_months_and_short_records() {
        let pairs = [(1, 10.0), (1, 20.0), (3, 5.0)];
        let by_month = dependable_flow_by_month(&pairs);
        assert_eq!(by_month.len(), 2);
        assert_eq!((by_month[0].month, by_month[0].years), (1, 2));
        // P = 80% needs rank 0.8 * 3 = 2.4 > n = 2: outside the record.
        assert_eq!(by_month[0].q80, None);
        assert_eq!((by_month[1].month, by_month[1].q90), (3, None));
    }

    #[test]
    fn dependable_flow_uses_weibull_with_interpolation() {
        // N = 9, P = m / 10. Descending: 9,8,...,1. Q80 -> m = 8 -> 2.0 exactly.
        let q: Vec<f64> = (1..=9).map(|v| v as f64).collect();
        close(
            dependable_flow(&q, 80.0).unwrap(),
            2.0,
            1e-12,
            "Q80 exact rank",
        );
        close(
            dependable_flow(&q, 90.0).unwrap(),
            1.0,
            1e-12,
            "Q90 exact rank",
        );
        // 85% -> m = 8.5 -> halfway between 2.0 and 1.0.
        close(
            dependable_flow(&q, 85.0).unwrap(),
            1.5,
            1e-12,
            "Q85 interpolated",
        );
        // Outside the plotting positions of the record -> None.
        assert_eq!(dependable_flow(&q, 95.0), None);
        assert_eq!(dependable_flow(&[], 80.0), None);
        // Order of the input does not matter.
        let shuffled = [3.0, 9.0, 1.0, 7.0, 5.0, 2.0, 8.0, 4.0, 6.0];
        close(
            dependable_flow(&shuffled, 80.0).unwrap(),
            2.0,
            1e-12,
            "shuffled",
        );
    }
}
