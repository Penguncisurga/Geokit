use anyhow::{bail, Result};
use clap::Subcommand;
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::config::GeokitConfig;
use crate::engine::gdal::{
    detect_gdal, gdal_clip, gdal_convert, gdal_define_crs, gdal_explode, gdal_export_table,
    gdal_flatten_2d, gdal_info, gdal_merge, gdal_pack_gpkg, gdal_project, gdal_select, gdal_split,
    gdal_unpack, gdal_xy2shp,
};
use crate::engine::preflight::{
    check_fields_exist_native, check_output_not_locked, check_shapefile_bundle, Issues,
};
use crate::engine::{
    abs_string, resolve_backend, run_arcmap_job, run_arcpy_job, EngineBackend, ResolvedBackend,
};

#[derive(Debug, Subcommand)]
pub enum GpCommand {
    /// Inspect layers, CRS/EPSG, geometry type, feature count, and fields in a dataset, folder, or .gdb
    Info {
        /// Path to a shapefile, raster, folder, or .gdb
        input: PathBuf,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Batch reproject one dataset or an entire folder to a target EPSG code
    Project {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Target EPSG code (e.g. 32748 for UTM 48S; optional if set in geokit.toml)
        #[arg(long)]
        epsg: Option<u32>,
        /// Output file, folder, or .gdb
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Batch clip vector and raster datasets against a polygon AOI
    Clip {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Area of Interest (AOI) polygon shapefile or feature class
        #[arg(long)]
        aoi: PathBuf,
        /// Output file, folder, or .gdb
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Merge multiple shapefiles or feature classes from a folder or .gdb into one dataset
    Merge {
        /// Input folder or .gdb containing compatible datasets
        input: PathBuf,
        /// Output shapefile or feature class path
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Pack all shapefiles (and optionally rasters) in a folder into a single .gdb (ArcGIS) or .gpkg (GDAL)
    Pack {
        /// Input folder containing shapefiles/rasters
        input: PathBuf,
        /// Target .gdb (or .gpkg with --engine gdal) path
        #[arg(short, long)]
        out: PathBuf,
        /// Also import rasters into the geodatabase (ArcGIS engine)
        #[arg(long)]
        include_rasters: bool,
    },
    /// Unpack all feature classes from a .gdb or .gpkg into shapefiles in a folder
    Unpack {
        /// Input .gdb or .gpkg path
        input: PathBuf,
        /// Output directory for exported shapefiles
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Batch run Repair Geometry on a dataset, folder, or .gdb
    Repair {
        /// Input shapefile, folder, or .gdb
        input: PathBuf,
    },
    /// Batch buffer vector datasets by a linear distance (e.g. "50 Meters")
    Buffer {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Buffer distance string accepted by ArcGIS (e.g. "50 Meters", "1 Kilometers")
        #[arg(long)]
        dist: String,
        /// Output file, folder, or .gdb
        #[arg(short, long)]
        out: PathBuf,
        /// Dissolve overlapping buffer polygons (ALL)
        #[arg(long)]
        dissolve: bool,
    },
    /// Batch dissolve features by one or more attribute fields
    Dissolve {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Comma-separated field name(s) to dissolve by (e.g. "DESA" or "KECAMATAN,DESA")
        #[arg(long)]
        field: String,
        /// Output file, folder, or .gdb
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Batch add & calculate geometry attributes (area for polygons, length for lines)
    CalcGeom {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Unit: ha, m2, km2 (polygons) or km, m (lines). Defaults to ha for polygons and km for lines.
        #[arg(long)]
        unit: Option<String>,
        /// Custom output field name (defaults to AREA_HA / AREA_M2 / LEN_KM / LEN_M)
        #[arg(long)]
        field: Option<String>,
    },
    /// Batch intersect vector dataset(s) with an overlay layer
    Intersect {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Overlay shapefile or feature class to intersect with
        #[arg(long)]
        with: PathBuf,
        /// Output file, folder, or .gdb
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Batch erase features overlapping an erase/mask layer
    Erase {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Mask/erase shapefile or feature class
        #[arg(long)]
        mask: PathBuf,
        /// Output file, folder, or .gdb
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Batch spatial join attributes from a join layer onto target dataset(s)
    SpatialJoin {
        /// Target file, folder, or .gdb
        input: PathBuf,
        /// Join shapefile or feature class providing attributes
        #[arg(long)]
        join: PathBuf,
        /// Output file, folder, or .gdb
        #[arg(short, long)]
        out: PathBuf,
        /// Match option: intersect, within, contains, or closest
        #[arg(long = "match", default_value = "intersect")]
        match_option: String,
    },
    /// Discover ANY installed ArcGIS Pro / ArcMap tool dynamically (always up-to-date with new ArcGIS releases!)
    Tools {
        /// Keyword or wildcard filter (e.g. "clip", "*_sa", "zonal")
        #[arg(default_value = "*")]
        pattern: String,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show exact parameter usage syntax for any installed ArcGIS tool (e.g. Buffer_analysis, Fill_sa)
    ToolUsage {
        /// Exact ArcPy tool name
        tool: String,
    },
    /// Run ANY installed ArcGIS Pro / ArcMap geoprocessing tool dynamically (auto-checks out extensions)
    Run {
        /// Exact ArcPy tool name (e.g. Buffer_analysis, Slope_sa, FeatureToPoint_management)
        tool: String,
        /// Positional arguments passed directly to the ArcPy tool
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// List the models / script tools in a toolbox (.atbx, .tbx, .pyt) and their parameters
    ModelInfo {
        /// Toolbox file (.atbx or .tbx with ModelBuilder models, or a .pyt Python toolbox)
        toolbox: PathBuf,
        /// Only this tool (name as listed, e.g. Model1)
        tool: Option<String>,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Run a ModelBuilder model or script tool from a toolbox with named parameters
    ModelRun {
        /// Toolbox file (.atbx, .tbx or .pyt)
        toolbox: PathBuf,
        /// Tool name as listed by `geokit gp model-info` (e.g. Model1)
        tool: String,
        /// Parameter as NAME=VALUE, repeatable (names from `geokit gp model-info`)
        #[arg(long = "param", value_name = "NAME=VALUE")]
        params: Vec<String>,
    },
    /// Convert a CSV table with X/Y (or Lon/Lat) columns into a point shapefile, .gpkg, or .gdb feature class
    Xy2shp {
        /// Input CSV file path
        input: PathBuf,
        /// Column name for X / Longitude (default: lon)
        #[arg(long, default_value = "lon")]
        x_field: String,
        /// Column name for Y / Latitude (default: lat)
        #[arg(long, default_value = "lat")]
        y_field: String,
        /// Coordinate system EPSG code (default: 4326 WGS84)
        #[arg(long, default_value_t = 4326)]
        epsg: u32,
        /// Output point shapefile (.shp), .gpkg, or .gdb feature class path
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Batch convert vector dataset(s) to another format: shp, gpkg, geojson, kml, or fgb
    Convert {
        /// Input file, folder, or .gdb
        input: PathBuf,
        /// Target format: shp, gpkg, geojson, kml, or fgb
        #[arg(long)]
        to: String,
        /// Output file or directory
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Inspect unique attribute values, category counts, and numeric/raster statistics (min/max/mean/std)
    Values {
        /// Input shapefile, raster, .gdb feature class, folder, or .gdb
        input: PathBuf,
        /// Specific attribute field name (omit to summarize all fields / raster bands)
        #[arg(long)]
        field: Option<String>,
        /// Maximum unique values returned per field (default: 50)
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Reclassify/score an attribute field into a new score or class field (categories or numeric ranges)
    Classify {
        /// Input shapefile or .gdb feature class
        input: PathBuf,
        /// Source field name to read values from
        #[arg(long)]
        field: String,
        /// Output field name to create/update (e.g. SKOR_LERENG or KELAS_RAWAN)
        #[arg(long)]
        out_field: String,
        /// Semicolon-separated mapping rules, e.g. "Hutan=1;Sawah=3;Permukiman=5" or "<=8:1;8-15:2;>15:3"
        #[arg(long)]
        rules: String,
        /// Output field type: LONG, DOUBLE, or TEXT (auto-detected from rules if omitted)
        #[arg(long)]
        field_type: Option<String>,
        /// Optional fallback value when a row does not match any rule
        #[arg(long)]
        default: Option<String>,
    },
    /// Add/calculate a field using a safe Python math expression (e.g. "0.4 * SKOR_A + 0.6 * SKOR_B")
    CalcField {
        /// Input shapefile or .gdb feature class
        input: PathBuf,
        /// Output field name to create/update
        #[arg(long)]
        field: String,
        /// Expression referencing existing fields (e.g. "0.4 * SKOR_LERENG + 0.3 * SKOR_TANAH + 0.3 * SKOR_HUJAN")
        #[arg(long)]
        expr: String,
        /// Output field type: DOUBLE, LONG, or TEXT (default: DOUBLE)
        #[arg(long, default_value = "DOUBLE")]
        field_type: String,
    },
    /// Overlay (Union) multiple polygon layers or all polygon layers in a folder/.gdb into one dataset
    Union {
        /// Input polygon files (2 or more) OR a single folder / .gdb containing polygon layers
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Output union shapefile or .gdb feature class
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Generate a ready-to-publish class area/count summary table (Markdown, CSV, HTML, or JSON) — 100% native Rust, zero ArcGIS needed!
    Summary {
        /// Input shapefile (.shp) or GeoJSON (.geojson)
        input: PathBuf,
        /// Attribute field to group by (e.g. KELAS, TUTUPAN, KECAMATAN)
        #[arg(long)]
        group_by: String,
        /// Optional numeric area/value field to sum (auto-detects AREA_HA / LUAS_HA / AREA_KM2 if omitted)
        #[arg(long)]
        area_field: Option<String>,
        /// Optional output file path (.md, .csv, .html, or .json)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print JSON summary to stdout
        #[arg(long)]
        json: bool,
    },
    /// Filter vector features by SQL WHERE clause and export (ArcGIS Pro, ArcMap, or GDAL)
    Select {
        /// Input shapefile, GeoJSON, .gpkg, or .gdb feature class
        input: PathBuf,
        /// SQL WHERE expression (e.g. "WADMKK = 'Semarang'" or "AREA_HA > 100")
        #[arg(long = "where")]
        where_clause: String,
        /// Output filtered dataset path
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Export attribute table of any vector dataset (.shp, .geojson, .gpkg, .gdb) to UTF-8 CSV
    ExportTable {
        /// Input shapefile, GeoJSON, .gpkg, or .gdb feature class
        input: PathBuf,
        /// Output .csv file path
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Strip Z and M dimensions (Drop Z/M) from 3D/M-enabled shapefiles (common on RBI BIG datasets)
    #[command(name = "flatten-2d", alias = "flatten2d")]
    Flatten2d {
        /// Input vector file or folder
        input: PathBuf,
        /// Output 2D vector file or directory
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Define/assign missing CRS (.prj) metadata without reprojecting coordinates
    DefineCrs {
        /// Input shapefile or .gdb feature class missing a CRS
        input: PathBuf,
        /// EPSG code to assign (e.g. 4326 or 32749)
        #[arg(long)]
        epsg: u32,
    },
    /// Split one vector dataset into separate files per unique attribute value (e.g. per kecamatan/desa)
    Split {
        /// Input shapefile, GeoJSON, or .gdb feature class
        input: PathBuf,
        /// Attribute field to split by (e.g. KECAMATAN, WADMKK)
        #[arg(long)]
        field: String,
        /// Output directory for split shapefiles
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Remove overlay junk fields (FID_*, ORIG_FID, Shape_Le_*, OBJECTID_*) or keep only specified fields
    CleanFields {
        /// Input shapefile or .gdb feature class (modified in-place)
        input: PathBuf,
        /// Comma-separated field names to KEEP (drops all other non-required fields)
        #[arg(long)]
        keep: Option<String>,
        /// Comma-separated field names to DROP explicitly (if omitted alongside --keep, drops standard overlay junk)
        #[arg(long)]
        drop: Option<String>,
    },
    /// Convert multipart geometries into singlepart features (Multipart-to-Singlepart)
    Explode {
        /// Input shapefile, GeoJSON, .gpkg, or .gdb feature class
        input: PathBuf,
        /// Output singlepart dataset path
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Create point centroids from polygon or line features (works on all ArcGIS licenses)
    Centroid {
        /// Input polygon/line shapefile or .gdb feature class
        input: PathBuf,
        /// Output point shapefile or .gdb feature class
        #[arg(short, long)]
        out: PathBuf,
        /// Force centroid point to lie strictly inside each polygon
        #[arg(long)]
        inside: bool,
    },
    /// Permanently join attributes from a CSV table onto a vector layer by matching key fields
    Join {
        /// Input shapefile or .gdb feature class
        input: PathBuf,
        /// CSV table file containing attributes to join
        #[arg(long)]
        table: PathBuf,
        /// Key field name in the input vector layer (e.g. KODE_DESA, NAMOBJ)
        #[arg(long)]
        in_field: String,
        /// Matching key column name in the CSV table
        #[arg(long)]
        join_field: String,
        /// Output shapefile or .gdb feature class with joined attributes
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Create concentric multi-ring buffers around features (e.g. --dists "500,1000,2000")
    MultiBuffer {
        /// Input shapefile or .gdb feature class
        input: PathBuf,
        /// Comma-separated ring distances (e.g. "500,1000,2000")
        #[arg(long)]
        dists: String,
        /// Distance unit: Meters (default), Kilometers, Feet, Miles
        #[arg(long, default_value = "Meters")]
        unit: String,
        /// Output multi-ring buffer shapefile or .gdb feature class
        #[arg(short, long)]
        out: PathBuf,
        /// Dissolve option: ALL (non-overlapping rings, default) or NONE
        #[arg(long, default_value = "ALL")]
        dissolve: String,
    },
    /// Generate Thiessen (Voronoi) polygons from point features (e.g. rainfall stations / fasilitas)
    Thiessen {
        /// Input point shapefile or .gdb feature class
        input: PathBuf,
        /// Output Thiessen polygon shapefile or .gdb feature class
        #[arg(short, long)]
        out: PathBuf,
        /// Optional extent/boundary polygon layer to bound the Thiessen polygons
        #[arg(long)]
        extent: Option<PathBuf>,
    },
    /// Compute nearest distance (NEAR_FID, NEAR_DIST) from each feature to a target layer (works on all licenses)
    Near {
        /// Input shapefile or .gdb feature class (modified in-place with NEAR_FID & NEAR_DIST)
        input: PathBuf,
        /// Target near layer (e.g. rivers, roads, health facilities)
        #[arg(long = "near")]
        near_layer: PathBuf,
        /// Optional search radius (e.g. "5000 Meters")
        #[arg(long)]
        search_radius: Option<String>,
    },
    /// Eliminate tiny sliver polygons below a minimum area (m2) by merging into longest-border neighbor
    Eliminate {
        /// Input polygon shapefile or .gdb feature class
        input: PathBuf,
        /// Minimum polygon area threshold in square meters (e.g. 100.0)
        #[arg(long)]
        min_area: f64,
        /// Output cleaned polygon shapefile or .gdb feature class
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Remove exact duplicate geometries from a vector dataset (works on all licenses)
    DeleteDuplicates {
        /// Input shapefile or .gdb feature class
        input: PathBuf,
        /// Output deduplicated shapefile or .gdb feature class
        #[arg(short, long)]
        out: PathBuf,
        /// Optional XY tolerance (e.g. "0.01 Meters")
        #[arg(long)]
        tolerance: Option<String>,
    },
    /// Land cover / attribute change detection between T1 and T2 polygon layers (transition matrix + polygon shapefile)
    Change {
        /// Earlier period (T1) polygon layer (.shp or .gdb feature class)
        t1: PathBuf,
        /// Later period (T2) polygon layer (.shp or .gdb feature class)
        t2: PathBuf,
        /// Class attribute field name in T1 (e.g. TUTUPAN_18, KELAS)
        #[arg(long)]
        field_t1: String,
        /// Class attribute field name in T2 (defaults to --field-t1 when omitted)
        #[arg(long)]
        field_t2: Option<String>,
        /// Output change polygon dataset (.shp or .gdb feature class) with KLAS_T1, KLAS_T2, PERUBAHAN, AREA_HA
        #[arg(short, long)]
        out: PathBuf,
        /// Optional transition area matrix export (.md, .csv, .html, or .json)
        #[arg(long)]
        table: Option<PathBuf>,
        /// Print JSON transition matrix to stdout
        #[arg(long)]
        json: bool,
    },
    /// Hazard exposure & economic loss estimation: overlay hazard zones against assets (buildings, cropland, roads)
    Exposure {
        /// Hazard polygon layer (.shp or .gdb feature class)
        hazard: PathBuf,
        /// Exposed assets layer (polygons, polylines, or points — e.g. buildings, cropland, roads)
        #[arg(long)]
        assets: PathBuf,
        /// Hazard class attribute field in the hazard layer (e.g. KELAS_RWN, LEVEL_M)
        #[arg(long)]
        hazard_field: String,
        /// Optional asset category field in the assets layer for cross-tabulation (e.g. JENIS, TIPE_BGN)
        #[arg(long)]
        asset_field: Option<String>,
        /// Optional numeric economic value field on the assets layer (e.g. NILAI_RP)
        #[arg(long)]
        value_field: Option<String>,
        /// Optional flat economic value per unit (per feature for points, per km for lines, per ha for polygons)
        #[arg(long)]
        unit_value: Option<f64>,
        /// Optional damage ratio per hazard class e.g. "Rendah=0.1,Sedang=0.4,Tinggi=0.8" (values 0..1). Every class in the hazard layer must be listed; without it no loss is estimated, only the exposed value
        #[arg(long)]
        damage_ratios: Option<String>,
        /// Output intersected exposed-assets layer (.shp or .gdb) with HAZ_CLASS, ASSET_CAT, EXP_QTY, plus EXP_VALUE (with a value) and DMG_RATIO, EST_LOSS (with --damage-ratios)
        #[arg(short, long)]
        out: PathBuf,
        /// Optional summary report output (.md, .csv, .html, or .json)
        #[arg(long)]
        table: Option<PathBuf>,
        /// Print JSON exposure & loss summary to stdout
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Default, Serialize)]
struct GpPayload {
    action: String,
    input: String,
    out: Option<String>,
    epsg: Option<u32>,
    aoi: Option<String>,
    dist: Option<String>,
    dissolve: Option<bool>,
    field: Option<String>,
    unit: Option<String>,
    include_rasters: Option<bool>,
    overlay: Option<String>,
    match_option: Option<String>,
    tool: Option<String>,
    args: Option<Vec<String>>,
    x_field: Option<String>,
    y_field: Option<String>,
    target_format: Option<String>,
    out_field: Option<String>,
    rules: Option<String>,
    expr: Option<String>,
    field_type: Option<String>,
    default_value: Option<String>,
    limit: Option<usize>,
    inputs: Option<Vec<String>>,
    json: Option<bool>,
    where_clause: Option<String>,
    keep_fields: Option<String>,
    drop_fields: Option<String>,
    inside: Option<bool>,
    table: Option<String>,
    in_field: Option<String>,
    join_field: Option<String>,
    dists: Option<String>,
    dissolve_option: Option<String>,
    extent: Option<String>,
    near_layer: Option<String>,
    search_radius: Option<String>,
    min_area: Option<f64>,
    tolerance: Option<String>,
    unit_value: Option<f64>,
    damage_ratios: Option<String>,
    cwd: Option<String>,
}

fn is_geojson_path(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("geojson"))
        .unwrap_or(false)
}

fn should_prefer_gdal_for_geojson(cmd: &GpCommand) -> bool {
    match cmd {
        GpCommand::Info { input, .. }
        | GpCommand::Project { input, .. }
        | GpCommand::Merge { input, .. }
        | GpCommand::Select { input, .. }
        | GpCommand::Flatten2d { input, .. }
        | GpCommand::DefineCrs { input, .. }
        | GpCommand::Split { input, .. }
        | GpCommand::Explode { input, .. } => is_geojson_path(input),
        GpCommand::Clip { input, aoi, .. } => is_geojson_path(input) || is_geojson_path(aoi),
        GpCommand::Convert { input, to, .. } => {
            is_geojson_path(input) || to.eq_ignore_ascii_case("geojson")
        }
        _ => false,
    }
}

/// Layer-1 Preflight of `gp` commands: input bundles, fields and output locks, every problem
/// reported in one error (C4).
fn preflight(cmd: &GpCommand) -> Result<()> {
    let mut is = Issues::default();
    match cmd {
        GpCommand::Project { input, out, .. }
        | GpCommand::Clip { input, out, .. }
        | GpCommand::Buffer { input, out, .. }
        | GpCommand::Intersect { input, out, .. }
        | GpCommand::Erase { input, out, .. }
        | GpCommand::SpatialJoin { input, out, .. }
        | GpCommand::Convert { input, out, .. }
        | GpCommand::Select { input, out, .. }
        | GpCommand::Flatten2d { input, out }
        | GpCommand::Explode { input, out }
        | GpCommand::Centroid { input, out, .. }
        | GpCommand::MultiBuffer { input, out, .. }
        | GpCommand::Thiessen { input, out, .. }
        | GpCommand::Eliminate { input, out, .. }
        | GpCommand::DeleteDuplicates { input, out, .. } => {
            is.check(check_shapefile_bundle(input));
            is.check(check_output_not_locked(out));
        }
        GpCommand::Dissolve { input, field, out } | GpCommand::Split { input, field, out } => {
            is.check(check_shapefile_bundle(input));
            is.check(check_fields_exist_native(input, field));
            is.check(check_output_not_locked(out));
        }
        GpCommand::Classify { input, field, .. } => {
            is.check(check_shapefile_bundle(input));
            is.check(check_fields_exist_native(input, field));
        }
        GpCommand::Join {
            input,
            in_field,
            out,
            ..
        } => {
            is.check(check_shapefile_bundle(input));
            is.check(check_fields_exist_native(input, in_field));
            is.check(check_output_not_locked(out));
        }
        GpCommand::Change {
            t1,
            t2,
            field_t1,
            field_t2,
            out,
            ..
        } => {
            is.check(check_shapefile_bundle(t1));
            is.check(check_shapefile_bundle(t2));
            is.check(check_fields_exist_native(t1, field_t1));
            let f2 = field_t2.as_deref().unwrap_or(field_t1.as_str());
            is.check(check_fields_exist_native(t2, f2));
            is.check(check_output_not_locked(out));
        }
        GpCommand::Exposure {
            hazard,
            assets,
            hazard_field,
            asset_field,
            value_field,
            unit_value,
            damage_ratios,
            out,
            ..
        } => {
            is.check(check_shapefile_bundle(hazard));
            is.check(check_shapefile_bundle(assets));
            is.check(check_fields_exist_native(hazard, hazard_field));
            if let Some(af) = asset_field.as_deref() {
                is.check(check_fields_exist_native(assets, af));
            }
            if let Some(vf) = value_field.as_deref() {
                is.check(check_fields_exist_native(assets, vf));
            }
            is.check(check_exposure_values(*unit_value, damage_ratios.as_deref()));
            is.check(check_output_not_locked(out));
        }
        GpCommand::Info { input, .. }
        | GpCommand::Repair { input }
        | GpCommand::CalcGeom { input, .. }
        | GpCommand::Values { input, .. }
        | GpCommand::CalcField { input, .. }
        | GpCommand::DefineCrs { input, .. }
        | GpCommand::CleanFields { input, .. }
        | GpCommand::Near { input, .. } => {
            is.check(check_shapefile_bundle(input));
        }
        _ => {}
    }
    is.finish()
}

/// `gp exposure`: --unit-value and --damage-ratios are valid numbers.
fn check_exposure_values(unit_value: Option<f64>, damage_ratios: Option<&str>) -> Result<()> {
    if let Some(uv) = unit_value {
        if !uv.is_finite() || uv < 0.0 {
            bail!("--unit-value must be finite and >= 0.");
        }
    }
    if let Some(dr) = damage_ratios {
        for tok in dr.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let Some((_, rhs)) = tok.split_once('=') else {
                bail!("Invalid --damage-ratios entry '{tok}'. Expected 'Class=0.5'.");
            };
            let r: f64 = rhs.trim().parse().map_err(|_| {
                anyhow::anyhow!("Invalid numeric damage ratio in '{tok}' (expected 0.0..=1.0).")
            })?;
            if !r.is_finite() || !(0.0..=1.0).contains(&r) {
                bail!("Damage ratio in '{tok}' must be between 0.0 and 1.0.");
            }
        }
    }
    Ok(())
}

pub fn run(
    cmd: GpCommand,
    override_propy: Option<&Path>,
    cfg: &GeokitConfig,
    backend: EngineBackend,
) -> Result<()> {
    // S5: also enforced here so a `pipeline run` step started by MCP cannot bypass it.
    if crate::commands::mcp::running_under_mcp() {
        match &cmd {
            GpCommand::Run { tool, .. } => {
                crate::commands::mcp::check_gp_tool_for_agent(tool).map_err(anyhow::Error::msg)?
            }
            GpCommand::ModelInfo { toolbox, .. } | GpCommand::ModelRun { toolbox, .. } => {
                crate::commands::mcp::check_toolbox_for_agent(toolbox)
                    .map_err(anyhow::Error::msg)?
            }
            _ => {}
        }
    }
    if let GpCommand::ModelInfo { toolbox, .. } | GpCommand::ModelRun { toolbox, .. } = &cmd {
        check_model_toolbox(toolbox)?;
    }
    if let GpCommand::ModelRun { tool, params, .. } = &cmd {
        check_model_params(tool, params)?;
    }
    // Layer-1 Preflight (fast native checks before spawning Python/GDAL), all problems at once.
    preflight(&cmd)?;

    // 100% native Rust summary runs in milliseconds without ArcGIS or GDAL!
    if let GpCommand::Summary {
        input,
        group_by,
        area_field,
        out,
        json: as_json,
    } = cmd
    {
        return run_native_summary(
            &input,
            &group_by,
            area_field.as_deref(),
            out.as_deref(),
            as_json,
        );
    }

    // Native fast-path for `export-table` on .shp / .geojson (zero ArcGIS/GDAL needed!)
    if let GpCommand::ExportTable { ref input, ref out } = cmd {
        let ext = input
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "shp" | "geojson" | "json") && input.is_file() {
            return run_native_export_table(input, out);
        }
    }

    let mut resolved =
        resolve_backend(backend, override_propy, cfg.arcgis.arcmap_python.as_deref());
    // ArcGIS Pro/ArcMap cannot read raw .geojson directly in many GP tools (ERROR 000732);
    // in Auto mode prefer GDAL natively whenever GDAL is available and supports the command.
    if backend == EngineBackend::Auto
        && resolved != ResolvedBackend::Gdal
        && should_prefer_gdal_for_geojson(&cmd)
        && detect_gdal().is_available()
    {
        resolved = ResolvedBackend::Gdal;
    }
    if resolved == ResolvedBackend::Gdal {
        let gdal = detect_gdal();
        if !gdal.is_available() {
            bail!(
                "GDAL (ogr2ogr) was not found. Install GDAL/QGIS or switch to `--engine arcgis`."
            );
        }
        return match cmd {
            GpCommand::Info { input, .. } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_info(&gdal, &input)
            }
            GpCommand::Project { input, epsg, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                let target_epsg = epsg.or(cfg.defaults.epsg).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Missing --epsg code (and no `defaults.epsg` set in geokit.toml)."
                    )
                })?;
                gdal_project(&gdal, &input, target_epsg, &out)
            }
            GpCommand::Clip { input, aoi, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                if !aoi.exists() {
                    bail!("AOI path does not exist: {}", aoi.display());
                }
                gdal_clip(&gdal, &input, &aoi, &out)
            }
            GpCommand::Merge { input, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_merge(&gdal, &input, &out)
            }
            GpCommand::Pack { input, out, .. } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_pack_gpkg(&gdal, &input, &out)
            }
            GpCommand::Unpack { input, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_unpack(&gdal, &input, &out)
            }
            GpCommand::Xy2shp {
                input,
                x_field,
                y_field,
                epsg,
                out,
            } => {
                if !input.is_file() {
                    bail!("Input CSV file does not exist: {}", input.display());
                }
                let dms_tmp = crate::gis::preprocess_dms_csv(&input, &x_field, &y_field)?;
                let eff_csv = dms_tmp.as_ref().map(|t| t.path()).unwrap_or(&input);
                gdal_xy2shp(&gdal, eff_csv, &x_field, &y_field, epsg, &out)
            }
            GpCommand::Convert { input, to, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_convert(&gdal, &input, &to, &out)
            }
            GpCommand::Select {
                input,
                where_clause,
                out,
            } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_select(&gdal, &input, &where_clause, &out)
            }
            GpCommand::ExportTable { input, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_export_table(&gdal, &input, &out)
            }
            GpCommand::Flatten2d { input, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_flatten_2d(&gdal, &input, &out)
            }
            GpCommand::DefineCrs { input, epsg } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_define_crs(&gdal, &input, epsg)
            }
            GpCommand::Split { input, field, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_split(&gdal, &input, &field, &out)
            }
            GpCommand::Explode { input, out } => {
                if !input.exists() {
                    bail!("Input path does not exist: {}", input.display());
                }
                gdal_explode(&gdal, &input, &out)
            }
            _ => bail!(
                "This subcommand currently requires the ArcGIS Pro / ArcMap backend (`--engine arcgis` or `--engine arcmap`).\n\
                 GDAL backend supports: info, project, clip, merge, pack (.gpkg), unpack, xy2shp, convert, select, export-table, flatten-2d, define-crs, split, explode."
            ),
        };
    }

    let mut _dms_guard: Option<tempfile::NamedTempFile> = None;

    let payload = match cmd {
        GpCommand::Info { input, json } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "info".into(),
                input: abs_string(&input),
                json: Some(json),
                ..Default::default()
            }
        }
        GpCommand::Project { input, epsg, out } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            let target_epsg = epsg.or(cfg.defaults.epsg).ok_or_else(|| {
                anyhow::anyhow!("Missing --epsg code (and no `defaults.epsg` set in geokit.toml).")
            })?;
            GpPayload {
                action: "project".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                epsg: Some(target_epsg),
                ..Default::default()
            }
        }
        GpCommand::Clip { input, aoi, out } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            if !aoi.exists() {
                bail!("AOI path does not exist: {}", aoi.display());
            }
            GpPayload {
                action: "clip".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                aoi: Some(abs_string(&aoi)),
                ..Default::default()
            }
        }
        GpCommand::Merge { input, out } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "merge".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::Pack {
            input,
            out,
            include_rasters,
        } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "pack".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                include_rasters: Some(include_rasters),
                ..Default::default()
            }
        }
        GpCommand::Unpack { input, out } => {
            if !input.exists() {
                bail!("Input .gdb does not exist: {}", input.display());
            }
            GpPayload {
                action: "unpack".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::Repair { input } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "repair".into(),
                input: abs_string(&input),
                ..Default::default()
            }
        }
        GpCommand::Buffer {
            input,
            dist,
            out,
            dissolve,
        } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "buffer".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                dist: Some(dist),
                dissolve: Some(dissolve),
                ..Default::default()
            }
        }
        GpCommand::Dissolve { input, field, out } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "dissolve".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                field: Some(field),
                ..Default::default()
            }
        }
        GpCommand::CalcGeom { input, unit, field } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "calc_geom".into(),
                input: abs_string(&input),
                field,
                unit,
                ..Default::default()
            }
        }
        GpCommand::Intersect { input, with, out } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            if !with.exists() {
                bail!("Overlay path does not exist: {}", with.display());
            }
            GpPayload {
                action: "intersect".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                overlay: Some(abs_string(&with)),
                ..Default::default()
            }
        }
        GpCommand::Erase { input, mask, out } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            if !mask.exists() {
                bail!("Mask path does not exist: {}", mask.display());
            }
            GpPayload {
                action: "erase".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                overlay: Some(abs_string(&mask)),
                ..Default::default()
            }
        }
        GpCommand::SpatialJoin {
            input,
            join,
            out,
            match_option,
        } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            if !join.exists() {
                bail!("Join layer path does not exist: {}", join.display());
            }
            GpPayload {
                action: "spatial_join".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                overlay: Some(abs_string(&join)),
                match_option: Some(match_option),
                ..Default::default()
            }
        }
        GpCommand::Tools { pattern, json } => GpPayload {
            action: "gp_tools".into(),
            input: pattern,
            json: Some(json),
            ..Default::default()
        },
        GpCommand::ToolUsage { tool } => GpPayload {
            action: "gp_tool_usage".into(),
            tool: Some(tool),
            ..Default::default()
        },
        GpCommand::Run { tool, args } => GpPayload {
            action: "gp_run".into(),
            tool: Some(tool),
            args: Some(args),
            cwd: std::env::current_dir().ok().map(|p| abs_string(&p)),
            ..Default::default()
        },
        GpCommand::ModelInfo {
            toolbox,
            tool,
            json,
        } => GpPayload {
            action: "gp_model_info".into(),
            input: abs_string(&toolbox),
            tool,
            json: Some(json),
            ..Default::default()
        },
        GpCommand::ModelRun {
            toolbox,
            tool,
            params,
        } => GpPayload {
            action: "gp_model_run".into(),
            input: abs_string(&toolbox),
            tool: Some(tool),
            args: Some(params),
            cwd: std::env::current_dir().ok().map(|p| abs_string(&p)),
            ..Default::default()
        },
        GpCommand::Xy2shp {
            input,
            x_field,
            y_field,
            epsg,
            out,
        } => {
            if !input.is_file() {
                bail!("Input CSV file does not exist: {}", input.display());
            }
            _dms_guard = crate::gis::preprocess_dms_csv(&input, &x_field, &y_field)?;
            let eff_csv = _dms_guard.as_ref().map(|t| t.path()).unwrap_or(&input);
            GpPayload {
                action: "xy2shp".into(),
                input: abs_string(eff_csv),
                out: Some(abs_string(&out)),
                epsg: Some(epsg),
                x_field: Some(x_field),
                y_field: Some(y_field),
                ..Default::default()
            }
        }
        GpCommand::Convert { input, to, out } => {
            if !input.exists() {
                bail!("Input path does not exist: {}", input.display());
            }
            // Prefer GDAL if available for formats like fgb/kml or GPX/KMZ inputs
            let fmt = to.to_ascii_lowercase();
            let src_ext = input
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(fmt.as_str(), "fgb" | "kml")
                || matches!(src_ext.as_str(), "gpx" | "kmz" | "geojson")
            {
                let gdal = detect_gdal();
                if gdal.is_available() {
                    return gdal_convert(&gdal, &input, &fmt, &out);
                }
            }
            GpPayload {
                action: "convert".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                target_format: Some(fmt),
                ..Default::default()
            }
        }
        GpCommand::Values {
            input,
            field,
            limit,
            json,
        } => {
            let is_gdb_fc = input.ancestors().skip(1).any(|a| {
                a.is_dir()
                    && a.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("gdb"))
                        .unwrap_or(false)
            });
            if !input.exists() && !is_gdb_fc {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "values".into(),
                input: abs_string(&input),
                field,
                limit: Some(limit),
                json: Some(json),
                ..Default::default()
            }
        }
        GpCommand::Classify {
            input,
            field,
            out_field,
            rules,
            field_type,
            default,
        } => {
            let is_gdb_fc = input.ancestors().skip(1).any(|a| {
                a.is_dir()
                    && a.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("gdb"))
                        .unwrap_or(false)
            });
            if !input.exists() && !is_gdb_fc {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "classify".into(),
                input: abs_string(&input),
                field: Some(field),
                out_field: Some(out_field),
                rules: Some(rules),
                field_type,
                default_value: default,
                ..Default::default()
            }
        }
        GpCommand::CalcField {
            input,
            field,
            expr,
            field_type,
        } => {
            let is_gdb_fc = input.ancestors().skip(1).any(|a| {
                a.is_dir()
                    && a.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("gdb"))
                        .unwrap_or(false)
            });
            if !input.exists() && !is_gdb_fc {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "calc_field".into(),
                input: abs_string(&input),
                field: Some(field),
                expr: Some(expr),
                field_type: Some(field_type),
                ..Default::default()
            }
        }
        GpCommand::Union { inputs, out } => {
            let mut abs_inputs = Vec::new();
            for p in &inputs {
                let is_gdb_fc = p.ancestors().skip(1).any(|a| {
                    a.is_dir()
                        && a.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.eq_ignore_ascii_case("gdb"))
                            .unwrap_or(false)
                });
                if !p.exists() && !is_gdb_fc {
                    bail!("Input path does not exist: {}", p.display());
                }
                abs_inputs.push(abs_string(p));
            }
            GpPayload {
                action: "union".into(),
                input: abs_inputs[0].clone(),
                inputs: Some(abs_inputs),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::Select {
            input,
            where_clause,
            out,
        } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "select".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                where_clause: Some(where_clause),
                ..Default::default()
            }
        }
        GpCommand::ExportTable { input, out } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "export_table".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::Flatten2d { input, out } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "flatten_2d".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::DefineCrs { input, epsg } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "define_crs".into(),
                input: abs_string(&input),
                epsg: Some(epsg),
                ..Default::default()
            }
        }
        GpCommand::Split { input, field, out } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "split".into(),
                input: abs_string(&input),
                field: Some(field),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::CleanFields { input, keep, drop } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "clean_fields".into(),
                input: abs_string(&input),
                keep_fields: keep,
                drop_fields: drop,
                ..Default::default()
            }
        }
        GpCommand::Explode { input, out } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "explode".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::Centroid { input, out, inside } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "centroid".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                inside: Some(inside),
                ..Default::default()
            }
        }
        GpCommand::Join {
            input,
            table,
            in_field,
            join_field,
            out,
        } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            if !table.is_file() {
                bail!("Join table CSV does not exist: {}", table.display());
            }
            GpPayload {
                action: "join".into(),
                input: abs_string(&input),
                table: Some(abs_string(&table)),
                in_field: Some(in_field),
                join_field: Some(join_field),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::MultiBuffer {
            input,
            dists,
            unit,
            out,
            dissolve,
        } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "multi_buffer".into(),
                input: abs_string(&input),
                dists: Some(dists),
                unit: Some(unit),
                dissolve_option: Some(dissolve),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::Thiessen { input, out, extent } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            if let Some(ref ext) = extent {
                if !ext.exists() && !is_gdb_member(ext) {
                    bail!("Extent layer does not exist: {}", ext.display());
                }
            }
            GpPayload {
                action: "thiessen".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                extent: extent.as_deref().map(abs_string),
                ..Default::default()
            }
        }
        GpCommand::Near {
            input,
            near_layer,
            search_radius,
        } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            if !near_layer.exists() && !is_gdb_member(&near_layer) {
                bail!("Near layer does not exist: {}", near_layer.display());
            }
            GpPayload {
                action: "near".into(),
                input: abs_string(&input),
                near_layer: Some(abs_string(&near_layer)),
                search_radius,
                ..Default::default()
            }
        }
        GpCommand::Eliminate {
            input,
            min_area,
            out,
        } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            if !min_area.is_finite() || min_area <= 0.0 {
                bail!("--min-area must be a positive finite number in m2.");
            }
            GpPayload {
                action: "eliminate".into(),
                input: abs_string(&input),
                min_area: Some(min_area),
                out: Some(abs_string(&out)),
                ..Default::default()
            }
        }
        GpCommand::DeleteDuplicates {
            input,
            out,
            tolerance,
        } => {
            if !input.exists() && !is_gdb_member(&input) {
                bail!("Input path does not exist: {}", input.display());
            }
            GpPayload {
                action: "delete_duplicates".into(),
                input: abs_string(&input),
                out: Some(abs_string(&out)),
                tolerance,
                ..Default::default()
            }
        }
        GpCommand::Change {
            t1,
            t2,
            field_t1,
            field_t2,
            out,
            table,
            json,
        } => {
            if !t1.exists() && !is_gdb_member(&t1) {
                bail!("T1 input path does not exist: {}", t1.display());
            }
            if !t2.exists() && !is_gdb_member(&t2) {
                bail!("T2 input path does not exist: {}", t2.display());
            }
            let f2 = field_t2.unwrap_or_else(|| field_t1.clone());
            GpPayload {
                action: "change".into(),
                input: abs_string(&t1),
                overlay: Some(abs_string(&t2)),
                in_field: Some(field_t1),
                join_field: Some(f2),
                out: Some(abs_string(&out)),
                table: table.map(|p| abs_string(&p)),
                json: Some(json),
                ..Default::default()
            }
        }
        GpCommand::Exposure {
            hazard,
            assets,
            hazard_field,
            asset_field,
            value_field,
            unit_value,
            damage_ratios,
            out,
            table,
            json,
        } => {
            if !hazard.exists() && !is_gdb_member(&hazard) {
                bail!("Hazard layer does not exist: {}", hazard.display());
            }
            if !assets.exists() && !is_gdb_member(&assets) {
                bail!("Assets layer does not exist: {}", assets.display());
            }
            GpPayload {
                action: "exposure".into(),
                input: abs_string(&hazard),
                overlay: Some(abs_string(&assets)),
                in_field: Some(hazard_field),
                join_field: asset_field,
                field: value_field,
                unit_value,
                damage_ratios,
                out: Some(abs_string(&out)),
                table: table.map(|p| abs_string(&p)),
                json: Some(json),
                ..Default::default()
            }
        }
        GpCommand::Summary { .. } => unreachable!(),
    };

    if resolved == ResolvedBackend::Arcmap {
        run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
    } else {
        run_arcpy_job(override_propy, &payload)
    }
}

/// `gp model-*`: a toolbox file ArcGIS can import.
pub(crate) fn check_model_toolbox(toolbox: &Path) -> Result<()> {
    let ext = toolbox
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "atbx" | "tbx" | "pyt") {
        bail!(
            "Toolbox must be a .atbx, .tbx or .pyt file: {}",
            toolbox.display()
        );
    }
    if !toolbox.is_file() {
        bail!("Toolbox not found: {}", toolbox.display());
    }
    Ok(())
}

/// `gp model-run`: a plain tool name and NAME=VALUE parameters, each name once.
pub(crate) fn check_model_params(tool: &str, params: &[String]) -> Result<()> {
    let plain = |s: &str| {
        let mut c = s.chars();
        c.next().is_some_and(|c| c.is_ascii_alphabetic())
            && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if !plain(tool) {
        bail!("Invalid tool name {tool:?}: use the name listed by `geokit gp model-info`.");
    }
    let mut seen = std::collections::HashSet::new();
    for p in params {
        let Some((name, value)) = p.split_once('=') else {
            bail!("Parameter must be NAME=VALUE: {p}");
        };
        let name = name.trim();
        if !plain(name) {
            bail!("Invalid parameter name {name:?} in {p:?}.");
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            bail!("Parameter '{name}' is given twice.");
        }
        let value = value.trim();
        if crate::gis::is_path_like_arg(value) {
            crate::gis::validate_within_workspace_root(Path::new(value))?;
        }
    }
    Ok(())
}

pub(crate) fn is_gdb_member(path: &Path) -> bool {
    path.ancestors().skip(1).any(|a| {
        a.is_dir()
            && a.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("gdb"))
                .unwrap_or(false)
    })
}

fn csv_escape_cell(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn run_native_export_table(input: &Path, out: &Path) -> Result<()> {
    crate::gis::validate_within_workspace_root(out)?;
    use colored::Colorize;
    use serde_json::Value;

    if out.exists() && !crate::engine::overwrite_enabled() {
        bail!(
            "Output already exists: '{}'. Pass --overwrite to replace it.",
            out.display()
        );
    }

    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let rows: Vec<serde_json::Map<String, Value>> = if ext == "shp" {
        let dbf = input.with_extension("dbf");
        if !dbf.is_file() {
            bail!("Missing .dbf attribute table for {}", input.display());
        }
        crate::gis::shp::read_dbf_records(&dbf)?
    } else {
        let raw = crate::gis::read_text_no_bom(input)?;
        let val: Value = serde_json::from_str(&raw)?;
        val.get("features")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f.get("properties").and_then(|p| p.as_object()).cloned())
                    .collect()
            })
            .unwrap_or_default()
    };

    if rows.is_empty() {
        bail!("No attribute records found in {}", input.display());
    }

    let mut cols: Vec<String> = Vec::new();
    for r in &rows {
        for k in r.keys() {
            if !cols.iter().any(|c| c == k) {
                cols.push(k.clone());
            }
        }
    }

    let mut csv_out = String::new();
    csv_out.push_str(
        &cols
            .iter()
            .map(|c| csv_escape_cell(c))
            .collect::<Vec<_>>()
            .join(","),
    );
    csv_out.push('\n');
    for r in &rows {
        let line: Vec<String> = cols
            .iter()
            .map(|c| match r.get(c) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => csv_escape_cell(s),
                Some(other) => csv_escape_cell(&other.to_string()),
            })
            .collect();
        csv_out.push_str(&line.join(","));
        csv_out.push('\n');
    }

    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(out, csv_out)?;
    println!(
        "{} Exported {} row(s) x {} col(s) -> {}",
        "[OK]".green().bold(),
        rows.len(),
        cols.len(),
        out.display()
    );
    Ok(())
}

fn run_native_summary(
    input: &Path,
    group_by: &str,
    area_field: Option<&str>,
    out: Option<&Path>,
    as_json: bool,
) -> Result<()> {
    use crate::gis::shp::read_dbf_records;
    use comfy_table::{presets::UTF8_FULL, Table};
    use serde_json::{json, Map, Value};
    use std::collections::BTreeMap;

    if let Some(o) = out {
        crate::gis::validate_within_workspace_root(o)?;
    }
    if !input.is_file() {
        bail!("Input dataset does not exist: {}", input.display());
    }
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let records: Vec<Map<String, Value>> = if ext == "shp" || ext == "dbf" {
        read_dbf_records(&input.with_extension("dbf"))?
    } else if ext == "geojson" || ext == "json" {
        let v: Value = serde_json::from_str(&crate::gis::read_text_no_bom(input)?)?;
        v.get("features")
            .and_then(|f| f.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f.get("properties").and_then(|p| p.as_object()).cloned())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        bail!("`geokit gp summary` supports .shp, .dbf, or .geojson files.");
    };

    if records.is_empty() {
        bail!("No records found in {}", input.display());
    }

    let first_keys: Vec<String> = records[0].keys().cloned().collect();
    let grp_key = first_keys
        .iter()
        .find(|k| k.eq_ignore_ascii_case(group_by))
        .cloned()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Field '{}' not found. Available fields: {}",
                group_by,
                first_keys.join(", ")
            )
        })?;

    let area_key = if let Some(af) = area_field {
        first_keys
            .iter()
            .find(|k| k.eq_ignore_ascii_case(af))
            .cloned()
    } else {
        ["AREA_HA", "LUAS_HA", "AREA_KM2", "AREA_M2", "LUAS", "AREA"]
            .iter()
            .find_map(|cand| {
                first_keys
                    .iter()
                    .find(|k| k.eq_ignore_ascii_case(cand))
                    .cloned()
            })
    };

    let mut groups: BTreeMap<String, (usize, f64)> = BTreeMap::new();
    for rec in &records {
        let label = match rec.get(&grp_key) {
            Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(Value::Number(n)) => n.to_string(),
            _ => "(Kosong)".to_string(),
        };
        let area = area_key
            .as_ref()
            .and_then(|ak| rec.get(ak))
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
            })
            .unwrap_or(0.0);
        let entry = groups.entry(label).or_insert((0, 0.0));
        entry.0 += 1;
        entry.1 += area;
    }

    let total_count: usize = groups.values().map(|(c, _)| *c).sum();
    let total_area: f64 = groups.values().map(|(_, a)| *a).sum();
    let has_area = area_key.is_some() && total_area > 0.0;
    let area_col_name = area_key.as_deref().unwrap_or("AREA");

    let mut rows_json = Vec::new();
    for (k, (cnt, area)) in &groups {
        let pct = if has_area {
            (*area / total_area) * 100.0
        } else if total_count > 0 {
            (*cnt as f64 / total_count as f64) * 100.0
        } else {
            0.0
        };
        rows_json.push(json!({
            "class": k,
            "count": cnt,
            "area": (area * 100.0).round() / 100.0,
            "percent": (pct * 100.0).round() / 100.0,
        }));
    }

    let summary_obj = json!({
        "dataset": input.file_name().and_then(|n| n.to_str()).unwrap_or(""),
        "group_by": grp_key,
        "area_field": area_key,
        "total_features": total_count,
        "total_area": (total_area * 100.0).round() / 100.0,
        "classes": rows_json,
    });

    if let Some(out_path) = out {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let oext = out_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("md")
            .to_ascii_lowercase();
        let content = if oext == "json" {
            serde_json::to_string_pretty(&summary_obj)?
        } else if oext == "csv" {
            let mut s = format!("{grp_key},Jumlah_Fitur,{area_col_name},Persen\n");
            for (k, (cnt, area)) in &groups {
                let pct = if has_area {
                    (*area / total_area) * 100.0
                } else {
                    (*cnt as f64 / total_count as f64) * 100.0
                };
                s.push_str(&format!(
                    "\"{}\",{},{:.2},{:.2}\n",
                    k.replace('"', "\"\""),
                    cnt,
                    area,
                    pct
                ));
            }
            s.push_str(&format!(
                "\"TOTAL\",{},{:.2},100.00\n",
                total_count, total_area
            ));
            s
        } else if oext == "html" {
            let esc = |s: &str| {
                s.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('"', "&quot;")
                    .replace('\'', "&#39;")
            };
            let grp_esc = esc(&grp_key);
            let area_esc = esc(area_col_name);
            let mut trs = String::new();
            for (k, (cnt, area)) in &groups {
                let pct = if has_area {
                    (*area / total_area) * 100.0
                } else {
                    (*cnt as f64 / total_count as f64) * 100.0
                };
                trs.push_str(&format!(
                    "<tr><td>{}</td><td style='text-align:right'>{}</td><td style='text-align:right'>{:.2}</td><td style='text-align:right'>{:.2}%</td></tr>\n",
                    esc(k),
                    cnt,
                    area,
                    pct
                ));
            }
            format!(
                "<!doctype html><html><head><meta charset='utf-8'><title>Rekap {grp_esc}</title><style>body{{font-family:Segoe UI,Arial,sans-serif;max-width:760px;margin:2rem auto;color:#1e293b}}table{{width:100%;border-collapse:collapse}}th,td{{border:1px solid #cbd5e1;padding:8px 12px}}th{{background:#0f172a;color:#fff}}tfoot td{{font-weight:700;background:#f1f5f9}}</style></head><body><h2>Rekapitulasi Kelas ({grp_esc})</h2><table><thead><tr><th>{grp_esc}</th><th>Fitur</th><th>{area_esc}</th><th>Persentase</th></tr></thead><tbody>{trs}</tbody><tfoot><tr><td>TOTAL</td><td style='text-align:right'>{total_count}</td><td style='text-align:right'>{total_area:.2}</td><td style='text-align:right'>100.00%</td></tr></tfoot></table></body></html>"
            )
        } else {
            let mut s = format!("| {grp_key} | Fitur | {area_col_name} | Persentase (%) |\n| :--- | ---: | ---: | ---: |\n");
            for (k, (cnt, area)) in &groups {
                let pct = if has_area {
                    (*area / total_area) * 100.0
                } else {
                    (*cnt as f64 / total_count as f64) * 100.0
                };
                s.push_str(&format!("| {k} | {cnt} | {area:.2} | {pct:.2}% |\n"));
            }
            s.push_str(&format!(
                "| **TOTAL** | **{total_count}** | **{total_area:.2}** | **100.00%** |\n"
            ));
            s
        };
        std::fs::write(out_path, content)?;
        if !as_json {
            println!("OK Exported summary table -> {}", out_path.display());
        }
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&summary_obj)?);
        return Ok(());
    }

    let mut table = Table::new();
    table.load_style(UTF8_FULL);
    table.set_header(vec![grp_key.as_str(), "Fitur", area_col_name, "Persen (%)"]);
    for (k, (cnt, area)) in &groups {
        let pct = if has_area {
            (*area / total_area) * 100.0
        } else {
            (*cnt as f64 / total_count as f64) * 100.0
        };
        table.add_row(vec![
            k.clone(),
            cnt.to_string(),
            format!("{area:.2}"),
            format!("{pct:.2}%"),
        ]);
    }
    table.add_row(vec![
        "TOTAL".into(),
        total_count.to_string(),
        format!("{total_area:.2}"),
        "100.00%".into(),
    ]);
    println!("{table}");
    Ok(())
}
