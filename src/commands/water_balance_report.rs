//! Runs `geokit hydro water-balance` and writes its CSV / Markdown / JSON reports.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::water_balance::{
    dependable_flow, dependable_flow_by_month, mock_unmet_ea, month_from_label, parse_monthly_csv,
    simulate_mock, simulate_tm, Columns, MockParams, MockRow, TmParams, TmRow,
};

pub const CATALOG_ID: &str =
    "water-balance-mock-tm (GeoKit parameter catalog, extracted 2026-12-02)";
pub const MOCK_SOURCE: &str = "Mock, F.J. (1973). Land Capability Appraisal Indonesia: Water Availability Appraisal. FAO/UNDP AGL:SF/INS 4, Basic Study No. 1, Bogor; Standar Perencanaan Irigasi KP-01 (Ditjen SDA, Kementerian PUPR)";
pub const TM_SOURCE: &str = "Thornthwaite, C.W. & Mather, J.R. (1957). Instructions and Tables for Computing Potential Evapotranspiration and the Water Balance. Publications in Climatology 10(3), Drexel Institute of Technology";
pub const DEPENDABLE_FLOW_NOTE: &str = "Q80/Q90 follow SNI 6738:2015 (flow-duration curve): flows ranked in descending order, Weibull P = m/(n+1) (Pasal 5), linear interpolation between ranks (Pasal 6.1.g, 6.2.g); null when P lies outside the record. summary.q80_m3s/q90_m3s use the continuous mode, all months together (Pasal 6.1); dependable_by_month ranks each calendar month across the years (discrete mode, Pasal 6.2). SNI 6738:2015 uses 80% for irrigation and 90% for raw water and hydropower (Pendahuluan); KP-01 (2013) sets irrigation dependable flow per half-month, which this monthly model does not give.";
/// SNI 6738:2015 Pasal 4.1a: at least 10 years of record for P <= 0.90.
pub const SNI_MIN_YEARS: usize = 10;
const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Mock,
    Thornthwaite,
}

pub struct WaterBalanceRun {
    pub input: PathBuf,
    pub method: Method,
    pub area_km2: Option<f64>,
    pub mock: MockParams,
    pub tm: TmParams,
    /// Parameters left at GeoKit's starting values (named for the report).
    pub defaulted: Vec<&'static str>,
    pub cols: Columns,
    pub out: Option<PathBuf>,
    pub json: bool,
    pub overwrite: bool,
}

pub fn run(cfg: &WaterBalanceRun) -> Result<()> {
    crate::gis::validate_within_workspace_root(&cfg.input)?;
    if !cfg.input.is_file() {
        bail!("Monthly CSV does not exist: {}", cfg.input.display());
    }
    let months = parse_monthly_csv(&crate::gis::read_text_no_bom(&cfg.input)?, &cfg.cols)?;
    let payload = match cfg.method {
        Method::Mock => {
            let Some(area) = cfg.area_km2 else {
                bail!("--area-km2 is required for --method mock (catchment area in km2).");
            };
            mock_payload(cfg, &simulate_mock(&months, &cfg.mock, area)?, area)
        }
        Method::Thornthwaite => tm_payload(cfg, &simulate_tm(&months, &cfg.tm)?),
    };

    let written = match &cfg.out {
        Some(out) => write_outputs(out, &cfg.input, &payload, cfg.overwrite)?,
        None => Vec::new(),
    };
    if cfg.json {
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print!("{}", summary_text(&payload));
        for p in &written {
            println!("OK Report -> {}", p.display());
        }
    }
    Ok(())
}

fn round(v: f64, dp: i32) -> f64 {
    let f = 10f64.powi(dp);
    (v * f).round() / f
}

fn mock_payload(cfg: &WaterBalanceRun, rows: &[MockRow], area: f64) -> Value {
    let sum = |f: fn(&MockRow) -> f64| round(rows.iter().map(f).sum::<f64>(), 3);
    let qs: Vec<f64> = rows.iter().map(|r| r.q_m3s).collect();
    let q_mean = qs.iter().sum::<f64>() / qs.len() as f64;
    let unmet = mock_unmet_ea(rows, cfg.mock.sm_init);
    let unmet_total: f64 = unmet.iter().map(|u| u.1).sum();
    let mut notes = vec![
        "m, SMC, i and k are catchment parameters: calibrate them against observed discharge when available (Mock 1973).".to_string(),
        "Q = TRO * A_km2 * 1000 / (days * 86400).".to_string(),
        DEPENDABLE_FLOW_NOTE.to_string(),
    ];
    let (by_month, month_notes) = dependable_by_month(rows);
    notes.extend(month_notes);
    if !unmet.is_empty() {
        let months: Vec<&str> = unmet.iter().map(|u| u.0.as_str()).collect();
        notes.push(format!(
            "Soil moisture ran out in {} month(s) ({}): the Mock formulas do not limit Ea by the water available, so {:.3} mm of Ea had no water to come from. Over the record P = Ea + dSM + dV + TRO - {:.3} mm.",
            unmet.len(),
            months.join(", "),
            unmet_total,
            unmet_total
        ));
    }
    json!({
        "tool": "geokit hydro water-balance",
        "version": env!("CARGO_PKG_VERSION"),
        "method": "mock",
        "input": cfg.input.display().to_string(),
        "area_km2": area,
        "parameters": {
            "m_pct": cfg.mock.m_pct, "smc_mm": cfg.mock.smc, "infiltration_i": cfg.mock.infiltration,
            "recession_k": cfg.mock.recession, "sm_init_mm": cfg.mock.sm_init, "v_init_mm": cfg.mock.v_init,
        },
        "summary": {
            "months": rows.len(),
            "total_p_mm": sum(|r| r.p_mm), "total_pet_mm": sum(|r| r.ep_mm), "total_ea_mm": sum(|r| r.ea_mm),
            "total_ws_mm": sum(|r| r.ws_mm), "total_bf_mm": sum(|r| r.bf_mm), "total_dro_mm": sum(|r| r.dro_mm),
            "total_tro_mm": sum(|r| r.tro_mm),
            "q_mean_m3s": round(q_mean, 4),
            "q80_m3s": dependable_flow(&qs, 80.0).map(|v| round(v, 4)),
            "q90_m3s": dependable_flow(&qs, 90.0).map(|v| round(v, 4)),
            "ea_unmet_mm": round(unmet_total, 3),
        },
        "dependable_by_month": by_month,
        "provenance": provenance(cfg, MOCK_SOURCE, notes),
        "months": rows,
    })
}

/// Q80/Q90 per calendar month (SNI 6738:2015 discrete mode) and the notes it needs.
fn dependable_by_month(rows: &[MockRow]) -> (Value, Vec<String>) {
    let mut notes = Vec::new();
    let unlabelled: Vec<&str> = rows
        .iter()
        .filter(|r| month_from_label(&r.month).is_none())
        .map(|r| r.month.as_str())
        .collect();
    if let Some(first) = unlabelled.first() {
        notes.push(format!(
            "Q80/Q90 per calendar month not computed: {} month label(s) name no calendar month (e.g. {first:?}); use labels such as 2020-01 or Jan.",
            unlabelled.len()
        ));
        return (Value::Null, notes);
    }
    let pairs: Vec<(usize, f64)> = rows
        .iter()
        .filter_map(|r| month_from_label(&r.month).map(|m| (m, r.q_m3s)))
        .collect();
    let by_month = dependable_flow_by_month(&pairs);
    let short: Vec<String> = by_month
        .iter()
        .filter(|d| d.years < SNI_MIN_YEARS)
        .map(|d| format!("{} ({})", MONTH_NAMES[d.month - 1], d.years))
        .collect();
    if !short.is_empty() {
        notes.push(format!(
            "SNI 6738:2015 Pasal 4.1a asks for at least {SNI_MIN_YEARS} years of record for Q80/Q90; fewer years for: {}.",
            short.join(", ")
        ));
    }
    let table: Vec<Value> = by_month
        .iter()
        .map(|d| {
            json!({
                "month": MONTH_NAMES[d.month - 1],
                "years": d.years,
                "q80_m3s": d.q80.map(|v| round(v, 4)),
                "q90_m3s": d.q90.map(|v| round(v, 4)),
            })
        })
        .collect();
    (Value::Array(table), notes)
}

fn tm_payload(cfg: &WaterBalanceRun, rows: &[TmRow]) -> Value {
    let sum = |f: fn(&TmRow) -> f64| round(rows.iter().map(f).sum::<f64>(), 4);
    json!({
        "tool": "geokit hydro water-balance",
        "version": env!("CARGO_PKG_VERSION"),
        "method": "thornthwaite",
        "input": cfg.input.display().to_string(),
        "parameters": { "whc_mm": cfg.tm.whc, "st_init_mm": cfg.tm.st_init },
        "summary": {
            "months": rows.len(),
            "total_p_mm": sum(|r| r.p_mm), "total_pe_mm": sum(|r| r.pe_mm), "total_ae_mm": sum(|r| r.ae_mm),
            "total_def_mm": sum(|r| r.def_mm), "total_sur_mm": sum(|r| r.sur_mm),
        },
        "provenance": provenance(cfg, TM_SOURCE, vec![
            "No discharge is computed: the Thornthwaite-Mather bookkeeping in the catalog ends at the surplus (SUR) and has no routing to river flow.".to_string(),
        ]),
        "months": rows,
    })
}

fn provenance(cfg: &WaterBalanceRun, source: &str, notes: Vec<String>) -> Value {
    let mut all = notes;
    if !cfg.defaulted.is_empty() {
        all.push(format!(
            "Left at GeoKit starting values (not calibrated): {}.",
            cfg.defaulted.join(", ")
        ));
    }
    json!({ "method_source": source, "catalog": CATALOG_ID, "notes": all })
}

fn fmt_opt(v: &Value) -> String {
    v.as_f64().map_or("n/a".to_string(), |x| format!("{x}"))
}

/// Short human summary for stdout.
fn summary_text(p: &Value) -> String {
    let s = &p["summary"];
    let mut t = format!(
        "Water balance ({}) over {} months\n",
        p["method"].as_str().unwrap_or(""),
        s["months"]
    );
    if p["method"] == "mock" {
        t.push_str(&format!(
            "  P {} mm | Ea {} mm | TRO {} mm\n  Q mean {} m3/s | Q80 {} m3/s | Q90 {} m3/s\n",
            s["total_p_mm"],
            s["total_ea_mm"],
            s["total_tro_mm"],
            s["q_mean_m3s"],
            fmt_opt(&s["q80_m3s"]),
            fmt_opt(&s["q90_m3s"])
        ));
        if let Some(months) = p["dependable_by_month"].as_array() {
            t.push_str("  Q80/Q90 per calendar month (m3/s):");
            for m in months {
                t.push_str(&format!(
                    " {} {}/{}",
                    m["month"].as_str().unwrap_or(""),
                    fmt_opt(&m["q80_m3s"]),
                    fmt_opt(&m["q90_m3s"])
                ));
            }
            t.push('\n');
        }
    } else {
        t.push_str(&format!(
            "  P {} mm | AE {} mm | DEF {} mm | SUR {} mm\n",
            s["total_p_mm"], s["total_ae_mm"], s["total_def_mm"], s["total_sur_mm"]
        ));
    }
    t
}

const MOCK_COLS: [&str; 14] = [
    "month",
    "days",
    "p_mm",
    "rain_days",
    "ep_mm",
    "ea_mm",
    "sm_mm",
    "ws_mm",
    "i_mm",
    "v_mm",
    "bf_mm",
    "dro_mm",
    "tro_mm",
    "q_m3s",
];
const TM_COLS: [&str; 9] = [
    "month", "p_mm", "pe_mm", "apwl_mm", "st_mm", "dst_mm", "ae_mm", "def_mm", "sur_mm",
];

fn columns_for(p: &Value) -> &'static [&'static str] {
    if p["method"] == "mock" {
        &MOCK_COLS
    } else {
        &TM_COLS
    }
}

fn cell_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n
            .as_f64()
            .map_or(n.to_string(), |x| format!("{}", round(x, 4))),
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

pub fn render_csv(p: &Value) -> String {
    let cols = columns_for(p);
    let mut out = cols
        .iter()
        .map(|c| c.to_uppercase())
        .collect::<Vec<_>>()
        .join(",");
    out.push('\n');
    for row in p["months"].as_array().into_iter().flatten() {
        let cells: Vec<String> = cols
            .iter()
            .map(|c| csv_cell(&cell_text(&row[*c])))
            .collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|")
}

pub fn render_markdown(p: &Value) -> String {
    let mut out = format!(
        "# Water balance — {}\n\nInput: `{}`  \nGeoKit {}\n\n## Summary\n\n| Item | Value |\n|---|---|\n",
        if p["method"] == "mock" { "F.J. Mock (1973)" } else { "Thornthwaite–Mather (1957)" },
        md_cell(p["input"].as_str().unwrap_or("")),
        p["version"].as_str().unwrap_or("")
    );
    for (k, v) in p["summary"].as_object().into_iter().flatten() {
        out.push_str(&format!("| {k} | {} |\n", fmt_cell_or_na(v)));
    }
    out.push_str("\n## Parameters\n\n| Parameter | Value |\n|---|---|\n");
    if let Some(a) = p.get("area_km2") {
        out.push_str(&format!("| area_km2 | {} |\n", cell_text(a)));
    }
    for (k, v) in p["parameters"].as_object().into_iter().flatten() {
        out.push_str(&format!("| {k} | {} |\n", cell_text(v)));
    }
    let cols = columns_for(p);
    out.push_str("\n## Monthly table\n\n| ");
    out.push_str(
        &cols
            .iter()
            .map(|c| c.to_uppercase())
            .collect::<Vec<_>>()
            .join(" | "),
    );
    out.push_str(" |\n|");
    out.push_str(&"---|".repeat(cols.len()));
    out.push('\n');
    for row in p["months"].as_array().into_iter().flatten() {
        let cells: Vec<String> = cols.iter().map(|c| md_cell(&cell_text(&row[*c]))).collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    if let Some(months) = p["dependable_by_month"].as_array() {
        out.push_str("\n## Dependable flow per calendar month (SNI 6738:2015, Pasal 6.2)\n\n| Month | Years | Q80 (m3/s) | Q90 (m3/s) |\n|---|---|---|---|\n");
        for m in months {
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                m["month"].as_str().unwrap_or(""),
                m["years"],
                fmt_cell_or_na(&m["q80_m3s"]),
                fmt_cell_or_na(&m["q90_m3s"])
            ));
        }
    }
    let prov = &p["provenance"];
    out.push_str(&format!(
        "\n## Provenance\n\n- Method: {}\n- Catalog: {}\n",
        prov["method_source"].as_str().unwrap_or(""),
        prov["catalog"].as_str().unwrap_or("")
    ));
    for n in prov["notes"].as_array().into_iter().flatten() {
        out.push_str(&format!("- {}\n", n.as_str().unwrap_or("")));
    }
    out
}

fn fmt_cell_or_na(v: &Value) -> String {
    if v.is_null() {
        "n/a".into()
    } else {
        cell_text(v)
    }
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
            .map(|e| out.join(format!("water_balance.{e}")))
            .collect(),
    }
}

fn write_outputs(out: &Path, input: &Path, p: &Value, overwrite: bool) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    // Check every target before creating anything (Safe Mode, workspace root).
    for f in &files {
        crate::gis::check_safe_output_path(f, &[input], overwrite)?;
    }
    for f in &files {
        if let Some(parent) = f.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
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
