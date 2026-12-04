//! Runs `geokit hydro usle` on land units (polygons or a table): soil loss per unit, erosion
//! hazard (TBE), sediment yield per sub-catchment, and the CSV / Markdown / JSON reports.

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::curve_number_report::{prop_text, read_units, Unit};
use super::usle::{
    annual_r, erosion_class, parse_rain_csv, sdr, soil_loss, tbe, thickness_mm, RMethod, SdrMethod,
    EROSION_CLASS_NAMES, SOLUM_NAMES, TBE_CODES,
};

pub const METHOD_SOURCE: &str = "Permenhut P.32/Menhut-II/2009 Bab V (USLE p. 37-50, TBE Tabel 17 p. 52), revoked; its method is still widely cited. Sediment delivery: Vanoni (1975), Boyce (1975), USDA-SCS (1972)";
pub const CATALOG_ID: &str =
    "usle-permenhut + sdr-sedimen (GeoKit parameter catalog, extracted 2026-12-02)";
/// P.32/2009 gives K from 0.00 to 0.69.
const K_MAX: f64 = 0.69;

/// Where R comes from.
pub enum RSource {
    Field(String),
    Value(f64),
    Csv { path: PathBuf, method: RMethod },
}

pub struct UsleRun {
    pub input: PathBuf,
    pub r: RSource,
    pub k_field: String,
    pub ls_field: String,
    pub c_field: String,
    pub p_field: String,
    pub solum_field: Option<String>,
    pub subbasin_field: Option<String>,
    pub id_field: Option<String>,
    pub sdr: Option<SdrMethod>,
    pub bulk_density: f64,
    pub area_field: String,
    pub out: Option<PathBuf>,
    pub json: bool,
    pub overwrite: bool,
}

/// One land unit's result.
struct UnitResult {
    id: String,
    subbasin: Option<String>,
    area_ha: f64,
    r: f64,
    k: f64,
    ls: f64,
    c: f64,
    p: f64,
    a: f64,
    solum_cm: Option<f64>,
}

impl UnitResult {
    fn erosion_t(&self) -> f64 {
        self.a * self.area_ha
    }
}

pub fn run(cfg: &UsleRun) -> Result<()> {
    crate::gis::validate_within_workspace_root(&cfg.input)?;
    if !cfg.input.is_file() {
        bail!("Input does not exist: {}", cfg.input.display());
    }
    if cfg.sdr.is_some() && !(cfg.bulk_density.is_finite() && cfg.bulk_density > 0.0) {
        bail!(
            "--bulk-density must be > 0 g/cm3 (got {}).",
            cfg.bulk_density
        );
    }
    let (r_const, r_info) = resolve_r(&cfg.r)?;
    let inputs = report_inputs(cfg);
    check_report_targets(cfg.out.as_deref(), &inputs, cfg.overwrite)?;
    let (units, crs_label) = read_units(&cfg.input, &cfg.area_field)?;
    let results = compute_units(cfg, &units, r_const)?;
    let payload = build_payload(cfg, &results, &crs_label, r_info);
    emit(
        cfg.out.as_deref(),
        &inputs,
        &payload,
        cfg.json,
        cfg.overwrite,
    )
}

/// Writes the reports (if `out`) and prints the summary or the JSON.
pub(crate) fn emit(
    out: Option<&Path>,
    inputs: &[&Path],
    payload: &Value,
    json: bool,
    overwrite: bool,
) -> Result<()> {
    let written = match out {
        Some(out) => write_outputs(out, inputs, payload, overwrite)?,
        None => Vec::new(),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(payload)?);
    } else {
        print!("{}", summary_text(payload));
        for p in &written {
            println!("OK Report -> {}", p.display());
        }
    }
    Ok(())
}

/// Refuses report targets before any work (Safe Mode, workspace root).
pub(crate) fn check_report_targets(
    out: Option<&Path>,
    inputs: &[&Path],
    overwrite: bool,
) -> Result<()> {
    for f in out.map(output_files).unwrap_or_default() {
        crate::gis::check_safe_output_path(&f, inputs, overwrite)?;
    }
    Ok(())
}

fn report_inputs(cfg: &UsleRun) -> Vec<&Path> {
    let mut v = vec![cfg.input.as_path()];
    if let RSource::Csv { path, .. } = &cfg.r {
        v.push(path.as_path());
    }
    v
}

/// A constant R (value or rainfall CSV) and what to report about it.
pub(crate) fn resolve_r(r: &RSource) -> Result<(Option<f64>, Value)> {
    match r {
        RSource::Field(f) => Ok((None, json!({ "source": "field", "field": f }))),
        RSource::Value(v) => {
            if !(v.is_finite() && *v >= 0.0) {
                bail!("--r must be >= 0 (got {v}).");
            }
            Ok((Some(*v), json!({ "source": "value", "value": v })))
        }
        RSource::Csv { path, method } => {
            crate::gis::validate_within_workspace_root(path)?;
            if !path.is_file() {
                bail!("Rainfall CSV does not exist: {}", path.display());
            }
            let months = parse_rain_csv(&crate::gis::read_text_no_bom(path)?, *method)?;
            let r = annual_r(&months, *method);
            Ok((
                Some(r),
                json!({
                    "source": "rainfall csv",
                    "csv": path.display().to_string(),
                    "method": method.label(),
                    "value": round(r, 3),
                }),
            ))
        }
    }
}

fn prop_num(u: &Unit, n: usize, field: &str) -> Result<f64> {
    let Some(raw) = prop_text(&u.props, field) else {
        bail!("Unit {n}: field '{field}' is missing or empty.");
    };
    let v: f64 = raw
        .replace(',', ".")
        .parse()
        .map_err(|_| anyhow::anyhow!("Unit {n}: field '{field}' = '{raw}' is not a number."))?;
    if !(v.is_finite() && v >= 0.0) {
        bail!("Unit {n}: field '{field}' = {v} must be >= 0.");
    }
    Ok(v)
}

fn compute_units(cfg: &UsleRun, units: &[Unit], r_const: Option<f64>) -> Result<Vec<UnitResult>> {
    let mut out = Vec::with_capacity(units.len());
    for (i, u) in units.iter().enumerate() {
        let n = i + 1;
        let r = match (&cfg.r, r_const) {
            (RSource::Field(f), _) => prop_num(u, n, f)?,
            (_, Some(v)) => v,
            _ => unreachable!("R is a field or a constant"),
        };
        let k = prop_num(u, n, &cfg.k_field)?;
        let ls = prop_num(u, n, &cfg.ls_field)?;
        let c = prop_num(u, n, &cfg.c_field)?;
        let p = prop_num(u, n, &cfg.p_field)?;
        for (name, v) in [("C", c), ("P", p)] {
            if v > 1.0 {
                bail!("Unit {n}: {name} = {v} is above 1 (P.32/2009: C from 0.001 to 1.0; P is a ratio to no conservation).");
            }
        }
        let solum_cm = cfg
            .solum_field
            .as_deref()
            .map(|f| prop_num(u, n, f))
            .transpose()?;
        let id = cfg
            .id_field
            .as_deref()
            .map(|f| {
                prop_text(&u.props, f)
                    .ok_or_else(|| anyhow::anyhow!("Unit {n}: id field '{f}' is missing or empty."))
            })
            .transpose()?
            .unwrap_or_else(|| n.to_string());
        let subbasin = cfg
            .subbasin_field
            .as_deref()
            .map(|f| {
                prop_text(&u.props, f).ok_or_else(|| {
                    anyhow::anyhow!("Unit {n}: sub-catchment field '{f}' is missing or empty.")
                })
            })
            .transpose()?;
        out.push(UnitResult {
            id,
            subbasin,
            area_ha: u.area_m2 / 10_000.0,
            r,
            k,
            ls,
            c,
            p,
            a: soil_loss(r, k, ls, c, p),
            solum_cm,
        });
    }
    Ok(out)
}

pub(crate) fn round(v: f64, dp: i32) -> f64 {
    let f = 10f64.powi(dp);
    (v * f).round() / f
}

fn pct(part: f64, total: f64) -> f64 {
    if total > 0.0 {
        round(part / total * 100.0, 2)
    } else {
        0.0
    }
}

fn build_payload(cfg: &UsleRun, rs: &[UnitResult], crs_label: &str, r_info: Value) -> Value {
    let area: f64 = rs.iter().map(|u| u.area_ha).sum();
    let erosion: f64 = rs.iter().map(UnitResult::erosion_t).sum();
    let mut by_class = [0.0f64; 5];
    for u in rs {
        by_class[erosion_class(u.a) - 1] += u.area_ha;
    }
    let classes = class_rows(&by_class, area);
    let tbe_summary = cfg.solum_field.as_ref().map(|_| {
        let mut by = [0.0f64; 5];
        for u in rs {
            let code = tbe(u.solum_cm.unwrap_or(0.0), u.a);
            if let Some(i) = TBE_CODES.iter().position(|c| *c == code) {
                by[i] += u.area_ha;
            }
        }
        tbe_rows(&by, area)
    });
    let units: Vec<Value> = rs
        .iter()
        .map(|u| {
            let mut m = Map::new();
            m.insert("id".into(), json!(u.id));
            if let Some(s) = &u.subbasin {
                m.insert("subbasin".into(), json!(s));
            }
            m.insert("area_ha".into(), json!(round(u.area_ha, 4)));
            for (k, v) in [("r", u.r), ("k", u.k), ("ls", u.ls), ("c", u.c), ("p", u.p)] {
                m.insert(k.into(), json!(v));
            }
            m.insert("a_t_ha_yr".into(), json!(round(u.a, 4)));
            m.insert(
                "erosion_class".into(),
                json!(EROSION_CLASS_NAMES[erosion_class(u.a) - 1]),
            );
            if let Some(s) = u.solum_cm {
                m.insert("solum_cm".into(), json!(s));
                m.insert(
                    "solum_class".into(),
                    json!(SOLUM_NAMES[super::usle::solum_row(s)]),
                );
                m.insert("tbe".into(), json!(tbe(s, u.a)));
            }
            m.insert("erosion_t_yr".into(), json!(round(u.erosion_t(), 3)));
            Value::Object(m)
        })
        .collect();
    let sediment = cfg.sdr.map(|method| sediment(cfg, rs, method));
    let k_high = rs.iter().filter(|u| u.k > K_MAX).count();
    json!({
        "tool": "geokit hydro usle",
        "version": env!("CARGO_PKG_VERSION"),
        "input": cfg.input.display().to_string(),
        "crs": crs_label,
        "r": r_info,
        "summary": {
            "units": rs.len(),
            "area_ha": round(area, 4),
            "erosion_t_yr": round(erosion, 3),
            "mean_a_t_ha_yr": if area > 0.0 { round(erosion / area, 4) } else { 0.0 },
            "max_a_t_ha_yr": round(rs.iter().map(|u| u.a).fold(0.0, f64::max), 4),
        },
        "erosion_classes": classes,
        "tbe": tbe_summary,
        "sediment": sediment,
        "provenance": {
            "method_source": METHOD_SOURCE,
            "catalog": CATALOG_ID,
            "notes": notes(cfg, k_high),
        },
        "units": units,
    })
}

/// Area (ha) and share per erosion class I..V.
pub(crate) fn class_rows(by_class: &[f64; 5], area: f64) -> Vec<Value> {
    by_class
        .iter()
        .zip(EROSION_CLASS_NAMES)
        .map(|(ha, name)| json!({ "class": name, "area_ha": round(*ha, 4), "area_pct": pct(*ha, area) }))
        .collect()
}

/// Area (ha) and share per TBE code, in the order of `TBE_CODES`.
pub(crate) fn tbe_rows(by_tbe: &[f64; 5], area: f64) -> Vec<Value> {
    by_tbe
        .iter()
        .zip(TBE_CODES)
        .map(|(ha, code)| json!({ "tbe": code, "area_ha": round(*ha, 4), "area_pct": pct(*ha, area) }))
        .collect()
}

fn sediment(cfg: &UsleRun, rs: &[UnitResult], method: SdrMethod) -> Value {
    let mut groups: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for u in rs {
        let key = u.subbasin.clone().unwrap_or_else(|| "(all units)".into());
        let g = groups.entry(key).or_default();
        g.0 += u.area_ha;
        g.1 += u.erosion_t();
    }
    sediment_table(&groups, method, cfg.bulk_density)
}

/// Sediment yield per group of (area ha, erosion t/yr), SDR on the group's area.
pub(crate) fn sediment_table(
    groups: &BTreeMap<String, (f64, f64)>,
    method: SdrMethod,
    bulk_density: f64,
) -> Value {
    let rows: Vec<Value> = groups
        .iter()
        .map(|(name, (ha, e))| {
            let km2 = ha / 100.0;
            let ratio = sdr(method, km2);
            let sy = e * ratio;
            let sy_ha = if *ha > 0.0 { sy / ha } else { 0.0 };
            json!({
                "subbasin": name,
                "area_km2": round(km2, 4),
                "erosion_t_yr": round(*e, 3),
                "sdr": round(ratio, 4),
                "sediment_yield_t_yr": round(sy, 3),
                "sediment_yield_t_ha_yr": round(sy_ha, 4),
                "soil_loss_mm_yr": round(thickness_mm(sy_ha, bulk_density), 4),
            })
        })
        .collect();
    json!({
        "method": method.label(),
        "source": method.source(),
        "bulk_density_g_cm3": bulk_density,
        "subbasins": rows,
    })
}

pub(crate) const CLASS_NOTE: &str = "Erosion classes I <15, II 15-60, III 60-180, IV 180-480, V >480 t/ha/yr; a value on a boundary goes to the higher class (owner decision 2026-12-04).";
pub(crate) const TBE_NOTE: &str = "TBE per P.32/2009 Tabel 17 (solum x erosion class). Solum >90 Dalam, 60-90 Sedang, 30-60 Dangkal, <30 Sangat dangkal cm; 90 and 60 count as Sedang, 30 as Dangkal (owner decision 2026-12-04).";

fn notes(cfg: &UsleRun, k_high: usize) -> Vec<String> {
    let mut n = vec![
        "A = R x K x LS x C x P (t/ha/yr) per unit; R, K, LS, C and P are taken as given: GeoKit does not check them against field data.".to_string(),
        CLASS_NOTE.to_string(),
        "LS read from 1:25,000 or 1:50,000 maps is USLE's largest source of error; field measurement is preferred (P.32/2009 p. 47).".to_string(),
    ];
    if cfg.solum_field.is_some() {
        n.push(TBE_NOTE.into());
    } else {
        n.push("TBE not computed: pass --solum-field (soil depth in cm) to classify it.".into());
    }
    if let RSource::Csv { method, .. } = &cfg.r {
        n.push(r_csv_note(*method));
    }
    if k_high > 0 {
        n.push(format!(
            "{k_high} unit(s) have K above {K_MAX}, the upper end given by P.32/2009 (t.ha.h/(ha.MJ.mm)): check the K unit."
        ));
    }
    n.push(sdr_note(cfg.sdr, cfg.bulk_density, "the summed unit area"));
    n
}

pub(crate) fn r_csv_note(method: RMethod) -> String {
    format!(
        "R from long-term monthly means by {} (P.32/2009 p. 38-39): use at least 10 years of record (20 preferred), not daily data.{}",
        method.label(),
        if method == RMethod::Bols {
            " Bols was derived for Java and Madura; Rm = 6.119 Rain^1.21 Days^0.47 MaxP^0.53 as printed in P.32/2009 p. 38."
        } else {
            ""
        }
    )
}

pub(crate) fn sdr_note(sdr: Option<SdrMethod>, bulk_density: f64, area_basis: &str) -> String {
    match sdr {
        Some(m) => format!(
            "Sediment yield = erosion x SDR per sub-catchment, SDR by {} on {area_basis}; bulk density {bulk_density} g/cm3 for mm/yr. SDR formulas can differ by about 2x on large catchments.",
            m.source(),
        ),
        None => "Sediment yield not computed: choose --sdr vanoni|boyce|usda (no default, owner decision 2026-12-04).".into(),
    }
}

fn summary_text(p: &Value) -> String {
    let s = &p["summary"];
    let over = match s["units"].as_u64() {
        Some(n) => format!("{n} unit(s)"),
        None => format!("{} cell(s)", s["cells"]),
    };
    let mut t = format!(
        "USLE over {over}, {} ha\n  Erosion {} t/yr | mean A {} t/ha/yr | max A {} t/ha/yr\n",
        s["area_ha"], s["erosion_t_yr"], s["mean_a_t_ha_yr"], s["max_a_t_ha_yr"]
    );
    if let Some(rows) = p["tbe"].as_array() {
        t.push_str("  TBE (ha):");
        for r in rows {
            t.push_str(&format!(
                " {} {}",
                r["tbe"].as_str().unwrap_or(""),
                r["area_ha"]
            ));
        }
        t.push('\n');
    }
    for r in p["erosion_index"]["catchments"]
        .as_array()
        .into_iter()
        .flatten()
    {
        t.push_str(&format!(
            "  Erosion index {}: IE {} -> {} (score {})\n",
            r["catchment"].as_str().unwrap_or(""),
            r["ie"],
            r["class"].as_str().unwrap_or(""),
            r["score"]
        ));
    }
    if let Some(rows) = p["sediment"]["subbasins"].as_array() {
        for r in rows {
            t.push_str(&format!(
                "  Sediment {}: SDR {} -> {} t/yr ({} mm/yr)\n",
                r["subbasin"].as_str().unwrap_or(""),
                r["sdr"],
                r["sediment_yield_t_yr"],
                r["soil_loss_mm_yr"]
            ));
        }
    }
    t
}

const UNIT_COLS: [&str; 15] = [
    "id",
    "subbasin",
    "area_ha",
    "r",
    "k",
    "ls",
    "c",
    "p",
    "a_t_ha_yr",
    "erosion_class",
    "solum_cm",
    "solum_class",
    "tbe",
    "erosion_t_yr",
    "",
];

fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Columns present in the units (subbasin / solum only when given).
fn unit_cols(p: &Value) -> Vec<&'static str> {
    let first = &p["units"][0];
    UNIT_COLS
        .iter()
        .copied()
        .filter(|c| !c.is_empty() && !first[*c].is_null())
        .collect()
}

pub fn render_csv(p: &Value) -> String {
    if p["units"].as_array().is_none_or(|u| u.is_empty()) {
        return render_class_csv(p);
    }
    let cols = unit_cols(p);
    let mut out = cols
        .iter()
        .map(|c| c.to_uppercase())
        .collect::<Vec<_>>()
        .join(",");
    out.push('\n');
    for u in p["units"].as_array().into_iter().flatten() {
        let cells: Vec<String> = cols.iter().map(|c| csv_cell(&cell(&u[*c]))).collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

/// Raster mode: area per erosion class and per TBE code.
fn render_class_csv(p: &Value) -> String {
    let mut out = String::from("GROUP,CLASS,AREA_HA,AREA_PCT\n");
    for (group, key, rows) in [
        ("erosion_class", "class", &p["erosion_classes"]),
        ("tbe", "tbe", &p["tbe"]),
        ("erosion_index", "class", &p["erosion_index"]["classes"]),
    ] {
        for r in rows.as_array().into_iter().flatten() {
            out.push_str(&format!(
                "{group},{},{},{}\n",
                csv_cell(&cell(&r[key])),
                cell(&r["area_ha"]),
                cell(&r["area_pct"])
            ));
        }
    }
    out
}

fn md_table(out: &mut String, header: &[&str], rows: Vec<Vec<String>>) {
    out.push_str(&format!(
        "| {} |\n|{}\n",
        header.join(" | "),
        "---|".repeat(header.len())
    ));
    for r in rows {
        let cells: Vec<String> = r.iter().map(|c| c.replace('|', "\\|")).collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
}

fn render_erosion_index(out: &mut String, ie: &Value) {
    let Some(classes) = ie["classes"].as_array() else {
        return;
    };
    out.push_str(&format!(
        "\n## Erosion index ({}; T = {})\n\n",
        ie["source"].as_str().unwrap_or(""),
        cell(&ie["t"])
    ));
    md_table(
        out,
        &["Class", "Area (ha)", "Area (%)"],
        classes
            .iter()
            .map(|r| vec![cell(&r["class"]), cell(&r["area_ha"]), cell(&r["area_pct"])])
            .collect(),
    );
    out.push('\n');
    md_table(
        out,
        &[
            "Catchment",
            "Erosion (t/yr)",
            "Tolerated (t/yr)",
            "IE",
            "Class",
            "Score",
        ],
        ie["catchments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                [
                    "catchment",
                    "erosion_t_yr",
                    "tolerated_t_yr",
                    "ie",
                    "class",
                    "score",
                ]
                .iter()
                .map(|k| cell(&r[*k]))
                .collect()
            })
            .collect(),
    );
}

pub fn render_markdown(p: &Value) -> String {
    let s = &p["summary"];
    let mut out = format!(
        "# Soil loss — USLE (Permenhut P.32/2009)\n\nInput: `{}`  \nGeoKit {}  \nArea basis: {}\n\n## Summary\n\n",
        p["input"].as_str().unwrap_or(""),
        p["version"].as_str().unwrap_or(""),
        p["crs"].as_str().unwrap_or("")
    );
    md_table(
        &mut out,
        &["Item", "Value"],
        s.as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| vec![k.clone(), cell(v)])
            .collect(),
    );
    out.push_str(&format!("\nR: {}\n\n## Erosion classes\n\n", cell(&p["r"])));
    md_table(
        &mut out,
        &["Class", "Area (ha)", "Area (%)"],
        p["erosion_classes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| vec![cell(&r["class"]), cell(&r["area_ha"]), cell(&r["area_pct"])])
            .collect(),
    );
    if let Some(rows) = p["tbe"].as_array() {
        out.push_str("\n## Erosion hazard (TBE)\n\n");
        md_table(
            &mut out,
            &["TBE", "Area (ha)", "Area (%)"],
            rows.iter()
                .map(|r| vec![cell(&r["tbe"]), cell(&r["area_ha"]), cell(&r["area_pct"])])
                .collect(),
        );
    }
    render_erosion_index(&mut out, &p["erosion_index"]);
    super::usle_ls_dem::render_markdown(&mut out, p);
    if let Some(rows) = p["sediment"]["subbasins"].as_array() {
        out.push_str(&format!(
            "\n## Sediment yield ({})\n\n",
            p["sediment"]["source"].as_str().unwrap_or("")
        ));
        md_table(
            &mut out,
            &[
                "Sub-catchment",
                "Area (km2)",
                "Erosion (t/yr)",
                "SDR",
                "SY (t/yr)",
                "SY (t/ha/yr)",
                "Soil loss (mm/yr)",
            ],
            rows.iter()
                .map(|r| {
                    [
                        "subbasin",
                        "area_km2",
                        "erosion_t_yr",
                        "sdr",
                        "sediment_yield_t_yr",
                        "sediment_yield_t_ha_yr",
                        "soil_loss_mm_yr",
                    ]
                    .iter()
                    .map(|k| cell(&r[*k]))
                    .collect()
                })
                .collect(),
        );
    }
    if p["units"].as_array().is_some_and(|u| !u.is_empty()) {
        out.push_str("\n## Units\n\n");
        let cols = unit_cols(p);
        let header: Vec<String> = cols.iter().map(|c| c.to_uppercase()).collect();
        md_table(
            &mut out,
            &header.iter().map(String::as_str).collect::<Vec<_>>(),
            p["units"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|u| cols.iter().map(|c| cell(&u[*c])).collect())
                .collect(),
        );
    }
    if let Some(raster) = p["raster"].as_object() {
        out.push_str("\n## Raster\n\n");
        md_table(
            &mut out,
            &["Item", "Value"],
            raster
                .iter()
                .map(|(k, v)| vec![k.clone(), cell(v)])
                .collect(),
        );
    }
    out.push_str(&format!(
        "\n## Provenance\n\n- Method: {}\n- Catalog: {}\n",
        p["provenance"]["method_source"].as_str().unwrap_or(""),
        p["provenance"]["catalog"].as_str().unwrap_or("")
    ));
    for n in p["provenance"]["notes"].as_array().into_iter().flatten() {
        out.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
    }
    out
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
            .map(|e| out.join(format!("usle.{e}")))
            .collect(),
    }
}

fn write_outputs(out: &Path, inputs: &[&Path], p: &Value, overwrite: bool) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    for f in &files {
        crate::gis::check_safe_output_path(f, inputs, overwrite)?;
    }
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
        fs::write(f, text)?;
    }
    Ok(files)
}
