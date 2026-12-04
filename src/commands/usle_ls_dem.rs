//! LS from a DEM for the raster mode of `hydro usle` (research path, PR 2b): Moore & Burch (1986)
//! and Desmet & Govers (1996) with the McCool et al. S (1987) and m (1989). ArcGIS Pro routes the
//! flow (Fill, D8 Flow Direction, Flow Accumulation); the runner evaluates the same formulas as
//! here with the constants this module sends; the Rust functions are the tested reference. Catalog: `usle-ls-dem` (usle_ls_dem.toml).

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;

use super::usle_raster::Stats;

/// Parameter catalog entry of the flow methods.
pub const CATALOG_ID: &str = "usle-ls-dem (GeoKit parameter catalog, extracted 2026-12-04)";
/// Unit plot length (72.6 ft) and sine of its 9 % slope (USDA AH-703 p. 144).
pub const UNIT_LENGTH_M: f64 = 22.13;
pub const UNIT_SIN: f64 = 0.0896;
/// Moore & Burch exponents most used in GIS (catalog: m 0.4-0.6, n 1.2-1.4).
pub const MB_M_DEFAULT: f64 = 0.4;
pub const MB_N_DEFAULT: f64 = 1.3;
const MB_M_RANGE: [f64; 2] = [0.4, 0.6];
const MB_N_RANGE: [f64; 2] = [1.2, 1.4];
/// McCool et al. (1987) S: below 9 % 10.8 sin + 0.03, from 9 % 16.8 sin - 0.50.
const S_BREAK_PCT: f64 = 9.0;
const S_LOW: [f64; 2] = [10.8, 0.03];
const S_HIGH: [f64; 2] = [16.8, -0.50];
/// McCool et al. (1989) beta = (sin / 0.0896) / (3.0 sin^0.8 + 0.56).
const BETA: [f64; 3] = [3.0, 0.8, 0.56];
/// RUSLE2 science documentation p. 121: maximum overland flow path length 1,000 ft.
const RUSLE2_MAX_LENGTH_M: f64 = 304.8;

/// How the raster mode gets LS from `--dem`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum LsMethod {
    /// P.32/2009 p. 45-46 from the slope and --slope-length
    P32,
    /// Moore & Burch (1986) from D8 flow accumulation
    MooreBurch,
    /// Desmet & Govers (1996) from D8 flow accumulation, McCool S and m
    DesmetGovers,
}

/// Rill to interrill erosion ratio, the McCool et al. (1989) beta multiplier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum RillRatio {
    /// x0.5: interrill dominated (consolidated no-till, rangeland)
    Low,
    /// x1.0: moderate (default)
    Moderate,
    /// x2.0: highly susceptible to rill erosion (fresh construction slopes)
    High,
}

impl RillRatio {
    pub fn factor(self) -> f64 {
        match self {
            RillRatio::Low => 0.5,
            RillRatio::Moderate => 1.0,
            RillRatio::High => 2.0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            RillRatio::Low => "low",
            RillRatio::Moderate => "moderate",
            RillRatio::High => "high",
        }
    }
}

/// LS from flow accumulation: the method used for A, and the settings of both methods (the
/// other one is reported for comparison).
#[derive(Debug, Clone, PartialEq)]
pub struct FlowLs {
    pub primary: LsMethod,
    pub mb_m: f64,
    pub mb_n: f64,
    pub rill: RillRatio,
    /// Upstream flow length cap in metres (`--max-slope-length`).
    pub max_length: Option<f64>,
    /// Fill the DEM sinks before routing (default; `--no-fill` for closed basins).
    pub fill: bool,
}

/// Flags of the flow methods, before they are checked.
pub struct FlowArgs {
    pub ls_m: Option<f64>,
    pub ls_n: Option<f64>,
    pub rill: Option<RillRatio>,
    pub max_length: Option<f64>,
    pub no_fill: bool,
}

impl FlowArgs {
    pub fn any(&self) -> bool {
        self.ls_m.is_some()
            || self.ls_n.is_some()
            || self.rill.is_some()
            || self.max_length.is_some()
            || self.no_fill
    }
}

impl FlowLs {
    /// `method` is moore-burch or desmet-govers; flags of the other method are refused.
    pub fn from_args(method: LsMethod, a: FlowArgs) -> Result<FlowLs> {
        match method {
            LsMethod::P32 => bail!("--ls-method p32 takes --slope-length, not flow settings."),
            LsMethod::MooreBurch if a.rill.is_some() => {
                bail!("--rill-ratio is for --ls-method desmet-govers (McCool m).")
            }
            LsMethod::DesmetGovers if a.ls_m.is_some() || a.ls_n.is_some() => {
                bail!("--ls-m and --ls-n are for --ls-method moore-burch; desmet-govers takes m from McCool et al. (1989), see --rill-ratio.")
            }
            _ => {}
        }
        for (flag, v) in [
            ("ls-m", a.ls_m),
            ("ls-n", a.ls_n),
            ("max-slope-length", a.max_length),
        ] {
            if let Some(v) = v {
                if !(v.is_finite() && v > 0.0) {
                    bail!("--{flag} must be > 0 (got {v}).");
                }
            }
        }
        Ok(FlowLs {
            primary: method,
            mb_m: a.ls_m.unwrap_or(MB_M_DEFAULT),
            mb_n: a.ls_n.unwrap_or(MB_N_DEFAULT),
            rill: a.rill.unwrap_or(RillRatio::Moderate),
            max_length: a.max_length,
            fill: !a.no_fill,
        })
    }

    /// Constants for the ArcGIS Pro runner.
    pub fn runner_spec(&self) -> Value {
        json!({
            "primary": key(self.primary),
            "unit_length_m": UNIT_LENGTH_M,
            "unit_sin": UNIT_SIN,
            "mb_m": self.mb_m,
            "mb_n": self.mb_n,
            "rill_factor": self.rill.factor(),
            "beta": BETA,
            "s_break_pct": S_BREAK_PCT,
            "s_low": S_LOW,
            "s_high": S_HIGH,
            "max_length_m": self.max_length,
            "fill": self.fill,
        })
    }
}

fn key(m: LsMethod) -> &'static str {
    match m {
        LsMethod::P32 => "p32",
        LsMethod::MooreBurch => "moore_burch",
        LsMethod::DesmetGovers => "desmet_govers",
    }
}

/// Moore & Burch (1986): LS = (A_s / 22.13)^m (sin b / 0.0896)^n, A_s in m2/m.
#[cfg(test)]
pub fn moore_burch(a_s: f64, sin_b: f64, m: f64, n: f64) -> f64 {
    (a_s / UNIT_LENGTH_M).powf(m) * (sin_b / UNIT_SIN).powf(n)
}

/// McCool et al. (1989) m = beta / (1 + beta), beta times the rill ratio factor.
#[cfg(test)]
pub fn mccool_m(sin_b: f64, rill: f64) -> f64 {
    let beta = rill * (sin_b / UNIT_SIN) / (BETA[0] * sin_b.powf(BETA[1]) + BETA[2]);
    beta / (1.0 + beta)
}

/// McCool et al. (1987) S; `slope_pct` is the slope in percent (rise / run x 100).
#[cfg(test)]
pub fn mccool_s(sin_b: f64, slope_pct: f64) -> f64 {
    let [a, b] = if slope_pct < S_BREAK_PCT {
        S_LOW
    } else {
        S_HIGH
    };
    a * sin_b + b
}

/// Contour width factor x = |sin a| + |cos a| (aspect in degrees); flat cells (ArcGIS aspect -1)
/// take x = 1 (owner decision 2026-12-05).
#[cfg(test)]
pub fn width_factor(aspect_deg: f64) -> f64 {
    if aspect_deg < 0.0 {
        return 1.0;
    }
    let a = aspect_deg.to_radians();
    a.sin().abs() + a.cos().abs()
}

/// Desmet & Govers (1996) L of one cell: A_in is the upstream area entering it (m2), D the cell size.
#[cfg(test)]
pub fn desmet_govers_l(a_in: f64, d: f64, x: f64, m: f64) -> f64 {
    ((a_in + d * d).powf(m + 1.0) - a_in.powf(m + 1.0))
        / (x.powf(m) * d.powf(m + 2.0) * UNIT_LENGTH_M.powf(m))
}

/// LS statistics per method from the runner: [min, mean, max].
pub type LsStats = BTreeMap<String, [f64; 3]>;

/// The `ls_comparison` section: both methods, the one used for A first.
pub fn section(flow: &FlowLs, stats: Option<&LsStats>, flat_cells: Option<u64>) -> Value {
    let mut order = [LsMethod::MooreBurch, LsMethod::DesmetGovers];
    if flow.primary == LsMethod::DesmetGovers {
        order.reverse();
    }
    let rows: Vec<Value> = order
        .iter()
        .map(|m| {
            let s = stats.and_then(|st| st.get(key(*m)));
            let params = match m {
                LsMethod::MooreBurch => format!("m = {}, n = {}", flow.mb_m, flow.mb_n),
                _ => format!(
                    "McCool S (1987), m (1989), rill ratio {} (beta x{})",
                    flow.rill.label(),
                    flow.rill.factor()
                ),
            };
            json!({
                "method": label(*m),
                "parameters": params,
                "used_for_a": *m == flow.primary,
                "min": s.map(|v| super::usle_report::round(v[0], 4)),
                "mean": s.map(|v| super::usle_report::round(v[1], 4)),
                "max": s.map(|v| super::usle_report::round(v[2], 4)),
            })
        })
        .collect();
    json!({
        "methods": rows,
        "max_slope_length_m": flow.max_length,
        "flat_cells": flat_cells,
    })
}

fn label(m: LsMethod) -> &'static str {
    match m {
        LsMethod::P32 => "P.32/2009",
        LsMethod::MooreBurch => "Moore & Burch (1986)",
        LsMethod::DesmetGovers => "Desmet & Govers (1996)",
    }
}

pub fn method_label(flow: &FlowLs) -> &'static str {
    label(flow.primary)
}

/// Provenance notes of the flow methods.
pub(crate) fn notes(flow: &FlowLs, s: &Stats) -> Vec<String> {
    let cell_m = s.cell_w;
    let cell_ha = s.cell_w * s.cell_h / 10_000.0;
    let mut n = vec![
        format!(
            "LS from the DEM by {} (used for A); {} is reported for comparison. Flow: ArcGIS Pro Fill (unless --no-fill), Flow Direction D8, Flow Accumulation (upstream cells, the cell itself not counted); slope and aspect from the same surface. DEM cell size {cell_m} m: LS depends on the DEM resolution, so compare results only at the same resolution.",
            method_label(flow),
            label(if flow.primary == LsMethod::MooreBurch { LsMethod::DesmetGovers } else { LsMethod::MooreBurch }),
        ),
        format!(
            "Moore & Burch (1986): LS = (A_s / {UNIT_LENGTH_M})^m (sin b / {UNIT_SIN})^n with A_s = flow accumulation x cell size (m2/m), m = {}, n = {}; cells with no upstream cell get LS = 0 and so A = 0. Formula taken from JPPDAS 2024 p. 118 and BRIN 2022 p. 74 (the 1986 paper is paywalled).",
            flow.mb_m, flow.mb_n
        ),
        format!(
            "Desmet & Govers (1996): L = ((A_in + D^2)^(m+1) - A_in^(m+1)) / (x^m D^(m+2) {UNIT_LENGTH_M}^m) with A_in = flow accumulation x D^2 and x = |sin a| + |cos a| of the aspect; S McCool et al. (1987) ({}% split), m McCool et al. (1989) with beta x{} (rill ratio {}). The original paper was not available; the formula agrees across Oliveira et al. 2013, SAGA, InVEST ADR-0001 and AgriTechno 2024.",
            S_BREAK_PCT, flow.rill.factor(), flow.rill.label()
        ),
        "No Indonesian regulation sets LS from a DEM (P.32/2009 uses field or map slope length); Moore & Burch on DEMNAS with ArcGIS D8 is the practice of JPPDAS 2024 (BPDASHL) and BRIN 2022.".to_string(),
    ];
    if flow.mb_m < MB_M_RANGE[0]
        || flow.mb_m > MB_M_RANGE[1]
        || flow.mb_n < MB_N_RANGE[0]
        || flow.mb_n > MB_N_RANGE[1]
    {
        n.push(format!(
            "Moore & Burch exponents outside the range in the literature (m {}-{}, n {}-{}).",
            MB_M_RANGE[0], MB_M_RANGE[1], MB_N_RANGE[0], MB_N_RANGE[1]
        ));
    }
    n.push(match flow.max_length {
        Some(l) => format!(
            "Upstream flow capped at {l} m: A_s = min(flow accumulation x D, {l}) and A_in = min(flow accumulation x D^2, {l} x D). RUSLE2 allows at most {RUSLE2_MAX_LENGTH_M} m (1,000 ft)."
        ),
        None => format!(
            "Upstream flow not capped (no --max-slope-length): DEM slope lengths run on into channels and are often too long; RUSLE2 allows at most {RUSLE2_MAX_LENGTH_M} m (1,000 ft, p. 121)."
        ),
    });
    n.extend(surface_notes(flow, s, cell_ha));
    if let Some(ha) = s
        .flat_cells
        .map(|c| c as f64 * cell_ha)
        .filter(|h| *h > 0.0)
    {
        n.push(format!(
            "{ha:.4} ha of flat cells (no aspect) take x = 1 in Desmet & Govers; there S = {} and LS is small but not 0.",
            S_LOW[1]
        ));
    }
    n
}

/// What Fill did and whether the DEM is integer.
fn surface_notes(flow: &FlowLs, s: &Stats, cell_ha: f64) -> Vec<String> {
    let mut n = Vec::new();
    if !flow.fill {
        n.push("DEM not filled (--no-fill): flow stops in sinks, so flow accumulation ends at each sink, e.g. a lake in a closed basin.".into());
    } else if let Some(cells) = s.fill_raised_cells {
        if cells == 0 {
            n.push("Fill raised no cell of the computed area.".into());
        } else {
            let pct = if s.grid_cells > 0 {
                cells as f64 / s.grid_cells as f64 * 100.0
            } else {
                0.0
            };
            n.push(format!(
                "Fill raised {:.2} ha ({pct:.1}% of the grid cells computed) by up to {:.2} m before routing; slopes inside filled sinks become flat, where Moore & Burch gives LS = 0. For a closed basin such as a lake catchment, consider --no-fill.",
                cells as f64 * cell_ha,
                s.fill_max_rise_m.unwrap_or(0.0)
            ));
        }
    }
    if s.dem_integer == Some(true) {
        n.push("The DEM has integer elevations: neighbouring cells often share a value, which gives slope 0 there and so LS = 0 by Moore & Burch; a floating-point DEM avoids this. GeoKit does not alter the DEM.".into());
    }
    n
}

/// Markdown of the `ls_comparison` section.
pub fn render_markdown(out: &mut String, p: &Value) {
    let Some(rows) = p["ls_comparison"]["methods"].as_array() else {
        return;
    };
    out.push_str("\n## LS from the DEM\n\n| Method | Parameters | Used for A | Min | Mean | Max |\n|---|---|---|---|---|---|\n");
    let num = |v: &Value| {
        v.as_f64()
            .map(|x| x.to_string())
            .unwrap_or_else(|| "-".into())
    };
    for r in rows {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            r["method"].as_str().unwrap_or(""),
            r["parameters"].as_str().unwrap_or(""),
            if r["used_for_a"].as_bool() == Some(true) {
                "yes"
            } else {
                "no"
            },
            num(&r["min"]),
            num(&r["mean"]),
            num(&r["max"]),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} vs {b}");
    }

    /// Catalog golden case unit_plot_9pct_mccool_dan_moore.
    #[test]
    fn golden_unit_plot_9pct() {
        let sin = 0.09f64.atan().sin();
        let beta = (sin / UNIT_SIN) / (3.0 * sin.powf(0.8) + 0.56);
        close(beta, 1.00482, 1e-4);
        close(mccool_m(sin, 1.0), 0.50120, 1e-4);
        close(S_LOW[0] * sin + S_LOW[1], 0.99809, 1e-4);
        close(mccool_s(sin, 9.0), 1.00592, 1e-4);
        close(moore_burch(22.13, sin, 0.4, 1.3), 1.00055, 1e-4);
    }

    /// Catalog golden cases moore_burch_1986_demnas_8m and moore_wilson_1992_m06_n13.
    #[test]
    fn golden_moore_burch_demnas() {
        let a_s = 25.0 * 8.0;
        let sin = 15f64.to_radians().sin();
        close(moore_burch(a_s, sin, 0.4, 1.3), 9.578866, 1e-4);
        close(moore_burch(a_s, sin, 0.6, 1.3), 14.877290, 1e-4);
        assert_eq!(moore_burch(0.0, sin, 0.4, 1.3), 0.0);
    }

    /// Catalog golden case desmet_govers_1996_telescoping_1d: 10 cells of 10 m, x = 1, m = 0.5.
    #[test]
    fn golden_desmet_govers_telescoping() {
        let l: Vec<f64> = (0..10)
            .map(|k| desmet_govers_l(k as f64 * 100.0, 10.0, 1.0, 0.5))
            .collect();
        close(l[0], 0.67222, 1e-4);
        close(l[1], 1.22910, 1e-4);
        close(l[2], 1.59162, 1e-4);
        close(l.iter().sum::<f64>() / 10.0, 2.125736, 1e-4);
        close(2.125736, (100.0f64 / UNIT_LENGTH_M).powf(0.5), 1e-4);
    }

    /// Parity values shared with tests/python_runner_checks.py: 15 deg, D = 8 m, McCool m and S.
    #[test]
    fn desmet_govers_15deg_parity() {
        let sin = 15f64.to_radians().sin();
        let pct = 15f64.to_radians().tan() * 100.0;
        let m = mccool_m(sin, 1.0);
        let s = mccool_s(sin, pct);
        for (k, aspect, want) in [
            (0.0, 0.0, 1.992702),
            (0.0, 45.0, 1.592542),
            (1.0, 0.0, 4.247166),
            (4.0, 0.0, 8.676945),
            (4.0, 45.0, 6.934503),
        ] {
            let ls = desmet_govers_l(k * 64.0, 8.0, width_factor(aspect), m) * s;
            close(ls, want, 1e-5);
        }
        // --max-slope-length 100 on 25 cells of 8 m: A_s = min(200, 100).
        close(
            moore_burch(200f64.min(100.0), sin, 0.4, 1.3),
            7.259423,
            1e-5,
        );
    }

    #[test]
    fn width_factor_flat_and_diagonal() {
        assert_eq!(width_factor(-1.0), 1.0);
        close(width_factor(0.0), 1.0, 1e-12);
        close(width_factor(45.0), 2f64.sqrt(), 1e-12);
        close(width_factor(225.0), 2f64.sqrt(), 1e-12);
    }

    #[test]
    fn mccool_flat_gives_m0_and_s003() {
        assert_eq!(mccool_m(0.0, 1.0), 0.0);
        close(mccool_s(0.0, 0.0), 0.03, 1e-12);
        // m = 0: L = 1 whatever the upstream area.
        close(desmet_govers_l(5_000.0, 8.0, 1.0, 0.0), 1.0, 1e-9);
    }

    #[test]
    fn flow_args_refusals() {
        let args = |m, n, r, l| FlowArgs {
            ls_m: m,
            ls_n: n,
            rill: r,
            max_length: l,
            no_fill: false,
        };
        assert!(FlowLs::from_args(
            LsMethod::MooreBurch,
            args(None, None, Some(RillRatio::Low), None)
        )
        .is_err());
        assert!(
            FlowLs::from_args(LsMethod::DesmetGovers, args(Some(0.5), None, None, None)).is_err()
        );
        assert!(
            FlowLs::from_args(LsMethod::MooreBurch, args(None, None, None, Some(0.0))).is_err()
        );
        assert!(FlowLs::from_args(LsMethod::P32, args(None, None, None, None)).is_err());
        let f =
            FlowLs::from_args(LsMethod::DesmetGovers, args(None, None, None, Some(304.8))).unwrap();
        assert_eq!(
            (f.mb_m, f.mb_n, f.rill, f.max_length),
            (0.4, 1.3, RillRatio::Moderate, Some(304.8))
        );
    }

    #[test]
    fn section_puts_primary_first_and_fill_by_default() {
        let f = FlowLs::from_args(
            LsMethod::DesmetGovers,
            FlowArgs {
                ls_m: None,
                ls_n: None,
                rill: None,
                max_length: None,
                no_fill: false,
            },
        )
        .unwrap();
        let st: LsStats = [
            ("moore_burch".to_string(), [0.0, 2.0, 9.0]),
            ("desmet_govers".to_string(), [0.1, 1.5, 7.0]),
        ]
        .into_iter()
        .collect();
        let s = section(&f, Some(&st), Some(3));
        assert_eq!(s["methods"][0]["method"], "Desmet & Govers (1996)");
        assert_eq!(s["methods"][0]["used_for_a"], true);
        assert_eq!(s["methods"][1]["mean"], 2.0);
        assert!(f.fill);
        assert_eq!(f.runner_spec()["fill"], true);
    }
}
