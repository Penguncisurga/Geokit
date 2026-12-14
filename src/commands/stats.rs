//! `geokit stats`: spatial autocorrelation & hotspot analysis (Spec S1).
//!
//! Subcommands (ArcGIS Pro Spatial Statistics backend + Rust preflight, reporting & math checks):
//! - `moran`: Global Moran's I (`SpatialAutocorrelation_stats`)
//! - `hotspot`: Getis-Ord Gi* (`HotSpots_stats`) with mandatory `--fdr`/`--no-fdr`
//! - `cluster`: Anselin Local Moran's I (`ClustersOutliers_stats`) with mandatory `--fdr`/`--no-fdr`,
//!   `--permutations` and `--seed`

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::overlay_extras::LiveFlags;
use crate::engine::{abs_string, overwrite_enabled, run_arcpy_job};
use crate::gis::check_safe_output_path;

pub const ALLOWED_PERMUTATIONS: [u32; 6] = [0, 99, 199, 499, 999, 9999];

#[derive(Debug, Subcommand)]
pub enum StatsCommand {
    /// Global Moran's I spatial autocorrelation (ArcGIS Pro SpatialAutocorrelation_stats)
    Moran(MoranArgs),
    /// Getis-Ord Gi* hot spot / cold spot analysis (ArcGIS Pro HotSpots_stats)
    Hotspot(HotspotArgs),
    /// Anselin Local Moran's I cluster & outlier analysis (ArcGIS Pro ClustersOutliers_stats)
    Cluster(ClusterArgs),
}

#[derive(Debug, Args)]
pub struct MoranArgs {
    /// Input vector layer (.shp, .gpkg, or .gdb feature class)
    pub input: PathBuf,
    /// Numeric attribute field to analyze
    #[arg(long)]
    pub field: String,
    /// Spatial weights: queen, rook, distance:<m>, knn:<k>, or idw:<m>
    #[arg(long)]
    pub weights: String,
    /// Weight standardization: row (default) or none
    #[arg(long, default_value = "row")]
    pub standardize: String,
    /// Optional report output path (.md, .csv, or .json)
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Print summary as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct HotspotArgs {
    /// Input vector layer (.shp, .gpkg, or .gdb feature class)
    pub input: PathBuf,
    /// Numeric attribute field to analyze
    #[arg(long)]
    pub field: String,
    /// Spatial weights: queen, rook, distance:<m>, knn:<k>, or idw:<m>
    #[arg(long)]
    pub weights: String,
    /// Output feature class (.shp or .gdb feature class)
    #[arg(long)]
    pub out: PathBuf,
    /// Apply Benjamini-Hochberg False Discovery Rate correction (mutually exclusive with --no-fdr)
    #[arg(long, group = "fdr_mode", required = true)]
    pub fdr: bool,
    /// Disable False Discovery Rate correction (mutually exclusive with --fdr)
    #[arg(long, group = "fdr_mode", required = true)]
    pub no_fdr: bool,
    /// Weight standardization: row (default) or none
    #[arg(long, default_value = "row")]
    pub standardize: String,
    /// Optional report output path (.md, .csv, or .json)
    #[arg(long)]
    pub report: Option<PathBuf>,
    /// Print summary as JSON
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub live: LiveFlags,
}

#[derive(Debug, Args)]
pub struct ClusterArgs {
    /// Input vector layer (.shp, .gpkg, or .gdb feature class)
    pub input: PathBuf,
    /// Numeric attribute field to analyze
    #[arg(long)]
    pub field: String,
    /// Spatial weights: queen, rook, distance:<m>, knn:<k>, or idw:<m>
    #[arg(long)]
    pub weights: String,
    /// Output feature class (.shp or .gdb feature class)
    #[arg(long)]
    pub out: PathBuf,
    /// Apply Benjamini-Hochberg False Discovery Rate correction (mutually exclusive with --no-fdr)
    #[arg(long, group = "fdr_mode", required = true)]
    pub fdr: bool,
    /// Disable False Discovery Rate correction (mutually exclusive with --fdr)
    #[arg(long, group = "fdr_mode", required = true)]
    pub no_fdr: bool,
    /// Number of random permutations (0, 99, 199, 499, 999, or 9999)
    #[arg(long)]
    pub permutations: u32,
    /// Random seed for reproducible permutations
    #[arg(long)]
    pub seed: u64,
    /// Weight standardization: row (default) or none
    #[arg(long, default_value = "row")]
    pub standardize: String,
    /// Optional report output path (.md, .csv, or .json)
    #[arg(long)]
    pub report: Option<PathBuf>,
    /// Print summary as JSON
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub live: LiveFlags,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WeightsSpec {
    Queen,
    Rook,
    Distance(f64),
    Knn(usize),
    Idw(f64),
}

impl WeightsSpec {
    pub fn parse(raw: &str) -> Result<Self> {
        let s = raw.trim().to_ascii_lowercase();
        if s == "queen" {
            return Ok(Self::Queen);
        }
        if s == "rook" {
            return Ok(Self::Rook);
        }
        if let Some(rest) = s.strip_prefix("distance:") {
            let d: f64 = rest
                .parse()
                .with_context(|| format!("Invalid distance in --weights '{raw}'"))?;
            if !d.is_finite() || d <= 0.0 {
                bail!("--weights distance:<m> must be > 0, got {d}");
            }
            return Ok(Self::Distance(d));
        }
        if let Some(rest) = s.strip_prefix("knn:") {
            let k: usize = rest
                .parse()
                .with_context(|| format!("Invalid k in --weights '{raw}'"))?;
            if k == 0 {
                bail!("--weights knn:<k> must be >= 1");
            }
            return Ok(Self::Knn(k));
        }
        if let Some(rest) = s.strip_prefix("idw:") {
            let d: f64 = rest
                .parse()
                .with_context(|| format!("Invalid distance in --weights '{raw}'"))?;
            if !d.is_finite() || d <= 0.0 {
                bail!("--weights idw:<m> must be > 0, got {d}");
            }
            return Ok(Self::Idw(d));
        }
        bail!(
            "Invalid --weights '{raw}'. Expected: queen, rook, distance:<m>, knn:<k>, or idw:<m>."
        );
    }

    pub fn pro_conceptualization(&self) -> &'static str {
        match self {
            Self::Queen => "CONTIGUITY_EDGES_CORNERS",
            Self::Rook => "CONTIGUITY_EDGES_ONLY",
            Self::Distance(_) => "FIXED_DISTANCE_BAND",
            Self::Knn(_) => "K_NEAREST_NEIGHBORS",
            Self::Idw(_) => "INVERSE_DISTANCE",
        }
    }

    pub fn requires_projected_crs(&self) -> bool {
        matches!(self, Self::Distance(_) | Self::Idw(_))
    }

    pub fn distance_band(&self) -> Option<f64> {
        match self {
            Self::Distance(d) | Self::Idw(d) => Some(*d),
            _ => None,
        }
    }

    pub fn knn_k(&self) -> Option<usize> {
        match self {
            Self::Knn(k) => Some(*k),
            _ => None,
        }
    }
}

pub fn parse_standardize(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "row" => Ok("ROW"),
        "none" => Ok("NONE"),
        other => bail!("Invalid --standardize '{other}'. Expected: row or none."),
    }
}

#[cfg(test)]
pub fn hotspot_kelas(gi_bin: i32) -> &'static str {
    match gi_bin {
        3 => "Hot spot 99%",
        2 => "Hot spot 95%",
        1 => "Hot spot 90%",
        -1 => "Cold spot 90%",
        -2 => "Cold spot 95%",
        -3 => "Cold spot 99%",
        _ => "Tidak signifikan",
    }
}

#[cfg(test)]
pub fn cluster_kelas(co_type: &str) -> &'static str {
    match co_type.trim().to_ascii_uppercase().as_str() {
        "HH" => "Klaster Tinggi-Tinggi",
        "LL" => "Klaster Rendah-Rendah",
        "HL" => "Pencilan Tinggi-Rendah",
        "LH" => "Pencilan Rendah-Tinggi",
        _ => "Tidak signifikan",
    }
}

pub fn run(cmd: StatsCommand, propy: Option<&Path>) -> Result<()> {
    match cmd {
        StatsCommand::Moran(a) => run_moran(a, propy),
        StatsCommand::Hotspot(a) => run_hotspot(a, propy),
        StatsCommand::Cluster(a) => run_cluster(a, propy),
    }
}

fn validate_input_exists(input: &Path) -> Result<()> {
    if !input.to_string_lossy().contains(".gdb\\")
        && !input.to_string_lossy().contains(".gdb/")
        && !input.exists()
    {
        bail!("Input layer does not exist: {}", input.display());
    }
    Ok(())
}

fn run_moran(a: MoranArgs, propy: Option<&Path>) -> Result<()> {
    validate_input_exists(&a.input)?;
    let w = WeightsSpec::parse(&a.weights)?;
    let std_mode = parse_standardize(&a.standardize)?;
    let overwrite = overwrite_enabled();
    if let Some(out) = &a.out {
        check_safe_output_path(out, &[a.input.as_path()], overwrite)?;
    }

    let work = tempfile::Builder::new()
        .prefix("geokit_stats_")
        .tempdir()
        .context("Failed to create temp dir for stats moran")?;
    let result_json = work.path().join("moran.json");

    let payload = json!({
        "action": "stats_moran",
        "input": abs_string(&a.input),
        "field": a.field,
        "weights": a.weights,
        "conceptualization": w.pro_conceptualization(),
        "distance_band": w.distance_band(),
        "knn": w.knn_k(),
        "requires_projected": w.requires_projected_crs(),
        "standardize": std_mode,
        "result_json": result_json.display().to_string(),
    });
    run_arcpy_job(propy, &payload)?;

    let raw = fs::read_to_string(&result_json)
        .context("ArcGIS Pro runner did not write moran result JSON")?;
    let res: Value = serde_json::from_str(&raw)?;
    if let Some(out) = &a.out {
        write_report_file(out, &res, "moran")?;
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!(
            "Global Moran's I: I={:.6}, E[I]={:.6}, Var={:.6}, z={:.4}, p={:.6} (n={})",
            res["moran_i"].as_f64().unwrap_or(0.0),
            res["expected_i"].as_f64().unwrap_or(0.0),
            res["variance"].as_f64().unwrap_or(0.0),
            res["z_score"].as_f64().unwrap_or(0.0),
            res["p_value"].as_f64().unwrap_or(0.0),
            res["n"].as_u64().unwrap_or(0),
        );
        print_warnings(&res);
    }
    Ok(())
}

fn run_hotspot(a: HotspotArgs, propy: Option<&Path>) -> Result<()> {
    validate_input_exists(&a.input)?;
    let w = WeightsSpec::parse(&a.weights)?;
    let std_mode = parse_standardize(&a.standardize)?;
    let overwrite = overwrite_enabled();
    check_safe_output_path(&a.out, &[a.input.as_path()], overwrite)?;
    if let Some(rep) = &a.report {
        check_safe_output_path(rep, &[a.input.as_path()], overwrite)?;
    }

    let work = tempfile::Builder::new()
        .prefix("geokit_stats_")
        .tempdir()
        .context("Failed to create temp dir for stats hotspot")?;
    let result_json = work.path().join("hotspot.json");

    let payload = json!({
        "action": "stats_hotspot",
        "input": abs_string(&a.input),
        "field": a.field,
        "weights": a.weights,
        "conceptualization": w.pro_conceptualization(),
        "distance_band": w.distance_band(),
        "knn": w.knn_k(),
        "requires_projected": w.requires_projected_crs(),
        "standardize": std_mode,
        "fdr": a.fdr,
        "out": abs_string(&a.out),
        "overwrite": overwrite,
        "live": a.live.live,
        "map": a.live.map,
        "live_port": a.live.live_port,
        "result_json": result_json.display().to_string(),
    });
    run_arcpy_job(propy, &payload)?;

    let raw = fs::read_to_string(&result_json)
        .context("ArcGIS Pro runner did not write hotspot result JSON")?;
    let res: Value = serde_json::from_str(&raw)?;
    if let Some(rep) = &a.report {
        write_report_file(rep, &res, "hotspot")?;
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!(
            "Hot Spot Analysis (Gi*): {} features -> {} (FDR={})",
            res["n"].as_u64().unwrap_or(0),
            a.out.display(),
            a.fdr
        );
        print_warnings(&res);
    }
    Ok(())
}

fn run_cluster(a: ClusterArgs, propy: Option<&Path>) -> Result<()> {
    if !ALLOWED_PERMUTATIONS.contains(&a.permutations) {
        bail!(
            "Invalid --permutations {}. Allowed values: 0, 99, 199, 499, 999, 9999.",
            a.permutations
        );
    }
    validate_input_exists(&a.input)?;
    let w = WeightsSpec::parse(&a.weights)?;
    let std_mode = parse_standardize(&a.standardize)?;
    let overwrite = overwrite_enabled();
    check_safe_output_path(&a.out, &[a.input.as_path()], overwrite)?;
    if let Some(rep) = &a.report {
        check_safe_output_path(rep, &[a.input.as_path()], overwrite)?;
    }

    let work = tempfile::Builder::new()
        .prefix("geokit_stats_")
        .tempdir()
        .context("Failed to create temp dir for stats cluster")?;
    let result_json = work.path().join("cluster.json");

    let payload = json!({
        "action": "stats_cluster",
        "input": abs_string(&a.input),
        "field": a.field,
        "weights": a.weights,
        "conceptualization": w.pro_conceptualization(),
        "distance_band": w.distance_band(),
        "knn": w.knn_k(),
        "requires_projected": w.requires_projected_crs(),
        "standardize": std_mode,
        "fdr": a.fdr,
        "permutations": a.permutations,
        "seed": a.seed,
        "out": abs_string(&a.out),
        "overwrite": overwrite,
        "live": a.live.live,
        "map": a.live.map,
        "live_port": a.live.live_port,
        "result_json": result_json.display().to_string(),
    });
    run_arcpy_job(propy, &payload)?;

    let raw = fs::read_to_string(&result_json)
        .context("ArcGIS Pro runner did not write cluster result JSON")?;
    let res: Value = serde_json::from_str(&raw)?;
    if let Some(rep) = &a.report {
        write_report_file(rep, &res, "cluster")?;
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else {
        println!(
            "Cluster & Outlier Analysis (LISA): {} features -> {} (FDR={}, permutations={}, seed={})",
            res["n"].as_u64().unwrap_or(0),
            a.out.display(),
            a.fdr,
            a.permutations,
            a.seed
        );
        print_warnings(&res);
    }
    Ok(())
}

fn print_warnings(res: &Value) {
    if let Some(arr) = res["warnings"].as_array() {
        for w in arr {
            if let Some(msg) = w.as_str() {
                eprintln!("Warning: {msg}");
            }
        }
    }
}

pub fn write_report_file(path: &Path, res: &Value, kind: &str) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let content = match ext.as_str() {
        "json" => serde_json::to_string_pretty(res)?,
        "csv" => render_csv(res, kind),
        _ => render_markdown(res, kind),
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, content).with_context(|| format!("Failed to write report {}", path.display()))?;
    Ok(())
}

fn render_csv(res: &Value, kind: &str) -> String {
    if kind == "moran" {
        return format!(
            "n,moran_i,expected_i,variance,z_score,p_value\n{},{},{},{},{},{}\n",
            res["n"], res["moran_i"], res["expected_i"], res["variance"], res["z_score"], res["p_value"]
        );
    }
    let mut s = String::from("id,value,z_score,p_value,kelas\n");
    if let Some(rows) = res["rows"].as_array() {
        for r in rows {
            s.push_str(&format!(
                "{},{},{},{},{}\n",
                r["id"], r["value"], r["z_score"], r["p_value"], r["kelas"].as_str().unwrap_or("")
            ));
        }
    }
    s
}

fn render_markdown(res: &Value, kind: &str) -> String {
    let mut md = format!("# Spatial Statistics Report ({kind})\n\n");
    md.push_str(&format!(
        "- **Input:** `{}`\n- **Field:** `{}`\n- **Weights:** `{}` (`{}`)\n- **Standardize:** `{}`\n- **Features (n):** {}\n\n",
        res["input"].as_str().unwrap_or(""),
        res["field"].as_str().unwrap_or(""),
        res["weights"].as_str().unwrap_or(""),
        res["conceptualization"].as_str().unwrap_or(""),
        res["standardize"].as_str().unwrap_or(""),
        res["n"].as_u64().unwrap_or(0),
    ));
    if kind == "moran" {
        md.push_str(&format!(
            "| Metric | Value |\n|---|---|\n| Moran's I | {:.6} |\n| E[I] | {:.6} |\n| Variance | {:.6} |\n| z-score | {:.4} |\n| p-value | {:.6} |\n",
            res["moran_i"].as_f64().unwrap_or(0.0),
            res["expected_i"].as_f64().unwrap_or(0.0),
            res["variance"].as_f64().unwrap_or(0.0),
            res["z_score"].as_f64().unwrap_or(0.0),
            res["p_value"].as_f64().unwrap_or(0.0),
        ));
    } else if let Some(counts) = res["class_counts"].as_object() {
        md.push_str("| Kelas | Jumlah |\n|---|---|\n");
        for (k, v) in counts {
            md.push_str(&format!("| {k} | {} |\n", v.as_u64().unwrap_or(0)));
        }
    }
    md
}

// ---------------------------------------------------------------------------
// Pure-Rust reference math (verified against autocorr_hotspot_diff.toml)
// ---------------------------------------------------------------------------

#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub struct MoranResult {
    pub i: f64,
    pub expected_i: f64,
    pub s0: f64,
    pub s1: f64,
    pub s2: f64,
    pub var_norm: f64,
    pub z_norm: f64,
    pub var_rand: f64,
    pub z_rand: f64,
}

#[cfg(test)]
pub fn compute_global_moran(x: &[f64], w: &[Vec<f64>]) -> Result<MoranResult> {
    let n = x.len();
    if n < 4 || w.len() != n {
        bail!("Need at least 4 observations and matching weight matrix");
    }
    let nf = n as f64;
    let mean = x.iter().sum::<f64>() / nf;
    let z: Vec<f64> = x.iter().map(|&v| v - mean).collect();
    let sum_z2: f64 = z.iter().map(|v| v * v).sum();
    if sum_z2 <= 0.0 {
        bail!("Zero variance in values");
    }
    let sum_z4: f64 = z.iter().map(|v| v.powi(4)).sum();
    let b2 = (sum_z4 / nf) / (sum_z2 / nf).powi(2);

    let mut s0 = 0.0;
    let mut s1 = 0.0;
    let mut num = 0.0;
    for i in 0..n {
        for j in 0..n {
            let wij = w[i][j];
            let wji = w[j][i];
            s0 += wij;
            s1 += 0.5 * (wij + wji).powi(2);
            num += wij * z[i] * z[j];
        }
    }
    let mut s2 = 0.0;
    for i in 0..n {
        let row_sum: f64 = w[i].iter().sum();
        let col_sum: f64 = (0..n).map(|j| w[j][i]).sum();
        s2 += (row_sum + col_sum).powi(2);
    }

    let i_val = (nf / s0) * (num / sum_z2);
    let ei = -1.0 / (nf - 1.0);
    let var_norm =
        (nf * nf * s1 - nf * s2 + 3.0 * s0 * s0) / ((nf - 1.0) * (nf + 1.0) * s0 * s0) - ei * ei;
    let var_rand = (nf * ((nf * nf - 3.0 * nf + 3.0) * s1 - nf * s2 + 3.0 * s0 * s0)
        - b2 * ((nf * nf - nf) * s1 - 2.0 * nf * s2 + 6.0 * s0 * s0))
        / ((nf - 1.0) * (nf - 2.0) * (nf - 3.0) * s0 * s0)
        - ei * ei;

    Ok(MoranResult {
        i: i_val,
        expected_i: ei,
        s0,
        s1,
        s2,
        var_norm,
        z_norm: (i_val - ei) / var_norm.sqrt(),
        var_rand,
        z_rand: (i_val - ei) / var_rand.sqrt(),
    })
}

#[cfg(test)]
pub fn compute_getis_ord_gistar(x: &[f64], w_star: &[Vec<f64>]) -> Result<Vec<f64>> {
    let n = x.len();
    if n < 2 || w_star.len() != n {
        bail!("Need at least 2 observations and matching weight matrix");
    }
    let nf = n as f64;
    let mean = x.iter().sum::<f64>() / nf;
    let s = (x.iter().map(|v| v * v).sum::<f64>() / nf - mean * mean).sqrt();
    if s <= 0.0 {
        bail!("Zero variance in values");
    }
    let mut out = Vec::with_capacity(n);
    for row_w in w_star.iter().take(n) {
        let sum_wx: f64 = row_w.iter().zip(x.iter()).map(|(w, xv)| w * xv).sum();
        let sum_w: f64 = row_w.iter().sum();
        let sum_w2: f64 = row_w.iter().map(|v| v * v).sum();
        let denom = s * ((nf * sum_w2 - sum_w * sum_w) / (nf - 1.0)).sqrt();
        out.push((sum_wx - mean * sum_w) / denom);
    }
    Ok(out)
}

#[cfg(test)]
pub fn benjamini_hochberg_fdr(p_values: &[f64], q: f64) -> (usize, Vec<f64>) {
    let m = p_values.len();
    if m == 0 {
        return (0, Vec::new());
    }
    let mut indexed: Vec<(usize, f64)> = p_values.iter().copied().enumerate().collect();
    indexed.sort_by(|a, b| a.1.total_cmp(&b.1));

    let mf = m as f64;
    let mut max_k = 0usize;
    let mut raw_adj = vec![1.0; m];
    for (rank0, &(_, p)) in indexed.iter().enumerate() {
        let k = rank0 + 1;
        if p <= (k as f64 / mf) * q {
            max_k = k;
        }
        raw_adj[rank0] = (p * mf / k as f64).min(1.0);
    }
    // Step-up monotonicity from largest rank down
    for r in (0..m.saturating_sub(1)).rev() {
        raw_adj[r] = raw_adj[r].min(raw_adj[r + 1]);
    }
    let mut p_adj = vec![1.0; m];
    for (rank0, &(orig_idx, _)) in indexed.iter().enumerate() {
        p_adj[orig_idx] = raw_adj[rank0];
    }
    (max_k, p_adj)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rook_3x3(include_self: bool, row_std: bool) -> Vec<Vec<f64>> {
        let n = 9usize;
        let mut w = vec![vec![0.0; n]; n];
        for r in 0..3isize {
            for c in 0..3isize {
                let i = (r * 3 + c) as usize;
                for (dr, dc) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let nr = r + dr;
                    let nc = c + dc;
                    if (0..3).contains(&nr) && (0..3).contains(&nc) {
                        w[i][(nr * 3 + nc) as usize] = 1.0;
                    }
                }
                if include_self {
                    w[i][i] = 1.0;
                }
                if row_std {
                    let s: f64 = w[i].iter().sum();
                    if s > 0.0 {
                        for v in &mut w[i] {
                            *v /= s;
                        }
                    }
                }
            }
        }
        w
    }

    #[test]
    fn weights_spec_and_labels_match_spec() {
        assert_eq!(WeightsSpec::parse("queen").unwrap(), WeightsSpec::Queen);
        assert_eq!(WeightsSpec::parse("rook").unwrap(), WeightsSpec::Rook);
        assert_eq!(
            WeightsSpec::parse("distance:500").unwrap(),
            WeightsSpec::Distance(500.0)
        );
        assert_eq!(WeightsSpec::parse("knn:8").unwrap(), WeightsSpec::Knn(8));
        assert_eq!(WeightsSpec::parse("idw:1000").unwrap(), WeightsSpec::Idw(1000.0));
        assert!(WeightsSpec::parse("knn:0").is_err());
        assert!(WeightsSpec::parse("distance:-1").is_err());
        assert!(WeightsSpec::parse("unknown").is_err());

        assert_eq!(hotspot_kelas(3), "Hot spot 99%");
        assert_eq!(hotspot_kelas(0), "Tidak signifikan");
        assert_eq!(hotspot_kelas(-2), "Cold spot 95%");
        assert_eq!(cluster_kelas("HH"), "Klaster Tinggi-Tinggi");
        assert_eq!(cluster_kelas("LH"), "Pencilan Rendah-Tinggi");
        assert_eq!(cluster_kelas(""), "Tidak signifikan");
    }

    #[test]
    fn golden_moran_and_gistar_grid_3x3() {
        let x = [10.0, 9.0, 2.0, 8.0, 7.0, 2.0, 1.0, 1.0, 1.0];
        let w = rook_3x3(false, true);
        let m = compute_global_moran(&x, &w).unwrap();
        assert!((m.i - 0.446115).abs() < 1e-4);
        assert!((m.expected_i - (-0.125)).abs() < 1e-6);
        assert!((m.s0 - 9.0).abs() < 1e-6);
        assert!((m.s1 - 6.916667).abs() < 1e-4);
        assert!((m.s2 - 36.805556).abs() < 1e-4);
        assert!((m.var_norm - 0.057215).abs() < 1e-4);
        assert!((m.z_norm - 2.387650).abs() < 1e-4);
        assert!((m.var_rand - 0.070275).abs() < 1e-4);
        assert!((m.z_rand - 2.154379).abs() < 1e-4);

        let w_star = rook_3x3(true, false);
        let g = compute_getis_ord_gistar(&x, &w_star).unwrap();
        assert!((g[0] - 2.452557).abs() < 1e-4);
        assert!((g[8] - (-1.778104)).abs() < 1e-4);
    }

    #[test]
    fn golden_benjamini_hochberg_fdr() {
        let p = [0.002, 0.009, 0.022, 0.041, 0.048, 0.250];
        let (max_k, adj) = benjamini_hochberg_fdr(&p, 0.05);
        assert_eq!(max_k, 3);
        let expected = [0.012, 0.027, 0.044, 0.0576, 0.0576, 0.250];
        for (a, e) in adj.iter().zip(expected.iter()) {
            assert!((a - e).abs() < 1e-6, "got {a}, expected {e}");
        }
    }
}
