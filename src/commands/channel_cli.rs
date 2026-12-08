//! `geokit hydro channel`: capacity of an open channel at a depth, its Froude class and
//! freeboard, the normal depth of a design discharge, and an optional rating curve with the
//! non-monotonic check (N2). The computing part is in `channel.rs`.

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::channel::{freeboard, froude_class, Floodplain, Flow, Section, G};

pub const METHOD_SOURCE: &str = "KP-03 Kriteria Perencanaan Bagian Saluran (Ditjen SDA PU 2013): §3.2.1 Strickler/Manning, Pers. (4-2) Froude, Pers. (4-3) mixed roughness, §4.3.1 Froude limits, Tabel 3-5 and 4-4 freeboard; Permen PU 12/PRT/M/2014 Lampiran hlm. 64 compound section (sub-sections) and hlm. 68 economic rectangle (B = 2y).";

pub const NOTES: [&str; 5] = [
    "Mixed roughness of bed and banks: n = (sum P_i n_i^1.5 / P)^(2/3), KP-03 Pers. (4-3) written for Manning n (k = 1/n).",
    "Compound section: flat floodplains at bank height (total width of both sides, vertical outer walls) are sub-sections split by vertical lines that are not wetted perimeter; Q = sum (1/n_i) A_i R_i^(2/3) S^(1/2) (Permen PU 12/2014 hlm. 64).",
    "Froude number Fr = V / sqrt(g A / T) with g = 9.81 m/s2 (KP-03 Pers. 4-2 writes g ~ 9.8); classes of KP-03 §4.3.1: < 0.55 stable subcritical, 0.55-1.40 standing waves (avoid), > 1.40 supercritical (design as a chute).",
    "Freeboard from KP-03 Tabel 3-5 (earth channel F) and Tabel 4-4 (lined: bank F and lining F1) by the design discharge, or the capacity when no design discharge is given; a discharge on a class boundary takes the higher class. Tabel 4-4 prints the fourth class as 0,5-10,0; it is 5,0-10,0 as in Tabel 3-5.",
    "Velocity limits are checked only when --v-min / --v-max are given (KP-03 §4.3.1, Tabel 7-2; Permen PU 12/2014 Tabel 17-18 list them by material).",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Shape {
    Rectangular,
    Trapezoid,
    Triangle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Lining {
    /// Earth channel without lining: KP-03 Tabel 3-5
    Earth,
    /// Lined channel (masonry, concrete, ferrocement): KP-03 Tabel 4-4
    Lined,
}

/// Flags of `hydro channel`.
#[derive(Debug, Args)]
pub struct ChannelArgs {
    /// Cross-section shape. Required
    #[arg(long, value_enum)]
    shape: Shape,
    /// Bed slope S in m/m
    #[arg(long)]
    slope: f64,
    /// Water depth h in m at which the capacity is computed
    #[arg(long)]
    depth_m: f64,
    /// Bottom width b in m (rectangular, trapezoid)
    #[arg(long)]
    width_m: Option<f64>,
    /// Rectangular: economic section B = 2 h (Permen PU 12/2014 hlm. 68) instead of --width-m
    #[arg(long, conflicts_with = "width_m")]
    economic: bool,
    /// Side slope m, 1 vertical : m horizontal (trapezoid, triangle)
    #[arg(long)]
    side_slope: Option<f64>,
    /// Manning n of the whole main channel
    #[arg(long, conflicts_with_all = ["strickler_k", "n_bed", "n_bank"])]
    manning_n: Option<f64>,
    /// Strickler k of the whole main channel (n = 1/k)
    #[arg(long, conflicts_with_all = ["n_bed", "n_bank"])]
    strickler_k: Option<f64>,
    /// Manning n of the bed, with --n-bank (KP-03 Pers. 4-3)
    #[arg(long, requires = "n_bank")]
    n_bed: Option<f64>,
    /// Manning n of the banks, with --n-bed (KP-03 Pers. 4-3)
    #[arg(long, requires = "n_bed")]
    n_bank: Option<f64>,
    /// Compound section: total floodplain width of both sides in m (with --bank-height, --n-fp)
    #[arg(long, requires_all = ["bank_height", "n_fp"])]
    floodplain_width: Option<f64>,
    /// Compound section: depth of the main channel up to the floodplain in m
    #[arg(long, requires = "floodplain_width")]
    bank_height: Option<f64>,
    /// Compound section: Manning n of the floodplains
    #[arg(long, requires = "floodplain_width")]
    n_fp: Option<f64>,
    /// Design discharge in m3/s: checked against the capacity, gives the normal depth
    #[arg(long)]
    design_q_m3s: Option<f64>,
    /// Lining type for the freeboard table (left out: no freeboard)
    #[arg(long, value_enum)]
    lining: Option<Lining>,
    /// Minimum velocity in m/s to check
    #[arg(long)]
    v_min: Option<f64>,
    /// Maximum velocity in m/s to check
    #[arg(long)]
    v_max: Option<f64>,
    /// Rating curve over depths min:max:step in m, e.g. 0.2:2.0:0.1
    #[arg(long)]
    h_range: Option<String>,
    /// Fail when the rating curve falls with depth (N2) instead of warning
    #[arg(long)]
    strict: bool,
    /// Report output: .csv, .md or .json file, or a folder (writes channel.csv/.md/.json)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

fn positive(name: &str, v: Option<f64>) -> Result<()> {
    match v {
        Some(x) if !(x.is_finite() && x > 0.0) => bail!("--{name} must be above 0 (got {x})."),
        _ => Ok(()),
    }
}

/// Parses min:max:step.
pub fn parse_range(s: &str) -> Result<Vec<f64>> {
    let parts: Vec<f64> = s
        .split(':')
        .map(|p| p.trim().parse::<f64>())
        .collect::<std::result::Result<_, _>>()
        .with_context(|| format!("--h-range must be min:max:step in m, got '{s}'."))?;
    let [lo, hi, step] = parts[..] else {
        bail!("--h-range must be min:max:step in m, got '{s}'.");
    };
    if !(lo > 0.0 && hi > lo && step > 0.0 && lo.is_finite() && hi.is_finite()) {
        bail!("--h-range needs 0 < min < max and step > 0, got '{s}'.");
    }
    let n = ((hi - lo) / step + 1e-9).floor() as usize;
    if n > 10_000 {
        bail!("--h-range gives more than 10000 depths.");
    }
    Ok((0..=n).map(|i| lo + i as f64 * step).collect())
}

/// Checks the flags and builds the section.
pub fn build_section(a: &ChannelArgs) -> Result<Section> {
    positive("slope", Some(a.slope))?;
    positive("depth-m", Some(a.depth_m))?;
    for (name, v) in [
        ("width-m", a.width_m),
        ("manning-n", a.manning_n),
        ("strickler-k", a.strickler_k),
        ("n-bed", a.n_bed),
        ("n-bank", a.n_bank),
        ("floodplain-width", a.floodplain_width),
        ("bank-height", a.bank_height),
        ("n-fp", a.n_fp),
        ("design-q-m3s", a.design_q_m3s),
        ("v-max", a.v_max),
    ] {
        positive(name, v)?;
    }
    if a.side_slope.is_some_and(|m| !(m.is_finite() && m >= 0.0)) {
        bail!("--side-slope must be 0 or more.");
    }
    if a.v_min.is_some_and(|v| !(v.is_finite() && v >= 0.0)) {
        bail!("--v-min must be 0 or more.");
    }
    let (b, m) = match a.shape {
        Shape::Rectangular => {
            if a.side_slope.is_some() {
                bail!("--side-slope is not used by a rectangular section.");
            }
            let b = if a.economic {
                2.0 * a.depth_m
            } else {
                a.width_m
                    .context("A rectangular section needs --width-m or --economic.")?
            };
            (b, 0.0)
        }
        Shape::Trapezoid => (
            a.width_m.context("A trapezoid needs --width-m.")?,
            a.side_slope.context("A trapezoid needs --side-slope.")?,
        ),
        Shape::Triangle => {
            if a.width_m.is_some() || a.n_bed.is_some() {
                bail!("A triangle has no bottom: --width-m and --n-bed are not used.");
            }
            let m = a.side_slope.context("A triangle needs --side-slope.")?;
            if m <= 0.0 {
                bail!("A triangle needs --side-slope above 0.");
            }
            (0.0, m)
        }
    };
    if a.economic && a.shape != Shape::Rectangular {
        bail!("--economic applies to a rectangular section only.");
    }
    let n = a.manning_n.or(a.strickler_k.map(|k| 1.0 / k));
    let (n_bed, n_bank) = match (n, a.n_bed, a.n_bank) {
        (_, Some(nb), Some(nk)) => (nb, nk),
        (Some(n), _, _) => (n, n),
        _ => bail!("Give the roughness: --manning-n, --strickler-k, or --n-bed with --n-bank."),
    };
    if a.economic && a.floodplain_width.is_some() {
        bail!("--economic cannot be combined with a floodplain.");
    }
    let floodplain = a.floodplain_width.map(|w| Floodplain {
        bank_height: a.bank_height.unwrap_or(f64::NAN),
        width: w,
        n: a.n_fp.unwrap_or(f64::NAN),
    });
    if a.shape == Shape::Triangle && floodplain.is_some() {
        bail!("A floodplain needs a rectangular or trapezoid main channel.");
    }
    Ok(Section {
        b,
        m,
        n_bed,
        n_bank,
        slope: a.slope,
        floodplain,
    })
}

fn flow_json(f: &Flow) -> Value {
    json!({
        "h_m": f.h, "area_m2": f.area, "perimeter_m": f.perimeter, "top_width_m": f.top_width,
        "radius_m": f.radius, "n_equivalent": f.n, "v_ms": f.v, "q_m3s": f.q,
        "froude": f.fr, "froude_class": froude_class(f.fr),
    })
}

/// Rating curve rows with N2 flags, and the number of falling steps.
fn rating(s: &Section, depths: &[f64]) -> (Vec<Value>, usize) {
    let mut prev = f64::NEG_INFINITY;
    let mut falls = 0;
    let rows = depths
        .iter()
        .map(|h| {
            let f = s.flow(*h);
            let down = f.q < prev;
            falls += usize::from(down);
            prev = f.q;
            let mut r = flow_json(&f);
            r["non_monotonic"] = json!(down);
            r
        })
        .collect();
    (rows, falls)
}

fn checks(a: &ChannelArgs, s: &Section, f: &Flow, w: &mut Vec<String>) -> Value {
    let q_design = a.design_q_m3s.unwrap_or(f.q);
    let fb = a.lining.map(|l| {
        let (f_bank, f_lining) = freeboard(q_design);
        match l {
            Lining::Earth => json!({ "table": "KP-03 Tabel 3-5", "q_m3s": q_design, "f_m": f_bank }),
            Lining::Lined => {
                json!({ "table": "KP-03 Tabel 4-4", "q_m3s": q_design, "f_m": f_bank, "f1_m": f_lining })
            }
        }
    });
    let design = a.design_q_m3s.map(|q| {
        let hn = s.normal_depth(q);
        if q > f.q {
            w.push(format!(
                "Design discharge {q} m3/s is above the capacity {:.3} m3/s at h = {} m.",
                f.q, a.depth_m
            ));
        }
        json!({ "q_m3s": q, "capacity_ok": q <= f.q, "normal_depth_m": hn,
            "normal_flow": hn.map(|h| flow_json(&s.flow(h))) })
    });
    if let Some(v) = a.v_min.filter(|v| f.v < *v) {
        w.push(format!("Velocity {:.3} m/s is below --v-min {v}.", f.v));
    }
    if let Some(v) = a.v_max.filter(|v| f.v > *v) {
        w.push(format!("Velocity {:.3} m/s is above --v-max {v}.", f.v));
    }
    match froude_class(f.fr) {
        "standing-waves" => w.push(format!(
            "Froude {:.3} is between 0.55 and 1.40: standing waves (KP-03 §4.3.1).",
            f.fr
        )),
        "supercritical" => w.push(format!(
            "Froude {:.3} is above 1.40: supercritical, design as a chute (KP-03 §4.3.1).",
            f.fr
        )),
        _ => {}
    }
    json!({ "freeboard": fb, "design": design, "v_min": a.v_min, "v_max": a.v_max })
}

/// Full report; fails on a falling rating curve with --strict.
pub fn build_payload(a: &ChannelArgs) -> Result<Value> {
    let s = build_section(a)?;
    let depths = a.h_range.as_deref().map(parse_range).transpose()?;
    let f = s.flow(a.depth_m);
    let mut w = Vec::new();
    let checks = checks(a, &s, &f, &mut w);
    let curve = depths.map(|d| rating(&s, &d));
    if let Some((_, falls)) = curve.as_ref().filter(|c| c.1 > 0) {
        let msg = format!("NON_MONOTONIC_RATING_CURVE: Q falls with depth at {falls} step(s).");
        if a.strict {
            bail!("{msg}");
        }
        w.push(msg);
    }
    Ok(json!({
        "tool": "geokit hydro channel",
        "version": env!("CARGO_PKG_VERSION"),
        "method_source": METHOD_SOURCE,
        "section": {
            "shape": format!("{:?}", a.shape).to_lowercase(), "b_m": s.b, "m": s.m,
            "n_bed": s.n_bed, "n_bank": s.n_bank, "slope": s.slope, "economic": a.economic,
            "floodplain": s.floodplain.map(|p| json!({ "bank_height_m": p.bank_height,
                "width_m": p.width, "n": p.n })),
        },
        "g": G,
        "flow": flow_json(&f),
        "checks": checks,
        "rating_curve": curve.map(|c| c.0),
        "warnings": w,
        "notes": NOTES,
    }))
}

#[path = "channel_report.rs"]
mod report;

pub fn run(a: ChannelArgs) -> Result<()> {
    let mut p = build_payload(&a)?;
    if let Some(out) = &a.out {
        let files = report::write_outputs(out, &p)?;
        p["files"] = json!(files
            .iter()
            .map(|f| f.display().to_string())
            .collect::<Vec<_>>());
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&p)?);
    } else {
        report::print(&p);
    }
    Ok(())
}

#[cfg(test)]
#[path = "channel_cli_tests.rs"]
mod tests;

/// Paths written for an --out value.
fn output_files(out: &Path) -> Vec<PathBuf> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("csv" | "md" | "json") => vec![out.to_path_buf()],
        _ => ["csv", "md", "json"]
            .iter()
            .map(|e| out.join(format!("channel.{e}")))
            .collect(),
    }
}

fn write_file(f: &Path, text: &str) -> Result<()> {
    if let Some(parent) = f.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    fs::write(f, text).with_context(|| format!("Cannot write {}", f.display()))
}
