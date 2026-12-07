//! `geokit hydro musle`: sediment yield of one storm event by MUSLE (Williams 1975), native.
//! Y [t] = 11.8 * (V [m3] * qp [m3/s])^0.56 * K_US * LS * C * P, with V = 10 * Q [mm] * A [ha].
//! The SI coefficient is Williams' 95 (US units) converted; it holds for K in US customary units
//! only, so the K unit must be stated (`--k-unit`).

use anyhow::{bail, Context, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::water_balance_csv::{parse_num, split_row};

/// SI coefficient of MUSLE: Williams' 95 (short ton, acre-ft, cfs) converted to metric tons,
/// m3 and m3/s (95 x 0.90718474 / (1233.48183755 x 0.0283168466)^0.56 = 11.78), rounded as in
/// SWAT (Neitsch et al. 2011, Eq. 4:1.1.1) and the SWAT+ code (`ero_ysed.f90`).
pub const COEF_SI: f64 = 11.8;
/// Runoff exponent (Williams 1975, Eq. 4).
pub const EXPONENT: f64 = 0.56;
/// m3 of runoff per mm over one hectare.
pub const M3_PER_MM_HA: f64 = 10.0;
/// K_SI = K_US x 0.1317 (Benavidez et al. 2018, Table 2; RUSLE2 Science Doc. p. 45 fn. 28).
pub const K_US_TO_SI: f64 = 0.1317;
/// Catchment sizes of Williams' calibration data, ha (3 to 4380 acres; Williams 1975, pp. 244-245).
pub const CALIBRATION_HA: (f64, f64) = (1.2, 1773.0);

pub const METHOD_SOURCE: &str = "Williams, J.R. (1975). Sediment-yield prediction with universal equation using runoff energy factor. In: Present and Prospective Technology for Predicting Sediment Yields and Sources, USDA ARS-S-40, pp. 244-252, Eq. 4 (S = 95 (Q qp)^0.56 K LS C P, US units). SI form as in SWAT (Neitsch et al. 2011, Eq. 4:1.1.1) and the SWAT+ code (ero_ysed.f90): Y = 11.8 (10 Q A qp)^0.56 K LS C P.";

pub const NOTES: [&str; 5] = [
    "Y in metric tons per event; V = 10 x Q (mm) x A (ha) in m3; qp in m3/s; K in US customary units (K_US = K_SI / 0.1317).",
    "The SWAT 2009 theory text (Neitsch et al. 2011, p. 252, Eq. 4:1.1.1) prints (Q_surf x q_peak x area_hru)^0.56 with Q_surf in mm; the factor 10 that turns mm over a hectare into m3 is in the SWAT+ code and follows from Williams' units. Without it the result is 10^0.56 = 3.63 times too small.",
    "MUSLE gives the sediment yield at the catchment outlet for one storm; LS, C and P are catchment values (Williams 1975, p. 251 uses P = 0.2 terraces with grassed waterways, 0.4 grassed waterways only, 1.0 straight rows).",
    "qp is the peak runoff rate of the same event as Q; GeoKit does not estimate it in this command.",
    "Williams calibrated the equation on 18 catchments of about 1.2 to 1773 ha (778 storms, Riesel TX and Hastings NE).",
];

/// Unit of the K given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KUnit {
    /// US customary: ton acre h / (100 acre ft tonf in), the unit of Williams' equation
    Us,
    /// SI: t ha h / (ha MJ mm); divided by 0.1317 before use
    Si,
}

/// Flags of `hydro musle`.
#[derive(Debug, Args)]
pub struct MusleArgs {
    /// Events CSV (',' or ';' separated; UTF-8 BOM ok): one row per storm with runoff depth Q (mm) and peak discharge qp (m3/s). Leave out and give --q-mm and --qp for one event
    #[arg(conflicts_with_all = ["q_mm", "qp"])]
    events: Option<PathBuf>,
    /// One event: runoff depth Q in mm over the catchment (e.g. from `geokit hydro cn`)
    #[arg(long, requires = "qp")]
    q_mm: Option<f64>,
    /// One event: peak discharge qp in m3/s of the same event
    #[arg(long, requires = "q_mm")]
    qp: Option<f64>,
    /// Catchment area in ha
    #[arg(long)]
    area_ha: f64,
    /// Soil erodibility K of the catchment
    #[arg(long)]
    k: f64,
    /// Unit of --k: us (as in Williams' equation) or si (t ha h / (ha MJ mm), divided by 0.1317). Required: no default
    #[arg(long, value_enum)]
    k_unit: KUnit,
    /// Slope length and steepness factor LS of the catchment
    #[arg(long)]
    ls: f64,
    /// Cover and management factor C (0-1)
    #[arg(long)]
    c: f64,
    /// Support practice factor P (0-1)
    #[arg(long)]
    p: f64,
    /// Events CSV: column naming the event
    #[arg(long, default_value = "EVENT")]
    col_id: String,
    /// Events CSV: column with Q in mm
    #[arg(long, default_value = "Q_MM")]
    col_q: String,
    /// Events CSV: column with qp in m3/s
    #[arg(long, default_value = "QP_M3S")]
    col_qp: String,
    /// Report output: .csv, .md or .json file, or a folder (writes musle.csv/.md/.json)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

/// One storm event.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: String,
    pub q_mm: f64,
    pub qp_m3s: f64,
}

/// Catchment factors, K already in US units.
#[derive(Debug, Clone, Copy)]
pub struct Factors {
    pub area_ha: f64,
    pub k_us: f64,
    pub ls: f64,
    pub c: f64,
    pub p: f64,
}

/// Runoff volume in m3 of a depth over an area.
pub fn volume_m3(q_mm: f64, area_ha: f64) -> f64 {
    M3_PER_MM_HA * q_mm * area_ha
}

/// Sediment yield in metric tons of one event.
pub fn sediment_t(e: &Event, f: &Factors) -> f64 {
    COEF_SI * (volume_m3(e.q_mm, f.area_ha) * e.qp_m3s).powf(EXPONENT) * f.k_us * f.ls * f.c * f.p
}

fn check_factors(a: &MusleArgs) -> Result<Factors> {
    let positive = [("--area-ha", a.area_ha), ("--k", a.k), ("--ls", a.ls)];
    for (name, v) in positive {
        if !(v.is_finite() && v > 0.0) {
            bail!("{name} must be a number above 0 (got {v}).");
        }
    }
    for (name, v) in [("--c", a.c), ("--p", a.p)] {
        if !(v.is_finite() && v > 0.0 && v <= 1.0) {
            bail!("{name} must be above 0 and at most 1 (got {v}).");
        }
    }
    let k_us = match a.k_unit {
        KUnit::Us => a.k,
        KUnit::Si => a.k / K_US_TO_SI,
    };
    Ok(Factors {
        area_ha: a.area_ha,
        k_us,
        ls: a.ls,
        c: a.c,
        p: a.p,
    })
}

fn check_event(e: &Event) -> Result<()> {
    for (name, v) in [("Q", e.q_mm), ("qp", e.qp_m3s)] {
        if !(v.is_finite() && v >= 0.0) {
            bail!("Event '{}': {name} must be 0 or more (got {v}).", e.id);
        }
    }
    if (e.q_mm == 0.0) != (e.qp_m3s == 0.0) {
        bail!(
            "Event '{}': Q is {} mm but qp is {} m3/s; runoff and peak discharge must both be 0 or both above 0.",
            e.id,
            e.q_mm,
            e.qp_m3s
        );
    }
    Ok(())
}

/// Parses the events CSV: one row per event, columns named by `--col-id/--col-q/--col-qp`.
pub fn parse_events(text: &str, col_id: &str, col_q: &str, col_qp: &str) -> Result<Vec<Event>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The events CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let header: Vec<String> = split_row(header_line, delim)
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let col = |name: &str| {
        header
            .iter()
            .position(|h| h.eq_ignore_ascii_case(name))
            .with_context(|| {
                format!(
                    "The events CSV has no column '{name}' (columns: {}).",
                    header.join(", ")
                )
            })
    };
    let (ci, cq, cqp) = (col(col_id)?, col(col_q)?, col(col_qp)?);
    let mut events = Vec::new();
    for (i, line) in lines {
        let cells = split_row(line, delim);
        let cell = |c: usize| cells.get(c).map(|s| s.trim()).unwrap_or("");
        let e = Event {
            id: cell(ci).to_string(),
            q_mm: parse_num(cell(cq), delim == ';', i + 1, col_q)?,
            qp_m3s: parse_num(cell(cqp), delim == ';', i + 1, col_qp)?,
        };
        if e.id.is_empty() {
            bail!("CSV line {}: column {col_id} is empty.", i + 1);
        }
        if events.iter().any(|x: &Event| x.id == e.id) {
            bail!("CSV line {}: event '{}' is listed twice.", i + 1, e.id);
        }
        events.push(e);
    }
    if events.is_empty() {
        bail!("The events CSV has no event rows.");
    }
    Ok(events)
}

/// Report of all events.
pub fn build_payload(a: &MusleArgs, f: &Factors, events: &[Event]) -> Value {
    let rows: Vec<Value> = events
        .iter()
        .map(|e| {
            let y = sediment_t(e, f);
            json!({ "event": e.id, "q_mm": e.q_mm, "qp_m3s": e.qp_m3s,
                "volume_m3": volume_m3(e.q_mm, f.area_ha),
                "sediment_t": y, "sediment_t_ha": y / f.area_ha })
        })
        .collect();
    let total: f64 = rows.iter().filter_map(|r| r["sediment_t"].as_f64()).sum();
    let (lo, hi) = CALIBRATION_HA;
    let warning = (f.area_ha < lo || f.area_ha > hi).then(|| {
        format!(
            "The catchment ({} ha) is outside the size range of Williams' calibration data (about {lo} to {hi} ha).",
            f.area_ha
        )
    });
    json!({
        "tool": "geokit hydro musle",
        "version": env!("CARGO_PKG_VERSION"),
        "method_source": METHOD_SOURCE,
        "equation": "Y = 11.8 x (10 x Q x A x qp)^0.56 x K_US x LS x C x P",
        "catchment": { "area_ha": f.area_ha, "k_given": a.k,
            "k_unit": match a.k_unit { KUnit::Us => "us", KUnit::Si => "si" },
            "k_us": f.k_us, "ls": f.ls, "c": f.c, "p": f.p },
        "events": rows,
        "total_sediment_t": total,
        "warning": warning,
        "notes": NOTES,
    })
}

fn render_csv(p: &Value) -> String {
    let mut s = String::from("EVENT,Q_MM,QP_M3S,VOLUME_M3,SEDIMENT_T,SEDIMENT_T_HA\n");
    for r in p["events"].as_array().into_iter().flatten() {
        s.push_str(&format!(
            "{},{},{},{},{},{}\n",
            super::rainfall_report::csv_field(r["event"].as_str().unwrap_or("")),
            r["q_mm"],
            r["qp_m3s"],
            r["volume_m3"],
            r["sediment_t"],
            r["sediment_t_ha"]
        ));
    }
    s
}

fn fmt(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map_or("-".into(), |x| format!("{:.*}", digits, x + 0.0))
}

fn render_markdown(p: &Value) -> String {
    let c = &p["catchment"];
    let mut md = String::from("# MUSLE Sediment Yield per Event (`geokit hydro musle`)\n\n");
    md.push_str(&format!(
        "- Equation: {}\n- Catchment: {} ha, K = {} ({}) -> K_US = {}, LS = {}, C = {}, P = {}\n- Source: {}\n\n",
        p["equation"].as_str().unwrap_or(""),
        c["area_ha"],
        c["k_given"],
        c["k_unit"].as_str().unwrap_or(""),
        fmt(&c["k_us"], 4),
        c["ls"],
        c["c"],
        c["p"],
        p["method_source"].as_str().unwrap_or("")
    ));
    if let Some(w) = p["warning"].as_str() {
        md.push_str(&format!("> **WARNING:** {w}\n\n"));
    }
    md.push_str(
        "| Event | Q (mm) | qp (m3/s) | V (m3) | Y (t) | Y (t/ha) |\n|---|---|---|---|---|---|\n",
    );
    for r in p["events"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            r["event"].as_str().unwrap_or(""),
            r["q_mm"],
            r["qp_m3s"],
            fmt(&r["volume_m3"], 1),
            fmt(&r["sediment_t"], 2),
            fmt(&r["sediment_t_ha"], 4)
        ));
    }
    md.push_str(&format!(
        "\nTotal: {} t\n\n## Notes\n\n",
        fmt(&p["total_sediment_t"], 2)
    ));
    for n in p["notes"].as_array().into_iter().flatten() {
        md.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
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
            .map(|e| out.join(format!("musle.{e}")))
            .collect(),
    }
}

fn write_outputs(out: &Path, inputs: &[&Path], p: &Value) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    let overwrite = crate::engine::overwrite_enabled();
    for f in &files {
        crate::gis::check_safe_output_path(f, inputs, overwrite)?;
    }
    for f in &files {
        if let Some(parent) = f.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let text = match f
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("csv") => render_csv(p),
            Some("md") => render_markdown(p),
            _ => serde_json::to_string_pretty(p)?,
        };
        fs::write(f, text).with_context(|| format!("Cannot write {}", f.display()))?;
    }
    Ok(files)
}

fn print(p: &Value) {
    if let Some(w) = p["warning"].as_str() {
        println!("WARNING: {w}");
    }
    for r in p["events"].as_array().into_iter().flatten() {
        println!(
            "{:<16} Q {:>8} mm  qp {:>8} m3/s  Y {:>12} t",
            r["event"].as_str().unwrap_or(""),
            r["q_mm"],
            r["qp_m3s"],
            fmt(&r["sediment_t"], 2)
        );
    }
    println!("Total: {} t", fmt(&p["total_sediment_t"], 2));
}

pub fn run(a: MusleArgs) -> Result<()> {
    let f = check_factors(&a)?;
    let events = match (&a.events, a.q_mm, a.qp) {
        (Some(path), _, _) => {
            crate::gis::validate_within_workspace_root(path)?;
            if !path.is_file() {
                bail!("Events CSV does not exist: {}", path.display());
            }
            let text = crate::gis::read_text_no_bom(path)?;
            parse_events(&text, &a.col_id, &a.col_q, &a.col_qp)?
        }
        (None, Some(q_mm), Some(qp)) => vec![Event {
            id: "event".into(),
            q_mm,
            qp_m3s: qp,
        }],
        _ => bail!("Give an events CSV, or --q-mm and --qp for one event."),
    };
    for e in &events {
        check_event(e)?;
    }
    let mut p = build_payload(&a, &f, &events);
    if let Some(out) = &a.out {
        let inputs: Vec<&Path> = a.events.iter().map(PathBuf::as_path).collect();
        let files = write_outputs(out, &inputs, &p)?;
        p["files"] = json!(files
            .iter()
            .map(|f| f.display().to_string())
            .collect::<Vec<_>>());
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&p)?);
    } else {
        print(&p);
    }
    Ok(())
}

#[cfg(test)]
#[path = "musle_tests.rs"]
mod tests;
