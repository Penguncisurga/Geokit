use anyhow::{bail, Result};
use clap::Subcommand;
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::config::GeokitConfig;
use crate::engine::gdal::{
    detect_gdal, gdal_mosaic, gdal_raster_align, gdal_raster_composite, gdal_raster_georef,
    gdal_terrain,
};
use crate::engine::{
    abs_string, resolve_backend, run_arcmap_job, run_arcpy_job, EngineBackend, ResolvedBackend,
};

#[derive(Debug, Subcommand)]
pub enum RasterCommand {
    /// Mosaic multiple raster tiles (e.g. DEMNAS/SRTM) in a folder into a single GeoTIFF
    Mosaic {
        /// Input directory containing raster tiles
        input: PathBuf,
        /// Output mosaic GeoTIFF path
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Generate terrain derivatives (slope, aspect, hillshade) from a DEM
    Terrain {
        /// Input DEM raster file
        input: PathBuf,
        /// Output directory for terrain rasters
        #[arg(short, long)]
        out: PathBuf,
        /// Generate slope (degrees)
        #[arg(long)]
        slope: bool,
        /// Generate aspect
        #[arg(long)]
        aspect: bool,
        /// Generate hillshade
        #[arg(long)]
        hillshade: bool,
        /// Generate all three (slope, aspect, hillshade) — default if none specified
        #[arg(long)]
        all: bool,
    },
    /// Compute zonal statistics (min, max, mean, std, sum) per polygon zone to CSV/table
    ZonalStats {
        /// Input value raster (e.g. DEM, slope, rainfall)
        input: PathBuf,
        /// Zone polygon shapefile or feature class (e.g. sub-watersheds)
        #[arg(long)]
        zones: PathBuf,
        /// Attribute field identifying each zone (e.g. "SUB_DAS" or "DESA")
        #[arg(long)]
        zone_field: String,
        /// Output CSV or DBF table path
        #[arg(short, long)]
        out: PathBuf,
        /// Add ZONE_CELLS and COVER_PCT: share of each zone's cells that hold a value (ArcGIS Pro)
        #[arg(long)]
        coverage: bool,
        /// Comma-separated percentiles 0-100 added as PCT<n> columns, e.g. 5,50,95 (ArcGIS Pro)
        #[arg(long, value_delimiter = ',')]
        percentiles: Vec<f64>,
    },
    /// Reclassify a continuous raster into integer classes (e.g. 1-5) with optional MajorityFilter smoothing
    Reclass {
        /// Input raster file (e.g. DEM, slope, rainfall)
        input: PathBuf,
        /// ArcGIS Reclassify remap string, e.g. "-50 25 5;25 100 4;100 300 3;300 650 2;650 3000 1"
        #[arg(long, allow_hyphen_values = true)]
        rules: String,
        /// Output classified GeoTIFF path
        #[arg(short, long)]
        out: PathBuf,
        /// Apply 8-neighbor MajorityFilter smoothing to remove noisy isolated pixels
        #[arg(long)]
        smooth: bool,
    },
    /// Compute weighted overlay sum across multiple scored rasters (e.g. "slope.tif:0.4,rain.tif:0.3,soil.tif:0.3")
    WeightedSum {
        /// Comma-separated list of "<raster_path>:<weight>" pairs
        #[arg(long)]
        inputs: String,
        /// Output weighted score GeoTIFF path
        #[arg(short, long)]
        out: PathBuf,
        /// Optional number of output classes (e.g. 5) to classify & optionally polygonize
        #[arg(long)]
        classes: Option<usize>,
        /// Optional output polygon shapefile path for the classified zones
        #[arg(long)]
        polygon_out: Option<PathBuf>,
        /// Apply MajorityFilter smoothing before polygonizing
        #[arg(long)]
        smooth: bool,
    },
    /// Interpolate point samples (e.g. rainfall stations, water quality) into a continuous raster surface
    Interpolate {
        /// Input point shapefile or .gdb feature class
        input: PathBuf,
        /// Numeric Z/value field to interpolate (e.g. CH_MM, ELEV_M)
        #[arg(long)]
        field: String,
        /// Output interpolated GeoTIFF path
        #[arg(short, long)]
        out: PathBuf,
        /// Interpolation method: idw (default), spline, or kriging
        #[arg(long, default_value = "idw")]
        method: String,
        /// Optional output cell size in map units (e.g. 30 for 30m UTM)
        #[arg(long)]
        cell_size: Option<f64>,
        /// Optional polygon mask / AOI to clip the output extent
        #[arg(long)]
        mask: Option<PathBuf>,
    },
    /// Calculate remote sensing indices from satellite bands: NDVI, NDWI, NDBI, SAVI, NBR, MNDWI, EVI, BSI, NDRE, VARI, ExG, LST (°C), NDTI, NSMI/TSS, NDCI/Chl-a
    Index {
        /// Index type: ndvi, ndwi, ndbi, savi, nbr, mndwi, evi, bsi, ndre, vari, exg, lst, ndti, nsmi (alias tss), ndci (alias chla)
        #[arg(long = "type", value_name = "INDEX")]
        index_type: String,
        /// Band A raster path (two-band mode): NIR for NDVI/SAVI/NBR/NDRE, Green for NDWI/MNDWI, SWIR1 for NDBI, Red for NDTI, RedEdge for NDCI
        #[arg(long)]
        band_a: Option<PathBuf>,
        /// Band B raster path (two-band mode): Red for NDVI/SAVI, NIR for NDWI/NDBI, SWIR2 for NBR, SWIR1 for MNDWI, RedEdge for NDRE, Green for NDTI, Red for NDCI
        #[arg(long)]
        band_b: Option<PathBuf>,
        /// Single multi-band raster (stack of sensor bands) — required for EVI, BSI, VARI, ExG, LST, NSMI
        #[arg(long)]
        multiband: Option<PathBuf>,
        /// Sensor of the multi-band stack: landsat5/7, landsat8/9, sentinel2, planetscope/spot, sentinel1
        #[arg(long)]
        sensor: Option<String>,
        /// Override band numbers per role, e.g. "red=3,nir=4" (1-based) when your stack order differs from the sensor default
        #[arg(long)]
        bands: Option<String>,
        /// Output floating-point index GeoTIFF path
        #[arg(short, long)]
        out: PathBuf,
        /// Optional number of discrete classes (e.g. 5) to classify & optionally export polygon
        #[arg(long)]
        classes: Option<usize>,
        /// Optional classified polygon shapefile path
        #[arg(long)]
        polygon_out: Option<PathBuf>,
    },
    /// Build an RGB composite (true-color, cir, urban, agriculture, land-water, geology, sar) from a multi-band sensor stack, with optional AOI clip & reprojection
    Composite {
        /// Multi-band raster containing the sensor band stack
        input: PathBuf,
        /// Sensor: landsat5/7, landsat8/9, sentinel2, planetscope/spot, sentinel1
        #[arg(long)]
        sensor: String,
        /// Preset: true-color (default), cir, urban, agriculture, land-water, geology, or sar
        #[arg(long, default_value = "true-color")]
        preset: String,
        /// Override band numbers per role, e.g. "red=3,green=2,blue=1" (1-based)
        #[arg(long)]
        bands: Option<String>,
        /// Optional polygon AOI to clip the composite
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Optional target EPSG to reproject the composite (e.g. 32749)
        #[arg(long)]
        epsg: Option<u32>,
        /// Output RGB GeoTIFF path
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Generate topographic contour lines from a DEM with BIG RBI index-contour flag (INDEX_KTR)
    Contour {
        /// Input DEM raster path (.tif, .hgt, .img)
        input: PathBuf,
        /// Contour interval in elevation units (e.g. 12.5, 25, 50)
        #[arg(long, default_value_t = 25.0)]
        interval: f64,
        /// Output contour polyline shapefile or .gdb feature class
        #[arg(short, long)]
        out: PathBuf,
        /// Base contour elevation (default: 0.0)
        #[arg(long, default_value_t = 0.0)]
        base: f64,
        /// Mark every Nth contour as an Index Contour (INDEX_KTR = 1; default: 4 per BIG RBI)
        #[arg(long, default_value_t = 4)]
        index_every: usize,
    },
    /// Align one or more rasters to a reference raster's exact CRS, pixel size, snap grid, and extent
    Align {
        /// One or more input raster files to align
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Reference raster defining target CRS, cell size, snap grid, and extent
        #[arg(long = "ref")]
        reference: PathBuf,
        /// Output raster file (single input) or directory (multiple inputs)
        #[arg(short, long)]
        out: PathBuf,
        /// Resampling method: BILINEAR (default), NEAREST, or CUBIC
        #[arg(long, default_value = "BILINEAR")]
        resampling: String,
    },
    /// Euclidean distance in metres from points, lines or polygons, on the grid of --ref (ArcGIS Pro)
    Distance(super::raster_criteria::DistanceArgs),
    /// Kernel density of points or lines (quartic kernel, --radius required), on the grid of --ref (ArcGIS Pro)
    Density(super::raster_criteria::DensityArgs),
    /// Numeric polygon attribute (e.g. BPS figures per village) to the grid of --ref by cell centre (ArcGIS Pro)
    Rasterize(super::raster_criteria::RasterizeArgs),
    /// Extract raster pixel values onto point locations (e.g. DEM elevation / slope / NDVI at sample points)
    ExtractPoints {
        /// Input point shapefile or .gdb feature class
        #[arg(long)]
        points: PathBuf,
        /// Input raster file to sample
        #[arg(long)]
        raster: PathBuf,
        /// Output attribute field name for extracted values (default: RAST_VAL)
        #[arg(long, default_value = "RAST_VAL")]
        field: String,
        /// Output point shapefile or .gdb feature class with sampled values
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Generate DEM morphometry indices: TWI (Topographic Wetness Index), TPI (Topographic Position Index), and Curvature
    Morphometry {
        /// Input projected DEM raster file (e.g. UTM meters)
        input: PathBuf,
        /// Output directory for morphometry rasters
        #[arg(short, long)]
        out: PathBuf,
        /// Generate Topographic Wetness Index (TWI = ln(SCA / tan(slope)))
        #[arg(long)]
        twi: bool,
        /// Generate Topographic Position Index (TPI = DEM - focal mean)
        #[arg(long)]
        tpi: bool,
        /// Generate surface Curvature
        #[arg(long)]
        curvature: bool,
        /// Generate all three (TWI, TPI, Curvature) — default if none specified
        #[arg(long)]
        all: bool,
        /// Circular focal neighborhood radius in cells for TPI (default: 3)
        #[arg(long, default_value_t = 3)]
        tpi_radius: u32,
    },
    /// Georeference / rectify a scanned map image using a QGIS .points or CSV GCP file with per-point RMSE report
    Georef {
        /// Input scanned raster/image (.tif, .jpg, .png)
        input: PathBuf,
        /// GCP file path (QGIS .points or CSV with pixel_x,pixel_y,map_x,map_y)
        #[arg(long)]
        gcp: PathBuf,
        /// Target coordinate system EPSG code (e.g. 32749 or 4326)
        #[arg(long)]
        epsg: u32,
        /// Polynomial warp order: 1 (Affine, min 3 GCPs), 2 (min 6 GCPs), or 3 (min 10 GCPs)
        #[arg(long, default_value_t = 1)]
        order: u8,
        /// Output georeferenced GeoTIFF path
        #[arg(short, long)]
        out: PathBuf,
        /// Optional output path (.json or .md) for per-GCP residual & RMSE report
        #[arg(long)]
        report: Option<PathBuf>,
    },
}

#[derive(Debug, Default, Serialize)]
struct RasterPayload {
    action: String,
    input: String,
    out: String,
    slope: Option<bool>,
    aspect: Option<bool>,
    hillshade: Option<bool>,
    zones: Option<String>,
    zone_field: Option<String>,
    rules: Option<String>,
    smooth: Option<bool>,
    weighted_inputs: Option<Vec<(String, f64)>>,
    classes: Option<usize>,
    polygon_out: Option<String>,
    field: Option<String>,
    method: Option<String>,
    cell_size: Option<f64>,
    mask: Option<String>,
    index_type: Option<String>,
    band_a: Option<String>,
    band_b: Option<String>,
    interval: Option<f64>,
    base_contour: Option<f64>,
    index_every: Option<usize>,
    inputs: Option<Vec<String>>,
    reference: Option<String>,
    resampling: Option<String>,
    points: Option<String>,
    raster: Option<String>,
    twi: Option<bool>,
    tpi: Option<bool>,
    curvature: Option<bool>,
    tpi_radius: Option<u32>,
    epsg: Option<u32>,
    order: Option<u8>,
    gcps: Option<Vec<crate::gis::gcp::GcpPoint>>,
    multiband: Option<String>,
    sensor: Option<String>,
    band_map: Option<std::collections::BTreeMap<String, u32>>,
    composite_bands: Option<Vec<u32>>,
    aoi: Option<String>,
    coverage: Option<bool>,
    percentiles: Option<Vec<f64>>,
}

/// --coverage and --percentiles need ArcGIS Pro; percentiles must lie in 0-100.
fn check_zonal_extras(
    coverage: bool,
    percentiles: &[f64],
    resolved: ResolvedBackend,
) -> Result<()> {
    if (coverage || !percentiles.is_empty()) && resolved != ResolvedBackend::Arcgis {
        bail!("`raster zonal-stats --coverage/--percentiles` needs ArcGIS Pro.");
    }
    if let Some(p) = percentiles
        .iter()
        .find(|p| !(p.is_finite() && (0.0..=100.0).contains(*p)))
    {
        bail!("--percentiles must be between 0 and 100 (got {p}).");
    }
    Ok(())
}

pub fn run(
    cmd: RasterCommand,
    override_propy: Option<&Path>,
    cfg: &GeokitConfig,
    backend: EngineBackend,
) -> Result<()> {
    let resolved = resolve_backend(backend, override_propy, cfg.arcgis.arcmap_python.as_deref());

    match cmd {
        RasterCommand::Distance(a) => {
            super::raster_criteria::run_distance(a, resolved, override_propy)
        }
        RasterCommand::Density(a) => {
            super::raster_criteria::run_density(a, resolved, override_propy)
        }
        RasterCommand::Rasterize(a) => {
            super::raster_criteria::run_rasterize(a, resolved, override_propy)
        }
        RasterCommand::Mosaic { input, out } => {
            if !input.exists() {
                bail!("Input directory does not exist: {}", input.display());
            }
            if resolved == ResolvedBackend::Gdal {
                let gdal = detect_gdal();
                return gdal_mosaic(&gdal, &input, &out);
            }
            let payload = RasterPayload {
                action: "raster_mosaic".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Terrain {
            input,
            out,
            slope,
            aspect,
            hillshade,
            all,
        } => {
            if !input.is_file() {
                bail!("Input DEM file does not exist: {}", input.display());
            }
            let none_selected = !slope && !aspect && !hillshade;
            let do_slope = all || none_selected || slope;
            let do_aspect = all || none_selected || aspect;
            let do_hillshade = all || none_selected || hillshade;

            if resolved == ResolvedBackend::Gdal {
                let gdal = detect_gdal();
                return gdal_terrain(&gdal, &input, &out, do_slope, do_aspect, do_hillshade);
            }
            let payload = RasterPayload {
                action: "raster_terrain".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                slope: Some(do_slope),
                aspect: Some(do_aspect),
                hillshade: Some(do_hillshade),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::ZonalStats {
            input,
            zones,
            zone_field,
            out,
            coverage,
            percentiles,
        } => {
            if !input.is_file() {
                bail!("Input raster does not exist: {}", input.display());
            }
            if !zones.exists() {
                bail!("Zones dataset does not exist: {}", zones.display());
            }
            check_zonal_extras(coverage, &percentiles, resolved)?;
            let payload = RasterPayload {
                action: "raster_zonal_stats".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                zones: Some(abs_string(&zones)),
                zone_field: Some(zone_field),
                coverage: coverage.then_some(true),
                percentiles: (!percentiles.is_empty()).then_some(percentiles),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Reclass {
            input,
            rules,
            out,
            smooth,
        } => {
            if !input.exists() {
                bail!("Input raster does not exist: {}", input.display());
            }
            if resolved == ResolvedBackend::Gdal {
                bail!(
                    "`geokit raster reclass` requires ArcGIS Pro or ArcMap 10.x Spatial Analyst."
                );
            }
            let payload = RasterPayload {
                action: "raster_reclass".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                rules: Some(rules),
                smooth: Some(smooth),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::WeightedSum {
            inputs,
            out,
            classes,
            polygon_out,
            smooth,
        } => {
            if resolved == ResolvedBackend::Gdal {
                bail!("`geokit raster weighted-sum` requires ArcGIS Pro or ArcMap 10.x Spatial Analyst.");
            }
            let mut pairs = Vec::new();
            for item in inputs
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                let Some(colon) = item.rfind(':') else {
                    bail!("Invalid weighted input '{item}'. Expected '<raster_path>:<weight>'.");
                };
                let p_str = item[..colon].trim();
                let w_str = item[colon + 1..].trim();
                let weight: f64 = w_str
                    .parse()
                    .map_err(|_| anyhow::anyhow!("Invalid numeric weight '{w_str}' in '{item}'"))?;
                let p = PathBuf::from(p_str);
                if !p.exists() {
                    bail!("Weighted raster does not exist: {}", p.display());
                }
                pairs.push((abs_string(&p), weight));
            }
            if pairs.is_empty() {
                bail!("No weighted raster inputs provided.");
            }
            let payload = RasterPayload {
                action: "raster_weighted_sum".into(),
                input: pairs[0].0.clone(),
                out: abs_string(&out),
                weighted_inputs: Some(pairs),
                classes,
                polygon_out: polygon_out.as_deref().map(abs_string),
                smooth: Some(smooth),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Interpolate {
            input,
            field,
            out,
            method,
            cell_size,
            mask,
        } => {
            if !input.exists() {
                bail!("Input point dataset does not exist: {}", input.display());
            }
            if let Some(m) = mask.as_deref() {
                if !m.exists() && !super::gp::is_gdb_member(m) {
                    bail!("Mask does not exist: {}", m.display());
                }
            }
            if resolved == ResolvedBackend::Gdal {
                bail!("`geokit raster interpolate` requires ArcGIS Pro or ArcMap 10.x Spatial Analyst.");
            }
            let payload = RasterPayload {
                action: "raster_interpolate".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                field: Some(field),
                method: Some(method.to_ascii_lowercase()),
                cell_size,
                mask: mask.as_deref().map(abs_string),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Index {
            index_type,
            band_a,
            band_b,
            multiband,
            sensor,
            bands,
            out,
            classes,
            polygon_out,
        } => {
            use crate::gis::sensors;
            let idx = sensors::normalize_index_name(&index_type);
            let Some(roles) = sensors::index_roles(&idx) else {
                bail!(
                    "Unknown index '{index_type}'. Supported: {}.",
                    sensors::ALL_INDEX_NAMES
                );
            };
            let mut payload = RasterPayload {
                action: "raster_index".into(),
                out: abs_string(&out),
                index_type: Some(idx.clone()),
                classes,
                polygon_out: polygon_out.as_deref().map(abs_string),
                ..Default::default()
            };

            if let Some(mb) = multiband {
                if !mb.exists() {
                    bail!("Multi-band raster does not exist: {}", mb.display());
                }
                let Some(sensor_name) = sensor.as_deref() else {
                    bail!("`--multiband` requires `--sensor` (landsat5/7, landsat8/9, sentinel2, planetscope/spot, sentinel1).");
                };
                let overrides = match bands.as_deref() {
                    Some(b) => sensors::parse_band_overrides(b)?,
                    None => Default::default(),
                };
                let map = sensors::resolve_roles(sensor_name, roles, &overrides)?;
                let shown: Vec<String> = map.iter().map(|(r, n)| format!("{r}=Band_{n}")).collect();
                println!(
                    "Band mapping ({}, {}): {}",
                    sensor_name,
                    idx.to_uppercase(),
                    shown.join(", ")
                );
                payload.input = abs_string(&mb);
                payload.multiband = Some(abs_string(&mb));
                payload.sensor = Some(sensor_name.to_string());
                payload.band_map = Some(map);
            } else {
                if !sensors::is_two_band_index(&idx) {
                    bail!(
                        "Index '{idx}' needs several bands: pass a single stack with `--multiband <raster> --sensor <sensor>`."
                    );
                }
                let (Some(band_a), Some(band_b)) = (band_a, band_b) else {
                    bail!("Provide either `--band-a` + `--band-b` (two-band indices) or `--multiband` + `--sensor`.");
                };
                if !band_a.exists() {
                    bail!("Band A raster does not exist: {}", band_a.display());
                }
                if !band_b.exists() {
                    bail!("Band B raster does not exist: {}", band_b.display());
                }
                payload.input = abs_string(&band_a);
                payload.band_a = Some(abs_string(&band_a));
                payload.band_b = Some(abs_string(&band_b));
            }
            if resolved == ResolvedBackend::Gdal {
                bail!("`geokit raster index` requires ArcGIS Pro or ArcMap 10.x Spatial Analyst.");
            }
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Composite {
            input,
            sensor,
            preset,
            bands,
            aoi,
            epsg,
            out,
        } => {
            use crate::gis::sensors;
            if !input.exists() {
                bail!("Multi-band raster does not exist: {}", input.display());
            }
            if let Some(a) = aoi.as_deref() {
                if !a.exists() {
                    bail!("AOI polygon does not exist: {}", a.display());
                }
            }
            let Some(preset_roles) = sensors::composite_roles(&preset) else {
                bail!(
                    "Unknown composite preset '{preset}'. Supported: {}.",
                    sensors::ALL_COMPOSITE_PRESETS
                );
            };
            let overrides = match bands.as_deref() {
                Some(b) => sensors::parse_band_overrides(b)?,
                None => Default::default(),
            };
            let map = sensors::resolve_roles(&sensor, &preset_roles, &overrides)?;
            let band_nums: Vec<u32> = preset_roles.iter().map(|r| map[*r]).collect();
            println!(
                "Composite '{}' ({}): R=Band_{} ({}), G=Band_{} ({}), B=Band_{} ({})",
                preset,
                sensor,
                band_nums[0],
                preset_roles[0],
                band_nums[1],
                preset_roles[1],
                band_nums[2],
                preset_roles[2]
            );
            if resolved == ResolvedBackend::Gdal {
                let gdal = detect_gdal();
                return gdal_raster_composite(
                    &gdal,
                    &input,
                    &band_nums,
                    aoi.as_deref(),
                    epsg,
                    &out,
                );
            }
            let payload = RasterPayload {
                action: "raster_composite".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                composite_bands: Some(band_nums),
                aoi: aoi.as_deref().map(abs_string),
                epsg,
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Contour {
            input,
            interval,
            out,
            base,
            index_every,
        } => {
            if !input.exists() {
                bail!("Input DEM does not exist: {}", input.display());
            }
            if resolved == ResolvedBackend::Gdal {
                bail!(
                    "`geokit raster contour` requires ArcGIS Pro or ArcMap 10.x Spatial Analyst."
                );
            }
            let payload = RasterPayload {
                action: "raster_contour".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                interval: Some(interval),
                base_contour: Some(base),
                index_every: Some(index_every.max(1)),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Align {
            inputs,
            reference,
            out,
            resampling,
        } => {
            crate::gis::validate_within_workspace_root(&reference)?;
            crate::gis::validate_within_workspace_root(&out)?;
            for inp in &inputs {
                crate::gis::validate_within_workspace_root(inp)?;
            }
            if !reference.exists() {
                bail!("Reference raster does not exist: {}", reference.display());
            }
            for inp in &inputs {
                if !inp.exists() {
                    bail!("Input raster does not exist: {}", inp.display());
                }
            }
            if resolved == ResolvedBackend::Gdal {
                let gdal = detect_gdal();
                return gdal_raster_align(&gdal, &inputs, &reference, &out, &resampling);
            }
            let abs_inputs: Vec<String> = inputs.iter().map(|p| abs_string(p)).collect();
            let payload = RasterPayload {
                action: "raster_align".into(),
                input: abs_inputs[0].clone(),
                inputs: Some(abs_inputs),
                reference: Some(abs_string(&reference)),
                resampling: Some(resampling.to_ascii_uppercase()),
                out: abs_string(&out),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::ExtractPoints {
            points,
            raster,
            field,
            out,
        } => {
            crate::gis::validate_within_workspace_root(&points)?;
            crate::gis::validate_within_workspace_root(&raster)?;
            crate::gis::validate_within_workspace_root(&out)?;
            if !points.exists() {
                bail!("Input point dataset does not exist: {}", points.display());
            }
            if !raster.exists() {
                bail!("Input raster does not exist: {}", raster.display());
            }
            if resolved == ResolvedBackend::Gdal {
                bail!(
                    "`geokit raster extract-points` requires ArcGIS Pro or ArcMap 10.x (`--engine arcgis` or `--engine arcmap`)."
                );
            }
            let payload = RasterPayload {
                action: "raster_extract_points".into(),
                input: abs_string(&points),
                points: Some(abs_string(&points)),
                raster: Some(abs_string(&raster)),
                field: Some(field),
                out: abs_string(&out),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Morphometry {
            input,
            out,
            twi,
            tpi,
            curvature,
            all,
            tpi_radius,
        } => {
            if !input.is_file() {
                bail!("Input DEM file does not exist: {}", input.display());
            }
            if resolved == ResolvedBackend::Gdal {
                bail!("`geokit raster morphometry` requires ArcGIS Pro or ArcMap 10.x Spatial Analyst.");
            }
            let none = !twi && !tpi && !curvature;
            let payload = RasterPayload {
                action: "raster_morphometry".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                twi: Some(all || none || twi),
                tpi: Some(all || none || tpi),
                curvature: Some(all || none || curvature),
                tpi_radius: Some(tpi_radius.max(1)),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
        RasterCommand::Georef {
            input,
            gcp,
            epsg,
            order,
            out,
            report,
        } => {
            if let Some(r) = report.as_deref() {
                crate::gis::validate_within_workspace_root(r)?;
            }
            if !input.is_file() {
                bail!("Input raster file does not exist: {}", input.display());
            }
            if !gcp.is_file() {
                bail!("GCP file does not exist: {}", gcp.display());
            }
            let gcps = crate::gis::gcp::parse_gcp_file(&gcp)?;
            let eff_order = order.clamp(1, 3);
            let min_pts = match eff_order {
                1 => 3,
                2 => 6,
                _ => 10,
            };
            if gcps.len() < min_pts {
                bail!(
                    "Polynomial order {eff_order} requires at least {min_pts} enabled GCPs (found {}).",
                    gcps.len()
                );
            }
            let rmse_report = crate::gis::gcp::compute_affine_rmse(&gcps)?;
            println!(
                "GCP Accuracy ({} pts, affine check): RMSE_X={:.4}, RMSE_Y={:.4}, Total RMSE={:.4}, Max={:.4}",
                rmse_report.count,
                rmse_report.rmse_x,
                rmse_report.rmse_y,
                rmse_report.total_rmse,
                rmse_report.max_residual
            );
            if let Some(rep_path) = report.as_deref() {
                if let Some(parent) = rep_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)?;
                    }
                }
                let ext = rep_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("json")
                    .to_ascii_lowercase();
                if ext == "md" {
                    let mut md = format!(
                        "# GCP Georeferencing RMSE Report\n\n- **Total GCPs:** {}\n- **RMSE X:** {:.4}\n- **RMSE Y:** {:.4}\n- **Total RMSE:** {:.4}\n- **Max Residual:** {:.4}\n\n| # | Pixel X | Pixel Y | Map X | Map Y | dX | dY | Residual |\n| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n",
                        rmse_report.count,
                        rmse_report.rmse_x,
                        rmse_report.rmse_y,
                        rmse_report.total_rmse,
                        rmse_report.max_residual
                    );
                    for r in &rmse_report.residuals {
                        md.push_str(&format!(
                            "| {} | {:.2} | {:.2} | {:.4} | {:.4} | {:.4} | {:.4} | {:.4} |\n",
                            r.index,
                            r.pixel_x,
                            r.pixel_y,
                            r.map_x,
                            r.map_y,
                            r.residual_x,
                            r.residual_y,
                            r.residual
                        ));
                    }
                    std::fs::write(rep_path, md)?;
                } else {
                    std::fs::write(rep_path, serde_json::to_string_pretty(&rmse_report)?)?;
                }
                println!("OK Saved GCP RMSE report -> {}", rep_path.display());
            }

            if resolved == ResolvedBackend::Gdal {
                let gdal = detect_gdal();
                return gdal_raster_georef(&gdal, &input, &gcps, epsg, eff_order, &out);
            }
            let payload = RasterPayload {
                action: "raster_georef".into(),
                input: abs_string(&input),
                out: abs_string(&out),
                epsg: Some(epsg),
                order: Some(eff_order),
                gcps: Some(gcps),
                ..Default::default()
            };
            if resolved == ResolvedBackend::Arcmap {
                run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
            } else {
                run_arcpy_job(override_propy, &payload)
            }
        }
    }
}
