//! `geokit hydro unit-hydrograph`: synthetic unit hydrograph of SNI 2415:2016 for 1 mm of
//! effective rain, its volume check, and optionally the flood hydrograph of a hyetograph.
//! The computing part is in `unit_hydrograph.rs`.

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::unit_hydrograph::{
    convolve, itb, itb_defaults, nakayasu, normalize, scs, snyder, ItbIn, Lag, Method, NakayasuIn,
    ScsShape, SnyderIn, Uh, TOL_ANALYTIC, TOL_RAW,
};
use super::water_balance_csv::{parse_num, split_row};

pub const METHOD_SOURCE: &str = "SNI 2415:2016 Tata cara perhitungan debit banjir rencana (BSN 2016): Pasal 5.4.2.3 SCS (Tabel 13) and Snyder-Alexeyev (Pers. 76-84, example A.3.1); Lampiran F B.1 ITB-1/ITB-2 (Pers. B1-B10, Tabel LB.1) and B.2 Nakayasu (Pers. B11-B20).";

pub const NOTES: [&str; 6] = [
    "The unit rain duration (tr of SCS, tR of Snyder, Tr of ITB) is the time step --dt-h, so a hyetograph with the same step can be convolved directly.",
    "Snyder: Pers. (80) prints Tp = t'p + 0.5 (tR - te); the worked example A.3.1 uses Tp = t'p + 0.5 tR, which is used here. A.3.1 prints a = 8.8373; the formula gives 0.837, which conserves the volume.",
    "Nakayasu: Tg = 0.4 + 0.058 L for L >= 15 km (Pers. B13); the second falling limb runs to Tp + 2.5 T0.3 (continuous at 0.09 Qp), not Tp + 1.5 T0.3 as printed in SNI.",
    "ITB-2 falling limb: q = exp(1 - t^(beta Cp)) (Pers. B8); A_HSS is integrated by trapezoids on the same grid, so the volume is 1 mm x A by construction.",
    "Volume check: tolerance 0.5% for shapes that conserve volume by construction (SCS triangular, ITB-1, ITB-2) and for --normalize-volume, 5% for the raw empirical formulas (SCS Tabel 13, Snyder, Nakayasu); beyond it the command fails.",
    "Kirpich Tc is not computed: give Tc for SCS with --tc-h.",
];

/// Flags of `hydro unit-hydrograph`.
#[derive(Debug, Args)]
pub struct UnitHydrographArgs {
    /// Method (SNI 2415:2016). Required: no default
    #[arg(long, value_enum)]
    method: Method,
    /// Catchment area in km2
    #[arg(long)]
    area_km2: f64,
    /// Time step in hours; also the unit rain duration of SCS, Snyder and ITB
    #[arg(long)]
    dt_h: f64,
    /// SCS: Tabel 13 curve (to 5 Tp) or triangle (Tb = 2.67 Tp). Required for scs
    #[arg(long, value_enum)]
    shape: Option<ScsShape>,
    /// SCS: time of concentration Tc in hours (tp = 0.6 Tc)
    #[arg(long)]
    tc_h: Option<f64>,
    /// Nakayasu, Snyder, ITB: main river length L in km
    #[arg(long)]
    river_km: Option<f64>,
    /// Snyder: river length from the catchment centroid to the outlet Lc in km
    #[arg(long)]
    lc_km: Option<f64>,
    /// Snyder, ITB: time coefficient Ct (Snyder C1; SNI standard value for ITB 1.0)
    #[arg(long)]
    ct: Option<f64>,
    /// Snyder, ITB: peak coefficient Cp (SNI standard value for ITB 1.0)
    #[arg(long)]
    cp: Option<f64>,
    /// Snyder: exponent n of tp = Ct (L Lc)^n (A.3.1 uses 0.30)
    #[arg(long)]
    snyder_n: Option<f64>,
    /// Nakayasu: runoff coefficient C of Pers. B11 (1 when the hyetograph already holds effective rain)
    #[arg(long)]
    runoff_c: Option<f64>,
    /// Nakayasu: alpha of T0.3 = alpha Tg (not in SNI; Soemarto 1987 lists 1.5, 2 and 3)
    #[arg(long)]
    t03_alpha: Option<f64>,
    /// ITB: lag formula, snyder (B1, B4) or nakayasu (B2, B5). Required for itb1 and itb2
    #[arg(long, value_enum)]
    lag: Option<Lag>,
    /// ITB: shape alpha (left out: Tabel LB.1 value for the lag)
    #[arg(long)]
    shape_alpha: Option<f64>,
    /// ITB-2: shape beta (left out: Tabel LB.1 value for the lag)
    #[arg(long)]
    shape_beta: Option<f64>,
    /// Nakayasu, Snyder, ITB: base time Tb as a multiple of Tp (SNI Pers. B6: 10 to 20)
    #[arg(long)]
    tb_ratio: Option<f64>,
    /// Scale the ordinates to exactly 1 mm x A (x C for Nakayasu); the raw peak stays in the report
    #[arg(long)]
    normalize_volume: bool,
    /// CSV of effective rain per time step in mm, in time order: adds the flood hydrograph
    #[arg(long)]
    hyetograph: Option<PathBuf>,
    /// Hyetograph column with effective rain in mm
    #[arg(long, default_value = "P_EFF_MM")]
    col_rain: String,
    /// Baseflow added to the flood hydrograph in m3/s
    #[arg(long, default_value_t = 0.0)]
    baseflow_m3s: f64,
    /// Report output: .csv, .md or .json file, or a folder (writes unit_hydrograph.csv/.md/.json)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

/// Flags each method needs, and the optional ones it may take.
fn flags_of(m: Method) -> (&'static [&'static str], &'static [&'static str]) {
    match m {
        Method::Scs => (&["shape", "tc-h"], &[]),
        Method::Nakayasu => (&["river-km", "runoff-c", "t03-alpha", "tb-ratio"], &[]),
        Method::Snyder => (
            &["river-km", "lc-km", "ct", "cp", "snyder-n", "tb-ratio"],
            &[],
        ),
        Method::Itb1 => (
            &["river-km", "ct", "cp", "lag", "tb-ratio"],
            &["shape-alpha"],
        ),
        Method::Itb2 => (
            &["river-km", "ct", "cp", "lag", "tb-ratio"],
            &["shape-alpha", "shape-beta"],
        ),
    }
}

fn given(a: &UnitHydrographArgs) -> Vec<(&'static str, bool, Option<f64>)> {
    vec![
        ("shape", a.shape.is_some(), None),
        ("tc-h", a.tc_h.is_some(), a.tc_h),
        ("river-km", a.river_km.is_some(), a.river_km),
        ("lc-km", a.lc_km.is_some(), a.lc_km),
        ("ct", a.ct.is_some(), a.ct),
        ("cp", a.cp.is_some(), a.cp),
        ("snyder-n", a.snyder_n.is_some(), a.snyder_n),
        ("runoff-c", a.runoff_c.is_some(), a.runoff_c),
        ("t03-alpha", a.t03_alpha.is_some(), a.t03_alpha),
        ("lag", a.lag.is_some(), None),
        ("shape-alpha", a.shape_alpha.is_some(), a.shape_alpha),
        ("shape-beta", a.shape_beta.is_some(), a.shape_beta),
        ("tb-ratio", a.tb_ratio.is_some(), a.tb_ratio),
    ]
}

pub fn check_args(a: &UnitHydrographArgs) -> Result<()> {
    for (name, v) in [("area-km2", a.area_km2), ("dt-h", a.dt_h)] {
        if !(v.is_finite() && v > 0.0) {
            bail!("--{name} must be above 0 (got {v}).");
        }
    }
    if !(a.baseflow_m3s.is_finite() && a.baseflow_m3s >= 0.0) {
        bail!("--baseflow-m3s must be 0 or more (got {}).", a.baseflow_m3s);
    }
    let (need, opt) = flags_of(a.method);
    let flags = given(a);
    let missing: Vec<String> = need
        .iter()
        .filter(|n| !flags.iter().any(|f| f.0 == **n && f.1))
        .map(|n| format!("--{n}"))
        .collect();
    if !missing.is_empty() {
        bail!(
            "Method {} needs {} (no defaults).",
            a.method.key(),
            missing.join(", ")
        );
    }
    for (name, is_set, v) in &flags {
        if *is_set && !need.contains(name) && !opt.contains(name) {
            bail!("--{name} is not used by method {}.", a.method.key());
        }
        if let Some(v) = v {
            if !(v.is_finite() && *v > 0.0) {
                bail!("--{name} must be above 0 (got {v}).");
            }
        }
    }
    if a.runoff_c.is_some_and(|c| c > 1.0) {
        bail!("--runoff-c must be at most 1.");
    }
    if a.tb_ratio.is_some_and(|r| r <= 1.0) {
        bail!("--tb-ratio must be above 1 (Tb is longer than Tp).");
    }
    if a.hyetograph.is_none() && a.baseflow_m3s != 0.0 {
        bail!("--baseflow-m3s needs --hyetograph.");
    }
    Ok(())
}

/// Builds the unit hydrograph from checked flags.
pub fn build_uh(a: &UnitHydrographArgs) -> Uh {
    let v = |o: Option<f64>| o.unwrap_or(f64::NAN);
    match a.method {
        Method::Scs => scs(
            a.area_km2,
            v(a.tc_h),
            a.dt_h,
            a.shape.unwrap_or(ScsShape::Table13),
        ),
        Method::Nakayasu => nakayasu(
            &NakayasuIn {
                area: a.area_km2,
                l: v(a.river_km),
                c: v(a.runoff_c),
                alpha: v(a.t03_alpha),
                tb_ratio: v(a.tb_ratio),
            },
            a.dt_h,
        ),
        Method::Snyder => snyder(
            &SnyderIn {
                area: a.area_km2,
                l: v(a.river_km),
                lc: v(a.lc_km),
                ct: v(a.ct),
                cp: v(a.cp),
                n: v(a.snyder_n),
                tb_ratio: v(a.tb_ratio),
            },
            a.dt_h,
        ),
        Method::Itb1 | Method::Itb2 => {
            let lag = a.lag.unwrap_or(Lag::Snyder);
            let (a1, a2, b) = itb_defaults(lag);
            let alpha_default = if a.method == Method::Itb1 { a1 } else { a2 };
            itb(
                a.method,
                &ItbIn {
                    area: a.area_km2,
                    l: v(a.river_km),
                    lag,
                    ct: v(a.ct),
                    cp: v(a.cp),
                    alpha: a.shape_alpha.unwrap_or(alpha_default),
                    beta: a.shape_beta.unwrap_or(b),
                    tb_ratio: v(a.tb_ratio),
                },
                a.dt_h,
            )
        }
    }
}

/// Effective rain per step from the hyetograph CSV.
pub fn parse_hyetograph(text: &str, col: &str) -> Result<Vec<f64>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The hyetograph CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let header: Vec<String> = split_row(header_line, delim)
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let c = header
        .iter()
        .position(|h| h.eq_ignore_ascii_case(col))
        .with_context(|| {
            format!(
                "The hyetograph CSV has no column '{col}' (columns: {}).",
                header.join(", ")
            )
        })?;
    let mut rain = Vec::new();
    for (i, line) in lines {
        let cells = split_row(line, delim);
        let raw = cells.get(c).map(|s| s.trim()).unwrap_or("");
        let p = parse_num(raw, delim == ';', i + 1, col)?;
        if !(p.is_finite() && p >= 0.0) {
            bail!(
                "CSV line {}: effective rain must be 0 mm or more (got {p}).",
                i + 1
            );
        }
        rain.push(p);
    }
    if rain.is_empty() {
        bail!("The hyetograph CSV has no rows.");
    }
    Ok(rain)
}

fn series(q: &[f64], dt: f64) -> Vec<Value> {
    q.iter()
        .enumerate()
        .map(|(k, v)| json!([k as f64 * dt, v]))
        .collect()
}

/// Volume check (fails beyond tolerance) and optional normalization.
fn volume_check(uh: &mut Uh, normalize_volume: bool) -> Result<Value> {
    let raw_m3 = uh.volume_m3();
    let raw_error = uh.volume_error();
    let factor = normalize_volume.then(|| normalize(uh));
    let tol = if uh.analytic || normalize_volume {
        TOL_ANALYTIC
    } else {
        TOL_RAW
    };
    let error = uh.volume_error();
    if error.abs() > tol {
        bail!(
            "Unit hydrograph volume is {:+.3}% off 1 mm x A ({:.0} m3 of {:.0} m3); the tolerance is {}%. Use a smaller --dt-h or a larger --tb-ratio, or --normalize-volume.",
            100.0 * error,
            uh.volume_m3(),
            uh.target_m3,
            100.0 * tol
        );
    }
    Ok(json!({
        "target_m3": uh.target_m3, "raw_m3": raw_m3, "raw_error": raw_error,
        "error": error, "tolerance": tol, "normalized": normalize_volume,
        "factor": factor, "pass": true,
    }))
}

fn warnings(a: &UnitHydrographArgs, uh: &Uh) -> Vec<String> {
    let mut w = Vec::new();
    if a.method == Method::Nakayasu {
        w.push(
            "SNI 2415:2016 notes that Nakayasu tends to over-design without local calibration."
                .into(),
        );
    }
    if matches!(a.method, Method::Itb1 | Method::Itb2) {
        w.push("SNI 2415:2016 notes that ITB-1 and ITB-2 still need local calibration.".into());
    }
    let tp = uh
        .params
        .iter()
        .find(|p| p.0 == "Tp_h")
        .map_or(f64::NAN, |p| p.1);
    if a.dt_h > tp / 3.0 {
        w.push(format!(
            "--dt-h {} is coarse against Tp {tp:.3} h; the peak may be cut.",
            a.dt_h
        ));
    }
    w
}

/// Full report; fails when the volume check fails.
pub fn build_payload(a: &UnitHydrographArgs, rain: Option<&[f64]>) -> Result<Value> {
    let mut uh = build_uh(a);
    let volume = volume_check(&mut uh, a.normalize_volume)?;
    let params: serde_json::Map<String, Value> = uh
        .params
        .iter()
        .filter(|p| p.1.is_finite())
        .map(|p| (p.0.to_string(), json!(p.1)))
        .collect();
    let peak = uh.q.iter().cloned().fold(f64::NAN, f64::max);
    let flood = rain.map(|r| {
        let q = convolve(&uh.q, r, a.baseflow_m3s);
        let qmax = q.iter().cloned().fold(f64::NAN, f64::max);
        let k = q.iter().position(|v| *v == qmax).unwrap_or(0);
        json!({
            "rain_mm": r.iter().sum::<f64>(), "baseflow_m3s": a.baseflow_m3s,
            "peak_m3s": qmax, "peak_t_h": k as f64 * a.dt_h, "q": series(&q, a.dt_h),
        })
    });
    Ok(json!({
        "tool": "geokit hydro unit-hydrograph",
        "version": env!("CARGO_PKG_VERSION"),
        "method_source": METHOD_SOURCE,
        "method": a.method.key(),
        "area_km2": a.area_km2,
        "dt_h": a.dt_h,
        "parameters": params,
        "qp_raw_m3s_per_mm": uh.qp,
        "peak_m3s_per_mm": peak,
        "volume": volume,
        "unit_hydrograph": series(&uh.q, a.dt_h),
        "flood_hydrograph": flood,
        "warnings": warnings(a, &uh),
        "notes": NOTES,
    }))
}

#[path = "unit_hydrograph_report.rs"]
mod report;

pub fn run(a: UnitHydrographArgs) -> Result<()> {
    check_args(&a)?;
    let rain = match &a.hyetograph {
        Some(h) => {
            crate::gis::validate_within_workspace_root(h)?;
            if !h.is_file() {
                bail!("Hyetograph CSV does not exist: {}", h.display());
            }
            Some(parse_hyetograph(
                &crate::gis::read_text_no_bom(h)?,
                &a.col_rain,
            )?)
        }
        None => None,
    };
    let mut p = build_payload(&a, rain.as_deref())?;
    if let Some(out) = &a.out {
        let inputs: Vec<&Path> = a.hyetograph.iter().map(PathBuf::as_path).collect();
        let files = report::write_outputs(out, &inputs, &p)?;
        p["files"] = json!(files
            .iter()
            .map(|f| f.display().to_string())
            .collect::<Vec<_>>());
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&p)?);
    } else {
        report::print(&p);
    }
    Ok(())
}

#[cfg(test)]
#[path = "unit_hydrograph_cli_tests.rs"]
mod tests;

/// Paths written for an --out value.
fn output_files(out: &Path) -> Vec<PathBuf> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("csv" | "md" | "json") => vec![out.to_path_buf()],
        _ => ["csv", "md", "json"]
            .iter()
            .map(|e| out.join(format!("unit_hydrograph.{e}")))
            .collect(),
    }
}

fn write_file(f: &Path, text: &str) -> Result<()> {
    if let Some(parent) = f.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    fs::write(f, text).with_context(|| format!("Cannot write {}", f.display()))
}
