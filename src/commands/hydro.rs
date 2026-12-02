use anyhow::{bail, Result};
use clap::Subcommand;
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::config::GeokitConfig;
use crate::engine::{
    abs_string, resolve_backend, run_arcmap_job, run_arcpy_job, EngineBackend, ResolvedBackend,
};

#[derive(Debug, Subcommand)]
pub enum HydroCommand {
    /// End-to-end watershed (DAS) delineation from DEM: Fill -> FlowDir -> FlowAcc -> Streams -> Watershed
    Delineate {
        /// Input DEM raster (recommended in projected CRS such as UTM)
        dem: PathBuf,
        /// Output directory for intermediate rasters and final stream/watershed shapefiles
        #[arg(short, long)]
        out: PathBuf,
        /// Flow accumulation cell threshold for stream extraction (default: 1000)
        #[arg(long, default_value_t = 1000)]
        threshold: u64,
        /// Optional outlet / pour point shapefile or feature class to delineate watershed polygon
        #[arg(long)]
        pour_point: Option<PathBuf>,
        /// Snap distance for pour point in map units (default: 100.0)
        #[arg(long, default_value_t = 100.0)]
        snap_dist: f64,
    },
    /// Delineate all drainage basins across a DEM into a polygon shapefile (no pour point required)
    Basin {
        /// Input DEM raster
        dem: PathBuf,
        /// Output directory for filled DEM, flow direction, and basins.shp
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Coastal / rob flood inundation simulation (Bathtub Model) from DEM across water-level scenarios
    FloodInundation {
        /// Input DEM raster (elevation in meters; projected CRS recommended)
        dem: PathBuf,
        /// Comma-separated water-level scenarios in meters (e.g. "0.5,1.0,1.5,2.0")
        #[arg(long, default_value = "0.5,1.0,1.5")]
        levels: String,
        /// Output directory for depth rasters (depth_<L>m.tif), polygons (flood_<L>m.shp), & summary table
        #[arg(short, long)]
        out: PathBuf,
        /// Optional AOI polygon to clip/mask inundation extent
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Also export dissolved flood polygon shapefiles with AREA_HA (default: true)
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        polygons: bool,
        /// Optional summary report output (.md, .csv, or .json; defaults to <out>/inundation_summary.md)
        #[arg(long)]
        table: Option<PathBuf>,
        /// Print machine-readable JSON summary to stdout
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
struct HydroPayload {
    action: String,
    dem: String,
    out: String,
    threshold: Option<u64>,
    pour_point: Option<String>,
    snap_dist: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<Vec<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aoi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    polygons: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    json: Option<bool>,
}

pub fn parse_flood_levels(raw: &str) -> Result<Vec<f64>> {
    let mut out = Vec::new();
    for tok in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let v = tok.parse::<f64>().map_err(|_| {
            anyhow::anyhow!(
                "Invalid water level '{tok}' in --levels (expected meters, e.g. 0.5,1.0,1.5)."
            )
        })?;
        if !v.is_finite() {
            bail!("Non-finite water level '{tok}' in --levels.");
        }
        out.push(v);
    }
    if out.is_empty() {
        bail!("--levels must contain at least one numeric water level (e.g. '0.5,1.0,1.5').");
    }
    if out.len() > 50 {
        bail!(
            "--levels cannot exceed 50 scenarios in a single run (received {}).",
            out.len()
        );
    }
    Ok(out)
}

pub fn run(
    cmd: HydroCommand,
    override_propy: Option<&Path>,
    cfg: &GeokitConfig,
    backend: EngineBackend,
) -> Result<()> {
    let resolved = resolve_backend(backend, override_propy, cfg.arcgis.arcmap_python.as_deref());

    let payload = match cmd {
        HydroCommand::Delineate {
            dem,
            out,
            threshold,
            pour_point,
            snap_dist,
        } => {
            if !dem.is_file() {
                bail!("Input DEM file does not exist: {}", dem.display());
            }
            if let Some(ref pp) = pour_point {
                if !pp.exists() {
                    bail!("Pour point file does not exist: {}", pp.display());
                }
            }
            HydroPayload {
                action: "hydro_delineate".into(),
                dem: abs_string(&dem),
                out: abs_string(&out),
                threshold: Some(threshold),
                pour_point: pour_point.as_deref().map(abs_string),
                snap_dist: Some(snap_dist),
                levels: None,
                aoi: None,
                polygons: None,
                table: None,
                json: None,
            }
        }
        HydroCommand::Basin { dem, out } => {
            if !dem.is_file() {
                bail!("Input DEM file does not exist: {}", dem.display());
            }
            HydroPayload {
                action: "hydro_basin".into(),
                dem: abs_string(&dem),
                out: abs_string(&out),
                threshold: None,
                pour_point: None,
                snap_dist: None,
                levels: None,
                aoi: None,
                polygons: None,
                table: None,
                json: None,
            }
        }
        HydroCommand::FloodInundation {
            dem,
            levels,
            out,
            aoi,
            polygons,
            table,
            json,
        } => {
            if !dem.is_file() {
                bail!("Input DEM file does not exist: {}", dem.display());
            }
            if let Some(ref a) = aoi {
                if !a.exists() {
                    bail!("AOI file does not exist: {}", a.display());
                }
            }
            let parsed_levels = parse_flood_levels(&levels)?;
            HydroPayload {
                action: "hydro_flood_inundation".into(),
                dem: abs_string(&dem),
                out: abs_string(&out),
                threshold: None,
                pour_point: None,
                snap_dist: None,
                levels: Some(parsed_levels),
                aoi: aoi.as_deref().map(abs_string),
                polygons: Some(polygons),
                table: table.as_deref().map(abs_string),
                json: Some(json),
            }
        }
    };

    if resolved == ResolvedBackend::Arcmap {
        run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
    } else {
        run_arcpy_job(override_propy, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_flood_levels_validation() {
        assert_eq!(
            parse_flood_levels("0.5, 1.0, 1.5").unwrap(),
            vec![0.5, 1.0, 1.5]
        );
        assert!(parse_flood_levels("").is_err());
        assert!(parse_flood_levels("0.5,abc").is_err());
    }
}
