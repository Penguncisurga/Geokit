//! `geokit model validate` (native, PR 1a): checks a class map (polygons) against event points
//! with the ratio of effectiveness and the cumulative curve of Chung & Fabbri (2003).

use anyhow::{bail, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::rainfall::inside_rings;
use crate::gis::vector_read::{prop_text, read_points_projected, read_polygons, PolygonFeature};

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

/// Flags of `model validate`.
#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Class map: polygon .shp / .geojson in a projected metric CRS
    input: PathBuf,
    /// Attribute holding the class name
    #[arg(long)]
    class_field: String,
    /// All class names, comma-separated, from lightest to heaviest (required: names differ between sources)
    #[arg(long, value_delimiter = ',', required = true)]
    class_order: Vec<String>,
    /// Event points (landslides, existing businesses...): point .shp / .geojson in the same CRS
    #[arg(long)]
    inventory: PathBuf,
    /// Where events are expected to gather: high (heaviest classes) or low (lightest)
    #[arg(long, value_enum)]
    expect: Expect,
    /// Were these events used to build the map? none -> prediction rate, fitted -> success rate
    #[arg(long, value_enum)]
    inventory_use: InventoryUse,
    /// Event attribute used to name events in the report (default: feature number)
    #[arg(long)]
    id_field: Option<String>,
    /// Report output: .csv, .md or .json file, or a folder (writes validate.csv/.md/.json)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

/// One class in curve order: name, area (m2) and events counted in it.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassCount {
    pub name: String,
    pub area_m2: f64,
    pub events: usize,
}

/// Ratio of effectiveness qt/(r alpha) = (events share) / (area share); None when undefined.
pub fn ratio_of_effectiveness(events: usize, n: usize, area: f64, total_area: f64) -> Option<f64> {
    if n == 0 || total_area <= 0.0 {
        return None;
    }
    ratio_from_shares(events as f64 / n as f64, area / total_area)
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
    let n: usize = classes.iter().map(|c| c.events).sum();
    let mut pts = vec![[0.0, 0.0]];
    let (mut a, mut e, mut auc) = (0.0, 0usize, 0.0);
    for c in classes {
        let (x0, y0) = (a / total_area, e as f64 / n as f64);
        a += c.area_m2;
        e += c.events;
        let (x1, y1) = (a / total_area, e as f64 / n as f64);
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

pub fn run(args: ValidateArgs) -> Result<()> {
    for p in [&args.input, &args.inventory] {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.is_file() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    let order: Vec<String> = args
        .class_order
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
    let cls = polygon_classes(&polys, &args.class_field, &order, &args.input)?;
    let mut area = vec![0.0; order.len()];
    for (f, k) in polys.iter().zip(&cls) {
        area[*k] += f.area_m2;
    }
    let mut counts = vec![0usize; order.len()];
    let (mut outside, mut overlap) = (Vec::new(), Vec::new());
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
            [] => outside.push(json!({ "event": name, "x": ev.pt[0], "y": ev.pt[1] })),
            [j] => counts[cls[*j]] += 1,
            many => overlap.push(json!({ "event": name, "x": ev.pt[0], "y": ev.pt[1],
                "classes": many.iter().map(|j| order[cls[*j]].clone()).collect::<Vec<_>>() })),
        }
    }
    let mut curve: Vec<ClassCount> = order
        .iter()
        .enumerate()
        .map(|(k, name)| ClassCount {
            name: name.clone(),
            area_m2: area[k],
            events: counts[k],
        })
        .collect();
    if args.expect == Expect::High {
        curve.reverse();
    }
    let n: usize = counts.iter().sum();
    if n == 0 {
        bail!(
            "None of the {} events falls inside a class polygon; nothing to validate.",
            events.len()
        );
    }
    let payload = build_payload(&args, &curve, events.len(), outside, overlap, &pcrs.label);
    let written = match &args.out {
        Some(out) => write_outputs(out, &args, &payload)?,
        None => Vec::new(),
    };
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

fn build_payload(
    args: &ValidateArgs,
    curve: &[ClassCount],
    events_total: usize,
    outside: Vec<Value>,
    overlap: Vec<Value>,
    crs: &str,
) -> Value {
    let total_area: f64 = curve.iter().map(|c| c.area_m2).sum();
    let n: usize = curve.iter().map(|c| c.events).sum();
    let (pts, auc) = cumulative_curve(curve);
    let classes: Vec<Value> = curve
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let r = ratio_of_effectiveness(c.events, n, c.area_m2, total_area);
            json!({ "class": c.name, "area_ha": c.area_m2 / 1e4, "area_pct": 100.0 * c.area_m2 / total_area,
                "events": c.events, "events_pct": 100.0 * c.events as f64 / n as f64,
                "density_per_km2": if c.area_m2 > 0.0 { Some(c.events as f64 / (c.area_m2 / 1e6)) } else { None },
                "ratio_of_effectiveness": r, "effectiveness": effectiveness_label(r),
                "cum_area": pts[i + 1][0], "cum_events": pts[i + 1][1] })
        })
        .collect();
    let curve_name = match args.inventory_use {
        InventoryUse::None => "prediction-rate",
        InventoryUse::Fitted => "success-rate",
    };
    json!({
        "tool": "geokit model validate",
        "method_source": METHOD_SOURCE,
        "inputs": { "class_map": args.input.display().to_string(), "class_field": args.class_field,
            "inventory": args.inventory.display().to_string(), "crs": crs },
        "expect": match args.expect { Expect::High => "high", Expect::Low => "low" },
        "curve": curve_name,
        "curve_note": match args.inventory_use {
            InventoryUse::None => "Events declared NOT used to build the map (--inventory-use none): prediction-rate curve, the one to interpret a map with (Chung & Fabbri 2003 pp. 464, 467-468).",
            InventoryUse::Fitted => "Events declared used to build the map (--inventory-use fitted): success-rate curve, a goodness of fit, not a validation of prediction (Chung & Fabbri 2003 p. 468).",
        },
        "classes": classes,
        "summary": { "events_total": events_total, "events_in_classes": n,
            "events_outside": outside.len(), "events_in_overlap": overlap.len(),
            "area_ha": total_area / 1e4, "auc": auc, "auc_random": 0.5 },
        "threshold_note": THRESHOLD_NOTE,
        "auc_note": AUC_NOTE,
        "events_outside": outside,
        "events_in_overlap": overlap,
    })
}

fn num(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map(|f| format!("{f:.digits$}"))
        .unwrap_or_else(|| "n/a".into())
}

fn render_csv(p: &Value) -> String {
    let mut s = String::from("CLASS,AREA_HA,AREA_PCT,EVENTS,EVENTS_PCT,DENSITY_PER_KM2,RATIO_OF_EFFECTIVENESS,EFFECTIVENESS,CUM_AREA,CUM_EVENTS\n");
    for c in p["classes"].as_array().into_iter().flatten() {
        let name = c["class"].as_str().unwrap_or("");
        let name = if name.contains([',', '"']) {
            format!("\"{}\"", name.replace('"', "\"\""))
        } else {
            name.to_string()
        };
        s += &format!(
            "{name},{},{},{},{},{},{},{},{},{}\n",
            num(&c["area_ha"], 4),
            num(&c["area_pct"], 3),
            c["events"],
            num(&c["events_pct"], 3),
            num(&c["density_per_km2"], 4),
            num(&c["ratio_of_effectiveness"], 4),
            c["effectiveness"].as_str().unwrap_or(""),
            num(&c["cum_area"], 4),
            num(&c["cum_events"], 4)
        );
    }
    s
}

fn render_markdown(p: &Value) -> String {
    let sm = &p["summary"];
    let mut s = format!(
        "# Class map validation ({} curve)\n\n- Class map: `{}` (field `{}`) · Inventory: `{}` · CRS: {}\n- Expect events in: {} classes · Events: {} total, {} in classes, {} outside, {} in overlapping polygons\n- AUC: {} (random map: 0.5)\n\n",
        p["curve"].as_str().unwrap_or(""),
        p["inputs"]["class_map"].as_str().unwrap_or(""),
        p["inputs"]["class_field"].as_str().unwrap_or(""),
        p["inputs"]["inventory"].as_str().unwrap_or(""),
        p["inputs"]["crs"].as_str().unwrap_or(""),
        p["expect"].as_str().unwrap_or(""),
        sm["events_total"], sm["events_in_classes"], sm["events_outside"], sm["events_in_overlap"],
        num(&sm["auc"], 4),
    );
    s += "| Class | Area (ha) | Area % | Events | Events % | Per km² | Ratio of effectiveness | | Cum. area | Cum. events |\n|---|---:|---:|---:|---:|---:|---:|---|---:|---:|\n";
    for c in p["classes"].as_array().into_iter().flatten() {
        s += &format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            c["class"].as_str().unwrap_or(""),
            num(&c["area_ha"], 2),
            num(&c["area_pct"], 2),
            c["events"],
            num(&c["events_pct"], 2),
            num(&c["density_per_km2"], 3),
            num(&c["ratio_of_effectiveness"], 3),
            c["effectiveness"].as_str().unwrap_or(""),
            num(&c["cum_area"], 3),
            num(&c["cum_events"], 3)
        );
    }
    for key in ["events_outside", "events_in_overlap"] {
        let list = p[key].as_array().cloned().unwrap_or_default();
        if !list.is_empty() {
            let names: Vec<&str> = list.iter().filter_map(|e| e["event"].as_str()).collect();
            s += &format!(
                "\n{}: {}\n",
                if key == "events_outside" {
                    "Events outside every class polygon"
                } else {
                    "Events in more than one polygon (not counted)"
                },
                names.join(", ")
            );
        }
    }
    s += &format!(
        "\n{}\n\n{}\n\n{}\n\nSource: {}\n",
        p["curve_note"].as_str().unwrap_or(""),
        p["threshold_note"].as_str().unwrap_or(""),
        p["auc_note"].as_str().unwrap_or(""),
        p["method_source"].as_str().unwrap_or("")
    );
    s
}

/// `--out` is a .csv / .md / .json file, or a folder that receives all three.
fn output_files(out: &Path) -> Vec<PathBuf> {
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

fn write_outputs(out: &Path, args: &ValidateArgs, p: &Value) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    let inputs = [args.input.as_path(), args.inventory.as_path()];
    let overwrite = crate::engine::overwrite_enabled();
    // Check every target before creating anything (Safe Mode, workspace root).
    for f in &files {
        crate::gis::check_safe_output_path(f, &inputs, overwrite)?;
    }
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
            events,
        }
    }

    #[test]
    fn chung_fabbri_figure_2_golden() {
        // High/Medium/Low cover 15/15/70 % and hold 60/20/20 % of the target: 4, 1.33, 0.29.
        let r = |e, a| ratio_of_effectiveness(e, 10, a, 100.0).unwrap();
        assert!((r(6, 15.0) - 4.0).abs() < 1e-9);
        assert!((r(2, 15.0) - 4.0 / 3.0).abs() < 1e-9);
        assert!((r(2, 70.0) - 0.2 / 0.7).abs() < 1e-9);
        assert_eq!(effectiveness_label(Some(4.0)), "effective");
        assert_eq!(effectiveness_label(Some(4.0 / 3.0)), "not significant");
        assert_eq!(effectiveness_label(Some(0.29)), "not significant");
        assert_eq!(effectiveness_label(Some(7.0)), "strongly effective");
        assert_eq!(effectiveness_label(Some(0.05)), "strongly effective");
        assert_eq!(effectiveness_label(Some(0.15)), "effective");
        assert_eq!(ratio_of_effectiveness(0, 0, 1.0, 1.0), None);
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
}
