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
use super::usle_ie;
use super::usle_ls_dem::{self as ls_dem, FlowArgs, FlowLs, LsMethod, LsStats};
use super::usle_report::{self as report, round, RSource};

/// Lower bounds (inclusive) of erosion classes II..V (P.32/2009 Tabel 17, owner decision).
const CLASS_BREAKS: [f64; 4] = [15.0, 60.0, 180.0, 480.0];
/// K above this is flagged (P.32/2009 gives K from 0.00 to 0.69).
const K_MAX: f64 = 0.69;
pub const A_RASTER: &str = "usle_a_ton_ha_yr.tif";
pub const CLASS_RASTER: &str = "erosion_class.tif";
pub const TBE_RASTER: &str = "tbe_class.tif";
pub const LS_RASTER: &str = "ls.tif";
pub const IE_RASTER: &str = "indeks_erosi.tif";
pub const IE_CLASS_RASTER: &str = "indeks_erosi_kelas.tif";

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

/// The LS grid: a ready LS raster, slope from a DEM plus slope length L (m), or LS from the
/// DEM's flow accumulation (Moore & Burch or Desmet & Govers).
pub enum LsSource {
    Raster(PathBuf),
    Dem { dem: PathBuf, slope_length: Factor },
    Flow { dem: PathBuf, flow: FlowLs },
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
    /// Tolerated erosion T (t/ha/yr) for the erosion index (P.61/2014).
    pub t: Option<Factor>,
    pub soil_depth: Option<Factor>,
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
    pub ls_method: Option<LsMethod>,
    pub flow: FlowArgs,
    pub r: Option<String>,
    pub r_field: Option<String>,
    pub r_csv: Option<(PathBuf, RMethod)>,
    /// (`--x`, `--x-field`) for K, C, P and solum.
    pub k: (Option<String>, Option<String>),
    pub c: (Option<String>, Option<String>),
    pub p: (Option<String>, Option<String>),
    pub solum: (Option<String>, Option<String>),
    pub t: (Option<String>, Option<String>),
    pub soil_depth: (Option<String>, Option<String>),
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
        (Some(dem), None) => dem_ls(dem, a.ls_method, a.slope_length, a.slope_length_field, a.flow)?,
        (None, Some(ls)) => {
            if !is_raster_path(&ls) {
                bail!("--ls must be a raster (.tif/.img).");
            }
            if a.ls_method.is_some() || a.flow.any() {
                bail!("--ls-method, --ls-m, --ls-n, --rill-ratio and --max-slope-length are for --dem; --ls is used as given.");
            }
            LsSource::Raster(ls)
        }
        _ => bail!("Give the grid as --dem <raster> (with --slope-length, or --ls-method moore-burch|desmet-govers), or --ls <raster>."),
    };
    let r = match (a.r, a.r_csv) {
        (Some(raw), None) => RRaster::Factor(Factor::parse(&raw, a.r_field.as_deref(), "r")?),
        (None, Some((path, method))) if a.r_field.is_none() => RRaster::Csv(RSource::Csv { path, method }),
        _ => bail!("Give R as --r <number|raster|polygons> (polygons with --r-field), or --r-csv <csv> --r-method bols|lenvain."),
    };
    let optional = |pair: (Option<String>, Option<String>), flag: &str| match pair {
        (None, None) => Ok(None),
        s => required_factor(s, flag).map(Some),
    };
    let solum = optional(a.solum, "solum")?;
    let t = optional(a.t, "t")?;
    let soil_depth = optional(a.soil_depth, "soil-depth")?;
    if soil_depth.is_some() && t.is_none() {
        bail!("--soil-depth only checks --t against P.61/2014 Tabel 4: give --t (tolerated erosion, t/ha/yr).");
    }
    Ok(UsleRasterRun {
        ls,
        r,
        k: required_factor(a.k, "k")?,
        c: required_factor(a.c, "c")?,
        p: required_factor(a.p, "p")?,
        solum,
        t,
        soil_depth,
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

/// LS from `--dem`: P.32/2009 with --slope-length (default), or a flow method without it.
fn dem_ls(
    dem: PathBuf,
    method: Option<LsMethod>,
    slope_length: Option<String>,
    slope_length_field: Option<String>,
    flow: FlowArgs,
) -> Result<LsSource> {
    match method.unwrap_or(LsMethod::P32) {
        LsMethod::P32 => {
            if flow.any() {
                bail!("--ls-m, --ls-n, --rill-ratio and --max-slope-length are for --ls-method moore-burch|desmet-govers.");
            }
            let raw = slope_length.context(
                "--dem needs --slope-length (m), or --ls-method moore-burch|desmet-govers for LS from flow accumulation.",
            )?;
            Ok(LsSource::Dem {
                dem,
                slope_length: Factor::parse(&raw, slope_length_field.as_deref(), "slope-length")?,
            })
        }
        m => {
            if slope_length.is_some() {
                bail!("--slope-length is for --ls-method p32; moore-burch and desmet-govers take the slope length from flow accumulation.");
            }
            Ok(LsSource::Flow {
                dem,
                flow: FlowLs::from_args(m, flow)?,
            })
        }
    }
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
    /// With --t: cells per IE class 1..5, sum of T over cells with A, cells with T outside
    /// Tabel 4 for their soil thickness (with --soil-depth).
    #[serde(default)]
    pub ie_class_cells: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    pub t_sum: Option<f64>,
    #[serde(default)]
    pub t_mismatch_cells: Option<u64>,
    /// LS from flow accumulation: [min, mean, max] per method, and flat cells (no aspect).
    #[serde(default)]
    pub ls_compare: Option<LsStats>,
    #[serde(default)]
    pub flat_cells: Option<u64>,
    /// Cells raised by Fill and the largest rise (m); whether the DEM is integer.
    #[serde(default)]
    pub fill_raised_cells: Option<u64>,
    #[serde(default)]
    pub fill_max_rise_m: Option<f64>,
    #[serde(default)]
    pub dem_integer: Option<bool>,
    /// Rasters in the work folder, by name.
    pub work: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SubbasinStat {
    pub name: String,
    pub cells: u64,
    pub a_sum: f64,
    #[serde(default)]
    pub t_sum: Option<f64>,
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
    if let Some(t) = &r.t {
        v.push(("T", t));
    }
    if let Some(d) = &r.soil_depth {
        v.push(("SOIL_DEPTH", d));
    }
    v
}

fn input_paths(r: &UsleRasterRun) -> Vec<&Path> {
    let mut v: Vec<&Path> = vec![grid_path(r)];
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
    if !matches!(r.ls, LsSource::Raster(_)) {
        v.push(("ls", dir.join(LS_RASTER)));
    }
    if r.t.is_some() {
        v.push(("ie", dir.join(IE_RASTER)));
        v.push(("ie_class", dir.join(IE_CLASS_RASTER)));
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
            if name == "T" && *v <= 0.0 {
                bail!("T = {v} must be > 0: the erosion index divides by it.");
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
        if name == "T" && *lo <= 0.0 {
            bail!("T has cells at or below 0 (min {lo}): the erosion index divides by T.");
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
    let ls_flow = match &r.ls {
        LsSource::Flow { flow, .. } => flow.runner_spec(),
        _ => Value::Null,
    };
    let (grid, dem_ls) = match &r.ls {
        LsSource::Raster(p) => (json!({ "ls": crate::engine::abs_string(p) }), Value::Null),
        LsSource::Flow { dem, .. } => (
            json!({ "dem": crate::engine::abs_string(dem) }),
            Value::Null,
        ),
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
        "ls_flow": ls_flow,
        "factors": {
            "R": r_spec,
            "K": r.k.payload(),
            "C": r.c.payload(),
            "P": r.p.payload(),
            "SOLUM": r.solum.as_ref().map(Factor::payload),
            "T": r.t.as_ref().map(Factor::payload),
            "SOIL_DEPTH": r.soil_depth.as_ref().map(Factor::payload),
        },
        "ie": r.t.as_ref().map(|_| usle_ie::runner_spec()),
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
        "ie_class" => Some(usle_ie::labels()),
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
                    TBE_CODES.iter().position(|c| *c == code).unwrap_or(0) as u8 + 1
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
        LsSource::Dem { dem, .. } | LsSource::Flow { dem, .. } => dem,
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
    let groups = catchments(r, s, cell_ha);
    let sediment = r.sdr.map(|method| {
        let by: BTreeMap<String, (f64, f64)> = groups
            .iter()
            .map(|(k, (ha, a, _))| (k.clone(), (*ha, *a)))
            .collect();
        report::sediment_table(&by, method, r.bulk_density)
    });
    let erosion_index = r.t.as_ref().map(|t| {
        let by: BTreeMap<String, (f64, f64)> = groups
            .iter()
            .map(|(k, (_, a, tt))| (k.clone(), (*a, *tt)))
            .collect();
        let ie_cells = s.ie_class_cells.clone().unwrap_or_default();
        usle_ie::section(&cells_of(&ie_cells), area, &by, t.describe())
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
        "erosion_index": erosion_index,
        "sediment": sediment,
        "ls_comparison": match &r.ls {
            LsSource::Flow { flow, .. } => ls_dem::section(flow, s.ls_compare.as_ref(), s.flat_cells),
            _ => Value::Null,
        },
        "raster": {
            "grid": grid_path(r).display().to_string(),
            "cell_size_m": format!("{} x {}", s.cell_w, s.cell_h),
            "aoi": r.aoi.as_ref().map(|p| p.display().to_string()),
            "ls_method": match &r.ls {
                LsSource::Raster(_) => "--ls raster",
                LsSource::Dem { .. } => "P.32/2009",
                LsSource::Flow { flow, .. } => ls_dem::method_label(flow),
            },
            "grid_cells": s.grid_cells,
            "cells_with_a": s.a_cells,
            "factors": Value::Object(factors_info),
            "outputs": targets.map(|t| t.iter().map(|(_, p)| p.display().to_string()).collect::<Vec<_>>()),
        },
        "provenance": {
            "method_source": report::METHOD_SOURCE,
            "catalog": match &r.ls {
                LsSource::Flow { .. } => format!("{} + {}", report::CATALOG_ID, ls_dem::CATALOG_ID),
                _ => report::CATALOG_ID.to_string(),
            },
            "notes": notes(r, s),
        },
    })
}

/// Per catchment (sub-catchments, else the AOI or the whole grid): area ha, erosion t/yr and
/// tolerated erosion t/yr (sum of T over the cells with A).
fn catchments(r: &UsleRasterRun, s: &Stats, cell_ha: f64) -> BTreeMap<String, (f64, f64, f64)> {
    let mut groups: BTreeMap<String, (f64, f64, f64)> = BTreeMap::new();
    match &s.subbasins {
        Some(rows) => {
            for b in rows {
                let g = groups.entry(b.name.clone()).or_default();
                g.0 += b.cells as f64 * cell_ha;
                g.1 += b.a_sum * cell_ha;
                g.2 += b.t_sum.unwrap_or(0.0) * cell_ha;
            }
        }
        None => {
            let label = if r.aoi.is_some() {
                "(AOI)"
            } else {
                "(whole grid)"
            };
            groups.insert(
                label.into(),
                (
                    s.a_cells as f64 * cell_ha,
                    s.a_sum * cell_ha,
                    s.t_sum.unwrap_or(0.0) * cell_ha,
                ),
            );
        }
    }
    groups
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
        LsSource::Flow { flow, .. } => n.extend(ls_dem::notes(flow, s)),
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
            if !matches!(r.ls, LsSource::Raster(_)) {
                "; ArcGIS Pro Slope gives no value on the outer ring of DEM cells"
            } else {
                ""
            }
        ));
    }
    if r.t.is_some() {
        n.extend(usle_ie::notes(
            s.t_mismatch_cells.map(|c| c as f64 * cell_ha),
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
#[path = "usle_raster_tests.rs"]
mod tests;
