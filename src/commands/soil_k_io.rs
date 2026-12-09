//! Input and output of `hydro soil-k`: soil samples from a CSV or the attribute table of a
//! shapefile; the output is the same file type with K_US and K_SI added, the original columns
//! and records left as they were.

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::soil_k::{
    check_soil, erodibility, sample_json, soil_of, wanted_columns, KMethod, KResult, Record, Soil,
    SoilKArgs, SOURCE,
};
use super::water_balance_csv::split_row;
use crate::gis::dbf_append::{append_numeric_columns, NumColumn};

const COL_US: &str = "K_US";
const COL_SI: &str = "K_SI";
const BOM: &str = "\u{feff}";
const SHP_SIDECARS: [&str; 4] = ["shp", "shx", "prj", "cpg"];
const CSV_DECIMALS: usize = 6;

enum Kind {
    Csv,
    Shp,
}

fn kind(p: &Path) -> Result<Kind> {
    match p
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("csv") => Ok(Kind::Csv),
        Some("shp") => Ok(Kind::Shp),
        _ => bail!("{}: give a .csv or a .shp.", p.display()),
    }
}

/// Parsed CSV: raw text pieces kept for the output.
struct CsvTable {
    bom: bool,
    newline: &'static str,
    delim: char,
    header_line: String,
    lines: Vec<String>,
    records: Vec<Record>,
    columns: Vec<String>,
}

fn read_csv(path: &Path) -> Result<CsvTable> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
    let bom = raw.starts_with(BOM);
    let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let text = raw.strip_prefix(BOM).unwrap_or(&raw);
    let mut it = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = it.next() else {
        bail!("The CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let columns: Vec<String> = split_row(header_line, delim)
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let (mut lines, mut records) = (Vec::new(), Vec::new());
    for (n, line) in it {
        let cells = split_row(line, delim);
        let props: Map<String, Value> = columns
            .iter()
            .zip(cells.iter())
            .map(|(h, c)| (h.clone(), Value::String(c.trim().to_string())))
            .collect();
        records.push(Record {
            label: format!("CSV line {}", n + 1),
            props,
            decimal_comma: delim == ';',
        });
        lines.push(line.to_string());
    }
    if records.is_empty() {
        bail!("The CSV has no rows.");
    }
    Ok(CsvTable {
        bom,
        newline,
        delim,
        header_line: header_line.to_string(),
        lines,
        records,
        columns,
    })
}

/// Records of the shapefile's table, one slot per physical record (None = deleted).
fn read_shp(path: &Path) -> Result<(Vec<Option<Record>>, Vec<String>)> {
    let dbf = path.with_extension("dbf");
    if !dbf.is_file() {
        bail!(
            "{} has no attribute table {}.",
            path.display(),
            dbf.display()
        );
    }
    let recs = crate::gis::shp::read_dbf_records_indexed(&dbf)?;
    let columns = recs
        .iter()
        .flatten()
        .next()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let records: Vec<Option<Record>> = recs
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            m.map(|props| Record {
                label: format!("Record {}", i + 1),
                props,
                decimal_comma: false,
            })
        })
        .collect();
    if records.iter().all(Option::is_none) {
        bail!("{} has no records.", dbf.display());
    }
    Ok((records, columns))
}

fn check_columns(a: &SoilKArgs, columns: &[String]) -> Result<()> {
    let missing: Vec<String> = wanted_columns(a)
        .into_iter()
        .filter(|w| !columns.iter().any(|c| c.eq_ignore_ascii_case(w)))
        .collect();
    if !missing.is_empty() {
        bail!(
            "Column(s) not found: {} (columns: {}).",
            missing.join(", "),
            columns.join(", ")
        );
    }
    if let Some(c) = columns
        .iter()
        .find(|c| c.eq_ignore_ascii_case(COL_US) || c.eq_ignore_ascii_case(COL_SI))
    {
        bail!("The input already has a column {c}; rename or remove it first.");
    }
    Ok(())
}

type Computed = (String, Soil, KResult);

fn compute(r: &Record, a: &SoilKArgs, warnings: &mut Vec<String>) -> Result<Computed> {
    let soil = soil_of(r, a)?;
    if let Some(w) = check_soil(&soil, &r.label)? {
        warnings.push(w);
    }
    let id = match &a.id_field {
        Some(f) => super::curve_number_report::prop_text(&r.props, f).unwrap_or_default(),
        None => r.label.clone(),
    };
    let k = erodibility(&soil, a.method);
    Ok((id, soil, k))
}

fn fmt_num(v: f64, decimal_comma: bool) -> String {
    let s = format!("{v:.CSV_DECIMALS$}");
    if decimal_comma {
        s.replace('.', ",")
    } else {
        s
    }
}

fn write_csv(t: &CsvTable, out: &Path, results: &[Computed]) -> Result<()> {
    let comma = t.delim == ';';
    let mut text = String::from(if t.bom { BOM } else { "" });
    text.push_str(&format!(
        "{}{d}{COL_US}{d}{COL_SI}{}",
        t.header_line,
        t.newline,
        d = t.delim
    ));
    for (line, (_, _, k)) in t.lines.iter().zip(results) {
        let (us, si) = (fmt_num(k.k_us, comma), fmt_num(k.k_si, comma));
        text.push_str(&format!("{line}{d}{us}{d}{si}{}", t.newline, d = t.delim));
    }
    fs::write(out, text).with_context(|| format!("Cannot write {}", out.display()))
}

fn write_shp(input: &Path, out: &Path, slots: &[Option<Computed>]) -> Result<()> {
    for ext in SHP_SIDECARS {
        let src = input.with_extension(ext);
        if src.is_file() {
            fs::copy(&src, out.with_extension(ext))
                .with_context(|| format!("Cannot copy {}", src.display()))?;
        }
    }
    let us: Vec<Option<f64>> = slots.iter().map(|s| s.as_ref().map(|c| c.2.k_us)).collect();
    let si: Vec<Option<f64>> = slots.iter().map(|s| s.as_ref().map(|c| c.2.k_si)).collect();
    append_numeric_columns(
        &input.with_extension("dbf"),
        &out.with_extension("dbf"),
        &[
            NumColumn {
                name: COL_US,
                values: &us,
            },
            NumColumn {
                name: COL_SI,
                values: &si,
            },
        ],
    )
}

fn check_out(input: &Path, out: &Path) -> Result<()> {
    let (ki, ko) = (kind(input)?, kind(out)?);
    if !matches!((ki, ko), (Kind::Csv, Kind::Csv) | (Kind::Shp, Kind::Shp)) {
        bail!(
            "--out must be the same file type as the input ({}).",
            input.display()
        );
    }
    let dbf = input.with_extension("dbf");
    let inputs: Vec<&Path> = vec![input, dbf.as_path()];
    crate::gis::check_safe_output_path(out, &inputs, crate::engine::overwrite_enabled())?;
    if let Some(parent) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn notes(a: &SoilKArgs, results: &[&Computed]) -> Vec<String> {
    let mut n = vec![format!(
        "K_US in US customary units (RUSLE2 Science Doc. footnote 36); K_SI = K_US x {} in t ha h / (ha MJ mm). Use the one that matches the unit of R.",
        super::soil_k::K_US_TO_SI
    )];
    let est = results.iter().filter(|c| c.2.vfs_estimated).count();
    if est > 0 {
        n.push(format!(
            "Very fine sand estimated from sand (Eq. 4.11) for {est} of {} samples.",
            results.len()
        ));
    }
    if a.orgc_field.is_some() {
        n.push("Organic matter = 1.72 x organic carbon (SWAT 2009 Theory, Eq. 4:1.1.4).".into());
    }
    let knee = results.iter().filter(|c| c.2.knee).count();
    if knee > 0 {
        n.push(format!(
            "k_t k_o + k_s was raised to 7 (Eq. 4.8) for {knee} samples."
        ));
    }
    n
}

fn payload(
    a: &SoilKArgs,
    results: &[&Computed],
    warnings: Vec<String>,
    files: Vec<PathBuf>,
) -> Value {
    json!({
        "method": match a.method { KMethod::Nomograph => "nomograph", KMethod::Rusle2 => "rusle2" },
        "source": SOURCE,
        "input": a.input.display().to_string(),
        "samples": results.iter().map(|c| sample_json(&c.0, &c.1, &c.2)).collect::<Vec<_>>(),
        "warnings": warnings,
        "notes": notes(a, results),
        "files": files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>(),
    })
}

fn print(p: &Value) {
    for s in p["samples"].as_array().into_iter().flatten() {
        println!(
            "{:<24} K_US {:>8.4}  K_SI {:>8.5}",
            s["id"].as_str().unwrap_or(""),
            s["k_us"].as_f64().unwrap_or(f64::NAN),
            s["k_si"].as_f64().unwrap_or(f64::NAN)
        );
    }
    for w in p["warnings"].as_array().into_iter().flatten() {
        println!("WARNING: {}", w.as_str().unwrap_or(""));
    }
    for n in p["notes"].as_array().into_iter().flatten() {
        println!("Note: {}", n.as_str().unwrap_or(""));
    }
    for f in p["files"].as_array().into_iter().flatten() {
        println!("OK Output -> {}", f.as_str().unwrap_or(""));
    }
}

pub fn run(a: SoilKArgs) -> Result<()> {
    crate::gis::validate_within_workspace_root(&a.input)?;
    if !a.input.is_file() {
        bail!("Input does not exist: {}", a.input.display());
    }
    if let Some(out) = &a.out {
        check_out(&a.input, out)?;
    }
    let mut warnings = Vec::new();
    let mut files = Vec::new();
    let p = match kind(&a.input)? {
        Kind::Csv => {
            let t = read_csv(&a.input)?;
            check_columns(&a, &t.columns)?;
            let results = t
                .records
                .iter()
                .map(|r| compute(r, &a, &mut warnings))
                .collect::<Result<Vec<_>>>()?;
            if let Some(out) = &a.out {
                write_csv(&t, out, &results)?;
                files.push(out.clone());
            }
            payload(&a, &results.iter().collect::<Vec<_>>(), warnings, files)
        }
        Kind::Shp => {
            let (records, columns) = read_shp(&a.input)?;
            check_columns(&a, &columns)?;
            let slots = records
                .iter()
                .map(|r| {
                    r.as_ref()
                        .map(|r| compute(r, &a, &mut warnings))
                        .transpose()
                })
                .collect::<Result<Vec<_>>>()?;
            if let Some(out) = &a.out {
                write_shp(&a.input, out, &slots)?;
                files.push(out.clone());
            }
            payload(
                &a,
                &slots.iter().flatten().collect::<Vec<_>>(),
                warnings,
                files,
            )
        }
    };
    if a.json {
        println!("{}", serde_json::to_string_pretty(&p)?);
    } else {
        print(&p);
    }
    Ok(())
}
