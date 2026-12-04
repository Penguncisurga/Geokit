//! Raster mode of `geokit hydro cn` (ArcGIS Pro): the runner combines the land-cover raster with
//! the soil groups and counts cells per combination; GeoKit resolves the CN of each combination
//! with the same rules as the vector mode; the runner then writes the CN and runoff rasters.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

use super::curve_number::{convert_arc, parse_hsg, preset_class};
use super::curve_number_report::{self as report, CnRun, CnSource, Unit};

/// Keys of the attribute map GeoKit builds for every combination.
const CLASS_KEY: &str = "CLASS";
const HSG_KEY: &str = "HSG";
pub const CN_RASTER: &str = "cn.tif";
pub const Q_RASTER: &str = "q_mm.tif";

pub struct CnRasterRun {
    pub base: CnRun,
    /// Soil groups: integer raster or polygons (.shp / .geojson / feature class).
    pub hsg_layer: PathBuf,
    /// Attribute-table field with the class name; none = the pixel value is the class.
    pub lulc_field: Option<String>,
    /// Field with the soil group (required for polygons); none = the pixel value.
    pub hsg_field: Option<String>,
    /// Folder for cn.tif and q_mm.tif; none = report only.
    pub raster_out: Option<PathBuf>,
    pub override_propy: Option<PathBuf>,
}

/// What `hydro_cn_tabulate` writes.
#[derive(Debug, Deserialize)]
pub(crate) struct Tabulation {
    pub crs_label: String,
    pub cell_w: f64,
    pub cell_h: f64,
    pub combo_raster: String,
    /// Valid land-cover cells, when the raster has a count; cells without a soil group drop out
    /// of the combination.
    pub lulc_cells: Option<u64>,
    pub combos: Vec<Combo>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Combo {
    pub value: i64,
    pub lulc_class: String,
    pub hsg_text: String,
    pub count: u64,
}

pub fn is_raster(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "tif" | "tiff" | "img"))
}

fn is_polygon_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "shp" | "geojson"))
}

/// The CN settings of the run, with the attribute keys of the combination map.
fn internal_source(source: &CnSource) -> Result<CnSource> {
    match source {
        CnSource::Classes {
            preset,
            lookup,
            dual,
            ..
        } => Ok(CnSource::Classes {
            lulc_field: CLASS_KEY.into(),
            hsg_field: HSG_KEY.into(),
            preset: *preset,
            lookup: lookup.clone(),
            dual: *dual,
        }),
        CnSource::Field(_) => {
            bail!("Raster mode needs land-cover classes: --cn-field is for vector or table input.")
        }
    }
}

/// One land unit per combination of land-cover class and soil group.
pub(crate) fn units_from_tabulation(t: &Tabulation) -> Result<Vec<Unit>> {
    if !(t.cell_w > 0.0 && t.cell_h > 0.0) {
        bail!("The land-cover raster has no valid cell size.");
    }
    let cell_m2 = t.cell_w * t.cell_h;
    if t.combos.is_empty() {
        bail!("No cell has both a land-cover class and a soil group: check that the two layers overlap.");
    }
    Ok(t.combos
        .iter()
        .map(|c| {
            let mut props = Map::new();
            props.insert(CLASS_KEY.into(), Value::String(c.lulc_class.clone()));
            props.insert(HSG_KEY.into(), Value::String(c.hsg_text.clone()));
            Unit {
                props,
                area_m2: c.count as f64 * cell_m2,
            }
        })
        .collect())
}

/// `[combination value, CN at the run's ARC]`; -1 marks excluded (cloud) cells, written as NoData.
pub(crate) fn cn_map(t: &Tabulation, source: &CnSource, cfg: &CnRun) -> Result<Vec<(i64, f64)>> {
    let CnSource::Classes {
        preset,
        lookup,
        dual,
        ..
    } = source
    else {
        bail!("Raster mode needs land-cover classes.");
    };
    t.combos
        .iter()
        .map(|c| {
            if *preset && preset_class(&c.lulc_class).is_some_and(|p| p.excluded) {
                return Ok((c.value, -1.0));
            }
            let hsg = parse_hsg(&c.hsg_text, *dual)?;
            match report::class_cn(&c.lulc_class, hsg, *preset, lookup) {
                Ok(Some((_, cn, _, _))) => Ok((c.value, convert_arc(cn, cfg.arc))),
                Ok(None) => Ok((c.value, -1.0)),
                // resolve_groups already refused unresolved classes with the full list.
                Err(_) => bail!("No CN for class '{}'.", c.lulc_class),
            }
        })
        .collect()
}

fn read_tabulation(path: &Path) -> Result<Tabulation> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("ArcGIS Pro did not write the tabulation {}", path.display()))?;
    serde_json::from_str(&text).context("Invalid tabulation from the ArcGIS Pro runner")
}

fn raster_targets(dir: &Path) -> [PathBuf; 2] {
    [dir.join(CN_RASTER), dir.join(Q_RASTER)]
}

pub fn run(r: &CnRasterRun) -> Result<()> {
    let cfg = &r.base;
    for p in [&cfg.input, &r.hsg_layer] {
        crate::gis::validate_within_workspace_root(p)?;
        if !p.exists() {
            bail!("Input does not exist: {}", p.display());
        }
    }
    report::validate_params(cfg)?;
    let source = internal_source(&cfg.source)?;
    if is_polygon_file(&r.hsg_layer) && r.hsg_field.is_none() {
        bail!("--hsg-layer is a polygon layer: pass --hsg-field with its soil-group attribute (A, B, C, D, A/D, ...).");
    }

    // Every target is checked before ArcGIS runs (Safe Mode, workspace root).
    let inputs = report::report_inputs(cfg, &[r.hsg_layer.as_path()]);
    report::check_report_targets(cfg, &inputs)?;
    let targets = r.raster_out.as_deref().map(raster_targets);
    for t in targets.iter().flatten() {
        crate::gis::check_safe_output_path(t, &inputs, cfg.overwrite)?;
    }

    let work = tempfile::Builder::new()
        .prefix("geokit_cn_")
        .tempdir()
        .context("Failed to create a work folder for the raster combination")?;
    let result_json = work.path().join("tabulation.json");
    if cfg.json {
        // Keep stdout pure JSON: the runner's progress lines would precede it.
        crate::engine::set_quiet(true);
    }
    let propy = r.override_propy.as_deref();
    crate::engine::run_arcpy_job(
        propy,
        &json!({
            "action": "hydro_cn_tabulate",
            "input": crate::engine::abs_string(&cfg.input),
            "hsg": crate::engine::abs_string(&r.hsg_layer),
            "hsg_field": r.hsg_field,
            "lulc_field": r.lulc_field,
            "work_dir": work.path().display().to_string(),
            "result_json": result_json.display().to_string(),
        }),
    )?;
    let tab = read_tabulation(&result_json)?;
    let units = units_from_tabulation(&tab)?;
    // Refuses unmapped and wetland classes (with their areas) before any raster is written.
    let (groups, excluded_m2) = report::resolve_groups(&units, &source)?;
    let mapping = cn_map(&tab, &source, cfg)?;

    let mut payload = report::build_payload(cfg, &groups, excluded_m2, &tab.crs_label)?;
    if let Some([cn_tif, q_tif]) = &targets {
        crate::engine::run_arcpy_job(
            propy,
            &json!({
                "action": "hydro_cn_write",
                "combo_raster": tab.combo_raster,
                "cn_map": mapping,
                "rain_mm": cfg.rain_mm,
                "ia_ratio": cfg.ia_ratio,
                "cn_out": crate::engine::abs_string(cn_tif),
                "q_out": crate::engine::abs_string(q_tif),
                "inputs": inputs.iter().map(|p| crate::engine::abs_string(p)).collect::<Vec<_>>(),
            }),
        )?;
    }
    add_raster_section(&mut payload, r, &tab, targets.as_ref());
    report::emit(cfg, &payload, &inputs)
}

fn add_raster_section(
    payload: &mut Value,
    r: &CnRasterRun,
    t: &Tabulation,
    targets: Option<&[PathBuf; 2]>,
) {
    let cell_m2 = t.cell_w * t.cell_h;
    let combined: u64 = t.combos.iter().map(|c| c.count).sum();
    let uncovered_ha = t
        .lulc_cells
        .map(|n| n.saturating_sub(combined) as f64 * cell_m2 / 10_000.0)
        .filter(|ha| *ha > 0.0);
    payload["raster"] = json!({
        "hsg_layer": r.hsg_layer.display().to_string(),
        "cell_size_m": [t.cell_w, t.cell_h],
        "combinations": t.combos.len(),
        "uncovered_area_ha": uncovered_ha.map(|ha| (ha * 10_000.0).round() / 10_000.0),
        "cn_raster": targets.map(|t| t[0].display().to_string()),
        "q_raster": targets.map(|t| t[1].display().to_string()),
    });
    if let (Some(ha), Some(notes)) = (uncovered_ha, payload["provenance"]["notes"].as_array_mut()) {
        notes.push(Value::String(format!(
            "{ha:.2} ha of land-cover cells have no soil group in --hsg-layer and are left out of the composite and the rasters."
        )));
    }
    if targets.is_some() {
        let note = format!(
            "{CN_RASTER} holds each cell's CN at ARC {}; {Q_RASTER} its runoff Q (mm) for P = {} mm. Cloud cells are NoData.",
            payload["arc"].as_str().unwrap_or("II"),
            payload["rain_mm"]
        );
        if let Some(notes) = payload["provenance"]["notes"].as_array_mut() {
            notes.push(Value::String(note));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::curve_number::{parse_lookup_csv, Arc, DualHsg};

    fn tab() -> Tabulation {
        let c = |value, lulc_class: &str, hsg_text: &str, count| Combo {
            value,
            lulc_class: lulc_class.into(),
            hsg_text: hsg_text.into(),
            count,
        };
        Tabulation {
            crs_label: "WGS 84 / UTM zone 49S".into(),
            cell_w: 10.0,
            cell_h: 10.0,
            combo_raster: "combo.tif".into(),
            lulc_cells: Some(450),
            combos: vec![
                c(1, "Sawah", "C", 100),
                c(2, "Permukiman", "D", 175),
                c(3, "Hutan Mangrove Sekunder", "B/D", 100),
                c(4, "Awan", "C", 50),
            ],
        }
    }

    fn cfg(lookup: &str) -> CnRun {
        CnRun {
            input: "lc.tif".into(),
            rain_mm: 100.0,
            arc: Arc::II,
            ia_ratio: 0.2,
            source: CnSource::Classes {
                lulc_field: "PL".into(),
                hsg_field: "HSG".into(),
                preset: true,
                lookup: parse_lookup_csv(lookup, "uji").unwrap(),
                dual: Some(DualHsg::Undrained),
            },
            lookup_path: None,
            area_field: "AREA_HA".into(),
            out: None,
            json: true,
            overwrite: false,
        }
    }

    #[test]
    fn tabulation_matches_the_vector_mode_composite() {
        let t = tab();
        let cfg = cfg("class,a,b,c,d\nHutan Mangrove Sekunder,36,60,73,79\n");
        let src = internal_source(&cfg.source).unwrap();
        let units = units_from_tabulation(&t).unwrap();
        let (groups, excluded) = report::resolve_groups(&units, &src).unwrap();
        assert!(
            (excluded - 5_000.0).abs() < 1e-9,
            "cloud 50 cells of 100 m2"
        );
        let p = report::build_payload(&cfg, &groups, excluded, &t.crs_label).unwrap();
        // Same land units as the vector integration test: (79 + 92*1.75 + 85) / 3.75.
        let cn = p["summary"]["cn_composite"].as_f64().unwrap();
        assert!((cn - 86.667).abs() < 1e-3, "{cn}");

        let map = cn_map(&t, &src, &cfg).unwrap();
        assert_eq!(map, vec![(1, 85.0), (2, 92.0), (3, 79.0), (4, -1.0)]);

        let mut p = p;
        let r = CnRasterRun {
            base: cfg,
            hsg_layer: "hsg.shp".into(),
            lulc_field: Some("PL".into()),
            hsg_field: Some("HSG".into()),
            raster_out: None,
            override_propy: None,
        };
        add_raster_section(
            &mut p,
            &r,
            &Tabulation {
                lulc_cells: Some(500),
                ..t
            },
            None,
        );
        assert_eq!(
            p["raster"]["uncovered_area_ha"].as_f64(),
            Some(0.75),
            "500 - 425 cells of 100 m2"
        );
        assert!(p["provenance"]["notes"]
            .to_string()
            .contains("no soil group"));
    }

    #[test]
    fn wetland_without_lookup_and_arc_iii_mapping() {
        let t = tab();
        let mut cfg = cfg("class,a,b,c,d\nX,1,1,1,1\n");
        let src = internal_source(&cfg.source).unwrap();
        let units = units_from_tabulation(&t).unwrap();
        let err = report::resolve_groups(&units, &src)
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.contains("Hutan Mangrove Sekunder") && err.contains("1.00 ha"),
            "{err}"
        );

        cfg.arc = Arc::III;
        let t = Tabulation {
            combos: vec![tab().combos.remove(0)],
            ..tab()
        };
        // Sawah 85 at ARC III (NEH-630 Table 10-1: 85 -> 94).
        assert_eq!(cn_map(&t, &src, &cfg).unwrap(), vec![(1, 94.0)]);
        assert!(internal_source(&CnSource::Field("CN".into())).is_err());
    }
}
