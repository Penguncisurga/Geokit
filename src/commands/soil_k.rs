//! `geokit hydro soil-k`: soil erodibility K from texture by the standard and the RUSLE2
//! modified soil erodibility nomographs (Foster et al. 2008, RUSLE2 Science Documentation,
//! Sec. 4.1-4.2, Eqs. 4.1-4.11), native. K is computed in US customary units (footnote 36)
//! and also given in SI (x 0.1317).

use anyhow::{bail, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

pub use super::musle::K_US_TO_SI;

/// Organic matter per organic carbon, % (Neitsch et al. 2011, SWAT 2009 Theory, Eq. 4:1.1.4).
pub const OM_PER_ORGC: f64 = 1.72;
/// Silt + very fine sand above which the texture curve bends (Eqs. 4.3-4.5).
pub const SILT_VFS_BEND: f64 = 68.0;
/// Knee of the structure subfactor: k_t k_o + k_s is not taken below 7 (Eq. 4.8).
pub const KNEE: f64 = 7.0;
/// Sand + silt + clay may differ from 100 by this many points before a warning (GeoKit choice).
pub const TEXTURE_SUM_TOLERANCE: f64 = 1.0;
pub const STRUCTURE_CLASSES: (u8, u8) = (1, 4);
pub const PERMEABILITY_CLASSES: (u8, u8) = (1, 6);

pub const SOURCE: &str = "Foster, G.R. et al. (2008). RUSLE2 Science Documentation, USDA-ARS, Sec. 4.1-4.2, pp. 91-96, Eqs. 4.1-4.11 (standard nomograph after Wischmeier et al. 1971; RUSLE2 modified structure subfactor Eq. 4.10). K in US customary units; K_SI = K_US x 0.1317. Organic matter from organic carbon: OM = 1.72 orgC (Neitsch et al. 2011, SWAT 2009 Theory, Eq. 4:1.1.4).";

/// Which nomograph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KMethod {
    /// Standard soil erodibility nomograph (Eqs. 4.1-4.9)
    Nomograph,
    /// RUSLE2 modified nomograph: structure subfactor 3.25 (2 - S_s) (Eq. 4.10)
    Rusle2,
}

/// Flags of `hydro soil-k`.
#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("organic").required(true).args(["om_field", "orgc_field"])))]
#[command(group(clap::ArgGroup::new("struct_src").required(true).args(["structure", "structure_field"])))]
#[command(group(clap::ArgGroup::new("perm_src").required(true).args(["permeability", "permeability_field"])))]
pub struct SoilKArgs {
    /// Soil samples: a .csv (',' or ';', UTF-8 BOM ok) or soil polygons .shp; percentages of the whole soil
    pub input: PathBuf,
    /// Nomograph: nomograph (standard, Eqs. 4.1-4.9) or rusle2 (modified structure subfactor, Eq. 4.10). Required: no default
    #[arg(long, value_enum)]
    pub method: KMethod,
    /// Column with sand, % (0.05-2 mm)
    #[arg(long, default_value = "SAND")]
    pub sand_field: String,
    /// Column with silt, % (0.002-0.05 mm)
    #[arg(long, default_value = "SILT")]
    pub silt_field: String,
    /// Column with clay, % (< 0.002 mm)
    #[arg(long, default_value = "CLAY")]
    pub clay_field: String,
    /// Column with very fine sand, % of the whole soil (0.05-0.1 mm); without it P_vfs is estimated from sand (Eq. 4.11)
    #[arg(long)]
    pub vfs_field: Option<String>,
    /// Column with inherent organic matter, %
    #[arg(long)]
    pub om_field: Option<String>,
    /// Column with organic carbon (C-organik), %; organic matter = 1.72 x C (SWAT Eq. 4:1.1.4)
    #[arg(long)]
    pub orgc_field: Option<String>,
    /// Soil structure class for every sample: 1 very fine granular, 2 fine granular, 3 medium or coarse granular, 4 blocky, platy or massive
    #[arg(long)]
    pub structure: Option<u8>,
    /// Column with the soil structure class (1-4)
    #[arg(long)]
    pub structure_field: Option<String>,
    /// Profile permeability class for every sample: 1 rapid, 2 moderate to rapid, 3 moderate, 4 slow to moderate, 5 slow, 6 very slow
    #[arg(long)]
    pub permeability: Option<u8>,
    /// Column with the profile permeability class (1-6)
    #[arg(long)]
    pub permeability_field: Option<String>,
    /// Column naming each sample in the summary (default: line or record number)
    #[arg(long)]
    pub id_field: Option<String>,
    /// Output of the same type as the input (.csv or .shp) with K_US and K_SI added
    #[arg(short, long)]
    pub out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    pub json: bool,
}

/// One soil sample, percentages of the whole soil.
#[derive(Debug, Clone, PartialEq)]
pub struct Soil {
    pub sand: f64,
    pub silt: f64,
    pub clay: f64,
    /// Measured very fine sand, if any.
    pub vfs: Option<f64>,
    pub om: f64,
    pub structure: u8,
    pub permeability: u8,
}

/// K and its subfactors.
#[derive(Debug, Clone, PartialEq)]
pub struct KResult {
    pub vfs: f64,
    pub vfs_estimated: bool,
    pub k_tb: f64,
    pub k_t: f64,
    pub k_o: f64,
    pub k_s: f64,
    pub k_p: f64,
    /// Eq. 4.8 raised k_t k_o + k_s to 7.
    pub knee: bool,
    pub k_us: f64,
    pub k_si: f64,
}

/// Very fine sand from sand, % (Eq. 4.11).
pub fn vfs_from_sand(sand: f64) -> f64 {
    (0.74 - 0.62 * sand / 100.0) * sand
}

fn base_texture(silt_vfs: f64, clay: f64) -> f64 {
    2.1 * (silt_vfs * (100.0 - clay)).powf(1.14) / 10000.0
}

/// (k_tb, k_t): texture subfactor (Eqs. 4.2-4.5).
pub fn texture_subfactor(silt_vfs: f64, clay: f64) -> (f64, f64) {
    let k_tb = base_texture(silt_vfs, clay);
    if silt_vfs <= SILT_VFS_BEND {
        return (k_tb, k_tb);
    }
    let k_t68 = base_texture(SILT_VFS_BEND, clay);
    (k_tb, k_tb - 0.67 * (k_tb - k_t68).powf(0.82))
}

/// K of one sample (Eqs. 4.1-4.11).
pub fn erodibility(s: &Soil, method: KMethod) -> KResult {
    let (vfs, vfs_estimated) = match s.vfs {
        Some(v) => (v, false),
        None => (vfs_from_sand(s.sand), true),
    };
    let (k_tb, k_t) = texture_subfactor(s.silt + vfs, s.clay);
    let k_o = 12.0 - s.om;
    let ss = f64::from(s.structure);
    let k_s = match method {
        KMethod::Nomograph => 3.25 * (ss - 2.0),
        KMethod::Rusle2 => 3.25 * (2.0 - ss),
    };
    let k_p = 2.5 * (f64::from(s.permeability) - 3.0);
    let raw = k_t * k_o + k_s;
    let k_us = (raw.max(KNEE) + k_p) / 100.0;
    KResult {
        vfs,
        vfs_estimated,
        k_tb,
        k_t,
        k_o,
        k_s,
        k_p,
        knee: raw < KNEE,
        k_us,
        k_si: k_us * K_US_TO_SI,
    }
}

/// Refuses values outside their range; returns a warning when sand + silt + clay is far from 100.
pub fn check_soil(s: &Soil, label: &str) -> Result<Option<String>> {
    let pct = [
        ("sand", s.sand),
        ("silt", s.silt),
        ("clay", s.clay),
        ("organic matter", s.om),
    ];
    for (name, v) in pct.into_iter().chain(s.vfs.map(|v| ("very fine sand", v))) {
        if !(0.0..=100.0).contains(&v) {
            bail!("{label}: {name} {v} % is outside 0-100.");
        }
    }
    if let Some(v) = s.vfs.filter(|v| *v > s.sand) {
        bail!(
            "{label}: very fine sand {v} % is more than sand {} %.",
            s.sand
        );
    }
    let classes = [
        ("structure class", s.structure, STRUCTURE_CLASSES),
        ("permeability class", s.permeability, PERMEABILITY_CLASSES),
    ];
    for (name, v, (lo, hi)) in classes {
        if !(lo..=hi).contains(&v) {
            bail!("{label}: {name} {v} is not one of {lo}-{hi}.");
        }
    }
    let sum = s.sand + s.silt + s.clay;
    Ok(((sum - 100.0).abs() > TEXTURE_SUM_TOLERANCE)
        .then(|| format!("{label}: sand + silt + clay = {sum:.1} %, not 100.")))
}

/// One input record: label for messages, attributes, and whether numbers use a decimal comma.
pub struct Record {
    pub label: String,
    pub props: Map<String, Value>,
    pub decimal_comma: bool,
}

fn field<'a>(r: &'a Record, name: &str) -> Option<&'a Value> {
    r.props
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

/// Number in a column of a record; empty, missing or text is refused.
pub fn number(r: &Record, name: &str) -> Result<f64> {
    let raw = match field(r, name) {
        Some(Value::Number(n)) => return n.as_f64().ok_or_else(|| anyhow::anyhow!("bad number")),
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    };
    if raw.is_empty() {
        bail!("{}: column {name} is empty.", r.label);
    }
    let text = if r.decimal_comma {
        raw.replace(',', ".")
    } else {
        raw.clone()
    };
    match text.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => bail!("{}: column {name} '{raw}' is not a number.", r.label),
    }
}

fn class(r: &Record, fixed: Option<u8>, name: Option<&str>) -> Result<u8> {
    if let Some(v) = fixed {
        return Ok(v);
    }
    let col = name.unwrap_or_default();
    let v = number(r, col)?;
    if v.fract() != 0.0 || !(0.0..=f64::from(u8::MAX)).contains(&v) {
        bail!(
            "{}: column {col} '{v}' is not a whole class number.",
            r.label
        );
    }
    Ok(v as u8)
}

/// The sample of a record, by the column flags.
pub fn soil_of(r: &Record, a: &SoilKArgs) -> Result<Soil> {
    let om = match (&a.om_field, &a.orgc_field) {
        (Some(c), _) => number(r, c)?,
        (None, Some(c)) => OM_PER_ORGC * number(r, c)?,
        (None, None) => bail!("Give --om-field or --orgc-field."),
    };
    Ok(Soil {
        sand: number(r, &a.sand_field)?,
        silt: number(r, &a.silt_field)?,
        clay: number(r, &a.clay_field)?,
        vfs: a.vfs_field.as_deref().map(|c| number(r, c)).transpose()?,
        om,
        structure: class(r, a.structure, a.structure_field.as_deref())?,
        permeability: class(r, a.permeability, a.permeability_field.as_deref())?,
    })
}

/// Columns the flags name, for the up-front check against the input's columns.
pub fn wanted_columns(a: &SoilKArgs) -> Vec<String> {
    let mut v = vec![
        a.sand_field.clone(),
        a.silt_field.clone(),
        a.clay_field.clone(),
    ];
    let optional = [
        &a.vfs_field,
        &a.om_field,
        &a.orgc_field,
        &a.structure_field,
        &a.permeability_field,
        &a.id_field,
    ];
    v.extend(optional.into_iter().flatten().cloned());
    v
}

/// Payload row of one sample.
pub fn sample_json(id: &str, s: &Soil, k: &KResult) -> Value {
    json!({
        "id": id, "sand": s.sand, "silt": s.silt, "clay": s.clay,
        "very_fine_sand": k.vfs, "very_fine_sand_estimated": k.vfs_estimated,
        "organic_matter": s.om, "structure": s.structure, "permeability": s.permeability,
        "k_tb": k.k_tb, "k_t": k.k_t, "k_o": k.k_o, "k_s": k.k_s, "k_p": k.k_p,
        "knee_eq_4_8": k.knee, "k_us": k.k_us, "k_si": k.k_si,
    })
}

pub use super::soil_k_io::run;

#[cfg(test)]
#[path = "soil_k_tests.rs"]
mod tests;
