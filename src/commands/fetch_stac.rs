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
    pub allow_partial: bool,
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
    pub missing_bands: Vec<String>,
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Converts a validated Gregorian calendar date + UTC time into Unix epoch seconds
/// (Howard Hinnant's exact civil-from-days algorithm) for strict chronological comparison.
fn civil_to_epoch_secs(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> i64 {
    let y = year as i64 - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + (doe as i64) - 719_468;
    days * 86_400 + (hour as i64) * 3600 + (min as i64) * 60 + (sec as i64)
}

/// Strictly validates either a calendar date (`YYYY-MM-DD`) or RFC 3339 timestamp
/// (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)`), returning `(normalized_rfc3339, utc_epoch_secs)`.
fn parse_iso_date_or_rfc3339(raw: &str, flag: &str, end_of_day: bool) -> Result<(String, i64)> {
    let s = raw.trim();
    if s.len() < 10 {
        bail!("Invalid date '{s}' for {flag}. Expected YYYY-MM-DD or RFC 3339 timestamp (e.g. 2024-06-01 or 2024-06-01T00:00:00Z).");
    }
    let date_part = &s[..10];
    let db = date_part.as_bytes();
    if db[4] != b'-'
        || db[7] != b'-'
        || !db[0..4].iter().all(|c| c.is_ascii_digit())
        || !db[5..7].iter().all(|c| c.is_ascii_digit())
        || !db[8..10].iter().all(|c| c.is_ascii_digit())
    {
        bail!("Invalid date '{s}' for {flag}. Expected YYYY-MM-DD (e.g. 2024-06-01).");
    }
    let year: i32 = date_part[0..4].parse()?;
    let month: u32 = date_part[5..7].parse()?;
    let day: u32 = date_part[8..10].parse()?;
    if !(1900..=2100).contains(&year) {
        bail!("Year {year} out of valid range (1900..=2100) for {flag}.");
    }
    let max_day = days_in_month(year, month);
    if !(1..=12).contains(&month) || day < 1 || day > max_day {
        bail!("Invalid calendar date '{date_part}' for {flag} (month {month}, day {day}).");
    }

    if s.len() == 10 {
        let (h, mi, sc) = if end_of_day { (23, 59, 59) } else { (0, 0, 0) };
        let norm = format!("{date_part}T{h:02}:{mi:02}:{sc:02}Z");
        let epoch = civil_to_epoch_secs(year, month, day, h, mi, sc);
        return Ok((norm, epoch));
    }

    let rest = &s[10..];
    if !rest.starts_with('T') && !rest.starts_with('t') {
        bail!("Invalid RFC 3339 timestamp '{s}' for {flag}: expected 'T' separator after date.");
    }
    let time_tz = &rest[1..];
    if time_tz.len() < 9 {
        bail!("Invalid RFC 3339 timestamp '{s}' for {flag}: expected HH:MM:SSZ or HH:MM:SS±HH:MM.");
    }
    let tb = time_tz.as_bytes();
    if tb[2] != b':'
        || tb[5] != b':'
        || !tb[0..2].iter().all(|c| c.is_ascii_digit())
        || !tb[3..5].iter().all(|c| c.is_ascii_digit())
        || !tb[6..8].iter().all(|c| c.is_ascii_digit())
    {
        bail!("Invalid RFC 3339 time component in '{s}' for {flag}.");
    }
    let hour: u32 = time_tz[0..2].parse()?;
    let min: u32 = time_tz[3..5].parse()?;
    let sec: u32 = time_tz[6..8].parse()?;
    if hour > 23 || min > 59 || sec > 59 {
        bail!("Invalid RFC 3339 clock time {hour:02}:{min:02}:{sec:02} in '{s}' for {flag}.");
    }

    let mut idx = 8usize;
    if time_tz.as_bytes().get(idx) == Some(&b'.') {
        idx += 1;
        let frac_start = idx;
        while idx < time_tz.len() && time_tz.as_bytes()[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            bail!("Invalid fractional seconds in RFC 3339 timestamp '{s}' for {flag}.");
        }
    }

    let tz = &time_tz[idx..];
    let offset_secs: i64 = if tz == "Z" || tz == "z" {
        0
    } else if tz.len() == 6 && (tz.starts_with('+') || tz.starts_with('-')) {
        let sign = if tz.starts_with('+') { 1i64 } else { -1i64 };
        let tzb = tz.as_bytes();
        if tzb[3] != b':'
            || !tzb[1..3].iter().all(|c| c.is_ascii_digit())
            || !tzb[4..6].iter().all(|c| c.is_ascii_digit())
        {
            bail!("Invalid timezone offset '{tz}' in '{s}' for {flag}.");
        }
        let oh: u32 = tz[1..3].parse()?;
        let om: u32 = tz[4..6].parse()?;
        if oh > 23 || om > 59 {
            bail!("Timezone offset '{tz}' out of range in '{s}' for {flag}.");
        }
        sign * ((oh as i64) * 3600 + (om as i64) * 60)
    } else {
        bail!(
            "Invalid or missing RFC 3339 timezone in '{s}' for {flag} (expected 'Z' or '+HH:MM'/'-HH:MM')."
        );
    };

    let utc_epoch = civil_to_epoch_secs(year, month, day, hour, min, sec) - offset_secs;
    Ok((s.to_string(), utc_epoch))
}

pub fn build_stac_datetime(start: Option<&str>, end: Option<&str>) -> Result<Option<String>> {
    match (start, end) {
        (None, None) => Ok(None),
        (Some(s), Some(e)) => {
            let (s_ts, s_ep) = parse_iso_date_or_rfc3339(s, "--start", false)?;
            let (e_ts, e_ep) = parse_iso_date_or_rfc3339(e, "--end", true)?;
            if s_ep > e_ep {
                bail!("--start ({s}) must be on or before --end ({e}).");
            }
            Ok(Some(format!("{s_ts}/{e_ts}")))
        }
        (Some(s), None) => {
            let (s_ts, _) = parse_iso_date_or_rfc3339(s, "--start", false)?;
            Ok(Some(format!("{s_ts}/..")))
        }
        (None, Some(e)) => {
            let (e_ts, _) = parse_iso_date_or_rfc3339(e, "--end", true)?;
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
    if let (Some(dt), Some(obj)) = (datetime, body.as_object_mut()) {
        obj.insert("datetime".into(), json!(dt));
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
        let mut missing_bands = Vec::new();
        for &band in requested_bands {
            if let Some(href) = assets_obj
                .and_then(|amap| amap.get(band))
                .and_then(|a| a.get("href"))
                .and_then(|h| h.as_str())
            {
                let final_url = sign_url_with_sas(href, sas_token);
                resolved_assets.push((band.to_string(), final_url));
            } else {
                missing_bands.push(band.to_string());
            }
        }
        scenes.push(StacSceneSummary {
            id,
            datetime,
            cloud_cover,
            platform,
            assets: resolved_assets,
            missing_bands,
        });
    }

    // Sort deterministically: complete scenes (fewest missing bands) first, then lowest cloud cover, then newest date
    scenes.sort_by(|a, b| {
        a.missing_bands
            .len()
            .cmp(&b.missing_bands.len())
            .then_with(|| {
                a.cloud_cover
                    .partial_cmp(&b.cloud_cover)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.datetime.cmp(&a.datetime))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(scenes)
}

/// Checks whether an existing local raster file has a valid TIFF/GeoTIFF/BigTIFF magic header.
pub fn is_valid_geotiff(path: &Path) -> bool {
    let Ok(mut fh) = fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = fh.metadata() else {
        return false;
    };
    if meta.len() < 8 {
        return false;
    }
    let mut magic = [0u8; 4];
    use std::io::Read;
    if fh.read_exact(&mut magic).is_err() {
        return false;
    }
    matches!(&magic, b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+")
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
            "--noproxy",
            "127.0.0.1,localhost",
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
            "--noproxy",
            "127.0.0.1,localhost",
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

/// Clips (and reprojects) a raster to the AOI with one `gdalwarp -cutline -crop_to_cutline` call.
/// `src` is a `/vsicurl/` URL (cloud-native COG window over HTTP range requests) or a local file.
/// Every band of a scene must go through this same call: a band clipped another way lands on a
/// grid shifted by a pixel (seen with LE07 2001: 515x442 vs 516x443).
/// Returns false if GDAL is unavailable or gdalwarp failed; nothing is left behind then.
fn gdalwarp_clip(src: &str, aoi_path: &Path, target_epsg: Option<u32>, dst: &Path) -> bool {
    let gdal = detect_gdal();
    let Some(ref gdalwarp) = gdal.gdalwarp else {
        return false;
    };
    let part = dst.with_extension("tif.part");
    let _ = fs::remove_file(&part);
    let mut cmd = Command::new(gdalwarp);
    crate::engine::gdal::apply_gdal_env(&mut cmd, &gdal);
    cmd.env("GDAL_DISABLE_READDIR_ON_OPEN", "EMPTY_DIR")
        .env("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", ".tif,.TIF,.tiff")
        .args([
            // The output ends in `.part`, from which GDAL cannot guess a driver: without
            // `-of GTiff` gdalwarp always failed and every band was downloaded whole.
            "-of",
            "GTiff",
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
    cmd.arg(src).arg(&part);
    let ok = cmd.output().map(|o| o.status.success()).unwrap_or(false)
        && fs::metadata(&part).map(|m| m.len()).unwrap_or(0) > 0;
    if ok && fs::rename(&part, dst).is_ok() {
        return true;
    }
    let _ = fs::remove_file(&part);
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipMethod {
    /// gdalwarp over HTTP range requests: only the AOI window is downloaded.
    GdalwarpVsicurl,
    /// Whole band downloaded, then the same gdalwarp call on the local file.
    GdalwarpLocal,
    /// No GDAL: `geokit gp project` + `gp clip`.
    GeokitProjectClip,
}

impl ClipMethod {
    fn as_str(self) -> &'static str {
        match self {
            ClipMethod::GdalwarpVsicurl => "gdalwarp-vsicurl",
            ClipMethod::GdalwarpLocal => "gdalwarp-local",
            ClipMethod::GeokitProjectClip => "geokit-project-clip",
        }
    }
}

/// One band clipped to the AOI. When `/vsicurl/` fails, the band is downloaded whole and
/// clipped by the same gdalwarp call, so it stays on the grid of the other bands.
fn clip_band(
    url: &str,
    aoi_path: &Path,
    target_epsg: Option<u32>,
    scene_dir: &Path,
    band: &str,
    dst: &Path,
) -> Result<ClipMethod> {
    if gdalwarp_clip(&format!("/vsicurl/{url}"), aoi_path, target_epsg, dst) {
        return Ok(ClipMethod::GdalwarpVsicurl);
    }
    let raw_tmp = scene_dir.join(format!("_{band}_raw.tif"));
    if let Err(e) = curl_download(url, &raw_tmp) {
        remove_with_sidecars(&raw_tmp);
        return Err(e);
    }
    let res = if gdalwarp_clip(&raw_tmp.to_string_lossy(), aoi_path, target_epsg, dst) {
        Ok(ClipMethod::GdalwarpLocal)
    } else {
        clip_and_reproject_local(&raw_tmp, aoi_path, target_epsg, dst)
            .map(|()| ClipMethod::GeokitProjectClip)
    };
    remove_with_sidecars(&raw_tmp);
    res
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
        remove_with_sidecars(&proj_tmp);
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
            remove_with_sidecars(&proj_tmp);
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
        remove_with_sidecars(&working);
    }
    if !st.success() {
        bail!("Auto-clip to AOI failed for {}", src_tif.display());
    }
    Ok(())
}

/// Removes a temporary raster and the files GDAL/ArcGIS write beside it
/// (`x.tif.aux.xml`, `x.tif.xml`, `x.tif.ovr`, `x.tfw`): every file named `<stem>.*`.
fn remove_with_sidecars(path: &Path) {
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().and_then(|s| s.to_str())) else {
        let _ = fs::remove_file(path);
        return;
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let prefix = format!("{stem}.");
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let is_file = entry.file_type().is_ok_and(|t| t.is_file());
        if is_file && entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = fs::remove_file(entry.path());
        }
    }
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
    crate::gis::validate_within_workspace_root(&opts.out)?;
    if let Some(a) = opts.aoi.as_deref() {
        crate::gis::validate_within_workspace_root(a)?;
    }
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
    let all_scenes = parse_and_rank_stac_items(&raw_resp, &bands, sas_token.as_deref())?;
    if all_scenes.is_empty() {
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

    let mut scenes: Vec<StacSceneSummary> = if opts.allow_partial {
        all_scenes
            .iter()
            .filter(|s| !s.assets.is_empty())
            .cloned()
            .collect()
    } else {
        all_scenes
            .iter()
            .filter(|s| s.missing_bands.is_empty())
            .cloned()
            .collect()
    };

    if scenes.is_empty() {
        let best = &all_scenes[0];
        if opts.allow_partial {
            bail!(
                "None of the {} matching {collection} scene(s) contained any of the requested bands ({}).",
                all_scenes.len(),
                bands.join(",")
            );
        }
        bail!(
            "Found {} {collection} scene(s), but NONE contain all requested bands ({}). Best candidate '{}' is missing: [{}]. Adjust --bands or pass --allow-partial to allow incomplete scenes.",
            all_scenes.len(),
            bands.join(","),
            best.id,
            best.missing_bands.join(", ")
        );
    }

    scenes.truncate(opts.limit);
    let any_partial = scenes.iter().any(|s| !s.missing_bands.is_empty());

    if opts.search_only {
        let report = json!({
            "ok": true,
            "partial": any_partial,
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
                "complete": s.missing_bands.is_empty(),
                "available_requested_bands": s.assets.iter().map(|(b, _)| b).collect::<Vec<_>>(),
                "missing_bands": s.missing_bands,
            })).collect::<Vec<_>>(),
        });
        if opts.json_out {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            println!(
                "{} Found {} top scene(s) (sorted by band completeness & lowest cloud cover):",
                "[OK]".green().bold(),
                scenes.len()
            );
            for (i, s) in scenes.iter().enumerate() {
                let missing_note = if s.missing_bands.is_empty() {
                    String::new()
                } else {
                    format!(" | MISSING: {}", s.missing_bands.join(","))
                };
                println!(
                    "  {}. {} | {} | cloud: {:.2}% | bands: {}{}",
                    i + 1,
                    s.id,
                    s.datetime,
                    s.cloud_cover,
                    s.assets
                        .iter()
                        .map(|(b, _)| b.as_str())
                        .collect::<Vec<_>>()
                        .join(","),
                    missing_note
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

            let mut clip_method = None;
            if opts.clip_aoi {
                if let Some(aoi_path) = opts.aoi.as_deref() {
                    clip_method = Some(clip_band(
                        url,
                        aoi_path,
                        target_epsg,
                        &scene_dir,
                        band,
                        &dst,
                    )?);
                }
            } else {
                curl_download(url, &dst)?;
            }

            band_files.push(json!({
                "band": band,
                "path": dst.to_string_lossy(),
                "clipped_to_aoi": opts.clip_aoi,
                "vsicurl_windowed": clip_method == Some(ClipMethod::GdalwarpVsicurl),
                "clip_method": clip_method.map(ClipMethod::as_str),
            }));
        }

        downloaded_records.push(json!({
            "id": scene.id,
            "datetime": scene.datetime,
            "cloud_cover": scene.cloud_cover,
            "platform": scene.platform,
            "complete": scene.missing_bands.is_empty(),
            "missing_bands": scene.missing_bands,
            "dir": scene_dir.to_string_lossy(),
            "files": band_files,
        }));
    }

    let manifest = json!({
        "ok": !any_partial,
        "partial": any_partial,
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
        if any_partial {
            eprintln!(
                "{} Partial download (--allow-partial): some requested bands were missing; see missing_bands in {}",
                "[WARN]".yellow().bold(),
                manifest_path.display()
            );
        }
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
    crate::gis::validate_within_workspace_root(&opts.out)?;
    if let Some(a) = opts.aoi.as_deref() {
        crate::gis::validate_within_workspace_root(a)?;
    }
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
            if is_valid_geotiff(&dst) {
                if !opts.json_out {
                    println!(
                        "{} Reusing verified WorldCover tile -> {}",
                        "[fetch worldcover]".cyan().bold(),
                        dst.display()
                    );
                }
            } else {
                eprintln!(
                    "{} Existing tile '{}' failed GeoTIFF header check; re-downloading cleanly...",
                    "[WARN]".yellow().bold(),
                    dst.display()
                );
                let _ = fs::remove_file(&dst);
                curl_download(url, &dst)?;
                if !is_valid_geotiff(&dst) {
                    let _ = fs::remove_file(&dst);
                    bail!("Downloaded WorldCover tile {tile} is not a valid GeoTIFF.");
                }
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
            if !is_valid_geotiff(&dst) {
                let _ = fs::remove_file(&dst);
                bail!("Downloaded WorldCover tile {tile} is not a valid GeoTIFF.");
            }
        }
        downloaded.push(dst);
    }

    let mut clipped_path: Option<PathBuf> = None;
    if opts.clip_aoi {
        let aoi_path = opts
            .aoi
            .as_deref()
            .context("--aoi is required when --clip-aoi is set")?;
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
                let _ = fs::remove_file(&merged_tmp);
                bail!("Auto-mosaic failed for ESA WorldCover tiles.");
            }
            merged_tmp.clone()
        } else {
            downloaded[0].clone()
        };

        let clip_res = clip_and_reproject_local(&working, aoi_path, target_epsg, &clipped_out);
        let _ = fs::remove_file(&merged_tmp);
        clip_res?;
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
    fn temp_raster_is_removed_with_its_sidecars_only() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("green_clipped.epsg32749.tmp.tif");
        let keep = [
            "green_clipped.tif",
            "green_clipped.epsg32749.tmpX.tif",
            "blue_clipped.epsg32749.tmp.tif",
        ];
        let gone = [
            "green_clipped.epsg32749.tmp.tif",
            "green_clipped.epsg32749.tmp.tif.aux.xml",
            "green_clipped.epsg32749.tmp.tif.xml",
            "green_clipped.epsg32749.tmp.tfw",
        ];
        for n in keep.iter().chain(gone.iter()) {
            fs::write(dir.path().join(n), "x").unwrap();
        }
        fs::create_dir(dir.path().join("green_clipped.epsg32749.tmp.d")).unwrap();
        remove_with_sidecars(&tmp);
        for n in gone {
            assert!(!dir.path().join(n).exists(), "{n} left behind");
        }
        for n in keep {
            assert!(dir.path().join(n).exists(), "{n} removed");
        }
        assert!(dir.path().join("green_clipped.epsg32749.tmp.d").is_dir());
    }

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
        // Strict Gregorian calendar & RFC 3339 checks (audit P2)
        assert!(build_stac_datetime(Some("2024-02-29"), None).is_ok()); // leap year
        assert!(build_stac_datetime(Some("2023-02-29"), None).is_err()); // non-leap year
        assert!(build_stac_datetime(Some("2024-99-99"), None).is_err());
        assert!(build_stac_datetime(Some("2024-04-31"), None).is_err());
        assert!(build_stac_datetime(Some("2024-06-01T25:00:00Z"), None).is_err());
        assert!(build_stac_datetime(Some("2024-06-01T12:00:00"), None).is_err()); // missing tz
        assert!(build_stac_datetime(
            Some("2024-06-01T10:00:00+07:00"),
            Some("2024-06-01T02:00:00Z")
        )
        .is_err()); // 03:00Z > 02:00Z
        assert!(build_stac_datetime(
            Some("2024-06-01T09:00:00+07:00"),
            Some("2024-06-01T02:00:00Z")
        )
        .is_ok()); // 02:00Z == 02:00Z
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
