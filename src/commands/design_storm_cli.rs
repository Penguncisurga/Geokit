//! `geokit hydro design-storm`: design rainfall from annual maximum daily rainfall by
//! SNI 2415:2016 (all six distributions fitted and tested, the user picks one) and Mononobe
//! intensities. The computing part is in `design_storm.rs`.

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::design_storm::{
    chi2_ppf, chi_square, fit, ks_critical, ks_statistic, moments, mononobe, outlier_bounds, Dist,
    Moments, ALPHAS, CHI_CLASSES, DISTS,
};
use super::water_balance_csv::{parse_num, split_row};

/// Fewer years than this are refused.
pub const MIN_YEARS: usize = 10;
/// Fewer years than this are computed with a warning (SNI 2415:2016 Pasal 5.1.1: at least 20).
pub const WARN_YEARS: usize = 20;

pub const METHOD_SOURCE: &str = "SNI 2415:2016 Tata cara perhitungan debit banjir rencana (BSN 2016): Pasal 5.1 frequency analysis (Pers. 1-21, Chi-Square and Kolmogorov-Smirnov, Tabel 1), Lampiran B.1 outlier test (K_n), Lampiran E Mononobe intensity (Pers. A1).";

pub const NOTES: [&str; 6] = [
    "Standard normal and gamma quantiles are computed exactly instead of read from Tabel 3 and 4; the tables carry misprints (e.g. Tabel 3 b = 3, P = 0.7 prints 2.6156 for 3.6156).",
    "Log-Normal 3P uses the cube roots of Pers. (13) and C = sigma / sqrt(phi (phi - 1)), K = sqrt(ln phi); the worked example B.3.3 takes a square root (phi 1.119 instead of 1.0526).",
    "Gumbel uses K = 0.7797 Y - 0.45 of Lampiran B.3.6 with Y = -ln(-ln(1 - 1/T)).",
    "Chi-Square uses 5 classes of equal probability under the fitted distribution, df = 5 - p - 1 (p = 2 or 3 parameters).",
    "Kolmogorov-Smirnov uses the Weibull plotting position m / (n + 1); critical values are interpolated linearly in Tabel 1 (1.07, 1.22, 1.36, 1.63 / sqrt(n) above n = 50).",
    "The outlier test (Lampiran B.1, ln of the data, K_n interpolated linearly) only reports; no value is removed.",
];

/// Flags of `hydro design-storm`.
#[derive(Debug, Args)]
pub struct DesignStormArgs {
    /// CSV of annual maximum daily rainfall (',' or ';' separated; UTF-8 BOM ok): one row per year
    data: PathBuf,
    /// Distribution for the design rainfall; all six are fitted and tested, this one is used. Required: no default
    #[arg(long, value_enum)]
    dist: Dist,
    /// Significance level of the goodness-of-fit tests: 0.20, 0.10, 0.05 or 0.01 (Tabel 1). Required
    #[arg(long)]
    alpha: f64,
    /// Return periods in years, e.g. 2,5,10,25,50,100. Required
    #[arg(long, value_delimiter = ',', required = true)]
    return_periods: Vec<f64>,
    /// Durations in hours for Mononobe intensities, e.g. 0.25,0.5,1,2,3,6,12,24 (left out: no IDF table)
    #[arg(long, value_delimiter = ',')]
    durations_h: Vec<f64>,
    /// Column with the year
    #[arg(long, default_value = "YEAR")]
    col_year: String,
    /// Column with the annual maximum daily rainfall in mm
    #[arg(long, default_value = "RMAX_MM")]
    col_value: String,
    /// Report output: .csv, .md or .json file, or a folder (writes design_storm.csv/.md/.json)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

/// Parses the CSV into (year, value) rows.
pub fn parse_series(text: &str, col_year: &str, col_value: &str) -> Result<Vec<(i64, f64)>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The rainfall CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let header: Vec<String> = split_row(header_line, delim)
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let col = |name: &str| {
        header
            .iter()
            .position(|h| h.eq_ignore_ascii_case(name))
            .with_context(|| {
                format!(
                    "The rainfall CSV has no column '{name}' (columns: {}).",
                    header.join(", ")
                )
            })
    };
    let (cy, cv) = (col(col_year)?, col(col_value)?);
    let mut rows: Vec<(i64, f64)> = Vec::new();
    for (i, line) in lines {
        let cells = split_row(line, delim);
        let cell = |c: usize| cells.get(c).map(|s| s.trim()).unwrap_or("");
        let year: i64 = cell(cy)
            .parse()
            .with_context(|| format!("CSV line {}: '{}' is not a year.", i + 1, cell(cy)))?;
        let v = parse_num(cell(cv), delim == ';', i + 1, col_value)?;
        if !(v.is_finite() && v > 0.0) {
            bail!("CSV line {}: rainfall must be above 0 mm (got {v}).", i + 1);
        }
        if rows.iter().any(|(y, _)| *y == year) {
            bail!("CSV line {}: year {year} is listed twice.", i + 1);
        }
        rows.push((year, v));
    }
    Ok(rows)
}

fn check_args(a: &DesignStormArgs, n: usize) -> Result<()> {
    if !ALPHAS.iter().any(|v| (v - a.alpha).abs() < 1e-12) {
        bail!(
            "--alpha must be 0.20, 0.10, 0.05 or 0.01 (Tabel 1); got {}.",
            a.alpha
        );
    }
    if let Some(t) = a
        .return_periods
        .iter()
        .find(|t| !(t.is_finite() && **t > 1.0))
    {
        bail!("Return periods must be above 1 year (got {t}).");
    }
    if let Some(d) = a.durations_h.iter().find(|d| !(d.is_finite() && **d > 0.0)) {
        bail!("Durations must be above 0 hours (got {d}).");
    }
    if n < MIN_YEARS {
        bail!("The series has {n} years; at least {MIN_YEARS} are needed (SNI 2415:2016 asks for 20).");
    }
    Ok(())
}

fn moments_json(m: &Moments) -> Value {
    json!({ "mean": m.mean, "sd": m.sd, "cv": m.sd / m.mean, "cs": m.skew, "ck": m.kurtosis })
}

/// Fit, tests and quantiles of one distribution.
fn dist_entry(d: Dist, x: &[f64], alpha: f64, periods: &[f64]) -> Value {
    let f = match fit(d, x) {
        Ok(f) => f,
        Err(e) => return json!({ "dist": d.key(), "fitted": false, "reason": e }),
    };
    let df = CHI_CLASSES - d.n_params() - 1;
    let chi = chi_square(&f, x);
    let chi_crit = chi2_ppf(df as f64, 1.0 - alpha);
    let ks = ks_statistic(&f, x);
    let ks_crit = ks_critical(x.len(), alpha);
    let quantiles: Vec<Value> = periods
        .iter()
        .map(|t| json!({ "t_years": t, "r24_mm": f.quantile(1.0 - 1.0 / t) }))
        .collect();
    json!({
        "dist": d.key(), "fitted": true, "parameters": d.n_params(),
        "chi_square": { "value": chi, "df": df, "critical": chi_crit, "pass": chi < chi_crit },
        "ks": { "d_max": ks, "critical": ks_crit, "pass": ks_crit.map(|c| ks < c) },
        "quantiles": quantiles,
    })
}

fn outlier_json(rows: &[(i64, f64)]) -> Value {
    let x: Vec<f64> = rows.iter().map(|r| r.1).collect();
    match outlier_bounds(&x) {
        None => {
            json!({ "tested": false, "reason": "n is outside the K_n table of Lampiran B.1 (10-140)" })
        }
        Some((kn, low, high)) => {
            let flag = |pred: &dyn Fn(f64) -> bool| -> Vec<Value> {
                rows.iter()
                    .filter(|r| pred(r.1))
                    .map(|r| json!({ "year": r.0, "value": r.1 }))
                    .collect()
            };
            json!({ "tested": true, "kn": kn, "low_mm": low, "high_mm": high,
                "low_outliers": flag(&|v| v < low), "high_outliers": flag(&|v| v > high) })
        }
    }
}

fn idf_json(r24: &[Value], durations: &[f64]) -> Vec<Value> {
    r24.iter()
        .map(|q| {
            let r = q["r24_mm"].as_f64().unwrap_or(f64::NAN);
            let rows: Vec<Value> = durations
                .iter()
                .map(|t| json!({ "duration_h": t, "intensity_mm_h": mononobe(r, *t) }))
                .collect();
            json!({ "t_years": q["t_years"], "r24_mm": r, "intensities": rows })
        })
        .collect()
}

fn warnings(n: usize, chosen: &Value) -> Vec<String> {
    let mut w = Vec::new();
    if n < WARN_YEARS {
        w.push(format!(
            "The series has {n} years; SNI 2415:2016 Pasal 5.1.1 asks for at least {WARN_YEARS}."
        ));
    }
    if chosen["chi_square"]["pass"] == false || chosen["ks"]["pass"] == false {
        w.push(format!(
            "The chosen distribution '{}' does not pass every goodness-of-fit test at this alpha.",
            chosen["dist"].as_str().unwrap_or("")
        ));
    }
    w
}

/// Full report.
pub fn build_payload(a: &DesignStormArgs, rows: &[(i64, f64)]) -> Result<Value> {
    let x: Vec<f64> = rows.iter().map(|r| r.1).collect();
    let logs: Vec<f64> = x.iter().map(|v| v.log10()).collect();
    let dists: Vec<Value> = DISTS
        .iter()
        .map(|d| dist_entry(*d, &x, a.alpha, &a.return_periods))
        .collect();
    let chosen = dists
        .iter()
        .find(|e| e["dist"] == a.dist.key())
        .cloned()
        .unwrap_or(Value::Null);
    if chosen["fitted"] != true {
        bail!(
            "Distribution '{}' cannot be fitted to this series: {}",
            a.dist.key(),
            chosen["reason"].as_str().unwrap_or("")
        );
    }
    let empty = Vec::new();
    let quantiles = chosen["quantiles"].as_array().unwrap_or(&empty);
    Ok(json!({
        "tool": "geokit hydro design-storm",
        "version": env!("CARGO_PKG_VERSION"),
        "method_source": METHOD_SOURCE,
        "n_years": x.len(),
        "years": [rows.iter().map(|r| r.0).min(), rows.iter().map(|r| r.0).max()],
        "alpha": a.alpha,
        "statistics": { "data": moments_json(&moments(&x)), "log10": moments_json(&moments(&logs)) },
        "outliers": outlier_json(rows),
        "distributions": dists,
        "chosen": a.dist.key(),
        "design_rainfall": quantiles,
        "idf_mononobe": idf_json(quantiles, &a.durations_h),
        "warnings": warnings(x.len(), &chosen),
        "notes": NOTES,
    }))
}

#[path = "design_storm_report.rs"]
mod report;

pub fn run(a: DesignStormArgs) -> Result<()> {
    crate::gis::validate_within_workspace_root(&a.data)?;
    if !a.data.is_file() {
        bail!("Rainfall CSV does not exist: {}", a.data.display());
    }
    let text = crate::gis::read_text_no_bom(&a.data)?;
    let rows = parse_series(&text, &a.col_year, &a.col_value)?;
    check_args(&a, rows.len())?;
    let mut p = build_payload(&a, &rows)?;
    if let Some(out) = &a.out {
        let files = report::write_outputs(out, &[a.data.as_path()], &p)?;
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
#[path = "design_storm_cli_tests.rs"]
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
            .map(|e| out.join(format!("design_storm.{e}")))
            .collect(),
    }
}

fn write_file(f: &Path, text: &str) -> Result<()> {
    if let Some(parent) = f.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    fs::write(f, text).with_context(|| format!("Cannot write {}", f.display()))
}
