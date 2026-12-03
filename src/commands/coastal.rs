//! `geokit coastal shoreline`: multi-date shoreline change after USGS DSAS, 100% native Rust.

use anyhow::{bail, Result};
use clap::{Subcommand, ValueEnum};
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::coastal_report::{self, ShorelineRun};
use super::shoreline_geom::{CastSide, IntersectRule};
use crate::gis::shp_projected::{read_lines_projected, MetricCrs, Pt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CastSideArg {
    /// Right of the baseline's vertex order (seaward when the baseline is drawn with the sea on the right)
    Right,
    /// Left of the baseline's vertex order
    Left,
    /// Both sides; distances are positive on the right, negative on the left
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IntersectRuleArg {
    /// Crossing nearest to the baseline
    Closest,
    /// Crossing farthest from the baseline
    Farthest,
}

#[derive(Debug, Subcommand)]
pub enum CoastalCommand {
    /// Shoreline change rates along transects (USGS DSAS: SCE, NSM, EPR, LRR, WLR) from 2+ dated shorelines in a projected CRS (metres)
    Shoreline {
        /// Onshore baseline polyline (.shp with .prj, or .geojson with a UTM/TM-3 "crs"), drawn so the sea is on the cast side
        #[arg(long)]
        baseline: PathBuf,
        /// Dated shorelines: "file:YYYY-MM-DD[:uncertainty_m],..." e.g. "s2000.shp:2000-06-15:5,s2020.shp:2020-08-10:2"
        #[arg(long, conflicts_with = "shorelines_dir")]
        shorelines: Option<String>,
        /// Folder of shoreline files (.shp/.geojson); each line's date comes from --date-field
        #[arg(long)]
        shorelines_dir: Option<PathBuf>,
        /// Date attribute for --shorelines-dir (YYYY-MM-DD, YYYY/MM/DD or YYYYMMDD)
        #[arg(long, default_value = "DATE")]
        date_field: String,
        /// Optional positional-uncertainty attribute (m) for --shorelines-dir
        #[arg(long)]
        unc_field: Option<String>,
        /// Spacing between transects along the baseline (m)
        #[arg(long)]
        spacing_m: f64,
        /// Transect length (m)
        #[arg(long)]
        length_m: f64,
        /// Side of the baseline to cast transects to
        #[arg(long, value_enum, default_value = "right")]
        cast_side: CastSideArg,
        /// Which crossing to use when a shoreline crosses a transect more than once
        #[arg(long, value_enum, default_value = "closest")]
        intersect_rule: IntersectRuleArg,
        /// Confidence level in percent for LCI/WCI (Student-t) and ECI (normal)
        #[arg(long, default_value_t = 95.0)]
        confidence: f64,
        /// Uncertainty (m) for shorelines given without one
        #[arg(long, default_value_t = 10.0)]
        default_unc_m: f64,
        /// Output folder: transects_stats.shp/.geojson, intersections.geojson, shoreline_summary.csv/.md
        #[arg(short, long)]
        out: PathBuf,
        /// Print the summary as JSON to stdout
        #[arg(long)]
        json: bool,
    },
}

/// All lines of one shoreline date.
#[derive(Debug, Clone)]
pub struct ShorelineSet {
    pub source: PathBuf,
    pub date: String,
    pub year: f64,
    pub unc_m: f64,
    pub unc_given: bool,
    pub parts: Vec<Vec<Pt>>,
}

pub fn run(cmd: CoastalCommand) -> Result<()> {
    let CoastalCommand::Shoreline {
        baseline,
        shorelines,
        shorelines_dir,
        date_field,
        unc_field,
        spacing_m,
        length_m,
        cast_side,
        intersect_rule,
        confidence,
        default_unc_m,
        out,
        json,
    } = cmd;
    for (name, v) in [
        ("--spacing-m", spacing_m),
        ("--length-m", length_m),
        ("--default-unc-m", default_unc_m),
    ] {
        if !(v.is_finite() && v > 0.0) {
            bail!("{name} must be > 0 (got {v}).");
        }
    }
    if !(confidence > 0.0 && confidence < 100.0) {
        bail!("--confidence must be between 0 and 100 percent (got {confidence}).");
    }
    crate::gis::validate_within_workspace_root(&baseline)?;
    let (base_feats, crs) = read_lines_projected(&baseline)?;
    let base_parts: Vec<Vec<Pt>> = base_feats.into_iter().flat_map(|f| f.parts).collect();
    if base_parts.is_empty() {
        bail!("Baseline {} has no lines.", baseline.display());
    }
    let sets = match (shorelines, shorelines_dir) {
        (Some(list), None) => sets_from_list(&list, default_unc_m, &crs)?,
        (None, Some(dir)) => {
            sets_from_dir(&dir, &date_field, unc_field.as_deref(), default_unc_m, &crs)?
        }
        _ => bail!("Give the dated shorelines with --shorelines or --shorelines-dir."),
    };
    let mut years: Vec<f64> = sets.iter().map(|s| s.year).collect();
    years.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    years.dedup();
    if years.len() < 2 {
        bail!(
            "Shoreline change needs at least 2 shorelines with different dates (got {}).",
            years.len()
        );
    }
    coastal_report::run(&ShorelineRun {
        baseline,
        base_parts,
        crs,
        sets,
        spacing_m,
        length_m,
        side: match cast_side {
            CastSideArg::Right => CastSide::Right,
            CastSideArg::Left => CastSide::Left,
            CastSideArg::Both => CastSide::Both,
        },
        rule: match intersect_rule {
            IntersectRuleArg::Closest => IntersectRule::Closest,
            IntersectRuleArg::Farthest => IntersectRule::Farthest,
        },
        confidence,
        default_unc_m,
        out,
        json,
        overwrite: crate::engine::overwrite_enabled(),
    })
}

/// Reads one shoreline file, checking the workspace root and that its CRS matches the baseline.
fn read_shoreline(
    path: &Path,
    crs: &MetricCrs,
) -> Result<Vec<crate::gis::shp_projected::LineFeature>> {
    crate::gis::validate_within_workspace_root(path)?;
    if !path.is_file() {
        bail!("Shoreline file does not exist: {}", path.display());
    }
    let (feats, c) = read_lines_projected(path)?;
    if c.key != crs.key {
        bail!(
            "{} is in {} but the baseline is in {}. Reproject all layers to the same CRS first.",
            path.display(),
            c.label,
            crs.label
        );
    }
    Ok(feats)
}

/// Parses "file:YYYY-MM-DD[:unc],..." (splitting from the right, so Windows drive letters work).
pub fn parse_shoreline_item(item: &str) -> Result<(PathBuf, String, Option<f64>)> {
    let item = item.trim();
    let bad = || {
        anyhow::anyhow!(
            "Invalid shoreline '{item}': use file:YYYY-MM-DD or file:YYYY-MM-DD:uncertainty_m."
        )
    };
    let (head, last) = item.rsplit_once(':').ok_or_else(bad)?;
    if decimal_year(last).is_some() {
        return Ok((PathBuf::from(head), last.to_string(), None));
    }
    let unc: f64 = last.trim().parse().map_err(|_| bad())?;
    let (path, date) = head.rsplit_once(':').ok_or_else(bad)?;
    if decimal_year(date).is_none() {
        return Err(bad());
    }
    if !(unc.is_finite() && unc > 0.0) {
        bail!("Shoreline '{item}': uncertainty must be > 0 m (got {unc}).");
    }
    Ok((PathBuf::from(path), date.to_string(), Some(unc)))
}

fn sets_from_list(list: &str, default_unc: f64, crs: &MetricCrs) -> Result<Vec<ShorelineSet>> {
    let mut sets = Vec::new();
    for item in list.split(',').filter(|s| !s.trim().is_empty()) {
        let (path, date, unc) = parse_shoreline_item(item)?;
        let feats = read_shoreline(&path, crs)?;
        let parts: Vec<Vec<Pt>> = feats.into_iter().flat_map(|f| f.parts).collect();
        if parts.is_empty() {
            bail!("Shoreline {} has no lines.", path.display());
        }
        sets.push(ShorelineSet {
            year: decimal_year(&date).ok_or_else(|| anyhow::anyhow!("Invalid date '{date}'."))?,
            source: path,
            date,
            unc_m: unc.unwrap_or(default_unc),
            unc_given: unc.is_some(),
            parts,
        });
    }
    Ok(sets)
}

fn attr_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => n.as_f64().map(|f| format!("{}", f as i64)),
        _ => None,
    }
}

fn sets_from_dir(
    dir: &Path,
    date_field: &str,
    unc_field: Option<&str>,
    default_unc: f64,
    crs: &MetricCrs,
) -> Result<Vec<ShorelineSet>> {
    crate::gis::validate_within_workspace_root(dir)?;
    if !dir.is_dir() {
        bail!("Shoreline folder does not exist: {}", dir.display());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("shp") || e.eq_ignore_ascii_case("geojson"))
        })
        .collect();
    files.sort();
    let mut sets: Vec<ShorelineSet> = Vec::new();
    for path in files {
        for f in read_shoreline(&path, crs)? {
            let field = |name: &str| {
                f.props
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.clone())
            };
            let Some(date) = field(date_field).as_ref().and_then(attr_text) else {
                bail!(
                    "{}: a line has no '{date_field}' date (use --date-field).",
                    path.display()
                );
            };
            let Some(year) = decimal_year(&date) else {
                bail!(
                    "{}: date '{date}' is not YYYY-MM-DD, YYYY/MM/DD or YYYYMMDD.",
                    path.display()
                );
            };
            let unc = match unc_field.map(field) {
                Some(Some(v)) => match v.as_f64() {
                    Some(u) if u > 0.0 => Some(u),
                    _ => bail!(
                        "{}: '{}' must be a number > 0 m.",
                        path.display(),
                        unc_field.unwrap_or("")
                    ),
                },
                _ => None,
            };
            let unc_m = unc.unwrap_or(default_unc);
            match sets
                .iter_mut()
                .find(|s| s.date == date && s.unc_m == unc_m && s.source == path)
            {
                Some(s) => s.parts.extend(f.parts),
                None => sets.push(ShorelineSet {
                    source: path.clone(),
                    date,
                    year,
                    unc_m,
                    unc_given: unc.is_some(),
                    parts: f.parts,
                }),
            }
        }
    }
    if sets.is_empty() {
        bail!("No shoreline lines found in {}.", dir.display());
    }
    Ok(sets)
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// Decimal year of a date: year + (day_of_year - 1) / days_in_year (`dsas_usgs.toml`).
/// Accepts YYYY-MM-DD, YYYY/MM/DD and YYYYMMDD; other orders are refused as ambiguous.
pub fn decimal_year(date: &str) -> Option<f64> {
    let d = date.trim();
    let (y, m, day) = if d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()) {
        (
            d[..4].parse().ok()?,
            d[4..6].parse().ok()?,
            d[6..].parse().ok()?,
        )
    } else {
        let sep = if d.contains('-') { '-' } else { '/' };
        let mut it = d.split(sep);
        let y: &str = it.next()?;
        let (m, day) = (it.next()?, it.next()?);
        if y.len() != 4 || it.next().is_some() {
            return None;
        }
        (y.parse().ok()?, m.parse().ok()?, day.parse().ok()?)
    };
    let (y, m, day): (i32, usize, u32) = (y, m, day);
    let mut days = [31u32, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if is_leap(y) {
        days[1] = 29;
    }
    if !(1..=12).contains(&m) || day < 1 || day > days[m - 1] {
        return None;
    }
    let doy: u32 = days[..m - 1].iter().sum::<u32>() + day;
    let len = if is_leap(y) { 366.0 } else { 365.0 };
    Some(y as f64 + (doy as f64 - 1.0) / len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_year_formats() {
        assert_eq!(decimal_year("2000-01-01"), Some(2000.0));
        assert_eq!(decimal_year("2020/01/01"), Some(2020.0));
        assert_eq!(decimal_year("20210101"), Some(2021.0));
        // 2020 is a leap year: 1 March is day 61.
        assert!((decimal_year("2020-03-01").unwrap() - (2020.0 + 60.0 / 366.0)).abs() < 1e-12);
        assert!((decimal_year("2019-12-31").unwrap() - (2019.0 + 364.0 / 365.0)).abs() < 1e-12);
        for bad in [
            "15/06/2000",
            "2000-13-01",
            "2001-02-29",
            "2000-6",
            "abc",
            "",
        ] {
            assert_eq!(decimal_year(bad), None, "{bad}");
        }
    }

    #[test]
    fn shoreline_items_split_from_the_right() {
        let (p, d, u) = parse_shoreline_item(r"D:\data\s2000.shp:2000-06-15:5.0").unwrap();
        assert_eq!(p, PathBuf::from(r"D:\data\s2000.shp"));
        assert_eq!((d.as_str(), u), ("2000-06-15", Some(5.0)));
        let (p, d, u) = parse_shoreline_item(" s2020.shp:2020-08-10 ").unwrap();
        assert_eq!(p, PathBuf::from("s2020.shp"));
        assert_eq!((d.as_str(), u), ("2020-08-10", None));
        assert!(parse_shoreline_item("s.shp").is_err());
        assert!(parse_shoreline_item("s.shp:15-06-2000").is_err());
        assert!(parse_shoreline_item("s.shp:2000-06-15:-1").is_err());
        assert!(parse_shoreline_item("s.shp:2000-06-15:abc").is_err());
    }
}
