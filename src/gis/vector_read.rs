//! Point and polygon-ring readers in the layer's own projected coordinates (metres),
//! for analyses that need the geometry itself, not only areas (`hydro rainfall`).

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

use super::shp::read_dbf_records_indexed;
use super::shp_projected::{
    coords, geojson_features, geojson_metric_crs, read_f64, read_i32, read_i32_be, read_shp_parts,
    ring_signed_area, shapefile_metric_crs, MetricCrs, Pt,
};

/// A point feature's attributes and position in the layer's projected CRS.
#[derive(Debug, Clone)]
pub struct PointFeature {
    pub props: Map<String, Value>,
    pub pt: Pt,
}

/// Point features of a `.shp` or `.geojson` in their own projected coordinates (metres).
pub fn read_points_projected(path: &Path) -> Result<(Vec<PointFeature>, MetricCrs)> {
    match lower_ext(path).as_str() {
        "shp" => {
            let crs = shapefile_metric_crs(path)?;
            Ok((read_shp_points(path)?, crs))
        }
        "geojson" | "json" => {
            let doc = read_geojson_doc(path)?;
            let crs = geojson_metric_crs(path, &doc)?;
            let mut out = Vec::new();
            for f in geojson_features(path, &doc)? {
                let g = &f["geometry"];
                let pt = match g["type"].as_str() {
                    Some("Point") => g["coordinates"]
                        .as_array()
                        .and_then(|c| Some([c.first()?.as_f64()?, c.get(1)?.as_f64()?])),
                    None if g.is_null() => continue,
                    other => bail!(
                        "{}: geometry type {:?} is not a point. Stations must be Point features.",
                        path.display(),
                        other.unwrap_or("?")
                    ),
                };
                let Some(pt) = pt else {
                    bail!("{}: a point has invalid coordinates.", path.display());
                };
                let props = f["properties"].as_object().cloned().unwrap_or_default();
                out.push(PointFeature { props, pt });
            }
            Ok((out, crs))
        }
        _ => bail!(
            "Unsupported point file {} (use .shp or .geojson).",
            path.display()
        ),
    }
}

/// True when a `.shp` / `.geojson` holds points (shape type 1, 11, 21 or GeoJSON Point), false
/// for any other geometry; the first non-null GeoJSON geometry decides.
pub fn is_point_layer(path: &Path) -> Result<bool> {
    if lower_ext(path) == "shp" {
        let shp = fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
        if shp.len() < 100 {
            bail!("Invalid shapefile: {}", path.display());
        }
        return Ok([1, 11, 21].contains(&read_i32(&shp, 32)));
    }
    let doc = read_geojson_doc(path)?;
    let feats = geojson_features(path, &doc)?;
    let first = feats.iter().find_map(|f| f["geometry"]["type"].as_str());
    Ok(first == Some("Point"))
}

/// Point records (shape types 1, 11, 21) of a `.shp`; deleted dBASE records are skipped.
fn read_shp_points(path: &Path) -> Result<Vec<PointFeature>> {
    let shp = fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
    if shp.len() < 100 {
        bail!("Invalid shapefile: {}", path.display());
    }
    let types = [1, 11, 21];
    let layer_type = read_i32(&shp, 32);
    if !types.contains(&layer_type) {
        bail!(
            "{} is not a point shapefile (shape type {layer_type}). Stations must be points.",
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
        if !matches!(slot, Some(None)) && types.contains(&read_i32(&shp, pos)) && len >= 20 {
            let pt = [read_f64(&shp, pos + 4), read_f64(&shp, pos + 12)];
            let props = slot.and_then(|o| o.clone()).unwrap_or_default();
            out.push(PointFeature { props, pt });
        }
        pos += len;
    }
    Ok(out)
}

/// A polygon feature's attributes, rings and planar area (m2; holes removed).
#[derive(Debug, Clone)]
pub struct PolygonFeature {
    pub props: Map<String, Value>,
    pub rings: Vec<Vec<Pt>>,
    pub area_m2: f64,
}

/// Polygon features of a `.shp` or `.geojson` as rings, in their own projected coordinates.
/// Each feature's rings are meant for an even-odd inside test, which removes holes.
pub fn read_polygon_rings(path: &Path) -> Result<(Vec<Vec<Vec<Pt>>>, MetricCrs)> {
    let (feats, crs) = read_polygons(path)?;
    Ok((feats.into_iter().map(|f| f.rings).collect(), crs))
}

/// Polygon features with attributes, rings and area, in their own projected coordinates.
pub fn read_polygons(path: &Path) -> Result<(Vec<PolygonFeature>, MetricCrs)> {
    match lower_ext(path).as_str() {
        "shp" => {
            let crs = shapefile_metric_crs(path)?;
            let feats =
                read_shp_parts(path, &[5, 15, 25], "polygon", "The area must be polygons.")?;
            // Shapefile outer rings run clockwise and holes counter-clockwise.
            let out = feats
                .into_iter()
                .map(|(props, rings)| {
                    let area_m2 = -rings.iter().map(|r| ring_signed_area(r)).sum::<f64>();
                    PolygonFeature {
                        props,
                        rings,
                        area_m2,
                    }
                })
                .collect();
            Ok((out, crs))
        }
        "geojson" | "json" => {
            let doc = read_geojson_doc(path)?;
            let crs = geojson_metric_crs(path, &doc)?;
            let rings =
                |v: &Value| -> Option<Vec<Vec<Pt>>> { v.as_array()?.iter().map(coords).collect() };
            let mut out = Vec::new();
            for f in geojson_features(path, &doc)? {
                let g = &f["geometry"];
                let polys: Option<Vec<Vec<Vec<Pt>>>> = match g["type"].as_str() {
                    Some("Polygon") => rings(&g["coordinates"]).map(|r| vec![r]),
                    Some("MultiPolygon") => g["coordinates"]
                        .as_array()
                        .and_then(|polys| polys.iter().map(rings).collect()),
                    None if g.is_null() => continue,
                    other => bail!(
                        "{}: geometry type {:?} is not a polygon. The area must be Polygon or MultiPolygon.",
                        path.display(),
                        other.unwrap_or("?")
                    ),
                };
                let Some(polys) = polys else {
                    bail!("{}: a polygon has invalid coordinates.", path.display());
                };
                // RFC 7946: first ring outer, the rest holes, whatever their winding.
                let area_m2 = polys
                    .iter()
                    .map(|p| {
                        let mut it = p.iter().map(|r| ring_signed_area(r).abs());
                        it.next().unwrap_or(0.0) - it.sum::<f64>()
                    })
                    .sum();
                let props = f["properties"].as_object().cloned().unwrap_or_default();
                out.push(PolygonFeature {
                    props,
                    rings: polys.concat(),
                    area_m2,
                });
            }
            Ok((out, crs))
        }
        _ => bail!(
            "Unsupported polygon file {} (use .shp or .geojson).",
            path.display()
        ),
    }
}

/// An attribute as text (case-insensitive field name); whole numbers without decimals.
pub fn prop_text(props: &Map<String, Value>, field: &str) -> Option<String> {
    let (_, v) = props.iter().find(|(k, _)| k.eq_ignore_ascii_case(field))?;
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        }),
        _ => None,
    }
}

fn lower_ext(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn read_geojson_doc(path: &Path) -> Result<Value> {
    serde_json::from_str(&super::read_text_no_bom(path)?)
        .with_context(|| format!("Invalid GeoJSON: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gis::shp::{write_point_shapefile_wgs84, write_polygon_shapefile_wgs84};
    use crate::gis::shp_projected::utm_prj_wkt;

    #[test]
    fn shapefile_points_and_rings_in_utm() {
        let dir = tempfile::tempdir().unwrap();
        let pts = dir.path().join("sta.shp");
        let mut row = Map::new();
        row.insert("KODE".into(), Value::String("S1".into()));
        write_point_shapefile_wgs84(&pts, &[(400_100.0, 9_100_200.0)], &[row]).unwrap();
        fs::write(pts.with_extension("prj"), utm_prj_wkt(49, true)).unwrap();
        let (feats, crs) = read_points_projected(&pts).unwrap();
        assert_eq!(crs.key, "UTM49S");
        assert_eq!(feats[0].pt, [400_100.0, 9_100_200.0]);
        assert_eq!(feats[0].props["KODE"], "S1");

        let poly = dir.path().join("das.shp");
        let ring = vec![
            [0.0, 0.0],
            [0.0, 10.0],
            [10.0, 10.0],
            [10.0, 0.0],
            [0.0, 0.0],
        ];
        write_polygon_shapefile_wgs84(&poly, &[ring], &[Map::new()]).unwrap();
        fs::write(poly.with_extension("prj"), utm_prj_wkt(49, true)).unwrap();
        let (rings, _) = read_polygon_rings(&poly).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0][0].len(), 5);

        // A polygon file is not a point file, and the reverse.
        assert!(read_points_projected(&poly).is_err());
        assert!(read_polygon_rings(&pts).is_err());
    }
}
