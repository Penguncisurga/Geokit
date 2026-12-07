//! `geokit model validate`: checks a class map against an event inventory with the ratio of
//! effectiveness and the cumulative curve of Chung & Fabbri (2003). Polygon class map + event
//! points run natively (PR 1a); raster class maps, polygon inventories, --aoi, --score and
//! --inventory-where go through the ArcGIS Pro runner (PR 1b, `model_validate_pro`).

use anyhow::{bail, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::model_validate_report::{render_csv, render_markdown};
use super::rainfall::inside_rings;
use crate::gis::vector_read::{
    is_point_layer, prop_text, read_points_projected, read_polygons, PolygonFeature,
};

pub const METHOD_SOURCE: &str = "Chung, C.-J. F. & Fabbri, A. G. (2003). Validation of Spatial Prediction Models for Landslide Hazard Mapping. Natural Hazards 30: 451-472: ratio of effectiveness qt/(r alpha), eq. 1 p. 456; cumulative curve pp. 462, 468-469; success vs prediction rate pp. 460, 467-468. The same ratio is the frequency ratio of Lee, S. & Pradhan, B. (2007), Landslides 4: 33-41, p. 35 (Table 2, p. 36); area under the curve, p. 40";
pub const THRESHOLD_NOTE: &str = "Thresholds >3 or <0.2 (effective) and >6 or <0.1 (strongly effective) are the authors' experience (Chung & Fabbri 2003 p. 456), not a standard.";
pub const AUC_NOTE: &str = "AUC is the area under the cumulative curve with the whole square as 1 (Lee & Pradhan 2007 p. 40), computed by trapezoids between class steps; a random map gives the diagonal, area 0.5 (Chung & Fabbri 2003 p. 469). Neither source gives AUC quality thresholds, so none is given.";

/// Where the events are expected to gather (`--expect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Expect {
    /// In the heaviest classes (hazard): the curve starts from the last class of --class-order
    High,
    /// In the lightest classes: the curve starts from the first class of --class-order
    Low,
}

/// Whether the events were used to build the map (`--inventory-use`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum InventoryUse {
    /// Not used to build the map: the curve is a prediction-rate curve
    None,
    /// Used to build or fit the map: the curve is a success-rate curve
    Fitted,
}

/// How a polygon inventory is counted (`--inventory-mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum InventoryMode {
    /// Event area in each class (Chung & Fabbri 2003 pp. 452, 455-456)
    Area,
    /// One event per polygon, at its centroid
    Centroid,
}

/// Flags of `model validate`.
#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Class map: polygon .shp / .geojson, or an integer class raster (ArcGIS Pro), in a projected metric CRS
    pub(crate) input: PathBuf,
    /// Attribute holding the class name (required for polygons; for a raster, a text field of its attribute table, otherwise the cell value is the class)
    #[arg(long)]
    pub(crate) class_field: Option<String>,
    /// All class names, comma-separated, from lightest to heaviest (required: names differ between sources)
    #[arg(long, value_delimiter = ',', required = true)]
    pub(crate) class_order: Vec<String>,
    /// Events: point or polygon .shp / .geojson in the same CRS (polygons need ArcGIS Pro)
    #[arg(long)]
    pub(crate) inventory: PathBuf,
    /// SQL filter on the inventory, e.g. the source zone of landslide polygons (ArcGIS Pro)
    #[arg(long)]
    pub(crate) inventory_where: Option<String>,
    /// Polygon inventory: count the event area in each class (default) or one event at each centroid
    #[arg(long, value_enum)]
    pub(crate) inventory_mode: Option<InventoryMode>,
    /// Study area polygon: areas and events are counted inside it only (ArcGIS Pro)
    #[arg(long)]
    pub(crate) aoi: Option<PathBuf>,
    /// Continuous score raster (e.g. susceptibility index): adds a curve ranking every cell by score (ArcGIS Pro)
    #[arg(long)]
    pub(crate) score: Option<PathBuf>,
    /// Where events are expected to gather: high (heaviest classes) or low (lightest)
    #[arg(long, value_enum)]
    pub(crate) expect: Expect,
    /// Were these events used to build the map? none -> prediction rate, fitted -> success rate
    #[arg(long, value_enum)]
    pub(crate) inventory_use: InventoryUse,
    /// Event attribute used to name events in the report (default: feature number)
    #[arg(long)]
    pub(crate) id_field: Option<String>,
    /// Report output: .csv, .md or .json file, or a folder (writes validate.csv/.md/.json)
    #[arg(short, long)]
    pub(crate) out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    pub(crate) json: bool,
}

impl ValidateArgs {
    /// Every input file of the run (class map, inventory, optional AOI and score).
    pub(crate) fn input_paths(&self) -> Vec<&Path> {
        let mut v = vec![self.input.as_path(), self.inventory.as_path()];
        v.extend(self.aoi.as_deref());
        v.extend(self.score.as_deref());
        v
    }
}

/// One class in curve order: name, area (m2) and the events in it, as a count or, for a
/// polygon inventory counted by area, as event area (m2).
#[derive(Debug, Clone, PartialEq)]
pub struct ClassCount {
    pub name: String,
    pub area_m2: f64,
    pub events: f64,
}

/// Ratio of effectiveness qt/(r alpha) = (events share) / (area share); None when undefined.
pub fn ratio_of_effectiveness(events: f64, n: f64, area: f64, total_area: f64) -> Option<f64> {
    if n <= 0.0 || total_area <= 0.0 {
        return None;
    }
    ratio_from_shares(events / n, area / total_area)
}

/// Share of events over share of area (any common unit, e.g. both fractions or both percent).
pub fn ratio_from_shares(event_share: f64, area_share: f64) -> Option<f64> {
    (area_share > 0.0).then(|| event_share / area_share)
}

/// Label by the authors' thresholds (p. 456).
pub fn effectiveness_label(r: Option<f64>) -> &'static str {
    match r {
        Some(v) if !(0.1..=6.0).contains(&v) => "strongly effective",
        Some(v) if !(0.2..=3.0).contains(&v) => "effective",
        Some(_) => "not significant",
        None => "undefined",
    }
}

/// Cumulative curve from (0, 0) over the classes in curve order, and its area (trapezoids).
pub fn cumulative_curve(classes: &[ClassCount]) -> (Vec<[f64; 2]>, f64) {
    let total_area: f64 = classes.iter().map(|c| c.area_m2).sum();
    let n: f64 = classes.iter().map(|c| c.events).sum();
    let mut pts = vec![[0.0, 0.0]];
    let (mut a, mut e, mut auc) = (0.0, 0.0, 0.0);
    for c in classes {
        let (x0, y0) = (a / total_area, e / n);
        a += c.area_m2;
        e += c.events;
        let (x1, y1) = (a / total_area, e / n);
        auc += (x1 - x0) * (y0 + y1) / 2.0;
        pts.push([x1, y1]);
    }
    (pts, auc)
}

/// Class name of each polygon, checked against --class-order.
fn polygon_classes(
    feats: &[PolygonFeature],
    field: &str,
    order: &[String],
    path: &Path,
) -> Result<Vec<usize>> {
    let mut unknown: Vec<String> = Vec::new();
    let mut idx = Vec::with_capacity(feats.len());
    for (i, f) in feats.iter().enumerate() {
        let Some(name) = prop_text(&f.props, field) else {
            bail!(
                "Polygon {} of {} has no value in '{field}'.",
                i + 1,
                path.display()
            );
        };
        match order.iter().position(|c| c == &name) {
            Some(k) => idx.push(k),
            None => {
                if !unknown.contains(&name) {
                    unknown.push(name);
                }
            }
        }
    }
    if !unknown.is_empty() {
        bail!(
            "Classes not in --class-order: {}. List every class from lightest to heaviest.",
            unknown.join(", ")
        );
    }
    Ok(idx)
}

/// Raw counts of a run per class of --class-order (index = position in the order), from the
/// native reader or the ArcGIS Pro runner; every ratio and curve is computed from it in Rust.
#[derive(Debug, Default)]
pub struct Tally {
    pub crs: String,
    /// "polygon" or "raster"
    pub class_kind: &'static str,
    /// "point" or "polygon"
    pub inventory_kind: &'static str,
    /// Events are event area (m2), not a count
    pub by_area: bool,
    pub area: Vec<f64>,
    pub events: Vec<f64>,
    /// Inventory features after --inventory-where
    pub events_total: usize,
    pub outside: Vec<Value>,
    pub overlap: Vec<Value>,
    pub nodata: Vec<Value>,
    pub outside_aoi: Vec<Value>,
    /// Extra summary numbers (e.g. event area left out), copied as they are
    pub extra: serde_json::Map<String, Value>,
    pub score: Option<Vec<ScoreStep>>,
    /// How areas and events were counted
    pub rule: String,
}

/// One score value of --score: its area and the events on it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreStep {
    pub value: f64,
    pub area_m2: f64,
    pub events: f64,
}

pub const NATIVE_RULE: &str = "Polygon class map: planar polygon areas; an event point counts in the class polygon that contains it.";
const CURVE_REPORT_STEPS: usize = 10;

/// --class-order trimmed, at least two classes, none twice.
fn class_order(raw: &[String]) -> Result<Vec<String>> {
    let order: Vec<String> = raw
        .iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect();
    if order.len() < 2 {
        bail!("--class-order needs at least two classes, lightest to heaviest.");
    }
    if (1..order.len()).any(|i| order[..i].contains(&order[i])) {
        bail!("--class-order lists a class twice.");
    }
    Ok(order)
}

/// `.shp` / `.geojson` / `.json`: read as vector; anything else is taken as a raster.
pub(crate) fn is_vector_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "shp" | "geojson" | "json"))
}

/// True when the run needs ArcGIS Pro: raster class map, polygon inventory, --aoi, --score
/// or --inventory-where. Refuses flag combinations that cannot apply.
fn needs_pro(args: &ValidateArgs) -> Result<bool> {
    if !is_vector_file(&args.inventory) {
        bail!(
            "Unsupported inventory {} (use .shp or .geojson points or polygons).",
            args.inventory.display()
        );
    }
    let points = is_point_layer(&args.inventory)?;
    if points && args.inventory_mode.is_some() {
        bail!("--inventory-mode is for a polygon inventory; the inventory holds points.");
    }
    if is_vector_file(&args.input) && args.class_field.is_none() {
        bail!("--class-field is required for a polygon class map.");
    }
    Ok(!is_vector_file(&args.input)
        || !points
        || args.aoi.is_some()
        || args.score.is_some()
        || args.inventory_where.is_some())
}

pub fn run(args: ValidateArgs, propy: Option<&Path>) -> Result<()> {
    let (payload, written) = compute(&args, propy)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print!("{}", render_markdown(&payload));
        for f in &written {
            println!("Wrote {}", f.display());
        }
    }
    Ok(())
}

/// Validates and writes the reports of --out; returns the payload and the files written.
/// `model overlay --inventory` and `hazard landslide --inventory` call this on their class raster.
pub(crate) fn compute(args: &ValidateArgs, propy: Option<&Path>) -> Result<(Value, Vec<PathBuf>)> {
    for p in args.input_paths() {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.is_file() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    let order = class_order(&args.class_order)?;
    check_outputs(args)?;
    let tally = if needs_pro(args)? {
        if args.json {
            // Keep stdout pure JSON: the runner's progress lines would precede it.
            crate::engine::set_quiet(true);
        }
        super::model_validate_pro::tally(args, &order, propy)?
    } else {
        native_tally(args, &order)?
    };
    finish(args, &order, tally)
}

/// PR 1a path: polygon class map and event points, read natively.
fn native_tally(args: &ValidateArgs, order: &[String]) -> Result<Tally> {
    let field = args.class_field.as_deref().unwrap_or_default();
    let (polys, pcrs) = read_polygons(&args.input)?;
    let (events, ecrs) = read_points_projected(&args.inventory)?;
    if pcrs.key != ecrs.key {
        bail!(
            "The class map is in {} but the inventory is in {}. Reproject one with `geokit gp project`.",
            pcrs.label,
            ecrs.label
        );
    }
    if events.is_empty() {
        bail!(
            "The inventory {} has no points; validation needs events.",
            args.inventory.display()
        );
    }
    let cls = polygon_classes(&polys, field, order, &args.input)?;
    let mut t = Tally {
        crs: pcrs.label.clone(),
        class_kind: "polygon",
        inventory_kind: "point",
        area: vec![0.0; order.len()],
        events: vec![0.0; order.len()],
        events_total: events.len(),
        rule: NATIVE_RULE.into(),
        ..Tally::default()
    };
    for (f, k) in polys.iter().zip(&cls) {
        t.area[*k] += f.area_m2;
    }
    for (i, ev) in events.iter().enumerate() {
        let name = args
            .id_field
            .as_deref()
            .and_then(|f| prop_text(&ev.props, f))
            .unwrap_or_else(|| format!("#{}", i + 1));
        let hits: Vec<usize> = polys
            .iter()
            .enumerate()
            .filter(|(_, p)| inside_rings(ev.pt[0], ev.pt[1], &p.rings))
            .map(|(j, _)| j)
            .collect();
        match hits.as_slice() {
            [] => t
                .outside
                .push(json!({ "event": name, "x": ev.pt[0], "y": ev.pt[1] })),
            [j] => t.events[cls[*j]] += 1.0,
            many => t
                .overlap
                .push(json!({ "event": name, "x": ev.pt[0], "y": ev.pt[1],
                "classes": many.iter().map(|j| order[cls[*j]].clone()).collect::<Vec<_>>() })),
        }
    }
    Ok(t)
}

fn finish(args: &ValidateArgs, order: &[String], tally: Tally) -> Result<(Value, Vec<PathBuf>)> {
    let mut curve: Vec<ClassCount> = order
        .iter()
        .enumerate()
        .map(|(k, name)| ClassCount {
            name: name.clone(),
            area_m2: tally.area[k],
            events: tally.events[k],
        })
        .collect();
    if args.expect == Expect::High {
        curve.reverse();
    }
    if curve.iter().map(|c| c.events).sum::<f64>() <= 0.0 {
        bail!(
            "None of the {} events falls inside a class; nothing to validate.",
            tally.events_total
        );
    }
    let payload = build_payload(args, &curve, &tally);
    let written = match &args.out {
        Some(out) => write_outputs(out, &payload)?,
        None => Vec::new(),
    };
    Ok((payload, written))
}

/// Score curve: one step per score value, from the end --expect points at.
pub fn score_curve(steps: &[ScoreStep], expect: Expect) -> (Vec<[f64; 2]>, f64) {
    let mut sorted = steps.to_vec();
    sorted.sort_by(|a, b| a.value.total_cmp(&b.value));
    if expect == Expect::High {
        sorted.reverse();
    }
    let as_classes: Vec<ClassCount> = sorted
        .iter()
        .map(|s| ClassCount {
            name: String::new(),
            area_m2: s.area_m2,
            events: s.events,
        })
        .collect();
    cumulative_curve(&as_classes)
}

/// Curve points kept for the report: the first step reaching each tenth of the area.
pub fn curve_tenths(pts: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut out = vec![[0.0, 0.0]];
    for k in 1..=CURVE_REPORT_STEPS {
        let goal = k as f64 / CURVE_REPORT_STEPS as f64;
        if let Some(p) = pts.iter().find(|p| p[0] >= goal - 1e-12) {
            if out.last() != Some(p) {
                out.push(*p);
            }
        }
    }
    out
}

fn score_section(args: &ValidateArgs, tally: &Tally) -> Value {
    let Some(steps) = &tally.score else {
        return Value::Null;
    };
    let (pts, auc) = score_curve(steps, args.expect);
    json!({
        "raster": args.score.as_ref().map(|p| p.display().to_string()),
        "values": steps.len(),
        "area_ha": steps.iter().map(|s| s.area_m2).sum::<f64>() / 1e4,
        "auc": auc,
        "curve_points": curve_tenths(&pts),
        "note": "Every distinct score value is one step of the curve (no bins), ranked from the end --expect points at. Cells count only where the class map has a class (and inside --aoi), by cell centre on the score grid. Curve points are listed at the first step reaching each tenth of the area; the AUC uses every step.",
    })
}

fn class_rows(curve: &[ClassCount], by_area: bool) -> Vec<Value> {
    let total_area: f64 = curve.iter().map(|c| c.area_m2).sum();
    let n: f64 = curve.iter().map(|c| c.events).sum();
    let (pts, _) = cumulative_curve(curve);
    curve
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let r = ratio_of_effectiveness(c.events, n, c.area_m2, total_area);
            let mut row = json!({ "class": c.name, "area_ha": c.area_m2 / 1e4,
                "area_pct": 100.0 * c.area_m2 / total_area,
                "events_pct": 100.0 * c.events / n,
                "ratio_of_effectiveness": r, "effectiveness": effectiveness_label(r),
                "cum_area": pts[i + 1][0], "cum_events": pts[i + 1][1] });
            if by_area {
                row["event_area_ha"] = json!(c.events / 1e4);
            } else {
                row["events"] = json!(c.events.round() as u64);
                row["density_per_km2"] =
                    json!((c.area_m2 > 0.0).then(|| c.events / (c.area_m2 / 1e6)));
            }
            row
        })
        .collect()
}

fn summary(curve: &[ClassCount], t: &Tally) -> Value {
    let total_area: f64 = curve.iter().map(|c| c.area_m2).sum();
    let n: f64 = curve.iter().map(|c| c.events).sum();
    let (_, auc) = cumulative_curve(curve);
    let mut s = json!({ "events_total": t.events_total,
        "events_outside": t.outside.len(), "events_in_overlap": t.overlap.len(),
        "events_in_nodata": t.nodata.len(), "events_outside_aoi": t.outside_aoi.len(),
        "area_ha": total_area / 1e4, "auc": auc, "auc_random": 0.5 });
    if t.by_area {
        s["event_area_in_classes_ha"] = json!(n / 1e4);
    } else {
        s["events_in_classes"] = json!(n.round() as u64);
    }
    for (k, v) in &t.extra {
        s[k.as_str()] = v.clone();
    }
    s
}

fn build_payload(args: &ValidateArgs, curve: &[ClassCount], t: &Tally) -> Value {
    let mode = match (t.inventory_kind, t.by_area) {
        ("point", _) => "points",
        (_, true) => "area",
        _ => "centroid",
    };
    json!({
        "tool": "geokit model validate",
        "method_source": METHOD_SOURCE,
        "inputs": { "class_map": args.input.display().to_string(), "class_kind": t.class_kind,
            "class_field": args.class_field,
            "inventory": args.inventory.display().to_string(), "inventory_kind": t.inventory_kind,
            "inventory_where": args.inventory_where,
            "inventory_where_note": if args.inventory_where.is_some() { "Only inventory features matching the filter are used." } else { "No --inventory-where: every inventory feature is used." },
            "aoi": args.aoi.as_ref().map(|p| p.display().to_string()),
            "crs": t.crs },
        "inventory_mode": mode,
        "counting_rule": t.rule,
        "expect": match args.expect { Expect::High => "high", Expect::Low => "low" },
        "curve": match args.inventory_use { InventoryUse::None => "prediction-rate", InventoryUse::Fitted => "success-rate" },
        "curve_note": match args.inventory_use {
            InventoryUse::None => "Events declared NOT used to build the map (--inventory-use none): prediction-rate curve, the one to interpret a map with (Chung & Fabbri 2003 pp. 464, 467-468).",
            InventoryUse::Fitted => "Events declared used to build the map (--inventory-use fitted): success-rate curve, a goodness of fit, not a validation of prediction (Chung & Fabbri 2003 p. 468).",
        },
        "classes": class_rows(curve, t.by_area),
        "summary": summary(curve, t),
        "score_curve": score_section(args, t),
        "threshold_note": THRESHOLD_NOTE,
        "auc_note": AUC_NOTE,
        "events_outside": t.outside,
        "events_in_overlap": t.overlap,
        "events_in_nodata": t.nodata,
        "events_outside_aoi": t.outside_aoi,
    })
}

/// `--out` is a .csv / .md / .json file, or a folder that receives all three.
pub(crate) fn output_files(out: &Path) -> Vec<PathBuf> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("csv" | "md" | "json") => vec![out.to_path_buf()],
        _ => ["csv", "md", "json"]
            .iter()
            .map(|e| out.join(format!("validate.{e}")))
            .collect(),
    }
}

/// Every report target checked (Safe Mode, workspace root) before ArcGIS runs or anything is written.
fn check_outputs(args: &ValidateArgs) -> Result<()> {
    let Some(out) = &args.out else {
        return Ok(());
    };
    let inputs = args.input_paths();
    let overwrite = crate::engine::overwrite_enabled();
    for f in output_files(out) {
        crate::gis::check_safe_output_path(&f, &inputs, overwrite)?;
    }
    Ok(())
}

fn write_outputs(out: &Path, p: &Value) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    for f in &files {
        if let Some(parent) = f.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let ext = f
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = match ext.as_str() {
            "csv" => render_csv(p),
            "md" => render_markdown(p),
            _ => serde_json::to_string_pretty(p)?,
        };
        fs::write(f, text)?;
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(name: &str, area: f64, events: usize) -> ClassCount {
        ClassCount {
            name: name.into(),
            area_m2: area,
            events: events as f64,
        }
    }

    #[test]
    fn chung_fabbri_figure_2_golden() {
        // High/Medium/Low cover 15/15/70 % and hold 60/20/20 % of the target: 4, 1.33, 0.29.
        let r = |e: f64, a| ratio_of_effectiveness(e, 10.0, a, 100.0).unwrap();
        assert!((r(6.0, 15.0) - 4.0).abs() < 1e-9);
        assert!((r(2.0, 15.0) - 4.0 / 3.0).abs() < 1e-9);
        assert!((r(2.0, 70.0) - 0.2 / 0.7).abs() < 1e-9);
        assert_eq!(effectiveness_label(Some(4.0)), "effective");
        assert_eq!(effectiveness_label(Some(4.0 / 3.0)), "not significant");
        assert_eq!(effectiveness_label(Some(0.29)), "not significant");
        assert_eq!(effectiveness_label(Some(7.0)), "strongly effective");
        assert_eq!(effectiveness_label(Some(0.05)), "strongly effective");
        assert_eq!(effectiveness_label(Some(0.15)), "effective");
        assert_eq!(ratio_of_effectiveness(0.0, 0.0, 1.0, 1.0), None);
    }

    #[test]
    fn lee_pradhan_table_2_frequency_ratio_golden() {
        // Slope classes (Table 2, p. 36): % landslide pixels / % class pixels = FR 0.42, 2.58, 3.66.
        for (lp, ap, fr) in [
            (35.17, 82.86, 0.42),
            (26.61, 10.30, 2.58),
            (20.80, 5.68, 3.66),
        ] {
            let r = ratio_of_effectiveness_pct(lp, ap);
            assert!((r - fr).abs() < 5e-3, "{lp}/{ap} = {r}, want {fr}");
        }
    }

    fn ratio_of_effectiveness_pct(events_pct: f64, area_pct: f64) -> f64 {
        ratio_from_shares(events_pct, area_pct).unwrap()
    }

    #[test]
    fn curve_and_auc_by_hand() {
        // Curve (0,0) -> (0.15,0.6) -> (0.3,0.8) -> (1,1).
        let classes = [cc("H", 15.0, 6), cc("M", 15.0, 2), cc("L", 70.0, 2)];
        let (pts, auc) = cumulative_curve(&classes);
        assert_eq!(pts.len(), 4);
        assert!((pts[1][0] - 0.15).abs() < 1e-12 && (pts[1][1] - 0.6).abs() < 1e-12);
        let want = 0.15 * 0.6 / 2.0 + 0.15 * (0.6 + 0.8) / 2.0 + 0.7 * (0.8 + 1.0) / 2.0;
        assert!((auc - want).abs() < 1e-12, "{auc} vs {want}");
        // A random map (events share = area share) gives 0.5.
        let (_, rnd) = cumulative_curve(&[cc("a", 30.0, 3), cc("b", 70.0, 7)]);
        assert!((rnd - 0.5).abs() < 1e-12);
    }

    #[test]
    fn area_mode_ratio_matches_figure_2() {
        // Event area 600 / 200 / 200 m2 on classes of 15 / 15 / 70 m2-units: 4, 1.33, 0.29.
        let r = |e: f64, a| ratio_of_effectiveness(e, 1000.0, a, 100.0).unwrap();
        assert!((r(600.0, 15.0) - 4.0).abs() < 1e-9);
        assert!((r(200.0, 15.0) - 4.0 / 3.0).abs() < 1e-9);
        assert!((r(200.0, 70.0) - 0.2 / 0.7).abs() < 1e-9);
    }

    fn step(value: f64, area_m2: f64, events: f64) -> ScoreStep {
        ScoreStep {
            value,
            area_m2,
            events,
        }
    }

    #[test]
    fn score_curve_by_hand() {
        // Values 0.9 / 0.5 / 0.1 cover 10 / 30 / 60 % and hold 6 / 3 / 1 events.
        let steps = [
            step(0.5, 30.0, 3.0),
            step(0.1, 60.0, 1.0),
            step(0.9, 10.0, 6.0),
        ];
        let (pts, auc) = score_curve(&steps, Expect::High);
        assert_eq!(pts.len(), 4);
        assert!((pts[1][0] - 0.1).abs() < 1e-12 && (pts[1][1] - 0.6).abs() < 1e-12);
        let want = 0.1 * 0.6 / 2.0 + 0.3 * (0.6 + 0.9) / 2.0 + 0.6 * (0.9 + 1.0) / 2.0;
        assert!((auc - want).abs() < 1e-12, "{auc} vs {want}");
        let (_, low) = score_curve(&steps, Expect::Low);
        let want_low = 0.6 * 0.1 / 2.0 + 0.3 * (0.1 + 0.4) / 2.0 + 0.1 * (0.4 + 1.0) / 2.0;
        assert!((low - want_low).abs() < 1e-12, "{low} vs {want_low}");
        assert!(
            (auc + low - 1.0).abs() < 1e-12,
            "the two ends mirror each other"
        );
    }

    #[test]
    fn curve_tenths_keeps_first_step_per_tenth() {
        let pts = [[0.0, 0.0], [0.05, 0.3], [0.1, 0.5], [0.35, 0.8], [1.0, 1.0]];
        let kept = curve_tenths(&pts);
        assert_eq!(kept, vec![[0.0, 0.0], [0.1, 0.5], [0.35, 0.8], [1.0, 1.0]]);
    }
}
