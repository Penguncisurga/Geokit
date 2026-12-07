//! `geokit live add-manifest`: load a whole layer tree (groups, order, visibility, names,
//! styles) into the open ArcGIS Pro / ArcMap map from one JSON or TOML file.
//!
//! Items are listed top to bottom as in the Contents pane. The bridge creates new groups on
//! top and inserts into groups at the top, so items are sent bottom-up to keep the file order.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

use crate::engine::abs_string;

/// `live style` options a manifest layer may set (same names as the style request).
const STYLE_KEYS: &[&str] = &[
    "field",
    "mode",
    "preset",
    "colors",
    "color",
    "classes_count",
    "break_method",
    "outline_color",
    "outline_width",
    "outline_style",
    "width",
    "size",
    "marker",
    "hollow",
    "transparency",
    "classes",
    "min",
    "max",
    "midpoint",
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    /// Folder that relative paths start from (default: the manifest's folder).
    #[serde(default)]
    base_dir: Option<PathBuf>,
    #[serde(default)]
    layers: Vec<Item>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Item {
    Group(GroupItem),
    Layer(LayerItem),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupItem {
    group: String,
    #[serde(default)]
    visible: Option<bool>,
    #[serde(default)]
    layers: Vec<Item>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerItem {
    path: PathBuf,
    /// Display name in the Contents pane (default: what the bridge names it).
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    visible: Option<bool>,
    #[serde(default)]
    style: Option<Map<String, Value>>,
}

fn parse_manifest(file: &Path) -> Result<Manifest> {
    let raw = std::fs::read_to_string(file)
        .with_context(|| format!("Cannot read manifest {}", file.display()))?;
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let manifest: Manifest = match ext.as_str() {
        "json" => serde_json::from_str(&raw)
            .with_context(|| format!("Invalid manifest JSON in {}", file.display()))?,
        "toml" => toml::from_str(&raw)
            .with_context(|| format!("Invalid manifest TOML in {}", file.display()))?,
        _ => bail!("Manifest must be a .json or .toml file: {}", file.display()),
    };
    validate_items(&manifest.layers)?;
    Ok(manifest)
}

fn validate_items(items: &[Item]) -> Result<()> {
    for item in items {
        match item {
            Item::Group(g) => {
                if g.group.trim().is_empty() || g.group.contains(['/', '\\']) {
                    bail!(
                        "Manifest group names must be non-empty and contain no '/' or '\\' \
                         (nest groups instead): '{}'",
                        g.group
                    );
                }
                validate_items(&g.layers)?;
            }
            Item::Layer(l) => {
                if let Some(style) = &l.style {
                    if let Some(bad) = style.keys().find(|k| !STYLE_KEYS.contains(&k.as_str())) {
                        bail!(
                            "Unknown style option '{bad}' for {}; allowed: {}",
                            l.path.display(),
                            STYLE_KEYS.join(", ")
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

/// Collects what was loaded and what failed, so one bad layer does not stop the rest.
struct Loader<'a> {
    send: &'a mut dyn FnMut(&Value) -> Result<Value>,
    base: PathBuf,
    added: Vec<Value>,
    errors: Vec<Value>,
}

impl Loader<'_> {
    fn load(&mut self, items: &[Item], parent: Option<&str>) {
        for item in items.iter().rev() {
            match item {
                Item::Group(g) => self.load_group(g, parent),
                Item::Layer(l) => self.load_layer(l, parent),
            }
        }
    }

    fn load_group(&mut self, g: &GroupItem, parent: Option<&str>) {
        let full = match parent {
            Some(p) => format!("{p}/{}", g.group.trim()),
            None => g.group.trim().to_string(),
        };
        let mut req = json!({ "action": "group_layers", "group": full, "layers": [] });
        if let Some(v) = g.visible {
            req["visible"] = json!(v);
        }
        if let Err(e) = (self.send)(&req) {
            // Without its group the children cannot be placed: report them once, skip.
            self.errors
                .push(json!({ "group": full, "error": e.to_string() }));
            return;
        }
        self.load(&g.layers, Some(&full));
    }

    fn load_layer(&mut self, l: &LayerItem, parent: Option<&str>) {
        let path = if l.path.is_absolute() {
            l.path.clone()
        } else {
            self.base.join(&l.path)
        };
        let targets = match crate::commands::live::resolve_live_add_targets(&path) {
            Ok(t) => t,
            Err(e) => {
                self.errors
                    .push(json!({ "path": abs_string(&path), "error": e.to_string() }));
                return;
            }
        };
        for target in targets.iter().rev() {
            self.add_one(l, target, parent);
        }
    }

    fn add_one(&mut self, l: &LayerItem, target: &Path, parent: Option<&str>) {
        let mut req = json!({ "action": "add_layer", "path": abs_string(target) });
        if let Some(p) = parent {
            req["group"] = json!(p);
            req["position"] = json!("top");
        }
        if let Some(n) = l.name.as_deref().filter(|n| !n.trim().is_empty()) {
            req["name"] = json!(n);
        }
        if let Some(v) = l.visible {
            req["visible"] = json!(v);
        }
        let resp = match (self.send)(&req) {
            Ok(r) => r,
            Err(e) => {
                self.errors
                    .push(json!({ "path": abs_string(target), "error": e.to_string() }));
                return;
            }
        };
        let name = resp["added"]
            .as_str()
            .map(str::to_string)
            .or_else(|| l.name.clone())
            .unwrap_or_else(|| {
                target
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
        // Full TOC name (Group\Sub\Layer) so later requests cannot hit a same-named layer.
        let long_name = match parent {
            Some(p) => format!("{}\\{name}", p.replace('/', "\\")),
            None => name.clone(),
        };
        if parent.is_none() {
            let order = json!({ "action": "order_layer", "layer": long_name, "position": "top" });
            if let Err(e) = (self.send)(&order) {
                self.errors
                    .push(json!({ "layer": long_name, "error": e.to_string() }));
            }
        }
        if let Some(style) = &l.style {
            let mut req = json!({ "action": "style_layer", "layer": long_name });
            for (k, v) in style {
                req[k] = v.clone();
            }
            if let Err(e) = (self.send)(&req) {
                self.errors
                    .push(json!({ "layer": long_name, "error": e.to_string() }));
            }
        }
        self.added
            .push(json!({ "layer": long_name, "path": abs_string(target) }));
    }
}

pub(crate) fn run(file: &Path, port: u16) -> Result<Value> {
    // Item paths are confined too, in resolve_live_add_targets.
    crate::gis::validate_within_workspace_root(file)?;
    let manifest = parse_manifest(file)?;
    let manifest_dir = file
        .canonicalize()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let base = match &manifest.base_dir {
        Some(b) if b.is_absolute() => b.clone(),
        Some(b) => manifest_dir.join(b),
        None => manifest_dir,
    };
    let mut send = |req: &Value| crate::commands::live::send_live_request(port, req);
    let mut loader = Loader {
        send: &mut send,
        base,
        added: Vec::new(),
        errors: Vec::new(),
    };
    loader.load(&manifest.layers, None);
    if loader.added.is_empty() && !loader.errors.is_empty() {
        bail!(
            "No layers loaded from {}: {}",
            file.display(),
            serde_json::to_string_pretty(&loader.errors)?
        );
    }
    // Report in file order (they were loaded bottom-up).
    loader.added.reverse();
    Ok(json!({
        "ok": loader.errors.is_empty(),
        "added_count": loader.added.len(),
        "error_count": loader.errors.len(),
        "added": loader.added,
        "errors": loader.errors,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn toml_manifest_parses_nested_groups() {
        let dir = tempfile::tempdir().unwrap();
        let f = write(
            dir.path(),
            "peta.toml",
            r##"
[[layers]]
group = "05 Hasil"
[[layers.layers]]
path = "a.tif"
name = "A"
style = { mode = "unique", transparency = 20 }

[[layers]]
path = "b.shp"
visible = false

[[layers]]
path = "vel.tif"
style = { mode = "stretch", colors = "#B2182B,#F7F7F7,#2166AC", min = -130, max = 10, midpoint = 0, transparency = 20 }
"##,
        );
        let m = parse_manifest(&f).unwrap();
        assert_eq!(m.layers.len(), 3);
        assert!(matches!(&m.layers[0], Item::Group(g) if g.layers.len() == 1));
        assert!(matches!(&m.layers[1], Item::Layer(l) if l.visible == Some(false)));
    }

    #[test]
    fn manifest_rejects_typos_and_bad_groups() {
        let dir = tempfile::tempdir().unwrap();
        let typo = write(
            dir.path(),
            "a.json",
            r#"{"layers":[{"path":"a.tif","visibel":true}]}"#,
        );
        assert!(parse_manifest(&typo).is_err(), "unknown key must fail");
        let style = write(
            dir.path(),
            "b.json",
            r#"{"layers":[{"path":"a.tif","style":{"action":"remove_layer"}}]}"#,
        );
        let err = parse_manifest(&style).unwrap_err().to_string();
        assert!(err.contains("Unknown style option 'action'"), "{err}");
        let slash = write(
            dir.path(),
            "c.json",
            r#"{"layers":[{"group":"A/B","layers":[]}]}"#,
        );
        assert!(
            parse_manifest(&slash).is_err(),
            "group names must not contain '/'"
        );
        let ext = write(dir.path(), "d.yaml", "layers: []");
        assert!(parse_manifest(&ext).is_err());
    }
}
