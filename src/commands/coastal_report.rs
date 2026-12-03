//! Runs the transects of `geokit coastal shoreline` and writes its SHP / GeoJSON / CSV / MD outputs.

use anyhow::Result;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::coastal::ShorelineSet;
use super::dsas_stats::{classify, transect_stats, ChangeClass, Observation, TransectStats};
use super::shoreline_geom::{
    crossings, generate_transects, pick, CastSide, IntersectRule, Transect,
};
use crate::gis::shp_projected::{write_polyline_shapefile, MetricCrs, Pt};

pub const DSAS_SOURCES: &str = "Himmelstoss, E.A. et al. (2018, 2021, 2024). Digital Shoreline Analysis System (DSAS) v5.0 / v5.1 / v6.0 user guide. USGS Open-File Reports 2018-1179, 2021-1091, 2024-1007";
pub const CATALOG_ID: &str =
    "usgs-dsas (GeoKit parameter catalog pesisir/dsas_usgs.toml, extracted 2026-12-02)";

pub struct ShorelineRun {
    pub baseline: PathBuf,
    pub base_parts: Vec<Vec<Pt>>,
    pub crs: MetricCrs,
    pub sets: Vec<ShorelineSet>,
    pub spacing_m: f64,
    pub length_m: f64,
    pub side: CastSide,
    pub rule: IntersectRule,
    pub confidence: f64,
    pub default_unc_m: f64,
    pub out: PathBuf,
    pub json: bool,
    pub overwrite: bool,
}

struct TransectResult {
    transect: Transect,
    stats: TransectStats,
    class: Option<(ChangeClass, f64)>,
}

const OUT_FILES: [&str; 5] = [
    "transects_stats.shp",
    "transects_stats.geojson",
    "intersections.geojson",
    "shoreline_summary.csv",
    "shoreline_summary.md",
];

pub fn run(cfg: &ShorelineRun) -> Result<()> {
    // Check every output before creating anything (Safe Mode, workspace root).
    let mut inputs: Vec<&Path> = vec![cfg.baseline.as_path()];
    inputs.extend(cfg.sets.iter().map(|s| s.source.as_path()));
    crate::gis::validate_within_workspace_root(&cfg.out)?;
    let paths: Vec<PathBuf> = OUT_FILES.iter().map(|f| cfg.out.join(f)).collect();
    for p in &paths {
        crate::gis::check_safe_output_path(p, &inputs, cfg.overwrite)?;
    }

    let transects = generate_transects(&cfg.base_parts, cfg.spacing_m, cfg.length_m, cfg.side);
    if transects.is_empty() {
        anyhow::bail!("No transects could be cast from the baseline.");
    }
    let mut results = Vec::with_capacity(transects.len());
    let mut points = Vec::new();
    for t in transects {
        let mut obs = Vec::new();
        for s in &cfg.sets {
            if let Some((dist_m, pt)) = pick(&crossings(&t, &s.parts), cfg.rule) {
                obs.push(Observation {
                    year: s.year,
                    dist_m,
                    unc_m: s.unc_m,
                });
                points.push(point_feature(&t, s, dist_m, pt));
            }
        }
        let stats = transect_stats(&obs, cfg.confidence);
        let class = classify(&stats);
        results.push(TransectResult {
            transect: t,
            stats,
            class,
        });
    }

    let summary = summary(cfg, &results);
    fs::create_dir_all(&cfg.out)?;
    let rows: Vec<Map<String, Value>> = results.iter().map(attributes).collect();
    let lines: Vec<Vec<Pt>> = results
        .iter()
        .map(|r| {
            let (a, b) = r.transect.endpoints();
            vec![a, b]
        })
        .collect();
    write_polyline_shapefile(&paths[0], &lines, &rows, cfg.crs.prj_wkt.as_deref())?;
    let line_feats: Vec<Value> = lines
        .iter()
        .zip(&rows)
        .map(|(l, p)| json!({"type": "Feature", "properties": p, "geometry": {"type": "LineString", "coordinates": l}}))
        .collect();
    fs::write(
        &paths[1],
        serde_json::to_string(&collection(&cfg.crs, line_feats))?,
    )?;
    fs::write(
        &paths[2],
        serde_json::to_string(&collection(&cfg.crs, points))?,
    )?;
    fs::write(&paths[3], render_csv(&summary))?;
    fs::write(&paths[4], render_markdown(&summary))?;

    let mut report = summary;
    report["outputs"] = json!(paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>());
    if cfg.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let s = &report["summary"];
        println!(
            "Shoreline change: {} transects, {} with rates | Abrasi {} ({}%) | Stabil {} | Akresi {}",
            s["transects"], s["classified"], s["abrasi"], s["abrasi_pct"], s["stabil"], s["akresi"]
        );
        for p in &paths {
            println!("OK -> {}", p.display());
        }
    }
    Ok(())
}

fn r6(v: Option<f64>) -> Value {
    v.map_or(Value::Null, |x| json!((x * 1e6).round() / 1e6))
}

fn attributes(r: &TransectResult) -> Map<String, Value> {
    let s = &r.stats;
    let v = json!({
        "TR_ID": r.transect.id,
        "BASE_PART": r.transect.part + 1,
        "CHAIN_M": r6(Some(r.transect.chainage_m)),
        "N_SHORE": s.n_shore,
        "SCE_M": r6(s.sce_m), "NSM_M": r6(s.nsm_m),
        "EPR_MYR": r6(s.epr_myr), "EPR_UNC": r6(s.epr_unc), "ECI_MYR": r6(s.eci_myr),
        "LRR_MYR": r6(s.lrr_myr), "LSE_M": r6(s.lse_m), "LCI_MYR": r6(s.lci_myr), "LR2": r6(s.lr2),
        "WLR_MYR": r6(s.wlr_myr), "WSE": r6(s.wse), "WCI_MYR": r6(s.wci_myr), "WR2": r6(s.wr2),
        "KELAS": r.class.map(|c| c.0.label()),
    });
    v.as_object().cloned().unwrap_or_default()
}

fn point_feature(t: &Transect, s: &ShorelineSet, dist: f64, pt: Pt) -> Value {
    json!({
        "type": "Feature",
        "properties": {
            "TR_ID": t.id, "DATE": s.date, "YEAR": r6(Some(s.year)), "DIST_M": r6(Some(dist)),
            "UNC_M": s.unc_m, "SOURCE": s.source.display().to_string(),
        },
        "geometry": {"type": "Point", "coordinates": pt},
    })
}

fn collection(crs: &MetricCrs, features: Vec<Value>) -> Value {
    let mut fc = json!({"type": "FeatureCollection", "features": features});
    if let Some(epsg) = crs.epsg {
        fc["crs"] = json!({"type": "name", "properties": {"name": format!("urn:ogc:def:crs:EPSG::{epsg}")}});
    }
    fc
}

fn summary(cfg: &ShorelineRun, results: &[TransectResult]) -> Value {
    let rated: Vec<(ChangeClass, f64)> = results.iter().filter_map(|r| r.class).collect();
    let count = |c: ChangeClass| rated.iter().filter(|r| r.0 == c).count();
    let rates =
        |c: ChangeClass| -> Vec<f64> { rated.iter().filter(|r| r.0 == c).map(|r| r.1).collect() };
    let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let (abr, acc) = (rates(ChangeClass::Abrasi), rates(ChangeClass::Akresi));
    let pct = |n: usize| {
        if rated.is_empty() {
            0.0
        } else {
            (n as f64 * 10000.0 / rated.len() as f64).round() / 100.0
        }
    };
    let mut shorelines: Vec<Value> = cfg
        .sets
        .iter()
        .map(|s| json!({"source": s.source.display().to_string(), "date": s.date, "year": r6(Some(s.year)), "unc_m": s.unc_m, "unc_given": s.unc_given}))
        .collect();
    shorelines.sort_by(|a, b| {
        a["year"]
            .as_f64()
            .partial_cmp(&b["year"].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let defaulted: Vec<String> = cfg
        .sets
        .iter()
        .filter(|s| !s.unc_given)
        .map(|s| format!("{} ({})", s.source.display(), s.date))
        .collect();
    let mut notes = vec![
        "Sign convention: positive = accretion (shoreline moved away from the baseline toward the sea), negative = abrasion. The baseline is taken as onshore with transects cast toward the sea; with an offshore baseline the signs are reversed.".to_string(),
        format!("Transects every {} m from the first vertex of each baseline part, {} m long, cast to the {} side; crossings: {}.", cfg.spacing_m, cfg.length_m, side_name(cfg.side), rule_name(cfg.rule)),
        format!("Class: Abrasi/Akresi when |LRR| > LCI ({}% Student-t, n-2 df) with 3+ shorelines, or |EPR| > EPRunc with 2; otherwise Stabil. Transects crossed by fewer than 2 shorelines have no class.", cfg.confidence),
        format!("ECI = EPRunc * z ({}% two-tailed normal).", cfg.confidence),
    ];
    if !defaulted.is_empty() {
        notes.push(format!(
            "Uncertainty not given, {} m used for: {}.",
            cfg.default_unc_m,
            defaulted.join(", ")
        ));
    }
    json!({
        "tool": "geokit coastal shoreline",
        "version": env!("CARGO_PKG_VERSION"),
        "baseline": cfg.baseline.display().to_string(),
        "crs": cfg.crs.label,
        "shorelines": shorelines,
        "summary": {
            "transects": results.len(),
            "classified": rated.len(),
            "abrasi": count(ChangeClass::Abrasi), "abrasi_pct": pct(count(ChangeClass::Abrasi)),
            "stabil": count(ChangeClass::Stabil), "stabil_pct": pct(count(ChangeClass::Stabil)),
            "akresi": count(ChangeClass::Akresi), "akresi_pct": pct(count(ChangeClass::Akresi)),
            "mean_abrasion_myr": r6(mean(&abr)),
            "max_abrasion_myr": r6(abr.iter().copied().reduce(f64::min)),
            "mean_accretion_myr": r6(mean(&acc)),
            "max_accretion_myr": r6(acc.iter().copied().reduce(f64::max)),
        },
        "provenance": { "method_source": DSAS_SOURCES, "catalog": CATALOG_ID, "notes": notes },
    })
}

fn side_name(s: CastSide) -> &'static str {
    match s {
        CastSide::Right => "right",
        CastSide::Left => "left",
        CastSide::Both => "both (positive right, negative left)",
    }
}

fn rule_name(r: IntersectRule) -> &'static str {
    match r {
        IntersectRule::Closest => "closest to the baseline",
        IntersectRule::Farthest => "farthest from the baseline",
    }
}

fn val(v: &Value) -> String {
    match v {
        Value::Null => "n/a".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn render_csv(r: &Value) -> String {
    let mut out = String::from("ITEM,VALUE\n");
    for (k, v) in r["summary"].as_object().into_iter().flatten() {
        out.push_str(&format!("{k},{}\n", val(v)));
    }
    out
}

fn render_markdown(r: &Value) -> String {
    let mut out = format!(
        "# Shoreline change (USGS DSAS method)\n\nBaseline: `{}`  \nCRS: {}  \nGeoKit {}\n\n## Shorelines\n\n| Date | Decimal year | Uncertainty (m) | Source |\n|---|---|---|---|\n",
        val(&r["baseline"]),
        val(&r["crs"]),
        val(&r["version"])
    );
    for s in r["shorelines"].as_array().into_iter().flatten() {
        let unc = if s["unc_given"] == true {
            val(&s["unc_m"])
        } else {
            format!("{} (default)", val(&s["unc_m"]))
        };
        out.push_str(&format!(
            "| {} | {} | {} | `{}` |\n",
            val(&s["date"]),
            val(&s["year"]),
            unc,
            val(&s["source"]).replace('|', "\\|")
        ));
    }
    out.push_str("\n## Summary\n\n| Item | Value |\n|---|---|\n");
    for (k, v) in r["summary"].as_object().into_iter().flatten() {
        out.push_str(&format!("| {k} | {} |\n", val(v)));
    }
    let p = &r["provenance"];
    out.push_str(&format!(
        "\n## Provenance\n\n- Method: {}\n- Catalog: {}\n",
        val(&p["method_source"]),
        val(&p["catalog"])
    ));
    for n in p["notes"].as_array().into_iter().flatten() {
        out.push_str(&format!("- {}\n", val(n)));
    }
    out
}
