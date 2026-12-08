use anyhow::{bail, Context, Result};
use clap::Subcommand;
use colored::Colorize;
use comfy_table::{presets::UTF8_FULL, Cell, ContentArrangement, Table};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// Official Saaty (1980) Random Consistency Index (RI) for matrix order n = 1..=15.
const SAATY_RI: [f64; 15] = [
    0.00, // n = 1
    0.00, // n = 2
    0.58, // n = 3
    0.90, // n = 4
    1.12, // n = 5
    1.24, // n = 6
    1.32, // n = 7
    1.41, // n = 8
    1.45, // n = 9
    1.49, // n = 10
    1.51, // n = 11
    1.48, // n = 12
    1.56, // n = 13
    1.57, // n = 14
    1.59, // n = 15
];

#[derive(Debug, Subcommand)]
pub enum ModelCommand {
    /// Analytical Hierarchy Process (AHP): compute priority weights, lambda_max, CI, RI, & CR (< 0.10) ready for weighted-sum or calc-field
    Ahp {
        /// Comma-separated criterion names (e.g. "Slope,Rainfall,Soil,LandCover")
        #[arg(long)]
        criteria: Option<String>,
        /// Pairwise comparisons "A:B=3,A:C=5,B:C=2" (supports fractions like 1/3; reciprocals auto-filled)
        #[arg(long)]
        pairs: Option<String>,
        /// Optional input pairwise matrix file (.csv or .json) instead of --criteria/--pairs
        #[arg(long)]
        matrix: Option<PathBuf>,
        /// Weighting method: eigenvector (Saaty power iteration, default) or geometric (row geometric mean)
        #[arg(long, default_value = "eigenvector", value_parser = ["eigenvector", "geometric"])]
        method: String,
        /// Maximum acceptable Consistency Ratio threshold (default: 0.10 per Saaty)
        #[arg(long, default_value_t = 0.10)]
        cr_max: f64,
        /// Optional comma-separated raster paths matching criteria order -> prints ready-to-run `geokit raster weighted-sum --inputs` string
        #[arg(long)]
        rasters: Option<String>,
        /// Optional comma-separated attribute field names matching criteria order -> prints ready-to-run `geokit gp calc-field --expr` formula
        #[arg(long)]
        fields: Option<String>,
        /// Optional output report path (.md, .json, or .csv)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Exit non-zero if Consistency Ratio >= --cr-max (useful in automated pipelines)
        #[arg(long)]
        strict: bool,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// Validate a class map against an event inventory: ratio of effectiveness per class (= frequency ratio), cumulative prediction- or success-rate curve and its area (Chung & Fabbri 2003; Lee & Pradhan 2007). Polygon class map + event points run natively; raster class maps, polygon inventories, --aoi, --score and --inventory-where need ArcGIS Pro. With --benchmark: a wet/dry raster (e.g. flood depth) against a benchmark raster, CSI / POD / FAR / bias (ArcGIS Pro)
    Validate(Box<super::model_validate_cli::ValidateCli>),
    /// Weighted overlay from a TOML config (ArcGIS Pro): criteria scored by their tables, weighted sum, final classes, area per class (and per zone); every weight and score needs its source, weights must sum to 1 and are never rescaled, and a value no table covers stops the run
    Overlay(Box<super::model_overlay::OverlayArgs>),
}

#[derive(Debug, Clone)]
pub struct AhpInconsistency {
    pub row_name: String,
    pub col_name: String,
    pub given: f64,
    pub implied: f64,
    pub ratio_error: f64,
}

#[derive(Debug, Clone)]
pub struct AhpResult {
    pub criteria: Vec<String>,
    pub matrix: Vec<Vec<f64>>,
    pub weights: Vec<f64>,
    pub ranks: Vec<usize>,
    pub method: String,
    pub lambda_max: f64,
    pub ci: f64,
    pub ri: f64,
    pub cr: f64,
    pub cr_max: f64,
    pub consistent: bool,
    pub most_inconsistent: Vec<AhpInconsistency>,
    pub weighted_sum_inputs: Option<String>,
    pub calc_field_expr: Option<String>,
}

pub fn parse_saaty_number(raw: &str) -> Result<f64> {
    let s = raw.trim().replace(',', ".");
    if s.is_empty() {
        bail!("Empty numeric value in AHP matrix/pairs.");
    }
    let val = if let Some((num_s, den_s)) = s.split_once('/') {
        let num: f64 = num_s
            .trim()
            .parse()
            .with_context(|| format!("Invalid fraction numerator in '{raw}'"))?;
        let den: f64 = den_s
            .trim()
            .parse()
            .with_context(|| format!("Invalid fraction denominator in '{raw}'"))?;
        if !num.is_finite() || !den.is_finite() || den == 0.0 {
            bail!("Invalid fraction '{raw}' (denominator cannot be zero).");
        }
        num / den
    } else {
        s.parse::<f64>()
            .with_context(|| format!("Invalid AHP number '{raw}'"))?
    };
    if !val.is_finite() || val <= 0.0 {
        bail!("AHP pairwise value '{raw}' must be a finite positive number (> 0).");
    }
    Ok(val)
}

fn load_matrix_from_json(path: &Path) -> Result<(Vec<String>, Vec<Vec<f64>>)> {
    let raw = crate::gis::read_text_no_bom(path)?;
    let v: Value = serde_json::from_str(&raw).context("Invalid AHP JSON file")?;
    let criteria: Vec<String> = v
        .get("criteria")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    if let Some(mat_arr) = v.get("matrix").and_then(|m| m.as_array()) {
        let n = mat_arr.len();
        if n < 2 {
            bail!("AHP matrix must have at least 2 criteria.");
        }
        let names = if criteria.len() == n {
            criteria
        } else {
            (1..=n).map(|i| format!("C{i}")).collect()
        };
        let mut mat = vec![vec![1.0; n]; n];
        for (i, row) in mat_arr.iter().enumerate() {
            let cols = row
                .as_array()
                .with_context(|| format!("Row {i} in JSON matrix must be an array"))?;
            if cols.len() != n {
                bail!(
                    "AHP matrix must be square ({n}x{n}), but row {i} has {} values.",
                    cols.len()
                );
            }
            for (j, cell) in cols.iter().enumerate() {
                mat[i][j] = if let Some(num) = cell.as_f64() {
                    if !num.is_finite() || num <= 0.0 {
                        bail!("Matrix[{i}][{j}] must be > 0.");
                    }
                    num
                } else if let Some(s) = cell.as_str() {
                    parse_saaty_number(s)?
                } else {
                    bail!("Matrix[{i}][{j}] must be a number or fraction string.");
                };
            }
        }
        return Ok((names, mat));
    }

    if let Some(pairs_obj) = v.get("pairs").and_then(|p| p.as_object()) {
        if criteria.len() < 2 {
            bail!("JSON with 'pairs' requires 'criteria' array of at least 2 names.");
        }
        let mut pair_tokens = Vec::new();
        for (k, val) in pairs_obj {
            let vs = if let Some(n) = val.as_f64() {
                n.to_string()
            } else if let Some(s) = val.as_str() {
                s.to_string()
            } else {
                bail!("Pair value for '{k}' must be a number or fraction string.");
            };
            pair_tokens.push(format!("{k}={vs}"));
        }
        let mat = build_matrix_from_pairs(&criteria, &pair_tokens.join(","))?;
        return Ok((criteria, mat));
    }

    bail!("AHP JSON must contain either 'matrix' (NxN array) or 'criteria' + 'pairs'.")
}

fn load_matrix_from_csv(
    path: &Path,
    fallback_criteria: Option<&[String]>,
) -> Result<(Vec<String>, Vec<Vec<f64>>)> {
    let raw = crate::gis::read_text_no_bom(path)?;
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if lines.len() < 2 {
        bail!("CSV matrix must have at least 2 rows.");
    }
    let delim = if lines[0].contains(';') && !lines[0].contains(',') {
        ';'
    } else {
        ','
    };

    let first_cells: Vec<&str> = lines[0].split(delim).map(str::trim).collect();
    let has_header = first_cells.iter().any(|c| parse_saaty_number(c).is_err());

    let (criteria, data_lines, skip_first_col) = if has_header {
        let row_lines = &lines[1..];
        let n = row_lines.len();
        let first_data_cols: Vec<&str> = row_lines[0].split(delim).map(str::trim).collect();
        let has_row_label = first_data_cols.len() == n + 1
            || first_data_cols
                .first()
                .map(|c| parse_saaty_number(c).is_err())
                .unwrap_or(false);
        let hdr_names: Vec<String> = if has_row_label && first_cells.len() == n + 1 {
            first_cells[1..].iter().map(|s| s.to_string()).collect()
        } else if first_cells.len() == n {
            first_cells.iter().map(|s| s.to_string()).collect()
        } else {
            bail!(
                "CSV header columns ({}) do not match matrix row count ({n}).",
                first_cells.len()
            );
        };
        (hdr_names, row_lines, has_row_label)
    } else {
        let n = lines.len();
        let names = match fallback_criteria {
            Some(c) if c.len() == n => c.to_vec(),
            _ => (1..=n).map(|i| format!("C{i}")).collect(),
        };
        (names, lines.as_slice(), false)
    };

    let n = criteria.len();
    if n < 2 {
        bail!("AHP matrix must contain at least 2 criteria.");
    }
    let mut mat = vec![vec![1.0; n]; n];
    for (i, line) in data_lines.iter().enumerate() {
        let cols: Vec<&str> = line.split(delim).map(str::trim).collect();
        let vals = if skip_first_col {
            &cols[1..]
        } else {
            &cols[..]
        };
        if vals.len() != n {
            bail!(
                "CSV row {} has {} numeric columns, expected {n}.",
                i + 1,
                vals.len()
            );
        }
        for (j, cell) in vals.iter().enumerate() {
            mat[i][j] = parse_saaty_number(cell)?;
        }
    }
    Ok((criteria, mat))
}

pub fn build_matrix_from_pairs(criteria: &[String], pairs_csv: &str) -> Result<Vec<Vec<f64>>> {
    let n = criteria.len();
    if n < 2 {
        bail!("AHP requires at least 2 criteria.");
    }
    let mut mat = vec![vec![1.0f64; n]; n];
    let mut assigned = vec![vec![false; n]; n];
    for (i, row) in assigned.iter_mut().enumerate() {
        row[i] = true;
    }

    let find_idx = |name: &str| -> Result<usize> {
        let q = name.trim();
        criteria
            .iter()
            .position(|c| c.eq_ignore_ascii_case(q))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Unknown criterion '{q}' in --pairs. Available criteria: {}",
                    criteria.join(", ")
                )
            })
    };

    for tok in pairs_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let Some((lhs, rhs)) = tok.split_once('=') else {
            bail!("Invalid pair '{tok}'. Expected format 'CritA:CritB=3' or 'CritA:CritB=1/3'.");
        };
        let Some((a_name, b_name)) = lhs.split_once(':') else {
            bail!("Invalid pair key '{lhs}'. Expected 'CritA:CritB'.");
        };
        let i = find_idx(a_name)?;
        let j = find_idx(b_name)?;
        if i == j {
            bail!("Self-comparison '{tok}' is invalid (diagonal is always 1).");
        }
        let val = parse_saaty_number(rhs)?;
        mat[i][j] = val;
        mat[j][i] = 1.0 / val;
        assigned[i][j] = true;
        assigned[j][i] = true;
    }

    let mut missing = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            if !assigned[i][j] {
                missing.push(format!("{}:{}", criteria[i], criteria[j]));
            }
        }
    }
    if !missing.is_empty() {
        bail!(
            "Incomplete pairwise matrix — missing {} comparison(s): {}. Provide all n*(n-1)/2 upper-triangle pairs.",
            missing.len(),
            missing.join(", ")
        );
    }

    Ok(mat)
}

pub fn compute_ahp(
    criteria: Vec<String>,
    matrix: Vec<Vec<f64>>,
    method: &str,
    cr_max: f64,
    rasters: Option<&[String]>,
    fields: Option<&[String]>,
) -> Result<AhpResult> {
    let n = criteria.len();
    if n < 2 || matrix.len() != n || matrix.iter().any(|r| r.len() != n) {
        bail!("AHP requires a square NxN matrix with N >= 2.");
    }
    if n > SAATY_RI.len() {
        bail!(
            "AHP supports up to {} criteria (Saaty RI table limit); received {n}.",
            SAATY_RI.len()
        );
    }
    if !(0.0..=1.0).contains(&cr_max) || !cr_max.is_finite() {
        bail!("--cr-max must be between 0.0 and 1.0.");
    }

    // Validate diagonal and positive reciprocal structure
    for (i, row) in matrix.iter().enumerate() {
        if (row[i] - 1.0).abs() > 1e-3 {
            bail!(
                "AHP diagonal matrix[{i}][{i}] must be 1.0 (found {:.4}).",
                row[i]
            );
        }
        for (j, &val) in row.iter().enumerate() {
            if !val.is_finite() || val <= 0.0 {
                bail!("Matrix[{i}][{j}] must be finite and > 0.");
            }
            if j > i {
                let prod = val * matrix[j][i];
                if (prod - 1.0).abs() > 0.05 {
                    bail!(
                        "Matrix is not reciprocal at ({}, {}): {:.4} * {:.4} = {:.4} (expected ~1.0).",
                        criteria[i],
                        criteria[j],
                        val,
                        matrix[j][i],
                        prod
                    );
                }
            }
        }
    }

    let weights: Vec<f64> = if method == "geometric" {
        let inv_n = 1.0 / (n as f64);
        let gms: Vec<f64> = matrix
            .iter()
            .map(|row| {
                let sum_ln: f64 = row.iter().map(|v| v.ln()).sum();
                (sum_ln * inv_n).exp()
            })
            .collect();
        let total: f64 = gms.iter().sum();
        gms.into_iter().map(|g| g / total).collect()
    } else {
        // Power iteration for exact principal right eigenvector (Saaty standard)
        let mut w = vec![1.0 / (n as f64); n];
        for _ in 0..500 {
            let mut next = vec![0.0f64; n];
            for i in 0..n {
                let mut acc = 0.0;
                for j in 0..n {
                    acc += matrix[i][j] * w[j];
                }
                next[i] = acc;
            }
            let sum: f64 = next.iter().sum();
            if sum <= 0.0 || !sum.is_finite() {
                bail!("Power iteration failed to converge on AHP matrix.");
            }
            let mut max_diff = 0.0f64;
            for i in 0..n {
                next[i] /= sum;
                max_diff = max_diff.max((next[i] - w[i]).abs());
            }
            w = next;
            if max_diff < 1e-12 {
                break;
            }
        }
        w
    };

    // Consistency vector (A * w)_i / w_i and principal eigenvalue lambda_max
    let mut lambda_sum = 0.0f64;
    for i in 0..n {
        let mut aw_i = 0.0;
        for j in 0..n {
            aw_i += matrix[i][j] * weights[j];
        }
        lambda_sum += aw_i / weights[i];
    }
    let lambda_max = lambda_sum / (n as f64);
    let ci = ((lambda_max - (n as f64)) / ((n - 1) as f64)).max(0.0);
    let ri = SAATY_RI[n - 1];
    let cr = if ri > 0.0 { ci / ri } else { 0.0 };
    let consistent = cr < cr_max;

    // Rank criteria by descending weight (1 = highest priority)
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        weights[b]
            .partial_cmp(&weights[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cmp(&b))
    });
    let mut ranks = vec![0usize; n];
    for (rank_idx, &crit_idx) in order.iter().enumerate() {
        ranks[crit_idx] = rank_idx + 1;
    }

    // Identify top inconsistent pairwise judgments: |(ln(a_ij) - ln(w_i / w_j))|
    let mut pairs_dev = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            let implied = weights[i] / weights[j];
            let given = matrix[i][j];
            let ratio_err = (given / implied).max(implied / given);
            if ratio_err > 1.05 {
                pairs_dev.push(AhpInconsistency {
                    row_name: criteria[i].clone(),
                    col_name: criteria[j].clone(),
                    given,
                    implied,
                    ratio_error: ratio_err,
                });
            }
        }
    }
    pairs_dev.sort_by(|a, b| {
        b.ratio_error
            .partial_cmp(&a.ratio_error)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    pairs_dev.truncate(3);

    let weighted_sum_inputs = if let Some(rlist) = rasters {
        if rlist.len() != n {
            bail!(
                "--rasters count ({}) must match criteria count ({n}).",
                rlist.len()
            );
        }
        Some(
            rlist
                .iter()
                .zip(weights.iter())
                .map(|(r, w)| format!("{r}:{w:.4}"))
                .collect::<Vec<_>>()
                .join(","),
        )
    } else {
        None
    };

    let calc_field_expr = if let Some(flist) = fields {
        if flist.len() != n {
            bail!(
                "--fields count ({}) must match criteria count ({n}).",
                flist.len()
            );
        }
        Some(
            flist
                .iter()
                .zip(weights.iter())
                .map(|(f, w)| format!("{w:.4} * {f}"))
                .collect::<Vec<_>>()
                .join(" + "),
        )
    } else {
        None
    };

    Ok(AhpResult {
        criteria,
        matrix,
        weights,
        ranks,
        method: method.to_string(),
        lambda_max,
        ci,
        ri,
        cr,
        cr_max,
        consistent,
        most_inconsistent: pairs_dev,
        weighted_sum_inputs,
        calc_field_expr,
    })
}

fn ahp_to_json(res: &AhpResult) -> Value {
    json!({
        "ok": true,
        "method": res.method,
        "criteria_count": res.criteria.len(),
        "lambda_max": (res.lambda_max * 100000.0).round() / 100000.0,
        "ci": (res.ci * 100000.0).round() / 100000.0,
        "ri": res.ri,
        "cr": (res.cr * 100000.0).round() / 100000.0,
        "cr_max": res.cr_max,
        "consistent": res.consistent,
        "weights": res.criteria.iter().enumerate().map(|(i, c)| json!({
            "criterion": c,
            "weight": (res.weights[i] * 100000.0).round() / 100000.0,
            "percent": (res.weights[i] * 10000.0).round() / 100.0,
            "rank": res.ranks[i],
        })).collect::<Vec<_>>(),
        "matrix": res.matrix,
        "most_inconsistent_pairs": res.most_inconsistent.iter().map(|p| json!({
            "pair": format!("{}:{}", p.row_name, p.col_name),
            "given": (p.given * 1000.0).round() / 1000.0,
            "implied_from_weights": (p.implied * 1000.0).round() / 1000.0,
            "ratio_error": (p.ratio_error * 1000.0).round() / 1000.0,
        })).collect::<Vec<_>>(),
        "weighted_sum_inputs": res.weighted_sum_inputs,
        "calc_field_expr": res.calc_field_expr,
    })
}

fn render_markdown(res: &AhpResult) -> String {
    let mut md = String::new();
    md.push_str("# Analytical Hierarchy Process (AHP) Weighting Report\n\n");
    md.push_str(&format!(
        "- **Method**: `{}`\n- **Criteria Count (n)**: {}\n- **Principal Eigenvalue ($\\lambda_{{\\max}}$)**: {:.5}\n- **Consistency Index (CI)**: {:.5}\n- **Random Index (RI, Saaty)**: {:.2}\n- **Consistency Ratio (CR)**: **{:.5}** ({})\n\n",
        res.method,
        res.criteria.len(),
        res.lambda_max,
        res.ci,
        res.ri,
        res.cr,
        if res.consistent {
            format!("CONSISTENT: CR < {:.2}", res.cr_max)
        } else {
            format!("INCONSISTENT: CR >= {:.2} — revise pairwise judgments", res.cr_max)
        }
    ));

    md.push_str("## Priority Weights\n\n");
    md.push_str("| Rank | Criterion | Weight | Weight (%) |\n");
    md.push_str("| :---: | :--- | ---: | ---: |\n");
    let mut idxs: Vec<usize> = (0..res.criteria.len()).collect();
    idxs.sort_by_key(|&i| res.ranks[i]);
    for i in idxs {
        md.push_str(&format!(
            "| {} | {} | {:.4} | {:.2}% |\n",
            res.ranks[i],
            res.criteria[i],
            res.weights[i],
            res.weights[i] * 100.0
        ));
    }

    md.push_str("\n## Pairwise Comparison Matrix\n\n");
    md.push_str("| Criterion |");
    for c in &res.criteria {
        md.push_str(&format!(" {c} |"));
    }
    md.push('\n');
    md.push_str("| :--- |");
    for _ in &res.criteria {
        md.push_str(" ---: |");
    }
    md.push('\n');
    for (i, c) in res.criteria.iter().enumerate() {
        md.push_str(&format!("| **{c}** |"));
        for &v in &res.matrix[i] {
            md.push_str(&format!(" {:.3} |", v));
        }
        md.push('\n');
    }

    if !res.most_inconsistent.is_empty() && !res.consistent {
        md.push_str("\n## Suggested Pairwise Revisions (Largest Deviations)\n\n");
        md.push_str("| Pair | Given | Implied ($w_i / w_j$) | Ratio Deviation |\n");
        md.push_str("| :--- | ---: | ---: | ---: |\n");
        for p in &res.most_inconsistent {
            md.push_str(&format!(
                "| {}:{} | {:.3} | {:.3} | {:.2}x |\n",
                p.row_name, p.col_name, p.given, p.implied, p.ratio_error
            ));
        }
    }

    if let Some(ref ws) = res.weighted_sum_inputs {
        md.push_str(&format!(
            "\n## Ready-to-Run GeoKit Raster Weighted-Sum\n\n```bash\ngeokit raster weighted-sum --inputs \"{ws}\" --out ./output/weighted_score.tif\n```\n"
        ));
    }
    if let Some(ref expr) = res.calc_field_expr {
        md.push_str(&format!(
            "\n## Ready-to-Run GeoKit Vector Field Expression\n\n```bash\ngeokit gp calc-field ./work/union.shp --field TOTAL_SKOR --expr \"{expr}\"\n```\n"
        ));
    }
    md
}

fn render_csv(res: &AhpResult) -> String {
    let mut csv = String::from("rank,criterion,weight,percent\n");
    let mut idxs: Vec<usize> = (0..res.criteria.len()).collect();
    idxs.sort_by_key(|&i| res.ranks[i]);
    for i in idxs {
        csv.push_str(&format!(
            "{},{},{:.6},{:.2}\n",
            res.ranks[i],
            res.criteria[i],
            res.weights[i],
            res.weights[i] * 100.0
        ));
    }
    csv
}

pub fn run(cmd: ModelCommand, propy: Option<&std::path::Path>) -> Result<()> {
    match cmd {
        ModelCommand::Validate(args) => super::model_validate_cli::run(*args, propy),
        ModelCommand::Overlay(args) => super::model_overlay::run(*args, propy),
        ModelCommand::Ahp {
            criteria,
            pairs,
            matrix,
            method,
            cr_max,
            rasters,
            fields,
            out,
            strict,
            json: json_out,
        } => {
            if let Some(o) = out.as_deref() {
                crate::gis::validate_within_workspace_root(o)?;
            }
            let parsed_criteria: Option<Vec<String>> = criteria.as_deref().map(|s| {
                s.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            });

            let (crit_names, mat) = if let Some(mat_path) = matrix.as_deref() {
                let ext = mat_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if ext == "json" {
                    load_matrix_from_json(mat_path)?
                } else {
                    load_matrix_from_csv(mat_path, parsed_criteria.as_deref())?
                }
            } else {
                let Some(c_list) = parsed_criteria else {
                    bail!("Provide either --matrix <file.csv|file.json> OR --criteria \"A,B,C\" --pairs \"A:B=3,A:C=5,B:C=2\".");
                };
                let Some(p_str) = pairs.as_deref() else {
                    bail!("--pairs is required when using --criteria (e.g. --pairs \"A:B=3,A:C=5,B:C=2\").");
                };
                let m = build_matrix_from_pairs(&c_list, p_str)?;
                (c_list, m)
            };

            let r_list: Option<Vec<String>> = rasters.as_deref().map(|s| {
                s.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            });
            let f_list: Option<Vec<String>> = fields.as_deref().map(|s| {
                s.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            });

            let res = compute_ahp(
                crit_names,
                mat,
                &method,
                cr_max,
                r_list.as_deref(),
                f_list.as_deref(),
            )?;

            if let Some(out_path) = out.as_deref() {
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
                    "json" => serde_json::to_string_pretty(&ahp_to_json(&res))?,
                    "csv" => render_csv(&res),
                    _ => render_markdown(&res),
                };
                fs::write(out_path, content)?;
            }

            if json_out {
                println!("{}", serde_json::to_string_pretty(&ahp_to_json(&res))?);
            } else {
                let mut tbl = Table::new();
                tbl.load_style(UTF8_FULL)
                    .set_content_arrangement(ContentArrangement::Dynamic)
                    .set_header(vec!["Rank", "Criterion", "Weight", "Percent"]);
                let mut idxs: Vec<usize> = (0..res.criteria.len()).collect();
                idxs.sort_by_key(|&i| res.ranks[i]);
                for i in idxs {
                    tbl.add_row(vec![
                        Cell::new(res.ranks[i]),
                        Cell::new(&res.criteria[i]),
                        Cell::new(format!("{:.4}", res.weights[i])),
                        Cell::new(format!("{:.2}%", res.weights[i] * 100.0)),
                    ]);
                }
                println!("{tbl}");
                let status_str = if res.consistent {
                    format!("CONSISTENT (CR {:.4} < {:.2})", res.cr, res.cr_max)
                        .green()
                        .bold()
                } else {
                    format!("INCONSISTENT (CR {:.4} >= {:.2})", res.cr, res.cr_max)
                        .red()
                        .bold()
                };
                println!(
                    "lambda_max = {:.5} | CI = {:.5} | RI = {:.2} | CR = {:.5} -> {}",
                    res.lambda_max, res.ci, res.ri, res.cr, status_str
                );
                if !res.consistent && !res.most_inconsistent.is_empty() {
                    println!(
                        "{} Largest pairwise deviations to review:",
                        "Hint:".yellow().bold()
                    );
                    for p in &res.most_inconsistent {
                        println!(
                            "  - {}:{} (given {:.3}, implied {:.3}, {:.2}x off)",
                            p.row_name, p.col_name, p.given, p.implied, p.ratio_error
                        );
                    }
                }
                if let Some(ref ws) = res.weighted_sum_inputs {
                    println!("{} --inputs \"{ws}\"", "weighted-sum:".cyan().bold());
                }
                if let Some(ref expr) = res.calc_field_expr {
                    println!("{} --expr \"{expr}\"", "calc-field:".cyan().bold());
                }
                if let Some(out_path) = out.as_deref() {
                    println!(
                        "{} Report saved -> {}",
                        "[OK]".green().bold(),
                        out_path.display()
                    );
                }
            }

            if strict && !res.consistent {
                bail!(
                    "AHP Consistency Ratio ({:.5}) >= threshold ({:.2}). Revise pairwise comparisons.",
                    res.cr,
                    res.cr_max
                );
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ahp_exact_consistent_matrix_and_weighted_snippets() {
        // Perfectly consistent 3x3 matrix: w = [4/7, 2/7, 1/7] (~0.5714, 0.2857, 0.1429), CR = 0
        let criteria = vec!["Slope".into(), "Rainfall".into(), "Soil".into()];
        let mat =
            build_matrix_from_pairs(&criteria, "Slope:Rainfall=2,Slope:Soil=4,Rainfall:Soil=2")
                .unwrap();
        let rasters = vec!["slope.tif".into(), "rain.tif".into(), "soil.tif".into()];
        let fields = vec!["S_LR".into(), "S_CH".into(), "S_TN".into()];
        let res = compute_ahp(
            criteria,
            mat,
            "eigenvector",
            0.10,
            Some(&rasters),
            Some(&fields),
        )
        .unwrap();

        assert!(res.consistent);
        assert!((res.lambda_max - 3.0).abs() < 1e-9);
        assert!(res.cr < 1e-9);
        assert!((res.weights[0] - 4.0 / 7.0).abs() < 1e-6);
        assert!((res.weights[1] - 2.0 / 7.0).abs() < 1e-6);
        assert!((res.weights[2] - 1.0 / 7.0).abs() < 1e-6);
        assert_eq!(res.ranks, vec![1, 2, 3]);
        assert!(res
            .weighted_sum_inputs
            .as_deref()
            .unwrap()
            .contains("slope.tif:0.5714"));
        assert!(res
            .calc_field_expr
            .as_deref()
            .unwrap()
            .contains("0.5714 * S_LR"));
    }

    #[test]
    fn test_ahp_detects_inconsistent_matrix_and_reports_culprit_pair() {
        // Contradictory cycle: A > B (5), B > C (5), yet C > A (5) -> A:C = 1/5 => huge CR > 0.10
        let criteria = vec!["A".into(), "B".into(), "C".into()];
        let mat = build_matrix_from_pairs(&criteria, "A:B=5,B:C=5,A:C=1/5").unwrap();
        let res = compute_ahp(criteria, mat, "eigenvector", 0.10, None, None).unwrap();
        assert!(!res.consistent);
        assert!(
            res.cr > 0.5,
            "Expected high CR for contradictory cycle, got {}",
            res.cr
        );
        assert!(!res.most_inconsistent.is_empty());
    }
}
