use anyhow::{bail, Context, Result};
use clap::Subcommand;
use colored::Colorize;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::gis::shp::{detect_utm_from_prj, read_wgs84_bbox};

#[derive(Debug, Subcommand)]
pub enum FetchCommand {
    /// Download OpenStreetMap vectors (roads, rivers, buildings, admin) for an AOI into clean GeoJSON (no ArcGIS needed!)
    Osm {
        /// Optional AOI polygon (.shp or .geojson) to extract bounding box automatically
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Explicit WGS84 bounding box: "min_lon,min_lat,max_lon,max_lat" (e.g. "110.1,-7.05,110.3,-6.9")
        #[arg(long)]
        bbox: Option<String>,
        /// Comma-separated layers to fetch: road, river, building, boundary, poi (default: road,river)
        #[arg(long, default_value = "road,river")]
        layers: String,
        /// Output directory for downloaded .geojson files
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Download free 30m SRTM elevation tiles (.hgt) from AWS Terrain Tiles covering an AOI (optional --clip-aoi auto-mosaics, reprojects UTM, and clips!)
    Dem {
        /// Optional AOI polygon (.shp or .geojson) to extract bounding box automatically
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Explicit WGS84 bounding box: "min_lon,min_lat,max_lon,max_lat"
        #[arg(long)]
        bbox: Option<String>,
        /// Output directory for downloaded 30m SRTM .hgt DEM tiles (and clipped GeoTIFF when --clip-aoi is set)
        #[arg(short, long)]
        out: PathBuf,
        /// Auto-mosaic, reproject to AOI UTM zone (or --epsg), and clip strictly to --aoi into dem_aoi_clipped.tif
        #[arg(long)]
        clip_aoi: bool,
        /// Target EPSG code when --clip-aoi is set (auto-detected from AOI .prj UTM zone if omitted)
        #[arg(long)]
        epsg: Option<u32>,
        /// Maximum number of 1x1-degree SRTM tiles allowed in a single download (safety guard, default: 16)
        #[arg(long, default_value_t = 16)]
        max_tiles: usize,
    },
    /// Search & download free cloud-filtered Sentinel-2 L2A COGs via Element84 Earth Search STAC API (zero API key!)
    Sentinel {
        /// Optional AOI polygon (.shp or .geojson) to extract bounding box automatically
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Explicit WGS84 bounding box: "min_lon,min_lat,max_lon,max_lat"
        #[arg(long)]
        bbox: Option<String>,
        /// Optional start date filter (YYYY-MM-DD, e.g. 2024-01-01)
        #[arg(long)]
        start: Option<String>,
        /// Optional end date filter (YYYY-MM-DD, e.g. 2024-12-31)
        #[arg(long)]
        end: Option<String>,
        /// Maximum scene cloud cover percentage 0-100 (default: 10.0)
        #[arg(long, default_value_t = 10.0)]
        max_cloud: f64,
        /// Comma-separated bands to fetch (default: blue,green,red,nir; also B02..B12, rededge1..3, swir16, swir22, scl, visual)
        #[arg(long, default_value = "blue,green,red,nir")]
        bands: String,
        /// Number of clearest scenes to download (sorted by lowest cloud cover then newest date, default: 1)
        #[arg(long, default_value_t = 1)]
        limit: usize,
        /// List matching scenes without downloading rasters
        #[arg(long)]
        search_only: bool,
        /// Allow selecting/downloading scenes missing some requested bands (marked partial=true in manifest)
        #[arg(long)]
        allow_partial: bool,
        /// Clip downloaded bands strictly to --aoi (uses fast cloud-native GDAL /vsicurl/ windowing when available)
        #[arg(long)]
        clip_aoi: bool,
        /// Optional target EPSG code when --clip-aoi is set (auto-detected from AOI .prj UTM zone if omitted)
        #[arg(long)]
        epsg: Option<u32>,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
        /// Output directory for downloaded GeoTIFF bands & stac_manifest.json
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Search & download free cloud-filtered Landsat Collection 2 Level-2 COGs via Microsoft Planetary Computer STAC API (zero API key!)
    Landsat {
        /// Optional AOI polygon (.shp or .geojson) to extract bounding box automatically
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Explicit WGS84 bounding box: "min_lon,min_lat,max_lon,max_lat"
        #[arg(long)]
        bbox: Option<String>,
        /// Optional start date filter (YYYY-MM-DD, e.g. 2024-01-01)
        #[arg(long)]
        start: Option<String>,
        /// Optional end date filter (YYYY-MM-DD, e.g. 2024-12-31)
        #[arg(long)]
        end: Option<String>,
        /// Maximum scene cloud cover percentage 0-100 (default: 10.0)
        #[arg(long, default_value_t = 10.0)]
        max_cloud: f64,
        /// Optional comma-separated platforms (e.g. "landsat-8,landsat-9")
        #[arg(long)]
        platform: Option<String>,
        /// Comma-separated bands to fetch (default: blue,green,red,nir,swir16,lwir11; supports B1..B7, B10/lst, qa_pixel)
        #[arg(long, default_value = "blue,green,red,nir,swir16,lwir11")]
        bands: String,
        /// Number of clearest scenes to download (default: 1)
        #[arg(long, default_value_t = 1)]
        limit: usize,
        /// List matching scenes without downloading rasters
        #[arg(long)]
        search_only: bool,
        /// Allow selecting/downloading scenes missing some requested bands (marked partial=true in manifest)
        #[arg(long)]
        allow_partial: bool,
        /// Clip downloaded bands strictly to --aoi (uses fast cloud-native GDAL /vsicurl/ windowing when available)
        #[arg(long)]
        clip_aoi: bool,
        /// Optional target EPSG code when --clip-aoi is set
        #[arg(long)]
        epsg: Option<u32>,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
        /// Output directory for downloaded GeoTIFF bands & stac_manifest.json
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Download free 10m global land cover tiles from ESA WorldCover AWS Open Data (2021 v200 or 2020 v100, zero API key!)
    Worldcover {
        /// Optional AOI polygon (.shp or .geojson) to extract bounding box automatically
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Explicit WGS84 bounding box: "min_lon,min_lat,max_lon,max_lat"
        #[arg(long)]
        bbox: Option<String>,
        /// ESA WorldCover map year: 2021 (v200, default) or 2020 (v100)
        #[arg(long, default_value_t = 2021)]
        year: u16,
        /// Maximum number of 3x3-degree tiles allowed in a single download (safety guard, default: 9)
        #[arg(long, default_value_t = 9)]
        max_tiles: usize,
        /// Auto-mosaic, reproject to AOI UTM zone (or --epsg), and clip strictly to --aoi
        #[arg(long)]
        clip_aoi: bool,
        /// Optional target EPSG code when --clip-aoi is set
        #[arg(long)]
        epsg: Option<u32>,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
        /// Output directory for downloaded ESA WorldCover 10m tiles & class legend manifest
        #[arg(short, long)]
        out: PathBuf,
    },
}

pub(crate) fn resolve_bbox(
    aoi: Option<&Path>,
    bbox_str: Option<&str>,
) -> Result<(f64, f64, f64, f64)> {
    let (min_lon, min_lat, max_lon, max_lat) = if let Some(s) = bbox_str {
        let raw_parts: Vec<&str> = s.split(',').collect();
        if raw_parts.len() != 4 {
            bail!("--bbox must have exactly 4 comma-separated numbers: min_lon,min_lat,max_lon,max_lat");
        }
        let mut vals = [0.0f64; 4];
        for (i, tok) in raw_parts.iter().enumerate() {
            let v = tok.trim().parse::<f64>().map_err(|_| {
                anyhow::anyhow!(
                    "Invalid number '{}' in --bbox (expected min_lon,min_lat,max_lon,max_lat)",
                    tok.trim()
                )
            })?;
            if !v.is_finite() {
                bail!("Non-finite coordinate '{}' in --bbox", tok.trim());
            }
            vals[i] = v;
        }
        (vals[0], vals[1], vals[2], vals[3])
    } else if let Some(path) = aoi {
        read_wgs84_bbox(path)?
    } else {
        bail!(
            "Provide either --aoi <poly.shp|.geojson> or --bbox \"min_lon,min_lat,max_lon,max_lat\"."
        );
    };

    if !min_lon.is_finite() || !min_lat.is_finite() || !max_lon.is_finite() || !max_lat.is_finite()
    {
        bail!("AOI bounding box contains non-finite coordinates.");
    }
    if min_lon < -180.0 || max_lon > 180.0 || min_lat < -90.0 || max_lat > 90.0 {
        bail!(
            "Bounding box ({min_lon}, {min_lat}, {max_lon}, {max_lat}) is out of WGS84 range (-180..180, -90..90)."
        );
    }
    if min_lon >= max_lon || min_lat >= max_lat {
        bail!(
            "Invalid bounding box ordering ({min_lon}, {min_lat}, {max_lon}, {max_lat}): require min_lon < max_lon and min_lat < max_lat."
        );
    }
    Ok((min_lon, min_lat, max_lon, max_lat))
}

fn curl_post(url: &str, body: &str) -> Result<String> {
    let out = Command::new("curl")
        .args([
            "-4",
            "-fsSL",
            "-A",
            "geokit-gis-cli/2.6 (+https://github.com/Penguncisurga/Geokit)",
            "--connect-timeout",
            "10",
            // Overpass is only used here; a city-sized `out body geom` reply can take ~1 min.
            "--max-time",
            "180",
            "-X",
            "POST",
            "--data-urlencode",
            &format!("data={body}"),
            "--",
            url,
        ])
        .output()
        .context("Failed to execute `curl`. Ensure curl is available on PATH.")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("HTTP request to {url} failed: {err}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub(crate) fn curl_download(url: &str, dst: &Path) -> Result<()> {
    let part = dst.with_extension(format!(
        "{}.part",
        dst.extension().and_then(|e| e.to_str()).unwrap_or("tmp")
    ));
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--noproxy",
            "127.0.0.1,localhost",
            "--retry",
            "2",
            "--retry-delay",
            "2",
            "--max-time",
            "120",
            "-o",
            &part.to_string_lossy(),
            "--",
            url,
        ])
        .output()
        .context("Failed to execute `curl`.")?;
    if !out.status.success() {
        let _ = fs::remove_file(&part);
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("Download failed ({url}): {err}");
    }
    if fs::metadata(&part).map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = fs::remove_file(&part);
        bail!("Downloaded file from {url} is empty.");
    }
    fs::rename(&part, dst).with_context(|| format!("Failed to finalize {}", dst.display()))?;
    Ok(())
}

fn decompress_gz(gz_path: &Path, dst_path: &Path) -> Result<()> {
    let dst_part = dst_path.with_extension(format!(
        "{}.part",
        dst_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("tmp")
    ));
    #[cfg(windows)]
    {
        // Pass file paths strictly via environment variables (no string interpolation into PowerShell)
        // and enforce a 100 MB decompression cap against GZip bombs.
        let script = r#"
$ErrorActionPreference = 'Stop'
$src = $env:GK_GZ_SRC
$dst = $env:GK_GZ_DST
$maxBytes = 104857600
$in = [IO.File]::OpenRead($src)
$gz = New-Object IO.Compression.GZipStream($in, [IO.Compression.CompressionMode]::Decompress)
$out = [IO.File]::Create($dst)
try {
    $buf = New-Object byte[] 65536
    $total = 0
    while (($n = $gz.Read($buf, 0, $buf.Length)) -gt 0) {
        $total += $n
        if ($total -gt $maxBytes) { throw "Decompressed file exceeds 100 MB safety limit" }
        $out.Write($buf, 0, $n)
    }
} finally {
    $out.Close(); $gz.Close(); $in.Close()
}
"#;
        let status = Command::new("powershell")
            .args(["-NoProfile", "-Command", script])
            .env("GK_GZ_SRC", gz_path)
            .env("GK_GZ_DST", &dst_part)
            .status()
            .context("Failed to run PowerShell GZip decompression")?;
        if !status.success() {
            let _ = fs::remove_file(&dst_part);
            bail!("Failed to decompress {}", gz_path.display());
        }
        fs::rename(&dst_part, dst_path)
            .with_context(|| format!("Failed to finalize {}", dst_path.display()))?;
        let _ = fs::remove_file(gz_path);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let out = Command::new("gzip")
            .args(["-dc", "--", &gz_path.to_string_lossy()])
            .output()
            .context("Failed to run gzip")?;
        if !out.status.success() {
            bail!("gzip decompression failed for {}", gz_path.display());
        }
        if out.stdout.len() > 104_857_600 {
            bail!(
                "Decompressed file exceeds 100 MB safety limit: {}",
                gz_path.display()
            );
        }
        fs::write(&dst_part, out.stdout)?;
        fs::rename(&dst_part, dst_path)?;
        let _ = fs::remove_file(gz_path);
        Ok(())
    }
}

fn osm_layer_filter(layer: &str) -> Result<(&'static str, &'static str, bool)> {
    match layer.trim().to_ascii_lowercase().as_str() {
        "road" | "roads" | "jalan" => Ok(("road", r#"way["highway"]"#, false)),
        "river" | "rivers" | "sungai" | "waterway" => Ok(("river", r#"way["waterway"]"#, false)),
        "building" | "buildings" | "bangunan" => Ok(("building", r#"way["building"]"#, true)),
        "boundary" | "admin" | "batas" => {
            Ok(("boundary", r#"way["boundary"="administrative"]"#, false))
        }
        "poi" | "amenity" | "fasilitas" => Ok(("poi", r#"node["amenity"]"#, false)),
        other => {
            bail!("Unknown OSM layer '{other}'. Supported: road, river, building, boundary, poi.")
        }
    }
}

/// Wait before each round over all Overpass endpoints (first round immediately).
const OVERPASS_BACKOFF_SECS: [u64; 3] = [0, 15, 30];

/// A usable Overpass reply: JSON with an `elements` array and no error `remark`. A query
/// that times out or runs out of memory still answers 200 with JSON, an empty or truncated
/// `elements` and a `remark` such as "runtime error: Query timed out ..." (R5).
fn overpass_reply_is_json(raw: &str) -> bool {
    serde_json::from_str::<Value>(raw)
        .map(|v| {
            let has_elements = v.get("elements").is_some_and(Value::is_array);
            let error_remark = v.get("remark").and_then(Value::as_str).is_some_and(|r| {
                let r = r.to_ascii_lowercase();
                ["runtime error", "timed out", "out of memory"]
                    .iter()
                    .any(|m| r.contains(m))
            });
            has_elements && !error_remark
        })
        .unwrap_or(false)
}

fn overpass_to_geojson(raw_json: &str, as_polygon: bool) -> Result<(Value, usize)> {
    let parsed: Value = serde_json::from_str(raw_json).context("Invalid Overpass JSON response")?;
    let elements = parsed
        .get("elements")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut features = Vec::new();
    for el in elements {
        let etype = el.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let mut props = el
            .get("tags")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        if let Some(id) = el.get("id") {
            props.insert("osm_id".into(), id.clone());
        }

        if etype == "node" {
            if let (Some(lon), Some(lat)) = (
                el.get("lon").and_then(|v| v.as_f64()),
                el.get("lat").and_then(|v| v.as_f64()),
            ) {
                features.push(json!({
                    "type": "Feature",
                    "properties": props,
                    "geometry": { "type": "Point", "coordinates": [lon, lat] }
                }));
            }
        } else if etype == "way" {
            if let Some(geom) = el.get("geometry").and_then(|v| v.as_array()) {
                let mut coords: Vec<[f64; 2]> = geom
                    .iter()
                    .filter_map(|p| Some([p.get("lon")?.as_f64()?, p.get("lat")?.as_f64()?]))
                    .collect();
                if coords.len() < 2 {
                    continue;
                }
                if as_polygon && coords.len() >= 3 {
                    if coords.first() != coords.last() {
                        coords.push(coords[0]);
                    }
                    features.push(json!({
                        "type": "Feature",
                        "properties": props,
                        "geometry": { "type": "Polygon", "coordinates": [coords] }
                    }));
                } else {
                    features.push(json!({
                        "type": "Feature",
                        "properties": props,
                        "geometry": { "type": "LineString", "coordinates": coords }
                    }));
                }
            }
        }
    }

    let count = features.len();
    Ok((
        json!({
            "type": "FeatureCollection",
            "features": features,
        }),
        count,
    ))
}

pub fn run(cmd: FetchCommand) -> Result<()> {
    match cmd {
        FetchCommand::Osm {
            aoi,
            bbox,
            layers,
            out,
        } => {
            crate::gis::validate_within_workspace_root(&out)?;
            if let Some(a) = aoi.as_deref() {
                crate::gis::validate_within_workspace_root(a)?;
            }
            let (min_lon, min_lat, max_lon, max_lat) =
                resolve_bbox(aoi.as_deref(), bbox.as_deref())?;
            fs::create_dir_all(&out)?;
            println!(
                "{} AOI WGS84 bbox: ({:.5}, {:.5}) -> ({:.5}, {:.5})",
                "[fetch osm]".cyan().bold(),
                min_lon,
                min_lat,
                max_lon,
                max_lat
            );

            let endpoints = [
                "https://overpass-api.de/api/interpreter",
                "https://lz4.overpass-api.de/api/interpreter",
                "https://z.overpass-api.de/api/interpreter",
                "https://overpass.kumi.systems/api/interpreter",
            ];

            let overwrite = crate::engine::overwrite_enabled();
            let parsed_layers: Vec<(&'static str, &'static str, bool)> = layers
                .split(',')
                .filter(|s| !s.trim().is_empty())
                .map(osm_layer_filter)
                .collect::<Result<Vec<_>>>()?;
            if !overwrite {
                for (name, _, _) in &parsed_layers {
                    let dst = out.join(format!("osm_{name}.geojson"));
                    if dst.exists() {
                        bail!(
                            "Output already exists: '{}'. Pass --overwrite to replace it.",
                            dst.display()
                        );
                    }
                }
            }

            for (name, filter, as_poly) in parsed_layers {
                let query = format!(
                    "[out:json][timeout:120];({filter}({min_lat:.6},{min_lon:.6},{max_lat:.6},{max_lon:.6}););out body geom;"
                );
                let mut resp = None;
                let mut last_err = String::new();
                // Busy Overpass servers ask clients to retry with exponential backoff.
                'rounds: for (round, wait_secs) in OVERPASS_BACKOFF_SECS.iter().enumerate() {
                    if *wait_secs > 0 {
                        eprintln!(
                            "[fetch osm] All Overpass servers busy; retry {round} in {wait_secs}s..."
                        );
                        std::thread::sleep(std::time::Duration::from_secs(*wait_secs));
                    }
                    for ep in endpoints {
                        match curl_post(ep, &query) {
                            // A busy server can answer 200 with an HTML/XML error page.
                            Ok(txt) if overpass_reply_is_json(&txt) => {
                                resp = Some(txt);
                                break 'rounds;
                            }
                            Ok(txt) => {
                                let snippet: String = txt.chars().take(120).collect();
                                last_err = format!("{ep} returned an unusable reply (error page or error remark): {snippet}");
                            }
                            Err(e) => last_err = e.to_string(),
                        }
                    }
                }
                let raw = resp.ok_or_else(|| {
                    anyhow::anyhow!("All Overpass endpoints failed for '{name}': {last_err}")
                })?;
                let (fc, count) = overpass_to_geojson(&raw, as_poly)?;
                let dst = out.join(format!("osm_{name}.geojson"));
                fs::write(&dst, serde_json::to_string(&fc)?)?;
                println!(
                    "{} Downloaded OSM {} ({} features) -> {}",
                    "[OK]".green().bold(),
                    name,
                    count,
                    dst.display()
                );
            }
            Ok(())
        }
        FetchCommand::Dem {
            aoi,
            bbox,
            out,
            clip_aoi,
            epsg,
            max_tiles,
        } => {
            crate::gis::validate_within_workspace_root(&out)?;
            if let Some(a) = aoi.as_deref() {
                crate::gis::validate_within_workspace_root(a)?;
            }
            let (min_lon, min_lat, max_lon, max_lat) =
                resolve_bbox(aoi.as_deref(), bbox.as_deref())?;
            let lat_start = min_lat.floor() as i32;
            let lat_end = max_lat.floor() as i32;
            let lon_start = min_lon.floor() as i32;
            let lon_end = max_lon.floor() as i32;

            let tile_count = ((lat_end - lat_start + 1).max(0) as usize)
                .saturating_mul((lon_end - lon_start + 1).max(0) as usize);
            if tile_count == 0 || tile_count > max_tiles {
                bail!(
                    "Requested AOI spans {tile_count} SRTM 1x1-degree tile(s), exceeding --max-tiles {max_tiles}. Narrow your --aoi/--bbox or raise --max-tiles explicitly."
                );
            }
            fs::create_dir_all(&out)?;

            let mut downloaded_tiles: Vec<PathBuf> = Vec::new();
            for lat in lat_start..=lat_end {
                let ns = if lat >= 0 {
                    format!("N{:02}", lat)
                } else {
                    format!("S{:02}", -lat)
                };
                for lon in lon_start..=lon_end {
                    let ew = if lon >= 0 {
                        format!("E{:03}", lon)
                    } else {
                        format!("W{:03}", -lon)
                    };
                    let tile = format!("{ns}{ew}");
                    let url = format!(
                        "https://s3.amazonaws.com/elevation-tiles-prod/skadi/{ns}/{tile}.hgt.gz"
                    );
                    let gz_path = out.join(format!("{tile}.hgt.gz"));
                    let hgt_path = out.join(format!("{tile}.hgt"));
                    if hgt_path.is_file() {
                        println!(
                            "{} Reusing existing SRTM tile -> {}",
                            "[fetch dem]".cyan().bold(),
                            hgt_path.display()
                        );
                    } else {
                        println!(
                            "{} Downloading SRTM 30m tile {tile}...",
                            "[fetch dem]".cyan().bold()
                        );
                        curl_download(&url, &gz_path)?;
                        decompress_gz(&gz_path, &hgt_path)?;
                        println!(
                            "{} SRTM 30m DEM ready -> {}",
                            "[OK]".green().bold(),
                            hgt_path.display()
                        );
                    }
                    downloaded_tiles.push(hgt_path);
                }
            }

            if clip_aoi {
                let Some(aoi_path) = aoi.as_deref() else {
                    bail!("--clip-aoi requires --aoi <polygon.shp>.");
                };
                let target_epsg = epsg.or_else(|| {
                    detect_utm_from_prj(aoi_path).map(|(z, south)| {
                        if south {
                            32700 + z as u32
                        } else {
                            32600 + z as u32
                        }
                    })
                });
                let exe = std::env::current_exe().context("Cannot locate geokit binary")?;

                // Guard final output unless --overwrite was explicitly requested
                let merged_tmp = out.join("_merged_srtm.tif");
                let clipped_out = out.join("dem_aoi_clipped.tif");
                let proj_tmp = target_epsg.map(|code| out.join(format!("_srtm_epsg{code}.tif")));
                if clipped_out.exists() && !crate::engine::overwrite_enabled() {
                    bail!(
                        "Output already exists: '{}'. Pass --overwrite to replace it.",
                        clipped_out.display()
                    );
                }
                for stale in [Some(&merged_tmp), proj_tmp.as_ref(), Some(&clipped_out)]
                    .into_iter()
                    .flatten()
                {
                    let _ = fs::remove_file(stale);
                }

                // Step 1: Mosaic if multiple tiles
                let working_dem = if downloaded_tiles.len() > 1 {
                    println!(
                        "{} Mosaicking {} SRTM tiles...",
                        "[fetch dem]".cyan().bold(),
                        downloaded_tiles.len()
                    );
                    let st = Command::new(&exe)
                        .args([
                            "--overwrite",
                            "raster",
                            "mosaic",
                            &out.to_string_lossy(),
                            "--out",
                            &merged_tmp.to_string_lossy(),
                        ])
                        .status()?;
                    if !st.success() {
                        bail!(
                            "Auto-mosaic failed (ensure ArcGIS Pro, ArcMap, or GDAL is installed)."
                        );
                    }
                    merged_tmp.clone()
                } else {
                    downloaded_tiles[0].clone()
                };

                // Step 2: Reproject to AOI UTM EPSG if detected/provided
                let projected_dem =
                    if let (Some(code), Some(ref proj_out)) = (target_epsg, &proj_tmp) {
                        println!(
                            "{} Reprojecting DEM to EPSG:{code}...",
                            "[fetch dem]".cyan().bold()
                        );
                        let st = Command::new(&exe)
                            .args([
                                "--overwrite",
                                "gp",
                                "project",
                                &working_dem.to_string_lossy(),
                                "--epsg",
                                &code.to_string(),
                                "--out",
                                &proj_out.to_string_lossy(),
                            ])
                            .status()?;
                        if !st.success() {
                            bail!("Auto-reproject to EPSG:{code} failed.");
                        }
                        proj_out.clone()
                    } else {
                        working_dem.clone()
                    };

                // Step 3: Clip strictly to AOI polygon
                println!(
                    "{} Clipping DEM to AOI {}...",
                    "[fetch dem]".cyan().bold(),
                    aoi_path.display()
                );
                let st = Command::new(&exe)
                    .args([
                        "--overwrite",
                        "gp",
                        "clip",
                        &projected_dem.to_string_lossy(),
                        "--aoi",
                        &aoi_path.to_string_lossy(),
                        "--out",
                        &clipped_out.to_string_lossy(),
                    ])
                    .status()?;
                if !st.success() {
                    bail!("Auto-clip to AOI failed.");
                }

                // Clean up intermediate rasters so the output folder stays tidy
                let _ = fs::remove_file(&merged_tmp);
                if let Some(ref proj_out) = proj_tmp {
                    let _ = fs::remove_file(proj_out);
                }

                println!(
                    "{} Ready-to-use UTM clipped DEM -> {}",
                    "[OK]".green().bold(),
                    clipped_out.display()
                );
                return Ok(());
            }

            println!(
                "{} Downloaded {} SRTM 30m tile(s). Tip: add `--clip-aoi` to auto-reproject & clip to your AOI!",
                "Done:".green().bold(),
                downloaded_tiles.len()
            );
            Ok(())
        }
        FetchCommand::Sentinel {
            aoi,
            bbox,
            start,
            end,
            max_cloud,
            bands,
            limit,
            search_only,
            allow_partial,
            clip_aoi,
            epsg,
            json,
            out,
        } => crate::commands::fetch_stac::run_stac_fetch(
            "sentinel",
            crate::commands::fetch_stac::StacFetchOptions {
                aoi,
                bbox,
                start,
                end,
                max_cloud,
                bands,
                platform: None,
                limit,
                search_only,
                allow_partial,
                clip_aoi,
                epsg,
                json_out: json,
                out,
            },
        ),
        FetchCommand::Landsat {
            aoi,
            bbox,
            start,
            end,
            max_cloud,
            platform,
            bands,
            limit,
            search_only,
            allow_partial,
            clip_aoi,
            epsg,
            json,
            out,
        } => crate::commands::fetch_stac::run_stac_fetch(
            "landsat",
            crate::commands::fetch_stac::StacFetchOptions {
                aoi,
                bbox,
                start,
                end,
                max_cloud,
                bands,
                platform,
                limit,
                search_only,
                allow_partial,
                clip_aoi,
                epsg,
                json_out: json,
                out,
            },
        ),
        FetchCommand::Worldcover {
            aoi,
            bbox,
            year,
            max_tiles,
            clip_aoi,
            epsg,
            json,
            out,
        } => crate::commands::fetch_stac::run_worldcover_fetch(
            crate::commands::fetch_stac::WorldcoverFetchOptions {
                aoi,
                bbox,
                year,
                max_tiles,
                clip_aoi,
                epsg,
                json_out: json,
                out,
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::overpass_reply_is_json;

    #[test]
    fn overpass_error_pages_are_not_accepted() {
        assert!(overpass_reply_is_json(r#"{"version":0.6,"elements":[]}"#));
        assert!(!overpass_reply_is_json(
            "<?xml version=\"1.0\"?><html><p>runtime error</p></html>"
        ));
        assert!(!overpass_reply_is_json("# 502 Gateway Timeout"));
        assert!(!overpass_reply_is_json(r#"{"remark":"no elements key"}"#));
        // R5: a timed-out / out-of-memory query answers 200 with valid JSON, an empty (or
        // truncated) `elements` array and an error `remark`; it must not count as data.
        for remark in [
            r#"runtime error: Query timed out in \"recurse\" at line 1 after 121 seconds."#,
            "runtime error: Query run out of memory using about 2048 MB of RAM.",
            "Query Timed Out",
        ] {
            let raw = format!(r#"{{"version":0.6,"remark":"{remark}","elements":[]}}"#);
            assert!(!overpass_reply_is_json(&raw), "accepted: {raw}");
        }
        // A harmless remark does not make a good reply bad.
        assert!(overpass_reply_is_json(
            r#"{"version":0.6,"remark":"note: data from 2026-12-03","elements":[]}"#
        ));
    }
}
