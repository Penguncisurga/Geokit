//! `geokit model overlay` (hazard spec v3.1 §4, PR 2a): weighted overlay from a TOML config.
//! Rust reads and checks the config (sources, weights, score and class tables) and writes the
//! report; the ArcGIS Pro runner action `model_overlay_compute` applies the same rules per cell
//! on one grid, and the checked rasters are copied to their targets only when nothing failed.

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// |sum of weights - 1| above this is refused (AHP weights are rounded to 5 decimals).
pub const WEIGHT_SUM_TOLERANCE: f64 = 0.001;
/// The weighted sum is rounded to this many decimals before it is classed, so binary rounding
/// (0.3 * 3 + ... = 1.6999999999999997) cannot move a cell across a class boundary.
pub const SCORE_DECIMALS: i32 = 9;

/// Flags of `model overlay`.
#[derive(Debug, Args)]
pub struct OverlayArgs {
    /// Overlay config (.toml): grid raster, criteria with score tables and weights, final classes
    #[arg(long)]
    pub config: PathBuf,
    /// Output folder: overlay_score.tif, overlay_class.tif and overlay.csv / .md / .json
    #[arg(long)]
    pub out: PathBuf,
    /// Zone polygons (e.g. villages): area per class per zone
    #[arg(long, requires = "zone_field")]
    pub zones: Option<PathBuf>,
    /// Field of --zones naming each zone
    #[arg(long, requires = "zones")]
    pub zone_field: Option<String>,
    /// Print the report as JSON
    #[arg(long)]
    pub json: bool,
    /// With --inventory: where the events should gather, high (heaviest class) or low (lightest)
    #[arg(long, value_enum, requires = "inventory")]
    pub expect: Option<super::model_validate::Expect>,
    #[command(flatten)]
    pub inventory: super::overlay_extras::InventoryFlags,
    #[command(flatten)]
    pub live: super::overlay_extras::LiveFlags,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    grid: PathBuf,
    classes: RawClasses,
    weights: Option<RawWeights>,
    criterion: Vec<RawCriterion>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClasses {
    source: String,
    breaks: Vec<RawBreak>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBreak {
    name: String,
    min: f64,
    max: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWeights {
    ahp: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCriterion {
    name: String,
    raster: Option<PathBuf>,
    polygon: Option<PathBuf>,
    field: Option<String>,
    weight: Option<f64>,
    weight_source: Option<String>,
    scores: Vec<RawRule>,
    score_source: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    min: Option<f64>,
    max: Option<f64>,
    value: Option<toml::Value>,
    score: f64,
}

/// One range of a score or class table: lo <= x < hi, or lo <= x <= hi for the top range.
#[derive(Debug, Clone, PartialEq)]
pub struct Range {
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    pub hi_inclusive: bool,
    pub score: f64,
}

/// A value of a value-score table: a number (raster cell, numeric field) or a text.
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Num(f64),
    Text(String),
}

#[derive(Debug, Clone)]
pub enum Scores {
    Ranges(Vec<Range>),
    Values(Vec<(Key, f64)>),
}

#[derive(Debug, Clone)]
pub enum Source {
    Raster(PathBuf),
    Polygon { path: PathBuf, field: String },
}

#[derive(Debug, Clone)]
pub struct Criterion {
    pub name: String,
    pub source: Source,
    pub weight: f64,
    pub weight_source: String,
    pub scores: Scores,
    pub score_source: String,
}

#[derive(Debug, Clone)]
pub struct Class {
    pub name: String,
    pub lo: f64,
    pub hi: Option<f64>,
    pub hi_inclusive: bool,
}

#[derive(Debug, Clone)]
pub enum WeightOrigin {
    Manual,
    Ahp { path: PathBuf, cr: f64, cr_max: f64 },
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub grid: PathBuf,
    pub criteria: Vec<Criterion>,
    pub classes: Vec<Class>,
    pub class_source: String,
    pub weights: WeightOrigin,
    pub weight_sum: f64,
}

impl Plan {
    pub fn input_paths(&self) -> Vec<&Path> {
        let mut v = vec![self.grid.as_path()];
        for c in &self.criteria {
            v.push(match &c.source {
                Source::Raster(p) | Source::Polygon { path: p, .. } => p.as_path(),
            });
        }
        if let WeightOrigin::Ahp { path, .. } = &self.weights {
            v.push(path.as_path());
        }
        v
    }
}

fn required_text(value: &str, what: &str) -> Result<String> {
    let t = value.trim();
    if t.is_empty() {
        bail!("{what} must not be empty.");
    }
    Ok(t.to_string())
}

fn finite(x: f64, what: &str) -> Result<f64> {
    if !x.is_finite() {
        bail!("{what} must be a finite number (got {x}).");
    }
    Ok(x)
}

/// Range rules sorted by lower bound: no overlap, open ends only at the ends, the top range
/// includes its max (owner decision 2026-12-06).
pub fn range_rules(rules: &[(Option<f64>, Option<f64>, f64)], what: &str) -> Result<Vec<Range>> {
    if rules.is_empty() {
        bail!("{what}: the table is empty.");
    }
    let mut out = Vec::with_capacity(rules.len());
    for &(lo, hi, score) in rules {
        if lo.is_none() && hi.is_none() {
            bail!("{what}: a range needs min, max or both.");
        }
        let lo = lo.map(|v| finite(v, &format!("{what}: min"))).transpose()?;
        let hi = hi.map(|v| finite(v, &format!("{what}: max"))).transpose()?;
        if let (Some(a), Some(b)) = (lo, hi) {
            if a >= b {
                bail!("{what}: min {a} must be below max {b}.");
            }
        }
        let score = finite(score, &format!("{what}: score"))?;
        out.push(Range {
            lo,
            hi,
            hi_inclusive: false,
            score,
        });
    }
    out.sort_by(|a, b| {
        let key = |r: &Range| r.lo.unwrap_or(f64::NEG_INFINITY);
        key(a).total_cmp(&key(b))
    });
    let last = out.len() - 1;
    for i in 0..last {
        let (a, b) = (&out[i], &out[i + 1]);
        match (a.hi, b.lo) {
            (None, _) => bail!("{what}: only the top range may be open above (no max)."),
            (_, None) => bail!("{what}: only the bottom range may be open below (no min)."),
            (Some(h), Some(l)) if h > l => bail!("{what}: ranges overlap ({h} > {l})."),
            _ => {}
        }
    }
    out[last].hi_inclusive = out[last].hi.is_some();
    Ok(out)
}

/// Score of `v` under range rules, or None (no rule: the run stops and reports it). Reference for the runner's
/// numpy rule (`_ov_*`); the golden tests pin both to the same values.
#[cfg(test)]
pub fn score_of(rules: &[Range], v: f64) -> Option<f64> {
    rules
        .iter()
        .find(|r| {
            r.lo.is_none_or(|lo| v >= lo)
                && r.hi
                    .is_none_or(|hi| if r.hi_inclusive { v <= hi } else { v < hi })
        })
        .map(|r| r.score)
}

/// Weighted sum rounded to SCORE_DECIMALS, as the runner does. Reference for the runner's
/// numpy rule (`_ov_*`); the golden tests pin both to the same values.
#[cfg(test)]
pub fn round_score(x: f64) -> f64 {
    let f = 10f64.powi(SCORE_DECIMALS);
    (x * f).round() / f
}

/// Index of the class of score `s`, or None. Reference for the runner's
/// numpy rule (`_ov_*`); the golden tests pin both to the same values.
#[cfg(test)]
pub fn class_of(classes: &[Class], s: f64) -> Option<usize> {
    classes.iter().position(|c| {
        s >= c.lo
            && c.hi
                .is_none_or(|hi| if c.hi_inclusive { s <= hi } else { s < hi })
    })
}

/// Final classes from lightest to heaviest: each ends at the next one's min; only the top class
/// takes a max, which it includes.
fn class_table(raw: &[RawBreak]) -> Result<Vec<Class>> {
    if raw.is_empty() {
        bail!("[classes]: breaks is empty.");
    }
    let mut sorted: Vec<&RawBreak> = raw.iter().collect();
    sorted.sort_by(|a, b| a.min.total_cmp(&b.min));
    let last = sorted.len() - 1;
    let mut out: Vec<Class> = Vec::with_capacity(raw.len());
    for (i, b) in sorted.iter().enumerate() {
        let name = required_text(&b.name, "[classes]: class name")?;
        if out.iter().any(|c| c.name.eq_ignore_ascii_case(&name)) {
            bail!("[classes]: class '{name}' is listed twice.");
        }
        let lo = finite(b.min, "[classes]: min")?;
        let hi = if i < last {
            if b.max.is_some() {
                bail!("[classes]: only the top class takes a max; '{name}' ends at the next class's min.");
            }
            Some(sorted[i + 1].min)
        } else {
            b.max.map(|m| finite(m, "[classes]: max")).transpose()?
        };
        if hi.is_some_and(|h| h <= lo) {
            bail!(
                "[classes]: class '{name}' is empty (min {lo}, next bound {}).",
                hi.unwrap_or(lo)
            );
        }
        out.push(Class {
            name,
            lo,
            hi,
            hi_inclusive: i == last && hi.is_some(),
        });
    }
    Ok(out)
}

fn value_key(v: &toml::Value, what: &str) -> Result<Key> {
    match v {
        toml::Value::Integer(i) => Ok(Key::Num(*i as f64)),
        toml::Value::Float(f) => Ok(Key::Num(finite(*f, what)?)),
        toml::Value::String(s) => Ok(Key::Text(required_text(s, what)?)),
        other => bail!("{what}: a value must be a number or a text (got {other})."),
    }
}

fn score_table(c: &RawCriterion, is_raster: bool) -> Result<Scores> {
    let what = format!("Criterion '{}'", c.name);
    let by_value = c.scores.iter().any(|r| r.value.is_some());
    if !by_value {
        let rules: Vec<_> = c.scores.iter().map(|r| (r.min, r.max, r.score)).collect();
        return Ok(Scores::Ranges(range_rules(&rules, &what)?));
    }
    if c.scores
        .iter()
        .any(|r| r.value.is_none() || r.min.is_some() || r.max.is_some())
    {
        bail!("{what}: a table takes either value = ... or min/max ranges, not both.");
    }
    let mut out: Vec<(Key, f64)> = Vec::with_capacity(c.scores.len());
    for r in &c.scores {
        let key = value_key(
            r.value.as_ref().unwrap_or(&toml::Value::Boolean(false)),
            &what,
        )?;
        if is_raster && matches!(key, Key::Text(_)) {
            bail!("{what}: a raster's cell values are numbers; write value = 3, not \"3\".");
        }
        if out.iter().any(|(k, _)| *k == key) {
            bail!("{what}: value {key:?} is listed twice.");
        }
        out.push((key, finite(r.score, &format!("{what}: score"))?));
    }
    Ok(Scores::Values(out))
}

fn resolve(base: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn criterion(c: &RawCriterion, base: &Path) -> Result<Criterion> {
    let name = required_text(&c.name, "Criterion name")?;
    let source = match (&c.raster, &c.polygon, &c.field) {
        (Some(r), None, None) => Source::Raster(resolve(base, r)),
        (None, Some(p), Some(f)) => Source::Polygon {
            path: resolve(base, p),
            field: required_text(f, &format!("Criterion '{name}': field"))?,
        },
        (None, Some(_), None) => bail!("Criterion '{name}': a polygon needs field = ..."),
        (Some(_), _, Some(_)) => bail!("Criterion '{name}': field is for polygons only."),
        _ => bail!("Criterion '{name}': give exactly one of raster = ... or polygon = ..."),
    };
    let scores = score_table(c, matches!(source, Source::Raster(_)))?;
    let score_source = required_text(
        &c.score_source,
        &format!("Criterion '{name}': score_source"),
    )?;
    Ok(Criterion {
        name,
        source,
        weight: f64::NAN,
        weight_source: String::new(),
        scores,
        score_source,
    })
}

/// Weights from `model ahp --json`, matched to the criteria by name.
fn ahp_weights(path: &Path, criteria: &mut [Criterion]) -> Result<WeightOrigin> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("Cannot read AHP result {}", path.display()))?;
    let v: Value = serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not the JSON of `geokit model ahp --json`",
            path.display()
        )
    })?;
    let (Some(rows), Some(cr), Some(cr_max)) = (
        v["weights"].as_array(),
        v["cr"].as_f64(),
        v["cr_max"].as_f64(),
    ) else {
        bail!(
            "{} lacks weights, cr or cr_max: use the JSON of `geokit model ahp --json`.",
            path.display()
        );
    };
    if v["consistent"].as_bool() != Some(true) {
        bail!(
            "AHP result {} is not consistent (CR {cr} >= {cr_max}); revise the comparisons first.",
            path.display()
        );
    }
    if rows.len() != criteria.len() {
        bail!(
            "AHP result has {} criteria, the config {}.",
            rows.len(),
            criteria.len()
        );
    }
    let source = format!("AHP {} (CR {cr})", path.display());
    for c in criteria.iter_mut() {
        let w = rows
            .iter()
            .find(|r| r["criterion"].as_str().map(str::trim) == Some(c.name.as_str()))
            .and_then(|r| r["weight"].as_f64())
            .with_context(|| {
                format!(
                    "Criterion '{}' is not in the AHP result {}.",
                    c.name,
                    path.display()
                )
            })?;
        c.weight = w;
        c.weight_source = source.clone();
    }
    Ok(WeightOrigin::Ahp {
        path: path.to_path_buf(),
        cr,
        cr_max,
    })
}

fn manual_weights(raw: &[RawCriterion], criteria: &mut [Criterion]) -> Result<()> {
    for (r, c) in raw.iter().zip(criteria.iter_mut()) {
        let (Some(w), Some(src)) = (r.weight, r.weight_source.as_deref()) else {
            bail!(
                "Criterion '{}': give weight and weight_source, or [weights] ahp = ...",
                c.name
            );
        };
        c.weight = finite(w, &format!("Criterion '{}': weight", c.name))?;
        c.weight_source = required_text(src, &format!("Criterion '{}': weight_source", c.name))?;
    }
    Ok(())
}

/// Reads and checks an overlay config; relative paths are taken from the config's folder.
pub fn parse_plan(text: &str, base: &Path) -> Result<Plan> {
    let raw: RawConfig = toml::from_str(text).context("Invalid overlay config")?;
    if raw.criterion.is_empty() {
        bail!("The config has no [[criterion]].");
    }
    let mut criteria = raw
        .criterion
        .iter()
        .map(|c| criterion(c, base))
        .collect::<Result<Vec<_>>>()?;
    for (i, c) in criteria.iter().enumerate() {
        if criteria[..i]
            .iter()
            .any(|o| o.name.eq_ignore_ascii_case(&c.name))
        {
            bail!("Criterion '{}' is listed twice.", c.name);
        }
    }
    let weights = match &raw.weights {
        Some(w) => {
            if raw
                .criterion
                .iter()
                .any(|c| c.weight.is_some() || c.weight_source.is_some())
            {
                bail!("Give weights either per criterion or by [weights] ahp = ..., not both.");
            }
            ahp_weights(&resolve(base, &w.ahp), &mut criteria)?
        }
        None => {
            manual_weights(&raw.criterion, &mut criteria)?;
            WeightOrigin::Manual
        }
    };
    if let Some(c) = criteria.iter().find(|c| c.weight <= 0.0) {
        bail!(
            "Criterion '{}': weight must be above 0 (got {}).",
            c.name,
            c.weight
        );
    }
    let weight_sum: f64 = criteria.iter().map(|c| c.weight).sum();
    if (weight_sum - 1.0).abs() > WEIGHT_SUM_TOLERANCE {
        bail!("Weights sum to {weight_sum}, not 1 (tolerance {WEIGHT_SUM_TOLERANCE}); GeoKit does not rescale them.");
    }
    Ok(Plan {
        grid: resolve(base, &raw.grid),
        criteria,
        classes: class_table(&raw.classes.breaks)?,
        class_source: required_text(&raw.classes.source, "[classes] source")?,
        weights,
        weight_sum,
    })
}

fn key_json(k: &Key) -> Value {
    match k {
        Key::Num(n) => json!(n),
        Key::Text(t) => json!(t),
    }
}

/// Runner payload for `model_overlay_compute`.
pub fn compute_payload(plan: &Plan, args: &OverlayArgs, work: &Path, result_json: &Path) -> Value {
    use crate::engine::abs_string;
    let criteria: Vec<Value> = plan
        .criteria
        .iter()
        .map(|c| {
            let (kind, rules) = match &c.scores {
                Scores::Ranges(r) => (
                    "range",
                    r.iter()
                        .map(|r| json!([r.lo, r.hi, r.hi_inclusive, r.score]))
                        .collect::<Vec<_>>(),
                ),
                Scores::Values(v) => (
                    "value",
                    v.iter()
                        .map(|(k, s)| json!([key_json(k), s]))
                        .collect::<Vec<_>>(),
                ),
            };
            let mut o = json!({ "name": c.name, "weight": c.weight, "kind": kind, "rules": rules });
            match &c.source {
                Source::Raster(p) => o["raster"] = json!(abs_string(p)),
                Source::Polygon { path, field } => {
                    o["polygon"] = json!(abs_string(path));
                    o["field"] = json!(field);
                }
            }
            o
        })
        .collect();
    let classes: Vec<Value> = plan
        .classes
        .iter()
        .enumerate()
        .map(|(i, c)| json!([c.lo, c.hi, c.hi_inclusive, i + 1]))
        .collect();
    json!({
        "action": "model_overlay_compute",
        "grid": abs_string(&plan.grid),
        "criteria": criteria,
        "classes": classes,
        "zones": args.zones.as_deref().map(abs_string),
        "zone_field": args.zone_field,
        "work_dir": work.display().to_string(),
        "result_json": result_json.display().to_string(),
    })
}

fn is_geojson(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("geojson") || e.eq_ignore_ascii_case("json"))
}

fn check_inputs(plan: &Plan, args: &OverlayArgs) -> Result<Vec<PathBuf>> {
    let mut inputs: Vec<PathBuf> = plan
        .input_paths()
        .into_iter()
        .map(Path::to_path_buf)
        .collect();
    inputs.extend(args.zones.clone());
    for p in &inputs {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.exists() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    let vectors = plan
        .criteria
        .iter()
        .filter_map(|c| match &c.source {
            Source::Polygon { path, .. } => Some(path.as_path()),
            Source::Raster(_) => None,
        })
        .chain(args.zones.as_deref());
    if let Some(p) = vectors.into_iter().find(|p| is_geojson(p)) {
        bail!("{} is GeoJSON; convert it to a shapefile or geodatabase first (e.g. `geokit gp convert`).", p.display());
    }
    Ok(inputs)
}

pub fn run(args: OverlayArgs, propy: Option<&Path>) -> Result<()> {
    crate::gis::validate_within_workspace_root(&args.config)?;
    let text = fs::read_to_string(&args.config)
        .with_context(|| format!("Cannot read config {}", args.config.display()))?;
    let base = args.config.parent().unwrap_or(Path::new("."));
    let plan = parse_plan(&text, base)?;
    let validation = super::overlay_extras::check_inventory(&args.inventory, args.expect)?;
    if validation.is_some() {
        let inputs = plan.input_paths();
        let overwrite = crate::engine::overwrite_enabled();
        for t in super::overlay_extras::validation_targets(&args.out) {
            crate::gis::check_safe_output_path(&t, &inputs, overwrite)?;
        }
    }
    super::overlay_extras::live_preflight(&args.live)?;
    let mut payload = run_plan(&plan, &args, propy)?;
    let targets = super::model_overlay_report::targets(&args.out);
    let names: Vec<String> = plan.classes.iter().map(|c| c.name.clone()).collect();
    if let Some(v) = &validation {
        let va = super::overlay_extras::validate_args(
            v,
            &targets.class,
            &targets.score,
            names.clone(),
            &args.out,
        );
        payload["validation"] = super::overlay_extras::run_validation(&va, propy)?;
    }
    if args.live.live {
        let label = args
            .config
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("overlay");
        let hi = plan.classes.last().and_then(|c| c.hi);
        let range = (
            plan.classes[0].lo,
            hi.or(payload["score"]["max"].as_f64())
                .unwrap_or(plan.classes[0].lo + 1.0),
        );
        payload["live"] = super::overlay_extras::live_show(
            &args.live,
            &super::overlay_extras::LiveLayers {
                group: "GeoKit overlay",
                label,
                class_raster: &targets.class,
                class_names: &names,
                score_raster: &targets.score,
                score_range: range,
                preset: "viridis",
            },
        )?;
    }
    super::model_overlay_report::write(&targets, &payload)?;
    super::model_overlay_report::print(&payload, &targets, args.json)?;
    if !args.json && validation.is_some() {
        println!(
            "{}",
            super::overlay_extras::validation_line(&payload["validation"])
        );
    }
    Ok(())
}

/// Runs a checked plan on ArcGIS Pro and writes its rasters and reports to `args.out`; returns
/// the report payload. `geokit hazard landslide` runs one plan per aspect through it.
pub fn run_plan(plan: &Plan, args: &OverlayArgs, propy: Option<&Path>) -> Result<Value> {
    let inputs = check_inputs(plan, args)?;
    let input_refs: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
    let overwrite = crate::engine::overwrite_enabled();
    let targets = super::model_overlay_report::targets(&args.out);
    for t in targets.all() {
        crate::gis::check_safe_output_path(&t, &input_refs, overwrite)?;
    }
    let work = tempfile::Builder::new()
        .prefix("geokit_overlay_")
        .tempdir()
        .context("Failed to create a work folder for the overlay")?;
    let result_json = work.path().join("overlay_result.json");
    if args.json {
        crate::engine::set_quiet(true);
    }
    crate::engine::run_arcpy_job(
        propy,
        &compute_payload(plan, args, work.path(), &result_json),
    )?;
    let res = super::model_overlay_report::read_result(&result_json)?;
    super::model_overlay_report::check_result(plan, &res)?;
    let labels: Vec<Value> = plan
        .classes
        .iter()
        .enumerate()
        .map(|(i, c)| json!([i + 1, c.name]))
        .collect();
    let work_r = res
        .work
        .as_ref()
        .context("ArcGIS Pro did not return the work rasters")?;
    crate::engine::run_arcpy_job(
        propy,
        &json!({
            "action": "hydro_usle_write",
            "rasters": [
                [work_r.score, crate::engine::abs_string(&targets.score), Value::Null],
                [work_r.class, crate::engine::abs_string(&targets.class), labels],
            ],
            "inputs": inputs.iter().map(|p| crate::engine::abs_string(p)).collect::<Vec<_>>(),
        }),
    )?;
    let payload = super::model_overlay_report::build_payload(plan, args, &res, &targets);
    super::model_overlay_report::write(&targets, &payload)?;
    Ok(payload)
}

#[cfg(test)]
#[path = "model_overlay_tests.rs"]
mod tests;
