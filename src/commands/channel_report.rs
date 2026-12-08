//! Reports of `hydro channel`: CSV (flow, or the rating curve), Markdown and console text.

use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

const COLS: [(&str, &str); 10] = [
    ("H_M", "h_m"),
    ("AREA_M2", "area_m2"),
    ("PERIMETER_M", "perimeter_m"),
    ("TOP_WIDTH_M", "top_width_m"),
    ("R_M", "radius_m"),
    ("N_EQ", "n_equivalent"),
    ("V_MS", "v_ms"),
    ("Q_M3S", "q_m3s"),
    ("FROUDE", "froude"),
    ("FROUDE_CLASS", "froude_class"),
];

fn fmt(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map_or("-".into(), |x| format!("{:.*}", digits, x + 0.0))
}

fn arr(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn cell(v: &Value) -> String {
    v.as_str().map_or(v.to_string(), str::to_string)
}

pub(super) fn render_csv(p: &Value) -> String {
    let curve: Vec<&Value> = arr(&p["rating_curve"]).collect();
    let rows = if curve.is_empty() {
        vec![&p["flow"]]
    } else {
        curve
    };
    let mut s: String = COLS.iter().map(|c| c.0).collect::<Vec<_>>().join(",");
    s.push_str(",NON_MONOTONIC\n");
    for r in rows {
        let line: Vec<String> = COLS.iter().map(|c| cell(&r[c.1])).collect();
        s.push_str(&line.join(","));
        s.push_str(&format!(
            ",{}\n",
            r["non_monotonic"].as_bool().unwrap_or(false)
        ));
    }
    s
}

pub(super) fn render_markdown(p: &Value) -> String {
    let mut md = String::from("# Open Channel Capacity (`geokit hydro channel`)\n\n");
    let (sec, f) = (&p["section"], &p["flow"]);
    md.push_str(&format!(
        "- Section: {}, b = {} m, m = {}, n bed = {}, n banks = {}, S = {}\n- Source: {}\n\n",
        sec["shape"].as_str().unwrap_or(""),
        fmt(&sec["b_m"], 3),
        sec["m"],
        sec["n_bed"],
        sec["n_bank"],
        sec["slope"],
        p["method_source"].as_str().unwrap_or("")
    ));
    for w in arr(&p["warnings"]) {
        md.push_str(&format!("> **WARNING:** {}\n\n", w.as_str().unwrap_or("")));
    }
    md.push_str("| h (m) | A (m2) | P (m) | R (m) | n eq | V (m/s) | Q (m3/s) | Fr | Class |\n|---|---|---|---|---|---|---|---|---|\n");
    let row = |r: &Value| {
        format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            fmt(&r["h_m"], 3),
            fmt(&r["area_m2"], 4),
            fmt(&r["perimeter_m"], 4),
            fmt(&r["radius_m"], 4),
            fmt(&r["n_equivalent"], 5),
            fmt(&r["v_ms"], 4),
            fmt(&r["q_m3s"], 4),
            fmt(&r["froude"], 4),
            r["froude_class"].as_str().unwrap_or("")
        )
    };
    md.push_str(&row(f));
    let c = &p["checks"];
    if c["freeboard"].is_object() {
        let fb = &c["freeboard"];
        md.push_str(&format!(
            "\nFreeboard ({}, Q = {} m3/s): F = {} m{}\n",
            fb["table"].as_str().unwrap_or(""),
            fmt(&fb["q_m3s"], 3),
            fb["f_m"],
            fb.get("f1_m")
                .map_or(String::new(), |v| format!(", F1 = {v} m"))
        ));
    }
    if c["design"].is_object() {
        md.push_str(&format!(
            "\nDesign discharge {} m3/s: capacity ok = {}, normal depth {} m\n",
            c["design"]["q_m3s"],
            c["design"]["capacity_ok"],
            fmt(&c["design"]["normal_depth_m"], 4)
        ));
    }
    let curve: Vec<&Value> = arr(&p["rating_curve"]).collect();
    if !curve.is_empty() {
        md.push_str("\n## Rating curve\n\n| h (m) | A (m2) | P (m) | R (m) | n eq | V (m/s) | Q (m3/s) | Fr | Class |\n|---|---|---|---|---|---|---|---|---|\n");
        for r in curve {
            md.push_str(&row(r));
        }
    }
    md.push_str("\n## Notes\n\n");
    for n in arr(&p["notes"]) {
        md.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
    }
    md
}

pub(super) fn write_outputs(out: &Path, p: &Value) -> Result<Vec<PathBuf>> {
    let files = super::output_files(out);
    let overwrite = crate::engine::overwrite_enabled();
    for f in &files {
        crate::gis::check_safe_output_path(f, &[], overwrite)?;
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
    let f = &p["flow"];
    println!(
        "h {} m: A {} m2, R {} m, n eq {}, V {} m/s, Q {} m3/s, Fr {} ({})",
        fmt(&f["h_m"], 3),
        fmt(&f["area_m2"], 4),
        fmt(&f["radius_m"], 4),
        fmt(&f["n_equivalent"], 5),
        fmt(&f["v_ms"], 4),
        fmt(&f["q_m3s"], 4),
        fmt(&f["froude"], 4),
        f["froude_class"].as_str().unwrap_or("")
    );
    let c = &p["checks"];
    if c["freeboard"].is_object() {
        println!(
            "Freeboard ({}): F {} m{}",
            c["freeboard"]["table"].as_str().unwrap_or(""),
            c["freeboard"]["f_m"],
            c["freeboard"]
                .get("f1_m")
                .map_or(String::new(), |v| format!(", F1 {v} m"))
        );
    }
    if c["design"].is_object() {
        println!(
            "Design Q {} m3/s: normal depth {} m",
            c["design"]["q_m3s"],
            fmt(&c["design"]["normal_depth_m"], 4)
        );
    }
    let n = arr(&p["rating_curve"]).count();
    if n > 0 {
        println!("Rating curve: {n} depths (see --out or --json)");
    }
}
