use anyhow::{bail, Context, Result};
use colored::Colorize;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::commands::fetch::{curl_download, resolve_bbox};
use crate::engine::gdal::detect_gdal;
use crate::gis::shp::detect_utm_from_prj;

const DEFAULT_SENTINEL_STAC_URL: &str = "https://earth-search.aws.element84.com/v1/search";
const DEFAULT_LANDSAT_STAC_URL: &str = "https://planetarycomputer.microsoft.com/api/stac/v1/search";
const DEFAULT_LANDSAT_SAS_URL: &str =
    "https://planetarycomputer.microsoft.com/api/sas/v1/token/landsat-c2-l2";
const DEFAULT_WORLDCOVER_BASE_URL: &str = "https://esa-worldcover.s3.eu-central-1.amazonaws.com";

#[derive(Debug, Clone)]
pub struct StacFetchOptions {
    pub aoi: Option<PathBuf>,
    pub bbox: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub max_cloud: f64,
    pub bands: String,
    pub platform: Option<String>,
    pub limit: usize,
    pub search_only: bool,
    pub clip_aoi: bool,
    pub epsg: Option<u32>,
    pub json_out: bool,
    pub out: PathBuf,
}

#[derive(Debug, Clone)]
pub struct WorldcoverFetchOptions {
    pub aoi: Option<PathBuf>,
    pub bbox: Option<String>,
    pub year: u16,
    pub max_tiles: usize,
    pub clip_aoi: bool,
    pub epsg: Option<u32>,
    pub json_out: bool,
    pub out: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StacSceneSummary {
    pub id: String,
    pub datetime: String,
    pub cloud_cover: f64,
    pub platform: String,
    pub assets: Vec<(String, String)>,
}

fn validate_iso_date(raw: &str, flag: &str) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        bail!("{flag} cannot be empty.");
    }
    // Accept YYYY-MM-DD or full RFC3339 timestamp
    if s.len() == 10 {
        let b = s.as_bytes();
        let valid = b[4] == b'-'
            && b[7] == b'-'
            && b[0..4].iter().all(|c| c.is_ascii_digit())
            && b[5..7].iter().all(|c| c.is_ascii_digit())
            && b[8..10].iter().all(|c| c.is_ascii_digit());
        if !valid {
            bail!("Invalid date '{s}' for {flag}. Expected YYYY-MM-DD (e.g. 2024-06-01).");
        }
        return Ok(s.to_string());
    }
    if s.contains('T') && s.len() >= 19 {
        return Ok(s.to_string());
    }
    bail!("Invalid date '{s}' for {flag}. Expected YYYY-MM-DD (e.g. 2024-06-01).");
}

pub fn build_stac_datetime(start: Option<&str>, end: Option<&str>) -> Result<Option<String>> {
    match (start, end) {
        (None, None) => Ok(None),
        (Some(s), Some(e)) => {
            let s_ok = validate_iso_date(s, "--start")?;
            let e_ok = validate_iso_date(e, "--end")?;
            let s_ts = if s_ok.len() == 10 {
                format!("{s_ok}T00:00:00Z")
            } else {
                s_ok
            };
            let e_ts = if e_ok.len() == 10 {
                format!("{e_ok}T23:59:59Z")
            } else {
                e_ok
            };
            if s_ts > e_ts {
                bail!("--start ({s}) must be on or before --end ({e}).");
            }
            Ok(Some(format!("{s_ts}/{e_ts}")))
        }
        (Some(s), None) => {
            let s_ok = validate_iso_date(s, "--start")?;
            let s_ts = if s_ok.len() == 10 {
                format!("{s_ok}T00:00:00Z")
            } else {
                s_ok
            };
            Ok(Some(format!("{s_ts}/..")))
        }
        (None, Some(e)) => {
            let e_ok = validate_iso_date(e, "--end")?;
            let e_ts = if e_ok.len() == 10 {
                format!("{e_ok}T23:59:59Z")
            } else {
                e_ok
            };
            Ok(Some(format!("../{e_ts}")))
        }
    }
}

pub fn normalize_sentinel_band(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "blue" | "b2" | "b02" => Ok("blue"),
        "green" | "b3" | "b03" => Ok("green"),
        "red" | "b4" | "b04" => Ok("red"),
        "rededge1" | "re1" | "b5" | "b05" => Ok("rededge1"),
        "rededge2" | "re2" | "b6" | "b06" => Ok("rededge2"),
        "rededge3" | "re3" | "b7" | "b07" => Ok("rededge3"),
        "nir" | "b8" | "b08" => Ok("nir"),
        "nir08" | "b8a" => Ok("nir08"),
        "swir1" | "swir16" | "b11" => Ok("swir16"),
        "swir2" | "swir22" | "b12" => Ok("swir22"),
        "scl" | "mask" => Ok("scl"),
        "visual" | "tci" | "rgb" => Ok("visual"),
        other => bail!(
            "Unsupported Sentinel-2 band '{other}'. Supported: blue (B02), green (B03), red (B04), rededge1 (B05), rededge2 (B06), rededge3 (B07), nir (B08), nir08 (B8A), swir16 (B11), swir22 (B12), scl, visual."
        ),
    }
}

pub fn normalize_landsat_band(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "coastal" | "b1" | "b01" => Ok("coastal"),
        "blue" | "b2" | "b02" => Ok("blue"),
        "green" | "b3" | "b03" => Ok("green"),
        "red" | "b4" | "b04" => Ok("red"),
        "nir" | "nir08" | "b5" | "b05" => Ok("nir08"),
        "swir1" | "swir16" | "b6" | "b06" => Ok("swir16"),
        "swir2" | "swir22" | "b7" | "b07" => Ok("swir22"),
        "lwir" | "lwir11" | "thermal" | "lst" | "st_b10" | "b10" => Ok("lwir11"),
        "qa" | "qa_pixel" => Ok("qa_pixel"),
        other => bail!(
            "Unsupported Landsat C2 L2 band '{other}'. Supported: coastal (B1), blue (B2), green (B3), red (B4), nir/nir08 (B5), swir16 (B6), swir22 (B7), lwir11/lst/B10, qa_pixel."
        ),
    }
}

pub fn parse_band_list(bands_csv: &str, is_landsat: bool) -> Result<Vec<&'static str>> {
    let mut out = Vec::new();
    for raw in bands_csv.split(',') {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let norm = if is_landsat {
            normalize_landsat_band(t)?
        } else {
            normalize_sentinel_band(t)?
        };
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    if out.is_empty() {
        bail!("--bands must contain at least one band name.");
    }
    Ok(out)
}

pub fn build_stac_search_body(
    collection: &str,
    bbox: (f64, f64, f64, f64),
    datetime: Option<&str>,
    max_cloud: f64,
    platforms: &[String],
    candidate_limit: usize,
) -> Value {
    let mut query = serde_json::Map::new();
    query.insert("eo:cloud_cover".into(), json!({ "lte": max_cloud }));
    if !platforms.is_empty() {
        query.insert("platform".into(), json!({ "in": platforms }));
    }
    let mut body = json!({
        "collections": [collection],
        "bbox": [bbox.0, bbox.1, bbox.2, bbox.3],
        "limit": candidate_limit.clamp(1, 50),
        "query": query,
    });
    if let Some(dt) = datetime {
        body.as_object_mut()
            .unwrap()
            .insert("datetime".into(), json!(dt));
    }
    body
}

pub fn parse_and_rank_stac_items(
    raw_json: &str,
    requested_bands: &[&str],
    sas_token: Option<&str>,
) -> Result<Vec<StacSceneSummary>> {
    let parsed: Value = serde_json::from_str(raw_json).context("Invalid STAC search JSON")?;
    let features = parsed
        .get("features")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut scenes = Vec::new();
    for feat in features {
        let id = feat
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown_scene")
            .to_string();
        let props = feat.get("properties");
        let datetime = props
            .and_then(|p| p.get("datetime"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let cloud_cover = props
            .and_then(|p| p.get("eo:cloud_cover"))
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);
        let platform = props
            .and_then(|p| p.get("platform"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let assets_obj = feat.get("assets").and_then(|v| v.as_object());
        let mut resolved_assets = Vec::new();
        if let Some(amap) = assets_obj {
            for &band in requested_bands {
                if let Some(href) = amap
                    .get(band)
                    .and_then(|a| a.get("href"))
                    .and_then(|h| h.as_str())
                {
                    let final_url = sign_url_with_sas(href, sas_token);
                    resolved_assets.push((band.to_string(), final_url));
                }
            }
        }
        scenes.push(StacSceneSummary {
            id,
            datetime,
            cloud_cover,
            platform,
            assets: resolved_assets,
        });
    }

    // Sort deterministically: lowest cloud cover first, then most recent acquisition date
    scenes.sort_by(|a, b| {
        a.cloud_cover
            .partial_cmp(&b.cloud_cover)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.datetime.cmp(&a.datetime))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(scenes)
}

pub fn sign_url_with_sas(href: &str, sas_token: Option<&str>) -> String {
    let Some(tok) = sas_token.map(str::trim).filter(|s| !s.is_empty()) else {
        return href.to_string();
    };
    let clean_tok = tok.trim_start_matches('?');
    if href.contains("sig=") {
        return href.to_string();
    }
    let sep = if href.contains('?') { '&' } else { '?' };
    format!("{href}{sep}{clean_tok}")
}

pub fn worldcover_tiles_for_bbox(
    bbox: (f64, f64, f64, f64),
    year: u16,
    base_url: &str,
) -> Result<Vec<(String, String)>> {
    let (version, y_str) = match year {
        2021 => ("v200", "2021"),
        2020 => ("v100", "2020"),
        other => bail!("Unsupported ESA WorldCover year '{other}'. Supported years: 2021, 2020."),
    };
    let (min_lon, min_lat, max_lon, max_lat) = bbox;
    let eps = 1e-9;
    let lat_start = (min_lat / 3.0).floor() as i32 * 3;
    let lat_end = (((max_lat - eps).max(min_lat)) / 3.0).floor() as i32 * 3;
    let lon_start = (min_lon / 3.0).floor() as i32 * 3;
    let lon_end = (((max_lon - eps).max(min_lon)) / 3.0).floor() as i32 * 3;

    let clean_base = base_url.trim_end_matches('/');
    let mut tiles = Vec::new();
    let mut lat = lat_start;
    while lat <= lat_end {
        let ns = if lat >= 0 {
            format!("N{:02}", lat)
        } else {
            format!("S{:02}", -lat)
        };
        let mut lon = lon_start;
        while lon <= lon_end {
            let ew = if lon >= 0 {
                format!("E{:03}", lon)
            } else {
                format!("W{:03}", -lon)
            };
            let tile = format!("{ns}{ew}");
            let url = format!(
                "{clean_base}/{version}/{y_str}/map/ESA_WorldCover_10m_{y_str}_{version}_{tile}_Map.tif"
            );
            tiles.push((tile, url));
            lon += 3;
        }
        lat += 3;
    }
    Ok(tiles)
}

fn sanitize_scene_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "scene".to_string()
    } else {
        trimmed.to_string()
    }
}

fn curl_post_json(url: &str, body: &Value) -> Result<String> {
    let payload = serde_json::to_string(body)?;
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "-A",
            "geokit-gis-cli/2.12 (+https://github.com/Penguncisurga/Geokit)",
            "--connect-timeout",
            "15",
            "--max-time",
            "45",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-H",
            "Accept: application/geo+json, application/json",
            "--data-raw",
            &payload,
            "--",
            url,
        ])
        .output()
        .context("Failed to execute `curl`. Ensure curl is available on PATH.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("STAC POST request to {url} failed: {err}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn curl_get_text(url: &str) -> Result<String> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "-A",
            "geokit-gis-cli/2.12 (+https://github.com/Penguncisurga/Geokit)",
            "--connect-timeout",
            "15",
            "--max-time",
            "30",
            "--",
            url,
        ])
        .output()
        .context("Failed to execute `curl`.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("HTTP GET request to {url} failed: {err}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn fetch_planetary_computer_sas(sas_url: &str) -> Result<String> {
    let raw = curl_get_text(sas_url).with_context(|| {
        format!("Failed to obtain free Planetary Computer SAS token from {sas_url}")
    })?;
    let v: Value = serde_json::from_str(&raw).context("Invalid SAS token JSON response")?;
    let tok = v
        .get("token")
        .and_then(|t| t.as_str())
        .filter(|s| !s.trim().is_empty())
        .context("Planetary Computer SAS response missing 'token' field")?;
    Ok(tok.to_string())
}

/// Attempts fast cloud-native COG windowed download directly over HTTP range requests via GDAL `/vsicurl/`.
/// Returns `Ok(true)` if downloaded & clipped cleanly, `Ok(false)` if GDAL is unavailable or `/vsicurl/` failed
/// (caller then falls back to full `curl_download` + local clip).
fn try_gdal_vsicurl_clip(url: &str, aoi_path: &Path, target_epsg: Option<u32>, dst: &Path) -> bool {
    let Some(gdalwarp) = detect_gdal().gdalwarp else {
        return false;
    };
    let part = dst.with_extension("tif.part");
    let _ = fs::remove_file(&part);
    let vsi_src = format!("/vsicurl/{url}");
    let mut cmd = Command::new(gdalwarp);
    cmd.env("GDAL_DISABLE_READDIR_ON_OPEN", "EMPTY_DIR")
        .env("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", ".tif,.TIF,.tiff")
        .args([
            "-overwrite",
            "-cutline",
            &aoi_path.to_string_lossy(),
            "-crop_to_cutline",
            "-co",
            "COMPRESS=LZW",
            "-co",
            "TILED=YES",
        ]);
    if let Some(code) = target_epsg {
        cmd.args(["-t_srs", &format!("EPSG:{code}")]);
    }
    cmd.arg(&vsi_src).arg(&part);
    let ok = cmd.output().map(|o| o.status.success()).unwrap_or(false)
        && fs::metadata(&part).map(|m| m.len()).unwrap_or(0) > 0;
    if ok && fs::rename(&part, dst).is_ok() {
        return true;
    }
    let _ = fs::remove_file(&part);
    false
}

fn clip_and_reproject_local(
    src_tif: &Path,
    aoi_path: &Path,
    target_epsg: Option<u32>,
    dst_tif: &Path,
) -> Result<()> {
    let exe = std::env::current_exe().context("Cannot locate geokit binary")?;
    let working = if let Some(code) = target_epsg {
        let proj_tmp = dst_tif.with_extension(format!("epsg{code}.tmp.tif"));
        let _ = fs::remove_file(&proj_tmp);
        let st = Command::new(&exe)
            .args([
                "--overwrite",
                "gp",
                "project",
                &src_tif.to_string_lossy(),
                "--epsg",
                &code.to_string(),
                "--out",
                &proj_tmp.to_string_lossy(),
            ])
            .status()?;
        if !st.success() {
            bail!(
                "Auto-reproject to EPSG:{code} failed for {}",
                src_tif.display()
            );
        }
        proj_tmp
    } else {
        src_tif.to_path_buf()
    };

    let st = Command::new(&exe)
        .args([
            "--overwrite",
            "gp",
            "clip",
            &working.to_string_lossy(),
            "--aoi",
            &aoi_path.to_string_lossy(),
            "--out",
            &dst_tif.to_string_lossy(),
        ])
        .status()?;
    if target_epsg.is_some() {
        let _ = fs::remove_file(&working);
    }
    if !st.success() {
        bail!("Auto-clip to AOI failed for {}", src_tif.display());
    }
    Ok(())
}

fn resolve_target_epsg(aoi: Option<&Path>, epsg: Option<u32>) -> Option<u32> {
    epsg.or_else(|| {
        aoi.and_then(detect_utm_from_prj).map(|(z, south)| {
            if south {
                32700 + z as u32
            } else {
                32600 + z as u32
            }
        })
    })
}

pub fn run_stac_fetch(sensor: &str, opts: StacFetchOptions) -> Result<()> {
    let is_landsat = sensor == "landsat";
    if !(0.0..=100.0).contains(&opts.max_cloud) || !opts.max_cloud.is_finite() {
        bail!("--max-cloud must be between 0 and 100.");
    }
    if opts.limit == 0 || opts.limit > 25 {
        bail!("--limit must be between 1 and 25.");
    }
    if opts.clip_aoi && opts.aoi.is_none() {
        bail!("--clip-aoi requires --aoi <polygon.shp|.geojson>.");
    }

    let bbox = resolve_bbox(opts.aoi.as_deref(), opts.bbox.as_deref())?;
    let datetime = build_stac_datetime(opts.start.as_deref(), opts.end.as_deref())?;
    let bands = parse_band_list(&opts.bands, is_landsat)?;

    let platforms: Vec<String> = opts
        .platform
        .as_deref()
        .map(|p| {
            p.split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let (stac_url, collection, sas_token) = if is_landsat {
        let url = std::env::var("GEOKIT_LANDSAT_STAC_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_LANDSAT_STAC_URL.to_string());
        let sas_url = std::env::var("GEOKIT_LANDSAT_SAS_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_LANDSAT_SAS_URL.to_string());
        let tok = if opts.search_only {
            None
        } else {
            Some(fetch_planetary_computer_sas(&sas_url)?)
        };
        (url, "landsat-c2-l2", tok)
    } else {
        let url = std::env::var("GEOKIT_SENTINEL_STAC_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SENTINEL_STAC_URL.to_string());
        (url, "sentinel-2-l2a", None)
    };

    let candidate_limit = (opts.limit.saturating_mul(10)).clamp(20, 50);
    let body = build_stac_search_body(
        collection,
        bbox,
        datetime.as_deref(),
        opts.max_cloud,
        &platforms,
        candidate_limit,
    );

    if !opts.json_out {
        println!(
            "{} Searching {} STAC (bbox: {:.4},{:.4},{:.4},{:.4}, max_cloud <= {:.1}%)...",
            format!("[fetch {sensor}]").cyan().bold(),
            collection,
            bbox.0,
            bbox.1,
            bbox.2,
            bbox.3,
            opts.max_cloud
        );
    }

    let raw_resp = curl_post_json(&stac_url, &body)?;
    let mut scenes = parse_and_rank_stac_items(&raw_resp, &bands, sas_token.as_deref())?;
    if scenes.is_empty() {
        bail!(
            "No {collection} scenes found matching bbox ({:.4},{:.4},{:.4},{:.4}) with cloud cover <= {:.1}%{}. Try raising --max-cloud or widening --start/--end.",
            bbox.0,
            bbox.1,
            bbox.2,
            bbox.3,
            opts.max_cloud,
            datetime
                .as_deref()
                .map(|d| format!(" in {d}"))
                .unwrap_or_default()
        );
    }

    scenes.truncate(opts.limit);

    if opts.search_only {
        let report = json!({
            "ok": true,
            "source": sensor,
            "collection": collection,
            "search_only": true,
            "bbox": [bbox.0, bbox.1, bbox.2, bbox.3],
            "max_cloud": opts.max_cloud,
            "matched_count": scenes.len(),
            "scenes": scenes.iter().map(|s| json!({
                "id": s.id,
                "datetime": s.datetime,
                "cloud_cover": s.cloud_cover,
                "platform": s.platform,
                "available_requested_bands": s.assets.iter().map(|(b, _)| b).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        });
        if opts.json_out {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            println!(
                "{} Found {} top scene(s) (sorted by lowest cloud cover):",
                "[OK]".green().bold(),
                scenes.len()
            );
            for (i, s) in scenes.iter().enumerate() {
                println!(
                    "  {}. {} | {} | cloud: {:.2}% | bands: {}",
                    i + 1,
                    s.id,
                    s.datetime,
                    s.cloud_cover,
                    s.assets
                        .iter()
                        .map(|(b, _)| b.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                );
            }
        }
        return Ok(());
    }

    fs::create_dir_all(&opts.out)?;
    let overwrite = crate::engine::overwrite_enabled();
    let target_epsg = resolve_target_epsg(opts.aoi.as_deref(), opts.epsg);
    let mut downloaded_records = Vec::new();

    for scene in &scenes {
        let scene_dir = opts.out.join(sanitize_scene_id(&scene.id));
        fs::create_dir_all(&scene_dir)?;
        let mut band_files = Vec::new();

        for (band, url) in &scene.assets {
            let suffix = if opts.clip_aoi {
                "_clipped.tif"
            } else {
                ".tif"
            };
            let dst = scene_dir.join(format!("{band}{suffix}"));
            if dst.exists() && !overwrite {
                bail!(
                    "Output already exists: '{}'. Pass --overwrite to replace it.",
                    dst.display()
                );
            }

            if !opts.json_out {
                println!(
                    "{} Downloading {} [{}] (cloud {:.1}%) -> {}",
                    format!("[fetch {sensor}]").cyan().bold(),
                    scene.id,
                    band,
                    scene.cloud_cover,
                    dst.display()
                );
            }

            let mut used_vsicurl = false;
            if opts.clip_aoi {
                if let Some(aoi_path) = opts.aoi.as_deref() {
                    if try_gdal_vsicurl_clip(url, aoi_path, target_epsg, &dst) {
                        used_vsicurl = true;
                    } else {
                        let raw_tmp = scene_dir.join(format!("_{band}_raw.tif"));
                        curl_download(url, &raw_tmp)?;
                        clip_and_reproject_local(&raw_tmp, aoi_path, target_epsg, &dst)?;
                        let _ = fs::remove_file(&raw_tmp);
                    }
                }
            } else {
                curl_download(url, &dst)?;
            }

            band_files.push(json!({
                "band": band,
                "path": dst.to_string_lossy(),
                "clipped_to_aoi": opts.clip_aoi,
                "vsicurl_windowed": used_vsicurl,
            }));
        }

        downloaded_records.push(json!({
            "id": scene.id,
            "datetime": scene.datetime,
            "cloud_cover": scene.cloud_cover,
            "platform": scene.platform,
            "dir": scene_dir.to_string_lossy(),
            "files": band_files,
        }));
    }

    let manifest = json!({
        "ok": true,
        "source": sensor,
        "collection": collection,
        "bbox": [bbox.0, bbox.1, bbox.2, bbox.3],
        "datetime": datetime,
        "max_cloud": opts.max_cloud,
        "bands": bands,
        "clip_aoi": opts.clip_aoi,
        "target_epsg": target_epsg,
        "scenes": downloaded_records,
    });
    let manifest_path = opts.out.join("stac_manifest.json");
    fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;

    if opts.json_out {
        println!("{}", serde_json::to_string_pretty(&manifest)?);
    } else {
        println!(
            "{} Downloaded {} {} scene(s) -> {} (manifest: {})",
            "[OK]".green().bold(),
            scenes.len(),
            collection,
            opts.out.display(),
            manifest_path.display()
        );
    }
    Ok(())
}

pub fn run_worldcover_fetch(opts: WorldcoverFetchOptions) -> Result<()> {
    if opts.clip_aoi && opts.aoi.is_none() {
        bail!("--clip-aoi requires --aoi <polygon.shp|.geojson>.");
    }
    let bbox = resolve_bbox(opts.aoi.as_deref(), opts.bbox.as_deref())?;
    let base_url = std::env::var("GEOKIT_WORLDCOVER_BASE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_WORLDCOVER_BASE_URL.to_string());
    let tiles = worldcover_tiles_for_bbox(bbox, opts.year, &base_url)?;
    if tiles.is_empty() || tiles.len() > opts.max_tiles {
        bail!(
            "Requested AOI spans {} ESA WorldCover 3x3-degree tile(s), exceeding --max-tiles {}. Narrow your --aoi/--bbox or raise --max-tiles explicitly.",
            tiles.len(),
            opts.max_tiles
        );
    }

    fs::create_dir_all(&opts.out)?;
    let overwrite = crate::engine::overwrite_enabled();
    let target_epsg = resolve_target_epsg(opts.aoi.as_deref(), opts.epsg);
    let mut downloaded = Vec::new();

    for (tile, url) in &tiles {
        let dst = opts
            .out
            .join(format!("worldcover_{}_{tile}.tif", opts.year));
        if dst.is_file() && !overwrite {
            if !opts.json_out {
                println!(
                    "{} Reusing existing WorldCover tile -> {}",
                    "[fetch worldcover]".cyan().bold(),
                    dst.display()
                );
            }
        } else {
            if !opts.json_out {
                println!(
                    "{} Downloading ESA WorldCover 10m ({}) tile {tile}...",
                    "[fetch worldcover]".cyan().bold(),
                    opts.year
                );
            }
            curl_download(url, &dst)?;
        }
        downloaded.push(dst);
    }

    let mut clipped_path: Option<PathBuf> = None;
    if opts.clip_aoi {
        let aoi_path = opts.aoi.as_deref().unwrap();
        let clipped_out = opts
            .out
            .join(format!("worldcover_{}_aoi_clipped.tif", opts.year));
        if clipped_out.exists() && !overwrite {
            bail!(
                "Output already exists: '{}'. Pass --overwrite to replace it.",
                clipped_out.display()
            );
        }
        let exe = std::env::current_exe().context("Cannot locate geokit binary")?;
        let merged_tmp = opts.out.join("_merged_worldcover.tif");
        let _ = fs::remove_file(&merged_tmp);

        let working = if downloaded.len() > 1 {
            let st = Command::new(&exe)
                .args([
                    "--overwrite",
                    "raster",
                    "mosaic",
                    &opts.out.to_string_lossy(),
                    "--out",
                    &merged_tmp.to_string_lossy(),
                ])
                .status()?;
            if !st.success() {
                bail!("Auto-mosaic failed for ESA WorldCover tiles.");
            }
            merged_tmp.clone()
        } else {
            downloaded[0].clone()
        };

        clip_and_reproject_local(&working, aoi_path, target_epsg, &clipped_out)?;
        let _ = fs::remove_file(&merged_tmp);
        clipped_path = Some(clipped_out);
    }

    let legend = json!({
        "10": "Tree cover",
        "20": "Shrubland",
        "30": "Grassland",
        "40": "Cropland",
        "50": "Built-up",
        "60": "Bare / sparse vegetation",
        "70": "Snow and ice",
        "80": "Permanent water bodies",
        "90": "Herbaceous wetland",
        "95": "Mangroves",
        "100": "Moss and lichen"
    });
    let manifest = json!({
        "ok": true,
        "source": "esa-worldcover-10m",
        "year": opts.year,
        "bbox": [bbox.0, bbox.1, bbox.2, bbox.3],
        "tile_count": downloaded.len(),
        "tiles": downloaded.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
        "clipped_out": clipped_path.as_ref().map(|p| p.to_string_lossy()),
        "target_epsg": target_epsg,
        "classes": legend,
    });
    let manifest_path = opts.out.join("worldcover_manifest.json");
    fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;

    if opts.json_out {
        println!("{}", serde_json::to_string_pretty(&manifest)?);
    } else if let Some(ref cp) = clipped_path {
        println!(
            "{} ESA WorldCover 10m ({}) clipped -> {} (legend: {})",
            "[OK]".green().bold(),
            opts.year,
            cp.display(),
            manifest_path.display()
        );
    } else {
        println!(
            "{} Downloaded {} ESA WorldCover 10m ({}) tile(s) -> {} (legend: {})",
            "[OK]".green().bold(),
            downloaded.len(),
            opts.year,
            opts.out.display(),
            manifest_path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_band_aliases_and_datetime_builder() {
        assert_eq!(
            parse_band_list("B02,green,B04,B08,B11,SCL", false).unwrap(),
            vec!["blue", "green", "red", "nir", "swir16", "scl"]
        );
        assert_eq!(
            parse_band_list("B4,nir,swir1,B10,qa", true).unwrap(),
            vec!["red", "nir08", "swir16", "lwir11", "qa_pixel"]
        );
        assert!(parse_band_list("not_a_band", false).is_err());

        assert_eq!(
            build_stac_datetime(Some("2024-01-01"), Some("2024-06-30")).unwrap(),
            Some("2024-01-01T00:00:00Z/2024-06-30T23:59:59Z".into())
        );
        assert_eq!(
            build_stac_datetime(Some("2024-01-01"), None).unwrap(),
            Some("2024-01-01T00:00:00Z/..".into())
        );
        assert!(build_stac_datetime(Some("2025-01-01"), Some("2024-01-01")).is_err());
        assert!(build_stac_datetime(Some("bad-date"), None).is_err());
    }

    #[test]
    fn test_stac_ranking_sas_signing_and_worldcover_tile_grid() {
        let mock_resp = r#"{
            "type": "FeatureCollection",
            "features": [
                {
                    "id": "S2A_CLOUDY",
                    "properties": { "datetime": "2024-08-10T02:55:00Z", "eo:cloud_cover": 9.5, "platform": "sentinel-2a" },
                    "assets": { "red": { "href": "https://example.com/a/B04.tif" }, "nir": { "href": "https://example.com/a/B08.tif" } }
                },
                {
                    "id": "S2B_CLEAR_NEW",
                    "properties": { "datetime": "2024-09-12T02:55:00Z", "eo:cloud_cover": 1.2, "platform": "sentinel-2b" },
                    "assets": { "red": { "href": "https://example.com/b/B04.tif" }, "nir": { "href": "https://example.com/b/B08.tif" } }
                },
                {
                    "id": "S2A_CLEAR_OLD",
                    "properties": { "datetime": "2024-07-01T02:55:00Z", "eo:cloud_cover": 1.2, "platform": "sentinel-2a" },
                    "assets": { "red": { "href": "https://example.com/c/B04.tif" }, "nir": { "href": "https://example.com/c/B08.tif" } }
                }
            ]
        }"#;

        let ranked =
            parse_and_rank_stac_items(mock_resp, &["red", "nir"], Some("se=2026&sig=abc")).unwrap();
        assert_eq!(ranked.len(), 3);
        // Lowest cloud cover first, tie broken by newest datetime!
        assert_eq!(ranked[0].id, "S2B_CLEAR_NEW");
        assert_eq!(ranked[1].id, "S2A_CLEAR_OLD");
        assert_eq!(ranked[2].id, "S2A_CLOUDY");
        assert_eq!(
            ranked[0].assets[0].1,
            "https://example.com/b/B04.tif?se=2026&sig=abc"
        );
        // Existing query string preserves '&' and avoids double-signing
        assert_eq!(
            sign_url_with_sas("https://x.com/f.tif?foo=1", Some("?se=1&sig=z")),
            "https://x.com/f.tif?foo=1&se=1&sig=z"
        );
        assert_eq!(
            sign_url_with_sas("https://x.com/f.tif?sig=already", Some("sig=new")),
            "https://x.com/f.tif?sig=already"
        );

        // WorldCover 3x3-degree tile grid checks (Java S09E108 + equatorial boundary)
        let tiles = worldcover_tiles_for_bbox(
            (110.1, -7.1, 110.4, -6.9),
            2021,
            DEFAULT_WORLDCOVER_BASE_URL,
        )
        .unwrap();
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].0, "S09E108");
        assert!(tiles[0]
            .1
            .ends_with("/v200/2021/map/ESA_WorldCover_10m_2021_v200_S09E108_Map.tif"));

        // Exact boundary (-9..-6, 108..111) must stay 1 tile, not leak into S06/E111
        let exact = worldcover_tiles_for_bbox(
            (108.0, -9.0, 111.0, -6.0),
            2020,
            DEFAULT_WORLDCOVER_BASE_URL,
        )
        .unwrap();
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].0, "S09E108");
        assert!(exact[0].1.contains("/v100/2020/map/"));
    }
}
