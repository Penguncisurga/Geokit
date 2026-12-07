//! `--inventory` and `--live` of `model overlay` and `hazard landslide` (hazard spec v3.1 §4,
//! owner decisions 2026-12-07): validate the class raster against an event inventory with
//! `model validate`, and show the class and score rasters in ArcGIS Pro through the live bridge.

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use super::model_validate::{Expect, InventoryMode, InventoryUse, ValidateArgs};

/// Field of the class raster's attribute table holding the class names (see `_write_class_labels`).
pub const CLASS_LABEL_FIELD: &str = "KELAS";

#[derive(Debug, Clone, Default, Args)]
pub struct InventoryFlags {
    /// Event inventory (points or polygons, same CRS): validates the class raster with `model validate`
    #[arg(long)]
    pub inventory: Option<PathBuf>,
    /// Were the events used to build the map? none -> prediction rate, fitted -> success rate (required with --inventory)
    #[arg(long, value_enum, requires = "inventory")]
    pub inventory_use: Option<InventoryUse>,
    /// SQL filter on the inventory, e.g. the source zone of landslide polygons
    #[arg(long, requires = "inventory")]
    pub inventory_where: Option<String>,
    /// Polygon inventory: event area per class (default) or one event per centroid
    #[arg(long, value_enum, requires = "inventory")]
    pub inventory_mode: Option<InventoryMode>,
    /// Event attribute naming events in the validation report
    #[arg(long, requires = "inventory")]
    pub id_field: Option<String>,
}

#[derive(Debug, Clone, Default, Args)]
pub struct LiveFlags {
    /// Also add the class and score rasters to a map of the running ArcGIS Pro (live bridge)
    #[arg(long)]
    pub live: bool,
    /// ArcGIS Pro map to add them to (default: the active map)
    #[arg(long, requires = "live")]
    pub map: Option<String>,
    /// Live bridge TCP port
    #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
    pub live_port: u16,
}

/// The checked validation request: inventory, its use and where events should gather.
pub struct Validation {
    pub flags: InventoryFlags,
    pub inventory: PathBuf,
    pub inventory_use: InventoryUse,
    pub expect: Expect,
}

/// None without --inventory; otherwise --inventory-use and an expect are required (no guess).
pub fn check_inventory(f: &InventoryFlags, expect: Option<Expect>) -> Result<Option<Validation>> {
    let Some(inventory) = f.inventory.clone() else {
        return Ok(None);
    };
    let Some(inventory_use) = f.inventory_use else {
        bail!("--inventory needs --inventory-use none|fitted: were these events used to build the map? (none -> prediction rate, fitted -> success rate)");
    };
    let Some(expect) = expect else {
        bail!("--inventory needs --expect high|low: in which classes should the events gather?");
    };
    crate::gis::validate_within_workspace_root(&inventory)?;
    if !inventory.is_file() {
        bail!("Inventory does not exist: {}", inventory.display());
    }
    Ok(Some(Validation {
        flags: f.clone(),
        inventory,
        inventory_use,
        expect,
    }))
}

/// Validation of a class raster (classes lightest to heaviest) with its score raster as the
/// continuous curve; reports go to `out` (validate.csv / .md / .json).
pub fn validate_args(
    v: &Validation,
    class_raster: &Path,
    score_raster: &Path,
    class_names: Vec<String>,
    out: &Path,
) -> ValidateArgs {
    ValidateArgs {
        input: class_raster.to_path_buf(),
        class_field: Some(CLASS_LABEL_FIELD.into()),
        class_order: class_names,
        inventory: v.inventory.clone(),
        inventory_where: v.flags.inventory_where.clone(),
        inventory_mode: v.flags.inventory_mode,
        aoi: None,
        score: Some(score_raster.to_path_buf()),
        expect: v.expect,
        inventory_use: v.inventory_use,
        id_field: v.flags.id_field.clone(),
        out: Some(out.to_path_buf()),
        json: false,
    }
}

/// Report files of the validation in `out`, for the Safe Mode check before anything runs.
pub fn validation_targets(out: &Path) -> Vec<PathBuf> {
    super::model_validate::output_files(out)
}

/// Runs the validation; returns the short summary embedded in the overlay / hazard report.
pub fn run_validation(args: &ValidateArgs, propy: Option<&Path>) -> Result<Value> {
    let (p, written) = super::model_validate::compute(args, propy)
        .context("Validation against the inventory (nothing else was undone)")?;
    Ok(json!({
        "curve": p["curve"],
        "expect": p["expect"],
        "summary": p["summary"],
        "score_curve_auc": p["score_curve"]["auc"],
        "files": written.iter().map(|f| f.display().to_string()).collect::<Vec<_>>(),
    }))
}

/// One line on the validation for the console and the hazard report.
pub fn validation_line(v: &Value) -> String {
    let auc = |x: &Value| x.as_f64().map_or("-".to_string(), |a| format!("{a:.4}"));
    format!(
        "Validation ({}, expect {}): class AUC {}, score-curve AUC {}; report: {}",
        v["curve"].as_str().unwrap_or(""),
        v["expect"].as_str().unwrap_or(""),
        auc(&v["summary"]["auc"]),
        auc(&v["score_curve_auc"]),
        v["files"]
            .as_array()
            .and_then(|f| f
                .iter()
                .find_map(|x| x.as_str().filter(|s| s.ends_with(".md"))))
            .unwrap_or("-")
    )
}

/// Before any computing: the bridge must answer, so a long run does not end without its map.
pub fn live_preflight(l: &LiveFlags) -> Result<()> {
    if !l.live {
        return Ok(());
    }
    super::live::set_target(l.map.clone(), None);
    super::live::send_live_request(l.live_port, &json!({ "action": "ping" })).with_context(|| {
        format!(
            "--live: the GeoKit bridge does not answer on port {}; start it in ArcGIS Pro (toolbox `Start GeoKit Live Bridge`) or drop --live. Nothing was computed.",
            l.live_port
        )
    })?;
    Ok(())
}

/// What `live_show` puts on the map.
pub struct LiveLayers<'a> {
    pub group: &'a str,
    pub label: &'a str,
    pub class_raster: &'a Path,
    pub class_names: &'a [String],
    pub score_raster: &'a Path,
    pub score_range: (f64, f64),
    pub preset: &'a str,
}

fn bridge_ok(res: Value, what: &str) -> Result<Value> {
    if res["ok"].as_bool() == Some(false) {
        bail!(
            "--live: {what} failed in ArcGIS Pro: {}",
            res["error"].as_str().unwrap_or("no message")
        );
    }
    Ok(res)
}

/// Adds the class raster (colour per class, in class order) and the score raster (hidden,
/// stretched over the class range) into one group of the target map.
pub fn live_show(l: &LiveFlags, s: &LiveLayers) -> Result<Value> {
    use crate::engine::abs_string;
    let port = l.live_port;
    let class_name = format!("{} - kelas", s.label);
    let score_name = format!("{} - skor", s.label);
    let send =
        |req: Value, what: &str| bridge_ok(super::live::send_live_request(port, &req)?, what);
    send(
        json!({ "action": "add_layer", "path": abs_string(s.score_raster), "group": s.group,
                "name": score_name, "visible": false }),
        "adding the score raster",
    )?;
    send(
        json!({ "action": "add_layer", "path": abs_string(s.class_raster), "group": s.group,
                "name": class_name }),
        "adding the class raster",
    )?;
    let path = |n: &str| format!("{}/{}", s.group, n);
    send(
        json!({ "action": "style_layer", "layer": path(&class_name), "mode": "unique",
                "field": CLASS_LABEL_FIELD, "preset": s.preset, "classes": s.class_names.join(",") }),
        "styling the class raster",
    )?;
    send(
        json!({ "action": "style_layer", "layer": path(&score_name), "mode": "stretch",
                "preset": s.preset, "min": s.score_range.0, "max": s.score_range.1 }),
        "styling the score raster",
    )?;
    Ok(json!({ "group": s.group, "layers": [class_name, score_name], "port": port, "map": l.map }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_needs_use_and_expect() {
        assert!(check_inventory(&InventoryFlags::default(), None)
            .unwrap()
            .is_none());
        let f = InventoryFlags {
            inventory: Some("kejadian.shp".into()),
            ..InventoryFlags::default()
        };
        let e = check_inventory(&f, Some(Expect::High)).err().unwrap();
        assert!(e.to_string().contains("--inventory-use"));
        let f = InventoryFlags {
            inventory_use: Some(InventoryUse::None),
            ..f
        };
        let e = check_inventory(&f, None).err().unwrap();
        assert!(e.to_string().contains("--expect"));
        let e = check_inventory(&f, Some(Expect::High)).err().unwrap();
        assert!(e.to_string().contains("does not exist"));
    }

    #[test]
    fn validation_uses_class_labels_and_score_curve() {
        let v = Validation {
            flags: InventoryFlags::default(),
            inventory: "kejadian.shp".into(),
            inventory_use: InventoryUse::Fitted,
            expect: Expect::High,
        };
        let names = vec!["Rendah".to_string(), "Sedang".into(), "Tinggi".into()];
        let a = validate_args(
            &v,
            Path::new("o/overlay_class.tif"),
            Path::new("o/overlay_score.tif"),
            names.clone(),
            Path::new("o"),
        );
        assert_eq!(a.class_field.as_deref(), Some(CLASS_LABEL_FIELD));
        assert_eq!(a.class_order, names);
        assert_eq!(a.score.as_deref(), Some(Path::new("o/overlay_score.tif")));
        assert_eq!(a.expect, Expect::High);
        assert!(!a.json);
    }
}
