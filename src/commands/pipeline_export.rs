use anyhow::{bail, Context, Result};
use colored::Colorize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::commands::pipeline::{PipelineFile, PipelineStep};
use crate::engine::abs_string;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepCategory {
    Fetch,
    Hygiene,
    Vector,
    Raster,
    Hydro,
    Model,
    Cartography,
    Other,
}

impl StepCategory {
    fn from_args(args: &[String]) -> Self {
        let cmd = first_subcommand(args).unwrap_or("");
        match cmd {
            "fetch" => Self::Fetch,
            "audit" | "organize" | "sanitize" | "clean" | "init" | "doctor" => Self::Hygiene,
            "gp" | "topo" | "qa" => Self::Vector,
            "raster" => Self::Raster,
            "hydro" => Self::Hydro,
            "model" | "accuracy" | "survey" => Self::Model,
            "live" | "layout" | "map" | "webmap" | "report" => Self::Cartography,
            _ => Self::Other,
        }
    }

    fn css_class(self) -> &'static str {
        match self {
            Self::Fetch => "catFetch",
            Self::Hygiene => "catHygiene",
            Self::Vector => "catVector",
            Self::Raster => "catRaster",
            Self::Hydro => "catHydro",
            Self::Model => "catModel",
            Self::Cartography => "catCarto",
            Self::Other => "catOther",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Fetch => "Data Fetch",
            Self::Hygiene => "Hygiene / QA",
            Self::Vector => "Vector / Topology",
            Self::Raster => "Raster / Remote Sensing",
            Self::Hydro => "Hydrology",
            Self::Model => "Modeling / Accuracy",
            Self::Cartography => "Cartography / Export",
            Self::Other => "Workflow Step",
        }
    }

    fn colors(self) -> (&'static str, &'static str) {
        // (fill, stroke)
        match self {
            Self::Fetch => ("#E0F2FE", "#0284C7"),
            Self::Hygiene => ("#F3F4F6", "#4B5563"),
            Self::Vector => ("#DCFCE7", "#16A34A"),
            Self::Raster => ("#FEF3C7", "#D97706"),
            Self::Hydro => ("#DBEAFE", "#2563EB"),
            Self::Model => ("#F3E8FF", "#9333EA"),
            Self::Cartography => ("#FCE7F3", "#DB2777"),
            Self::Other => ("#E2E8F0", "#475569"),
        }
    }
}

fn first_subcommand(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--engine" || a == "--propy" {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        return Some(a);
    }
    None
}

fn normalize_path_key(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    s.trim_end_matches('/').to_ascii_lowercase()
}

fn looks_like_path(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.starts_with('-') {
        return false;
    }
    t.contains('/')
        || t.contains('\\')
        || t.ends_with(".shp")
        || t.ends_with(".tif")
        || t.ends_with(".tiff")
        || t.ends_with(".geojson")
        || t.ends_with(".gpkg")
        || t.ends_with(".gdb")
        || t.ends_with(".csv")
        || t.ends_with(".pdf")
        || t.ends_with(".png")
        || t.ends_with(".html")
        || t.ends_with(".md")
        || t.ends_with(".json")
}

fn extract_step_io(args: &[String]) -> (Vec<String>, Vec<String>) {
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let out_flags = [
        "--out",
        "-o",
        "--out-dir",
        "--output",
        "--polygon-out",
        "--table",
        "--report",
    ];
    let in_flags = [
        "--aoi",
        "--dem",
        "--mask",
        "--ref",
        "--zones",
        "--with",
        "--join",
        "--matrix",
        "--gcp",
        "--points",
        "--raster",
        "--inset-layer",
        "--inset-petunjuk",
        "--multiband",
    ];

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if out_flags.contains(&a) {
            if let Some(val) = args.get(i + 1) {
                outputs.push(val.clone());
                i += 2;
                continue;
            }
        }
        if in_flags.contains(&a) {
            if let Some(val) = args.get(i + 1) {
                inputs.push(val.clone());
                i += 2;
                continue;
            }
        }
        if a == "--inputs" {
            if let Some(val) = args.get(i + 1) {
                for tok in val.split(',') {
                    let path_part = tok.split(':').next().unwrap_or("").trim();
                    if looks_like_path(path_part) {
                        inputs.push(path_part.to_string());
                    }
                }
                i += 2;
                continue;
            }
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        if looks_like_path(a) {
            inputs.push(a.to_string());
        }
        i += 1;
    }
    (inputs, outputs)
}

#[derive(Debug, Clone)]
struct GraphEdge {
    from: usize,
    to: usize,
    label: Option<String>,
}

fn infer_pipeline_edges(steps: &[PipelineStep]) -> Vec<GraphEdge> {
    let mut producer_of: HashMap<String, (usize, String)> = HashMap::new();
    let mut step_inputs: Vec<Vec<String>> = Vec::with_capacity(steps.len());

    for (idx, step) in steps.iter().enumerate() {
        let (ins, outs) = extract_step_io(&step.args);
        step_inputs.push(ins);
        for o in outs {
            let key = normalize_path_key(&o);
            if !key.is_empty() {
                let display = Path::new(&o)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&o)
                    .to_string();
                producer_of.insert(key, (idx, display));
            }
        }
    }

    let mut edges = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();

    // First record explicit data-flow dependencies (step i output -> step j input)
    for (j, ins) in step_inputs.iter().enumerate() {
        for inp in ins {
            let key = normalize_path_key(inp);
            if let Some(&(i, ref fname)) = producer_of.get(&key) {
                if i < j && seen.insert((i, j)) {
                    edges.push(GraphEdge {
                        from: i,
                        to: j,
                        label: Some(fname.clone()),
                    });
                }
            }
        }
    }

    // Ensure sequential execution order arrows exist for consecutive steps
    for i in 0..steps.len().saturating_sub(1) {
        if seen.insert((i, i + 1)) {
            edges.push(GraphEdge {
                from: i,
                to: i + 1,
                label: None,
            });
        }
    }

    edges.sort_by_key(|e| (e.from, e.to));
    edges
}

fn esc_mermaid(s: &str) -> String {
    s.replace('"', "'")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', " ")
        .replace('\r', "")
}

fn esc_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn sanitize_py_ident(raw: &str) -> String {
    let mut s: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if s.is_empty() || !s.chars().next().unwrap().is_ascii_alphabetic() {
        s = format!("GeoKit{s}");
    }
    s
}

fn py_escape(raw: &str) -> String {
    serde_json::to_string(raw).unwrap_or_else(|_| "\"\"".to_string())
}

pub fn render_pipeline_pyt(
    pipeline: &PipelineFile,
    source_toml: &Path,
    toolbox_name_override: Option<&str>,
) -> String {
    let label = toolbox_name_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&pipeline.name);
    let alias = sanitize_py_ident(label).to_ascii_lowercase();
    let abs_toml = abs_string(source_toml);
    let default_dir = source_toml
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(abs_string)
        .unwrap_or_else(|| ".".to_string());

    let mut step_lines = Vec::new();
    for (i, st) in pipeline.steps.iter().enumerate() {
        step_lines.push(format!(
            "  {}. {} -> geokit {}",
            i + 1,
            st.name,
            st.args.join(" ")
        ));
    }
    let desc_summary = format!(
        "ModelBuilder-ready GeoKit workflow '{}' ({} steps). Runs geokit pipeline with live progress streaming and checkpoint resume.",
        label,
        pipeline.steps.len()
    );
    let steps_doc = step_lines.join("\n");

    format!(
        r#"# -*- coding: utf-8 -*-
"""
{label_doc} — ArcGIS Pro & ArcMap 10.x ModelBuilder Python Toolbox (.pyt)
Auto-generated by `geokit pipeline to-pyt`.

Steps in pipeline:
{steps_doc}
"""
from __future__ import print_function

import os
import subprocess
import arcpy


class Toolbox(object):
    def __init__(self):
        self.label = {label_py}
        self.alias = {alias_py}
        self.tools = [RunGeoKitPipeline]


class RunGeoKitPipeline(object):
    def __init__(self):
        self.label = {tool_label_py}
        self.description = {desc_py}
        self.canRunInBackground = False

    def getParameterInfo(self):
        p_toml = arcpy.Parameter(
            displayName="Pipeline Recipe File (.toml)",
            name="pipeline_toml",
            datatype="DEFile",
            parameterType="Required",
            direction="Input",
        )
        p_toml.value = {toml_py}

        p_workdir = arcpy.Parameter(
            displayName="Working Directory",
            name="working_dir",
            datatype="DEFolder",
            parameterType="Optional",
            direction="Input",
        )
        p_workdir.value = {workdir_py}

        p_engine = arcpy.Parameter(
            displayName="GIS Engine Backend",
            name="engine",
            datatype="GPString",
            parameterType="Optional",
            direction="Input",
        )
        p_engine.filter.type = "ValueList"
        p_engine.filter.list = ["auto", "arcgis", "arcmap", "gdal"]
        p_engine.value = "auto"

        p_resume = arcpy.Parameter(
            displayName="Resume from Last Checkpoint (--resume)",
            name="resume",
            datatype="GPBoolean",
            parameterType="Optional",
            direction="Input",
        )
        p_resume.value = False

        p_dry = arcpy.Parameter(
            displayName="Dry Run Preview Only (--dry-run)",
            name="dry_run",
            datatype="GPBoolean",
            parameterType="Optional",
            direction="Input",
        )
        p_dry.value = False

        p_overwrite = arcpy.Parameter(
            displayName="Allow Overwriting Existing Outputs (--overwrite)",
            name="overwrite",
            datatype="GPBoolean",
            parameterType="Optional",
            direction="Input",
        )
        p_overwrite.value = False

        p_exe = arcpy.Parameter(
            displayName="GeoKit Executable Path (default: geokit on PATH)",
            name="geokit_exe",
            datatype="GPString",
            parameterType="Optional",
            direction="Input",
        )
        p_exe.value = "geokit"

        p_status = arcpy.Parameter(
            displayName="Execution Status (ModelBuilder Output)",
            name="out_status",
            datatype="GPString",
            parameterType="Derived",
            direction="Output",
        )

        return [p_toml, p_workdir, p_engine, p_resume, p_dry, p_overwrite, p_exe, p_status]

    def execute(self, parameters, messages):
        toml_path = parameters[0].valueAsText
        work_dir = parameters[1].valueAsText or os.path.dirname(os.path.abspath(toml_path))
        engine = parameters[2].valueAsText or "auto"
        resume = bool(parameters[3].value)
        dry_run = bool(parameters[4].value)
        overwrite = bool(parameters[5].value)
        exe = (parameters[6].valueAsText or "geokit").strip()

        if not toml_path or not os.path.isfile(toml_path):
            raise arcpy.ExecuteError("Pipeline TOML file not found: %s" % toml_path)

        cmd = [exe]
        if engine and engine != "auto":
            cmd.extend(["--engine", engine])
        if overwrite:
            cmd.append("--overwrite")
        cmd.extend(["pipeline", "run", toml_path, "--no-hot"])
        if resume:
            cmd.append("--resume")
        if dry_run:
            cmd.append("--dry-run")

        messages.addMessage("[geokit] Running: %s" % " ".join(cmd))
        proc = subprocess.Popen(
            cmd,
            cwd=work_dir if os.path.isdir(work_dir) else None,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            universal_newlines=True,
        )
        for line in iter(proc.stdout.readline, ""):
            txt = line.rstrip()
            if txt:
                messages.addMessage(txt)
        rc = proc.wait()
        if rc != 0:
            raise arcpy.ExecuteError("GeoKit pipeline failed with exit code %d" % rc)

        arcpy.SetParameterAsText(7, "OK: %s" % toml_path)
        messages.addMessage("[geokit] Pipeline finished successfully.")
"#,
        label_doc = label.replace("\"\"\"", "'''"),
        steps_doc = steps_doc.replace("\"\"\"", "'''"),
        label_py = py_escape(label),
        alias_py = py_escape(&alias),
        tool_label_py = py_escape(&format!("Run {label}")),
        desc_py = py_escape(&desc_summary),
        toml_py = py_escape(&abs_toml),
        workdir_py = py_escape(&default_dir),
    )
}

pub fn render_mermaid(pipeline: &PipelineFile, direction: &str) -> String {
    let dir = if direction.eq_ignore_ascii_case("LR") {
        "LR"
    } else {
        "TD"
    };
    let mut out = format!("flowchart {dir}\n");

    let mut used_cats = Vec::new();
    for (i, step) in pipeline.steps.iter().enumerate() {
        let cat = StepCategory::from_args(&step.args);
        if !used_cats.contains(&cat) {
            used_cats.push(cat);
        }
        let cmd_short = step
            .args
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        let lbl = format!(
            "{}. {}<br/>geokit {}",
            i + 1,
            esc_mermaid(&step.name),
            esc_mermaid(&cmd_short)
        );
        out.push_str(&format!(
            "    S{}[\"{}\"]:::{}\n",
            i + 1,
            lbl,
            cat.css_class()
        ));
    }

    for edge in infer_pipeline_edges(&pipeline.steps) {
        if let Some(ref lbl) = edge.label {
            let arrow = if edge.to == edge.from + 1 {
                "-->"
            } else {
                "-.->"
            };
            out.push_str(&format!(
                "    S{} {}|\"{}\"| S{}\n",
                edge.from + 1,
                arrow,
                esc_mermaid(lbl),
                edge.to + 1
            ));
        } else {
            out.push_str(&format!("    S{} --> S{}\n", edge.from + 1, edge.to + 1));
        }
    }

    for cat in used_cats {
        let (fill, stroke) = cat.colors();
        out.push_str(&format!(
            "    classDef {} fill:{fill},stroke:{stroke},stroke-width:2px,color:#0F172A\n",
            cat.css_class()
        ));
    }
    out
}

pub fn render_svg(pipeline: &PipelineFile, title: &str) -> String {
    let n = pipeline.steps.len();
    let box_w = 460.0f64;
    let box_h = 68.0f64;
    let gap_y = 42.0f64;
    let pad_x = 120.0f64;
    let pad_top = 74.0f64;
    let pad_bot = 36.0f64;
    let width = box_w + pad_x * 2.0;
    let height = pad_top + (n as f64) * box_h + (n.saturating_sub(1) as f64) * gap_y + pad_bot;
    let edges = infer_pipeline_edges(&pipeline.steps);

    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0} {height:.0}" width="{width:.0}" height="{height:.0}" font-family="Segoe UI, Arial, sans-serif">
  <defs>
    <marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
      <path d="M 0 1 L 10 5 L 0 9 z" fill="#475569"/>
    </marker>
    <marker id="arrowDep" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
      <path d="M 0 1 L 10 5 L 0 9 z" fill="#0284C7"/>
    </marker>
  </defs>
  <rect x="0" y="0" width="{width:.0}" height="{height:.0}" fill="#FFFFFF"/>
  <text x="{cx:.1}" y="38" text-anchor="middle" font-size="18" font-weight="700" fill="#0F172A">{title_esc}</text>
  <text x="{cx:.1}" y="56" text-anchor="middle" font-size="11" fill="#64748B">Generated by GeoKit ModelBuilder+ ({n} steps)</text>
"##,
        cx = width / 2.0,
        title_esc = esc_xml(title),
    );

    let node_y = |idx: usize| pad_top + (idx as f64) * (box_h + gap_y);
    let mut non_adj_lane = 0usize;

    for e in &edges {
        if e.to == e.from + 1 {
            let x = width / 2.0;
            let y1 = node_y(e.from) + box_h;
            let y2 = node_y(e.to);
            svg.push_str(&format!(
                r##"  <line x1="{x:.1}" y1="{y1:.1}" x2="{x:.1}" y2="{y2:.1}" stroke="#475569" stroke-width="2" marker-end="url(#arrow)"/>
"##
            ));
            if let Some(ref lbl) = e.label {
                let ym = (y1 + y2) / 2.0 + 4.0;
                svg.push_str(&format!(
                    r##"  <text x="{:.1}" y="{ym:.1}" font-size="10.5" fill="#0369A1" font-weight="600">{}</text>
"##,
                    x + 10.0,
                    esc_xml(lbl)
                ));
            }
        } else {
            // Curved right-hand data-dependency bypass edge
            let lane_x = pad_x + box_w + 26.0 + (non_adj_lane as f64) * 22.0;
            non_adj_lane += 1;
            let x_edge = pad_x + box_w;
            let y1 = node_y(e.from) + box_h / 2.0;
            let y2 = node_y(e.to) + box_h / 2.0;
            svg.push_str(&format!(
                r##"  <path d="M {x_edge:.1} {y1:.1} L {lane_x:.1} {y1:.1} L {lane_x:.1} {y2:.1} L {x_edge:.1} {y2:.1}" fill="none" stroke="#0284C7" stroke-width="1.8" stroke-dasharray="5,4" marker-end="url(#arrowDep)"/>
"##
            ));
            if let Some(ref lbl) = e.label {
                let ym = (y1 + y2) / 2.0;
                svg.push_str(&format!(
                    r##"  <text x="{:.1}" y="{ym:.1}" font-size="10" fill="#0369A1">{}</text>
"##,
                    lane_x + 6.0,
                    esc_xml(lbl)
                ));
            }
        }
    }

    for (i, step) in pipeline.steps.iter().enumerate() {
        let cat = StepCategory::from_args(&step.args);
        let (fill, stroke) = cat.colors();
        let x = pad_x;
        let y = node_y(i);
        let cmd_str = format!("geokit {}", step.args.join(" "));
        let cmd_disp = if cmd_str.len() > 64 {
            format!("{}...", &cmd_str[..61])
        } else {
            cmd_str
        };
        svg.push_str(&format!(
            r##"  <g class="step-node" data-step="{step_num}">
    <rect x="{x:.1}" y="{y:.1}" width="{box_w:.1}" height="{box_h:.1}" rx="10" ry="10" fill="{fill}" stroke="{stroke}" stroke-width="2"/>
    <text x="{tx:.1}" y="{ty1:.1}" font-size="13" font-weight="700" fill="#0F172A">{step_num}. {name_esc}</text>
    <text x="{tx:.1}" y="{ty2:.1}" font-size="10.5" fill="#334155" font-family="Consolas, monospace">{cmd_esc}</text>
    <text x="{bx:.1}" y="{ty1:.1}" text-anchor="end" font-size="9.5" font-weight="600" fill="{stroke}">{cat_esc}</text>
  </g>
"##,
            step_num = i + 1,
            tx = x + 14.0,
            ty1 = y + 26.0,
            ty2 = y + 49.0,
            bx = x + box_w - 14.0,
            name_esc = esc_xml(&step.name),
            cmd_esc = esc_xml(&cmd_disp),
            cat_esc = esc_xml(cat.label()),
        ));
    }

    svg.push_str("</svg>\n");
    svg
}

pub fn render_markdown_graph(pipeline: &PipelineFile, direction: &str, title: &str) -> String {
    let mut md = format!("# {title}\n\n");
    md.push_str("```mermaid\n");
    md.push_str(&render_mermaid(pipeline, direction));
    md.push_str("```\n\n## Pipeline Steps\n\n");
    md.push_str("| # | Step | Category | Command |\n");
    md.push_str("| :---: | :--- | :--- | :--- |\n");
    for (i, st) in pipeline.steps.iter().enumerate() {
        let cat = StepCategory::from_args(&st.args);
        md.push_str(&format!(
            "| {} | {} | {} | `geokit {}` |\n",
            i + 1,
            st.name.replace('|', "\\|"),
            cat.label(),
            st.args.join(" ").replace('|', "\\|")
        ));
    }
    md
}

pub fn render_html_graph(pipeline: &PipelineFile, title: &str) -> String {
    let svg = render_svg(pipeline, title);
    let title_esc = esc_xml(title);
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{title_esc}</title>
  <style>
    body {{ font-family: "Segoe UI", Arial, sans-serif; margin: 0; background: #F8FAFC; color: #0F172A; }}
    header {{ background: #0F172A; color: #FFF; padding: 14px 24px; display: flex; justify-content: space-between; align-items: center; }}
    header h1 {{ font-size: 16px; margin: 0; }}
    button {{ background: #0284C7; color: #FFF; border: 0; border-radius: 6px; padding: 8px 14px; font-weight: 600; cursor: pointer; }}
    button:hover {{ background: #0369A1; }}
    main {{ max-width: 960px; margin: 24px auto; padding: 20px; background: #FFF; border-radius: 12px; box-shadow: 0 2px 12px rgba(15,23,42,.08); overflow-x: auto; text-align: center; }}
    svg {{ max-width: 100%; height: auto; }}
  </style>
</head>
<body>
  <header>
    <h1>{title_esc}</h1>
    <button onclick="downloadSvg()">Download SVG</button>
  </header>
  <main id="diagram">{svg}</main>
  <script>
    function downloadSvg() {{
      const svgEl = document.querySelector('#diagram svg');
      const blob = new Blob([svgEl.outerHTML], {{ type: 'image/svg+xml;charset=utf-8' }});
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = 'pipeline_flowchart.svg';
      a.click();
      URL.revokeObjectURL(url);
    }}
  </script>
</body>
</html>
"##
    )
}

pub fn run_to_pyt(file: &Path, out: &Path, name: Option<&str>, force: bool) -> Result<()> {
    if !file.is_file() {
        bail!("Pipeline file does not exist: {}", file.display());
    }
    let raw =
        fs::read_to_string(file).with_context(|| format!("Failed to read {}", file.display()))?;
    let pipeline: PipelineFile =
        toml::from_str(&raw).with_context(|| format!("Invalid TOML in {}", file.display()))?;
    if pipeline.steps.is_empty() {
        bail!("Pipeline '{}' has no steps to export.", file.display());
    }
    if out.exists() && !force && !crate::engine::overwrite_enabled() {
        bail!(
            "Output already exists: '{}'. Pass --force or --overwrite to replace it.",
            out.display()
        );
    }
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let pyt = render_pipeline_pyt(&pipeline, file, name);
    fs::write(out, pyt)?;
    println!(
        "{} Exported ModelBuilder Python Toolbox ({} steps) -> {}",
        "[OK]".green().bold(),
        pipeline.steps.len(),
        out.display()
    );
    Ok(())
}

pub fn run_graph(
    file: &Path,
    out: Option<&Path>,
    direction: &str,
    title_opt: Option<&str>,
) -> Result<()> {
    if !file.is_file() {
        bail!("Pipeline file does not exist: {}", file.display());
    }
    let raw =
        fs::read_to_string(file).with_context(|| format!("Failed to read {}", file.display()))?;
    let pipeline: PipelineFile =
        toml::from_str(&raw).with_context(|| format!("Invalid TOML in {}", file.display()))?;
    if pipeline.steps.is_empty() {
        bail!("Pipeline '{}' has no steps to graph.", file.display());
    }

    let title = title_opt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&pipeline.name);

    if let Some(out_path) = out {
        if out_path.exists() && !crate::engine::overwrite_enabled() {
            bail!(
                "Output already exists: '{}'. Pass --overwrite to replace it.",
                out_path.display()
            );
        }
        if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let ext = out_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("md")
            .to_ascii_lowercase();
        let content = match ext.as_str() {
            "mmd" | "mermaid" => render_mermaid(&pipeline, direction),
            "svg" => render_svg(&pipeline, title),
            "html" | "htm" => render_html_graph(&pipeline, title),
            _ => render_markdown_graph(&pipeline, direction, title),
        };
        fs::write(out_path, content)?;
        println!(
            "{} Exported pipeline flowchart ({} steps, .{ext}) -> {}",
            "[OK]".green().bold(),
            pipeline.steps.len(),
            out_path.display()
        );
    } else {
        print!("{}", render_mermaid(&pipeline, direction));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pipeline_graph_infers_data_dependencies_and_renders_all_formats() {
        let pipe = PipelineFile {
            name: "Landslide Hazard Workflow".into(),
            steps: vec![
                PipelineStep {
                    name: "Fetch SRTM DEM".into(),
                    args: vec![
                        "fetch".into(),
                        "dem".into(),
                        "--aoi".into(),
                        "./aoi.shp".into(),
                        "--out".into(),
                        "./work/dem.tif".into(),
                    ],
                    continue_on_error: false,
                },
                PipelineStep {
                    name: "Compute Slope".into(),
                    args: vec![
                        "raster".into(),
                        "terrain".into(),
                        "./work/dem.tif".into(),
                        "--out".into(),
                        "./work/slope.tif".into(),
                    ],
                    continue_on_error: false,
                },
                PipelineStep {
                    name: "Delineate Watershed".into(),
                    args: vec![
                        "hydro".into(),
                        "basin".into(),
                        "./work/dem.tif".into(),
                        "--out".into(),
                        "./out/das".into(),
                    ],
                    continue_on_error: false,
                },
            ],
        };

        let edges = infer_pipeline_edges(&pipe.steps);
        // Step 0 -> Step 1 labeled dem.tif, Step 0 -> Step 2 non-adjacent bypass labeled dem.tif, plus Step 1 -> Step 2 sequential
        assert!(edges
            .iter()
            .any(|e| e.from == 0 && e.to == 1 && e.label.as_deref() == Some("dem.tif")));
        assert!(edges
            .iter()
            .any(|e| e.from == 0 && e.to == 2 && e.label.as_deref() == Some("dem.tif")));
        assert!(edges.iter().any(|e| e.from == 1 && e.to == 2));

        let mmd = render_mermaid(&pipe, "TD");
        assert!(mmd.contains("flowchart TD"));
        assert!(mmd.contains("S1 -->|\"dem.tif\"| S2"));
        assert!(mmd.contains("S1 -.->|\"dem.tif\"| S3"));

        let svg = render_svg(&pipe, "Landslide Hazard Workflow");
        assert!(svg.contains("<svg") && svg.contains("Fetch SRTM DEM") && svg.contains("dem.tif"));

        let html = render_html_graph(&pipe, "Test <script>alert(1)</script>");
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));

        let pyt = render_pipeline_pyt(&pipe, Path::new("pipeline.toml"), None);
        assert!(pyt.contains("class Toolbox(object):"));
        assert!(pyt.contains("class RunGeoKitPipeline(object):"));
        assert!(pyt.contains("from __future__ import print_function"));
    }
}
