//! `geokit hazard landslide` (hazard spec v3.1 §4, PR 2b): landslide susceptibility by Permen PU
//! No. 22/PRT/M/2007. The preset fills the indicator weights and the class bounds of the
//! regulation; the user gives the score tables (1, 2 or 3 per indicator). Each aspect and the
//! combination run through the `model overlay` engine as their own plan.

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::model_overlay::{parse_plan, run_plan, OverlayArgs, Plan};
use super::model_validate::Expect;
use super::overlay_extras::{self as extras, InventoryFlags, LiveFlags};

/// Map group of `--live`.
const LIVE_GROUP: &str = "Longsor Permen PU 22-2007";
/// Score range of every aspect and of the combination (scores 1-3, weights summing to 1).
const SCORE_RANGE: (f64, f64) = (1.0, 3.0);

#[derive(Debug, Subcommand)]
pub enum HazardCommand {
    /// Landslide susceptibility by Permen PU 22/2007 (ArcGIS Pro): the preset gives the weights of the 7 natural physical and 7 human activity indicators and the class bounds; you give each indicator's layer and score table (1, 2 or 3)
    Landslide(Box<LandslideArgs>),
}

#[derive(Debug, Args)]
pub struct LandslideArgs {
    /// Config (.toml): grid raster, zone_type A|B|C and one [[indicator]] per Permen indicator
    #[arg(long)]
    pub config: PathBuf,
    /// Output folder: fisik_alami/, aktivitas_manusia/, gabungan/ and landslide.md / .json
    #[arg(long)]
    pub out: PathBuf,
    /// Assess the natural physical aspect only; the report states it is incomplete under the regulation
    #[arg(long)]
    pub physical_only: bool,
    /// Zone polygons (e.g. villages): area per class per zone
    #[arg(long, requires = "zone_field")]
    pub zones: Option<PathBuf>,
    /// Field of --zones naming each zone
    #[arg(long, requires = "zones")]
    pub zone_field: Option<String>,
    /// Print the summary as JSON
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub inventory: InventoryFlags,
    #[command(flatten)]
    pub live: LiveFlags,
}

pub fn run(cmd: HazardCommand, propy: Option<&Path>) -> Result<()> {
    match cmd {
        HazardCommand::Landslide(a) => run_landslide(*a, propy),
    }
}

/// One aspect of the regulation: its indicators and weights, with the pages they come from.
pub struct Aspect {
    pub key: &'static str,
    pub weights: [(&'static str, f64); 7],
    pub weight_source: &'static str,
    pub class_source: &'static str,
}

/// Permen PU 22/2007 p. 25. Vegetation is 10 % as the text says; Tables 2-4 compute it as 1 %
/// (errata E1), which would leave the weights at 0.91 and the totals below 1.00-3.00.
pub const PHYSICAL: Aspect = Aspect {
    key: "fisik_alami",
    weights: [
        ("kemiringan_lereng", 0.30),
        ("kondisi_tanah", 0.15),
        ("batuan_penyusun", 0.20),
        ("curah_hujan", 0.15),
        ("tata_air_lereng", 0.07),
        ("kegempaan", 0.03),
        ("vegetasi", 0.10),
    ],
    weight_source: "Permen PU 22/2007 hal. 25 (vegetasi 10 % menurut teks; errata E1)",
    class_source: "Permen PU 22/2007 hal. 26",
};

/// Permen PU 22/2007 p. 26.
pub const HUMAN: Aspect = Aspect {
    key: "aktivitas_manusia",
    weights: [
        ("pola_tanam", 0.10),
        ("penggalian_pemotongan", 0.20),
        ("pencetakan_kolam", 0.10),
        ("drainase", 0.10),
        ("pembangunan_konstruksi", 0.20),
        ("kepadatan_penduduk", 0.20),
        ("usaha_mitigasi", 0.10),
    ],
    weight_source: "Permen PU 22/2007 hal. 26",
    class_source: "Permen PU 22/2007 hal. 27",
};

pub const COMBINED_KEY: &str = "gabungan";
const COMBINED_CLASS_SOURCE: &str =
    "Permen PU 22/2007 hal. 36 (tipe A), hal. 43 (tipe B), hal. 51 (tipe C)";
/// Class bounds, the same for both aspects and the combination (pp. 26, 27, 36/43/51).
const CLASSES: [(&str, f64, Option<f64>); 3] = [
    ("Rendah", 1.00, None),
    ("Sedang", 1.70, None),
    ("Tinggi", 2.40, Some(3.00)),
];
/// Indicator scores allowed by the regulation (p. 26).
const SCORES: [f64; 3] = [1.0, 2.0, 3.0];

pub const INCOMPLETE_WARNING: &str = "Tidak lengkap menurut Permen PU 22/2007 hal. 36: only the natural physical aspect (fisik alami) was assessed; the regulation's final class averages it with the human activity aspect (aktivitas manusia).";

pub const NOTES: [&str; 4] = [
    "Weights and class bounds are the preset of Permen PU No. 22/PRT/M/2007; score tables and their sources are the user's.",
    "Each indicator is scored 1, 2 or 3 (p. 26); an aspect's score is the sum of weight x score of its 7 indicators (1.00-3.00).",
    "Combined score = (natural physical + human activity) / 2 (p. 36), computed as one weighted sum with every weight halved.",
    "Errata E1: Tables 2, 3 and 4 compute vegetation as 1 % (0.03/0.02/0.01); GeoKit follows the text, 10 % (p. 25), so the weights sum to 1.",
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLandslide {
    grid: PathBuf,
    zone_type: String,
    indicator: Vec<RawIndicator>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIndicator {
    aspect: String,
    name: String,
    raster: Option<PathBuf>,
    polygon: Option<PathBuf>,
    field: Option<String>,
    scores: Vec<toml::Table>,
    score_source: String,
}

/// One overlay plan to run: its folder name under --out and the checked plan.
pub struct AspectPlan {
    pub key: &'static str,
    pub plan: Plan,
}

pub struct Landslide {
    pub zone_type: String,
    pub plans: Vec<AspectPlan>,
}

fn aspect_of(key: &str) -> Option<&'static Aspect> {
    [&PHYSICAL, &HUMAN].into_iter().find(|a| a.key == key)
}

fn check_scores(ind: &RawIndicator) -> Result<()> {
    for rule in &ind.scores {
        let s = match rule.get("score") {
            Some(toml::Value::Integer(i)) => *i as f64,
            Some(toml::Value::Float(f)) => *f,
            _ => bail!(
                "Indicator '{}': every score rule needs score = 1, 2 or 3.",
                ind.name
            ),
        };
        if !SCORES.contains(&s) {
            bail!(
                "Indicator '{}': score {s} is not allowed; Permen PU 22/2007 hal. 26 scores an indicator 1, 2 or 3.",
                ind.name
            );
        }
    }
    Ok(())
}

/// Checks aspect, name and scores of every indicator; every indicator of each required aspect
/// must be present exactly once.
fn check_indicators(raw: &RawLandslide, physical_only: bool) -> Result<()> {
    for (i, ind) in raw.indicator.iter().enumerate() {
        let Some(aspect) = aspect_of(ind.aspect.trim()) else {
            bail!(
                "Indicator '{}': aspect must be \"{}\" or \"{}\" (got \"{}\").",
                ind.name,
                PHYSICAL.key,
                HUMAN.key,
                ind.aspect
            );
        };
        if physical_only && aspect.key == HUMAN.key {
            bail!(
                "--physical-only: remove the {} indicators from the config, or drop the flag.",
                HUMAN.key
            );
        }
        if !aspect.weights.iter().any(|(k, _)| *k == ind.name.trim()) {
            let names: Vec<&str> = aspect.weights.iter().map(|(k, _)| *k).collect();
            bail!(
                "Indicator '{}' is not an indicator of {} in Permen PU 22/2007; use one of: {}.",
                ind.name,
                aspect.key,
                names.join(", ")
            );
        }
        if raw.indicator[..i]
            .iter()
            .any(|o| o.name.trim() == ind.name.trim())
        {
            bail!("Indicator '{}' is listed twice.", ind.name);
        }
        check_scores(ind)?;
    }
    let required: &[&Aspect] = if physical_only {
        &[&PHYSICAL]
    } else {
        &[&PHYSICAL, &HUMAN]
    };
    for a in required {
        let missing: Vec<&str> = a
            .weights
            .iter()
            .map(|(k, _)| *k)
            .filter(|k| !raw.indicator.iter().any(|i| i.name.trim() == *k))
            .collect();
        if !missing.is_empty() {
            let hint = if a.key == HUMAN.key {
                " (or run --physical-only, which the report marks as incomplete)"
            } else {
                ""
            };
            bail!(
                "Missing {} indicators: {}{hint}.",
                a.key,
                missing.join(", ")
            );
        }
    }
    Ok(())
}

fn path_text(p: &Path) -> toml::Value {
    toml::Value::String(p.display().to_string())
}

/// The overlay criterion of one indicator with its preset weight times `factor`.
fn criterion_table(ind: &RawIndicator, aspect: &Aspect, factor: f64) -> toml::Table {
    let name = ind.name.trim();
    let weight = aspect
        .weights
        .iter()
        .find(|(k, _)| *k == name)
        .map_or(f64::NAN, |(_, w)| *w);
    let mut t = toml::Table::new();
    t.insert("name".into(), name.into());
    if let Some(r) = &ind.raster {
        t.insert("raster".into(), path_text(r));
    }
    if let Some(p) = &ind.polygon {
        t.insert("polygon".into(), path_text(p));
    }
    if let Some(f) = &ind.field {
        t.insert("field".into(), f.as_str().into());
    }
    let source = if factor == 1.0 {
        aspect.weight_source.to_string()
    } else {
        format!(
            "{} x 1/2: gabungan = (fisik alami + aktivitas manusia) / 2, hal. 36",
            aspect.weight_source
        )
    };
    t.insert("weight".into(), (weight * factor).into());
    t.insert("weight_source".into(), source.into());
    t.insert(
        "scores".into(),
        toml::Value::Array(ind.scores.iter().cloned().map(toml::Value::Table).collect()),
    );
    t.insert("score_source".into(), ind.score_source.as_str().into());
    t
}

/// An overlay config for the given aspects (factor 1 for one aspect, 1/2 each for the combination).
fn overlay_config(raw: &RawLandslide, aspects: &[&Aspect], class_source: &str) -> Result<String> {
    let factor = 1.0 / aspects.len() as f64;
    let breaks: Vec<toml::Value> = CLASSES
        .iter()
        .map(|(name, min, max)| {
            let mut b = toml::Table::new();
            b.insert("name".into(), (*name).into());
            b.insert("min".into(), (*min).into());
            if let Some(m) = max {
                b.insert("max".into(), (*m).into());
            }
            toml::Value::Table(b)
        })
        .collect();
    let mut classes = toml::Table::new();
    classes.insert("source".into(), class_source.into());
    classes.insert("breaks".into(), toml::Value::Array(breaks));
    let criteria: Vec<toml::Value> = raw
        .indicator
        .iter()
        .filter_map(|ind| {
            let a = aspects.iter().find(|a| a.key == ind.aspect.trim())?;
            Some(toml::Value::Table(criterion_table(ind, a, factor)))
        })
        .collect();
    let mut root = toml::Table::new();
    root.insert("grid".into(), path_text(&raw.grid));
    root.insert("classes".into(), toml::Value::Table(classes));
    root.insert("criterion".into(), toml::Value::Array(criteria));
    toml::to_string(&root).context("Cannot build the overlay config")
}

/// Reads a landslide config and builds the overlay plans: natural physical, then (unless
/// physical_only) human activity and the combination.
pub fn parse_landslide(text: &str, base: &Path, physical_only: bool) -> Result<Landslide> {
    let raw: RawLandslide = toml::from_str(text).context("Invalid landslide config")?;
    let zone_type = raw.zone_type.trim().to_ascii_uppercase();
    if !matches!(zone_type.as_str(), "A" | "B" | "C") {
        bail!(
            "zone_type must be \"A\", \"B\" or \"C\" (Permen PU 22/2007 Tabel 1, hal. 24); got \"{}\".",
            raw.zone_type
        );
    }
    check_indicators(&raw, physical_only)?;
    let mut runs: Vec<(&'static str, Vec<&Aspect>, &str)> =
        vec![(PHYSICAL.key, vec![&PHYSICAL], PHYSICAL.class_source)];
    if !physical_only {
        runs.push((HUMAN.key, vec![&HUMAN], HUMAN.class_source));
        runs.push((COMBINED_KEY, vec![&PHYSICAL, &HUMAN], COMBINED_CLASS_SOURCE));
    }
    let plans = runs
        .into_iter()
        .map(|(key, aspects, src)| {
            let text = overlay_config(&raw, &aspects, src)?;
            let plan = parse_plan(&text, base).with_context(|| format!("Aspect {key}"))?;
            Ok(AspectPlan { key, plan })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Landslide { zone_type, plans })
}

fn overlay_args(a: &LandslideArgs, key: &str) -> OverlayArgs {
    OverlayArgs {
        config: a.config.clone(),
        out: a.out.join(key),
        zones: a.zones.clone(),
        zone_field: a.zone_field.clone(),
        json: a.json,
        // validation and --live act once, on the final plan, in run_landslide
        expect: None,
        inventory: InventoryFlags::default(),
        live: LiveFlags::default(),
    }
}

fn summary_targets(out: &Path) -> [PathBuf; 2] {
    ["md", "json"].map(|e| out.join(format!("landslide.{e}")))
}

pub fn summary(l: &Landslide, a: &LandslideArgs, results: &[(&str, Value)]) -> Value {
    let aspects: Vec<Value> = results
        .iter()
        .map(|(key, p)| {
            json!({
                "aspect": key,
                "folder": a.out.join(key).display().to_string(),
                "class_source": p["class_source"],
                "classes": p["classes"],
                "score": p["score"],
                "cells": p["cells"],
            })
        })
        .collect();
    json!({
        "tool": "geokit hazard landslide",
        "version": env!("CARGO_PKG_VERSION"),
        "preset": "Permen PU No. 22/PRT/M/2007",
        "config": a.config.display().to_string(),
        "zone_type": l.zone_type,
        "physical_only": a.physical_only,
        "warning": a.physical_only.then_some(INCOMPLETE_WARNING),
        "aspects": aspects,
        "notes": NOTES,
    })
}

fn render_markdown(s: &Value) -> String {
    let mut md = String::from("# Landslide Susceptibility (`geokit hazard landslide`)\n\n");
    md.push_str(&format!(
        "- Preset: {}\n- Config: `{}`\n- Zone type: {}\n\n",
        s["preset"].as_str().unwrap_or(""),
        s["config"].as_str().unwrap_or(""),
        s["zone_type"].as_str().unwrap_or("")
    ));
    if let Some(w) = s["warning"].as_str() {
        md.push_str(&format!("> **WARNING:** {w}\n\n"));
    }
    if !s["validation"].is_null() {
        md.push_str(&format!(
            "{} (on `{}`)\n\n",
            extras::validation_line(&s["validation"]),
            s["validated_aspect"].as_str().unwrap_or("")
        ));
    }
    for a in s["aspects"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "## {}\n\nClasses: {} — details in `{}`\n\n| Class | Area (ha) | % |\n|---|---|---|\n",
            a["aspect"].as_str().unwrap_or(""),
            a["class_source"].as_str().unwrap_or(""),
            a["folder"].as_str().unwrap_or("")
        ));
        for c in a["classes"].as_array().into_iter().flatten() {
            md.push_str(&format!(
                "| {} | {} | {} |\n",
                c["class"].as_str().unwrap_or(""),
                c["area_ha"],
                c["percent"]
            ));
        }
        md.push('\n');
    }
    md.push_str("## Notes\n\n");
    for n in s["notes"].as_array().into_iter().flatten() {
        md.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
    }
    md
}

fn print(s: &Value, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(s)?);
        return Ok(());
    }
    if let Some(w) = s["warning"].as_str() {
        println!("WARNING: {w}");
    }
    for a in s["aspects"].as_array().into_iter().flatten() {
        println!("{}:", a["aspect"].as_str().unwrap_or(""));
        for c in a["classes"].as_array().into_iter().flatten() {
            println!(
                "  {:<8} {:>12} ha  {:>6} %",
                c["class"].as_str().unwrap_or(""),
                c["area_ha"],
                c["percent"]
            );
        }
    }
    if !s["validation"].is_null() {
        println!("{}", extras::validation_line(&s["validation"]));
    }
    Ok(())
}

/// Validation and `--live` on the final plan: the combination, or the physical aspect alone.
fn finish(
    a: &LandslideArgs,
    l: &Landslide,
    v: Option<&extras::Validation>,
    s: &mut Value,
    propy: Option<&Path>,
) -> Result<()> {
    let Some(last) = l.plans.last() else {
        return Ok(());
    };
    let t = super::model_overlay_report::targets(&a.out.join(last.key));
    let names: Vec<String> = last.plan.classes.iter().map(|c| c.name.clone()).collect();
    if let Some(v) = v {
        let va = extras::validate_args(v, &t.class, &t.score, names.clone(), &a.out);
        s["validated_aspect"] = json!(last.key);
        s["validation"] = extras::run_validation(&va, propy)?;
    }
    if a.live.live {
        let label = if last.key == "gabungan" {
            "Gabungan"
        } else {
            "Fisik alami"
        };
        s["live"] = extras::live_show(
            &a.live,
            &extras::LiveLayers {
                group: LIVE_GROUP,
                label,
                class_raster: &t.class,
                class_names: &names,
                score_raster: &t.score,
                score_range: SCORE_RANGE,
                preset: "hazard-pastel",
            },
        )?;
    }
    Ok(())
}

fn run_landslide(a: LandslideArgs, propy: Option<&Path>) -> Result<()> {
    crate::gis::validate_within_workspace_root(&a.config)?;
    let text = fs::read_to_string(&a.config)
        .with_context(|| format!("Cannot read config {}", a.config.display()))?;
    let base = a.config.parent().unwrap_or(Path::new("."));
    let l = parse_landslide(&text, base, a.physical_only)?;
    // every target is checked before the first ArcGIS run, so one refusal writes nothing
    // the last plan (combined, or physical alone) reads every input
    let inputs: Vec<&Path> = l
        .plans
        .last()
        .map(|p| p.plan.input_paths())
        .unwrap_or_default();
    let overwrite = crate::engine::overwrite_enabled();
    let validation = extras::check_inventory(&a.inventory, Some(Expect::High))?;
    let mut targets: Vec<PathBuf> = summary_targets(&a.out).to_vec();
    if validation.is_some() {
        targets.extend(extras::validation_targets(&a.out));
    }
    for p in &l.plans {
        targets.extend(super::model_overlay_report::targets(&a.out.join(p.key)).all());
    }
    for t in &targets {
        crate::gis::check_safe_output_path(t, &inputs, overwrite)?;
    }
    extras::live_preflight(&a.live)?;
    if a.json {
        crate::engine::set_quiet(true);
    }
    let mut results: Vec<(&str, Value)> = Vec::with_capacity(l.plans.len());
    for p in &l.plans {
        let payload = run_plan(&p.plan, &overlay_args(&a, p.key), propy)
            .with_context(|| format!("Aspect {}", p.key))?;
        results.push((p.key, payload));
    }
    let mut s = summary(&l, &a, &results);
    finish(&a, &l, validation.as_ref(), &mut s, propy)?;
    let [md, js] = summary_targets(&a.out);
    fs::write(&md, render_markdown(&s))
        .with_context(|| format!("Cannot write {}", md.display()))?;
    fs::write(&js, serde_json::to_string_pretty(&s)?)
        .with_context(|| format!("Cannot write {}", js.display()))?;
    print(&s, a.json)
}

#[cfg(test)]
#[path = "hazard_tests.rs"]
mod tests;
