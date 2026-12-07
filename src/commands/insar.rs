//! InSAR post-processing on ArcGIS Pro: line-of-sight to vertical conversion and validation of a
//! velocity or displacement raster against reference points (GNSS, levelling, published values).

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use super::rainfall_report::csv_field;
use crate::config::GeokitConfig;
use crate::engine::{abs_string, resolve_backend, run_arcpy_job, EngineBackend, ResolvedBackend};

#[derive(Debug, Subcommand)]
pub enum InsarCommand {
    /// LOS raster to vertical (positive up): sign x scale x LOS / cos(incidence); assumes vertical-only motion
    LosToVertical(LosArgs),
    /// Compare a raster with reference points: window median per point, bias, MAE, RMSE, r
    ValidatePoints(ValidateArgs),
}

/// Which LOS direction the input counts as positive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum LosPositive {
    /// Positive = motion toward the satellite (MintPy, HyP3 los_disp)
    Toward,
    /// Positive = motion away from the satellite (range increase)
    Away,
}

#[derive(Debug, Args)]
pub struct LosArgs {
    /// LOS displacement or velocity raster
    pub input: PathBuf,
    /// Sign convention of the input (required: products differ)
    #[arg(long, value_enum)]
    pub los_positive: LosPositive,
    /// Incidence angle raster in degrees from vertical, on or overlapping the LOS grid
    #[arg(long, group = "inc")]
    pub incidence: Option<PathBuf>,
    /// One incidence angle in degrees for the whole scene
    #[arg(long, group = "inc")]
    pub incidence_deg: Option<f64>,
    /// HyP3 lv_theta raster (look-vector elevation in radians from horizontal; incidence = 90 deg - lv_theta)
    #[arg(long, group = "inc")]
    pub lv_theta: Option<PathBuf>,
    /// Multiply the result, e.g. 1000 for metres to millimetres
    #[arg(long, default_value_t = 1.0)]
    pub scale: f64,
    /// Output GeoTIFF (.tif)
    #[arg(short, long)]
    pub out: PathBuf,
    /// Print the result as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Raster to check (e.g. vertical velocity in mm/year)
    pub input: PathBuf,
    /// Reference points (.shp or feature class)
    #[arg(long)]
    pub points: PathBuf,
    /// Numeric field with the reference value, in the raster's unit and sign convention
    #[arg(long)]
    pub ref_field: String,
    /// Optional field naming each point in the output
    #[arg(long)]
    pub id_field: Option<String>,
    /// Window size in cells (odd); the raster value is the median of its valid cells
    #[arg(long, default_value_t = 3)]
    pub window: u32,
    /// Output CSV, one row per point
    #[arg(short, long)]
    pub out: PathBuf,
    /// Print the result as JSON
    #[arg(long)]
    pub json: bool,
}

pub fn run(
    cmd: InsarCommand,
    propy: Option<&Path>,
    cfg: &GeokitConfig,
    backend: EngineBackend,
) -> Result<()> {
    let resolved = resolve_backend(backend, propy, cfg.arcgis.arcmap_python.as_deref());
    if resolved != ResolvedBackend::Arcgis {
        bail!("`geokit insar` runs on ArcGIS Pro; ArcMap 10.x and GDAL are not supported.");
    }
    match cmd {
        InsarCommand::LosToVertical(a) => run_los(a, propy),
        InsarCommand::ValidatePoints(a) => run_validate(a, propy),
    }
}

fn has_ext(p: &Path, exts: &[&str]) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| exts.contains(&e.to_ascii_lowercase().as_str()))
}

fn check_inputs(inputs: &[&Path], out: &Path) -> Result<()> {
    for p in inputs {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.exists() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    crate::gis::check_safe_output_path(out, inputs, crate::engine::overwrite_enabled())
}

/// The incidence spec sent to the runner, with its input path if any.
fn incidence_spec(a: &LosArgs) -> Result<(Value, Option<&Path>)> {
    match (&a.incidence, a.incidence_deg, &a.lv_theta) {
        (Some(p), None, None) => Ok((json!({ "raster": abs_string(p) }), Some(p))),
        (None, Some(d), None) => {
            if !(d.is_finite() && d > 0.0 && d < 90.0) {
                bail!("--incidence-deg must be between 0 and 90 degrees (got {d}).");
            }
            Ok((json!({ "deg": d }), None))
        }
        (None, None, Some(p)) => Ok((json!({ "lv_theta": abs_string(p) }), Some(p))),
        _ => bail!("Give exactly one of --incidence, --incidence-deg or --lv-theta."),
    }
}

#[derive(Debug, Deserialize)]
struct LosStats {
    cells: u64,
    cell_w: f64,
    cell_h: f64,
    incidence_min_deg: f64,
    incidence_max_deg: f64,
    min: Option<f64>,
    mean: Option<f64>,
    max: Option<f64>,
}

fn sign(p: LosPositive) -> f64 {
    match p {
        LosPositive::Toward => 1.0,
        LosPositive::Away => -1.0,
    }
}

fn run_los(a: LosArgs, propy: Option<&Path>) -> Result<()> {
    if !has_ext(&a.out, &["tif", "tiff"]) {
        bail!("--out must be a GeoTIFF (.tif).");
    }
    if !(a.scale.is_finite() && a.scale != 0.0) {
        bail!("--scale must be a non-zero number (got {}).", a.scale);
    }
    let (inc, inc_path) = incidence_spec(&a)?;
    let mut inputs: Vec<&Path> = vec![&a.input];
    inputs.extend(inc_path);
    check_inputs(&inputs, &a.out)?;
    let work = tempfile::Builder::new()
        .prefix("geokit_insar_")
        .tempdir()
        .context("Failed to create a work folder")?;
    let result_json = work.path().join("stats.json");
    if a.json {
        crate::engine::set_quiet(true);
    }
    run_arcpy_job(
        propy,
        &json!({
            "action": "insar_los_to_vertical",
            "input": abs_string(&a.input),
            "incidence": inc,
            "sign": sign(a.los_positive),
            "scale": a.scale,
            "out": abs_string(&a.out),
            "work_dir": work.path().display().to_string(),
            "result_json": result_json.display().to_string(),
        }),
    )?;
    let text = std::fs::read_to_string(&result_json)
        .context("ArcGIS Pro did not write the conversion statistics")?;
    let s: LosStats = serde_json::from_str(&text).context("Invalid statistics from the runner")?;
    let out = los_summary(&a, &s);
    if a.json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "los-to-vertical: {} cells of {} x {} -> {}\n  incidence {:.2}-{:.2} deg | min {} | mean {} | max {}",
            s.cells,
            s.cell_w,
            s.cell_h,
            a.out.display(),
            s.incidence_min_deg,
            s.incidence_max_deg,
            fmt(s.min),
            fmt(s.mean),
            fmt(s.max),
        );
    }
    Ok(())
}

fn los_summary(a: &LosArgs, s: &LosStats) -> Value {
    let positive = match a.los_positive {
        LosPositive::Toward => "toward",
        LosPositive::Away => "away",
    };
    json!({
        "tool": "geokit insar los-to-vertical",
        "version": env!("CARGO_PKG_VERSION"),
        "input": a.input.display().to_string(),
        "out": a.out.display().to_string(),
        "los_positive": positive,
        "scale": a.scale,
        "cells_with_value": s.cells,
        "incidence_deg": [s.incidence_min_deg, s.incidence_max_deg],
        "min": s.min,
        "mean": s.mean,
        "max": s.max,
        "note": format!(
            "d_vertical = {} x {} x d_LOS / cos(incidence), positive up, on the LOS grid. Assumes the ground moves vertically only; horizontal motion along the look direction is mapped into the vertical.",
            sign(a.los_positive),
            a.scale
        ),
    })
}

#[derive(Debug, Deserialize)]
struct PointRow {
    id: String,
    x: f64,
    y: f64,
    reference: Option<f64>,
    raster: Option<f64>,
    valid_cells: u32,
}

#[derive(Debug, Deserialize)]
struct Sampled {
    crs_label: String,
    window_cells: u32,
    rows: Vec<PointRow>,
}

/// Agreement of raster against reference over the points that have both (difference = raster - reference).
#[derive(Debug, PartialEq)]
struct Metrics {
    n: usize,
    bias: f64,
    mae: f64,
    rmse: f64,
    r: Option<f64>,
}

fn metrics(pairs: &[(f64, f64)]) -> Option<Metrics> {
    let n = pairs.len();
    if n == 0 {
        return None;
    }
    let nf = n as f64;
    let diffs: Vec<f64> = pairs.iter().map(|(r, f)| r - f).collect();
    let bias = diffs.iter().sum::<f64>() / nf;
    let mae = diffs.iter().map(|d| d.abs()).sum::<f64>() / nf;
    let rmse = (diffs.iter().map(|d| d * d).sum::<f64>() / nf).sqrt();
    Some(Metrics {
        n,
        bias,
        mae,
        rmse,
        r: pearson(pairs),
    })
}

/// Pearson r; None below 3 points or when either side is constant.
fn pearson(pairs: &[(f64, f64)]) -> Option<f64> {
    const MIN_POINTS: usize = 3;
    if pairs.len() < MIN_POINTS {
        return None;
    }
    let nf = pairs.len() as f64;
    let (mx, my) = (
        pairs.iter().map(|p| p.0).sum::<f64>() / nf,
        pairs.iter().map(|p| p.1).sum::<f64>() / nf,
    );
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (x, y) in pairs {
        sxy += (x - mx) * (y - my);
        sxx += (x - mx).powi(2);
        syy += (y - my).powi(2);
    }
    (sxx > 0.0 && syy > 0.0).then(|| sxy / (sxx * syy).sqrt())
}

fn run_validate(a: ValidateArgs, propy: Option<&Path>) -> Result<()> {
    if a.window.is_multiple_of(2) {
        bail!(
            "--window must be an odd number of cells (got {}).",
            a.window
        );
    }
    if a.ref_field.trim().is_empty() {
        bail!("--ref-field must name a numeric field.");
    }
    if !has_ext(&a.out, &["csv"]) {
        bail!("--out must be a .csv file.");
    }
    check_inputs(&[&a.input, &a.points], &a.out)?;
    let work = tempfile::Builder::new()
        .prefix("geokit_insar_")
        .tempdir()
        .context("Failed to create a work folder")?;
    let result_json = work.path().join("points.json");
    if a.json {
        crate::engine::set_quiet(true);
    }
    run_arcpy_job(
        propy,
        &json!({
            "action": "insar_validate_points",
            "input": abs_string(&a.input),
            "points": abs_string(&a.points),
            "ref_field": a.ref_field,
            "id_field": a.id_field,
            "window": a.window,
            "result_json": result_json.display().to_string(),
        }),
    )?;
    let text = std::fs::read_to_string(&result_json)
        .context("ArcGIS Pro did not write the sampled points")?;
    let s: Sampled = serde_json::from_str(&text).context("Invalid points from the runner")?;
    write_csv(&a.out, &s)?;
    let pairs: Vec<(f64, f64)> = s
        .rows
        .iter()
        .filter_map(|r| Some((r.raster?, r.reference?)))
        .collect();
    let m = metrics(&pairs);
    let out = validate_summary(&a, &s, m.as_ref());
    if a.json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "validate-points: {} of {} points compared -> {}",
            pairs.len(),
            s.rows.len(),
            a.out.display()
        );
        if let Some(m) = &m {
            println!(
                "  bias {} | MAE {} | RMSE {} | r {}",
                fmt(Some(m.bias)),
                fmt(Some(m.mae)),
                fmt(Some(m.rmse)),
                fmt(m.r)
            );
        }
    }
    Ok(())
}

fn write_csv(out: &Path, s: &Sampled) -> Result<()> {
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let cell = |v: Option<f64>| v.map(|x| x.to_string()).unwrap_or_default();
    let mut text = String::from(
        "id,x,y,reference,raster_median,valid_cells,window_cells,difference
",
    );
    for r in &s.rows {
        let diff = r.raster.zip(r.reference).map(|(f, g)| f - g);
        text.push_str(&format!(
            "{},{},{},{},{},{},{},{}
",
            csv_field(&r.id),
            r.x,
            r.y,
            cell(r.reference),
            cell(r.raster),
            r.valid_cells,
            s.window_cells,
            cell(diff),
        ));
    }
    std::fs::write(out, text).with_context(|| format!("Cannot write {}", out.display()))?;
    Ok(())
}

fn validate_summary(a: &ValidateArgs, s: &Sampled, m: Option<&Metrics>) -> Value {
    let missing: Vec<&str> = s
        .rows
        .iter()
        .filter(|r| r.raster.is_none() || r.reference.is_none())
        .map(|r| r.id.as_str())
        .collect();
    json!({
        "tool": "geokit insar validate-points",
        "version": env!("CARGO_PKG_VERSION"),
        "input": a.input.display().to_string(),
        "points": a.points.display().to_string(),
        "ref_field": a.ref_field,
        "out": a.out.display().to_string(),
        "crs": s.crs_label,
        "window": format!("{0} x {0} cells", a.window),
        "points_total": s.rows.len(),
        "points_compared": m.map_or(0, |m| m.n),
        "points_without_value": missing,
        "bias": m.map(|m| m.bias),
        "mae": m.map(|m| m.mae),
        "rmse": m.map(|m| m.rmse),
        "pearson_r": m.and_then(|m| m.r),
        "note": "difference = raster median - reference; the raster value is the median of the valid cells in the window around each point (NoData cells skipped). Reference values must use the raster's unit, sign convention, period and reference frame.",
    })
}

fn fmt(v: Option<f64>) -> String {
    // + 0.0 turns -0 into 0
    v.map(|x| format!("{}", (x * 10_000.0).round() / 10_000.0 + 0.0))
        .unwrap_or_else(|| "-".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn los(deg: Option<f64>, inc: Option<&str>) -> LosArgs {
        LosArgs {
            input: "los.tif".into(),
            los_positive: LosPositive::Toward,
            incidence: inc.map(PathBuf::from),
            incidence_deg: deg,
            lv_theta: None,
            scale: 1000.0,
            out: "vert.tif".into(),
            json: true,
        }
    }

    #[test]
    fn incidence_needs_exactly_one_valid_source() {
        assert!(incidence_spec(&los(None, None)).is_err());
        assert!(incidence_spec(&los(Some(38.0), Some("inc.tif"))).is_err());
        assert!(incidence_spec(&los(Some(90.0), None)).is_err());
        assert!(incidence_spec(&los(Some(0.0), None)).is_err());
        let a = los(Some(38.5), None);
        let (spec, path) = incidence_spec(&a).unwrap();
        assert_eq!(spec["deg"], 38.5);
        assert!(path.is_none());
    }

    #[test]
    fn refusals_before_arcgis() {
        let mut a = los(Some(38.0), None);
        a.out = "vert.img".into();
        assert!(run_los(a, None)
            .unwrap_err()
            .to_string()
            .contains("GeoTIFF"));
        let mut a = los(Some(38.0), None);
        a.scale = 0.0;
        assert!(run_los(a, None).unwrap_err().to_string().contains("scale"));
        let v = ValidateArgs {
            input: "v.tif".into(),
            points: "gnss.shp".into(),
            ref_field: "V_UP".into(),
            id_field: None,
            window: 4,
            out: "val.csv".into(),
            json: true,
        };
        assert!(run_validate(v, None)
            .unwrap_err()
            .to_string()
            .contains("odd"));
    }

    #[test]
    fn metrics_of_raster_minus_reference() {
        let pairs = [(-10.0, -12.0), (-20.0, -19.0), (-30.0, -33.0), (0.0, 0.0)];
        let m = metrics(&pairs).unwrap();
        assert_eq!(m.n, 4);
        assert!((m.bias - 1.0).abs() < 1e-12); // (2 - 1 + 3 + 0) / 4
        assert!((m.mae - 1.5).abs() < 1e-12);
        assert!((m.rmse - (14.0f64 / 4.0).sqrt()).abs() < 1e-12);
        assert!(m.r.unwrap() > 0.99);
        assert!(metrics(&[]).is_none());
        assert!(pearson(&[(1.0, 2.0), (2.0, 3.0)]).is_none());
        assert!(pearson(&[(1.0, 2.0), (1.0, 3.0), (1.0, 4.0)]).is_none());
    }

    #[test]
    fn csv_lists_every_point_with_its_difference() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("val.csv");
        let s = Sampled {
            crs_label: "WGS 84 / UTM zone 49S".into(),
            window_cells: 9,
            rows: vec![
                PointRow {
                    id: "CSEM".into(),
                    x: 1.0,
                    y: 2.0,
                    reference: Some(-0.8),
                    raster: Some(0.2),
                    valid_cells: 9,
                },
                PointRow {
                    id: "OUT".into(),
                    x: 3.0,
                    y: 4.0,
                    reference: Some(-5.0),
                    raster: None,
                    valid_cells: 0,
                },
            ],
        };
        write_csv(&out, &s).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "id,x,y,reference,raster_median,valid_cells,window_cells,difference"
        );
        assert!(lines[1].starts_with("CSEM,1,2,-0.8,0.2,9,9,1"));
        assert_eq!(lines[2], "OUT,3,4,-5,,0,9,");
    }
}
