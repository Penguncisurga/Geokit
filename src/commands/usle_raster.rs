//! Raster mode of `geokit hydro usle` (ArcGIS Pro): the runner aligns R, K, LS, C, P (and solum)
//! on the DEM or LS grid, computes A, the erosion classes and TBE, and returns cell counts and
//! sums; GeoKit checks the factors, builds the report and only then lets the runner write the
//! rasters. Class boundaries, the TBE matrix and the LS constants come from `usle.rs`.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::usle::{
    RMethod, SdrMethod, EROSION_CLASS_NAMES, LS_GREGORY, LS_THRESHOLD_PCT, LS_WS, TBE_CODES,
    TBE_NAMES,
};
use super::usle_report::{self as report, round, RSource};

/// Lower bounds (inclusive) of erosion classes II..V (P.32/2009 Tabel 17, owner decision).
const CLASS_BREAKS: [f64; 4] = [15.0, 60.0, 180.0, 480.0];
/// K above this is flagged (P.32/2009 gives K from 0.00 to 0.69).
const K_MAX: f64 = 0.69;
pub const A_RASTER: &str = "usle_a_ton_ha_yr.tif";
pub const CLASS_RASTER: &str = "erosion_class.tif";
pub const TBE_RASTER: &str = "tbe_class.tif";
pub const LS_RASTER: &str = "ls.tif";

/// One USLE factor: a constant, a raster, or polygons with a numeric field.
#[derive(Debug, Clone, PartialEq)]
pub enum Factor {
    Value(f64),
    Raster(PathBuf),
    Polygons { path: PathBuf, field: String },
}

impl Factor {
    /// `raw` is a number, a raster (.tif/.tiff/.img) or polygons (needs `field`).
    pub fn parse(raw: &str, field: Option<&str>, flag: &str) -> Result<Factor> {
        let raw = raw.trim();
        if let Ok(v) = raw.replace(',', ".").parse::<f64>() {
            if field.is_some() {
                bail!("--{flag} is a number: its --{flag}-field is only for a polygon layer.");
            }
            return Ok(Factor::Value(v));
        }
        let path = PathBuf::from(raw);
        match (is_raster_path(&path), field) {
            (true, None) => Ok(Factor::Raster(path)),
            (true, Some(_)) => {
                bail!("--{flag} is a raster: --{flag}-field is only for a polygon layer.")
            }
            (false, Some(f)) => Ok(Factor::Polygons {
                path,
                field: f.to_string(),
            }),
            (false, None) => bail!(
                "--{flag} '{raw}' is not a number or a raster (.tif/.img); for polygons give --{flag}-field with the numeric attribute."
            ),
        }
    }

    fn path(&self) -> Option<&Path> {
        match self {
            Factor::Value(_) => None,
            Factor::Raster(p) | Factor::Polygons { path: p, .. } => Some(p),
        }
    }

    fn payload(&self) -> Value {
        match self {
            Factor::Value(v) => json!({ "value": v }),
            Factor::Raster(p) => json!({ "raster": crate::engine::abs_string(p) }),
            Factor::Polygons { path, field } => {
                json!({ "polygons": crate::engine::abs_string(path), "field": field })
            }
        }
    }

    fn describe(&self) -> Value {
        match self {
            Factor::Value(v) => json!(v),
            Factor::Raster(p) => json!(p.display().to_string()),
            Factor::Polygons { path, field } => json!(format!("{} [{field}]", path.display())),
        }
    }
}

fn is_raster_path(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "tif" | "tiff" | "img"))
}

/// The LS grid: a ready LS raster, or slope from a DEM plus slope length L (m).
pub enum LsSource {
    Raster(PathBuf),
    Dem { dem: PathBuf, slope_length: Factor },
}

/// R: a factor, or a constant from the monthly rainfall CSV.
pub enum RRaster {
    Factor(Factor),
    Csv(RSource),
}

pub struct UsleRasterRun {
    pub ls: LsSource,
    pub r: RRaster,
    pub k: Factor,
    pub c: Factor,
    pub p: Factor,
    pub solum: Option<Factor>,
    pub subbasins: Option<(PathBuf, String)>,
    pub aoi: Option<PathBuf>,
    pub sdr: Option<SdrMethod>,
    pub bulk_density: f64,
    pub raster_out: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub json: bool,
    pub overwrite: bool,
    pub override_propy: Option<PathBuf>,
}

/// CLI flags of the raster mode, before they are checked.
pub struct RasterArgs {
    pub dem: Option<PathBuf>,
    pub ls: Option<PathBuf>,
    pub slope_length: Option<String>,
    pub slope_length_field: Option<String>,
    pub r: Option<String>,
    pub r_field: Option<String>,
    pub r_csv: Option<(PathBuf, RMethod)>,
    /// (`--x`, `--x-field`) for K, C, P and solum.
    pub k: (Option<String>, Option<String>),
    pub c: (Option<String>, Option<String>),
    pub p: (Option<String>, Option<String>),
    pub solum: (Option<String>, Option<String>),
    pub ls_field: Option<String>,
    pub subbasins: Option<(PathBuf, String)>,
    pub aoi: Option<PathBuf>,
    pub sdr: Option<SdrMethod>,
    pub bulk_density: f64,
    pub raster_out: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub json: bool,
    pub overwrite: bool,
    pub override_propy: Option<PathBuf>,
}

fn required_factor((raw, field): (Option<String>, Option<String>), flag: &str) -> Result<Factor> {
    let Some(raw) = raw else {
        bail!(
            "The raster mode needs --{flag} (a number, a raster, or polygons with --{flag}-field)."
        );
    };
    Factor::parse(&raw, field.as_deref(), flag)
}

/// Turns the CLI flags into a run; every combination is refused here, before ArcGIS starts.
pub fn from_args(a: RasterArgs) -> Result<UsleRasterRun> {
    if a.ls_field.is_some() {
        bail!("--ls-field is for land units; the raster mode takes --ls <raster> or --dem with --slope-length.");
    }
    let ls = match (a.dem, a.ls) {
        (Some(dem), None) => {
            let raw = a.slope_length.context("--dem needs --slope-length (m).")?;
            LsSource::Dem {
                dem,
                slope_length: Factor::parse(&raw, a.slope_length_field.as_deref(), "slope-length")?,
            }
        }
        (None, Some(ls)) => {
            if !is_raster_path(&ls) {
                bail!("--ls must be a raster (.tif/.img).");
            }
            LsSource::Raster(ls)
        }
        _ => bail!("Give the grid as --dem <raster> with --slope-length, or --ls <raster>."),
    };
    let r = match (a.r, a.r_csv) {
        (Some(raw), None) => RRaster::Factor(Factor::parse(&raw, a.r_field.as_deref(), "r")?),
        (None, Some((path, method))) if a.r_field.is_none() => RRaster::Csv(RSource::Csv { path, method }),
        _ => bail!("Give R as --r <number|raster|polygons> (polygons with --r-field), or --r-csv <csv> --r-method bols|lenvain."),
    };
    let solum = match a.solum {
        (None, None) => None,
        s => Some(required_factor(s, "solum")?),
    };
    Ok(UsleRasterRun {
        ls,
        r,
        k: required_factor(a.k, "k")?,
        c: required_factor(a.c, "c")?,
        p: required_factor(a.p, "p")?,
        solum,
        subbasins: a.subbasins,
        aoi: a.aoi,
        sdr: a.sdr,
        bulk_density: a.bulk_density,
        raster_out: a.raster_out,
        out: a.out,
        json: a.json,
        overwrite: a.overwrite,
        override_propy: a.override_propy,
    })
}

/// What `hydro_usle_compute` writes.
#[derive(Debug, Deserialize)]
pub(crate) struct Stats {
    pub crs_label: String,
    pub cell_w: f64,
    pub cell_h: f64,
    /// Valid cells of the grid (DEM or LS).
    pub grid_cells: u64,
    /// Cells with A (every factor present).
    pub a_cells: u64,
    pub a_sum: f64,
    pub a_max: f64,
    /// Cells per erosion class 1..5.
    pub class_cells: BTreeMap<String, u64>,
    /// Cells per TBE code index 1..5 (with solum).
    pub tbe_cells: Option<BTreeMap<String, u64>>,
    /// Min and max of every factor that is not a constant.
    pub factor_range: BTreeMap<String, [f64; 2]>,
    pub subbasins: Option<Vec<SubbasinStat>>,
    /// Rasters in the work folder, by name.
    pub work: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SubbasinStat {
    pub name: String,
    pub cells: u64,
    pub a_sum: f64,
}

fn factors(r: &UsleRasterRun) -> Vec<(&'static str, &Factor)> {
    let mut v = vec![("K", &r.k), ("C", &r.c), ("P", &r.p)];
    if let RRaster::Factor(f) = &r.r {
        v.insert(0, ("R", f));
    }
    if let LsSource::Dem { slope_length, .. } = &r.ls {
        v.push(("L", slope_length));
    }
    if let Some(s) = &r.solum {
        v.push(("SOLUM", s));
    }
    v
}

fn input_paths(r: &UsleRasterRun) -> Vec<&Path> {
    let mut v: Vec<&Path> = vec![match &r.ls {
        LsSource::Raster(p) => p,
        LsSource::Dem { dem, .. } => dem,
    }];
    v.extend(factors(r).iter().filter_map(|(_, f)| f.path()));
    if let Some((p, _)) = &r.subbasins {
        v.push(p);
    }
    if let Some(p) = &r.aoi {
        v.push(p);
    }
    if let RRaster::Csv(RSource::Csv { path, .. }) = &r.r {
        v.push(path);
    }
    v
}

fn raster_targets(r: &UsleRasterRun, dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut v = vec![("a", dir.join(A_RASTER)), ("class", dir.join(CLASS_RASTER))];
    if r.solum.is_some() {
        v.push(("tbe", dir.join(TBE_RASTER)));
    }
    if matches!(r.ls, LsSource::Dem { .. }) {
        v.push(("ls", dir.join(LS_RASTER)));
    }
    v
}

/// Constant factors are checked before ArcGIS runs.
fn check_constants(r: &UsleRasterRun) -> Result<()> {
    for (name, f) in factors(r) {
        if let Factor::Value(v) = f {
            if !(v.is_finite() && *v >= 0.0) {
                bail!("{name} = {v} must be >= 0.");
            }
            if matches!(name, "C" | "P") && *v > 1.0 {
                bail!("{name} = {v} is above 1 (P.32/2009: C from 0.001 to 1.0; P is a ratio to no conservation).");
            }
        }
    }
    if r.sdr.is_some() && !(r.bulk_density.is_finite() && r.bulk_density > 0.0) {
        bail!("--bulk-density must be > 0 g/cm3 (got {}).", r.bulk_density);
    }
    Ok(())
}

/// Factor rasters and polygon fields are refused after alignment, before anything is written.
pub(crate) fn check_ranges(stats: &Stats) -> Result<()> {
    for (name, [lo, hi]) in &stats.factor_range {
        if *lo < 0.0 {
            bail!("{name} has cells below 0 (min {lo}): every USLE factor must be >= 0.");
        }
        if matches!(name.as_str(), "C" | "P") && *hi > 1.0 {
            bail!("{name} has cells above 1 (max {hi}): P.32/2009 gives C from 0.001 to 1.0 and P as a ratio to no conservation.");
        }
    }
    if stats.a_cells == 0 {
        bail!("No cell has every factor: check that the layers overlap the grid.");
    }
    Ok(())
}

pub(crate) fn compute_payload(
    r: &UsleRasterRun,
    r_const: Option<f64>,
    work: &Path,
    result_json: &Path,
) -> Value {
    let (grid, dem_ls) = match &r.ls {
        LsSource::Raster(p) => (json!({ "ls": crate::engine::abs_string(p) }), Value::Null),
        LsSource::Dem { dem, slope_length } => (
            json!({ "dem": crate::engine::abs_string(dem) }),
            json!({
                "slope_length": slope_length.payload(),
                "threshold_pct": LS_THRESHOLD_PCT,
                "ws": LS_WS,
                "gregory": {
                    "l0": LS_GREGORY.l0, "m": LS_GREGORY.m, "c": LS_GREGORY.c,
                    "ec": LS_GREGORY.ec, "h": LS_GREGORY.h, "e1": LS_GREGORY.e1, "e2": LS_GREGORY.e2,
                },
            }),
        ),
    };
    let r_spec = match (&r.r, r_const) {
        (RRaster::Factor(f), _) => f.payload(),
        (_, Some(v)) => json!({ "value": v }),
        _ => unreachable!("R is a factor or a constant"),
    };
    json!({
        "action": "hydro_usle_compute",
        "grid": grid,
        "ls_p32": dem_ls,
        "factors": {
            "R": r_spec,
            "K": r.k.payload(),
            "C": r.c.payload(),
            "P": r.p.payload(),
            "SOLUM": r.solum.as_ref().map(Factor::payload),
        },
        "class_breaks": CLASS_BREAKS,
        // Solum rows of Tabel 17: > 90 -> 0, >= 60 -> 1, >= 30 -> 2, else 3 (owner decision).
        "solum_rules": [[">", 90.0, 0], [">=", 60.0, 1], [">=", 30.0, 2]],
        "solum_default_row": 3,
        "tbe_matrix": tbe_matrix_codes(),
        "aoi": r.aoi.as_deref().map(crate::engine::abs_string),
        "subbasins": r.subbasins.as_ref().map(|(p, f)| json!({ "polygons": crate::engine::abs_string(p), "field": f })),
        "work_dir": work.display().to_string(),
        "result_json": result_json.display().to_string(),
    })
}

/// Legend text per pixel value, written to the raster attribute table as KELAS. Erosion
/// classes have no names in P.32/2009 (Tabel 17 gives numerals and t/ha/yr ranges only);
/// TBE names are from p. 53.
pub(crate) fn raster_labels(name: &str) -> Option<Vec<(u8, String)>> {
    match name {
        "class" => Some(
            EROSION_CLASS_NAMES
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let range = match i {
                        0 => format!("< {}", CLASS_BREAKS[0]),
                        4 => format!("> {}", CLASS_BREAKS[3]),
                        _ => format!("{}-{}", CLASS_BREAKS[i - 1], CLASS_BREAKS[i]),
                    };
                    (i as u8 + 1, format!("{c}: {range} t/ha/th"))
                })
                .collect(),
        ),
        "tbe" => Some(
            TBE_CODES
                .iter()
                .zip(TBE_NAMES)
                .enumerate()
                .map(|(i, (c, n))| (i as u8 + 1, format!("{c} {n}")))
                .collect(),
        ),
        _ => None,
    }
}

/// TBE matrix as code indices 1..5 (`TBE_CODES`), rows = solum, columns = erosion class.
pub(crate) fn tbe_matrix_codes() -> Vec<Vec<u8>> {
    (0..4)
        .map(|row| {
            (1..=5)
                .map(|class| {
                    let a = if class == 1 {
                        0.0
                    } else {
                        CLASS_BREAKS[class - 2]
                    };
                    let solum = [91.0, 60.0, 30.0, 0.0][row];
                    let code = super::usle::tbe(solum, a);
                    TBE_CODES.iter().position(|c| *c == code).unwrap() as u8 + 1
                })
                .collect()
        })
        .collect()
}

fn read_stats(path: &Path) -> Result<Stats> {
    let text = std::fs::read_to_string(path).with_context(|| {
        format!(
            "ArcGIS Pro did not write the USLE statistics {}",
            path.display()
        )
    })?;
    serde_json::from_str(&text).context("Invalid USLE statistics from the ArcGIS Pro runner")
}

pub fn run(r: &UsleRasterRun) -> Result<()> {
    let inputs = input_paths(r);
    for p in &inputs {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.exists() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    check_constants(r)?;
    let (r_const, r_info) = match &r.r {
        RRaster::Factor(f) => {
            let source = match f {
                Factor::Value(_) => "value",
                Factor::Raster(_) => "raster",
                Factor::Polygons { .. } => "polygons",
            };
            (None, json!({ "source": source, "value": f.describe() }))
        }
        RRaster::Csv(src) => report::resolve_r(src)?,
    };

    // Every target is checked before ArcGIS runs (Safe Mode, workspace root).
    report::check_report_targets(r.out.as_deref(), &inputs, r.overwrite)?;
    let targets = r.raster_out.as_deref().map(|d| raster_targets(r, d));
    for (_, t) in targets.iter().flatten() {
        crate::gis::check_safe_output_path(t, &inputs, r.overwrite)?;
    }

    let work = tempfile::Builder::new()
        .prefix("geokit_usle_")
        .tempdir()
        .context("Failed to create a work folder for the USLE rasters")?;
    let result_json = work.path().join("usle_stats.json");
    if r.json {
        crate::engine::set_quiet(true);
    }
    let propy = r.override_propy.as_deref();
    crate::engine::run_arcpy_job(
        propy,
        &compute_payload(r, r_const, work.path(), &result_json),
    )?;
    let stats = read_stats(&result_json)?;
    check_ranges(&stats)?;

    let payload = build_payload(r, &stats, r_info, targets.as_deref());
    if let Some(targets) = &targets {
        let pairs = targets
            .iter()
            .map(|(name, dst)| {
                let src = stats.work.get(*name).with_context(|| {
                    format!("ArcGIS Pro did not return the work raster '{name}'")
                })?;
                Ok(json!([
                    src,
                    crate::engine::abs_string(dst),
                    raster_labels(name)
                ]))
            })
            .collect::<Result<Vec<Value>>>()?;
        crate::engine::run_arcpy_job(
            propy,
            &json!({
                "action": "hydro_usle_write",
                "rasters": pairs,
                "inputs": inputs.iter().map(|p| crate::engine::abs_string(p)).collect::<Vec<_>>(),
            }),
        )?;
    }
    report::emit(r.out.as_deref(), &inputs, &payload, r.json, r.overwrite)
}

fn grid_path(r: &UsleRasterRun) -> &Path {
    match &r.ls {
        LsSource::Raster(p) => p,
        LsSource::Dem { dem, .. } => dem,
    }
}

pub(crate) fn build_payload(
    r: &UsleRasterRun,
    s: &Stats,
    r_info: Value,
    targets: Option<&[(&'static str, PathBuf)]>,
) -> Value {
    let cell_ha = s.cell_w * s.cell_h / 10_000.0;
    let area = s.a_cells as f64 * cell_ha;
    let erosion = s.a_sum * cell_ha;
    let cells_of = |m: &BTreeMap<String, u64>| {
        let mut by = [0.0f64; 5];
        for (i, slot) in by.iter_mut().enumerate() {
            *slot = m.get(&(i + 1).to_string()).copied().unwrap_or(0) as f64 * cell_ha;
        }
        by
    };
    let classes = report::class_rows(&cells_of(&s.class_cells), area);
    let tbe = s
        .tbe_cells
        .as_ref()
        .filter(|_| r.solum.is_some())
        .map(|m| report::tbe_rows(&cells_of(m), area));
    let sediment = r.sdr.map(|method| {
        let mut groups: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        match &s.subbasins {
            Some(rows) => {
                for b in rows {
                    let g = groups.entry(b.name.clone()).or_default();
                    g.0 += b.cells as f64 * cell_ha;
                    g.1 += b.a_sum * cell_ha;
                }
            }
            None => {
                let label = if r.aoi.is_some() {
                    "(AOI)"
                } else {
                    "(whole grid)"
                };
                groups.insert(label.into(), (area, erosion));
            }
        }
        report::sediment_table(&groups, method, r.bulk_density)
    });
    let mut factors_info = serde_json::Map::new();
    for (name, f) in factors(r) {
        factors_info.insert(name.into(), f.describe());
    }
    json!({
        "tool": "geokit hydro usle",
        "version": env!("CARGO_PKG_VERSION"),
        "input": grid_path(r).display().to_string(),
        "crs": s.crs_label,
        "r": r_info,
        "summary": {
            "cells": s.a_cells,
            "area_ha": round(area, 4),
            "erosion_t_yr": round(erosion, 3),
            "mean_a_t_ha_yr": if s.a_cells > 0 { round(s.a_sum / s.a_cells as f64, 4) } else { 0.0 },
            "max_a_t_ha_yr": round(s.a_max, 4),
        },
        "erosion_classes": classes,
        "tbe": tbe,
        "sediment": sediment,
        "raster": {
            "grid": grid_path(r).display().to_string(),
            "cell_size_m": format!("{} x {}", s.cell_w, s.cell_h),
            "aoi": r.aoi.as_ref().map(|p| p.display().to_string()),
            "grid_cells": s.grid_cells,
            "cells_with_a": s.a_cells,
            "factors": Value::Object(factors_info),
            "outputs": targets.map(|t| t.iter().map(|(_, p)| p.display().to_string()).collect::<Vec<_>>()),
        },
        "provenance": {
            "method_source": report::METHOD_SOURCE,
            "catalog": report::CATALOG_ID,
            "notes": notes(r, s),
        },
    })
}

fn notes(r: &UsleRasterRun, s: &Stats) -> Vec<String> {
    let cell_ha = s.cell_w * s.cell_h / 10_000.0;
    let mut n = vec![
        "A = R x K x LS x C x P (t/ha/yr) per cell on the grid of the DEM or LS raster (cell size, extent, snap and CRS); constant and polygon factors are placed on that grid, polygons by cell centre.".to_string(),
        report::CLASS_NOTE.to_string(),
    ];
    match &r.ls {
        LsSource::Raster(_) => n.push("LS taken as given from --ls.".into()),
        LsSource::Dem { .. } => n.push(format!(
            "LS per P.32/2009 p. 45-46 from slope s (%, ArcGIS Pro Slope, PERCENT_RISE) and slope length L (m, from the user): s <= {LS_THRESHOLD_PCT}% sqrt(L)(0.0138 + 0.00965 s + 0.00138 s^2) (W&S 1978 form, errata E1), s > {LS_THRESHOLD_PCT}% Gregory with L0 = 22.1 m (errata E2); 22% itself uses W&S (owner decision 2026-12-04). P.32/2009 itself recommends the LS nomograph and calls these formulas confusing and not recommended; LS from 1:25,000 or 1:50,000 maps is USLE's largest source of error (p. 47)."
        )),
    }
    if r.solum.is_some() {
        n.push(format!(
            "{} {TBE_RASTER} codes: {}.",
            report::TBE_NOTE,
            TBE_CODES
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{} = {c}", i + 1))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    } else {
        n.push("TBE not computed: pass --solum (soil depth in cm) to classify it.".into());
    }
    if let RRaster::Csv(RSource::Csv { method, .. }) = &r.r {
        n.push(report::r_csv_note(*method));
    }
    if let Some([_, hi]) = s.factor_range.get("K") {
        if *hi > K_MAX {
            n.push(format!(
                "K reaches {hi} on some cells, above {K_MAX}, the upper end given by P.32/2009 (t.ha.h/(ha.MJ.mm)): check the K unit."
            ));
        }
    }
    if r.aoi.is_some() {
        n.push("Only cells inside --aoi (by cell centre) are computed; areas, classes and sediment yield are within it.".into());
    }
    let missing = s.grid_cells.saturating_sub(s.a_cells);
    if missing > 0 {
        n.push(format!(
            "{:.2} ha of grid cells lack at least one factor (NoData or outside the polygons{}) and are left out.",
            missing as f64 * cell_ha,
            if matches!(r.ls, LsSource::Dem { .. }) {
                "; ArcGIS Pro Slope gives no value on the outer ring of DEM cells"
            } else {
                ""
            }
        ));
    }
    n.push(report::sdr_note(
        r.sdr,
        r.bulk_density,
        if r.subbasins.is_some() {
            "each sub-catchment's cells with A"
        } else {
            "all cells with A"
        },
    ));
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_cfg() -> UsleRasterRun {
        UsleRasterRun {
            ls: LsSource::Dem {
                dem: "dem.tif".into(),
                slope_length: Factor::Value(50.0),
            },
            r: RRaster::Factor(Factor::Value(1500.0)),
            k: Factor::Polygons {
                path: "tanah.shp".into(),
                field: "K".into(),
            },
            c: Factor::Raster("c.tif".into()),
            p: Factor::Value(1.0),
            solum: Some(Factor::Value(100.0)),
            subbasins: None,
            aoi: None,
            sdr: Some(SdrMethod::Vanoni),
            bulk_density: 1.2,
            raster_out: None,
            out: None,
            json: true,
            overwrite: false,
            override_propy: None,
        }
    }

    fn stats() -> Stats {
        let m = |v: &[(u8, u64)]| v.iter().map(|(k, n)| (k.to_string(), *n)).collect();
        Stats {
            crs_label: "WGS 84 / UTM zone 49S".into(),
            cell_w: 10.0,
            cell_h: 10.0,
            grid_cells: 1200,
            a_cells: 1000,
            a_sum: 50_000.0,
            a_max: 900.0,
            class_cells: m(&[(1, 400), (2, 300), (3, 200), (5, 100)]),
            tbe_cells: Some(m(&[(1, 400), (2, 300), (3, 200), (5, 100)])),
            factor_range: [
                ("K".to_string(), [0.1, 0.8]),
                ("C".to_string(), [0.01, 1.0]),
            ]
            .into_iter()
            .collect(),
            subbasins: None,
            work: BTreeMap::new(),
        }
    }

    #[test]
    fn factor_parse_number_raster_polygons() {
        assert_eq!(
            Factor::parse("0,25", None, "k").unwrap(),
            Factor::Value(0.25)
        );
        assert_eq!(
            Factor::parse("k.TIF", None, "k").unwrap(),
            Factor::Raster("k.TIF".into())
        );
        assert_eq!(
            Factor::parse("tanah.shp", Some("K"), "k").unwrap(),
            Factor::Polygons {
                path: "tanah.shp".into(),
                field: "K".into()
            }
        );
        assert!(Factor::parse("tanah.shp", None, "k")
            .unwrap_err()
            .to_string()
            .contains("--k-field"));
        assert!(Factor::parse("0.3", Some("K"), "k").is_err());
        assert!(Factor::parse("k.tif", Some("K"), "k").is_err());
    }

    #[test]
    fn tbe_matrix_codes_match_tabel_17() {
        // Rows: Dalam, Sedang, Dangkal, Sangat dangkal; codes 1=SR-0 .. 5=SB-IV.
        assert_eq!(
            tbe_matrix_codes(),
            vec![
                vec![1, 2, 3, 4, 5],
                vec![2, 3, 4, 5, 5],
                vec![3, 4, 5, 5, 5],
                vec![4, 5, 5, 5, 5],
            ]
        );
    }

    #[test]
    fn payload_from_cell_counts() {
        let r = run_cfg();
        let s = stats();
        check_ranges(&s).unwrap();
        let p = build_payload(&r, &s, json!({"source": "value"}), None);
        // 1000 cells of 0.01 ha; erosion = sum(A) * cell_ha.
        assert_eq!(p["summary"]["area_ha"], 10.0);
        assert_eq!(p["summary"]["erosion_t_yr"], 500.0);
        assert_eq!(p["summary"]["mean_a_t_ha_yr"], 50.0);
        assert_eq!(p["erosion_classes"][3]["area_ha"], 0.0);
        assert_eq!(p["erosion_classes"][4]["area_pct"], 10.0);
        assert_eq!(p["tbe"][2]["area_ha"], 2.0);
        let sed = &p["sediment"]["subbasins"][0];
        assert_eq!(sed["subbasin"], "(whole grid)");
        let sdr = 0.4724 * 0.1f64.powf(-0.125);
        assert!((sed["sdr"].as_f64().unwrap() - (sdr * 1e4).round() / 1e4).abs() < 1e-9);
        let notes = p["provenance"]["notes"].to_string();
        assert!(notes.contains("K reaches 0.8"), "{notes}");
        assert!(notes.contains("2.00 ha of grid cells"), "{notes}");
        assert!(notes.contains("not recommended"), "{notes}");
        assert!(report::render_csv(&p)
            .starts_with("GROUP,CLASS,AREA_HA,AREA_PCT\nerosion_class,I,4.0,40.0\n"));
        assert!(report::render_markdown(&p).contains("## Raster"));
    }

    #[test]
    fn aoi_is_noted_and_sent_to_the_runner() {
        let mut r = run_cfg();
        r.aoi = Some("das.shp".into());
        let p = build_payload(&r, &stats(), json!({"source": "value"}), None);
        let notes = p["provenance"]["notes"].to_string();
        assert!(notes.contains("inside --aoi"), "{notes}");
        assert_eq!(p["sediment"]["subbasins"][0]["subbasin"], "(AOI)");
        assert_eq!(p["raster"]["aoi"], "das.shp");
        assert_eq!(
            compute_payload(&r, None, Path::new("w"), Path::new("w/s.json"))["aoi"]
                .as_str()
                .map(|v| v.ends_with("das.shp")),
            Some(true)
        );
    }

    #[test]
    fn legend_labels_follow_p32_tabel_17() {
        let class = raster_labels("class").unwrap();
        assert_eq!(class[0], (1, "I: < 15 t/ha/th".to_string()));
        assert_eq!(class[1], (2, "II: 15-60 t/ha/th".to_string()));
        assert_eq!(class[4], (5, "V: > 480 t/ha/th".to_string()));
        let tbe = raster_labels("tbe").unwrap();
        assert_eq!(tbe[0], (1, "SR-0 Sangat Ringan".to_string()));
        assert_eq!(tbe[4], (5, "SB-IV Sangat Berat".to_string()));
        assert!(raster_labels("a").is_none());
    }

    #[test]
    fn ranges_refuse_negative_and_ratios_above_one() {
        let mut s = stats();
        s.factor_range.insert("P".into(), [0.0, 1.2]);
        assert!(check_ranges(&s)
            .unwrap_err()
            .to_string()
            .contains("P has cells above 1"));
        let mut s = stats();
        s.factor_range.insert("L".into(), [-1.0, 10.0]);
        assert!(check_ranges(&s)
            .unwrap_err()
            .to_string()
            .contains("below 0"));
        let mut s = stats();
        s.a_cells = 0;
        assert!(check_ranges(&s).is_err());
        let mut r = run_cfg();
        r.c = Factor::Value(1.5);
        assert!(check_constants(&r).is_err());
    }
}
