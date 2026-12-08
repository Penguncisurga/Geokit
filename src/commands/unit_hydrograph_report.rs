//! Reports of `hydro unit-hydrograph`: CSV (ordinates), Markdown and console text.

use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn fmt(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map_or("-".into(), |x| format!("{:.*}", digits, x + 0.0))
}

fn arr(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

pub(super) fn render_csv(p: &Value) -> String {
    let uh: Vec<&Value> = arr(&p["unit_hydrograph"]).collect();
    let flood: Vec<&Value> = arr(&p["flood_hydrograph"]["q"]).collect();
    let mut s = String::from("T_H,U_M3S_PER_MM");
    if !flood.is_empty() {
        s.push_str(",Q_M3S");
    }
    s.push('\n');
    for k in 0..uh.len().max(flood.len()) {
        let row = uh.get(k).or(flood.get(k)).copied();
        let t = row.map_or(String::new(), |r| r[0].to_string());
        let u = uh.get(k).map_or("0".into(), |r| r[1].to_string());
        s.push_str(&format!("{t},{u}"));
        if let Some(q) = flood.get(k) {
            s.push_str(&format!(",{}", q[1]));
        }
        s.push('\n');
    }
    s
}

pub(super) fn render_markdown(p: &Value) -> String {
    let mut md = String::from(
        "# Synthetic Unit Hydrograph, SNI 2415:2016 (`geokit hydro unit-hydrograph`)\n\n",
    );
    let v = &p["volume"];
    md.push_str(&format!(
        "- Method: {}; A = {} km2; dt = {} h\n- Source: {}\n- Raw peak: {} m3/s per mm; peak of the ordinates: {} m3/s per mm\n- Volume: target {} m3, raw error {}%, final error {}% (tolerance {}%, normalized: {})\n\n",
        p["method"].as_str().unwrap_or(""),
        p["area_km2"],
        p["dt_h"],
        p["method_source"].as_str().unwrap_or(""),
        fmt(&p["qp_raw_m3s_per_mm"], 4),
        fmt(&p["peak_m3s_per_mm"], 4),
        fmt(&v["target_m3"], 0),
        fmt(&(v["raw_error"].as_f64().map(|e| 100.0 * e).into()), 3),
        fmt(&(v["error"].as_f64().map(|e| 100.0 * e).into()), 3),
        fmt(&(v["tolerance"].as_f64().map(|e| 100.0 * e).into()), 1),
        v["normalized"]
    ));
    for w in arr(&p["warnings"]) {
        md.push_str(&format!("> **WARNING:** {}\n\n", w.as_str().unwrap_or("")));
    }
    md.push_str("## Parameters\n\n| Name | Value |\n|---|---|\n");
    for (k, val) in p["parameters"].as_object().into_iter().flatten() {
        md.push_str(&format!("| {k} | {} |\n", fmt(val, 6)));
    }
    let f = &p["flood_hydrograph"];
    if f.is_object() {
        md.push_str(&format!(
            "\n## Flood hydrograph\n\nEffective rain {} mm, baseflow {} m3/s, peak {} m3/s at t = {} h.\n",
            fmt(&f["rain_mm"], 2),
            f["baseflow_m3s"],
            fmt(&f["peak_m3s"], 3),
            f["peak_t_h"]
        ));
    }
    md.push_str("\nOrdinates are in the CSV/JSON report.\n\n## Notes\n\n");
    for n in arr(&p["notes"]) {
        md.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
    }
    md
}

pub(super) fn write_outputs(out: &Path, inputs: &[&Path], p: &Value) -> Result<Vec<PathBuf>> {
    let files = super::output_files(out);
    let overwrite = crate::engine::overwrite_enabled();
    for f in &files {
        crate::gis::check_safe_output_path(f, inputs, overwrite)?;
    }
    for f in &files {
        let ext = f
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        let text = match ext.as_deref() {
            Some("csv") => render_csv(p),
            Some("md") => render_markdown(p),
            _ => serde_json::to_string_pretty(p)?,
        };
        super::write_file(f, &text)?;
    }
    Ok(files)
}

pub(super) fn print(p: &Value) {
    for w in arr(&p["warnings"]) {
        println!("WARNING: {}", w.as_str().unwrap_or(""));
    }
    let v = &p["volume"];
    println!(
        "{}: raw peak {} m3/s per mm, volume error {}% (tolerance {}%)",
        p["method"].as_str().unwrap_or(""),
        fmt(&p["qp_raw_m3s_per_mm"], 4),
        fmt(&(v["error"].as_f64().map(|e| 100.0 * e).into()), 3),
        fmt(&(v["tolerance"].as_f64().map(|e| 100.0 * e).into()), 1)
    );
    for (k, val) in p["parameters"].as_object().into_iter().flatten() {
        println!("  {k:<12} {}", fmt(val, 6));
    }
    let f = &p["flood_hydrograph"];
    if f.is_object() {
        println!(
            "Flood hydrograph: peak {} m3/s at t = {} h",
            fmt(&f["peak_m3s"], 3),
            f["peak_t_h"]
        );
    }
}
