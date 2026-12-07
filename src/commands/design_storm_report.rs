//! Reports of `hydro design-storm`: CSV (design rainfall and Mononobe intensities), Markdown
//! and console text.

use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn fmt(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map_or("-".into(), |x| format!("{:.*}", digits, x + 0.0))
}

fn pass(v: &Value) -> &'static str {
    match v.as_bool() {
        Some(true) => "yes",
        Some(false) => "no",
        None => "-",
    }
}

fn arr(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

pub(super) fn render_csv(p: &Value) -> String {
    let idf: Vec<&Value> = arr(&p["idf_mononobe"]).collect();
    let durations: Vec<String> = idf
        .first()
        .map(|r| {
            arr(&r["intensities"])
                .map(|i| i["duration_h"].to_string())
                .collect()
        })
        .unwrap_or_default();
    let mut s = String::from("T_YEARS,R24_MM");
    for d in &durations {
        s.push_str(&format!(",I_{d}H_MM_H"));
    }
    s.push('\n');
    for r in idf {
        s.push_str(&format!("{},{}", r["t_years"], r["r24_mm"]));
        for i in arr(&r["intensities"]) {
            s.push_str(&format!(",{}", i["intensity_mm_h"]));
        }
        s.push('\n');
    }
    s
}

fn md_statistics(p: &Value, md: &mut String) {
    md.push_str("| Series | Mean | Sd | Cv | Cs | Ck |\n|---|---|---|---|---|---|\n");
    for (name, key) in [("data (mm)", "data"), ("log10", "log10")] {
        let m = &p["statistics"][key];
        md.push_str(&format!(
            "| {name} | {} | {} | {} | {} | {} |\n",
            fmt(&m["mean"], 4),
            fmt(&m["sd"], 4),
            fmt(&m["cv"], 4),
            fmt(&m["cs"], 4),
            fmt(&m["ck"], 4)
        ));
    }
    let o = &p["outliers"];
    if o["tested"] == true {
        let years = |k: &str| {
            let v: Vec<String> = arr(&o[k]).map(|r| r["year"].to_string()).collect();
            if v.is_empty() {
                "none".into()
            } else {
                v.join(", ")
            }
        };
        md.push_str(&format!(
            "\nOutlier test (Lampiran B.1, report only): K_n = {}, bounds {} - {} mm; low: {}; high: {}\n\n",
            fmt(&o["kn"], 3),
            fmt(&o["low_mm"], 2),
            fmt(&o["high_mm"], 2),
            years("low_outliers"),
            years("high_outliers")
        ));
    } else {
        md.push_str(&format!(
            "\nOutlier test not done: {}\n\n",
            o["reason"].as_str().unwrap_or("")
        ));
    }
}

fn md_distributions(p: &Value, md: &mut String) {
    md.push_str("| Distribution | Chi2 | df | Chi2 crit | Pass | D max | D crit | Pass |");
    let periods: Vec<String> = arr(&p["design_rainfall"])
        .map(|q| q["t_years"].to_string())
        .collect();
    for t in &periods {
        md.push_str(&format!(" R{t} (mm) |"));
    }
    md.push_str(&format!(
        "\n|---|---|---|---|---|---|---|---|{}\n",
        "---|".repeat(periods.len())
    ));
    for d in arr(&p["distributions"]) {
        let name = d["dist"].as_str().unwrap_or("");
        if d["fitted"] != true {
            md.push_str(&format!(
                "| {name} | not fitted: {} |\n",
                d["reason"].as_str().unwrap_or("")
            ));
            continue;
        }
        let (c, k) = (&d["chi_square"], &d["ks"]);
        md.push_str(&format!(
            "| {name} | {} | {} | {} | {} | {} | {} | {} |",
            fmt(&c["value"], 3),
            c["df"],
            fmt(&c["critical"], 3),
            pass(&c["pass"]),
            fmt(&k["d_max"], 4),
            fmt(&k["critical"], 4),
            pass(&k["pass"])
        ));
        for q in arr(&d["quantiles"]) {
            md.push_str(&format!(" {} |", fmt(&q["r24_mm"], 2)));
        }
        md.push('\n');
    }
}

fn md_idf(p: &Value, md: &mut String) {
    let idf: Vec<&Value> = arr(&p["idf_mononobe"]).collect();
    let durations: Vec<String> = idf
        .first()
        .map(|r| {
            arr(&r["intensities"])
                .map(|i| i["duration_h"].to_string())
                .collect()
        })
        .unwrap_or_default();
    md.push_str("| T (years) | R24 (mm) |");
    for d in &durations {
        md.push_str(&format!(" I {d} h (mm/h) |"));
    }
    md.push_str(&format!("\n|---|---|{}\n", "---|".repeat(durations.len())));
    for r in idf {
        md.push_str(&format!("| {} | {} |", r["t_years"], fmt(&r["r24_mm"], 2)));
        for i in arr(&r["intensities"]) {
            md.push_str(&format!(" {} |", fmt(&i["intensity_mm_h"], 2)));
        }
        md.push('\n');
    }
}

pub(super) fn render_markdown(p: &Value) -> String {
    let mut md = String::from("# Design Rainfall, SNI 2415:2016 (`geokit hydro design-storm`)\n\n");
    md.push_str(&format!(
        "- Series: {} years ({}-{}); alpha = {}\n- Chosen distribution: {}\n- Source: {}\n\n",
        p["n_years"],
        p["years"][0],
        p["years"][1],
        p["alpha"],
        p["chosen"].as_str().unwrap_or(""),
        p["method_source"].as_str().unwrap_or("")
    ));
    for w in arr(&p["warnings"]) {
        md.push_str(&format!("> **WARNING:** {}\n\n", w.as_str().unwrap_or("")));
    }
    md.push_str("## Statistics\n\n");
    md_statistics(p, &mut md);
    md.push_str("## Distributions (all fitted and tested)\n\n");
    md_distributions(p, &mut md);
    md.push_str("\n## Design rainfall and Mononobe intensities (chosen distribution)\n\n");
    md_idf(p, &mut md);
    md.push_str("\n## Notes\n\n");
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
    println!(
        "{:<16} {:>9} {:>5} {:>9} {:>9} {:>5}",
        "distribution", "chi2", "ok", "D max", "D crit", "ok"
    );
    for d in arr(&p["distributions"]) {
        let name = d["dist"].as_str().unwrap_or("");
        if d["fitted"] != true {
            println!(
                "{name:<16} not fitted: {}",
                d["reason"].as_str().unwrap_or("")
            );
            continue;
        }
        println!(
            "{name:<16} {:>9} {:>5} {:>9} {:>9} {:>5}",
            fmt(&d["chi_square"]["value"], 3),
            pass(&d["chi_square"]["pass"]),
            fmt(&d["ks"]["d_max"], 4),
            fmt(&d["ks"]["critical"], 4),
            pass(&d["ks"]["pass"])
        );
    }
    println!("Design rainfall ({}):", p["chosen"].as_str().unwrap_or(""));
    for q in arr(&p["design_rainfall"]) {
        println!(
            "  T {:>6} yr  R24 {:>9} mm",
            q["t_years"],
            fmt(&q["r24_mm"], 2)
        );
    }
}
