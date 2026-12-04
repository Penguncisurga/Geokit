//! Criterion rasters on a reference grid (ArcGIS Pro, Spatial Analyst): Euclidean distance,
//! kernel density and polygon rasterization. Every output takes the cell size, extent, snap and
//! CRS of `--ref`, so it lines up with the other criteria of a weighted overlay.

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::engine::{abs_string, run_arcpy_job, ResolvedBackend};

/// Grid, area and output flags shared by the three tools.
#[derive(Debug, Args)]
pub struct GridArgs {
    /// Reference raster: cell size, extent, snap grid and CRS (projected, in metres) of the output
    #[arg(long = "ref")]
    pub reference: PathBuf,
    /// Output GeoTIFF (.tif)
    #[arg(short, long)]
    pub out: PathBuf,
    /// Keep only cells whose centre is inside these polygons
    #[arg(long)]
    pub aoi: Option<PathBuf>,
    /// Print the result as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct DistanceArgs {
    /// Source features: points, lines or polygons (e.g. roads, rivers, stops)
    pub input: PathBuf,
    /// Leave cells farther than this many metres as NoData
    #[arg(long)]
    pub max_distance: Option<f64>,
    #[command(flatten)]
    pub grid: GridArgs,
}

/// Kernel of `raster density`. ArcGIS Pro Kernel Density offers only the quartic kernel
/// (Silverman 1986); it is still named explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Kernel {
    Quartic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum AreaUnit {
    Km2,
    Ha,
}

impl AreaUnit {
    fn arcgis(self) -> &'static str {
        match self {
            AreaUnit::Km2 => "SQUARE_KILOMETERS",
            AreaUnit::Ha => "HECTARES",
        }
    }

    fn label(self) -> &'static str {
        match self {
            AreaUnit::Km2 => "km2",
            AreaUnit::Ha => "ha",
        }
    }
}

#[derive(Debug, Args)]
pub struct DensityArgs {
    /// Points or lines (e.g. shops, competitors, houses)
    pub input: PathBuf,
    /// Search radius in metres (required: there is no default)
    #[arg(long)]
    pub radius: f64,
    /// Kernel function (required): ArcGIS Pro offers quartic only
    #[arg(long, value_enum)]
    pub kernel: Kernel,
    /// Numeric field counting each feature that many times (e.g. number of outlets); default 1 per feature
    #[arg(long)]
    pub population_field: Option<String>,
    /// Area unit of the density
    #[arg(long, value_enum, default_value = "km2")]
    pub area_unit: AreaUnit,
    #[command(flatten)]
    pub grid: GridArgs,
}

#[derive(Debug, Args)]
pub struct RasterizeArgs {
    /// Polygons (e.g. villages with BPS figures)
    pub input: PathBuf,
    /// Numeric attribute written to the cells
    #[arg(long)]
    pub field: String,
    #[command(flatten)]
    pub grid: GridArgs,
}

/// What the runner writes for every tool.
#[derive(Debug, Deserialize)]
struct Stats {
    crs_label: String,
    cell_w: f64,
    cell_h: f64,
    cells: u64,
    min: Option<f64>,
    mean: Option<f64>,
    max: Option<f64>,
}

fn require_pro(resolved: ResolvedBackend, tool: &str) -> Result<()> {
    if resolved != ResolvedBackend::Arcgis {
        bail!("`geokit raster {tool}` runs on ArcGIS Pro (Spatial Analyst); ArcMap 10.x and GDAL are not supported yet.");
    }
    Ok(())
}

fn positive(flag: &str, v: f64) -> Result<()> {
    if !(v.is_finite() && v > 0.0) {
        bail!("--{flag} must be > 0 (got {v}).");
    }
    Ok(())
}

pub fn run_distance(
    a: DistanceArgs,
    resolved: ResolvedBackend,
    propy: Option<&Path>,
) -> Result<()> {
    require_pro(resolved, "distance")?;
    if let Some(d) = a.max_distance {
        positive("max-distance", d)?;
    }
    let spec = json!({ "max_distance": a.max_distance });
    run("distance", &a.input, spec, &a.grid, propy)
}

pub fn run_density(a: DensityArgs, resolved: ResolvedBackend, propy: Option<&Path>) -> Result<()> {
    require_pro(resolved, "density")?;
    positive("radius", a.radius)?;
    let kernel = match a.kernel {
        Kernel::Quartic => "quartic",
    };
    let spec = json!({
        "radius": a.radius,
        "kernel": kernel,
        "population_field": a.population_field,
        "area_unit": a.area_unit.arcgis(),
        "area_label": a.area_unit.label(),
    });
    run("density", &a.input, spec, &a.grid, propy)
}

pub fn run_rasterize(
    a: RasterizeArgs,
    resolved: ResolvedBackend,
    propy: Option<&Path>,
) -> Result<()> {
    require_pro(resolved, "rasterize")?;
    if a.field.trim().is_empty() {
        bail!("--field must name a numeric attribute.");
    }
    let spec = json!({ "field": a.field });
    run("rasterize", &a.input, spec, &a.grid, propy)
}

fn is_tif(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "tif" | "tiff"))
}

/// Checks inputs and the target, runs the runner, and prints the result.
fn run(tool: &str, input: &Path, spec: Value, g: &GridArgs, propy: Option<&Path>) -> Result<()> {
    if !is_tif(&g.out) {
        bail!("--out must be a GeoTIFF (.tif).");
    }
    let mut inputs: Vec<&Path> = vec![input, &g.reference];
    if let Some(aoi) = &g.aoi {
        inputs.push(aoi);
    }
    for p in &inputs {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.exists() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    crate::gis::check_safe_output_path(&g.out, &inputs, crate::engine::overwrite_enabled())?;
    let work = tempfile::Builder::new()
        .prefix("geokit_criteria_")
        .tempdir()
        .context("Failed to create a work folder")?;
    let result_json = work.path().join("stats.json");
    if g.json {
        crate::engine::set_quiet(true);
    }
    run_arcpy_job(
        propy,
        &json!({
            "action": format!("raster_{tool}"),
            "input": abs_string(input),
            "reference": abs_string(&g.reference),
            "aoi": g.aoi.as_deref().map(abs_string),
            "out": abs_string(&g.out),
            "spec": spec,
            "work_dir": work.path().display().to_string(),
            "result_json": result_json.display().to_string(),
        }),
    )?;
    let text = std::fs::read_to_string(&result_json)
        .with_context(|| format!("ArcGIS Pro did not write the {tool} statistics"))?;
    let stats: Stats = serde_json::from_str(&text).context("Invalid statistics from the runner")?;
    let out = summary(tool, input, g, &spec, &stats);
    if g.json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "{tool}: {} cells of {} x {} m ({}) -> {}\n  min {} | mean {} | max {} {}",
            stats.cells,
            stats.cell_w,
            stats.cell_h,
            stats.crs_label,
            g.out.display(),
            fmt(stats.min),
            fmt(stats.mean),
            fmt(stats.max),
            unit(tool, &spec),
        );
    }
    Ok(())
}

fn fmt(v: Option<f64>) -> String {
    v.map(|x| format!("{}", (x * 10_000.0).round() / 10_000.0))
        .unwrap_or_else(|| "-".into())
}

fn unit(tool: &str, spec: &Value) -> String {
    match tool {
        "distance" => "m".into(),
        "density" => format!("per {}", spec["area_label"].as_str().unwrap_or("km2")),
        _ => format!("({})", spec["field"].as_str().unwrap_or("")),
    }
}

fn note(tool: &str, spec: &Value) -> String {
    match tool {
        "distance" => format!(
            "Euclidean (straight-line) distance in metres from the nearest source feature, ArcGIS Pro Spatial Analyst Euclidean Distance (EucDistance, planar); {}.",
            match spec["max_distance"].as_f64() {
                Some(d) => format!("cells farther than {d} m are NoData"),
                None => "no maximum distance".into(),
            }
        ),
        "density" => format!(
            "ArcGIS Pro Spatial Analyst Kernel Density, quartic kernel (Silverman 1986), planar, search radius {} m, values per {}, {}.",
            spec["radius"],
            spec["area_label"].as_str().unwrap_or("km2"),
            match spec["population_field"].as_str() {
                Some(f) => format!("each feature counted by its field {f}"),
                None => "each feature counted once".into(),
            }
        ),
        _ => format!(
            "Polygon field {} placed on the grid by cell centre (ArcGIS Pro Polygon to Raster, CELL_CENTER); cells whose centre lies in no polygon are NoData.",
            spec["field"].as_str().unwrap_or("")
        ),
    }
}

fn summary(tool: &str, input: &Path, g: &GridArgs, spec: &Value, s: &Stats) -> Value {
    json!({
        "tool": format!("geokit raster {tool}"),
        "version": env!("CARGO_PKG_VERSION"),
        "input": input.display().to_string(),
        "reference": g.reference.display().to_string(),
        "aoi": g.aoi.as_ref().map(|p| p.display().to_string()),
        "out": g.out.display().to_string(),
        "crs": s.crs_label,
        "cell_size_m": format!("{} x {}", s.cell_w, s.cell_h),
        "cells_with_value": s.cells,
        "min": s.min,
        "mean": s.mean,
        "max": s.max,
        "unit": unit(tool, spec),
        "parameters": spec,
        "note": note(tool, spec),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats() -> Stats {
        Stats {
            crs_label: "WGS 84 / UTM zone 49S (EPSG:32749)".into(),
            cell_w: 10.0,
            cell_h: 10.0,
            cells: 600,
            min: Some(0.0),
            mean: Some(52.5),
            max: Some(212.1),
        }
    }

    fn grid() -> GridArgs {
        GridArgs {
            reference: "dem.tif".into(),
            out: "jarak.tif".into(),
            aoi: None,
            json: true,
        }
    }

    #[test]
    fn refusals_before_arcgis() {
        let d = DistanceArgs {
            input: "jalan.shp".into(),
            max_distance: Some(0.0),
            grid: grid(),
        };
        assert!(run_distance(d, ResolvedBackend::Arcgis, None).is_err());
        let k = DensityArgs {
            input: "toko.shp".into(),
            radius: -5.0,
            kernel: Kernel::Quartic,
            population_field: None,
            area_unit: AreaUnit::Km2,
            grid: grid(),
        };
        assert!(run_density(k, ResolvedBackend::Arcgis, None).is_err());
        let r = RasterizeArgs {
            input: "desa.shp".into(),
            field: "PENDUDUK".into(),
            grid: grid(),
        };
        let e = run_rasterize(r, ResolvedBackend::Gdal, None).unwrap_err();
        assert!(e.to_string().contains("ArcGIS Pro"));
        let mut g = grid();
        g.out = "jarak.img".into();
        let r = RasterizeArgs {
            input: "desa.shp".into(),
            field: "PENDUDUK".into(),
            grid: g,
        };
        assert!(run_rasterize(r, ResolvedBackend::Arcgis, None)
            .unwrap_err()
            .to_string()
            .contains("GeoTIFF"));
    }

    #[test]
    fn summary_states_method_and_unit() {
        let spec = json!({ "radius": 500.0, "population_field": null, "area_unit": "SQUARE_KILOMETERS", "area_label": "km2" });
        let s = summary("density", Path::new("toko.shp"), &grid(), &spec, &stats());
        assert_eq!(s["unit"], "per km2");
        assert!(s["note"].as_str().unwrap().contains("quartic kernel"));
        assert!(s["note"].as_str().unwrap().contains("500"));
        let spec = json!({ "max_distance": null });
        let s = summary("distance", Path::new("jalan.shp"), &grid(), &spec, &stats());
        assert_eq!(s["unit"], "m");
        assert!(s["note"].as_str().unwrap().contains("no maximum distance"));
        let spec = json!({ "field": "PENDUDUK" });
        let s = summary("rasterize", Path::new("desa.shp"), &grid(), &spec, &stats());
        assert!(s["note"].as_str().unwrap().contains("CELL_CENTER"));
        assert_eq!(s["cells_with_value"], 600);
    }
}
