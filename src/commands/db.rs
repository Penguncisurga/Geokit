use anyhow::{bail, Context, Result};
use clap::Subcommand;
use colored::Colorize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

use crate::commands::db_conn::{percent_decode, validate_where, PgTarget};
use crate::engine::gdal::{detect_gdal, GdalEnvironment};
use crate::engine::preflight::check_shapefile_bundle;

const SUPPORTED_PUSH_EXTS: &[&str] = &["shp", "gpkg", "geojson", "kml", "gpx"];

#[derive(Debug, Subcommand)]
pub enum DbCommand {
    /// Batch-upload shapefile/GeoPackage/GeoJSON layer(s) into PostgreSQL/PostGIS via GDAL ogr2ogr (with GIST index, UTF-8 & Safe Mode)
    Push {
        /// Input vector file (.shp, .gpkg, .geojson, .kml, .gpx) OR folder containing vector layers
        input: PathBuf,
        /// PostGIS connection string ("postgresql://user:pass@host:5432/db" or "PG:host=... dbname=... user=... password=...")
        #[arg(long, env = "GEOKIT_PG_DSN")]
        dsn: String,
        /// Target PostgreSQL schema (default: public)
        #[arg(long, default_value = "public")]
        schema: String,
        /// Optional explicit target table name (single-file input only; defaults to sanitized snake_case filename)
        #[arg(long)]
        table: Option<String>,
        /// Optional target EPSG SRID to reproject layers on upload (e.g. 4326 or 32749)
        #[arg(long)]
        srid: Option<u32>,
        /// Geometry column name in PostGIS (default: geom)
        #[arg(long, default_value = "geom")]
        geom_col: String,
        /// Write mode when table already exists: fail (Safe Mode default), append, or overwrite
        #[arg(long, default_value = "fail", value_parser = ["fail", "append", "overwrite"])]
        mode: String,
        /// Preview planned PostGIS uploads without connecting to the database (credentials redacted)
        #[arg(long)]
        dry_run: bool,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// Batch-download PostGIS spatial table(s) into GeoPackage (.gpkg), Shapefile (.shp), or GeoJSON (.geojson)
    Pull {
        /// PostGIS connection string ("postgresql://user:pass@host:5432/db" or "PG:host=... dbname=... user=... password=...")
        #[arg(long, env = "GEOKIT_PG_DSN")]
        dsn: String,
        /// Comma-separated PostGIS table names to export (e.g. "batas_desa,sungai") — omit if using --all
        #[arg(long)]
        tables: Option<String>,
        /// Automatically discover and pull all spatial tables in --schema
        #[arg(long)]
        all: bool,
        /// Source PostgreSQL schema (default: public)
        #[arg(long, default_value = "public")]
        schema: String,
        /// Output directory (or single .gpkg/.shp/.geojson path when pulling 1 table or multi-layer .gpkg)
        #[arg(short, long)]
        out: PathBuf,
        /// Output format: gpkg (default), shp, or geojson
        #[arg(long, default_value = "gpkg", value_parser = ["gpkg", "shp", "geojson"])]
        to: String,
        /// Optional target EPSG SRID to reproject on export (e.g. 4326 or 32749)
        #[arg(long)]
        srid: Option<u32>,
        /// Optional SQL WHERE attribute filter applied to exported table(s)
        #[arg(long = "where")]
        where_clause: Option<String>,
        /// Preview planned PostGIS exports without connecting to the database (credentials redacted)
        #[arg(long)]
        dry_run: bool,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// List spatial tables available in a PostgreSQL/PostGIS database (read-only)
    Tables {
        /// PostGIS connection string ("postgresql://user:pass@host:5432/db" or "PG:host=... dbname=... user=... password=...")
        #[arg(long, env = "GEOKIT_PG_DSN")]
        dsn: String,
        /// Optional PostgreSQL schema filter (default: public)
        #[arg(long, default_value = "public")]
        schema: String,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
}

/// Validates a PostgreSQL schema/table/column identifier against SQL injection.
pub fn validate_pg_ident(raw: &str, label: &str) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 63 {
        bail!("{label} '{s}' must be 1..=63 characters.");
    }
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        bail!("{label} '{s}' must be 1..=63 characters.");
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        bail!("{label} '{s}' must start with an ASCII letter or underscore.");
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("{label} '{s}' may only contain ASCII letters, digits, and underscores.");
    }
    Ok(s.to_string())
}

/// Converts a dataset filename stem into a clean PostGIS snake_case table identifier (<= 63 chars).
pub fn sanitize_table_name(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !out.is_empty() {
            out.push('_');
            prev_us = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    let mut safe = if trimmed.is_empty() {
        "layer".to_string()
    } else if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("t_{trimmed}")
    } else {
        trimmed
    };
    if safe.len() > 63 {
        safe.truncate(63);
        safe = safe.trim_end_matches('_').to_string();
    }
    safe
}

fn quote_pg_param(val: &str) -> String {
    if val.contains(char::is_whitespace) || val.contains('\'') || val.contains('\\') {
        let esc = val.replace('\\', "\\\\").replace('\'', "\\'");
        format!("'{esc}'")
    } else {
        val.to_string()
    }
}

/// Normalizes either `postgresql://user:pass@host:port/dbname` URI or `PG:...` DSN into GDAL's `PG:...` format.
pub fn normalize_pg_dsn(raw: &str) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        bail!("--dsn (or GEOKIT_PG_DSN) cannot be empty.");
    }
    if s.starts_with("PG:") || s.starts_with("pg:") {
        let rest = s[3..].trim();
        if rest.is_empty() {
            bail!("Invalid PG: connection string (missing parameters).");
        }
        return Ok(format!("PG:{rest}"));
    }
    let rest = s
        .strip_prefix("postgresql://")
        .or_else(|| s.strip_prefix("postgres://"))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Unsupported PostGIS DSN format. Use 'postgresql://user:pass@host:5432/dbname' or 'PG:host=... dbname=... user=... password=...'."
            )
        })?;

    // Strip optional query params (?sslmode=require&...)
    let (main_part, query_part) = match rest.split_once('?') {
        Some((m, q)) => (m, Some(q)),
        None => (rest, None),
    };
    let (authority, db_raw) = main_part.split_once('/').ok_or_else(|| {
        anyhow::anyhow!("PostGIS URI is missing database name (expected .../dbname).")
    })?;
    let dbname = percent_decode(db_raw.trim());
    if dbname.is_empty() {
        bail!("PostGIS URI database name cannot be empty.");
    }

    let (creds, hostport) = match authority.rsplit_once('@') {
        Some((c, hp)) => (Some(c), hp),
        None => (None, authority),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => (h, Some(p)),
        _ => (hostport, None),
    };
    if host.is_empty() {
        bail!("PostGIS URI host cannot be empty.");
    }

    let mut parts = vec![
        format!("host={}", quote_pg_param(host)),
        format!("dbname={}", quote_pg_param(&dbname)),
    ];
    if let Some(p) = port {
        parts.push(format!("port={p}"));
    }
    if let Some(c) = creds {
        if let Some((user, pass)) = c.split_once(':') {
            if !user.is_empty() {
                parts.push(format!("user={}", quote_pg_param(&percent_decode(user))));
            }
            if !pass.is_empty() {
                parts.push(format!(
                    "password={}",
                    quote_pg_param(&percent_decode(pass))
                ));
            }
        } else if !c.is_empty() {
            parts.push(format!("user={}", quote_pg_param(&percent_decode(c))));
        }
    }
    if let Some(q) = query_part {
        for kv in q.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                if !k.is_empty()
                    && !v.is_empty()
                    && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    parts.push(format!("{k}={}", quote_pg_param(v)));
                }
            }
        }
    }

    Ok(format!("PG:{}", parts.join(" ")))
}

/// Redacts passwords from any `PG:...` or `postgresql://...` string before displaying or logging.
pub fn redact_dsn(dsn: &str) -> String {
    let trimmed = dsn.trim();
    if let Some(scheme_end) = trimmed.find("://") {
        let prefix = &trimmed[..scheme_end + 3];
        let rest = &trimmed[scheme_end + 3..];
        // The last '@' ends the credentials: an unencoded '@' may sit inside the password.
        if let Some((auth, tail)) = rest.rsplit_once('@') {
            if let Some((user, _)) = auth.split_once(':') {
                return format!("{prefix}{user}:***@{tail}");
            }
        }
        return trimmed.to_string();
    }
    // Redact password=... tokens inside PG: key=value strings (quoted or unquoted)
    let mut out = String::with_capacity(trimmed.len());
    let mut i = 0;
    let bytes = trimmed.as_bytes();
    while i < bytes.len() {
        if trimmed[i..].to_ascii_lowercase().starts_with("password=") {
            out.push_str("password=***");
            i += "password=".len();
            if i < bytes.len() && bytes[i] == b'\'' {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'\'' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            } else {
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
            }
        } else {
            let Some(ch) = trimmed[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn configure_gdal_cmd(cmd: &mut Command, gdal: &GdalEnvironment) {
    crate::engine::gdal::apply_gdal_env(cmd, gdal);
}

fn collect_push_inputs(input: &Path) -> Result<Vec<PathBuf>> {
    if !input.exists() {
        bail!("Input path does not exist: {}", input.display());
    }
    if input.is_file() {
        let ext = input
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !SUPPORTED_PUSH_EXTS.contains(&ext.as_str()) {
            bail!(
                "Unsupported vector format '.{ext}' for `db push`. Supported: {}",
                SUPPORTED_PUSH_EXTS.join(", ")
            );
        }
        check_shapefile_bundle(input)?;
        return Ok(vec![input.to_path_buf()]);
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(input)
        .into_iter()
        .filter_entry(|e| {
            !e.path()
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| x.eq_ignore_ascii_case("gdb"))
                .unwrap_or(false)
        })
        .flatten()
    {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if SUPPORTED_PUSH_EXTS.contains(&ext.as_str()) {
            check_shapefile_bundle(p)?;
            files.push(p.to_path_buf());
        }
    }
    files.sort();
    if files.is_empty() {
        bail!(
            "No supported vector files ({}) found in '{}'.",
            SUPPORTED_PUSH_EXTS.join(", "),
            input.display()
        );
    }
    Ok(files)
}

pub fn build_push_args(
    pg_dsn: &str,
    src_file: &Path,
    schema: &str,
    table: &str,
    geom_col: &str,
    srid: Option<u32>,
    effective_mode: &str,
) -> Vec<String> {
    let mut args = vec![
        "--config".into(),
        "PG_USE_COPY".into(),
        "YES".into(),
        "--config".into(),
        "SHAPE_ENCODING".into(),
        "UTF-8".into(),
        "-f".into(),
        "PostgreSQL".into(),
        pg_dsn.to_string(),
        src_file.to_string_lossy().to_string(),
        "-nln".into(),
        format!("{schema}.{table}"),
        "-nlt".into(),
        "PROMOTE_TO_MULTI".into(),
        "-lco".into(),
        format!("SCHEMA={schema}"),
        "-lco".into(),
        format!("GEOMETRY_NAME={geom_col}"),
        "-lco".into(),
        "FID=gid".into(),
        "-lco".into(),
        "SPATIAL_INDEX=GIST".into(),
        "-lco".into(),
        "PRECISION=NO".into(),
    ];
    if let Some(code) = srid {
        args.extend(["-t_srs".into(), format!("EPSG:{code}")]);
    }
    match effective_mode {
        "overwrite" => args.push("-overwrite".into()),
        "append" => args.extend(["-append".into(), "-update".into()]),
        _ => {}
    }
    args
}

#[allow(clippy::too_many_arguments)]
pub fn build_pull_args(
    pg_dsn: &str,
    schema: &str,
    table: &str,
    out_path: &Path,
    format: &str,
    srid: Option<u32>,
    where_clause: Option<&str>,
    append_into_gpkg: bool,
    overwrite: bool,
) -> Vec<String> {
    let driver = match format {
        "shp" => "ESRI Shapefile",
        "geojson" => "GeoJSON",
        _ => "GPKG",
    };
    let mut args = vec!["-f".into(), driver.into()];
    if append_into_gpkg {
        args.extend(["-update".into(), "-append".into()]);
    } else if overwrite {
        args.push("-overwrite".into());
    }
    args.extend([
        out_path.to_string_lossy().to_string(),
        pg_dsn.to_string(),
        format!("{schema}.{table}"),
        "-nln".into(),
        table.to_string(),
    ]);
    if let Some(code) = srid {
        args.extend(["-t_srs".into(), format!("EPSG:{code}")]);
    }
    if let Some(w) = where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        args.extend(["-where".into(), w.to_string()]);
    }
    args
}

fn parse_ogrinfo_pg_tables(stdout: &str, schema_filter: &str) -> Vec<String> {
    let mut tables = BTreeSet::new();
    let pref = format!("{schema_filter}.");
    for line in stdout.lines() {
        let trimmed = line.trim();
        // Typical ogrinfo line: "1: public.batas_desa (Multi Polygon)" or "1: batas_desa (Polygon)"
        let Some((num_s, rest)) = trimmed.split_once(':') else {
            continue;
        };
        if num_s.is_empty() || !num_s.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let token = rest.split_whitespace().next().unwrap_or("");
        if token.is_empty() {
            continue;
        }
        if let Some((sch, tbl)) = token.split_once('.') {
            if sch.eq_ignore_ascii_case(schema_filter) && !tbl.is_empty() {
                tables.insert(tbl.to_string());
            }
        } else if schema_filter.eq_ignore_ascii_case("public") && !token.starts_with(&pref) {
            tables.insert(token.to_string());
        }
    }
    tables.into_iter().collect()
}

fn discover_pg_tables(
    gdal: &GdalEnvironment,
    target: &PgTarget,
    schema: &str,
) -> Result<Vec<String>> {
    let ogrinfo = gdal.ogrinfo.as_deref().ok_or_else(|| {
        anyhow::anyhow!("GDAL `ogrinfo` not found. Install QGIS, OSGeo4W, or GDAL on PATH.")
    })?;
    let mut cmd = Command::new(ogrinfo);
    configure_gdal_cmd(&mut cmd, gdal);
    target.apply(&mut cmd);
    let out = cmd
        .args(["-ro", "-so", target.dsn.as_str()])
        .output()
        .context("Failed to execute `ogrinfo`")?;
    if !out.status.success() {
        let err = redact_dsn(&String::from_utf8_lossy(&out.stderr));
        bail!("PostGIS table discovery failed: {err}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(parse_ogrinfo_pg_tables(&stdout, schema))
}

pub fn run(cmd: DbCommand) -> Result<()> {
    match cmd {
        DbCommand::Push {
            input,
            dsn,
            schema,
            table,
            srid,
            geom_col,
            mode,
            dry_run,
            json: json_out,
        } => {
            let schema_ok = validate_pg_ident(&schema, "--schema")?;
            let geom_ok = validate_pg_ident(&geom_col, "--geom-col")?;
            let target = PgTarget::parse(&dsn)?;
            let pg_dsn = target.dsn.clone();
            let safe_dsn = redact_dsn(&pg_dsn);
            let files = collect_push_inputs(&input)?;

            if table.is_some() && files.len() > 1 {
                bail!("--table can only be used with a single input file (not batch folder mode).");
            }
            let explicit_table = match table.as_deref() {
                Some(t) => Some(validate_pg_ident(t, "--table")?),
                None => None,
            };

            // Audit S10: only an explicit --mode overwrite drops a table; --overwrite does not.
            let effective_mode = mode.as_str();
            if effective_mode == "overwrite" {
                crate::commands::mcp::ensure_mcp_overwrite_allowed("db push --mode overwrite")?;
            }

            let gdal = detect_gdal();
            let ogr2ogr = if dry_run {
                gdal.ogr2ogr.clone()
            } else {
                let bin = gdal.ogr2ogr.clone().ok_or_else(|| {
                    anyhow::anyhow!(
                        "GDAL `ogr2ogr` with PostgreSQL driver is required for `geokit db push`. Install QGIS, OSGeo4W, or GDAL."
                    )
                })?;
                Some(bin)
            };

            let mut results = Vec::new();
            let mut used_tables = BTreeSet::new();
            for src in &files {
                let base_tbl = explicit_table.clone().unwrap_or_else(|| {
                    sanitize_table_name(src.file_stem().and_then(|s| s.to_str()).unwrap_or("layer"))
                });
                let mut tbl_name = base_tbl.clone();
                let mut n = 2usize;
                while !used_tables.insert(tbl_name.clone()) {
                    let suf = format!("_{n}");
                    let keep = 63usize.saturating_sub(suf.len());
                    tbl_name = format!("{}{}", &base_tbl[..base_tbl.len().min(keep)], suf);
                    n += 1;
                }

                let args = build_push_args(
                    &pg_dsn,
                    src,
                    &schema_ok,
                    &tbl_name,
                    &geom_ok,
                    srid,
                    effective_mode,
                );
                if dry_run {
                    results.push(json!({
                        "source": src.to_string_lossy(),
                        "target": format!("{schema_ok}.{tbl_name}"),
                        "mode": effective_mode,
                        "srid": srid,
                        "status": "planned",
                    }));
                    if !json_out {
                        println!(
                            "{} {} -> {}.{} (mode: {}, dsn: {})",
                            "[DRY-RUN]".cyan().bold(),
                            src.display(),
                            schema_ok,
                            tbl_name,
                            effective_mode,
                            safe_dsn
                        );
                    }
                    continue;
                }

                let bin = ogr2ogr
                    .as_deref()
                    .context("ogr2ogr binary required for non-dry-run push")?;
                let mut c = Command::new(bin);
                configure_gdal_cmd(&mut c, &gdal);
                target.apply(&mut c);
                let out = c
                    .args(&args)
                    .output()
                    .with_context(|| format!("Failed to execute ogr2ogr for {}", src.display()))?;
                if !out.status.success() {
                    let err = redact_dsn(&String::from_utf8_lossy(&out.stderr));
                    bail!(
                        "PostGIS push failed for '{}' -> {}.{}: {}",
                        src.display(),
                        schema_ok,
                        tbl_name,
                        err.trim()
                    );
                }
                results.push(json!({
                    "source": src.to_string_lossy(),
                    "target": format!("{schema_ok}.{tbl_name}"),
                    "mode": effective_mode,
                    "srid": srid,
                    "status": "pushed",
                }));
                if !json_out {
                    println!(
                        "{} Pushed {} -> {}.{}",
                        "[OK]".green().bold(),
                        src.display(),
                        schema_ok,
                        tbl_name
                    );
                }
            }

            let report = json!({
                "ok": true,
                "action": "db_push",
                "dry_run": dry_run,
                "dsn": safe_dsn,
                "schema": schema_ok,
                "mode": effective_mode,
                "count": results.len(),
                "layers": results,
            });
            if json_out {
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
            Ok(())
        }
        DbCommand::Pull {
            dsn,
            tables,
            all,
            schema,
            out,
            to,
            srid,
            where_clause,
            dry_run,
            json: json_out,
        } => {
            let schema_ok = validate_pg_ident(&schema, "--schema")?;
            let target = PgTarget::parse(&dsn)?;
            let pg_dsn = target.dsn.clone();
            let safe_dsn = redact_dsn(&pg_dsn);
            if let Some(w) = where_clause.as_deref() {
                validate_where(w)?;
            }
            let overwrite = crate::engine::overwrite_enabled();
            let gdal = detect_gdal();

            let table_list: Vec<String> = if let Some(raw_t) = tables.as_deref() {
                let mut list = Vec::new();
                for tok in raw_t.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    list.push(validate_pg_ident(tok, "--tables")?);
                }
                if list.is_empty() {
                    bail!("--tables cannot be empty.");
                }
                list
            } else if all {
                if dry_run {
                    bail!("--all requires querying the live database; pass explicit --tables for --dry-run.");
                }
                let found = discover_pg_tables(&gdal, &target, &schema_ok)?;
                if found.is_empty() {
                    bail!("No spatial tables found in schema '{schema_ok}'.");
                }
                found
            } else {
                bail!("Provide either --tables \"t1,t2\" or --all.");
            };

            let single_gpkg_bundle = to == "gpkg"
                && out
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("gpkg"))
                    .unwrap_or(false);

            // Safe Mode pre-check on outputs
            if single_gpkg_bundle || (table_list.len() == 1 && out.extension().is_some()) {
                if out.exists() && !overwrite {
                    bail!(
                        "Output already exists: '{}'. Pass --overwrite to replace it.",
                        out.display()
                    );
                }
            } else {
                for tbl in &table_list {
                    let dst = out.join(format!("{tbl}.{to}"));
                    if dst.exists() && !overwrite {
                        bail!(
                            "Output already exists: '{}'. Pass --overwrite to replace it.",
                            dst.display()
                        );
                    }
                }
            }

            let ogr2ogr = if dry_run {
                gdal.ogr2ogr.clone()
            } else {
                let bin = gdal.ogr2ogr.clone().ok_or_else(|| {
                    anyhow::anyhow!(
                        "GDAL `ogr2ogr` with PostgreSQL driver is required for `geokit db pull`. Install QGIS, OSGeo4W, or GDAL."
                    )
                })?;
                if single_gpkg_bundle || (table_list.len() == 1 && out.extension().is_some()) {
                    if let Some(p) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
                        fs::create_dir_all(p)?;
                    }
                } else {
                    fs::create_dir_all(&out)?;
                }
                Some(bin)
            };

            let mut results = Vec::new();
            for (idx, tbl) in table_list.iter().enumerate() {
                let dst =
                    if single_gpkg_bundle || (table_list.len() == 1 && out.extension().is_some()) {
                        out.clone()
                    } else {
                        out.join(format!("{tbl}.{to}"))
                    };
                let append_into_gpkg = single_gpkg_bundle && idx > 0;
                let args = build_pull_args(
                    &pg_dsn,
                    &schema_ok,
                    tbl,
                    &dst,
                    &to,
                    srid,
                    where_clause.as_deref(),
                    append_into_gpkg,
                    overwrite && !append_into_gpkg,
                );
                if dry_run {
                    results.push(json!({
                        "table": format!("{schema_ok}.{tbl}"),
                        "out": dst.to_string_lossy(),
                        "format": to,
                        "srid": srid,
                        "status": "planned",
                    }));
                    if !json_out {
                        println!(
                            "{} {}.{} -> {} (dsn: {})",
                            "[DRY-RUN]".cyan().bold(),
                            schema_ok,
                            tbl,
                            dst.display(),
                            safe_dsn
                        );
                    }
                    continue;
                }

                let bin = ogr2ogr
                    .as_deref()
                    .context("ogr2ogr binary required for non-dry-run pull")?;
                let mut c = Command::new(bin);
                configure_gdal_cmd(&mut c, &gdal);
                target.apply(&mut c);
                let out_res = c
                    .args(&args)
                    .output()
                    .with_context(|| format!("Failed to execute ogr2ogr for {schema_ok}.{tbl}"))?;
                if !out_res.status.success() {
                    let err = redact_dsn(&String::from_utf8_lossy(&out_res.stderr));
                    bail!(
                        "PostGIS pull failed for {}.{}: {}",
                        schema_ok,
                        tbl,
                        err.trim()
                    );
                }
                results.push(json!({
                    "table": format!("{schema_ok}.{tbl}"),
                    "out": dst.to_string_lossy(),
                    "format": to,
                    "srid": srid,
                    "status": "pulled",
                }));
                if !json_out {
                    println!(
                        "{} Pulled {}.{} -> {}",
                        "[OK]".green().bold(),
                        schema_ok,
                        tbl,
                        dst.display()
                    );
                }
            }

            let report = json!({
                "ok": true,
                "action": "db_pull",
                "dry_run": dry_run,
                "dsn": safe_dsn,
                "schema": schema_ok,
                "format": to,
                "count": results.len(),
                "exports": results,
            });
            if json_out {
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
            Ok(())
        }
        DbCommand::Tables {
            dsn,
            schema,
            json: json_out,
        } => {
            let schema_ok = validate_pg_ident(&schema, "--schema")?;
            let target = PgTarget::parse(&dsn)?;
            let safe_dsn = redact_dsn(&target.dsn);
            let gdal = detect_gdal();
            let tables = discover_pg_tables(&gdal, &target, &schema_ok)?;

            let report: Value = json!({
                "ok": true,
                "action": "db_tables",
                "dsn": safe_dsn,
                "schema": schema_ok,
                "count": tables.len(),
                "tables": tables,
            });
            if json_out {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "{} Found {} spatial table(s) in schema '{}':",
                    "[db tables]".cyan().bold(),
                    tables.len(),
                    schema_ok
                );
                for t in &tables {
                    println!("  - {schema_ok}.{t}");
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dsn_normalization_and_password_redaction() {
        let norm = normalize_pg_dsn(
            "postgresql://gis_user:SuperSecret123@db.local:5432/spatial_db?sslmode=require",
        )
        .unwrap();
        assert!(norm.starts_with("PG:"));
        assert!(norm.contains("host=db.local"));
        assert!(norm.contains("dbname=spatial_db"));
        assert!(norm.contains("port=5432"));
        assert!(norm.contains("user=gis_user"));
        assert!(norm.contains("password=SuperSecret123"));
        assert!(norm.contains("sslmode=require"));

        let red_pg = redact_dsn(&norm);
        assert!(!red_pg.contains("SuperSecret123"));
        assert!(red_pg.contains("password=***"));

        let red_uri = redact_dsn("postgresql://gis_user:MyPass!@localhost:5432/gis");
        assert_eq!(red_uri, "postgresql://gis_user:***@localhost:5432/gis");
        // An unencoded '@' in the password must not leak its tail (audit S9).
        assert_eq!(
            redact_dsn("postgresql://u:p@ss@host/db"),
            "postgresql://u:***@host/db"
        );

        let red_quoted = redact_dsn("PG:host=localhost password='my secret pass' dbname=gis");
        assert!(!red_quoted.contains("my secret pass"));
        assert!(red_quoted.contains("password=***"));
        assert!(red_quoted.contains("dbname=gis"));
    }

    #[test]
    fn test_sql_identifier_and_table_name_sanitization() {
        assert_eq!(validate_pg_ident("public", "schema").unwrap(), "public");
        assert!(validate_pg_ident("public; DROP TABLE x", "schema").is_err());
        assert!(validate_pg_ident("123bad", "table").is_err());

        assert_eq!(sanitize_table_name("Batas Desa (2024)"), "batas_desa_2024");
        assert_eq!(sanitize_table_name("2024_LandCover"), "t_2024_landcover");
    }

    #[test]
    fn test_build_ogr2ogr_push_pull_args_and_ogrinfo_parser() {
        let push = build_push_args(
            "PG:host=localhost dbname=gis",
            Path::new("batas.shp"),
            "public",
            "batas",
            "geom",
            Some(32749),
            "fail",
        );
        assert!(push.contains(&"PostgreSQL".to_string()));
        assert!(push.contains(&"public.batas".to_string()));
        assert!(push.contains(&"SPATIAL_INDEX=GIST".to_string()));
        assert!(push.contains(&"EPSG:32749".to_string()));
        assert!(!push.contains(&"-overwrite".to_string()));

        let pull = build_pull_args(
            "PG:host=localhost dbname=gis",
            "public",
            "batas",
            Path::new("out.gpkg"),
            "gpkg",
            Some(4326),
            Some("luas_ha > 10"),
            false,
            false,
        );
        assert!(pull.contains(&"GPKG".to_string()));
        assert!(pull.contains(&"public.batas".to_string()));
        assert!(pull.contains(&"-where".to_string()));
        assert!(!pull.contains(&"-overwrite".to_string()));

        let mock_ogrinfo = "INFO: Open of `PG:...'\n1: public.batas_desa (Multi Polygon)\n2: public.sungai (Line String)\n3: admin.secret_tbl (Point)\n";
        let tbls = parse_ogrinfo_pg_tables(mock_ogrinfo, "public");
        assert_eq!(tbls, vec!["batas_desa", "sungai"]);
    }
}
