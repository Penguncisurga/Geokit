//! `geokit qa --profile` (PR-K3): what the ArcGIS Pro runner measured on one layout, and the checks
//! every profile shares. Each check names its source; numbers come from the GeoKit catalogs in
//! `referensi_parameter/kartografi/`. FAIL = a number or rule of the source is broken; WARN = a
//! recommendation or an adaptation; INFO = not measurable here, or the source gives no number.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Print area below which a polygon needs a label or merging: colour fill 2 mm2, pattern 1 cm2.
pub const FGDC_COLOR_MM2: f64 = 2.0;
pub const FGDC_PATTERN_MM2: f64 = 100.0;
const FGDC_AREA_SOURCE: &str = "FGDC-STD-013-2006 §5.1.3 p. 25";
/// Thresholds the runner counts polygons against, in this order.
pub const AREA_THRESHOLDS_MM2: [f64; 2] = [FGDC_COLOR_MM2, FGDC_PATTERN_MM2];
const ZERO_LINE_SOURCE: &str =
    "GeoKit (owner decision 2026-12-08): a visible 0 pt line has no printed width";
const MIX_SOURCE: &str =
    "Elsevier artwork instructions (colour mode); GeoKit print catalog: do not mix RGB and CMYK in one file";
const LEGEND_SOURCE: &str = "GeoKit check: the legend matches the layers drawn";

#[derive(Debug, Deserialize)]
pub struct Facts {
    pub layout: String,
    pub page_mm: [f64; 2],
    pub color_model: ColorModels,
    pub colors: BTreeMap<String, u64>,
    pub frames: Vec<Frame>,
    pub main_frame: String,
    pub crs: Crs,
    pub elements: Vec<Element>,
    pub texts: Vec<Text>,
    pub strokes: Vec<Stroke>,
    pub legend_items: Vec<LegendItem>,
    pub layers: Vec<LayerFact>,
    pub polygons: Vec<PolygonFact>,
}

#[derive(Debug, Deserialize)]
pub struct ColorModels {
    pub layout: Option<String>,
    pub map: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Frame {
    pub name: String,
    pub visible: bool,
    pub bbox_mm: Option<[f64; 4]>,
    pub scale: Option<f64>,
    pub grids: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Crs {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub gcs: String,
    pub datum: String,
}

#[derive(Debug, Deserialize)]
pub struct Element {
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub cim_type: String,
    pub kind: String,
    pub visible: bool,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Color {
    pub model: String,
    pub values: Vec<f64>,
    pub alpha: f64,
}

#[derive(Debug, Deserialize)]
pub struct Text {
    #[serde(rename = "where")]
    pub place: String,
    pub role: String,
    pub size_pt: f64,
    pub color: Option<Color>,
    pub element: Option<String>,
    pub text: Option<String>,
    pub background: Option<Color>,
    pub anchor_mm: Option<[f64; 2]>,
}

#[derive(Debug, Deserialize)]
pub struct Stroke {
    #[serde(rename = "where")]
    pub place: String,
    pub width_pt: f64,
    pub grid: bool,
}

#[derive(Debug, Deserialize)]
pub struct LegendItem {
    pub name: Option<String>,
    pub layer: Option<String>,
    pub visible: bool,
}

#[derive(Debug, Deserialize)]
pub struct LayerFact {
    pub name: Option<String>,
    pub uri: Option<String>,
    pub kind: String,
    pub visible: bool,
    pub pattern_fill: bool,
}

#[derive(Debug, Deserialize)]
pub struct PolygonFact {
    pub layer: Option<String>,
    pub features: u64,
    pub below: Vec<u64>,
    pub skipped: Option<String>,
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "UPPERCASE")]
pub enum Status {
    Pass,
    Info,
    Warn,
    Fail,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Info => "INFO",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub dimension: &'static str,
    pub status: Status,
    pub message: String,
    pub source: &'static str,
}

pub const DIM_SCALE: &str = "scale and paper";
pub const DIM_CRS: &str = "CRS";
pub const DIM_PRINT: &str = "print legibility";
pub const DIM_COLOR: &str = "colour";
pub const DIM_ELEMENTS: &str = "map elements";

pub fn check(
    dimension: &'static str,
    status: Status,
    message: String,
    source: &'static str,
) -> Check {
    Check {
        dimension,
        status,
        message,
        source,
    }
}

impl Facts {
    pub fn main(&self) -> Option<&Frame> {
        self.frames.iter().find(|f| f.name == self.main_frame)
    }

    pub fn scale(&self) -> Option<f64> {
        self.main().and_then(|f| f.scale)
    }

    pub fn element(&self, name: &str) -> Option<&Element> {
        self.elements
            .iter()
            .find(|e| e.visible && e.name.as_deref() == Some(name))
    }

    pub fn has_kind(&self, needle: &str) -> bool {
        self.elements
            .iter()
            .any(|e| e.visible && (e.cim_type.contains(needle) || e.kind.contains(needle)))
    }

    /// Text of a text element, by name.
    pub fn text_of(&self, name: &str) -> Option<&str> {
        self.texts
            .iter()
            .find(|t| t.element.as_deref() == Some(name))
            .and_then(|t| t.text.as_deref())
    }

    pub fn any_text_contains(&self, needle: &str) -> bool {
        let n = needle.to_lowercase();
        self.texts
            .iter()
            .filter_map(|t| t.text.as_deref())
            .any(|t| t.to_lowercase().contains(&n))
    }

    pub fn graticule(&self) -> bool {
        self.main()
            .is_some_and(|f| f.grids.iter().any(|g| g == "CIMGraticule"))
    }
}

/// Checks every profile runs: 0 pt lines, small polygons, RGB/CMYK mixing, legend vs layers.
pub fn common_checks(f: &Facts) -> Vec<Check> {
    let mut out = vec![zero_lines(f)];
    out.extend(small_polygons(f));
    out.push(color_mix(f));
    out.extend(legend_sync(f));
    out
}

fn zero_lines(f: &Facts) -> Check {
    // A 0 pt stroke inside a grid is how a grid hides the line of a tick or label entry.
    let zero: Vec<&str> = f
        .strokes
        .iter()
        .filter(|s| !s.grid && s.width_pt <= 0.0)
        .map(|s| s.place.as_str())
        .collect();
    if zero.is_empty() {
        return check(
            DIM_PRINT,
            Status::Pass,
            "No visible 0 pt line.".into(),
            ZERO_LINE_SOURCE,
        );
    }
    check(
        DIM_PRINT,
        Status::Fail,
        format!("Visible lines of 0 pt: {}.", unique(&zero).join(", ")),
        ZERO_LINE_SOURCE,
    )
}

fn small_polygons(f: &Facts) -> Vec<Check> {
    let scale = f.scale().unwrap_or(0.0);
    f.polygons
        .iter()
        .map(|p| {
            let name = p.layer.as_deref().unwrap_or("?");
            if let Some(why) = &p.skipped {
                return check(
                    DIM_PRINT,
                    Status::Info,
                    format!("Polygon sizes of '{name}' not measured: {why}"),
                    FGDC_AREA_SOURCE,
                );
            }
            let pattern = f
                .layers
                .iter()
                .any(|l| l.visible && l.name.as_deref() == Some(name) && l.pattern_fill);
            let (k, limit, what) = if pattern {
                (1, "1 cm2", "patterned")
            } else {
                (0, "2 mm2", "colour-filled")
            };
            let n = p.below.get(k).copied().unwrap_or(0);
            if n == 0 {
                return check(
                    DIM_PRINT,
                    Status::Pass,
                    format!("'{name}': no {what} polygon prints smaller than {limit} at 1:{scale:.0}."),
                    FGDC_AREA_SOURCE,
                );
            }
            check(
                DIM_PRINT,
                Status::Warn,
                format!(
                    "'{name}': {n} of {} {what} polygons print smaller than {limit} at 1:{scale:.0}; label them (leader) or merge them.",
                    p.features
                ),
                FGDC_AREA_SOURCE,
            )
        })
        .collect()
}

const RGB_FAMILY: [&str; 3] = ["RGB", "HSV", "HSL"];

fn color_mix(f: &Facts) -> Check {
    let cmyk = f.colors.get("CMYK").copied().unwrap_or(0);
    let rgb: u64 = RGB_FAMILY
        .iter()
        .map(|m| f.colors.get(*m).copied().unwrap_or(0))
        .sum();
    if cmyk > 0 && rgb > 0 {
        return check(
            DIM_COLOR,
            Status::Fail,
            format!("The layout mixes {cmyk} CMYK and {rgb} RGB/HSV/HSL colours."),
            MIX_SOURCE,
        );
    }
    check(
        DIM_COLOR,
        Status::Pass,
        "Colours use one colour model.".into(),
        MIX_SOURCE,
    )
}

fn legend_sync(f: &Facts) -> Vec<Check> {
    if f.legend_items.is_empty() {
        return Vec::new();
    }
    let drawn = |uri: &Option<String>| {
        f.layers
            .iter()
            .any(|l| l.visible && l.uri.is_some() && l.uri == *uri)
    };
    let mut out = Vec::new();
    for item in f.legend_items.iter().filter(|i| i.visible) {
        if !drawn(&item.layer) {
            out.push(check(
                DIM_ELEMENTS,
                Status::Warn,
                format!(
                    "The legend lists '{}', which the map does not draw.",
                    item.name.as_deref().unwrap_or("?")
                ),
                LEGEND_SOURCE,
            ));
        }
    }
    let listed = |uri: &Option<String>| {
        f.legend_items
            .iter()
            .any(|i| i.visible && i.layer.is_some() && i.layer == *uri)
    };
    let missing: Vec<&str> = f
        .layers
        .iter()
        .filter(|l| l.visible && l.kind != "basemap" && !listed(&l.uri))
        .filter_map(|l| l.name.as_deref())
        .collect();
    if !missing.is_empty() {
        out.push(check(
            DIM_ELEMENTS,
            Status::Info,
            format!(
                "Drawn but not in the legend (fine if on purpose): {}.",
                missing.join(", ")
            ),
            LEGEND_SOURCE,
        ));
    }
    if out.is_empty() {
        out.push(check(
            DIM_ELEMENTS,
            Status::Pass,
            "The legend matches the layers drawn.".into(),
            LEGEND_SOURCE,
        ));
    }
    out
}

/// sRGB relative luminance (WCAG 2) of an RGB or Gray colour with values 0-255.
fn luminance(c: &Color) -> Option<f64> {
    let rgb = match (c.model.as_str(), c.values.as_slice()) {
        ("RGB", [r, g, b]) => [*r, *g, *b],
        ("Gray", [g]) => [*g, *g, *g],
        _ => return None,
    };
    let lin = |v: f64| {
        let s = v / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]))
}

/// WCAG contrast ratio of two colours, or None when one is not RGB/Gray.
pub fn contrast(a: &Color, b: &Color) -> Option<f64> {
    let (la, lb) = (luminance(a)?, luminance(b)?);
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    Some((hi + 0.05) / (lo + 0.05))
}

pub fn white() -> Color {
    Color {
        model: "RGB".into(),
        values: vec![255.0, 255.0, 255.0],
        alpha: 100.0,
    }
}

pub fn unique<'a>(items: &[&'a str]) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for i in items {
        if !out.contains(i) {
            out.push(i);
        }
    }
    out
}

/// Indonesian decimal with two places, as the CE90 sentence prints it ("1,41").
pub fn id_decimal(v: f64) -> String {
    format!("{v:.2}").replace('.', ",")
}
