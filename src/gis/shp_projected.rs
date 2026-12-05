//! Polyline read/write in the layer's own projected coordinates (no reprojection), with a check
//! that the CRS is projected in metres. Used where distances must be true metres (DSAS).

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

use super::shp::{
    detect_crs_from_prj, read_dbf_records_indexed, write_dbf, write_shp_header, PrjCrs,
};

pub type Pt = [f64; 2];

/// A projected CRS in metres, identified well enough to tell whether two layers share it.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricCrs {
    /// Comparison key, e.g. `UTM49S`, `TM3:110`, or the normalized WKT.
    pub key: String,
    /// Human label for messages and reports.
    pub label: String,
    /// `.prj` WKT to write next to outputs, when known.
    pub prj_wkt: Option<String>,
    /// EPSG code, when known.
    pub epsg: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct LineFeature {
    pub props: Map<String, Value>,
    pub parts: Vec<Vec<Pt>>,
}

const PROJECT_HINT: &str =
    "Reproject it to UTM (metres) first, e.g. `geokit gp project <file> --epsg 32749 --out <file_utm.shp>`.";

fn utm(zone: u8, south: bool, prj_wkt: Option<String>) -> MetricCrs {
    MetricCrs {
        key: format!("UTM{zone}{}", if south { 'S' } else { 'N' }),
        label: format!("WGS 84 / UTM zone {zone}{}", if south { 'S' } else { 'N' }),
        prj_wkt: prj_wkt.or_else(|| Some(utm_prj_wkt(zone, south))),
        epsg: Some(if south { 32700 } else { 32600 } + zone as u32),
    }
}

fn tm3(cm: f64, prj_wkt: Option<String>) -> MetricCrs {
    let epsg = 23830 + ((cm - 94.5) / 3.0).round() as u32;
    MetricCrs {
        key: format!("TM3:{cm}"),
        label: format!("DGN95 / Indonesia TM-3 (central meridian {cm})"),
        prj_wkt,
        epsg: Some(epsg),
    }
}

/// ESRI WKT for WGS 84 / UTM.
pub fn utm_prj_wkt(zone: u8, south: bool) -> String {
    let cm = -183.0 + 6.0 * zone as f64;
    format!(
        r#"PROJCS["WGS_1984_UTM_Zone_{zone}{h}",GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],PARAMETER["False_Easting",500000.0],PARAMETER["False_Northing",{fnr}],PARAMETER["Central_Meridian",{cm:.1}],PARAMETER["Scale_Factor",0.9996],PARAMETER["Latitude_Of_Origin",0.0],UNIT["Meter",1.0]]"#,
        h = if south { 'S' } else { 'N' },
        fnr = if south { "10000000.0" } else { "0.0" },
    )
}

/// CRS of a shapefile from its `.prj`; refuses geographic, Web Mercator and non-metre CRS.
pub fn shapefile_metric_crs(shp: &Path) -> Result<MetricCrs> {
    let prj = shp.with_extension("prj");
    let Ok(text) = fs::read_to_string(&prj) else {
        bail!(
            "{} has no .prj file, so its units cannot be checked. This analysis needs a projected CRS in metres. {PROJECT_HINT}",
            shp.display()
        );
    };
    let text = text.trim_start_matches('\u{feff}').trim().to_string();
    match detect_crs_from_prj(shp) {
        PrjCrs::Utm(z, s) => Ok(utm(z, s, Some(text))),
        PrjCrs::Dgn95Tm3(cm) => Ok(tm3(cm, Some(text))),
        PrjCrs::Geographic => bail!(
            "{} is in a geographic CRS (degrees). This analysis needs metres. {PROJECT_HINT}",
            shp.display()
        ),
        PrjCrs::WebMercator => bail!(
            "{} is in Web Mercator, whose distances are not true metres. {PROJECT_HINT}",
            shp.display()
        ),
        PrjCrs::UnsupportedProjected(name) => {
            let upper = text.to_ascii_uppercase();
            let last_unit = upper.rfind("UNIT[").map(|i| &upper[i..]).unwrap_or("");
            if last_unit.contains("METER") || last_unit.contains("METRE") {
                Ok(MetricCrs {
                    key: format!("WKT:{}", upper.split_whitespace().collect::<String>()),
                    label: name,
                    prj_wkt: Some(text),
                    epsg: None,
                })
            } else {
                bail!(
                    "{} uses '{name}', whose linear unit is not metres. {PROJECT_HINT}",
                    shp.display()
                )
            }
        }
    }
}

/// CRS of a GeoJSON from its `crs` member (EPSG code of a UTM or Indonesia TM-3 zone).
pub(super) fn geojson_metric_crs(path: &Path, doc: &Value) -> Result<MetricCrs> {
    let name = doc["crs"]["properties"]["name"].as_str().unwrap_or("");
    let upper = name.to_ascii_uppercase();
    let code: Option<u32> = upper.find("EPSG").and_then(|i| {
        let digits: String = upper[i + 4..]
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    });
    match code {
        Some(c @ 32601..=32660) => Ok(utm((c - 32600) as u8, false, None)),
        Some(c @ 32701..=32760) => Ok(utm((c - 32700) as u8, true, None)),
        Some(c @ 23830..=23845) => Ok(tm3(94.5 + (c - 23830) as f64 * 3.0, None)),
        Some(c) => bail!(
            "{}: EPSG:{c} is not a UTM (WGS 84) or Indonesia TM-3 zone. Use a shapefile with a .prj in metres. {PROJECT_HINT}",
            path.display()
        ),
        None => bail!(
            "{} has no \"crs\" member, so it is taken as WGS 84 degrees (RFC 7946). This analysis needs metres. {PROJECT_HINT}",
            path.display()
        ),
    }
}

pub(super) fn read_f64(buf: &[u8], off: usize) -> f64 {
    f64::from_le_bytes(buf[off..off + 8].try_into().unwrap_or([0; 8]))
}

pub(super) fn read_i32(buf: &[u8], off: usize) -> i32 {
    i32::from_le_bytes(buf[off..off + 4].try_into().unwrap_or([0; 4]))
}

pub(super) fn read_i32_be(buf: &[u8], off: usize) -> i32 {
    i32::from_be_bytes(buf[off..off + 4].try_into().unwrap_or([0; 4]))
}

/// Reads polyline features of a `.shp` or `.geojson` in their own coordinates.
pub fn read_lines_projected(path: &Path) -> Result<(Vec<LineFeature>, MetricCrs)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "shp" => read_shp_lines(path),
        "geojson" | "json" => read_geojson_lines(path),
        _ => bail!(
            "Unsupported line file {} (use .shp or .geojson).",
            path.display()
        ),
    }
}

fn read_shp_lines(path: &Path) -> Result<(Vec<LineFeature>, MetricCrs)> {
    let crs = shapefile_metric_crs(path)?;
    let feats = read_shp_parts(
        path,
        &[3, 13, 23],
        "polyline",
        "Baselines and shorelines must be lines.",
    )?;
    let out = feats
        .into_iter()
        .map(|(props, parts)| LineFeature { props, parts })
        .collect();
    Ok((out, crs))
}

/// One `.shp` record: attributes + parts.
pub(super) type ShpRecord = (Map<String, Value>, Vec<Vec<Pt>>);

/// Records of a polyline or polygon `.shp` (`types` = accepted shape types) as attribute map +
/// parts, in the file's own coordinates. Deleted records (dBASE `*`) are skipped.
pub(super) fn read_shp_parts(
    path: &Path,
    types: &[i32],
    kind: &str,
    hint: &str,
) -> Result<Vec<ShpRecord>> {
    let shp = fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
    if shp.len() < 100 {
        bail!("Invalid shapefile: {}", path.display());
    }
    let layer_type = read_i32(&shp, 32);
    if !types.contains(&layer_type) {
        bail!(
            "{} is not a {kind} shapefile (shape type {layer_type}). {hint}",
            path.display()
        );
    }
    let dbf = path.with_extension("dbf");
    let records = if dbf.is_file() {
        read_dbf_records_indexed(&dbf)?
    } else {
        Vec::new()
    };
    let mut out = Vec::new();
    let (mut pos, mut idx) = (100usize, 0usize);
    while pos + 8 <= shp.len() {
        let len = read_i32_be(&shp, pos + 4) as usize * 2;
        pos += 8;
        if pos + len > shp.len() || len < 4 {
            break;
        }
        let slot = records.get(idx);
        idx += 1;
        let deleted = matches!(slot, Some(None));
        if !deleted && types.contains(&read_i32(&shp, pos)) && len >= 44 {
            let num_parts = read_i32(&shp, pos + 36).max(0) as usize;
            let num_points = read_i32(&shp, pos + 40).max(0) as usize;
            let parts_off = pos + 44;
            let pts_off = parts_off + num_parts * 4;
            if num_parts > 0 && pts_off + num_points * 16 <= pos + len {
                let mut starts: Vec<usize> = (0..num_parts)
                    .map(|i| read_i32(&shp, parts_off + i * 4).max(0) as usize)
                    .collect();
                starts.push(num_points);
                let parts: Vec<Vec<Pt>> = starts
                    .windows(2)
                    .filter(|w| w[0] < w[1] && w[1] <= num_points)
                    .map(|w| {
                        (w[0]..w[1])
                            .map(|i| {
                                [
                                    read_f64(&shp, pts_off + i * 16),
                                    read_f64(&shp, pts_off + i * 16 + 8),
                                ]
                            })
                            .collect()
                    })
                    .collect();
                let props = slot.and_then(|o| o.clone()).unwrap_or_default();
                out.push((props, parts));
            }
        }
        pos += len;
    }
    Ok(out)
}

/// Signed shoelace area of a ring (positive when counter-clockwise).
pub fn ring_signed_area(ring: &[Pt]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// A polygon feature's attributes and its planar area (m2, in the layer's projected CRS).
#[derive(Debug, Clone)]
pub struct PolygonArea {
    pub props: Map<String, Value>,
    pub area_m2: f64,
}

/// Polygon attributes and areas of a `.shp` or `.geojson` in a projected CRS in metres.
pub fn read_polygon_areas(path: &Path) -> Result<(Vec<PolygonArea>, MetricCrs)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "shp" => {
            let crs = shapefile_metric_crs(path)?;
            let feats = read_shp_parts(
                path,
                &[5, 15, 25],
                "polygon",
                "Land-cover units must be polygons.",
            )?;
            // Shapefile outer rings run clockwise and holes counter-clockwise, so the negated sum
            // of the signed ring areas is the polygon's area with its holes removed.
            let out = feats
                .into_iter()
                .map(|(props, parts)| PolygonArea {
                    props,
                    area_m2: -parts.iter().map(|r| ring_signed_area(r)).sum::<f64>(),
                })
                .collect();
            Ok((out, crs))
        }
        "geojson" | "json" => read_geojson_polygon_areas(path),
        _ => bail!(
            "Unsupported polygon file {} (use .shp or .geojson).",
            path.display()
        ),
    }
}

/// GeoJSON polygon area: first ring outer, the rest holes (RFC 7946), whatever their winding.
fn polygon_rings_area(rings: &[Vec<Pt>]) -> f64 {
    let mut it = rings.iter().map(|r| ring_signed_area(r).abs());
    let outer = it.next().unwrap_or(0.0);
    outer - it.sum::<f64>()
}

fn read_geojson_polygon_areas(path: &Path) -> Result<(Vec<PolygonArea>, MetricCrs)> {
    let doc: Value = serde_json::from_str(&super::read_text_no_bom(path)?)
        .with_context(|| format!("Invalid GeoJSON: {}", path.display()))?;
    let crs = geojson_metric_crs(path, &doc)?;
    let rings = |v: &Value| -> Option<Vec<Vec<Pt>>> { v.as_array()?.iter().map(coords).collect() };
    let mut out = Vec::new();
    for f in geojson_features(path, &doc)? {
        let g = &f["geometry"];
        let area = match g["type"].as_str() {
            Some("Polygon") => rings(&g["coordinates"]).map(|r| polygon_rings_area(&r)),
            Some("MultiPolygon") => g["coordinates"].as_array().and_then(|polys| {
                polys
                    .iter()
                    .map(|p| rings(p).map(|r| polygon_rings_area(&r)))
                    .sum::<Option<f64>>()
            }),
            None if g.is_null() => continue,
            other => bail!(
                "{}: geometry type {:?} is not a polygon. Land-cover units must be Polygon or MultiPolygon.",
                path.display(),
                other.unwrap_or("?")
            ),
        };
        let Some(area_m2) = area else {
            bail!("{}: a polygon has invalid coordinates.", path.display());
        };
        let props = f["properties"].as_object().cloned().unwrap_or_default();
        out.push(PolygonArea { props, area_m2 });
    }
    Ok((out, crs))
}

pub(super) fn geojson_features<'a>(path: &Path, doc: &'a Value) -> Result<Vec<&'a Value>> {
    match doc["type"].as_str() {
        Some("FeatureCollection") => Ok(doc["features"]
            .as_array()
            .map(|a| a.iter().collect())
            .unwrap_or_default()),
        Some("Feature") => Ok(vec![doc]),
        _ => bail!(
            "{} must be a FeatureCollection or a Feature.",
            path.display()
        ),
    }
}

pub(super) fn coords(v: &Value) -> Option<Vec<Pt>> {
    v.as_array()?
        .iter()
        .map(|p| Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?]))
        .collect()
}

fn read_geojson_lines(path: &Path) -> Result<(Vec<LineFeature>, MetricCrs)> {
    let doc: Value = serde_json::from_str(&super::read_text_no_bom(path)?)
        .with_context(|| format!("Invalid GeoJSON: {}", path.display()))?;
    let crs = geojson_metric_crs(path, &doc)?;
    let mut out = Vec::new();
    for f in geojson_features(path, &doc)? {
        let g = &f["geometry"];
        let parts = match g["type"].as_str() {
            Some("LineString") => coords(&g["coordinates"]).map(|c| vec![c]),
            Some("MultiLineString") => g["coordinates"]
                .as_array()
                .and_then(|a| a.iter().map(coords).collect::<Option<Vec<_>>>()),
            None if g.is_null() => continue,
            other => bail!(
                "{}: geometry type {:?} is not a line. Baselines and shorelines must be LineString or MultiLineString.",
                path.display(),
                other.unwrap_or("?")
            ),
        };
        let Some(parts) = parts else {
            bail!("{}: a line has invalid coordinates.", path.display());
        };
        let props = f["properties"].as_object().cloned().unwrap_or_default();
        out.push(LineFeature { props, parts });
    }
    Ok((out, crs))
}

/// Writes a single-part polyline shapefile (`.shp/.shx/.dbf`, plus `.prj` when given).
pub fn write_polyline_shapefile(
    shp_path: &Path,
    lines: &[Vec<Pt>],
    rows: &[Map<String, Value>],
    prj_wkt: Option<&str>,
) -> Result<()> {
    if lines.len() != rows.len() || lines.is_empty() {
        bail!(
            "Cannot write {}: {} lines for {} attribute rows.",
            shp_path.display(),
            lines.len(),
            rows.len()
        );
    }
    let mut body = Vec::new();
    let mut shx = Vec::with_capacity(lines.len() * 8);
    let mut bbox = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for (i, line) in lines.iter().enumerate() {
        if line.len() < 2 {
            bail!("Line {} has fewer than 2 vertices.", i + 1);
        }
        let mut b = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for p in line {
            b = [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ];
        }
        bbox = [
            bbox[0].min(b[0]),
            bbox[1].min(b[1]),
            bbox[2].max(b[2]),
            bbox[3].max(b[3]),
        ];
        let content_words = ((48 + line.len() * 16) / 2) as i32;
        shx.extend_from_slice(&(((100 + body.len()) / 2) as i32).to_be_bytes());
        shx.extend_from_slice(&content_words.to_be_bytes());
        body.extend_from_slice(&((i as i32) + 1).to_be_bytes());
        body.extend_from_slice(&content_words.to_be_bytes());
        body.extend_from_slice(&3_i32.to_le_bytes()); // PolyLine
        for v in b {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&1_i32.to_le_bytes()); // NumParts
        body.extend_from_slice(&(line.len() as i32).to_le_bytes());
        body.extend_from_slice(&0_i32.to_le_bytes()); // Parts[0]
        for p in line {
            body.extend_from_slice(&p[0].to_le_bytes());
            body.extend_from_slice(&p[1].to_le_bytes());
        }
    }
    if let Some(parent) = shp_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut shp_all = write_shp_header(3, 100 + body.len(), bbox);
    shp_all.extend_from_slice(&body);
    let mut shx_all = write_shp_header(3, 100 + shx.len(), bbox);
    shx_all.extend_from_slice(&shx);
    fs::write(shp_path, shp_all)?;
    fs::write(shp_path.with_extension("shx"), shx_all)?;
    write_dbf(shp_path, rows)?;
    if let Some(wkt) = prj_wkt {
        fs::write(shp_path.with_extension("prj"), wkt)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn polyline_round_trip_keeps_coordinates_attributes_and_crs() {
        let dir = tempfile::tempdir().unwrap();
        let shp = dir.path().join("garis.shp");
        let lines = vec![
            vec![[430_000.5, 9_230_000.25], [430_100.0, 9_230_050.0]],
            vec![[1.0, 2.0], [3.0, 4.0], [5.0, 6.0]],
        ];
        let rows: Vec<Map<String, Value>> = [
            json!({"TR_ID": 1, "EPR_MYR": -1.5}),
            json!({"TR_ID": 2, "EPR_MYR": null}),
        ]
        .into_iter()
        .map(|v| v.as_object().unwrap().clone())
        .collect();
        write_polyline_shapefile(&shp, &lines, &rows, Some(&utm_prj_wkt(49, true))).unwrap();

        let (feats, crs) = read_lines_projected(&shp).unwrap();
        assert_eq!(crs.key, "UTM49S");
        assert_eq!(crs.epsg, Some(32749));
        assert_eq!(feats.len(), 2);
        assert_eq!(feats[0].parts, vec![lines[0].clone()]);
        assert_eq!(feats[1].parts[0].len(), 3);
        assert_eq!(feats[0].props["TR_ID"].as_f64(), Some(1.0));
        assert!((feats[0].props["EPR_MYR"].as_f64().unwrap() + 1.5).abs() < 1e-9);
    }

    /// One Polygon record (shape type 5) with the given rings, plus .shx/.dbf/.prj.
    fn write_one_polygon(shp: &Path, rings: &[Vec<Pt>], row: Map<String, Value>) {
        let n: usize = rings.iter().map(Vec::len).sum();
        let words = ((44 + 4 * rings.len() + 16 * n) / 2) as i32;
        let bbox: [f64; 4] = [0.0, 0.0, 100.0, 100.0];
        let mut rec = Vec::new();
        rec.extend_from_slice(&1_i32.to_be_bytes());
        rec.extend_from_slice(&words.to_be_bytes());
        rec.extend_from_slice(&5_i32.to_le_bytes());
        for v in bbox {
            rec.extend_from_slice(&v.to_le_bytes());
        }
        rec.extend_from_slice(&(rings.len() as i32).to_le_bytes());
        rec.extend_from_slice(&(n as i32).to_le_bytes());
        let mut start = 0;
        for r in rings {
            rec.extend_from_slice(&(start as i32).to_le_bytes());
            start += r.len();
        }
        for p in rings.iter().flatten() {
            rec.extend_from_slice(&p[0].to_le_bytes());
            rec.extend_from_slice(&p[1].to_le_bytes());
        }
        let mut all = write_shp_header(5, 100 + rec.len(), bbox);
        all.extend_from_slice(&rec);
        fs::write(shp, all).unwrap();
        let mut shx = write_shp_header(5, 108, bbox);
        shx.extend_from_slice(&50_i32.to_be_bytes());
        shx.extend_from_slice(&words.to_be_bytes());
        fs::write(shp.with_extension("shx"), shx).unwrap();
        write_dbf(shp, &[row]).unwrap();
        fs::write(shp.with_extension("prj"), utm_prj_wkt(49, true)).unwrap();
    }

    #[test]
    fn polygon_areas_subtract_holes_in_shp_and_geojson() {
        let dir = tempfile::tempdir().unwrap();
        let shp = dir.path().join("lahan.shp");
        // ESRI: outer ring clockwise, hole counter-clockwise. 100 x 100 m minus 50 x 50 m.
        let outer = vec![
            [0.0, 0.0],
            [0.0, 100.0],
            [100.0, 100.0],
            [100.0, 0.0],
            [0.0, 0.0],
        ];
        let hole = vec![
            [25.0, 25.0],
            [75.0, 25.0],
            [75.0, 75.0],
            [25.0, 75.0],
            [25.0, 25.0],
        ];
        let row = json!({"PL": "Sawah"}).as_object().unwrap().clone();
        write_one_polygon(&shp, &[outer, hole], row);
        let (feats, crs) = read_polygon_areas(&shp).unwrap();
        assert_eq!(crs.key, "UTM49S");
        assert_eq!(feats.len(), 1);
        assert!(
            (feats[0].area_m2 - 7_500.0).abs() < 1e-6,
            "{}",
            feats[0].area_m2
        );
        assert_eq!(feats[0].props["PL"], "Sawah");

        let gj = dir.path().join("lahan.geojson");
        let ring =
            |x0: f64, s: f64| json!([[x0, 0.0], [x0 + s, 0.0], [x0 + s, s], [x0, s], [x0, 0.0]]);
        let doc = json!({"type": "FeatureCollection",
        "crs": {"type": "name", "properties": {"name": "EPSG:32749"}},
        "features": [
            {"type": "Feature", "properties": {"PL": "A"},
             "geometry": {"type": "Polygon", "coordinates": [ring(0.0, 100.0), ring(25.0, 50.0)]}},
            {"type": "Feature", "properties": {"PL": "B"},
             "geometry": {"type": "MultiPolygon", "coordinates": [[ring(0.0, 10.0)], [ring(500.0, 20.0)]]}}
        ]});
        fs::write(&gj, doc.to_string()).unwrap();
        let (feats, _) = read_polygon_areas(&gj).unwrap();
        assert!(
            (feats[0].area_m2 - 7_500.0).abs() < 1e-6,
            "{}",
            feats[0].area_m2
        );
        assert!(
            (feats[1].area_m2 - 500.0).abs() < 1e-6,
            "{}",
            feats[1].area_m2
        );
        assert_eq!(feats[1].props["PL"], "B");
    }

    #[test]
    fn non_metric_or_missing_crs_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let shp = dir.path().join("wgs.shp");
        let row = vec![json!({"A": 1}).as_object().unwrap().clone()];
        write_polyline_shapefile(&shp, &[vec![[110.0, -7.0], [110.1, -7.1]]], &row, None).unwrap();
        let err = read_lines_projected(&shp).unwrap_err().to_string();
        assert!(
            err.contains("no .prj") && err.contains("geokit gp project"),
            "{err}"
        );

        fs::write(shp.with_extension("prj"), r#"GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]"#).unwrap();
        let err = read_lines_projected(&shp).unwrap_err().to_string();
        assert!(err.contains("degrees"), "{err}");

        fs::write(shp.with_extension("prj"), r#"PROJCS["WGS_1984_Web_Mercator_Auxiliary_Sphere",GEOGCS["GCS_WGS_1984"],PROJECTION["Mercator_Auxiliary_Sphere"],UNIT["Meter",1.0]]"#).unwrap();
        let err = read_lines_projected(&shp).unwrap_err().to_string();
        assert!(err.contains("Web Mercator"), "{err}");

        fs::write(shp.with_extension("prj"), r#"PROJCS["Some_Feet_CRS",GEOGCS["GCS_X"],PROJECTION["Lambert_Conformal_Conic"],UNIT["Foot_US",0.3048006096012192]]"#).unwrap();
        let err = read_lines_projected(&shp).unwrap_err().to_string();
        assert!(err.contains("not metres"), "{err}");

        fs::write(shp.with_extension("prj"), r#"PROJCS["Some_Metre_LCC",GEOGCS["GCS_X",UNIT["Degree",0.017]],PROJECTION["Lambert_Conformal_Conic"],UNIT["Meter",1.0]]"#).unwrap();
        let (_, crs) = read_lines_projected(&shp).unwrap();
        assert!(crs.key.starts_with("WKT:") && crs.epsg.is_none());
    }

    #[test]
    fn geojson_needs_a_metric_crs_member() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("garis.geojson");
        let line = json!({"type": "Feature", "properties": {"ID": 7}, "geometry": {"type": "MultiLineString", "coordinates": [[[0.0, 0.0], [10.0, 0.0]], [[20.0, 0.0], [30.0, 5.0]]]}});
        fs::write(&p, json!({"type": "FeatureCollection", "crs": {"type": "name", "properties": {"name": "urn:ogc:def:crs:EPSG::32749"}}, "features": [line]}).to_string()).unwrap();
        let (feats, crs) = read_lines_projected(&p).unwrap();
        assert_eq!(crs.key, "UTM49S");
        assert_eq!(feats[0].parts.len(), 2);
        assert_eq!(feats[0].props["ID"], 7);

        fs::write(&p, json!({"type": "FeatureCollection", "crs": {"type": "name", "properties": {"name": "EPSG:23835"}}, "features": [line]}).to_string()).unwrap();
        assert_eq!(read_lines_projected(&p).unwrap().1.key, "TM3:109.5");

        fs::write(
            &p,
            json!({"type": "FeatureCollection", "features": [line]}).to_string(),
        )
        .unwrap();
        assert!(read_lines_projected(&p)
            .unwrap_err()
            .to_string()
            .contains("no \"crs\""));
        fs::write(&p, json!({"type": "FeatureCollection", "crs": {"type": "name", "properties": {"name": "EPSG:3857"}}, "features": [line]}).to_string()).unwrap();
        assert!(read_lines_projected(&p)
            .unwrap_err()
            .to_string()
            .contains("EPSG:3857"));
        let pt = json!({"type": "FeatureCollection", "crs": {"type": "name", "properties": {"name": "EPSG:32749"}}, "features": [{"type": "Feature", "properties": {}, "geometry": {"type": "Point", "coordinates": [0.0, 0.0]}}]});
        fs::write(&p, pt.to_string()).unwrap();
        assert!(read_lines_projected(&p)
            .unwrap_err()
            .to_string()
            .contains("not a line"));
    }
}
