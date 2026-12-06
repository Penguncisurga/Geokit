//! `geokit model validate` through ArcGIS Pro (PR 1b). The runner action
//! `model_validate_tabulate` only measures: area and events per class key, events it could not
//! place, and the area and events per score value. This module maps the keys to --class-order
//! and returns a `Tally`; ratios, curves and the report stay in `model_validate`.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

use super::model_validate::{InventoryMode, ScoreStep, Tally, ValidateArgs};
use crate::engine::abs_string;

/// Area and events of one class key (cell value, attribute-table text or polygon attribute).
#[derive(Debug, Deserialize)]
pub struct KeyCount {
    pub key: String,
    pub area_m2: f64,
    pub events: f64,
}

/// Area and events of one value of --score.
#[derive(Debug, Deserialize)]
pub struct ScoreValue {
    pub value: f64,
    pub area_m2: f64,
    pub events: f64,
}

/// What the runner writes to `result_json`.
#[derive(Debug, Deserialize)]
pub struct Tabulation {
    pub crs_label: String,
    pub class_kind: String,
    pub inventory_kind: String,
    pub by_area: bool,
    pub rule: String,
    pub events_total: usize,
    pub classes: Vec<KeyCount>,
    #[serde(default)]
    pub outside: Vec<Value>,
    #[serde(default)]
    pub overlap: Vec<Value>,
    #[serde(default)]
    pub nodata: Vec<Value>,
    #[serde(default)]
    pub outside_aoi: Vec<Value>,
    #[serde(default)]
    pub extra: serde_json::Map<String, Value>,
    #[serde(default)]
    pub score_values: Option<Vec<ScoreValue>>,
}

/// Runner payload for `model_validate_tabulate`.
pub fn payload(args: &ValidateArgs, work_dir: &Path, result_json: &Path) -> Value {
    let opt = |p: &Option<std::path::PathBuf>| p.as_deref().map(abs_string);
    json!({
        "action": "model_validate_tabulate",
        "input": abs_string(&args.input),
        "class_field": args.class_field,
        "inventory": abs_string(&args.inventory),
        "inventory_where": args.inventory_where,
        "inventory_mode": match args.inventory_mode {
            Some(InventoryMode::Area) => Some("area"),
            Some(InventoryMode::Centroid) => Some("centroid"),
            None => None,
        },
        "aoi": opt(&args.aoi),
        "score": opt(&args.score),
        "id_field": args.id_field,
        "work_dir": work_dir.display().to_string(),
        "result_json": result_json.display().to_string(),
    })
}

pub fn tally(args: &ValidateArgs, order: &[String], propy: Option<&Path>) -> Result<Tally> {
    let work = tempfile::Builder::new()
        .prefix("geokit_validate_")
        .tempdir()
        .context("Failed to create a work folder for the validation")?;
    let result_json = work.path().join("tabulation.json");
    crate::engine::run_arcpy_job(propy, &payload(args, work.path(), &result_json))?;
    let text = fs::read_to_string(&result_json)
        .with_context(|| format!("The ArcGIS Pro runner wrote no {}", result_json.display()))?;
    let tab: Tabulation =
        serde_json::from_str(&text).context("Invalid tabulation from the ArcGIS Pro runner")?;
    to_tally(tab, order)
}

fn kind(value: &str, allowed: [&'static str; 2]) -> Result<&'static str> {
    allowed
        .into_iter()
        .find(|k| *k == value)
        .with_context(|| format!("Unexpected kind '{value}' from the ArcGIS Pro runner"))
}

/// Class keys mapped to --class-order; a key that is not listed is refused.
pub fn to_tally(tab: Tabulation, order: &[String]) -> Result<Tally> {
    let mut area = vec![0.0; order.len()];
    let mut events = vec![0.0; order.len()];
    let mut unknown: Vec<String> = Vec::new();
    for c in &tab.classes {
        let key = c.key.trim();
        match order.iter().position(|o| o == key) {
            Some(k) => {
                area[k] += c.area_m2;
                events[k] += c.events;
            }
            None if !unknown.iter().any(|u| u == key) => unknown.push(key.to_string()),
            None => {}
        }
    }
    if !unknown.is_empty() {
        bail!(
            "Classes not in --class-order: {}. List every class from lightest to heaviest.",
            unknown.join(", ")
        );
    }
    let score = tab.score_values.map(|v| {
        v.into_iter()
            .map(|s| ScoreStep {
                value: s.value,
                area_m2: s.area_m2,
                events: s.events,
            })
            .collect()
    });
    Ok(Tally {
        crs: tab.crs_label,
        class_kind: kind(&tab.class_kind, ["polygon", "raster"])?,
        inventory_kind: kind(&tab.inventory_kind, ["point", "polygon"])?,
        by_area: tab.by_area,
        area,
        events,
        events_total: tab.events_total,
        outside: tab.outside,
        overlap: tab.overlap,
        nodata: tab.nodata,
        outside_aoi: tab.outside_aoi,
        extra: tab.extra,
        score,
        rule: tab.rule,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(classes: Value) -> Tabulation {
        serde_json::from_value(json!({
            "crs_label": "WGS 84 / UTM zone 49S (EPSG:32749)",
            "class_kind": "raster", "inventory_kind": "polygon", "by_area": true,
            "rule": "cell centre", "events_total": 3, "classes": classes,
            "nodata": [{"event": "#2"}],
        }))
        .unwrap()
    }

    #[test]
    fn keys_map_to_class_order_and_sum() {
        let order = ["1".to_string(), "2".into(), "3".into()];
        let t = to_tally(
            tab(json!([
                {"key": "3", "area_m2": 100.0, "events": 40.0},
                {"key": "1", "area_m2": 700.0, "events": 10.0},
                {"key": " 3 ", "area_m2": 50.0, "events": 5.0}
            ])),
            &order,
        )
        .unwrap();
        assert_eq!(t.area, vec![700.0, 0.0, 150.0]);
        assert_eq!(t.events, vec![10.0, 0.0, 45.0]);
        assert_eq!(
            (t.class_kind, t.inventory_kind, t.by_area),
            ("raster", "polygon", true)
        );
        assert_eq!(t.nodata.len(), 1);
    }

    #[test]
    fn unknown_key_is_refused() {
        let order = ["Rendah".to_string(), "Tinggi".into()];
        let err = to_tally(
            tab(json!([{"key": "Sedang", "area_m2": 1.0, "events": 0.0}])),
            &order,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("Sedang"), "{err}");
    }
}
