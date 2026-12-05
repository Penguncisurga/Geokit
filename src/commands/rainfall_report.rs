//! Runs `geokit hydro rainfall`: reads the station table, stations and area, computes
//! Thiessen weights and the areal series, and writes the CSV / Markdown / JSON reports.

use anyhow::{bail, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::rainfall::{
    areal_mean, quadrant_estimate, thiessen_grid_weights, GridWeights, Station, FILL_NOTE,
    METHOD_SOURCE,
};
use super::water_balance_csv::{parse_num, split_row};
use crate::gis::shp_projected::MetricCrs;
use crate::gis::vector_read::{read_points_projected, read_polygon_rings};

/// Rows listed in the Markdown report before it points to the CSV.
const MD_MAX_ROWS: usize = 200;

/// How missing station values are estimated (`--fill`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FillMethod {
    /// NWS quadrant estimate: closest station with data per quadrant, weight 1/d^2
    NwsQuadrant,
}

/// Flags of `hydro rainfall`.
#[derive(Debug, Args)]
pub struct RainfallArgs {
    /// Station rainfall CSV (',' or ';' separated; UTF-8 BOM ok): a date column and one column per station, named by the station ID. An empty cell is missing
    input: PathBuf,
    /// Rain gauges: point .shp / .geojson in a projected metric CRS (the same as --catchment)
    #[arg(long)]
    stations: PathBuf,
    /// Station attribute holding the ID used as the CSV column name
    #[arg(long)]
    id_field: String,
    /// Catchment: polygon .shp / .geojson in a projected metric CRS
    #[arg(long)]
    catchment: PathBuf,
    /// Grid spacing in metres for the Thiessen grid-point weights (required: no default)
    #[arg(long)]
    cell: f64,
    /// Estimate missing station values (flagged in the report); without it a row with a missing station is left empty
    #[arg(long, value_enum)]
    fill: Option<FillMethod>,
    /// Station attribute with the station characteristic (NWS p. -3): scales each estimate by N_target / N_i
    #[arg(long, requires = "fill")]
    characteristic_field: Option<String>,
    /// Extra cell values that mean "missing", comma-separated (e.g. the codes your data source uses). Empty cells are always missing
    #[arg(long, value_delimiter = ',')]
    na: Vec<String>,
    /// Date column of the CSV
    #[arg(long, default_value = "DATE")]
    col_date: String,
    /// Report output: .csv (areal series), .md or .json file, or a folder (writes all reports)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

/// Station rainfall table: dates, station IDs in column order, values (None = missing).
pub struct RainTable {
    pub dates: Vec<String>,
    pub ids: Vec<String>,
    pub values: Vec<Vec<Option<f64>>>,
}

/// Parses the station CSV. `na` lists extra cell texts that mean missing.
pub fn parse_rain_csv(text: &str, col_date: &str, na: &[String]) -> Result<RainTable> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The rainfall CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let header = split_row(header_line, delim);
    let Some(date_idx) = header
        .iter()
        .position(|h| h.eq_ignore_ascii_case(col_date.trim()))
    else {
        bail!(
            "Column '{col_date}' not found in the CSV header ({}). Rename it or pass --col-date.",
            header.join(", ")
        );
    };
    let cols: Vec<(usize, String)> = header
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != date_idx)
        .map(|(i, h)| (i, h.clone()))
        .collect();
    if cols.is_empty() {
        bail!("The rainfall CSV has no station columns.");
    }
    let (mut dates, mut values) = (Vec::new(), Vec::new());
    for (i, line) in lines {
        let cells = split_row(line, delim);
        let cell = |idx: usize| cells.get(idx).map(String::as_str).unwrap_or("");
        let mut row = Vec::with_capacity(cols.len());
        for (idx, name) in &cols {
            let raw = cell(*idx);
            if raw.is_empty() || na.iter().any(|n| n.trim() == raw) {
                row.push(None);
                continue;
            }
            let v = parse_num(raw, delim == ';', i + 1, name)?;
            if v < 0.0 {
                bail!("CSV line {}, column {name}: rainfall {v} is below 0. Mark missing values as empty cells or pass their code with --na.", i + 1);
            }
            row.push(Some(v));
        }
        dates.push(cell(date_idx).to_string());
        values.push(row);
    }
    if dates.is_empty() {
        bail!("The rainfall CSV has a header but no data rows.");
    }
    Ok(RainTable {
        dates,
        ids: cols.into_iter().map(|(_, h)| h).collect(),
        values,
    })
}

fn prop_text(props: &Map<String, Value>, field: &str) -> Option<String> {
    let (_, v) = props.iter().find(|(k, _)| k.eq_ignore_ascii_case(field))?;
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        }),
        _ => None,
    }
}

/// Stations in CSV column order, after checking IDs, columns and the CRS.
fn load_stations(args: &RainfallArgs, table: &RainTable) -> Result<(Vec<Station>, MetricCrs)> {
    let (feats, crs) = read_points_projected(&args.stations)?;
    let mut by_id: Vec<Station> = Vec::new();
    for f in &feats {
        let Some(id) = prop_text(&f.props, &args.id_field) else {
            bail!(
                "A station in {} has no value in field '{}'.",
                args.stations.display(),
                args.id_field
            );
        };
        if by_id.iter().any(|s| s.id == id) {
            bail!(
                "Station ID '{id}' appears more than once in {}.",
                args.stations.display()
            );
        }
        let characteristic = match &args.characteristic_field {
            None => None,
            Some(field) => match prop_text(&f.props, field).and_then(|t| t.parse::<f64>().ok()) {
                Some(v) if v > 0.0 => Some(v),
                _ => bail!("Station '{id}': field '{field}' must be a number > 0."),
            },
        };
        by_id.push(Station {
            id,
            pt: f.pt,
            characteristic,
        });
    }
    let unknown: Vec<&str> = table
        .ids
        .iter()
        .filter(|c| !by_id.iter().any(|s| &s.id == *c))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        bail!(
            "CSV columns with no station of that '{}' in {}: {}.",
            args.id_field,
            args.stations.display(),
            unknown.join(", ")
        );
    }
    let absent: Vec<&str> = by_id
        .iter()
        .filter(|s| !table.ids.contains(&s.id))
        .map(|s| s.id.as_str())
        .collect();
    if !absent.is_empty() {
        bail!(
            "Stations with no column in the CSV: {}. Add the column (empty cells are missing values) or remove the station.",
            absent.join(", ")
        );
    }
    let ordered = table
        .ids
        .iter()
        .filter_map(|c| by_id.iter().find(|s| &s.id == c).cloned())
        .collect();
    Ok((ordered, crs))
}

pub fn run(args: RainfallArgs) -> Result<()> {
    for p in [&args.input, &args.stations, &args.catchment] {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.is_file() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    let table = parse_rain_csv(
        &crate::gis::read_text_no_bom(&args.input)?,
        &args.col_date,
        &args.na,
    )?;
    let (stations, st_crs) = load_stations(&args, &table)?;
    let (area, area_crs) = read_polygon_rings(&args.catchment)?;
    if st_crs.key != area_crs.key {
        bail!(
            "Stations are in {} but the catchment is in {}. Reproject one of them with `geokit gp project`.",
            st_crs.label,
            area_crs.label
        );
    }
    let gw = thiessen_grid_weights(&stations, &area, args.cell)?;
    let half = thiessen_grid_weights(&stations, &area, args.cell / 2.0).ok();
    let payload = build_payload(&args, &table, &stations, &gw, half.as_ref(), &st_crs.label)?;

    let written = match &args.out {
        Some(out) => write_outputs(out, &args, &payload)?,
        None => Vec::new(),
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print!("{}", render_markdown(&payload, false));
        for f in &written {
            println!("Wrote {}", f.display());
        }
    }
    Ok(())
}

fn build_payload(
    args: &RainfallArgs,
    table: &RainTable,
    stations: &[Station],
    gw: &GridWeights,
    half: Option<&GridWeights>,
    crs_label: &str,
) -> Result<Value> {
    let w = gw.weights();
    let half_w = half.map(GridWeights::weights);
    let max_change = half_w.as_ref().map(|hw| {
        w.iter()
            .zip(hw)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max)
    });
    let weights: Vec<Value> = stations
        .iter()
        .enumerate()
        .map(|(i, s)| {
            json!({ "station": s.id, "x": s.pt[0], "y": s.pt[1], "grid_points": gw.counts[i],
                    "weight": w[i], "weight_half_cell": half_w.as_ref().map(|h| h[i]) })
        })
        .collect();

    let (mut rows, mut filled) = (Vec::new(), Vec::new());
    for (date, orig) in table.dates.iter().zip(&table.values) {
        let mut vals = orig.clone();
        let mut row_filled = Vec::new();
        if args.fill.is_some() {
            let known: Vec<(&Station, f64)> = stations
                .iter()
                .zip(orig)
                .filter_map(|(s, v)| v.map(|v| (s, v)))
                .collect();
            for (i, s) in stations.iter().enumerate() {
                if orig[i].is_some() || w[i] == 0.0 {
                    continue;
                }
                let est = quadrant_estimate(s, &known, args.characteristic_field.is_some())?;
                if let Some((v, refs)) = est {
                    vals[i] = Some(v);
                    row_filled.push(s.id.clone());
                    filled.push(json!({ "date": date, "station": s.id, "value_mm": v,
                        "method": "nws-quadrant", "characteristic": args.characteristic_field.is_some(),
                        "references": refs.iter().map(|r| json!({ "station": r.id, "quadrant": r.quadrant,
                            "distance_m": r.distance_m, "value_mm": r.value_mm })).collect::<Vec<_>>() }));
                }
            }
        }
        let missing: Vec<&str> = stations
            .iter()
            .zip(&vals)
            .enumerate()
            .filter(|(i, (_, v))| w[*i] > 0.0 && v.is_none())
            .map(|(_, (s, _))| s.id.as_str())
            .collect();
        rows.push(json!({ "date": date, "p_mm": areal_mean(&w, &vals),
            "filled": row_filled, "missing": missing }));
    }
    let complete = rows.iter().filter(|r| !r["p_mm"].is_null()).count();
    Ok(json!({
        "tool": "geokit hydro rainfall",
        "method": "thiessen-grid-points",
        "method_source": METHOD_SOURCE,
        "inputs": { "rainfall": args.input.display().to_string(),
            "stations": args.stations.display().to_string(),
            "catchment": args.catchment.display().to_string(), "crs": crs_label },
        "grid": { "cell_m": gw.cell_m, "points": gw.points,
            "half_cell_points": half.map(|h| h.points), "max_weight_change_half_cell": max_change,
            "note": "Grid points at cell centres over the catchment's extent; each point inside goes to its nearest station (the first in CSV column order on a tie). weight_half_cell repeats the count at cell/2: a large max_weight_change_half_cell means the grid is too coarse." },
        "fill": { "method": args.fill.map(|_| "nws-quadrant"),
            "characteristic_field": args.characteristic_field, "na_codes": args.na,
            "note": if args.fill.is_some() { FILL_NOTE } else { "No filling: a row where a station with weight > 0 is missing has no areal value (p_mm null)." } },
        "weights": weights,
        "summary": { "rows": rows.len(), "rows_with_value": complete,
            "rows_without_value": rows.len() - complete, "values_filled": filled.len() },
        "rows": rows,
        "filled": filled,
    }))
}

fn num(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map(|f| format!("{f:.digits$}"))
        .unwrap_or_else(|| "n/a".into())
}

fn render_areal_csv(p: &Value) -> String {
    let mut s = String::from("DATE,P_MM,FILLED,MISSING\n");
    for r in p["rows"].as_array().into_iter().flatten() {
        let list = |k: &str| {
            r[k].as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default()
        };
        let pv = r["p_mm"]
            .as_f64()
            .map(|v| format!("{v:.3}"))
            .unwrap_or_default();
        s += &format!(
            "{},{pv},{},{}\n",
            csv_field(r["date"].as_str().unwrap_or("")),
            list("filled"),
            list("missing")
        );
    }
    s
}

fn render_weights_csv(p: &Value) -> String {
    let mut s = String::from("STATION,X,Y,GRID_POINTS,WEIGHT,WEIGHT_HALF_CELL\n");
    for w in p["weights"].as_array().into_iter().flatten() {
        s += &format!(
            "{},{},{},{},{:.6},{}\n",
            csv_field(w["station"].as_str().unwrap_or("")),
            w["x"],
            w["y"],
            w["grid_points"],
            w["weight"].as_f64().unwrap_or(0.0),
            w["weight_half_cell"]
                .as_f64()
                .map(|v| format!("{v:.6}"))
                .unwrap_or_default()
        );
    }
    s
}

fn render_filled_csv(p: &Value) -> String {
    let mut s = String::from("DATE,STATION,VALUE_MM,METHOD,REFERENCES\n");
    for f in p["filled"].as_array().into_iter().flatten() {
        let refs: Vec<String> = f["references"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                format!(
                    "{}(Q{} {:.0} m {})",
                    r["station"].as_str().unwrap_or(""),
                    r["quadrant"],
                    r["distance_m"].as_f64().unwrap_or(0.0),
                    r["value_mm"]
                )
            })
            .collect();
        s += &format!(
            "{},{},{:.3},{},{}\n",
            csv_field(f["date"].as_str().unwrap_or("")),
            csv_field(f["station"].as_str().unwrap_or("")),
            f["value_mm"].as_f64().unwrap_or(0.0),
            f["method"].as_str().unwrap_or(""),
            csv_field(&refs.join(" "))
        );
    }
    s
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Markdown report; `full` adds the fill list and rows without a value (capped).
fn render_markdown(p: &Value, full: bool) -> String {
    let g = &p["grid"];
    let sm = &p["summary"];
    let mut s = format!(
        "# Areal rainfall (Thiessen, grid points)\n\n- Rainfall: `{}`\n- Stations: `{}` · Catchment: `{}` · CRS: {}\n- Grid: {} m, {} points inside · at {} m: max weight change {}\n- Rows: {} · with a value: {} · without: {} · values filled: {}\n\n",
        p["inputs"]["rainfall"].as_str().unwrap_or(""),
        p["inputs"]["stations"].as_str().unwrap_or(""),
        p["inputs"]["catchment"].as_str().unwrap_or(""),
        p["inputs"]["crs"].as_str().unwrap_or(""),
        g["cell_m"], g["points"],
        g["cell_m"].as_f64().unwrap_or(0.0) / 2.0,
        num(&g["max_weight_change_half_cell"], 4),
        sm["rows"], sm["rows_with_value"], sm["rows_without_value"], sm["values_filled"],
    );
    s += "| Station | Grid points | Weight | Weight at cell/2 |\n|---|---:|---:|---:|\n";
    for w in p["weights"].as_array().into_iter().flatten() {
        s += &format!(
            "| {} | {} | {} | {} |\n",
            w["station"].as_str().unwrap_or(""),
            w["grid_points"],
            num(&w["weight"], 4),
            num(&w["weight_half_cell"], 4)
        );
    }
    if full {
        s += &format!(
            "\n## Filled values\n\n{}\n\n",
            p["fill"]["note"].as_str().unwrap_or("")
        );
        let filled = p["filled"].as_array().cloned().unwrap_or_default();
        if filled.is_empty() {
            s += "None.\n";
        } else {
            s += "| Date | Station | Value (mm) | References |\n|---|---|---:|---|\n";
            for f in filled.iter().take(MD_MAX_ROWS) {
                let refs: Vec<String> = f["references"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| {
                        format!(
                            "{} (Q{}, {:.0} m)",
                            r["station"].as_str().unwrap_or(""),
                            r["quadrant"],
                            r["distance_m"].as_f64().unwrap_or(0.0)
                        )
                    })
                    .collect();
                s += &format!(
                    "| {} | {} | {} | {} |\n",
                    f["date"].as_str().unwrap_or(""),
                    f["station"].as_str().unwrap_or(""),
                    num(&f["value_mm"], 3),
                    refs.join(", ")
                );
            }
            if filled.len() > MD_MAX_ROWS {
                s += &format!(
                    "\n{} more in rainfall_filled.csv.\n",
                    filled.len() - MD_MAX_ROWS
                );
            }
        }
        let gaps: Vec<&Value> = p["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["p_mm"].is_null())
            .collect();
        s += "\n## Rows without a value\n\n";
        if gaps.is_empty() {
            s += "None.\n";
        }
        for r in gaps.iter().take(MD_MAX_ROWS) {
            let miss: Vec<&str> = r["missing"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            s += &format!(
                "- {}: missing {}\n",
                r["date"].as_str().unwrap_or(""),
                miss.join(", ")
            );
        }
        if gaps.len() > MD_MAX_ROWS {
            s += &format!(
                "\n{} more in rainfall_areal.csv.\n",
                gaps.len() - MD_MAX_ROWS
            );
        }
        s += &format!(
            "\n## Method\n\n{}\n\n{}\n",
            p["method_source"].as_str().unwrap_or(""),
            g["note"].as_str().unwrap_or("")
        );
    }
    s
}

/// `--out` is a .csv / .md / .json file, or a folder that receives every report.
fn output_files(out: &Path) -> Vec<PathBuf> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("csv" | "md" | "json") => vec![out.to_path_buf()],
        _ => [
            "rainfall_areal.csv",
            "rainfall_weights.csv",
            "rainfall_filled.csv",
            "rainfall.md",
            "rainfall.json",
        ]
        .iter()
        .map(|f| out.join(f))
        .collect(),
    }
}

fn write_outputs(out: &Path, args: &RainfallArgs, p: &Value) -> Result<Vec<PathBuf>> {
    let files = output_files(out);
    let inputs = [
        args.input.as_path(),
        args.stations.as_path(),
        args.catchment.as_path(),
    ];
    let overwrite = crate::engine::overwrite_enabled();
    // Check every target before creating anything (Safe Mode, workspace root).
    for f in &files {
        crate::gis::check_safe_output_path(f, &inputs, overwrite)?;
    }
    for f in &files {
        if let Some(parent) = f.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let text = match name {
            "rainfall_weights.csv" => render_weights_csv(p),
            "rainfall_filled.csv" => render_filled_csv(p),
            n if n.to_ascii_lowercase().ends_with(".csv") => render_areal_csv(p),
            n if n.to_ascii_lowercase().ends_with(".md") => render_markdown(p, true),
            _ => serde_json::to_string_pretty(p)?,
        };
        fs::write(f, text)?;
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rain_csv_reads_missing_codes_and_both_separators() {
        let t = parse_rain_csv(
            "DATE,S1,S2\n2024-01,10,\n2024-02,9999,3.5\n",
            "DATE",
            &["9999".into()],
        )
        .unwrap();
        assert_eq!(t.ids, vec!["S1", "S2"]);
        assert_eq!(
            t.values,
            vec![vec![Some(10.0), None], vec![None, Some(3.5)]]
        );
        let t = parse_rain_csv("\u{feff}Tanggal;A;B\n1;2,5;0\n", "tanggal", &[]).unwrap();
        assert_eq!(t.values, vec![vec![Some(2.5), Some(0.0)]]);
        assert!(parse_rain_csv("DATE,S1\n1,-1\n", "DATE", &[]).is_err());
        assert!(parse_rain_csv("WHEN,S1\n1,2\n", "DATE", &[]).is_err());
        assert!(parse_rain_csv("DATE,S1\n1,abc\n", "DATE", &[]).is_err());
    }

    #[test]
    fn station_ids_from_text_and_numbers() {
        let mut m = Map::new();
        m.insert("Kode".into(), json!(12.0));
        assert_eq!(prop_text(&m, "KODE").as_deref(), Some("12"));
        m.insert("Kode".into(), json!(" STA-1 "));
        assert_eq!(prop_text(&m, "kode").as_deref(), Some("STA-1"));
    }
}
