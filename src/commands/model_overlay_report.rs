//! Report of `geokit model overlay`: reads what the ArcGIS Pro runner measured, stops on cells
//! the tables do not cover, and writes the CSV / Markdown / JSON report with every weight,
//! score table and source.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::model_overlay::{
    Key, OverlayArgs, Plan, Scores, Source, WeightOrigin, SCORE_DECIMALS, WEIGHT_SUM_TOLERANCE,
};

const M2_PER_HA: f64 = 10_000.0;

pub const NOTES: [&str; 4] = [
    "Ranges in score and class tables: min <= x < max; the top range of each table also includes its max.",
    "A cell with NoData in any criterion is NoData in the result; weights are not redistributed.",
    "Raster criteria are read at the nearest cell of the grid raster; polygon criteria and zones by cell centre.",
    "The weighted sum is rounded to 9 decimals before it is classed, so binary rounding cannot move a cell across a class boundary.",
];

/// Output files in the --out folder.
pub struct Targets {
    pub score: PathBuf,
    pub class: PathBuf,
    pub reports: [PathBuf; 3],
}

impl Targets {
    pub fn all(&self) -> Vec<PathBuf> {
        let mut v = vec![self.score.clone(), self.class.clone()];
        v.extend(self.reports.iter().cloned());
        v
    }
}

pub fn targets(out: &Path) -> Targets {
    Targets {
        score: out.join("overlay_score.tif"),
        class: out.join("overlay_class.tif"),
        reports: ["csv", "md", "json"].map(|e| out.join(format!("overlay.{e}"))),
    }
}

#[derive(Debug, Deserialize)]
pub struct WorkRasters {
    pub score: String,
    pub class: String,
}

#[derive(Debug, Deserialize)]
pub struct CriterionResult {
    pub name: String,
    pub nodata_cells: u64,
    pub unmatched: Vec<(String, u64)>,
}

#[derive(Debug, Deserialize)]
pub struct ZoneResult {
    pub class_cells: BTreeMap<String, u64>,
    pub nodata_cells: u64,
}

/// What the runner writes to `result_json`.
#[derive(Debug, Deserialize)]
pub struct OverlayResult {
    pub crs_label: String,
    pub cell_w: f64,
    pub cell_h: f64,
    pub grid_cells: u64,
    pub criteria: Vec<CriterionResult>,
    #[serde(default)]
    pub nodata_cells: u64,
    #[serde(default)]
    pub out_of_class: Vec<(String, u64)>,
    #[serde(default)]
    pub score: Option<[f64; 3]>,
    #[serde(default)]
    pub class_cells: BTreeMap<String, u64>,
    #[serde(default)]
    pub zones: Option<BTreeMap<String, ZoneResult>>,
    #[serde(default)]
    pub work: Option<WorkRasters>,
}

pub fn read_result(path: &Path) -> Result<OverlayResult> {
    let text = fs::read_to_string(path).context("ArcGIS Pro did not write the overlay result")?;
    serde_json::from_str(&text).context("Unreadable overlay result from ArcGIS Pro")
}

fn listed(values: &[(String, u64)]) -> String {
    values
        .iter()
        .map(|(v, n)| format!("{v} ({n} cells)"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Stops on values without a score and on weighted scores outside every class: GeoKit does not
/// fill them in. Nothing has been written to the targets yet.
pub fn check_result(plan: &Plan, res: &OverlayResult) -> Result<()> {
    let missing: Vec<String> = res
        .criteria
        .iter()
        .filter(|c| !c.unmatched.is_empty())
        .map(|c| format!("- {}: {}", c.name, listed(&c.unmatched)))
        .collect();
    if !missing.is_empty() {
        bail!(
            "Values with no score in their table (nothing was written; add them to the table or fix the data):\n{}",
            missing.join("\n")
        );
    }
    if !res.out_of_class.is_empty() {
        bail!(
            "Weighted scores outside every class of [classes] (nothing was written): {}",
            listed(&res.out_of_class)
        );
    }
    if res.criteria.len() != plan.criteria.len() {
        bail!(
            "ArcGIS Pro returned {} criteria, the config has {}.",
            res.criteria.len(),
            plan.criteria.len()
        );
    }
    let classed: u64 = res.class_cells.values().sum();
    if classed + res.nodata_cells != res.grid_cells {
        bail!(
            "Cell counts do not add up: {classed} classed + {} NoData != {} grid cells.",
            res.nodata_cells,
            res.grid_cells
        );
    }
    Ok(())
}

fn round(x: f64, d: i32) -> f64 {
    let f = 10f64.powi(d);
    (x * f).round() / f
}

fn table_json(s: &Scores) -> Value {
    match s {
        Scores::Ranges(r) => json!(r
            .iter()
            .map(|r| json!({ "min": r.lo, "max": r.hi, "max_included": r.hi_inclusive, "score": r.score }))
            .collect::<Vec<_>>()),
        Scores::Values(v) => json!(v
            .iter()
            .map(|(k, s)| match k {
                Key::Num(n) => json!({ "value": n, "score": s }),
                Key::Text(t) => json!({ "value": t, "score": s }),
            })
            .collect::<Vec<_>>()),
    }
}

fn class_rows(plan: &Plan, cells: &BTreeMap<String, u64>, cell_ha: f64) -> Vec<Value> {
    let total: u64 = cells.values().sum();
    plan.classes
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let n = cells.get(&(i + 1).to_string()).copied().unwrap_or(0);
            let pct = if total > 0 { 100.0 * n as f64 / total as f64 } else { 0.0 };
            json!({
                "code": i + 1, "class": c.name, "min": c.lo, "max": c.hi, "max_included": c.hi_inclusive,
                "cells": n, "area_ha": round(n as f64 * cell_ha, 4), "percent": round(pct, 2),
            })
        })
        .collect()
}

pub fn build_payload(plan: &Plan, args: &OverlayArgs, res: &OverlayResult, t: &Targets) -> Value {
    use crate::engine::abs_string;
    let cell_ha = res.cell_w * res.cell_h / M2_PER_HA;
    let criteria: Vec<Value> = plan
        .criteria
        .iter()
        .zip(&res.criteria)
        .map(|(c, r)| {
            let (source, field) = match &c.source {
                Source::Raster(p) => (abs_string(p), None),
                Source::Polygon { path, field } => (abs_string(path), Some(field.clone())),
            };
            json!({
                "name": c.name, "source": source, "field": field,
                "weight": c.weight, "weight_source": c.weight_source,
                "scores": table_json(&c.scores), "score_source": c.score_source,
                "nodata_cells": r.nodata_cells, "nodata_ha": round(r.nodata_cells as f64 * cell_ha, 4),
            })
        })
        .collect();
    let weights = match &plan.weights {
        WeightOrigin::Manual => json!({ "origin": "config" }),
        WeightOrigin::Ahp { path, cr, cr_max } => {
            json!({ "origin": "ahp", "ahp_file": abs_string(path), "cr": cr, "cr_max": cr_max })
        }
    };
    let zones = res.zones.as_ref().map(|z| {
        z.iter()
            .map(|(name, row)| {
                json!({
                    "zone": if name.is_empty() { "(outside every zone)" } else { name.as_str() },
                    "classes": class_rows(plan, &row.class_cells, cell_ha),
                    "nodata_ha": round(row.nodata_cells as f64 * cell_ha, 4),
                })
            })
            .collect::<Vec<_>>()
    });
    json!({
        "tool": "geokit model overlay",
        "config": abs_string(&args.config),
        "grid": abs_string(&plan.grid),
        "crs": res.crs_label,
        "cell_size_m": [res.cell_w, res.cell_h],
        "cells": { "grid": res.grid_cells, "nodata": res.nodata_cells,
                   "classed": res.grid_cells - res.nodata_cells },
        "nodata_ha": round(res.nodata_cells as f64 * cell_ha, 4),
        "weights": weights,
        "weight_sum": round(plan.weight_sum, 9),
        "weight_sum_tolerance": WEIGHT_SUM_TOLERANCE,
        "criteria": criteria,
        "class_source": plan.class_source,
        "classes": class_rows(plan, &res.class_cells, cell_ha),
        "score": res.score.map(|[a, m, b]| json!({ "min": a, "mean": round(m, SCORE_DECIMALS), "max": b })),
        "zone_field": args.zone_field,
        "zones": zones,
        "notes": NOTES,
        "outputs": { "score_raster": abs_string(&t.score), "class_raster": abs_string(&t.class) },
    })
}

fn render_csv(p: &Value) -> String {
    let mut s = String::from("zone,class,code,cells,area_ha,percent\n");
    let mut rows = |zone: &str, classes: &Value| {
        for c in classes.as_array().into_iter().flatten() {
            s.push_str(&format!(
                "\"{}\",\"{}\",{},{},{},{}\n",
                zone.replace('"', "\"\""),
                c["class"].as_str().unwrap_or("").replace('"', "\"\""),
                c["code"],
                c["cells"],
                c["area_ha"],
                c["percent"]
            ));
        }
    };
    rows("(all)", &p["classes"]);
    for z in p["zones"].as_array().into_iter().flatten() {
        rows(z["zone"].as_str().unwrap_or(""), &z["classes"]);
    }
    s
}

fn cell(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(t) => t.replace('|', "\\|"),
        other => other.to_string(),
    }
}

fn render_markdown(p: &Value) -> String {
    let mut md = String::from("# Weighted Overlay (`geokit model overlay`)\n\n");
    md.push_str(&format!(
        "- Config: `{}`\n- Grid: `{}` ({}, cells {} x {} m)\n- Cells: {} on the grid, {} classed, {} NoData ({} ha)\n- Weights: {} (sum {}, tolerance {})\n- Classes: {}\n\n",
        cell(&p["config"]), cell(&p["grid"]), cell(&p["crs"]), p["cell_size_m"][0], p["cell_size_m"][1],
        p["cells"]["grid"], p["cells"]["classed"], p["cells"]["nodata"], p["nodata_ha"],
        cell(&p["weights"]["origin"]), p["weight_sum"], p["weight_sum_tolerance"], cell(&p["class_source"])
    ));
    md.push_str("## Criteria\n\n| Criterion | Source | Weight | Weight source | Scores | Score source | NoData (ha) |\n|---|---|---|---|---|---|---|\n");
    for c in p["criteria"].as_array().into_iter().flatten() {
        let src = match c["field"].as_str() {
            Some(f) => format!("{} [{}]", cell(&c["source"]), f),
            None => cell(&c["source"]),
        };
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            cell(&c["name"]),
            src,
            c["weight"],
            cell(&c["weight_source"]),
            score_text(&c["scores"]),
            cell(&c["score_source"]),
            c["nodata_ha"]
        ));
    }
    md.push_str("\n## Classes\n\n");
    class_table_md(&mut md, &p["classes"]);
    if let Some(s) = p["score"].as_object() {
        md.push_str(&format!(
            "\nWeighted score: min {}, mean {}, max {}.\n",
            s["min"], s["mean"], s["max"]
        ));
    }
    for z in p["zones"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "\n### Zone {} (NoData {} ha)\n\n",
            cell(&z["zone"]),
            z["nodata_ha"]
        ));
        class_table_md(&mut md, &z["classes"]);
    }
    md.push_str("\n## Notes\n\n");
    for n in p["notes"].as_array().into_iter().flatten() {
        md.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
    }
    md
}

fn score_text(scores: &Value) -> String {
    scores
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| match r.get("value") {
            Some(v) => format!("{} = {}", cell(v), r["score"]),
            None => {
                let close = if r["max_included"].as_bool() == Some(true) {
                    "]"
                } else {
                    ")"
                };
                format!(
                    "[{}, {}{} = {}",
                    cell(&r["min"]),
                    cell(&r["max"]),
                    close,
                    r["score"]
                )
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn class_table_md(md: &mut String, classes: &Value) {
    md.push_str("| Class | Range | Cells | Area (ha) | % |\n|---|---|---|---|---|\n");
    for c in classes.as_array().into_iter().flatten() {
        let close = if c["max_included"].as_bool() == Some(true) {
            "]"
        } else {
            ")"
        };
        md.push_str(&format!(
            "| {} | [{}, {}{} | {} | {} | {} |\n",
            cell(&c["class"]),
            c["min"],
            cell(&c["max"]),
            close,
            c["cells"],
            c["area_ha"],
            c["percent"]
        ));
    }
}

pub fn write(t: &Targets, p: &Value) -> Result<()> {
    for f in &t.reports {
        if let Some(parent) = f.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = match f.extension().and_then(|e| e.to_str()) {
            Some("csv") => render_csv(p),
            Some("md") => render_markdown(p),
            _ => serde_json::to_string_pretty(p)?,
        };
        fs::write(f, text).with_context(|| format!("Cannot write {}", f.display()))?;
    }
    Ok(())
}

pub fn print(p: &Value, t: &Targets, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(p)?);
        return Ok(());
    }
    println!(
        "Weighted overlay: {} classed cells, {} NoData",
        p["cells"]["classed"], p["cells"]["nodata"]
    );
    for c in p["classes"].as_array().into_iter().flatten() {
        println!(
            "  {:<16} {:>12} ha  {:>6} %",
            cell(&c["class"]),
            c["area_ha"],
            c["percent"]
        );
    }
    for f in t.all() {
        println!("[OK] {}", f.display());
    }
    Ok(())
}
