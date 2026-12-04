//! Runs `geokit hydro cn`: CN per land unit, area-weighted composite, runoff, wetland sensitivity,
//! and the CSV / Markdown / JSON reports.

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::curve_number::{
    class_key, convert_arc, parse_hsg, parse_lookup_csv, preset_class, runoff_mm, Arc, DualHsg,
    LookupRow, IA_RATIO_TABLES, PRESET_KLHK_TR55, PRESET_NOTE, WETLAND_NOTE,
};

pub const METHOD_SOURCE: &str = "USDA-NRCS National Engineering Handbook Part 630, Ch. 10 Estimation of Direct Runoff from Storm Rainfall (2004), eq. 10-1 to 10-13 and Table 10-1; TR-55 Urban Hydrology for Small Watersheds, 2nd ed. (1986), Table 2-2";
pub const CATALOG_ID: &str =
    "nrcs-scs-cn + klhk_cn_mapping_dan_regulasi (GeoKit parameter catalog, 2026-12-02/04)";
const HSG_LETTERS: [&str; 4] = ["A", "B", "C", "D"];

/// How each unit gets its CN.
pub enum CnSource {
    /// CN (ARC II) read from an attribute.
    Field(String),
    /// Land-cover class + HSG through the preset and/or a lookup table.
    Classes {
        lulc_field: String,
        hsg_field: String,
        preset: bool,
        lookup: Vec<LookupRow>,
        dual: Option<DualHsg>,
    },
}

pub struct CnRun {
    pub input: PathBuf,
    pub rain_mm: f64,
    pub arc: Arc,
    pub ia_ratio: f64,
    pub source: CnSource,
    pub lookup_path: Option<PathBuf>,
    pub area_field: String,
    pub out: Option<PathBuf>,
    pub json: bool,
    pub overwrite: bool,
}

/// One land unit: attributes + area (m2).
pub(crate) struct Unit {
    pub(crate) props: Map<String, Value>,
    pub(crate) area_m2: f64,
}

/// Units of the same class and HSG.
#[derive(Debug, Clone)]
pub(crate) struct Group {
    class: String,
    hsg: Option<usize>,
    area_m2: f64,
    cn_ii: f64,
    source: String,
    /// (draft TR-55 analogue, Krisnayanti et al. 2021) CN for this HSG, for wetland classes.
    alternatives: Option<(f64, f64)>,
}

pub fn load_lookup(path: &Path) -> Result<Vec<LookupRow>> {
    crate::gis::validate_within_workspace_root(path)?;
    if !path.is_file() {
        bail!("Lookup CSV does not exist: {}", path.display());
    }
    let default_source = format!("user lookup {}", path.display());
    parse_lookup_csv(&crate::gis::read_text_no_bom(path)?, &default_source)
}

pub fn run(cfg: &CnRun) -> Result<()> {
    crate::gis::validate_within_workspace_root(&cfg.input)?;
    if !cfg.input.is_file() {
        bail!("Input does not exist: {}", cfg.input.display());
    }
    validate_params(cfg)?;
    let (units, crs_label) = read_units(&cfg.input, &cfg.area_field)?;
    let (groups, excluded_m2) = resolve_groups(&units, &cfg.source)?;
    let payload = build_payload(cfg, &groups, excluded_m2, &crs_label)?;
    emit(cfg, &payload, &report_inputs(cfg, &[]))
}

/// The files a report must not overwrite: the input, the lookup and any `extra` inputs.
pub(crate) fn report_inputs<'a>(cfg: &'a CnRun, extra: &[&'a Path]) -> Vec<&'a Path> {
    std::iter::once(cfg.input.as_path())
        .chain(cfg.lookup_path.as_deref())
        .chain(extra.iter().copied())
        .collect()
}

pub(crate) fn validate_params(cfg: &CnRun) -> Result<()> {
    if !(cfg.rain_mm.is_finite() && cfg.rain_mm >= 0.0) {
        bail!(
            "--rain-mm must be a rainfall depth >= 0 mm (got {}).",
            cfg.rain_mm
        );
    }
    if !(cfg.ia_ratio.is_finite() && (0.0..1.0).contains(&cfg.ia_ratio)) {
        bail!("--ia-ratio must be in [0, 1) (got {}).", cfg.ia_ratio);
    }
    Ok(())
}

/// Checks every report target (Safe Mode, workspace root) without writing anything.
pub(crate) fn check_report_targets(cfg: &CnRun, inputs: &[&Path]) -> Result<()> {
    for f in cfg.out.as_deref().map(output_files).unwrap_or_default() {
        crate::gis::check_safe_output_path(&f, inputs, cfg.overwrite)?;
    }
    Ok(())
}

/// Writes the report files (if `--out`) and prints the JSON or the summary.
pub(crate) fn emit(cfg: &CnRun, payload: &Value, inputs: &[&Path]) -> Result<()> {
    let written = match &cfg.out {
        Some(out) => write_outputs(out, inputs, payload, cfg.overwrite)?,
        None => Vec::new(),
    };
    if cfg.json {
        println!("{}", serde_json::to_string_pretty(payload)?);
    } else {
        print!("{}", summary_text(payload));
        for p in &written {
            println!("OK Report -> {}", p.display());
        }
    }
    Ok(())
}

pub(crate) fn read_units(input: &Path, area_field: &str) -> Result<(Vec<Unit>, String)> {
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "csv" {
        return Ok((
            read_csv_units(input, area_field)?,
            "table (areas from the CSV)".into(),
        ));
    }
    let (feats, crs) = crate::gis::shp_projected::read_polygon_areas(input)?;
    if feats.is_empty() {
        bail!("{} has no polygons.", input.display());
    }
    let units = feats
        .into_iter()
        .map(|f| Unit {
            props: f.props,
            area_m2: f.area_m2,
        })
        .collect();
    Ok((units, crs.label))
}

fn read_csv_units(input: &Path, area_field: &str) -> Result<Vec<Unit>> {
    use super::water_balance_csv::{parse_num, split_row};
    let text = crate::gis::read_text_no_bom(input)?;
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let header = split_row(header_line, delim);
    let Some(area_idx) = header
        .iter()
        .position(|h| h.eq_ignore_ascii_case(area_field))
    else {
        bail!(
            "Area column '{area_field}' (hectares) not found in the CSV header ({}). Pass --area-field.",
            header.join(", ")
        );
    };
    let mut units = Vec::new();
    for (n, line) in lines {
        let cells = split_row(line, delim);
        let ha = parse_num(
            cells.get(area_idx).map(String::as_str).unwrap_or(""),
            delim == ';',
            n + 1,
            area_field,
        )?;
        if ha < 0.0 {
            bail!("CSV line {}: area {ha} ha is negative.", n + 1);
        }
        let props = header
            .iter()
            .zip(cells.iter())
            .map(|(h, c)| (h.clone(), Value::String(c.clone())))
            .collect();
        units.push(Unit {
            props,
            area_m2: ha * 10_000.0,
        });
    }
    if units.is_empty() {
        bail!("The CSV has no rows.");
    }
    Ok(units)
}

pub(crate) fn prop_text(props: &Map<String, Value>, field: &str) -> Option<String> {
    let v = props
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(field))
        .map(|(_, v)| v)?;
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn field_exists(units: &[Unit], field: &str) -> bool {
    units
        .first()
        .is_some_and(|u| u.props.keys().any(|k| k.eq_ignore_ascii_case(field)))
}

/// Resolves every unit to a group; returns the groups and the excluded (cloud) area.
pub(crate) fn resolve_groups(units: &[Unit], source: &CnSource) -> Result<(Vec<Group>, f64)> {
    match source {
        CnSource::Field(field) => Ok((field_groups(units, field)?, 0.0)),
        CnSource::Classes {
            lulc_field,
            hsg_field,
            preset,
            lookup,
            dual,
        } => {
            for f in [lulc_field, hsg_field] {
                if !field_exists(units, f) {
                    bail!("Field '{f}' not found in the input attributes.");
                }
            }
            class_groups(units, lulc_field, hsg_field, *preset, lookup, *dual)
        }
    }
}

fn field_groups(units: &[Unit], field: &str) -> Result<Vec<Group>> {
    if !field_exists(units, field) {
        bail!("Field '{field}' not found in the input attributes.");
    }
    let mut map: BTreeMap<String, Group> = BTreeMap::new();
    for (i, u) in units.iter().enumerate() {
        let raw = prop_text(&u.props, field)
            .ok_or_else(|| anyhow::anyhow!("Unit {} has no value in '{field}'.", i + 1))?;
        let cn: f64 = raw
            .replace(',', ".")
            .parse()
            .map_err(|_| anyhow::anyhow!("Unit {}: '{raw}' in '{field}' is not a CN.", i + 1))?;
        if !(cn > 0.0 && cn <= 100.0) {
            bail!("Unit {}: CN {cn} in '{field}' must be in (0, 100].", i + 1);
        }
        let g = map.entry(format!("{cn}")).or_insert_with(|| Group {
            class: format!("CN {cn}"),
            hsg: None,
            area_m2: 0.0,
            cn_ii: cn,
            source: format!("attribute {field}"),
            alternatives: None,
        });
        g.area_m2 += u.area_m2;
    }
    Ok(map.into_values().collect())
}

/// CN, source, alternatives, or None for an excluded (cloud) unit; Err(message) if unresolved.
#[allow(clippy::type_complexity)]
pub(crate) fn class_cn(
    value: &str,
    hsg: usize,
    preset: bool,
    lookup: &[LookupRow],
) -> std::result::Result<Option<(String, f64, String, Option<(f64, f64)>)>, &'static str> {
    let key = class_key(value);
    let pc = if preset { preset_class(value) } else { None };
    let alternatives = preset_class(value)
        .and_then(|c| c.alternatives)
        .map(|(d, k)| (d[hsg], k[hsg]));
    if let Some(row) = lookup.iter().find(|r| class_key(&r.class) == key) {
        return Ok(Some((
            row.class.clone(),
            row.cn[hsg],
            row.source.clone(),
            alternatives,
        )));
    }
    match pc {
        Some(c) if c.excluded => Ok(None),
        Some(c) => match c.cn {
            Some(cn) => Ok(Some((
                c.name.to_string(),
                cn[hsg],
                c.source.to_string(),
                alternatives,
            ))),
            None => Err("wetland"),
        },
        None => Err("unknown"),
    }
}

fn class_groups(
    units: &[Unit],
    lulc_field: &str,
    hsg_field: &str,
    preset: bool,
    lookup: &[LookupRow],
    dual: Option<DualHsg>,
) -> Result<(Vec<Group>, f64)> {
    let mut map: BTreeMap<(String, usize), Group> = BTreeMap::new();
    let (mut excluded, mut missing) = (0.0, BTreeMap::<(String, &str), f64>::new());
    for (i, u) in units.iter().enumerate() {
        let value = prop_text(&u.props, lulc_field).ok_or_else(|| {
            anyhow::anyhow!("Unit {} has no land-cover class in '{lulc_field}'.", i + 1)
        })?;
        if preset && preset_class(&value).is_some_and(|c| c.excluded) {
            excluded += u.area_m2;
            continue;
        }
        let hsg_raw = prop_text(&u.props, hsg_field).ok_or_else(|| {
            anyhow::anyhow!(
                "Unit {} ({value}) has no soil group in '{hsg_field}'.",
                i + 1
            )
        })?;
        let hsg = parse_hsg(&hsg_raw, dual)?;
        match class_cn(&value, hsg, preset, lookup) {
            Ok(Some((class, cn, source, alternatives))) => {
                let g = map
                    .entry((class_key(&class), hsg))
                    .or_insert_with(|| Group {
                        class,
                        hsg: Some(hsg),
                        area_m2: 0.0,
                        cn_ii: cn,
                        source,
                        alternatives,
                    });
                g.area_m2 += u.area_m2;
            }
            Ok(None) => excluded += u.area_m2,
            Err(kind) => *missing.entry((value, kind)).or_insert(0.0) += u.area_m2,
        }
    }
    if !missing.is_empty() {
        bail!(unresolved_message(&missing, preset));
    }
    if map.is_empty() {
        bail!("No land unit left after excluding clouds.");
    }
    Ok((map.into_values().collect(), excluded))
}

fn unresolved_message(missing: &BTreeMap<(String, &str), f64>, preset: bool) -> String {
    let list = |kind: &str| -> Vec<String> {
        missing
            .iter()
            .filter(|((_, k), _)| *k == kind)
            .map(|((v, _), a)| format!("'{v}' ({:.2} ha)", a / 10_000.0))
            .collect()
    };
    let (wet, unknown) = (list("wetland"), list("unknown"));
    let mut msg = String::new();
    if !wet.is_empty() {
        msg.push_str(&format!(
            "No default CN for wetland class(es) {}: sources disagree too much (TR-55 analogue vs CN 100, Krisnayanti et al. 2021). Give their CN for HSG A-D with --lookup (class,a,b,c,d,source) and cite your source. ",
            wet.join(", ")
        ));
    }
    if !unknown.is_empty() {
        let hint = if preset {
            "they are not KLHK class names of the klhk-tr55 preset"
        } else {
            "no --preset was given"
        };
        msg.push_str(&format!(
            "No CN for class(es) {} ({hint}): add them to a --lookup table.",
            unknown.join(", ")
        ));
    }
    msg.trim_end().to_string()
}

fn round(v: f64, dp: i32) -> f64 {
    let f = 10f64.powi(dp);
    (v * f).round() / f
}

/// Composite CN (ARC II, area-weighted), then converted to the run's ARC, its Q, and the
/// area-weighted Q of the groups (each at its own CN).
fn composite(groups: &[Group], cn_of: &dyn Fn(&Group) -> f64, cfg: &CnRun) -> (f64, f64, f64, f64) {
    let area: f64 = groups.iter().map(|g| g.area_m2).sum();
    let cn_ii = groups.iter().map(|g| cn_of(g) * g.area_m2).sum::<f64>() / area;
    let cn = convert_arc(cn_ii, cfg.arc);
    let q_comp = runoff_mm(cfg.rain_mm, cn, cfg.ia_ratio);
    let q_dist = groups
        .iter()
        .map(|g| runoff_mm(cfg.rain_mm, convert_arc(cn_of(g), cfg.arc), cfg.ia_ratio) * g.area_m2)
        .sum::<f64>()
        / area;
    (cn_ii, cn, q_comp, q_dist)
}

fn arc_label(arc: Arc) -> &'static str {
    match arc {
        Arc::I => "I",
        Arc::II => "II",
        Arc::III => "III",
    }
}

pub(crate) fn build_payload(
    cfg: &CnRun,
    groups: &[Group],
    excluded_m2: f64,
    crs: &str,
) -> Result<Value> {
    let area: f64 = groups.iter().map(|g| g.area_m2).sum();
    if area <= 0.0 {
        bail!("The land units have no area.");
    }
    let (cn_ii, cn, q_comp, q_dist) = composite(groups, &|g| g.cn_ii, cfg);
    let classes: Vec<Value> = groups
        .iter()
        .map(|g| {
            let cn_used = convert_arc(g.cn_ii, cfg.arc);
            json!({
                "class": g.class,
                "hsg": g.hsg.map(|h| HSG_LETTERS[h]),
                "area_ha": round(g.area_m2 / 10_000.0, 4),
                "area_pct": round(100.0 * g.area_m2 / area, 3),
                "cn_ii": g.cn_ii,
                "cn": round(cn_used, 3),
                "q_mm": round(runoff_mm(cfg.rain_mm, cn_used, cfg.ia_ratio), 3),
                "wetland": g.alternatives.is_some(),
                "source": g.source,
            })
        })
        .collect();
    Ok(json!({
        "tool": "geokit hydro cn",
        "version": env!("CARGO_PKG_VERSION"),
        "input": cfg.input.display().to_string(),
        "crs": crs,
        "rain_mm": cfg.rain_mm,
        "arc": arc_label(cfg.arc),
        "ia_ratio": cfg.ia_ratio,
        "summary": {
            "area_ha": round(area / 10_000.0, 4),
            "excluded_area_ha": round(excluded_m2 / 10_000.0, 4),
            "cn_ii_composite": round(cn_ii, 3),
            "cn_composite": round(cn, 3),
            "s_mm": round(super::curve_number::retention_mm(cn), 3),
            "ia_mm": round(cfg.ia_ratio * super::curve_number::retention_mm(cn), 3),
            "q_composite_mm": round(q_comp, 3),
            "q_distributed_mm": round(q_dist, 3),
            "volume_composite_m3": round(q_comp / 1000.0 * area, 1),
            "volume_distributed_m3": round(q_dist / 1000.0 * area, 1),
        },
        "classes": classes,
        "wetland": wetland_report(cfg, groups, area, (cn, q_comp, q_dist)),
        "provenance": {
            "method_source": METHOD_SOURCE,
            "catalog": CATALOG_ID,
            "notes": notes(cfg, excluded_m2),
        },
    }))
}

/// Wetland classes present: their share of the area and how the result moves when their CN comes
/// from the other sources (owner decision 2026-12-04).
fn wetland_report(cfg: &CnRun, groups: &[Group], area: f64, run: (f64, f64, f64)) -> Value {
    let wet: Vec<&Group> = groups.iter().filter(|g| g.alternatives.is_some()).collect();
    if wet.is_empty() {
        return Value::Null;
    }
    let mut by_class: BTreeMap<&str, f64> = BTreeMap::new();
    for g in &wet {
        *by_class.entry(g.class.as_str()).or_insert(0.0) += g.area_m2;
    }
    let classes: Vec<Value> = by_class
        .iter()
        .map(|(c, a)| json!({ "class": c, "area_ha": round(a / 10_000.0, 4), "area_pct": round(100.0 * a / area, 3) }))
        .collect();
    let scenario = |name: &str, source: &str, pick: &dyn Fn((f64, f64)) -> f64| {
        let (_, cn, q, qd) = composite(groups, &|g| g.alternatives.map_or(g.cn_ii, pick), cfg);
        json!({ "name": name, "source": source, "cn_composite": round(cn, 3),
                "q_composite_mm": round(q, 3), "q_distributed_mm": round(qd, 3) })
    };
    let scenarios = vec![
        json!({ "name": "as_run", "source": "CN used in this run", "cn_composite": round(run.0, 3),
                "q_composite_mm": round(run.1, 3), "q_distributed_mm": round(run.2, 3) }),
        scenario("draft_tr55", "GeoKit draft mapping (TR-55 analogues; sawah 63/75/83/87, tambak/rawa 98)", &|a| a.0),
        scenario("krisnayanti_2021", "Krisnayanti et al. (2021) JTSDA 1(1) Table 1 p. 4 (mangrove/swamp 100; sawah & tambak 59/70/78/81)", &|a| a.1),
    ];
    let qs: Vec<f64> = scenarios
        .iter()
        .filter_map(|s| s["q_composite_mm"].as_f64())
        .collect();
    let lo = qs.iter().cloned().fold(f64::INFINITY, f64::min);
    let hi = qs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    json!({
        "classes": classes,
        "area_pct": round(100.0 * wet.iter().map(|g| g.area_m2).sum::<f64>() / area, 3),
        "scenarios": scenarios,
        "q_composite_range_mm": [round(lo, 3), round(hi, 3)],
    })
}

fn notes(cfg: &CnRun, excluded_m2: f64) -> Vec<String> {
    let mut n = vec![
        "Composite: CN_II = sum(CN_i * A_i) / sum(A_i), converted to the chosen ARC with NEH-630 Table 10-1 (linear interpolation), then Q = (P - Ia)^2 / (P - Ia + S). q_distributed is the area-weighted mean of each class's own Q; it differs from q_composite because Q is not linear in CN.".to_string(),
    ];
    if let CnSource::Classes { preset: true, .. } = cfg.source {
        n.push(PRESET_NOTE.to_string());
        n.push(WETLAND_NOTE.to_string());
    }
    if (cfg.ia_ratio - IA_RATIO_TABLES).abs() > 1e-12 {
        n.push(format!(
            "Ia ratio {} differs from 0.2: the TR-55 CN tables were developed with Ia = 0.2S, so CN values should be re-derived for another ratio (NEH-630 Ch.10 p. 10-4).",
            cfg.ia_ratio
        ));
    }
    if excluded_m2 > 0.0 {
        n.push(format!(
            "{:.2} ha of cloud (Awan) excluded from the composite.",
            excluded_m2 / 10_000.0
        ));
    }
    n
}

fn summary_text(p: &Value) -> String {
    let s = &p["summary"];
    let mut t = format!(
        "SCS Curve Number (ARC {}, P = {} mm) over {} ha\n  CN composite {} (ARC II {}), S {} mm, Ia {} mm\n  Q composite {} mm, Q distributed {} mm, volume {} m3\n",
        p["arc"].as_str().unwrap_or("II"), p["rain_mm"], s["area_ha"], s["cn_composite"],
        s["cn_ii_composite"], s["s_mm"], s["ia_mm"], s["q_composite_mm"], s["q_distributed_mm"],
        s["volume_composite_m3"]
    );
    if let Some(r) = p["wetland"]["q_composite_range_mm"].as_array() {
        t.push_str(&format!(
            "  Wetland/paddy/pond classes cover {}% of the area: Q composite ranges {}-{} mm across CN sources (see report)\n",
            p["wetland"]["area_pct"], r[0], r[1]
        ));
    }
    t
}

const CSV_COLS: [&str; 9] = [
    "class", "hsg", "area_ha", "area_pct", "cn_ii", "cn", "q_mm", "wetland", "source",
];

fn cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn render_csv(p: &Value) -> String {
    let mut out = CSV_COLS.join(",") + "\n";
    for row in p["classes"].as_array().into_iter().flatten() {
        let cells: Vec<String> = CSV_COLS.iter().map(|c| csv_cell(&cell(&row[*c]))).collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

pub fn render_markdown(p: &Value) -> String {
    let s = &p["summary"];
    let mut md = format!(
        "# SCS Curve Number runoff\n\n- Input: `{}`\n- CRS: {}\n- Rainfall P: {} mm · ARC {} · Ia ratio {}\n- Area: {} ha (excluded: {} ha)\n- CN composite: **{}** (ARC II {}) · S {} mm · Ia {} mm\n- Q composite: **{} mm** · Q distributed: {} mm · Volume: {} m3\n\n",
        cell(&p["input"]), cell(&p["crs"]), p["rain_mm"], cell(&p["arc"]), p["ia_ratio"],
        s["area_ha"], s["excluded_area_ha"], s["cn_composite"], s["cn_ii_composite"], s["s_mm"],
        s["ia_mm"], s["q_composite_mm"], s["q_distributed_mm"], s["volume_composite_m3"]
    );
    md.push_str("| Class | HSG | Area (ha) | Area (%) | CN II | CN | Q (mm) | Source |\n|---|---|---|---|---|---|---|---|\n");
    for r in p["classes"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            cell(&r["class"]),
            cell(&r["hsg"]),
            r["area_ha"],
            r["area_pct"],
            r["cn_ii"],
            r["cn"],
            r["q_mm"],
            cell(&r["source"]).replace('|', "/")
        ));
    }
    md.push_str(&wetland_markdown(&p["wetland"]));
    md.push_str(&format!(
        "\n## Provenance\n\n- Method: {}\n- Catalog: {}\n",
        cell(&p["provenance"]["method_source"]),
        cell(&p["provenance"]["catalog"])
    ));
    for n in p["provenance"]["notes"].as_array().into_iter().flatten() {
        md.push_str(&format!("- {}\n", cell(n)));
    }
    md
}

fn wetland_markdown(w: &Value) -> String {
    if w.is_null() {
        return String::new();
    }
    let mut md = format!("\n## Wetland, paddy and pond classes ({}% of the area; CN source-sensitive)\n\n| Class | Area (ha) | Area (%) |\n|---|---|---|\n", w["area_pct"]);
    for c in w["classes"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "| {} | {} | {} |\n",
            cell(&c["class"]),
            c["area_ha"],
            c["area_pct"]
        ));
    }
    md.push_str("\nSensitivity to the wetland CN source:\n\n| Scenario | CN composite | Q composite (mm) | Q distributed (mm) | Source |\n|---|---|---|---|---|\n");
    for s in w["scenarios"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            cell(&s["name"]),
            s["cn_composite"],
            s["q_composite_mm"],
            s["q_distributed_mm"],
            cell(&s["source"])
        ));
    }
    md
}

fn output_files(out: &Path) -> Vec<PathBuf> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("csv" | "md" | "json") => vec![out.to_path_buf()],
        _ => ["csv", "md", "json"]
            .iter()
            .map(|e| out.join(format!("curve_number.{e}")))
            .collect(),
    }
}

fn write_outputs(out: &Path, inputs: &[&Path], p: &Value, overwrite: bool) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    // Check every target before creating anything (Safe Mode, workspace root).
    for f in &files {
        crate::gis::check_safe_output_path(f, inputs, overwrite)?;
    }
    for f in &files {
        if let Some(parent) = f.parent().filter(|p| !p.as_os_str().is_empty()) {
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

/// `--preset` values GeoKit knows.
pub fn check_preset(name: &str) -> Result<()> {
    if name.eq_ignore_ascii_case(PRESET_KLHK_TR55) {
        Ok(())
    } else {
        bail!("Unknown --preset '{name}' (available: {PRESET_KLHK_TR55}).")
    }
}
