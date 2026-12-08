//! `geokit model validate --benchmark` (N1): a predicted wet/dry raster (e.g. a depth raster of
//! `hydro flood-inundation`) against a benchmark raster on the same grid. The ArcGIS Pro runner
//! action `model_validate_benchmark` only counts cells; the scores are computed here.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::engine::abs_string;

pub const METHOD_SOURCE: &str = "2 x 2 contingency table of wet/dry cells as in NOAA-OWP inundation-mapping (tools/tools_shared_functions.py: csi = TP/(TP+FP+FN), tpr (POD) = TP/(TP+FN), far = FP/(TP+FP)); frequency bias (TP+FP)/(TP+FN), F1 2TP/(2TP+FP+FN) and accuracy (TP+TN)/N by their standard 2 x 2 definitions.";

pub const NOTES: [&str; 4] = [
    "A cell is wet when its value is above the threshold of its raster (--pred-threshold, --bench-threshold), dry otherwise; a NoData cell follows --pred-nodata / --bench-nodata (dry, or masked: left out of the table and coded 4).",
    "Cells are compared on the grid both rasters share: same projected metric CRS, same cell size, origins a whole number of cells apart; only the overlap of the two extents (and the inside of --aoi, by cell centre) is counted.",
    "CSI, POD, FAR, bias and F1 do not use the true negatives; accuracy does, so it grows with the dry area of the window and is reported for completeness only.",
    "A score whose denominator is 0 is reported as null.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum NodataRule {
    /// NoData means dry
    Dry,
    /// NoData means unknown: the cell is left out
    Masked,
}

impl NodataRule {
    fn key(self) -> &'static str {
        match self {
            NodataRule::Dry => "dry",
            NodataRule::Masked => "masked",
        }
    }
}

#[derive(Debug)]
pub struct BenchmarkArgs {
    pub input: PathBuf,
    pub benchmark: PathBuf,
    pub pred_threshold: f64,
    pub bench_threshold: f64,
    pub pred_nodata: NodataRule,
    pub bench_nodata: NodataRule,
    pub aoi: Option<PathBuf>,
    pub agreement_out: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub json: bool,
}

/// Cell counts written by the runner.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Counts {
    pub crs_label: String,
    pub cell_w: f64,
    pub cell_h: f64,
    pub tp: u64,
    pub fp: u64,
    #[serde(rename = "fn")]
    pub fn_: u64,
    pub tn: u64,
    pub masked: u64,
    #[serde(default)]
    pub outside_aoi: u64,
}

fn ratio(num: u64, den: u64) -> Option<f64> {
    (den > 0).then(|| num as f64 / den as f64)
}

/// CSI, POD, FAR, bias, F1 and accuracy; None where the denominator is 0.
pub fn scores(c: &Counts) -> Value {
    json!({
        "csi": ratio(c.tp, c.tp + c.fp + c.fn_),
        "pod": ratio(c.tp, c.tp + c.fn_),
        "far": ratio(c.fp, c.tp + c.fp),
        "bias": ratio(c.tp + c.fp, c.tp + c.fn_),
        "f1": ratio(2 * c.tp, 2 * c.tp + c.fp + c.fn_),
        "accuracy": ratio(c.tp + c.tn, c.tp + c.tn + c.fp + c.fn_),
    })
}

fn payload_for_runner(a: &BenchmarkArgs, result_json: &Path) -> Value {
    json!({
        "action": "model_validate_benchmark",
        "input": abs_string(&a.input),
        "benchmark": abs_string(&a.benchmark),
        "pred_threshold": a.pred_threshold,
        "bench_threshold": a.bench_threshold,
        "pred_nodata": a.pred_nodata.key(),
        "bench_nodata": a.bench_nodata.key(),
        "aoi": a.aoi.as_deref().map(abs_string),
        "agreement_out": a.agreement_out.as_deref().map(abs_string),
        "result_json": result_json.display().to_string(),
    })
}

/// Full report from the counts.
pub fn build_payload(a: &BenchmarkArgs, c: &Counts) -> Value {
    let km2 = c.cell_w * c.cell_h / 1e6;
    let area = |n: u64| n as f64 * km2;
    json!({
        "tool": "geokit model validate --benchmark",
        "method_source": METHOD_SOURCE,
        "inputs": {
            "prediction": a.input.display().to_string(),
            "benchmark": a.benchmark.display().to_string(),
            "pred_threshold": a.pred_threshold, "bench_threshold": a.bench_threshold,
            "pred_nodata": a.pred_nodata.key(), "bench_nodata": a.bench_nodata.key(),
            "aoi": a.aoi.as_ref().map(|p| p.display().to_string()),
            "crs": c.crs_label, "cell_w_m": c.cell_w, "cell_h_m": c.cell_h,
        },
        "cells": { "tp": c.tp, "fp": c.fp, "fn": c.fn_, "tn": c.tn, "masked": c.masked,
            "outside_aoi": c.outside_aoi },
        "area_km2": { "tp": area(c.tp), "fp": area(c.fp), "fn": area(c.fn_), "tn": area(c.tn),
            "masked": area(c.masked) },
        "scores": scores(c),
        "agreement_raster": a.agreement_out.as_ref().map(|p| p.display().to_string()),
        "agreement_codes": { "0": "TN", "1": "FN", "2": "FP", "3": "TP", "4": "masked" },
        "notes": NOTES,
    })
}

fn num(v: &Value) -> String {
    v.as_f64().map_or("NA".into(), |x| format!("{x:.6}"))
}

const SCORE_KEYS: [&str; 6] = ["csi", "pod", "far", "bias", "f1", "accuracy"];
const CELL_KEYS: [&str; 5] = ["tp", "fp", "fn", "tn", "masked"];

pub fn render_csv(p: &Value) -> String {
    let mut s = String::from("METRIC,VALUE\n");
    for k in SCORE_KEYS {
        let _ = writeln!(s, "{},{}", k.to_uppercase(), num(&p["scores"][k]));
    }
    for k in CELL_KEYS {
        let _ = writeln!(s, "{}_CELLS,{}", k.to_uppercase(), p["cells"][k]);
        let _ = writeln!(
            s,
            "{}_AREA_KM2,{}",
            k.to_uppercase(),
            num(&p["area_km2"][k])
        );
    }
    s
}

pub fn render_markdown(p: &Value) -> String {
    let i = &p["inputs"];
    let mut md = String::from("# Flood Map Validation (`geokit model validate --benchmark`)\n\n");
    let _ = write!(
        md,
        "- Prediction: {} (wet > {}, NoData = {})\n- Benchmark: {} (wet > {}, NoData = {})\n- CRS: {}; cell {} x {} m\n- Source: {}\n\n",
        i["prediction"].as_str().unwrap_or(""),
        i["pred_threshold"],
        i["pred_nodata"].as_str().unwrap_or(""),
        i["benchmark"].as_str().unwrap_or(""),
        i["bench_threshold"],
        i["bench_nodata"].as_str().unwrap_or(""),
        i["crs"].as_str().unwrap_or(""),
        i["cell_w_m"],
        i["cell_h_m"],
        p["method_source"].as_str().unwrap_or("")
    );
    md.push_str("| Score | Value |\n|---|---|\n");
    for k in SCORE_KEYS {
        let _ = writeln!(md, "| {} | {} |", k.to_uppercase(), num(&p["scores"][k]));
    }
    md.push_str("\n| Class | Cells | Area (km2) |\n|---|---|---|\n");
    for k in CELL_KEYS {
        let _ = writeln!(
            md,
            "| {} | {} | {} |",
            k.to_uppercase(),
            p["cells"][k],
            num(&p["area_km2"][k])
        );
    }
    md.push_str("\n## Notes\n\n");
    for n in p["notes"].as_array().into_iter().flatten() {
        let _ = writeln!(md, "- {}", n.as_str().unwrap_or(""));
    }
    md
}

fn check(a: &BenchmarkArgs) -> Result<Vec<PathBuf>> {
    let mut inputs = vec![a.input.clone(), a.benchmark.clone()];
    inputs.extend(a.aoi.clone());
    for p in &inputs {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.exists() && !super::gp::is_gdb_member(p) {
            bail!("Input does not exist: {}", p.display());
        }
    }
    for (name, v) in [
        ("pred-threshold", a.pred_threshold),
        ("bench-threshold", a.bench_threshold),
    ] {
        if !v.is_finite() {
            bail!("--{name} must be a number.");
        }
    }
    let refs: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
    let overwrite = crate::engine::overwrite_enabled();
    let mut targets = a
        .out
        .as_deref()
        .map(super::model_validate::output_files)
        .unwrap_or_default();
    if let Some(t) = &a.agreement_out {
        let tif = t
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("tif"));
        if !tif {
            bail!("--agreement-out must be a .tif file.");
        }
        targets.push(t.clone());
    }
    for f in &targets {
        crate::gis::validate_within_workspace_root(f)?;
        crate::gis::check_safe_output_path(f, &refs, overwrite)?;
    }
    Ok(targets)
}

fn write_reports(out: &Path, p: &Value) -> Result<Vec<PathBuf>> {
    let files = super::model_validate::output_files(out);
    for f in &files {
        if let Some(parent) = f.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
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
        fs::write(f, text).with_context(|| format!("Cannot write {}", f.display()))?;
    }
    Ok(files)
}

pub fn run(a: BenchmarkArgs, propy: Option<&Path>) -> Result<()> {
    check(&a)?;
    if a.json {
        crate::engine::set_quiet(true);
    }
    let work = tempfile::Builder::new()
        .prefix("geokit_benchmark_")
        .tempdir()
        .context("Failed to create a work folder for the validation")?;
    let result_json = work.path().join("counts.json");
    crate::engine::run_arcpy_job(propy, &payload_for_runner(&a, &result_json))?;
    let text = fs::read_to_string(&result_json)
        .with_context(|| format!("The ArcGIS Pro runner wrote no {}", result_json.display()))?;
    let counts: Counts =
        serde_json::from_str(&text).context("Invalid cell counts from the ArcGIS Pro runner")?;
    let p = build_payload(&a, &counts);
    let written = match &a.out {
        Some(out) => write_reports(out, &p)?,
        None => Vec::new(),
    };
    if a.json {
        println!("{}", serde_json::to_string_pretty(&p)?);
    } else {
        print!("{}", render_markdown(&p));
        for f in &written {
            println!("Wrote {}", f.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(tp: u64, fp: u64, fn_: u64, tn: u64, masked: u64) -> Counts {
        Counts {
            crs_label: "WGS 84 / UTM zone 49S (EPSG:32749)".into(),
            cell_w: 10.0,
            cell_h: 10.0,
            tp,
            fp,
            fn_,
            tn,
            masked,
            outside_aoi: 0,
        }
    }

    fn args() -> BenchmarkArgs {
        BenchmarkArgs {
            input: "depth_1m.tif".into(),
            benchmark: "obs.tif".into(),
            pred_threshold: 0.0,
            bench_threshold: 0.0,
            pred_nodata: NodataRule::Masked,
            bench_nodata: NodataRule::Dry,
            aoi: None,
            agreement_out: None,
            out: None,
            json: true,
        }
    }

    #[test]
    fn gt_n1_scores_and_areas() {
        let p = build_payload(&args(), &counts(4, 2, 2, 7, 1));
        let s = &p["scores"];
        assert_eq!(s["csi"], 0.5);
        assert!((s["pod"].as_f64().unwrap() - 2.0 / 3.0).abs() < 1e-12);
        assert!((s["far"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-12);
        assert_eq!(s["bias"], 1.0);
        assert!((s["f1"].as_f64().unwrap() - 8.0 / 12.0).abs() < 1e-12);
        assert!((s["accuracy"].as_f64().unwrap() - 11.0 / 15.0).abs() < 1e-12);
        assert!((p["area_km2"]["tp"].as_f64().unwrap() - 0.0004).abs() < 1e-15);
        assert!((p["area_km2"]["masked"].as_f64().unwrap() - 0.0001).abs() < 1e-15);
    }

    #[test]
    fn empty_denominators_are_null_and_na() {
        let p = build_payload(&args(), &counts(0, 0, 0, 5, 0));
        assert!(p["scores"]["csi"].is_null() && p["scores"]["far"].is_null());
        assert_eq!(p["scores"]["accuracy"], 1.0);
        let csv = render_csv(&p);
        assert!(csv.contains("CSI,NA\n"), "{csv}");
        assert!(render_markdown(&p).contains("| CSI | NA |"));
    }

    #[test]
    fn runner_counts_parse_with_fn_key() {
        let c: Counts = serde_json::from_value(json!({ "crs_label": "x", "cell_w": 5.0,
            "cell_h": 5.0, "tp": 1, "fp": 2, "fn": 3, "tn": 4, "masked": 0 }))
        .unwrap();
        assert_eq!(c.fn_, 3);
        assert_eq!(c.outside_aoi, 0);
    }

    #[test]
    fn agreement_out_must_be_tif() {
        let dir = tempfile::tempdir().unwrap();
        let (pred, bench) = (dir.path().join("p.tif"), dir.path().join("b.tif"));
        fs::write(&pred, b"x").unwrap();
        fs::write(&bench, b"x").unwrap();
        let a = BenchmarkArgs {
            input: pred,
            benchmark: bench,
            agreement_out: Some(dir.path().join("agree.png")),
            ..args()
        };
        let e = check(&a).unwrap_err().to_string();
        assert!(e.contains(".tif"), "{e}");
    }
}
