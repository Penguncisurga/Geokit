//! `geokit qa --profile perkabig|figure` (PR-K3): audits one layout of an .aprx on ArcGIS Pro. The
//! runner opens the project read only (it is never saved) and measures; `qa_rules` and
//! `qa_profiles` judge. With --strict a FAIL makes the command fail (owner decision KAR-3).

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::qa_rules::{self, Check, Facts, Status, AREA_THRESHOLDS_MM2};
use crate::engine::abs_string;

pub const PROFILES: [&str; 2] = ["perkabig", "figure"];

#[derive(Debug)]
pub struct StandardOptions {
    pub profile: String,
    pub project: Option<PathBuf>,
    pub layout: Option<String>,
    pub journal: Option<String>,
    pub accuracy_json: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub strict: bool,
    pub json: bool,
}

/// `--out` is a .md or .json file, or a folder that receives qa_standard.md and .json.
fn output_files(out: &Path) -> Vec<PathBuf> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("md" | "json") => vec![out.to_path_buf()],
        _ => ["md", "json"]
            .iter()
            .map(|e| out.join(format!("qa_standard.{e}")))
            .collect(),
    }
}

fn validate(o: &StandardOptions) -> Result<(PathBuf, Option<Value>)> {
    if !PROFILES.contains(&o.profile.as_str()) {
        bail!(
            "Unknown --profile '{}': {}.",
            o.profile,
            PROFILES.join(", ")
        );
    }
    let Some(project) = &o.project else {
        bail!("--profile needs --project <FILE.aprx> (the layout is read from it, never saved).");
    };
    if project
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
        != Some("aprx")
    {
        bail!(
            "--project must be an ArcGIS Pro .aprx file: {}",
            project.display()
        );
    }
    if !project.is_file() {
        bail!("Project not found: {}", project.display());
    }
    match (o.profile.as_str(), &o.journal) {
        ("figure", None) => {
            bail!("--profile figure needs --journal (the journal whose rules apply).")
        }
        ("perkabig", Some(_)) => bail!("--journal is for --profile figure."),
        _ => {}
    }
    if o.profile == "figure" {
        super::live_figure::journal(o.journal.as_deref())?;
    }
    if o.profile != "perkabig" && o.accuracy_json.is_some() {
        bail!("--accuracy-json is for --profile perkabig (PerKaBIG CE90 classes).");
    }
    let accuracy = match &o.accuracy_json {
        Some(p) => {
            let text = fs::read_to_string(p)
                .with_context(|| format!("Cannot read --accuracy-json {}", p.display()))?;
            Some(
                serde_json::from_str(&text)
                    .with_context(|| format!("--accuracy-json is not JSON: {}", p.display()))?,
            )
        }
        None => None,
    };
    if let Some(out) = &o.out {
        let overwrite = crate::engine::overwrite_enabled();
        for f in output_files(out) {
            crate::gis::check_safe_output_path(&f, &[project.as_path()], overwrite)?;
        }
    }
    Ok((project.clone(), accuracy))
}

fn read_facts(project: &Path, layout: Option<&str>, propy: Option<&Path>) -> Result<Facts> {
    let work = tempfile::Builder::new()
        .prefix("geokit_qa_")
        .tempdir()
        .context("Failed to create a work folder for qa --profile")?;
    let result_json = work.path().join("facts.json");
    let payload = json!({
        "action": "qa_standard",
        "project": abs_string(project),
        "layout": layout,
        "thresholds_mm2": AREA_THRESHOLDS_MM2,
        "result_json": result_json.display().to_string(),
    });
    crate::engine::run_arcpy_job(propy, &payload)?;
    let text = fs::read_to_string(&result_json)
        .with_context(|| format!("The ArcGIS Pro runner wrote no {}", result_json.display()))?;
    serde_json::from_str(&text).context("Invalid layout facts from the ArcGIS Pro runner")
}

/// The checks of a profile for measured facts (pure: unit tests call this).
pub fn evaluate(
    profile: &str,
    journal: Option<&str>,
    f: &Facts,
    accuracy: Option<&Value>,
) -> Result<Vec<Check>> {
    let mut checks = match profile {
        "perkabig" => super::qa_profiles::perkabig(f, accuracy)?,
        "figure" => super::qa_figure::figure(f, super::live_figure::journal(journal)?),
        other => bail!("Unknown --profile '{other}'."),
    };
    checks.extend(qa_rules::common_checks(f));
    Ok(checks)
}

fn summary(checks: &[Check]) -> Value {
    let n = |s: Status| checks.iter().filter(|c| c.status == s).count();
    json!({"fail": n(Status::Fail), "warn": n(Status::Warn), "info": n(Status::Info), "pass": n(Status::Pass)})
}

pub fn report(o: &StandardOptions, project: &Path, f: &Facts, checks: &[Check]) -> Value {
    json!({
        "profile": o.profile,
        "journal": o.journal,
        "project": abs_string(project),
        "layout": f.layout,
        "page_mm": f.page_mm,
        "scale": f.scale().map(f64::round),
        "crs": f.crs.name,
        "summary": summary(checks),
        "checks": checks,
        "notes": [
            "Read only: the project was opened and never saved.",
            "Text elements are found by the names GeoKit gives them (perkabig); scale bars, north arrows, legends, pictures and map frames by type.",
            "Not checked in this version: administrative boundary overlap, choropleth class fit (GVF), red-green palettes, hillshade z-factor.",
        ],
    })
}

fn render_markdown(r: &Value) -> String {
    let mut md = format!(
        "# Map standard audit: {}\n\n- **Project:** {}\n- **Layout:** {}\n- **Page:** {} x {} mm\n- **Scale:** 1:{}\n- **CRS:** {}\n",
        r["profile"].as_str().unwrap_or(""),
        r["project"].as_str().unwrap_or(""),
        r["layout"].as_str().unwrap_or(""),
        r["page_mm"][0].as_f64().map_or(String::new(), |v| format!("{v:.1}")),
        r["page_mm"][1].as_f64().map_or(String::new(), |v| format!("{v:.1}")),
        r["scale"].as_f64().map_or("?".into(), |v| format!("{v:.0}")),
        r["crs"].as_str().unwrap_or(""),
    );
    if let Some(j) = r["journal"].as_str() {
        md.push_str(&format!("- **Journal:** {j}\n"));
    }
    let s = &r["summary"];
    md.push_str(&format!(
        "\n**{} FAIL, {} WARN, {} INFO, {} PASS**\n\n| Status | Dimension | Finding | Source |\n|---|---|---|---|\n",
        s["fail"], s["warn"], s["info"], s["pass"]
    ));
    for c in r["checks"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            c["status"].as_str().unwrap_or(""),
            c["dimension"].as_str().unwrap_or(""),
            c["message"].as_str().unwrap_or("").replace('|', "\\|"),
            c["source"].as_str().unwrap_or("").replace('|', "\\|"),
        ));
    }
    md.push_str("\n## Notes\n\n");
    for n in r["notes"].as_array().into_iter().flatten() {
        md.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
    }
    md
}

fn write_outputs(out: &Path, r: &Value) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    for f in &files {
        if let Some(parent) = f.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let text = if f.extension().and_then(|e| e.to_str()) == Some("md") {
            render_markdown(r)
        } else {
            serde_json::to_string_pretty(r)?
        };
        fs::write(f, text).with_context(|| format!("Cannot write {}", f.display()))?;
    }
    Ok(files)
}

pub fn run(o: StandardOptions, propy: Option<&Path>) -> Result<()> {
    let (project, accuracy) = validate(&o)?;
    let facts = read_facts(&project, o.layout.as_deref(), propy)?;
    let mut checks = evaluate(&o.profile, o.journal.as_deref(), &facts, accuracy.as_ref())?;
    checks.sort_by_key(|c| std::cmp::Reverse(c.status));
    let r = report(&o, &project, &facts, &checks);
    if let Some(out) = &o.out {
        for f in write_outputs(out, &r)? {
            println!("Wrote {}", f.display());
        }
    }
    if o.json {
        println!("{}", serde_json::to_string_pretty(&r)?);
    } else {
        for c in checks.iter().filter(|c| c.status != Status::Pass) {
            println!(
                "{} [{}] {} ({})",
                c.status.label(),
                c.dimension,
                c.message,
                c.source
            );
        }
        let s = &r["summary"];
        println!(
            "Layout '{}' ({}): {} FAIL, {} WARN, {} INFO, {} PASS",
            facts.layout, o.profile, s["fail"], s["warn"], s["info"], s["pass"]
        );
    }
    let fails = r["summary"]["fail"].as_u64().unwrap_or(0);
    if o.strict && fails > 0 {
        bail!("{fails} check(s) failed (--strict).");
    }
    Ok(())
}
