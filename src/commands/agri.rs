use anyhow::{bail, Context, Result};
use clap::Subcommand;
use colored::Colorize;
use comfy_table::{presets::UTF8_FULL, Cell, ContentArrangement, Table};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::engine::gdal::detect_gdal;
use crate::engine::preflight::check_shapefile_bundle;
use crate::gis::shp::{detect_crs_from_prj, read_geojson_wgs84, PrjCrs};

// ============================================================================
// Official Regulatory & Agronomic Constants (Verified Citations)
// ============================================================================

const CITATION_EUDR: &str =
    "Regulation (EU) 2023/1115 (EUDR) Art. 2(28) & EU TRACES NT GeoJSON Specification (cut-off 31 Dec 2020)";
const CITATION_BUFFER_ID: &str =
    "PP No. 38 Tahun 2011 tentang Sungai & Permen PUPR No. 28/PRT/M/2015";
const CITATION_PEAT_ID: &str =
    "PP No. 71 Tahun 2014 jo. PP No. 57 Tahun 2016 Pasal 9 (Fungsi Lindung Gambut >= 3 m) & Permentan No. 38 Tahun 2020 (ISPO)";
const CITATION_SLOPE_ID: &str =
    "Permentan No. 47/Permentan/OT.140/10/2006 (Pedoman Umum Budidaya Pertanian pada Lahan Pegunungan)";

#[derive(Debug, Clone, Copy)]
pub struct BufferPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub distance_m: f64,
    pub source: &'static str,
}

const BUFFER_PRESETS: &[BufferPreset] = &[
    BufferPreset {
        id: "sungai-besar",
        label: "Sempadan Sungai Besar (DAS > 500 km2, luar perkotaan)",
        distance_m: 100.0,
        source: CITATION_BUFFER_ID,
    },
    BufferPreset {
        id: "sungai-kecil",
        label: "Sempadan Sungai Kecil (DAS <= 500 km2, luar perkotaan)",
        distance_m: 50.0,
        source: CITATION_BUFFER_ID,
    },
    BufferPreset {
        id: "danau",
        label: "Sempadan Danau / Waduk (dari muka air tertinggi)",
        distance_m: 50.0,
        source: CITATION_BUFFER_ID,
    },
    BufferPreset {
        id: "mata-air",
        label: "Sempadan Mata Air (radius dari pusat mata air)",
        distance_m: 200.0,
        source: CITATION_BUFFER_ID,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlantingPattern {
    Triangle,
    Square,
}

impl PlantingPattern {
    pub fn as_str(&self) -> &'static str {
        match self {
            PlantingPattern::Triangle => "triangle",
            PlantingPattern::Square => "square",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            PlantingPattern::Triangle => "Segitiga sama sisi (equilateral triangle)",
            PlantingPattern::Square => "Persegi / persegi panjang (rectangular)",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CommodityPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub pattern: PlantingPattern,
    pub spacing_x_m: f64,
    pub spacing_y_m: f64,
    pub source: &'static str,
}

const COMMODITY_PRESETS: &[CommodityPreset] = &[
    CommodityPreset {
        id: "sawit",
        label: "Kelapa Sawit (Standar Umum)",
        pattern: PlantingPattern::Triangle,
        spacing_x_m: 9.0,
        spacing_y_m: 9.0,
        source: "PPKS / Ditjenbun (9,0 x 9,0 x 9,0 m segitiga sama sisi -> ~143 pokok/ha)",
    },
    CommodityPreset {
        id: "sawit-mineral",
        label: "Kelapa Sawit (Lahan Mineral)",
        pattern: PlantingPattern::Triangle,
        spacing_x_m: 9.2,
        spacing_y_m: 9.2,
        source: "PPKS (9,2 x 9,2 m segitiga sama sisi, antar baris 7,97 m -> ~136 pokok/ha)",
    },
    CommodityPreset {
        id: "sawit-gambut",
        label: "Kelapa Sawit (Lahan Gambut)",
        pattern: PlantingPattern::Triangle,
        spacing_x_m: 8.8,
        spacing_y_m: 8.8,
        source: "PPKS (8,8 x 8,8 m segitiga sama sisi, antar baris 7,62 m -> ~149 pokok/ha)",
    },
    CommodityPreset {
        id: "kopi-arabika",
        label: "Kopi Arabika (Tajuk Sedang / Sigararutang)",
        pattern: PlantingPattern::Square,
        spacing_x_m: 2.5,
        spacing_y_m: 2.0,
        source: "Puslitkoka / Ditjenbun (2,5 x 2,0 m -> 2.000 pokok/ha)",
    },
    CommodityPreset {
        id: "kopi-arabika-tinggi",
        label: "Kopi Arabika (Tajuk Tinggi / Gayo 1-2, S795)",
        pattern: PlantingPattern::Square,
        spacing_x_m: 2.5,
        spacing_y_m: 2.5,
        source: "Puslitkoka / Ditjenbun (2,5 x 2,5 m -> 1.600 pokok/ha)",
    },
    CommodityPreset {
        id: "kopi-robusta",
        label: "Kopi Robusta (Lahan Datar)",
        pattern: PlantingPattern::Square,
        spacing_x_m: 2.5,
        spacing_y_m: 2.5,
        source: "Puslitkoka / Ditjenbun (2,5 x 2,5 m -> 1.600 pokok/ha)",
    },
    CommodityPreset {
        id: "kopi-robusta-miring",
        label: "Kopi Robusta (Lahan Miring)",
        pattern: PlantingPattern::Square,
        spacing_x_m: 2.5,
        spacing_y_m: 3.0,
        source: "Puslitkoka / Ditjenbun (2,5 x 3,0 m -> 1.333 pokok/ha)",
    },
    CommodityPreset {
        id: "kakao",
        label: "Kakao (Standar)",
        pattern: PlantingPattern::Square,
        spacing_x_m: 3.0,
        spacing_y_m: 3.0,
        source: "Puslitkoka / Ditjenbun (3,0 x 3,0 m -> 1.111 pokok/ha)",
    },
    CommodityPreset {
        id: "karet",
        label: "Karet / Hevea brasiliensis (Standar)",
        pattern: PlantingPattern::Square,
        spacing_x_m: 6.0,
        spacing_y_m: 3.0,
        source: "Puslit Karet / Ditjenbun (6,0 x 3,0 m -> 556 pokok/ha)",
    },
    CommodityPreset {
        id: "karet-lebar",
        label: "Karet / Hevea brasiliensis (Jarak Lebar)",
        pattern: PlantingPattern::Square,
        spacing_x_m: 7.0,
        spacing_y_m: 3.0,
        source: "Puslit Karet / Ditjenbun (7,0 x 3,0 m -> 476 pokok/ha)",
    },
];

pub fn find_buffer_preset(name: &str) -> Result<BufferPreset> {
    let key = name.trim().to_ascii_lowercase();
    BUFFER_PRESETS
        .iter()
        .copied()
        .find(|p| p.id == key)
        .ok_or_else(|| {
            let names: Vec<&str> = BUFFER_PRESETS.iter().map(|p| p.id).collect();
            anyhow::anyhow!(
                "Unknown --buffer-preset '{}'. Valid official presets: {}",
                name,
                names.join(", ")
            )
        })
}

pub fn find_commodity_preset(name: &str) -> Option<CommodityPreset> {
    let key = name.trim().to_ascii_lowercase();
    COMMODITY_PRESETS.iter().copied().find(|p| p.id == key)
}

/// Computes theoretical planting density (trees/ha) from spacing and pattern.
/// - Equilateral triangle: `10_000 / (d^2 * sqrt(3)/2)`
/// - Rectangular/square: `10_000 / (dx * dy)`
pub fn trees_per_hectare(pattern: PlantingPattern, spacing_x_m: f64, spacing_y_m: f64) -> f64 {
    match pattern {
        PlantingPattern::Triangle => {
            let tri_area = spacing_x_m * spacing_x_m * (3.0_f64.sqrt() / 2.0);
            10_000.0 / tri_area
        }
        PlantingPattern::Square => 10_000.0 / (spacing_x_m * spacing_y_m),
    }
}

// ============================================================================
// CLI Subcommands
// ============================================================================

#[derive(Debug, Subcommand)]
pub enum AgriCommand {
    /// Audit plantation plots against EU 2023/1115 (EUDR) & TRACES NT + optional Indonesian buffer/peat/custom exclusions, exporting eudr_ready.geojson
    EudrCheck {
        /// Input plantation plot shapefile (.shp) or GeoJSON (.geojson)
        input: PathBuf,
        /// Optional output directory (writes eudr_ready.geojson + .md/.csv reports) or specific output file (.geojson/.md/.csv/.json)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Attribute field for plot ID / ProductionPlace (auto-detects ProductionPlace, PLOT_ID, BLOK, ID, NAMA, NAME)
        #[arg(long)]
        id_field: Option<String>,
        /// Attribute field for ProducerName in TRACES NT export
        #[arg(long)]
        producer_field: Option<String>,
        /// Fallback ProducerName value if attribute is absent
        #[arg(long)]
        producer: Option<String>,
        /// ISO 3166-1 alpha-2 country code for ProducerCountry (default: ID)
        #[arg(long, default_value = "ID")]
        country: String,
        /// Commodity label included in the audit report (default: oil-palm)
        #[arg(long, default_value = "oil-palm")]
        commodity: String,
        /// Maximum plot area (ha) allowed as a Point geometry (default: 4.0 per EU 2023/1115 Art. 2(28))
        #[arg(long, default_value_t = 4.0)]
        max_point_ha: f64,
        /// Minimum coordinate decimal digits required (default: 6 per EU TRACES NT)
        #[arg(long, default_value_t = 6)]
        min_decimals: usize,
        /// Maximum GeoJSON payload size in MB (default: 25.0 per EU TRACES NT DDS)
        #[arg(long, default_value_t = 25.0)]
        max_file_mb: f64,
        /// Optional exclusion/protected overlay layer(s) (.shp or .geojson: forest, peat dome, river, spring, or custom overlay)
        #[arg(long)]
        exclude: Vec<PathBuf>,
        /// Optional buffer distance in meters applied to --exclude geometries (overrides --buffer-preset)
        #[arg(long)]
        exclude_buffer_m: Option<f64>,
        /// Official Indonesian riparian/spring buffer preset (PP 38/2011 & Permen PUPR 28/2015): sungai-besar (100m), sungai-kecil (50m), danau (50m), mata-air (200m)
        #[arg(long)]
        buffer_preset: Option<String>,
        /// Optional peat depth attribute field in --exclude layers (filters features >= --peat-min-depth-m per PP 57/2016)
        #[arg(long)]
        peat_depth_field: Option<String>,
        /// Minimum peat depth in meters for protected peatland function (default: 3.0 per PP 57/2016 Pasal 9)
        #[arg(long, default_value_t = 3.0)]
        peat_min_depth_m: f64,
        /// Skip pairwise plot-to-plot overlap checking (faster on very large smallholder datasets)
        #[arg(long)]
        skip_plot_overlaps: bool,
        /// Exit with non-zero status if any plot fails compliance checks (for CI/pipelines)
        #[arg(long)]
        strict: bool,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// Compute gross area, conservation/exclusion deduction, effective area, and tree/seedling population using PPKS/Puslitkoka/Puslit Karet/Ditjenbun standards or custom spacing
    Population {
        /// Input plantation polygon shapefile (.shp) or GeoJSON (.geojson)
        input: PathBuf,
        /// Commodity preset: sawit, sawit-mineral, sawit-gambut, kopi-arabika, kopi-arabika-tinggi, kopi-robusta, kopi-robusta-miring, kakao, karet, karet-lebar, or custom
        #[arg(long, default_value = "sawit")]
        commodity: String,
        /// Override planting pattern: triangle (equilateral) or square (rectangular)
        #[arg(long, value_parser = ["triangle", "square"])]
        pattern: Option<String>,
        /// Override plant spacing X in meters (required when --commodity custom)
        #[arg(long)]
        spacing_x: Option<f64>,
        /// Override row spacing Y in meters (for square pattern; defaults to --spacing-x)
        #[arg(long)]
        spacing_y: Option<f64>,
        /// Attribute field for block/plot ID (auto-detects BLOK, PLOT_ID, ID, NAMA, NAME)
        #[arg(long)]
        id_field: Option<String>,
        /// Optional exclusion/conservation vector layer(s) (.shp/.geojson) whose overlap area is subtracted from gross area (no double-counting)
        #[arg(long)]
        exclude: Vec<PathBuf>,
        /// Optional buffer distance in meters applied to --exclude geometries
        #[arg(long)]
        exclude_buffer_m: Option<f64>,
        /// Official Indonesian buffer preset (PP 38/2011 & Permen PUPR 28/2015): sungai-besar (100m), sungai-kecil (50m), danau (50m), mata-air (200m)
        #[arg(long)]
        buffer_preset: Option<String>,
        /// Optional peat depth field in --exclude layers (filters >= --peat-min-depth-m per PP 57/2016)
        #[arg(long)]
        peat_depth_field: Option<String>,
        /// Minimum peat depth in meters for protected peatland function (default: 3.0 per PP 57/2016 Pasal 9)
        #[arg(long, default_value_t = 3.0)]
        peat_min_depth_m: f64,
        /// Optional percentage deduction for unproductive internal infrastructure (roads/drains/TPH, 0-99, default: 0)
        #[arg(long, default_value_t = 0.0)]
        unproductive_pct: f64,
        /// Optional reserve/sulaman seedling percentage (e.g. 5 or 10, default: 0)
        #[arg(long, default_value_t = 0.0)]
        reserve_pct: f64,
        /// Optional output report path (.md, .csv, or .json)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// Classify agricultural slopes & generate crop-ratio / terracing conservation guidance per Permentan No. 47/2006 (supports .shp, .geojson, .csv, .asc, or .tif)
    SlopeGuide {
        /// Input polygon (.shp/.geojson), table (.csv), ESRI ASCII Grid (.asc), or slope GeoTIFF (.tif)
        input: PathBuf,
        /// Slope attribute column name (required for .shp/.geojson/.csv; e.g. SLOPE_PCT or LERENG)
        #[arg(long)]
        slope_field: Option<String>,
        /// Optional area column in hectares for .csv inputs (defaults to 1.0 ha per row if omitted)
        #[arg(long)]
        area_field: Option<String>,
        /// Input slope units: pct (percent rise, default) or deg (degrees, auto-converted via tan(deg)*100)
        #[arg(long, default_value = "pct", value_parser = ["pct", "deg"])]
        units: String,
        /// Optional custom comma-separated slope break thresholds in % (overrides Permentan 47/2006 default "8,15,25,40")
        #[arg(long)]
        breaks: Option<String>,
        /// Optional output report path (.md, .csv, or .json)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
}

pub fn run(cmd: AgriCommand) -> Result<()> {
    match cmd {
        AgriCommand::EudrCheck {
            input,
            out,
            id_field,
            producer_field,
            producer,
            country,
            commodity,
            max_point_ha,
            min_decimals,
            max_file_mb,
            exclude,
            exclude_buffer_m,
            buffer_preset,
            peat_depth_field,
            peat_min_depth_m,
            skip_plot_overlaps,
            strict,
            json,
        } => run_eudr_check(EudrOptions {
            input,
            out,
            id_field,
            producer_field,
            producer,
            country,
            commodity,
            max_point_ha,
            min_decimals,
            max_file_mb,
            exclude,
            exclude_buffer_m,
            buffer_preset,
            peat_depth_field,
            peat_min_depth_m,
            skip_plot_overlaps,
            strict,
            json,
        }),
        AgriCommand::Population {
            input,
            commodity,
            pattern,
            spacing_x,
            spacing_y,
            id_field,
            exclude,
            exclude_buffer_m,
            buffer_preset,
            peat_depth_field,
            peat_min_depth_m,
            unproductive_pct,
            reserve_pct,
            out,
            json,
        } => run_population(PopulationOptions {
            input,
            commodity,
            pattern,
            spacing_x,
            spacing_y,
            id_field,
            exclude,
            exclude_buffer_m,
            buffer_preset,
            peat_depth_field,
            peat_min_depth_m,
            unproductive_pct,
            reserve_pct,
            out,
            json,
        }),
        AgriCommand::SlopeGuide {
            input,
            slope_field,
            area_field,
            units,
            breaks,
            out,
            json,
        } => run_slope_guide(
            &input,
            slope_field.as_deref(),
            area_field.as_deref(),
            &units,
            breaks.as_deref(),
            out.as_deref(),
            json,
        ),
    }
}

// ============================================================================
// Pure-Rust Geodesic & Computational Geometry Engine
// ============================================================================

type BBox = (f64, f64, f64, f64);

#[derive(Debug, Clone)]
struct PolyPart {
    outer: Vec<[f64; 2]>,
    holes: Vec<Vec<[f64; 2]>>,
    bbox: BBox,
}

#[derive(Debug, Clone)]
enum SimpleGeom {
    Point([f64; 2]),
    MultiPoint(Vec<[f64; 2]>),
    Line(Vec<Vec<[f64; 2]>>),
    Polygon(Vec<PolyPart>),
    Unsupported,
}

fn check_out_safe(p: &Path, inputs: &[&Path]) -> Result<()> {
    crate::gis::check_safe_output_path(p, inputs, crate::engine::overwrite_enabled())
}

fn ensure_parent(p: &Path) -> Result<()> {
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

fn meters_per_deg(lat_deg: f64) -> (f64, f64) {
    let phi = lat_deg.to_radians();
    let m_lat = 111_132.92 - 559.82 * (2.0 * phi).cos() + 1.175 * (4.0 * phi).cos();
    let m_lon = (111_412.84 * phi.cos() - 93.5 * (3.0 * phi).cos()).max(1_000.0);
    (m_lon, m_lat)
}

fn round6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

fn bbox_of_ring(ring: &[[f64; 2]]) -> BBox {
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for &[x, y] in ring {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    (x0, y0, x1, y1)
}

fn bboxes_overlap(a: BBox, b: BBox) -> bool {
    a.0 <= b.2 && a.2 >= b.0 && a.1 <= b.3 && a.3 >= b.1
}

fn merge_bbox(a: BBox, b: BBox) -> BBox {
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}

fn parse_ring_coords(v: &Value) -> Vec<[f64; 2]> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let a = p.as_array()?;
                    let x = a.first()?.as_f64()?;
                    let y = a.get(1)?.as_f64()?;
                    if x.is_finite() && y.is_finite() {
                        Some([x, y])
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_geometry(geom: &Value) -> SimpleGeom {
    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let Some(coords) = geom.get("coordinates") else {
        return SimpleGeom::Unsupported;
    };
    match gtype {
        "Point" => {
            if let Some(a) = coords.as_array() {
                if let (Some(x), Some(y)) = (
                    a.first().and_then(|v| v.as_f64()),
                    a.get(1).and_then(|v| v.as_f64()),
                ) {
                    if x.is_finite() && y.is_finite() {
                        return SimpleGeom::Point([x, y]);
                    }
                }
            }
            SimpleGeom::Unsupported
        }
        "MultiPoint" => {
            let pts = parse_ring_coords(coords);
            SimpleGeom::MultiPoint(pts)
        }
        "LineString" => {
            let line = parse_ring_coords(coords);
            SimpleGeom::Line(if line.is_empty() { vec![] } else { vec![line] })
        }
        "MultiLineString" => {
            let lines: Vec<Vec<[f64; 2]>> = coords
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .map(parse_ring_coords)
                        .filter(|l| l.len() >= 2)
                        .collect()
                })
                .unwrap_or_default();
            SimpleGeom::Line(lines)
        }
        "Polygon" => {
            let parts = parse_polygon_rings(coords.as_array().map(|a| a.as_slice()).unwrap_or(&[]));
            SimpleGeom::Polygon(parts.into_iter().collect())
        }
        "MultiPolygon" => {
            let mut parts = Vec::new();
            if let Some(arr) = coords.as_array() {
                for p in arr {
                    if let Some(rings) = p.as_array() {
                        if let Some(part) = parse_polygon_rings(rings.as_slice()) {
                            parts.push(part);
                        }
                    }
                }
            }
            SimpleGeom::Polygon(parts)
        }
        _ => SimpleGeom::Unsupported,
    }
}

fn parse_polygon_rings(rings: &[Value]) -> Option<PolyPart> {
    if rings.is_empty() {
        return None;
    }
    let outer = parse_ring_coords(&rings[0]);
    if outer.len() < 3 {
        return None;
    }
    let holes: Vec<Vec<[f64; 2]>> = rings[1..]
        .iter()
        .map(parse_ring_coords)
        .filter(|r| r.len() >= 3)
        .collect();
    let bbox = bbox_of_ring(&outer);
    Some(PolyPart { outer, holes, bbox })
}

fn signed_area_planar(ring: &[[f64; 2]]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    let n = ring.len();
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn poly_part_mean_lat(part: &PolyPart) -> f64 {
    0.5 * (part.bbox.1 + part.bbox.3)
}

fn ring_area_m2(ring: &[[f64; 2]], ref_lat: f64) -> f64 {
    let (m_lon, m_lat) = meters_per_deg(ref_lat);
    signed_area_planar(ring).abs() * m_lon * m_lat
}

fn poly_part_area_ha(part: &PolyPart) -> f64 {
    let ref_lat = poly_part_mean_lat(part);
    let outer_m2 = ring_area_m2(&part.outer, ref_lat);
    let holes_m2: f64 = part.holes.iter().map(|h| ring_area_m2(h, ref_lat)).sum();
    ((outer_m2 - holes_m2).max(0.0)) / 10_000.0
}

fn polygon_parts_area_ha(parts: &[PolyPart]) -> f64 {
    parts.iter().map(poly_part_area_ha).sum()
}

fn ring_is_closed(ring: &[[f64; 2]]) -> bool {
    if ring.len() < 4 {
        return false;
    }
    let f = ring[0];
    let Some(&l) = ring.last() else {
        return false;
    };
    (f[0] - l[0]).abs() <= 1e-9 && (f[1] - l[1]).abs() <= 1e-9
}

fn close_ring(ring: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut out: Vec<[f64; 2]> = ring.iter().map(|&[x, y]| [round6(x), round6(y)]).collect();
    if let (Some(&f), Some(&l)) = (out.first(), out.last()) {
        if (f[0] - l[0]).abs() > 1e-9 || (f[1] - l[1]).abs() > 1e-9 {
            out.push(f);
        }
    }
    out
}

/// Ensures RFC 7946 GeoJSON winding: outer ring CCW (signed area > 0), holes CW (signed area < 0).
fn normalize_ring_rfc7946(ring: &[[f64; 2]], is_outer: bool) -> Vec<[f64; 2]> {
    let mut out = close_ring(ring);
    let area = signed_area_planar(&out);
    if (is_outer && area < 0.0) || (!is_outer && area > 0.0) {
        out.reverse();
    }
    out
}

fn cross2(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn on_segment(p: [f64; 2], q: [f64; 2], r: [f64; 2]) -> bool {
    let eps = 1e-12;
    q[0] <= p[0].max(r[0]) + eps
        && q[0] + eps >= p[0].min(r[0])
        && q[1] <= p[1].max(r[1]) + eps
        && q[1] + eps >= p[1].min(r[1])
}

fn segments_intersect_proper_or_touch(
    a1: [f64; 2],
    a2: [f64; 2],
    b1: [f64; 2],
    b2: [f64; 2],
) -> bool {
    let eps = 1e-12;
    let d1 = cross2(a1, a2, b1);
    let d2 = cross2(a1, a2, b2);
    let d3 = cross2(b1, b2, a1);
    let d4 = cross2(b1, b2, a2);

    if ((d1 > eps && d2 < -eps) || (d1 < -eps && d2 > eps))
        && ((d3 > eps && d4 < -eps) || (d3 < -eps && d4 > eps))
    {
        return true;
    }
    if d1.abs() <= eps && on_segment(a1, b1, a2) {
        return true;
    }
    if d2.abs() <= eps && on_segment(a1, b2, a2) {
        return true;
    }
    if d3.abs() <= eps && on_segment(b1, a1, b2) {
        return true;
    }
    if d4.abs() <= eps && on_segment(b1, a2, b2) {
        return true;
    }
    false
}

fn ring_has_self_intersection(ring: &[[f64; 2]]) -> bool {
    let mut pts: Vec<[f64; 2]> = ring.to_vec();
    if pts.len() >= 2 {
        if let (Some(&f), Some(&l)) = (pts.first(), pts.last()) {
            if (f[0] - l[0]).abs() <= 1e-9 && (f[1] - l[1]).abs() <= 1e-9 {
                pts.pop();
            }
        }
    }
    let n = pts.len();
    if n < 4 {
        return false;
    }
    for i in 0..n {
        let a1 = pts[i];
        let a2 = pts[(i + 1) % n];
        for j in (i + 2)..n {
            // Skip wrap-around adjacent edge (0 and n-1)
            if i == 0 && j == n - 1 {
                continue;
            }
            let b1 = pts[j];
            let b2 = pts[(j + 1) % n];
            if segments_intersect_proper_or_touch(a1, a2, b1, b2) {
                return true;
            }
        }
    }
    false
}

fn point_in_ring(x: f64, y: f64, ring: &[[f64; 2]]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (ring[i][0], ring[i][1]);
        let (xj, yj) = (ring[j][0], ring[j][1]);
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / ((yj - yi) + 1e-30) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn point_in_poly_part(x: f64, y: f64, part: &PolyPart) -> bool {
    if x < part.bbox.0 || x > part.bbox.2 || y < part.bbox.1 || y > part.bbox.3 {
        return false;
    }
    if !point_in_ring(x, y, &part.outer) {
        return false;
    }
    for h in &part.holes {
        if point_in_ring(x, y, h) {
            return false;
        }
    }
    true
}

fn point_in_polygon_parts(x: f64, y: f64, parts: &[PolyPart]) -> bool {
    parts.iter().any(|p| point_in_poly_part(x, y, p))
}

/// Converts a buffered Point into a 24-vertex circle polygon in WGS84 degrees.
fn buffer_point_to_poly(pt: [f64; 2], radius_m: f64) -> PolyPart {
    let (m_lon, m_lat) = meters_per_deg(pt[1]);
    let rx = radius_m / m_lon;
    let ry = radius_m / m_lat;
    const STEPS: usize = 24;
    let mut outer = Vec::with_capacity(STEPS + 1);
    for i in 0..=STEPS {
        let ang = 2.0 * std::f64::consts::PI * (i as f64) / (STEPS as f64);
        outer.push([pt[0] + rx * ang.cos(), pt[1] + ry * ang.sin()]);
    }
    let bbox = bbox_of_ring(&outer);
    PolyPart {
        outer,
        holes: Vec::new(),
        bbox,
    }
}

/// Converts a buffered LineString segment into a rounded capsule polygon in WGS84 degrees.
fn buffer_segment_to_poly(a: [f64; 2], b: [f64; 2], radius_m: f64) -> PolyPart {
    let mid_lat = 0.5 * (a[1] + b[1]);
    let (m_lon, m_lat) = meters_per_deg(mid_lat);
    let dx = (b[0] - a[0]) * m_lon;
    let dy = (b[1] - a[1]) * m_lat;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return buffer_point_to_poly(a, radius_m);
    }
    let base_ang = dy.atan2(dx);
    const HALF_STEPS: usize = 10;
    let mut outer = Vec::with_capacity(HALF_STEPS * 2 + 3);
    // Semicircle around B from base_ang - pi/2 to base_ang + pi/2
    for i in 0..=HALF_STEPS {
        let ang = base_ang - std::f64::consts::FRAC_PI_2
            + std::f64::consts::PI * (i as f64) / (HALF_STEPS as f64);
        outer.push([
            b[0] + (radius_m * ang.cos()) / m_lon,
            b[1] + (radius_m * ang.sin()) / m_lat,
        ]);
    }
    // Semicircle around A from base_ang + pi/2 to base_ang + 3*pi/2
    for i in 0..=HALF_STEPS {
        let ang = base_ang
            + std::f64::consts::FRAC_PI_2
            + std::f64::consts::PI * (i as f64) / (HALF_STEPS as f64);
        outer.push([
            a[0] + (radius_m * ang.cos()) / m_lon,
            a[1] + (radius_m * ang.sin()) / m_lat,
        ]);
    }
    outer.push(outer[0]);
    let bbox = bbox_of_ring(&outer);
    PolyPart {
        outer,
        holes: Vec::new(),
        bbox,
    }
}

/// Expands a polygon by `buffer_m` by adding rounded segment capsules along its outer boundary
/// (the union engine merges them with the original polygon with zero double-counting).
fn expand_geom_to_exclusion_polys(geom: &SimpleGeom, buffer_m: f64) -> Vec<PolyPart> {
    let mut out = Vec::new();
    match geom {
        SimpleGeom::Point(pt) => {
            if buffer_m > 0.0 {
                out.push(buffer_point_to_poly(*pt, buffer_m));
            }
        }
        SimpleGeom::MultiPoint(pts) => {
            if buffer_m > 0.0 {
                for &pt in pts {
                    out.push(buffer_point_to_poly(pt, buffer_m));
                }
            }
        }
        SimpleGeom::Line(lines) => {
            let r = if buffer_m > 0.0 { buffer_m } else { 1.0 };
            for line in lines {
                for w in line.windows(2) {
                    out.push(buffer_segment_to_poly(w[0], w[1], r));
                }
            }
        }
        SimpleGeom::Polygon(parts) => {
            for part in parts {
                out.push(part.clone());
                if buffer_m > 0.0 {
                    let ring = &part.outer;
                    for i in 0..ring.len() {
                        let a = ring[i];
                        let b = ring[(i + 1) % ring.len()];
                        if (a[0] - b[0]).abs() > 1e-12 || (a[1] - b[1]).abs() > 1e-12 {
                            out.push(buffer_segment_to_poly(a, b, buffer_m));
                        }
                    }
                }
            }
        }
        SimpleGeom::Unsupported => {}
    }
    out
}

/// Exact horizontal scanline-slab intersection area (in hectares) of `subject` polygon parts
/// intersected with the UNION of `clips` polygon parts.
/// Overlapping clip polygons are merged in 1D per slab so exclusion areas are NEVER double-counted!
fn exact_intersection_area_ha(subject: &[PolyPart], clips: &[PolyPart]) -> f64 {
    if subject.is_empty() || clips.is_empty() {
        return 0.0;
    }
    let mut subj_bbox = subject[0].bbox;
    for p in &subject[1..] {
        subj_bbox = merge_bbox(subj_bbox, p.bbox);
    }
    let relevant_clips: Vec<&PolyPart> = clips
        .iter()
        .filter(|c| bboxes_overlap(subj_bbox, c.bbox))
        .collect();
    if relevant_clips.is_empty() {
        return 0.0;
    }

    let ref_lat = 0.5 * (subj_bbox.1 + subj_bbox.3);
    let (m_lon, m_lat) = meters_per_deg(ref_lat);

    // Collect all edges in local metric coordinates (x_m, y_m) relative to subj_bbox origin
    let x0 = subj_bbox.0;
    let y0 = subj_bbox.1;
    let to_m = |p: [f64; 2]| -> [f64; 2] { [(p[0] - x0) * m_lon, (p[1] - y0) * m_lat] };

    let mut subj_edges: Vec<([f64; 2], [f64; 2])> = Vec::new();
    let mut clip_poly_edges: Vec<Vec<([f64; 2], [f64; 2])>> =
        Vec::with_capacity(relevant_clips.len());
    let mut ys: Vec<f64> = Vec::new();

    for part in subject {
        collect_ring_edges(&part.outer, &to_m, &mut subj_edges, &mut ys);
        for hole in &part.holes {
            collect_ring_edges(hole, &to_m, &mut subj_edges, &mut ys);
        }
    }
    let subj_ymax = (subj_bbox.3 - y0) * m_lat;
    for cpart in &relevant_clips {
        let mut edges = Vec::new();
        collect_ring_edges(&cpart.outer, &to_m, &mut edges, &mut ys);
        for hole in &cpart.holes {
            collect_ring_edges(hole, &to_m, &mut edges, &mut ys);
        }
        clip_poly_edges.push(edges);
    }

    // Add edge-edge intersection Y coordinates between subject & clips and between clips
    // (for exact linearity of cross-section width inside each horizontal slab)
    let all_clip_edges: Vec<([f64; 2], [f64; 2])> = clip_poly_edges
        .iter()
        .flat_map(|v| v.iter().copied())
        .collect();
    if subj_edges.len() * all_clip_edges.len() <= 250_000 {
        for &(a1, a2) in &subj_edges {
            for &(b1, b2) in &all_clip_edges {
                if let Some(iy) = segment_intersection_y(a1, a2, b1, b2) {
                    if iy >= 0.0 && iy <= subj_ymax {
                        ys.push(iy);
                    }
                }
            }
        }
    }
    if all_clip_edges.len() <= 500 {
        for i in 0..all_clip_edges.len() {
            let (a1, a2) = all_clip_edges[i];
            for &(b1, b2) in &all_clip_edges[i + 1..] {
                if let Some(iy) = segment_intersection_y(a1, a2, b1, b2) {
                    if iy >= 0.0 && iy <= subj_ymax {
                        ys.push(iy);
                    }
                }
            }
        }
    }

    // Clamp Y breakpoints to [0, subj_ymax], sort, and deduplicate
    ys.retain(|y| y.is_finite() && *y >= -1e-6 && *y <= subj_ymax + 1e-6);
    ys.sort_by(|a, b| a.total_cmp(b));
    let mut uniq_ys: Vec<f64> = Vec::with_capacity(ys.len());
    for y in ys {
        if uniq_ys
            .last()
            .map(|&prev| (y - prev).abs() > 1e-7)
            .unwrap_or(true)
        {
            uniq_ys.push(y);
        }
    }
    if uniq_ys.len() < 2 {
        return 0.0;
    }

    let mut total_m2 = 0.0;
    for w in uniq_ys.windows(2) {
        let dy = w[1] - w[0];
        if dy <= 1e-9 {
            continue;
        }
        let ym = 0.5 * (w[0] + w[1]);
        let subj_intervals = scanline_intervals(&subj_edges, ym);
        if subj_intervals.is_empty() {
            continue;
        }
        let mut raw_clip_intervals: Vec<(f64, f64)> = Vec::new();
        for edges in &clip_poly_edges {
            raw_clip_intervals.extend(scanline_intervals(edges, ym));
        }
        if raw_clip_intervals.is_empty() {
            continue;
        }
        let merged_clips = merge_intervals(raw_clip_intervals);
        let overlap_w = intersect_interval_sets_len(&subj_intervals, &merged_clips);
        total_m2 += overlap_w * dy;
    }

    total_m2 / 10_000.0
}

fn collect_ring_edges(
    ring: &[[f64; 2]],
    to_m: &impl Fn([f64; 2]) -> [f64; 2],
    edges: &mut Vec<([f64; 2], [f64; 2])>,
    ys: &mut Vec<f64>,
) {
    let n = ring.len();
    if n < 3 {
        return;
    }
    for i in 0..n {
        let a = to_m(ring[i]);
        let b = to_m(ring[(i + 1) % n]);
        ys.push(a[1]);
        if (a[1] - b[1]).abs() > 1e-9 {
            edges.push((a, b));
        }
    }
}

fn segment_intersection_y(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> Option<f64> {
    let ax_min = a1[0].min(a2[0]);
    let ax_max = a1[0].max(a2[0]);
    let bx_min = b1[0].min(b2[0]);
    let bx_max = b1[0].max(b2[0]);
    if ax_max < bx_min || bx_max < ax_min {
        return None;
    }
    let ay_min = a1[1].min(a2[1]);
    let ay_max = a1[1].max(a2[1]);
    let by_min = b1[1].min(b2[1]);
    let by_max = b1[1].max(b2[1]);
    if ay_max < by_min || by_max < ay_min {
        return None;
    }
    let dax = a2[0] - a1[0];
    let day = a2[1] - a1[1];
    let dbx = b2[0] - b1[0];
    let dby = b2[1] - b1[1];
    let denom = dax * dby - day * dbx;
    if denom.abs() < 1e-12 {
        return None;
    }
    let t = ((b1[0] - a1[0]) * dby - (b1[1] - a1[1]) * dbx) / denom;
    let u = ((b1[0] - a1[0]) * day - (b1[1] - a1[1]) * dax) / denom;
    if (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u) {
        Some(a1[1] + t * day)
    } else {
        None
    }
}

fn scanline_intervals(edges: &[([f64; 2], [f64; 2])], ym: f64) -> Vec<(f64, f64)> {
    let mut xs: Vec<f64> = Vec::new();
    for &(a, b) in edges {
        if (a[1] > ym) != (b[1] > ym) {
            let x = a[0] + (ym - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            xs.push(x);
        }
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    let mut out = Vec::with_capacity(xs.len() / 2);
    let mut i = 0;
    while i + 1 < xs.len() {
        if xs[i + 1] > xs[i] + 1e-9 {
            out.push((xs[i], xs[i + 1]));
        }
        i += 2;
    }
    out
}

fn merge_intervals(mut ivs: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if ivs.is_empty() {
        return ivs;
    }
    ivs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(ivs.len());
    for (s, e) in ivs {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 + 1e-9 {
                last.1 = last.1.max(e);
            } else {
                merged.push((s, e));
            }
        } else {
            merged.push((s, e));
        }
    }
    merged
}

fn intersect_interval_sets_len(a: &[(f64, f64)], b: &[(f64, f64)]) -> f64 {
    let mut i = 0;
    let mut j = 0;
    let mut total = 0.0;
    while i < a.len() && j < b.len() {
        let s = a[i].0.max(b[j].0);
        let e = a[i].1.min(b[j].1);
        if e > s {
            total += e - s;
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    total
}

// ============================================================================
// Attribute & Feature Loading Helpers
// ============================================================================

fn get_prop_str(props: &Map<String, Value>, candidates: &[&str]) -> Option<String> {
    for cand in candidates {
        for (k, v) in props {
            if k.eq_ignore_ascii_case(cand) {
                match v {
                    Value::String(s) if !s.trim().is_empty() => return Some(s.trim().to_string()),
                    Value::Number(n) => return Some(n.to_string()),
                    _ => {}
                }
            }
        }
    }
    None
}

fn get_prop_f64(props: &Map<String, Value>, candidates: &[&str]) -> Option<f64> {
    for cand in candidates {
        for (k, v) in props {
            if k.eq_ignore_ascii_case(cand) {
                match v {
                    Value::Number(n) => {
                        if let Some(f) = n.as_f64() {
                            if f.is_finite() {
                                return Some(f);
                            }
                        }
                    }
                    Value::String(s) => {
                        if let Ok(f) = s.trim().replace(',', ".").parse::<f64>() {
                            if f.is_finite() {
                                return Some(f);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    None
}

fn resolve_buffer_distance(
    explicit_m: Option<f64>,
    preset_name: Option<&str>,
) -> Result<(f64, Option<BufferPreset>)> {
    if let Some(m) = explicit_m {
        if !m.is_finite() || m < 0.0 {
            bail!("--exclude-buffer-m must be a finite number >= 0.");
        }
        return Ok((m, None));
    }
    if let Some(pname) = preset_name {
        let preset = find_buffer_preset(pname)?;
        return Ok((preset.distance_m, Some(preset)));
    }
    Ok((0.0, None))
}

#[derive(Debug, Clone)]
struct ExclusionLayer {
    name: String,
    polys: Vec<PolyPart>,
    source_features: usize,
    filtered_features: usize,
}

fn load_exclusion_layers(
    paths: &[PathBuf],
    buffer_m: f64,
    peat_depth_field: Option<&str>,
    peat_min_depth_m: f64,
) -> Result<Vec<ExclusionLayer>> {
    let mut layers = Vec::with_capacity(paths.len());
    for path in paths {
        if !path.is_file() {
            bail!("Exclusion layer does not exist: {}", path.display());
        }
        check_shapefile_bundle(path)?;
        let fc = read_geojson_wgs84(path, 0.0)?;
        let feats = fc
            .get("features")
            .and_then(|v| v.as_array())
            .ok_or_else(|| anyhow::anyhow!("No features in exclusion layer: {}", path.display()))?;

        let mut polys = Vec::new();
        let mut kept = 0usize;
        for feat in feats {
            if let Some(depth_col) = peat_depth_field {
                let props = feat.get("properties").and_then(|p| p.as_object());
                let depth_val = props.and_then(|p| get_prop_f64(p, &[depth_col]));
                if depth_val.map(|d| d < peat_min_depth_m).unwrap_or(true) {
                    continue;
                }
            }
            if let Some(geom) = feat.get("geometry") {
                let sg = parse_geometry(geom);
                let expanded = expand_geom_to_exclusion_polys(&sg, buffer_m);
                if !expanded.is_empty() {
                    kept += 1;
                    polys.extend(expanded);
                }
            }
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("exclusion")
            .to_string();
        layers.push(ExclusionLayer {
            name,
            polys,
            source_features: feats.len(),
            filtered_features: kept,
        });
    }
    Ok(layers)
}

/// Extracts the maximum raw decimal digit count observed in each `"coordinates": [...]` array
/// directly from the raw GeoJSON text before `f64` parsing strips trailing zeros (e.g. `111.600000` -> 6).
fn extract_raw_geojson_coord_precisions(raw: &str) -> Vec<Option<usize>> {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();

    while i < n {
        if bytes[i] == b'"' {
            let start = i + 1;
            i += 1;
            let mut escaped = false;
            while i < n {
                let b = bytes[i];
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    break;
                }
                i += 1;
            }
            let key = &raw[start..i.min(n)];
            if i < n {
                i += 1; // consume closing quote
            }
            if key == "coordinates" {
                let mut j = i;
                while j < n && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < n && bytes[j] == b':' {
                    j += 1;
                    while j < n && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < n && bytes[j] == b'[' {
                        let mut depth = 0usize;
                        let mut max_dec: Option<usize> = None;
                        while j < n {
                            let c = bytes[j];
                            if c == b'[' {
                                depth += 1;
                                j += 1;
                            } else if c == b']' {
                                depth -= 1;
                                j += 1;
                                if depth == 0 {
                                    break;
                                }
                            } else if c == b'-' || c.is_ascii_digit() {
                                let num_start = j;
                                j += 1;
                                while j < n
                                    && (bytes[j].is_ascii_digit()
                                        || matches!(bytes[j], b'.' | b'e' | b'E' | b'+' | b'-'))
                                {
                                    j += 1;
                                }
                                let tok = &raw[num_start..j];
                                let dec = if let Some((_, frac)) = tok.split_once('.') {
                                    frac.bytes().take_while(|b| b.is_ascii_digit()).count()
                                } else {
                                    0
                                };
                                max_dec = Some(max_dec.map_or(dec, |cur| cur.max(dec)));
                            } else {
                                j += 1;
                            }
                        }
                        out.push(max_dec);
                        i = j;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Fallback precision inspector on parsed JSON geometry (uses max decimal digits across vertices
/// so an occasional vertex ending in `.0` does not cause a false `LOW_PRECISION` warning).
fn inspect_json_coord_precision(geom: &Value) -> Option<usize> {
    let coords = geom.get("coordinates")?;
    let mut max_dec: Option<usize> = None;
    collect_coord_decimals(coords, &mut max_dec);
    max_dec
}

fn count_number_decimals(n: &serde_json::Number) -> usize {
    let s = n.to_string();
    if let Some((_, frac)) = s.split_once('.') {
        // Ignore exponent notation edge cases by taking digits only
        frac.chars().take_while(|c| c.is_ascii_digit()).count()
    } else {
        0
    }
}

fn collect_coord_decimals(v: &Value, max_dec: &mut Option<usize>) {
    match v {
        Value::Number(n) => {
            let d = count_number_decimals(n);
            *max_dec = Some(max_dec.map_or(d, |cur| cur.max(d)));
        }
        Value::Array(arr) => {
            for item in arr {
                collect_coord_decimals(item, max_dec);
            }
        }
        _ => {}
    }
}

fn coords_all_valid_wgs84(geom: &SimpleGeom) -> (bool, bool) {
    let mut all_valid = true;
    let mut indonesia_swap_suspected = false;
    let mut check_pt = |p: [f64; 2]| {
        if p[0] < -180.0 || p[0] > 180.0 || p[1] < -90.0 || p[1] > 90.0 {
            all_valid = false;
        }
        // Common Indonesia [lat, lon] swap: x in [-12, 8], y in [94, 142]
        if (-12.0..=8.0).contains(&p[0]) && (94.0..=142.0).contains(&p[1]) {
            indonesia_swap_suspected = true;
        }
    };
    match geom {
        SimpleGeom::Point(p) => check_pt(*p),
        SimpleGeom::MultiPoint(pts) => pts.iter().for_each(|&p| check_pt(p)),
        SimpleGeom::Line(lines) => lines
            .iter()
            .for_each(|l| l.iter().for_each(|&p| check_pt(p))),
        SimpleGeom::Polygon(parts) => {
            for part in parts {
                part.outer.iter().for_each(|&p| check_pt(p));
                for h in &part.holes {
                    h.iter().for_each(|&p| check_pt(p));
                }
            }
        }
        SimpleGeom::Unsupported => {}
    }
    (all_valid, indonesia_swap_suspected)
}

// ============================================================================
// Subcommand 1: `geokit agri eudr-check`
// ============================================================================

struct EudrOptions {
    input: PathBuf,
    out: Option<PathBuf>,
    id_field: Option<String>,
    producer_field: Option<String>,
    producer: Option<String>,
    country: String,
    commodity: String,
    max_point_ha: f64,
    min_decimals: usize,
    max_file_mb: f64,
    exclude: Vec<PathBuf>,
    exclude_buffer_m: Option<f64>,
    buffer_preset: Option<String>,
    peat_depth_field: Option<String>,
    peat_min_depth_m: f64,
    skip_plot_overlaps: bool,
    strict: bool,
    json: bool,
}

#[derive(Debug, Clone, Serialize)]
struct EudrPlotResult {
    plot_id: String,
    producer: String,
    country: String,
    geometry_type: String,
    area_ha: Option<f64>,
    min_decimals: Option<usize>,
    exclusion_overlap_ha: f64,
    status: String,
    errors: Vec<String>,
    warnings: Vec<String>,
}

fn build_clean_geojson_geometry(geom: &SimpleGeom) -> Option<Value> {
    match geom {
        SimpleGeom::Point([x, y]) => Some(json!({
            "type": "Point",
            "coordinates": [round6(*x), round6(*y)]
        })),
        SimpleGeom::Polygon(parts) if parts.len() == 1 => {
            let mut rings = vec![normalize_ring_rfc7946(&parts[0].outer, true)];
            for h in &parts[0].holes {
                rings.push(normalize_ring_rfc7946(h, false));
            }
            Some(json!({ "type": "Polygon", "coordinates": rings }))
        }
        SimpleGeom::Polygon(parts) if parts.len() > 1 => {
            let mut mpolys = Vec::with_capacity(parts.len());
            for part in parts {
                let mut rings = vec![normalize_ring_rfc7946(&part.outer, true)];
                for h in &part.holes {
                    rings.push(normalize_ring_rfc7946(h, false));
                }
                mpolys.push(rings);
            }
            Some(json!({ "type": "MultiPolygon", "coordinates": mpolys }))
        }
        _ => None,
    }
}

fn run_eudr_check(opts: EudrOptions) -> Result<()> {
    if let Some(o) = &opts.out {
        crate::gis::validate_within_workspace_root(o)?;
    }
    if !opts.input.is_file() {
        bail!(
            "Input plantation file does not exist: {}",
            opts.input.display()
        );
    }
    if !opts.max_point_ha.is_finite() || opts.max_point_ha <= 0.0 {
        bail!("--max-point-ha must be a positive finite number.");
    }
    if !opts.max_file_mb.is_finite() || opts.max_file_mb <= 0.0 {
        bail!("--max-file-mb must be a positive finite number.");
    }
    check_shapefile_bundle(&opts.input)?;

    let ext = opts
        .input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_shp = ext == "shp";
    let source_crs_note = if is_shp {
        match detect_crs_from_prj(&opts.input) {
            PrjCrs::Geographic => "WGS84 Geographic (EPSG:4326)".to_string(),
            PrjCrs::Utm(z, s) => format!(
                "UTM Zone {}{} (auto-reprojected to WGS84 EPSG:4326)",
                z,
                if s { "S" } else { "N" }
            ),
            PrjCrs::Dgn95Tm3(cm) => format!(
                "DGN95 Indonesia TM-3 (CM {}E, auto-reprojected to WGS84 EPSG:4326)",
                cm
            ),
            PrjCrs::WebMercator => {
                "Web Mercator EPSG:3857 (auto-reprojected to WGS84 EPSG:4326)".to_string()
            }
            PrjCrs::UnsupportedProjected(name) => {
                bail!(
                    "Unsupported projected CRS '{}' in {}. Reproject to WGS84 EPSG:4326 first.",
                    name,
                    opts.input.display()
                );
            }
        }
    } else {
        "GeoJSON (RFC 7946 WGS84 EPSG:4326)".to_string()
    };

    let (buffer_m, buffer_preset_used) =
        resolve_buffer_distance(opts.exclude_buffer_m, opts.buffer_preset.as_deref())?;
    let excl_layers = load_exclusion_layers(
        &opts.exclude,
        buffer_m,
        opts.peat_depth_field.as_deref(),
        opts.peat_min_depth_m,
    )?;
    let all_excl_polys: Vec<PolyPart> = excl_layers
        .iter()
        .flat_map(|l| l.polys.iter().cloned())
        .collect();

    let fc = read_geojson_wgs84(&opts.input, 0.0)?;
    let feats = fc
        .get("features")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("No features found in {}", opts.input.display()))?;
    if feats.is_empty() {
        bail!(
            "Input dataset contains 0 features: {}",
            opts.input.display()
        );
    }

    let raw_precisions: Option<Vec<Option<usize>>> = if !is_shp {
        let raw_txt = crate::gis::read_text_no_bom(&opts.input)?;
        let extracted = extract_raw_geojson_coord_precisions(&raw_txt);
        let non_null_coords = feats
            .iter()
            .filter(|f| {
                f.get("geometry")
                    .and_then(|g| g.get("coordinates"))
                    .and_then(|c| c.as_array())
                    .is_some()
            })
            .count();
        if extracted.len() == non_null_coords {
            Some(extracted)
        } else {
            None
        }
    } else {
        None
    };
    let mut raw_prec_cursor = 0usize;

    let country_upper = opts.country.trim().to_ascii_uppercase();
    let mut parsed_geoms: Vec<SimpleGeom> = Vec::with_capacity(feats.len());
    let mut results: Vec<EudrPlotResult> = Vec::with_capacity(feats.len());
    let mut clean_features: Vec<Value> = Vec::new();

    for (idx, feat) in feats.iter().enumerate() {
        let props = feat
            .get("properties")
            .and_then(|p| p.as_object())
            .cloned()
            .unwrap_or_default();

        let plot_id = opts
            .id_field
            .as_deref()
            .and_then(|f| get_prop_str(&props, &[f]))
            .or_else(|| {
                get_prop_str(
                    &props,
                    &[
                        "ProductionPlace",
                        "PLOT_ID",
                        "BLOK",
                        "BLOCK_ID",
                        "ID_KEBUN",
                        "ID",
                        "NAMA",
                        "NAME",
                    ],
                )
            })
            .unwrap_or_else(|| format!("PLOT_{:03}", idx + 1));

        let producer = opts
            .producer_field
            .as_deref()
            .and_then(|f| get_prop_str(&props, &[f]))
            .or_else(|| {
                get_prop_str(
                    &props,
                    &[
                        "ProducerName",
                        "PRODUCER",
                        "PETANI",
                        "PEMILIK",
                        "PERUSAHAAN",
                    ],
                )
            })
            .or_else(|| opts.producer.clone())
            .unwrap_or_else(|| "UNKNOWN_PRODUCER".into());

        let raw_geom = feat.get("geometry").unwrap_or(&Value::Null);
        let sg = parse_geometry(raw_geom);
        let gtype = raw_geom
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("Null")
            .to_string();

        let mut errors: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();

        // 1. CRS & WGS84 coordinate validity + Indonesia [lat, lon] swap detection
        let (valid_wgs84, swap_suspected) = coords_all_valid_wgs84(&sg);
        if swap_suspected {
            errors.push(
                "AXIS_ORDER_SWAP: Coordinates appear to be [lat, lon] instead of GeoJSON WGS84 [lon, lat]."
                    .into(),
            );
        } else if !valid_wgs84 {
            errors.push(
                "CRS_OUT_OF_RANGE: Coordinates outside WGS84 bounds [-180..180, -90..90].".into(),
            );
        }

        // 2. Decimal precision check (reads raw GeoJSON tokens so trailing zeros like `111.600000` count as 6)
        let has_coord_arr = raw_geom
            .get("coordinates")
            .and_then(|c| c.as_array())
            .is_some();
        let min_dec = if is_shp {
            None
        } else if let Some(ref precs) = raw_precisions {
            if has_coord_arr {
                let d = precs.get(raw_prec_cursor).copied().flatten();
                raw_prec_cursor += 1;
                d
            } else {
                None
            }
        } else {
            inspect_json_coord_precision(raw_geom)
        };
        if let Some(d) = min_dec {
            if d < opts.min_decimals {
                warnings.push(format!(
                    "LOW_PRECISION: Coordinate precision has {d} decimal(s); EU TRACES NT requires >= {} decimals (~10 cm).",
                    opts.min_decimals
                ));
            }
        }

        // 3. Geometry type, EUDR > 4 ha rule, ring closure & self-intersection
        let mut area_ha: Option<f64> = None;
        let mut excl_overlap_ha = 0.0;

        match &sg {
            SimpleGeom::Point(pt) => {
                let declared_ha =
                    get_prop_f64(&props, &["Area", "AREA_HA", "LUAS_HA", "LUAS", "HA"]);
                area_ha = declared_ha;
                if let Some(ha) = declared_ha {
                    if ha > opts.max_point_ha {
                        errors.push(format!(
                            "EUDR_POLYGON_REQUIRED: Plot area ({ha:.2} ha) exceeds {:.2} ha threshold; Regulation (EU) 2023/1115 Art. 2(28) requires a Polygon (Point rejected).",
                            opts.max_point_ha
                        ));
                    }
                } else {
                    warnings.push(format!(
                        "POINT_AREA_UNDECLARED: Point geometry has no Area/LUAS_HA field; confirm plot is <= {:.2} ha.",
                        opts.max_point_ha
                    ));
                }
                // Check point against exclusions
                for layer in &excl_layers {
                    if point_in_polygon_parts(pt[0], pt[1], &layer.polys) {
                        errors.push(format!(
                            "EXCLUSION_INTERSECT: Point falls inside exclusion/buffer zone '{}'.",
                            layer.name
                        ));
                    }
                }
            }
            SimpleGeom::Polygon(parts) => {
                if parts.is_empty() {
                    errors.push("EMPTY_GEOMETRY: Polygon contains no valid rings.".into());
                } else {
                    let ha = polygon_parts_area_ha(parts);
                    area_ha = Some(ha);
                    if ha <= 1e-6 {
                        errors.push("DEGENERATE_POLYGON: Computed polygon area is 0 ha.".into());
                    }
                    let mut unclosed = false;
                    let mut self_int = false;
                    for part in parts {
                        if !ring_is_closed(&part.outer) {
                            unclosed = true;
                        }
                        if ring_has_self_intersection(&part.outer) {
                            self_int = true;
                        }
                        for h in &part.holes {
                            if !ring_is_closed(h) {
                                unclosed = true;
                            }
                            if ring_has_self_intersection(h) {
                                self_int = true;
                            }
                        }
                    }
                    if unclosed {
                        warnings.push(
                            "UNCLOSED_RING: Ring first != last vertex (auto-closed in eudr_ready.geojson)."
                                .into(),
                        );
                    }
                    if self_int {
                        errors.push(
                            "SELF_INTERSECTION: Polygon boundary crosses itself (invalid in EU TRACES NT)."
                                .into(),
                        );
                    }
                    // Exclusion overlay check (per layer + merged union total)
                    if !all_excl_polys.is_empty() {
                        excl_overlap_ha = exact_intersection_area_ha(parts, &all_excl_polys);
                        for layer in &excl_layers {
                            let ov = exact_intersection_area_ha(parts, &layer.polys);
                            if ov > 1e-4 {
                                errors.push(format!(
                                    "EXCLUSION_OVERLAP: Overlaps '{}' by {:.4} ha.",
                                    layer.name, ov
                                ));
                            }
                        }
                    }
                }
            }
            SimpleGeom::MultiPoint(_) | SimpleGeom::Line(_) | SimpleGeom::Unsupported => {
                errors.push(format!(
                    "UNSUPPORTED_GEOMETRY: Geometry type '{}' is invalid for EUDR (only Point <= {:.1} ha or Polygon/MultiPolygon allowed).",
                    gtype, opts.max_point_ha
                ));
            }
        }

        if country_upper.len() != 2 || !country_upper.chars().all(|c| c.is_ascii_alphabetic()) {
            warnings.push(format!(
                "COUNTRY_CODE: '{}' is not a 2-letter ISO 3166-1 alpha-2 code.",
                opts.country
            ));
        }

        parsed_geoms.push(sg);
        results.push(EudrPlotResult {
            plot_id,
            producer,
            country: country_upper.clone(),
            geometry_type: gtype,
            area_ha,
            min_decimals: min_dec,
            exclusion_overlap_ha: excl_overlap_ha,
            status: "PASS".into(),
            errors,
            warnings,
        });
    }

    // 4. Pairwise plot-to-plot overlap detection
    if !opts.skip_plot_overlaps && parsed_geoms.len() > 1 {
        for i in 0..parsed_geoms.len() {
            let SimpleGeom::Polygon(parts_i) = &parsed_geoms[i] else {
                continue;
            };
            for j in (i + 1)..parsed_geoms.len() {
                let SimpleGeom::Polygon(parts_j) = &parsed_geoms[j] else {
                    continue;
                };
                let ov_ha = exact_intersection_area_ha(parts_i, parts_j);
                if ov_ha > 1e-4 {
                    let id_j = results[j].plot_id.clone();
                    let id_i = results[i].plot_id.clone();
                    results[i].errors.push(format!(
                        "PLOT_OVERLAP: Overlaps plot '{}' by {:.4} ha.",
                        id_j, ov_ha
                    ));
                    results[j].errors.push(format!(
                        "PLOT_OVERLAP: Overlaps plot '{}' by {:.4} ha.",
                        id_i, ov_ha
                    ));
                }
            }
        }
    }

    // Finalize statuses and assemble TRACES-ready GeoJSON features
    let mut pass_count = 0usize;
    let mut warn_count = 0usize;
    let mut fail_count = 0usize;
    let mut total_area_ha = 0.0;
    let mut total_excl_overlap_ha = 0.0;

    for (idx, res) in results.iter_mut().enumerate() {
        if let Some(ha) = res.area_ha {
            total_area_ha += ha;
        }
        total_excl_overlap_ha += res.exclusion_overlap_ha;

        if !res.errors.is_empty() {
            res.status = "FAIL".into();
            fail_count += 1;
        } else if !res.warnings.is_empty() {
            res.status = "PASS_WITH_WARNINGS".into();
            warn_count += 1;
            pass_count += 1;
        } else {
            res.status = "PASS".into();
            pass_count += 1;
        }

        if res.errors.is_empty() {
            if let Some(clean_geom) = build_clean_geojson_geometry(&parsed_geoms[idx]) {
                let mut out_props = Map::new();
                out_props.insert("ProducerName".into(), json!(res.producer));
                out_props.insert("ProducerCountry".into(), json!(res.country));
                out_props.insert("ProductionPlace".into(), json!(res.plot_id));
                if let Some(ha) = res.area_ha {
                    out_props.insert("Area".into(), json!((ha * 10_000.0).round() / 10_000.0));
                }
                clean_features.push(json!({
                    "type": "Feature",
                    "properties": out_props,
                    "geometry": clean_geom
                }));
            }
        }
    }

    let clean_fc = json!({
        "type": "FeatureCollection",
        "features": clean_features
    });
    let geojson_bytes = serde_json::to_vec(&clean_fc)?;
    let geojson_mb = geojson_bytes.len() as f64 / (1024.0 * 1024.0);
    let file_size_ok = geojson_mb <= opts.max_file_mb;
    let overall_compliant = fail_count == 0 && file_size_ok;

    // Optional outputs
    let mut written_files: Vec<String> = Vec::new();
    let mut citations = vec![CITATION_EUDR.to_string()];
    if let Some(bp) = buffer_preset_used {
        citations.push(format!(
            "{} ({} = {:.0} m)",
            bp.source, bp.id, bp.distance_m
        ));
    }
    if opts.peat_depth_field.is_some() {
        citations.push(format!(
            "{} (filter >= {:.1} m)",
            CITATION_PEAT_ID, opts.peat_min_depth_m
        ));
    }

    let summary_json = json!({
        "standard": "EUDR / EU TRACES NT",
        "citations": citations,
        "input": opts.input.display().to_string(),
        "source_crs": source_crs_note,
        "commodity": opts.commodity,
        "parameters": {
            "max_point_ha": opts.max_point_ha,
            "min_decimals": opts.min_decimals,
            "max_file_mb": opts.max_file_mb,
            "exclude_buffer_m": buffer_m,
            "buffer_preset": buffer_preset_used.map(|b| b.id),
            "peat_depth_field": opts.peat_depth_field,
            "peat_min_depth_m": opts.peat_depth_field.as_ref().map(|_| opts.peat_min_depth_m),
        },
        "exclusion_layers": excl_layers.iter().map(|l| json!({
            "name": l.name,
            "source_features": l.source_features,
            "active_features": l.filtered_features
        })).collect::<Vec<_>>(),
        "total_plots": results.len(),
        "compliant_plots": pass_count,
        "compliant_with_warnings": warn_count,
        "failed_plots": fail_count,
        "total_area_ha": (total_area_ha * 10_000.0).round() / 10_000.0,
        "total_exclusion_overlap_ha": (total_excl_overlap_ha * 10_000.0).round() / 10_000.0,
        "export_geojson_mb": (geojson_mb * 10_000.0).round() / 10_000.0,
        "file_size_ok": file_size_ok,
        "overall_compliant": overall_compliant,
        "plots": results,
    });

    if let Some(out_path) = &opts.out {
        let mut eudr_inputs: Vec<&Path> = vec![opts.input.as_path()];
        for ex in &opts.exclude {
            eudr_inputs.push(ex.as_path());
        }
        let out_ext = out_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(out_ext.as_str(), "geojson" | "json" | "md" | "csv") {
            check_out_safe(out_path, &eudr_inputs)?;
            ensure_parent(out_path)?;
            match out_ext.as_str() {
                "geojson" => fs::write(out_path, &geojson_bytes)?,
                "json" => fs::write(out_path, serde_json::to_string_pretty(&summary_json)?)?,
                "md" => fs::write(out_path, render_eudr_markdown(&summary_json, &results))?,
                "csv" => fs::write(out_path, render_eudr_csv(&results))?,
                _ => {}
            }
            written_files.push(out_path.display().to_string());
        } else {
            // Treat as output directory
            fs::create_dir_all(out_path)?;
            let gj_p = out_path.join("eudr_ready.geojson");
            let md_p = out_path.join("eudr_audit_report.md");
            let csv_p = out_path.join("eudr_audit_report.csv");
            check_out_safe(&gj_p, &eudr_inputs)?;
            check_out_safe(&md_p, &eudr_inputs)?;
            check_out_safe(&csv_p, &eudr_inputs)?;
            fs::write(&gj_p, &geojson_bytes)?;
            fs::write(&md_p, render_eudr_markdown(&summary_json, &results))?;
            fs::write(&csv_p, render_eudr_csv(&results))?;
            written_files.push(gj_p.display().to_string());
            written_files.push(md_p.display().to_string());
            written_files.push(csv_p.display().to_string());
        }
    }

    if opts.json {
        let mut out_val = summary_json;
        out_val["written_files"] = json!(written_files);
        println!("{}", serde_json::to_string_pretty(&out_val)?);
    } else if !crate::engine::quiet_enabled() {
        println!("{}", "GeoKit EUDR / GAP Compliance Audit".bold().cyan());
        println!("  Standard : {}", CITATION_EUDR);
        if let Some(bp) = buffer_preset_used {
            println!(
                "  Buffer   : {} ({:.0} m) — {}",
                bp.label, bp.distance_m, bp.source
            );
        } else if buffer_m > 0.0 {
            println!("  Buffer   : {:.1} m (user custom)", buffer_m);
        }
        println!(
            "  Source   : {} [{}]",
            opts.input.display(),
            source_crs_note
        );
        println!(
            "  Summary  : {} plots | {} PASS ({} warnings) | {} FAIL | {:.2} ha total | GeoJSON {:.4} MB (limit {:.1} MB)",
            results.len(),
            pass_count.to_string().green().bold(),
            warn_count,
            if fail_count == 0 {
                "0".green().bold()
            } else {
                fail_count.to_string().red().bold()
            },
            total_area_ha,
            geojson_mb,
            opts.max_file_mb
        );

        let mut table = Table::new();
        table
            .load_style(UTF8_FULL)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .set_header(vec![
                "Plot ID",
                "Geom",
                "Area (ha)",
                "Excl. Overlap (ha)",
                "Status",
                "Findings",
            ]);
        for r in &results {
            let mut notes = r.errors.clone();
            notes.extend(r.warnings.clone());
            let note_str = if notes.is_empty() {
                "OK (TRACES ready)".into()
            } else {
                notes.join("; ")
            };
            table.add_row(vec![
                Cell::new(&r.plot_id),
                Cell::new(&r.geometry_type),
                Cell::new(
                    r.area_ha
                        .map(|a| format!("{a:.4}"))
                        .unwrap_or_else(|| "-".into()),
                ),
                Cell::new(format!("{:.4}", r.exclusion_overlap_ha)),
                Cell::new(&r.status),
                Cell::new(note_str),
            ]);
        }
        println!("{table}");
        for f in &written_files {
            println!("  {} {}", "Wrote:".green().bold(), f);
        }
    }

    if opts.strict && !overall_compliant {
        bail!(
            "EUDR compliance audit FAILED: {} non-compliant plot(s), file_size_ok={}.",
            fail_count,
            file_size_ok
        );
    }
    Ok(())
}

fn render_eudr_markdown(summary: &Value, plots: &[EudrPlotResult]) -> String {
    let mut md = String::new();
    md.push_str("# EUDR & GAP Spatial Compliance Audit Report\n\n");
    md.push_str("## Official References\n");
    if let Some(cits) = summary["citations"].as_array() {
        for c in cits {
            if let Some(s) = c.as_str() {
                md.push_str(&format!("- {s}\n"));
            }
        }
    }
    md.push_str(&format!(
        "\n## Summary\n\n- **Input:** `{}` ({})\n- **Commodity:** `{}`\n- **Total Plots:** {}\n- **Compliant Plots:** {} (with warnings: {})\n- **Failed Plots:** {}\n- **Total Area:** {:.4} ha\n- **Exclusion Overlap:** {:.4} ha\n- **Exported GeoJSON Size:** {:.4} MB (limit {:.1} MB)\n- **Overall Status:** **{}**\n\n",
        summary["input"].as_str().unwrap_or(""),
        summary["source_crs"].as_str().unwrap_or(""),
        summary["commodity"].as_str().unwrap_or(""),
        summary["total_plots"],
        summary["compliant_plots"],
        summary["compliant_with_warnings"],
        summary["failed_plots"],
        summary["total_area_ha"].as_f64().unwrap_or(0.0),
        summary["total_exclusion_overlap_ha"].as_f64().unwrap_or(0.0),
        summary["export_geojson_mb"].as_f64().unwrap_or(0.0),
        summary["parameters"]["max_file_mb"].as_f64().unwrap_or(25.0),
        if summary["overall_compliant"].as_bool().unwrap_or(false) {
            "COMPLIANT"
        } else {
            "NON-COMPLIANT"
        }
    ));
    md.push_str("## Plot Audit Details\n\n");
    md.push_str(
        "| Plot ID | Producer | Geom | Area (ha) | Exclusion Overlap (ha) | Status | Findings |\n",
    );
    md.push_str("|---|---|---|---:|---:|---|---|\n");
    for p in plots {
        let mut notes = p.errors.clone();
        notes.extend(p.warnings.clone());
        let note_str = if notes.is_empty() {
            "OK".to_string()
        } else {
            notes.join("; ").replace('|', "/")
        };
        md.push_str(&format!(
            "| {} | {} | {} | {} | {:.4} | {} | {} |\n",
            p.plot_id.replace('|', "/"),
            p.producer.replace('|', "/"),
            p.geometry_type,
            p.area_ha
                .map(|a| format!("{a:.4}"))
                .unwrap_or_else(|| "-".into()),
            p.exclusion_overlap_ha,
            p.status,
            note_str
        ));
    }
    md
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn render_eudr_csv(plots: &[EudrPlotResult]) -> String {
    let mut csv = String::from(
        "plot_id,producer,country,geometry_type,area_ha,exclusion_overlap_ha,status,errors,warnings\n",
    );
    for p in plots {
        csv.push_str(&format!(
            "{},{},{},{},{},{:.4},{},{},{}\n",
            csv_escape(&p.plot_id),
            csv_escape(&p.producer),
            csv_escape(&p.country),
            csv_escape(&p.geometry_type),
            p.area_ha.map(|a| format!("{a:.4}")).unwrap_or_default(),
            p.exclusion_overlap_ha,
            csv_escape(&p.status),
            csv_escape(&p.errors.join("; ")),
            csv_escape(&p.warnings.join("; "))
        ));
    }
    csv
}

// ============================================================================
// Subcommand 2: `geokit agri population`
// ============================================================================

struct PopulationOptions {
    input: PathBuf,
    commodity: String,
    pattern: Option<String>,
    spacing_x: Option<f64>,
    spacing_y: Option<f64>,
    id_field: Option<String>,
    exclude: Vec<PathBuf>,
    exclude_buffer_m: Option<f64>,
    buffer_preset: Option<String>,
    peat_depth_field: Option<String>,
    peat_min_depth_m: f64,
    unproductive_pct: f64,
    reserve_pct: f64,
    out: Option<PathBuf>,
    json: bool,
}

#[derive(Debug, Clone, Serialize)]
struct PopulationPlotRow {
    plot_id: String,
    gross_ha: f64,
    excluded_ha: f64,
    unproductive_ha: f64,
    effective_ha: f64,
    trees: u64,
    seedlings_with_reserve: u64,
}

fn run_population(opts: PopulationOptions) -> Result<()> {
    if !opts.input.is_file() {
        bail!(
            "Input plantation file does not exist: {}",
            opts.input.display()
        );
    }
    if !(0.0..100.0).contains(&opts.unproductive_pct) {
        bail!("--unproductive-pct must be in [0, 100).");
    }
    if !opts.reserve_pct.is_finite() || opts.reserve_pct < 0.0 {
        bail!("--reserve-pct must be >= 0.");
    }
    check_shapefile_bundle(&opts.input)?;

    let commodity_key = opts.commodity.trim().to_ascii_lowercase();
    let (label, mut pattern, mut dx, mut dy, mut source) = if commodity_key == "custom" {
        let sx = opts.spacing_x.ok_or_else(|| {
            anyhow::anyhow!("--spacing-x <meters> is required when --commodity custom.")
        })?;
        let pat = match opts.pattern.as_deref() {
            Some("triangle") => PlantingPattern::Triangle,
            _ => PlantingPattern::Square,
        };
        let sy = opts.spacing_y.unwrap_or(sx);
        (
            "Custom Commodity".to_string(),
            pat,
            sx,
            sy,
            "User-defined custom planting spacing".to_string(),
        )
    } else if let Some(preset) = find_commodity_preset(&commodity_key) {
        (
            preset.label.to_string(),
            preset.pattern,
            preset.spacing_x_m,
            preset.spacing_y_m,
            preset.source.to_string(),
        )
    } else {
        let valid: Vec<&str> = COMMODITY_PRESETS.iter().map(|p| p.id).collect();
        bail!(
            "Unknown --commodity '{}'. Valid presets: {}, custom",
            opts.commodity,
            valid.join(", ")
        );
    };

    // Apply optional user overrides
    let mut overridden = false;
    if let Some(p_str) = opts.pattern.as_deref() {
        pattern = if p_str == "triangle" {
            PlantingPattern::Triangle
        } else {
            PlantingPattern::Square
        };
        overridden = true;
    }
    if let Some(sx) = opts.spacing_x {
        dx = sx;
        if opts.spacing_y.is_none() && pattern == PlantingPattern::Triangle {
            dy = sx;
        }
        overridden = true;
    }
    if let Some(sy) = opts.spacing_y {
        dy = sy;
        overridden = true;
    }
    if !dx.is_finite() || dx <= 0.0 || !dy.is_finite() || dy <= 0.0 {
        bail!("Planting spacing must be positive finite numbers in meters.");
    }
    if overridden && commodity_key != "custom" {
        source = format!("{source} (spacing/pattern overridden by user)");
    }

    let density = trees_per_hectare(pattern, dx, dy);
    let (buffer_m, buffer_preset_used) =
        resolve_buffer_distance(opts.exclude_buffer_m, opts.buffer_preset.as_deref())?;
    let excl_layers = load_exclusion_layers(
        &opts.exclude,
        buffer_m,
        opts.peat_depth_field.as_deref(),
        opts.peat_min_depth_m,
    )?;
    let all_excl_polys: Vec<PolyPart> = excl_layers
        .iter()
        .flat_map(|l| l.polys.iter().cloned())
        .collect();

    let fc = read_geojson_wgs84(&opts.input, 0.0)?;
    let feats = fc
        .get("features")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("No features found in {}", opts.input.display()))?;

    let mut rows = Vec::new();
    let mut tot_gross = 0.0;
    let mut tot_excl = 0.0;
    let mut tot_unprod = 0.0;
    let mut tot_eff = 0.0;
    let mut tot_trees = 0u64;
    let mut tot_seedlings = 0u64;

    for (idx, feat) in feats.iter().enumerate() {
        let props = feat
            .get("properties")
            .and_then(|p| p.as_object())
            .cloned()
            .unwrap_or_default();
        let Some(geom) = feat.get("geometry") else {
            continue;
        };
        let SimpleGeom::Polygon(parts) = parse_geometry(geom) else {
            continue;
        };
        if parts.is_empty() {
            continue;
        }
        let plot_id = opts
            .id_field
            .as_deref()
            .and_then(|f| get_prop_str(&props, &[f]))
            .or_else(|| {
                get_prop_str(
                    &props,
                    &["BLOK", "PLOT_ID", "BLOCK_ID", "ID", "NAMA", "NAME"],
                )
            })
            .unwrap_or_else(|| format!("BLOK_{:03}", idx + 1));

        let gross_ha = polygon_parts_area_ha(&parts);
        let excluded_ha = exact_intersection_area_ha(&parts, &all_excl_polys).min(gross_ha);
        let net_after_excl = (gross_ha - excluded_ha).max(0.0);
        let unproductive_ha = net_after_excl * (opts.unproductive_pct / 100.0);
        let effective_ha = (net_after_excl - unproductive_ha).max(0.0);
        let trees = (effective_ha * density).round() as u64;
        let seedlings = ((trees as f64) * (1.0 + opts.reserve_pct / 100.0)).ceil() as u64;

        tot_gross += gross_ha;
        tot_excl += excluded_ha;
        tot_unprod += unproductive_ha;
        tot_eff += effective_ha;
        tot_trees += trees;
        tot_seedlings += seedlings;

        rows.push(PopulationPlotRow {
            plot_id,
            gross_ha: (gross_ha * 10_000.0).round() / 10_000.0,
            excluded_ha: (excluded_ha * 10_000.0).round() / 10_000.0,
            unproductive_ha: (unproductive_ha * 10_000.0).round() / 10_000.0,
            effective_ha: (effective_ha * 10_000.0).round() / 10_000.0,
            trees,
            seedlings_with_reserve: seedlings,
        });
    }

    if rows.is_empty() {
        bail!(
            "No Polygon/MultiPolygon features found in {}",
            opts.input.display()
        );
    }

    let summary_json = json!({
        "commodity": commodity_key,
        "commodity_label": label,
        "source": source,
        "pattern": pattern.as_str(),
        "pattern_label": pattern.label(),
        "spacing_x_m": dx,
        "spacing_y_m": dy,
        "trees_per_ha": (density * 100.0).round() / 100.0,
        "unproductive_pct": opts.unproductive_pct,
        "reserve_pct": opts.reserve_pct,
        "exclude_buffer_m": buffer_m,
        "buffer_preset": buffer_preset_used.map(|b| b.id),
        "totals": {
            "plots": rows.len(),
            "gross_ha": (tot_gross * 10_000.0).round() / 10_000.0,
            "excluded_ha": (tot_excl * 10_000.0).round() / 10_000.0,
            "unproductive_ha": (tot_unprod * 10_000.0).round() / 10_000.0,
            "effective_ha": (tot_eff * 10_000.0).round() / 10_000.0,
            "trees": tot_trees,
            "seedlings_with_reserve": tot_seedlings
        },
        "plots": rows
    });

    if let Some(out_path) = &opts.out {
        check_out_safe(out_path, &[opts.input.as_path()])?;
        ensure_parent(out_path)?;
        let ext = out_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("md")
            .to_ascii_lowercase();
        let content = match ext.as_str() {
            "json" => serde_json::to_string_pretty(&summary_json)?,
            "csv" => render_population_csv(&rows),
            _ => render_population_markdown(&summary_json, &rows),
        };
        fs::write(out_path, content)?;
    }

    if opts.json {
        println!("{}", serde_json::to_string_pretty(&summary_json)?);
    } else if !crate::engine::quiet_enabled() {
        println!(
            "{}",
            "GeoKit Plantation Effective Area & Population"
                .bold()
                .cyan()
        );
        println!("  Commodity : {} ({})", label, source);
        println!(
            "  Spacing   : {:.2} x {:.2} m [{}] -> {:.2} pokok/ha",
            dx,
            dy,
            pattern.label(),
            density
        );
        if opts.unproductive_pct > 0.0 || opts.reserve_pct > 0.0 {
            println!(
                "  Adjust    : unproductive -{:.1}% | seedling reserve +{:.1}%",
                opts.unproductive_pct, opts.reserve_pct
            );
        }

        let mut table = Table::new();
        table
            .load_style(UTF8_FULL)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .set_header(vec![
                "Block/Plot",
                "Gross (ha)",
                "Excluded (ha)",
                "Unprod. (ha)",
                "Effective (ha)",
                "Trees",
                "Seedlings (+Res)",
            ]);
        for r in &rows {
            table.add_row(vec![
                Cell::new(&r.plot_id),
                Cell::new(format!("{:.4}", r.gross_ha)),
                Cell::new(format!("{:.4}", r.excluded_ha)),
                Cell::new(format!("{:.4}", r.unproductive_ha)),
                Cell::new(format!("{:.4}", r.effective_ha)),
                Cell::new(r.trees),
                Cell::new(r.seedlings_with_reserve),
            ]);
        }
        table.add_row(vec![
            Cell::new("TOTAL"),
            Cell::new(format!("{tot_gross:.4}")),
            Cell::new(format!("{tot_excl:.4}")),
            Cell::new(format!("{tot_unprod:.4}")),
            Cell::new(format!("{tot_eff:.4}")),
            Cell::new(tot_trees),
            Cell::new(tot_seedlings),
        ]);
        println!("{table}");
        if let Some(p) = &opts.out {
            println!("  {} {}", "Wrote:".green().bold(), p.display());
        }
    }
    Ok(())
}

fn render_population_markdown(summary: &Value, rows: &[PopulationPlotRow]) -> String {
    let mut md = String::new();
    md.push_str("# Plantation Effective Area & Tree Population Report\n\n");
    md.push_str(&format!(
        "- **Commodity:** {} (`{}`)\n- **Reference Standard:** {}\n- **Pattern & Spacing:** {} ({:.2} x {:.2} m -> **{:.2} pokok/ha**)\n- **Unproductive Infrastructure Deduction:** {:.1}%\n- **Seedling Reserve (Sulaman):** {:.1}%\n\n",
        summary["commodity_label"].as_str().unwrap_or(""),
        summary["commodity"].as_str().unwrap_or(""),
        summary["source"].as_str().unwrap_or(""),
        summary["pattern_label"].as_str().unwrap_or(""),
        summary["spacing_x_m"].as_f64().unwrap_or(0.0),
        summary["spacing_y_m"].as_f64().unwrap_or(0.0),
        summary["trees_per_ha"].as_f64().unwrap_or(0.0),
        summary["unproductive_pct"].as_f64().unwrap_or(0.0),
        summary["reserve_pct"].as_f64().unwrap_or(0.0),
    ));
    md.push_str("| Block / Plot | Gross (ha) | Excluded (ha) | Unproductive (ha) | Effective (ha) | Trees | Seedlings (+Reserve) |\n");
    md.push_str("|---|---:|---:|---:|---:|---:|---:|\n");
    for r in rows {
        md.push_str(&format!(
            "| {} | {:.4} | {:.4} | {:.4} | {:.4} | {} | {} |\n",
            r.plot_id.replace('|', "/"),
            r.gross_ha,
            r.excluded_ha,
            r.unproductive_ha,
            r.effective_ha,
            r.trees,
            r.seedlings_with_reserve
        ));
    }
    let t = &summary["totals"];
    md.push_str(&format!(
        "| **TOTAL** | **{:.4}** | **{:.4}** | **{:.4}** | **{:.4}** | **{}** | **{}** |\n",
        t["gross_ha"].as_f64().unwrap_or(0.0),
        t["excluded_ha"].as_f64().unwrap_or(0.0),
        t["unproductive_ha"].as_f64().unwrap_or(0.0),
        t["effective_ha"].as_f64().unwrap_or(0.0),
        t["trees"].as_u64().unwrap_or(0),
        t["seedlings_with_reserve"].as_u64().unwrap_or(0),
    ));
    md
}

fn render_population_csv(rows: &[PopulationPlotRow]) -> String {
    let mut csv = String::from(
        "plot_id,gross_ha,excluded_ha,unproductive_ha,effective_ha,trees,seedlings_with_reserve\n",
    );
    for r in rows {
        csv.push_str(&format!(
            "{},{:.4},{:.4},{:.4},{:.4},{},{}\n",
            csv_escape(&r.plot_id),
            r.gross_ha,
            r.excluded_ha,
            r.unproductive_ha,
            r.effective_ha,
            r.trees,
            r.seedlings_with_reserve
        ));
    }
    csv
}

// ============================================================================
// Subcommand 3: `geokit agri slope-guide` (Permentan No. 47/2006)
// ============================================================================

#[derive(Debug, Clone, Serialize)]
struct SlopeClassDef {
    class_id: usize,
    label: String,
    range_pct: String,
    min_pct: f64,
    max_pct: Option<f64>,
    seasonal_ratio_max_pct: Option<f64>,
    perennial_ratio_min_pct: Option<f64>,
    recommendation: String,
}

#[derive(Debug, Clone, Serialize)]
struct SlopeClassSummary {
    class_id: usize,
    label: String,
    range_pct: String,
    area_ha: f64,
    share_pct: f64,
    count: usize,
    max_seasonal_ha: Option<f64>,
    min_perennial_ha: Option<f64>,
    recommendation: String,
}

fn default_permentan_47_classes() -> Vec<SlopeClassDef> {
    vec![
        SlopeClassDef {
            class_id: 1,
            label: "Datar - Agak Landai".into(),
            range_pct: "< 8%".into(),
            min_pct: 0.0,
            max_pct: Some(8.0),
            seasonal_ratio_max_pct: Some(100.0),
            perennial_ratio_min_pct: Some(0.0),
            recommendation: "Sesuai tanaman semusim & tahunan; pengolahan tanah sejajar kontur."
                .into(),
        },
        SlopeClassDef {
            class_id: 2,
            label: "Landai".into(),
            range_pct: "8% - 15%".into(),
            min_pct: 8.0,
            max_pct: Some(15.0),
            seasonal_ratio_max_pct: Some(75.0),
            perennial_ratio_min_pct: Some(25.0),
            recommendation:
                "Tanaman semusim dengan konservasi ringan: strip rumput, teras guludan/kredit."
                    .into(),
        },
        SlopeClassDef {
            class_id: 3,
            label: "Agak Curam".into(),
            range_pct: "15% - 25%".into(),
            min_pct: 15.0,
            max_pct: Some(25.0),
            seasonal_ratio_max_pct: Some(50.0),
            perennial_ratio_min_pct: Some(50.0),
            recommendation:
                "Proporsi maks 50% semusim : min 50% tahunan; wajib teras bangku + penguat teras (vetiver)."
                    .into(),
        },
        SlopeClassDef {
            class_id: 4,
            label: "Curam".into(),
            range_pct: "25% - 40%".into(),
            min_pct: 25.0,
            max_pct: Some(40.0),
            seasonal_ratio_max_pct: Some(25.0),
            perennial_ratio_min_pct: Some(75.0),
            recommendation:
                "Proporsi maks 25% semusim : min 75% tahunan; teras kebun/individu, tanpa clean weeding."
                    .into(),
        },
        SlopeClassDef {
            class_id: 5,
            label: "Sangat Curam (Lindung)".into(),
            range_pct: "> 40%".into(),
            min_pct: 40.0,
            max_pct: None,
            seasonal_ratio_max_pct: Some(0.0),
            perennial_ratio_min_pct: Some(100.0),
            recommendation:
                "0% semusim : 100% tanaman tahunan/hutan konservasi; dilarang budidaya semusim intensif."
                    .into(),
        },
    ]
}

fn build_custom_slope_classes(breaks_csv: &str) -> Result<Vec<SlopeClassDef>> {
    let mut vals: Vec<f64> = Vec::new();
    for tok in breaks_csv.split(',') {
        let v: f64 = tok
            .trim()
            .parse()
            .with_context(|| format!("Invalid slope break value '{tok}'"))?;
        if !v.is_finite() || v <= 0.0 {
            bail!("Custom slope breaks must be positive finite percentages: '{tok}'");
        }
        vals.push(v);
    }
    if vals.is_empty() {
        bail!("--breaks must specify at least one positive threshold.");
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    vals.dedup_by(|a, b| (*a - *b).abs() < 1e-9);

    let mut classes = Vec::with_capacity(vals.len() + 1);
    let mut prev = 0.0;
    for (idx, &b) in vals.iter().enumerate() {
        let range = if idx == 0 {
            format!("< {b:.1}%")
        } else {
            format!("{prev:.1}% - {b:.1}%")
        };
        classes.push(SlopeClassDef {
            class_id: idx + 1,
            label: format!("Custom Class {}", idx + 1),
            range_pct: range,
            min_pct: prev,
            max_pct: Some(b),
            seasonal_ratio_max_pct: None,
            perennial_ratio_min_pct: None,
            recommendation: "User-defined custom slope overlay class.".into(),
        });
        prev = b;
    }
    classes.push(SlopeClassDef {
        class_id: vals.len() + 1,
        label: format!("Custom Class {}", vals.len() + 1),
        range_pct: format!("> {prev:.1}%"),
        min_pct: prev,
        max_pct: None,
        seasonal_ratio_max_pct: None,
        perennial_ratio_min_pct: None,
        recommendation: "User-defined custom slope overlay class.".into(),
    });
    Ok(classes)
}

fn classify_slope_value(slope_pct: f64, classes: &[SlopeClassDef]) -> usize {
    for (idx, c) in classes.iter().enumerate() {
        if let Some(mx) = c.max_pct {
            if slope_pct < mx {
                return idx;
            }
        } else {
            return idx;
        }
    }
    classes.len().saturating_sub(1)
}

fn normalize_slope_pct(raw: f64, units: &str) -> f64 {
    let v = raw.abs();
    if units == "deg" {
        v.min(89.9).to_radians().tan() * 100.0
    } else {
        v
    }
}

fn parse_asc_slope_samples(path: &Path, units: &str) -> Result<Vec<(f64, f64)>> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("Failed to read ASCII grid {}", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    let mut ncols: Option<usize> = None;
    let mut nrows: Option<usize> = None;
    let mut yllcorner: f64 = 0.0;
    let mut cellsize: Option<f64> = None;
    let mut nodata: f64 = -9999.0;
    let mut data_start_line = 0usize;

    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let mut parts = line.split_whitespace();
        let Some(k) = parts.next() else {
            continue;
        };
        let kl = k.to_ascii_lowercase();
        let Some(v) = parts.next() else {
            data_start_line = i;
            break;
        };
        match kl.as_str() {
            "ncols" => ncols = v.parse().ok(),
            "nrows" => nrows = v.parse().ok(),
            "xllcorner" | "xllcenter" => {}
            "yllcorner" | "yllcenter" => yllcorner = v.parse().unwrap_or(0.0),
            "cellsize" => cellsize = v.parse().ok(),
            "nodata_value" => nodata = v.parse().unwrap_or(-9999.0),
            _ => {
                data_start_line = i;
                break;
            }
        }
        data_start_line = i + 1;
    }

    let cs = cellsize.ok_or_else(|| anyhow::anyhow!("Missing cellsize in {}", path.display()))?;
    let nr = nrows.unwrap_or(1);
    let _nc = ncols.unwrap_or(0);
    // Detect whether cellsize is in geographic degrees (< 1.0) vs projected meters
    let pixel_ha = if cs > 0.0 && cs < 1.0 {
        let mid_lat = yllcorner + 0.5 * (nr as f64) * cs;
        let (m_lon, m_lat) = meters_per_deg(mid_lat);
        (cs * m_lon) * (cs * m_lat) / 10_000.0
    } else {
        (cs * cs) / 10_000.0
    };

    let mut samples = Vec::new();
    for line in &lines[data_start_line..] {
        for tok in line.split_whitespace() {
            if let Ok(v) = tok.parse::<f64>() {
                if v.is_finite() && (v - nodata).abs() > 1e-6 {
                    samples.push((normalize_slope_pct(v, units), pixel_ha));
                }
            }
        }
    }
    Ok(samples)
}

fn load_slope_samples(
    input: &Path,
    slope_field: Option<&str>,
    area_field: Option<&str>,
    units: &str,
) -> Result<(Vec<(f64, f64)>, String)> {
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "shp" | "geojson" | "json" => {
            check_shapefile_bundle(input)?;
            let field = slope_field.ok_or_else(|| {
                anyhow::anyhow!(
                    "--slope-field <column> is required for vector input {}",
                    input.display()
                )
            })?;
            let fc = read_geojson_wgs84(input, 0.0)?;
            let feats = fc
                .get("features")
                .and_then(|v| v.as_array())
                .ok_or_else(|| anyhow::anyhow!("No features in {}", input.display()))?;
            let mut out = Vec::new();
            for feat in feats {
                let Some(props) = feat.get("properties").and_then(|p| p.as_object()) else {
                    continue;
                };
                let Some(s_val) = get_prop_f64(props, &[field]) else {
                    continue;
                };
                let area_ha = if let Some(af) = area_field {
                    get_prop_f64(props, &[af]).unwrap_or(0.0)
                } else if let Some(geom) = feat.get("geometry") {
                    match parse_geometry(geom) {
                        SimpleGeom::Polygon(parts) => polygon_parts_area_ha(&parts),
                        _ => 1.0,
                    }
                } else {
                    1.0
                };
                out.push((normalize_slope_pct(s_val, units), area_ha));
            }
            Ok((out, format!("Vector ({ext}) field '{field}'")))
        }
        "csv" => {
            let field = slope_field.ok_or_else(|| {
                anyhow::anyhow!(
                    "--slope-field <column> is required for CSV input {}",
                    input.display()
                )
            })?;
            let text = fs::read_to_string(input)?;
            let mut lines = text
                .trim_start_matches('\u{feff}')
                .lines()
                .filter(|l| !l.trim().is_empty());
            let header = lines
                .next()
                .ok_or_else(|| anyhow::anyhow!("Empty CSV file: {}", input.display()))?;
            let cols: Vec<String> = header
                .split(',')
                .map(|s| s.trim().trim_matches('"').to_string())
                .collect();
            let s_idx = cols
                .iter()
                .position(|c| c.eq_ignore_ascii_case(field))
                .ok_or_else(|| anyhow::anyhow!("Slope column '{field}' not found in CSV header"))?;
            let a_idx =
                area_field.and_then(|af| cols.iter().position(|c| c.eq_ignore_ascii_case(af)));
            let mut out = Vec::new();
            for line in lines {
                let parts: Vec<&str> = line.split(',').collect();
                let Some(raw_s) = parts.get(s_idx) else {
                    continue;
                };
                if let Ok(sv) = raw_s.trim().trim_matches('"').parse::<f64>() {
                    if sv.is_finite() {
                        let ha = a_idx
                            .and_then(|i| parts.get(i))
                            .and_then(|s| s.trim().trim_matches('"').parse::<f64>().ok())
                            .unwrap_or(1.0);
                        out.push((normalize_slope_pct(sv, units), ha.max(0.0)));
                    }
                }
            }
            Ok((out, format!("CSV field '{field}'")))
        }
        "asc" => {
            let samples = parse_asc_slope_samples(input, units)?;
            Ok((samples, "ESRI ASCII Grid (.asc)".into()))
        }
        "tif" | "tiff" => {
            let gdal = detect_gdal();
            let Some(ref gt) = gdal.gdal_translate else {
                bail!(
                    "Reading GeoTIFF slope rasters requires GDAL (`gdal_translate`). Convert to .asc or pass a vector/CSV with --slope-field."
                );
            };
            let tmp = tempfile::tempdir()?;
            let asc_path = tmp.path().join("slope.asc");
            let mut cmd = std::process::Command::new(gt);
            crate::engine::gdal::apply_gdal_env(&mut cmd, &gdal);
            let output = cmd
                .args(["-of", "AAIGrid"])
                .arg(input)
                .arg(&asc_path)
                .output()
                .context("Failed to run gdal_translate for slope GeoTIFF")?;
            if !output.status.success() {
                bail!(
                    "gdal_translate failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            let samples = parse_asc_slope_samples(&asc_path, units)?;
            Ok((samples, "GeoTIFF raster (via GDAL)".into()))
        }
        other => bail!(
            "Unsupported slope input format '.{other}'. Use .shp, .geojson, .csv, .asc, or .tif."
        ),
    }
}

fn run_slope_guide(
    input: &Path,
    slope_field: Option<&str>,
    area_field: Option<&str>,
    units: &str,
    breaks: Option<&str>,
    out: Option<&Path>,
    json_out: bool,
) -> Result<()> {
    if !input.is_file() {
        bail!("Input file does not exist: {}", input.display());
    }
    let (classes, standard_label) = if let Some(b) = breaks {
        (
            build_custom_slope_classes(b)?,
            format!("Custom user slope breaks ({b}%)"),
        )
    } else {
        (
            default_permentan_47_classes(),
            CITATION_SLOPE_ID.to_string(),
        )
    };

    let (samples, source_kind) = load_slope_samples(input, slope_field, area_field, units)?;
    if samples.is_empty() {
        bail!("No valid slope observations found in {}", input.display());
    }

    let mut accum: BTreeMap<usize, (f64, usize)> = BTreeMap::new();
    let mut total_ha = 0.0;
    for &(slope_pct, ha) in &samples {
        let ci = classify_slope_value(slope_pct, &classes);
        let entry = accum.entry(ci).or_insert((0.0, 0));
        entry.0 += ha;
        entry.1 += 1;
        total_ha += ha;
    }

    let mut rows: Vec<SlopeClassSummary> = Vec::with_capacity(classes.len());
    let mut total_max_seasonal_ha = 0.0;
    let mut total_min_perennial_ha = 0.0;
    let has_ratios = breaks.is_none();

    for (idx, c) in classes.iter().enumerate() {
        let (area_ha, count) = accum.get(&idx).copied().unwrap_or((0.0, 0));
        let share_pct = if total_ha > 0.0 {
            (area_ha / total_ha) * 100.0
        } else {
            0.0
        };
        let max_seasonal_ha = c.seasonal_ratio_max_pct.map(|p| area_ha * (p / 100.0));
        let min_perennial_ha = c.perennial_ratio_min_pct.map(|p| area_ha * (p / 100.0));
        if let Some(s) = max_seasonal_ha {
            total_max_seasonal_ha += s;
        }
        if let Some(p) = min_perennial_ha {
            total_min_perennial_ha += p;
        }
        rows.push(SlopeClassSummary {
            class_id: c.class_id,
            label: c.label.clone(),
            range_pct: c.range_pct.clone(),
            area_ha: (area_ha * 10_000.0).round() / 10_000.0,
            share_pct: (share_pct * 100.0).round() / 100.0,
            count,
            max_seasonal_ha: max_seasonal_ha.map(|v| (v * 10_000.0).round() / 10_000.0),
            min_perennial_ha: min_perennial_ha.map(|v| (v * 10_000.0).round() / 10_000.0),
            recommendation: c.recommendation.clone(),
        });
    }

    let summary_json = json!({
        "standard": standard_label,
        "input": input.display().to_string(),
        "source_kind": source_kind,
        "input_units": units,
        "total_observations": samples.len(),
        "total_area_ha": (total_ha * 10_000.0).round() / 10_000.0,
        "max_seasonal_total_ha": has_ratios.then_some((total_max_seasonal_ha * 10_000.0).round() / 10_000.0),
        "min_perennial_total_ha": has_ratios.then_some((total_min_perennial_ha * 10_000.0).round() / 10_000.0),
        "classes": rows
    });

    if let Some(out_path) = out {
        check_out_safe(out_path, &[input])?;
        ensure_parent(out_path)?;
        let ext = out_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("md")
            .to_ascii_lowercase();
        let content = match ext.as_str() {
            "json" => serde_json::to_string_pretty(&summary_json)?,
            "csv" => render_slope_csv(&rows),
            _ => render_slope_markdown(&summary_json, &rows),
        };
        fs::write(out_path, content)?;
    }

    if json_out {
        println!("{}", serde_json::to_string_pretty(&summary_json)?);
    } else if !crate::engine::quiet_enabled() {
        println!(
            "{}",
            "GeoKit Agricultural Slope Conservation Guide".bold().cyan()
        );
        println!("  Standard : {}", standard_label);
        println!(
            "  Input    : {} [{}] | Total {:.4} ha ({} obs)",
            input.display(),
            source_kind,
            total_ha,
            samples.len()
        );
        let mut table = Table::new();
        table
            .load_style(UTF8_FULL)
            .set_content_arrangement(ContentArrangement::Dynamic)
            .set_header(vec![
                "Class",
                "Slope (%)",
                "Area (ha)",
                "Share (%)",
                "Max Semusim (ha)",
                "Min Tahunan (ha)",
                "Conservation Guidance",
            ]);
        for r in &rows {
            table.add_row(vec![
                Cell::new(&r.label),
                Cell::new(&r.range_pct),
                Cell::new(format!("{:.4}", r.area_ha)),
                Cell::new(format!("{:.2}%", r.share_pct)),
                Cell::new(
                    r.max_seasonal_ha
                        .map(|v| format!("{v:.4}"))
                        .unwrap_or_else(|| "-".into()),
                ),
                Cell::new(
                    r.min_perennial_ha
                        .map(|v| format!("{v:.4}"))
                        .unwrap_or_else(|| "-".into()),
                ),
                Cell::new(&r.recommendation),
            ]);
        }
        println!("{table}");
        if let Some(p) = out {
            println!("  {} {}", "Wrote:".green().bold(), p.display());
        }
    }
    Ok(())
}

fn render_slope_markdown(summary: &Value, rows: &[SlopeClassSummary]) -> String {
    let mut md = String::new();
    md.push_str("# Agricultural Slope Conservation Guide\n\n");
    md.push_str(&format!(
        "- **Standard:** {}\n- **Input:** `{}` ({})\n- **Total Area:** {:.4} ha ({} observations)\n\n",
        summary["standard"].as_str().unwrap_or(""),
        summary["input"].as_str().unwrap_or(""),
        summary["source_kind"].as_str().unwrap_or(""),
        summary["total_area_ha"].as_f64().unwrap_or(0.0),
        summary["total_observations"].as_u64().unwrap_or(0),
    ));
    md.push_str("| Class | Slope (%) | Area (ha) | Share (%) | Max Seasonal (ha) | Min Perennial (ha) | Conservation Guidance |\n");
    md.push_str("|---|---|---:|---:|---:|---:|---|\n");
    for r in rows {
        md.push_str(&format!(
            "| {} | {} | {:.4} | {:.2}% | {} | {} | {} |\n",
            r.label,
            r.range_pct,
            r.area_ha,
            r.share_pct,
            r.max_seasonal_ha
                .map(|v| format!("{v:.4}"))
                .unwrap_or_else(|| "-".into()),
            r.min_perennial_ha
                .map(|v| format!("{v:.4}"))
                .unwrap_or_else(|| "-".into()),
            r.recommendation.replace('|', "/")
        ));
    }
    md
}

fn render_slope_csv(rows: &[SlopeClassSummary]) -> String {
    let mut csv = String::from(
        "class_id,label,range_pct,area_ha,share_pct,count,max_seasonal_ha,min_perennial_ha,recommendation\n",
    );
    for r in rows {
        csv.push_str(&format!(
            "{},{},{},{:.4},{:.2},{},{},{},{}\n",
            r.class_id,
            csv_escape(&r.label),
            csv_escape(&r.range_pct),
            r.area_ha,
            r.share_pct,
            r.count,
            r.max_seasonal_ha
                .map(|v| format!("{v:.4}"))
                .unwrap_or_default(),
            r.min_perennial_ha
                .map(|v| format!("{v:.4}"))
                .unwrap_or_default(),
            csv_escape(&r.recommendation)
        ));
    }
    csv
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_official_commodity_planting_densities() {
        // PPKS Sawit 9x9x9 m equilateral triangle -> ~142.5 (~143 pokok/ha)
        let sawit = find_commodity_preset("sawit").unwrap();
        let d_sawit = trees_per_hectare(sawit.pattern, sawit.spacing_x_m, sawit.spacing_y_m);
        assert!((d_sawit - 142.5).abs() < 0.2, "d_sawit={d_sawit}");

        // PPKS Sawit mineral 9.2 m -> ~136.4 (~136 pokok/ha)
        let mineral = find_commodity_preset("sawit-mineral").unwrap();
        let d_min = trees_per_hectare(mineral.pattern, mineral.spacing_x_m, mineral.spacing_y_m);
        assert!((d_min - 136.4).abs() < 0.2, "d_min={d_min}");

        // Puslitkoka Kopi Arabika 2.5x2.0 m -> 2,000 pokok/ha
        let arabika = find_commodity_preset("kopi-arabika").unwrap();
        let d_arab = trees_per_hectare(arabika.pattern, arabika.spacing_x_m, arabika.spacing_y_m);
        assert!((d_arab - 2000.0).abs() < 1e-6);

        // Puslitkoka Kakao 3x3 m -> 1,111.11 pokok/ha
        let kakao = find_commodity_preset("kakao").unwrap();
        let d_kakao = trees_per_hectare(kakao.pattern, kakao.spacing_x_m, kakao.spacing_y_m);
        assert!((d_kakao - 1111.11).abs() < 0.05);

        // Puslit Karet 6x3 m -> 555.56 pokok/ha
        let karet = find_commodity_preset("karet").unwrap();
        let d_karet = trees_per_hectare(karet.pattern, karet.spacing_x_m, karet.spacing_y_m);
        assert!((d_karet - 555.56).abs() < 0.05);
    }

    #[test]
    fn test_official_indonesian_riparian_buffer_presets() {
        assert_eq!(
            find_buffer_preset("sungai-besar").unwrap().distance_m,
            100.0
        );
        assert_eq!(find_buffer_preset("sungai-kecil").unwrap().distance_m, 50.0);
        assert_eq!(find_buffer_preset("danau").unwrap().distance_m, 50.0);
        assert_eq!(find_buffer_preset("mata-air").unwrap().distance_m, 200.0);
    }

    #[test]
    fn test_self_intersection_bowtie_detection() {
        let bowtie = vec![
            [110.0, -7.0],
            [110.01, -6.99],
            [110.01, -7.0],
            [110.0, -6.99],
            [110.0, -7.0],
        ];
        assert!(ring_has_self_intersection(&bowtie));

        let clean_sq = vec![
            [110.0, -7.0],
            [110.01, -7.0],
            [110.01, -6.99],
            [110.0, -6.99],
            [110.0, -7.0],
        ];
        assert!(!ring_has_self_intersection(&clean_sq));
    }

    #[test]
    fn test_exact_slab_intersection_no_double_counting_overlapping_exclusions() {
        // 100m x 100m square = 1.0 ha around (110.0, 0.0)
        let (m_lon, m_lat) = meters_per_deg(0.0);
        let dx = 100.0 / m_lon;
        let dy = 100.0 / m_lat;
        let make_box = |x0: f64, y0: f64, x1: f64, y1: f64| PolyPart {
            outer: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]],
            holes: vec![],
            bbox: (x0, y0, x1, y1),
        };
        let plot = vec![make_box(110.0, 0.0, 110.0 + dx, dy)];
        let area_ha = polygon_parts_area_ha(&plot);
        assert!((area_ha - 1.0).abs() < 0.005, "area_ha={area_ha}");

        // Two overlapping exclusion layers covering the exact same left half (0.5 ha)
        let excl1 = make_box(110.0, 0.0, 110.0 + 0.5 * dx, dy);
        let excl2 = make_box(110.0, 0.0, 110.0 + 0.5 * dx, dy);
        let ov_ha = exact_intersection_area_ha(&plot, &[excl1, excl2]);
        assert!(
            (ov_ha - 0.5).abs() < 0.005,
            "Overlapping exclusions must NOT double-count (expected 0.5 ha, got {ov_ha})"
        );
    }

    #[test]
    fn test_permentan_47_slope_classification_and_deg_conversion() {
        let classes = default_permentan_47_classes();
        assert_eq!(classify_slope_value(5.0, &classes), 0); // < 8%
        assert_eq!(classify_slope_value(12.0, &classes), 1); // 8-15%
        assert_eq!(classify_slope_value(20.0, &classes), 2); // 15-25%
        assert_eq!(classify_slope_value(32.0, &classes), 3); // 25-40%
        assert_eq!(classify_slope_value(45.0, &classes), 4); // > 40%

        // 45 degrees == 100% slope
        let pct_45 = normalize_slope_pct(45.0, "deg");
        assert!((pct_45 - 100.0).abs() < 0.01);
    }

    #[test]
    fn test_raw_geojson_precision_preserves_trailing_zeros_and_catches_truncated() {
        let raw = r#"{
          "type": "FeatureCollection",
          "features": [
            {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[111.600000, -2.500000]}},
            {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[111.601, -2.502]}},
            {"type":"Feature","properties":{},"geometry":null}
          ]
        }"#;
        let precs = extract_raw_geojson_coord_precisions(raw);
        assert_eq!(precs, vec![Some(6), Some(3)]);
    }
}
