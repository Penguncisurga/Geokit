use anyhow::{bail, Result};
use std::fs;
use std::path::Path;

/// Layer-1 Preflight: verifies that a `.shp` file has its mandatory `.shx` and `.dbf` sidecars
/// before spawning Python/ArcPy or GDAL.
pub fn check_shapefile_bundle(path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "shp" || !path.is_file() {
        return Ok(());
    }
    let mut missing = Vec::new();
    for req in ["shx", "dbf"] {
        if !path.with_extension(req).is_file() {
            missing.push(format!(".{req}"));
        }
    }
    if !missing.is_empty() {
        bail!(
            "Incomplete shapefile bundle '{}': missing required sidecar file(s): {}.\n\
             Hint: Ensure .shp, .shx, and .dbf are kept together in the same folder.",
            path.display(),
            missing.join(", ")
        );
    }
    Ok(())
}

/// Layer-1 Preflight: detects active `.lock` files on an output shapefile/dataset so we fail fast
/// with a clear hint instead of waiting for ArcPy ERROR 000210 / 000601.
pub fn check_output_not_locked(out: &Path) -> Result<()> {
    let Some(parent) = out.parent() else {
        return Ok(());
    };
    if !parent.is_dir() {
        return Ok(());
    }
    let Some(stem) = out.file_stem().and_then(|s| s.to_str()) else {
        return Ok(());
    };
    if stem.is_empty() {
        return Ok(());
    }
    let prefix = format!("{}.", stem.to_ascii_lowercase());
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let lower = fname.to_string_lossy().to_ascii_lowercase();
            if lower.starts_with(&prefix) && lower.ends_with(".lock") {
                bail!(
                    "Output '{}' is currently locked by another GIS application ('{}').\n\
                     Hint: Remove the layer from ArcMap/ArcGIS Pro/QGIS or close the app, then retry.",
                    out.display(),
                    fname.to_string_lossy()
                );
            }
        }
    }
    Ok(())
}

/// Layer-1 Preflight: natively validates that comma-separated field name(s) exist on `.shp` or
/// `.geojson` inputs before spawning ArcPy/GDAL, listing available fields when a typo is found.
pub fn check_fields_exist_native(input: &Path, fields_csv: &str) -> Result<()> {
    if !input.is_file() {
        return Ok(());
    }
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let available: Vec<String> = if ext == "shp" {
        let dbf = input.with_extension("dbf");
        if !dbf.is_file() {
            return Ok(());
        }
        let Ok(recs) = crate::gis::shp::read_dbf_records(&dbf) else {
            return Ok(());
        };
        match recs.first() {
            Some(first) => first.keys().cloned().collect(),
            None => return Ok(()),
        }
    } else if ext == "geojson" || ext == "json" {
        let Ok(raw) = fs::read_to_string(input) else {
            return Ok(());
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Ok(());
        };
        match val
            .get("features")
            .and_then(|f| f.as_array())
            .and_then(|a| a.first())
            .and_then(|f| f.get("properties"))
            .and_then(|p| p.as_object())
        {
            Some(props) => props.keys().cloned().collect(),
            None => return Ok(()),
        }
    } else {
        return Ok(());
    };

    if available.is_empty() {
        return Ok(());
    }

    let names: Vec<&str> = available.iter().map(String::as_str).collect();
    let mut issues = Issues::default();
    for req in fields_csv
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        if !available.iter().any(|k| k.eq_ignore_ascii_case(req)) {
            let hint = suggest_closest(req, &names)
                .map(|s| format!("\nDid you mean '{s}'?"))
                .unwrap_or_default();
            issues.push(format!(
                "Field '{}' not found in '{}'.{hint}\nAvailable fields: {}",
                req,
                input.display(),
                available.join(", ")
            ));
        }
    }
    issues.finish()
}

/// Smallest similarity (1 - edit distance / longer length) for a "Did you mean" suggestion;
/// the cutoff of Python's `difflib.get_close_matches`, as in the C4 draft (owner, 2026-12-08).
const SUGGEST_MIN_SIMILARITY: f64 = 0.6;

/// Edit distance in which inserting, deleting or replacing a character, or swapping two
/// neighbouring characters, each count 1 (optimal string alignment Damerau-Levenshtein).
fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

/// The candidate most similar to `query` (case ignored), if its similarity is at least
/// [`SUGGEST_MIN_SIMILARITY`]; the first one wins a tie.
pub fn suggest_closest<'a>(query: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let mut best: Option<(&'a str, f64)> = None;
    for &c in candidates {
        let cv: Vec<char> = c.to_lowercase().chars().collect();
        let longest = q.len().max(cv.len());
        if longest == 0 {
            continue;
        }
        let sim = 1.0 - edit_distance(&q, &cv) as f64 / longest as f64;
        if sim >= SUGGEST_MIN_SIMILARITY && best.is_none_or(|(_, s)| sim > s) {
            best = Some((c, sim));
        }
    }
    best.map(|(c, _)| c)
}

/// Collects preflight problems so a command reports all of them at once instead of the first.
#[derive(Debug, Default)]
pub struct Issues {
    items: Vec<String>,
}

impl Issues {
    pub fn push(&mut self, message: String) {
        self.items.push(message);
    }

    /// Keeps the error of a check, if any.
    pub fn check(&mut self, result: Result<()>) {
        if let Err(e) = result {
            self.items.push(format!("{e:#}"));
        }
    }

    /// Ok when nothing was found; otherwise one error listing every problem.
    pub fn finish(self) -> Result<()> {
        match self.items.len() {
            0 => Ok(()),
            1 => bail!("{}", self.items[0]),
            n => {
                let list: Vec<String> = self
                    .items
                    .iter()
                    .enumerate()
                    .map(|(i, m)| format!("{}. {m}", i + 1))
                    .collect();
                bail!("{n} problems found before running:\n{}", list.join("\n"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_preflight_bundle_lock_and_field_checks() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        // 1. Missing .shx/.dbf detected immediately
        let broken_shp = root.join("broken.shp");
        fs::write(&broken_shp, b"shp").unwrap();
        let err = check_shapefile_bundle(&broken_shp).unwrap_err().to_string();
        assert!(err.contains(".shx") && err.contains(".dbf"));

        // 2. Active .lock on target output detected immediately
        let target = root.join("hasil.shp");
        fs::write(root.join("hasil.shp.DESKTOP.1234.sr.lock"), b"").unwrap();
        let lock_err = check_output_not_locked(&target).unwrap_err().to_string();
        assert!(lock_err.contains("locked"));

        // 3. Field typo on GeoJSON lists available fields
        let gj = root.join("desa.geojson");
        fs::write(
            &gj,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"NAMOBJ":"A","KELAS":"Tinggi"},"geometry":{"type":"Point","coordinates":[110,-7]}}]}"#,
        )
        .unwrap();
        assert!(check_fields_exist_native(&gj, "KELAS").is_ok());
        let fld_err = check_fields_exist_native(&gj, "KELAS_TYPO")
            .unwrap_err()
            .to_string();
        assert!(fld_err.contains("NAMOBJ") && fld_err.contains("KELAS"));
        // KELAS_TYPO is 5 edits from KELAS (similarity 0.5): no suggestion.
        assert!(!fld_err.contains("Did you mean"));

        // PRE-3: a near miss adds "Did you mean" and keeps the field list; every miss is listed.
        let err = check_fields_exist_native(&gj, "kleas,NAMOBJ,NAMOB")
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("2 problems found before running:"), "{err}");
        assert!(err.contains("Field 'kleas' not found") && err.contains("Did you mean 'KELAS'?"));
        assert!(err.contains("Did you mean 'NAMOBJ'?"));
        assert!(err.contains("Available fields:"));
    }

    #[test]
    fn suggest_closest_uses_damerau_similarity() {
        let c = ["NAMOBJ", "KELAS"];
        // One swap of neighbouring letters = 1 edit: similarity 0.8.
        assert_eq!(suggest_closest("KLEAS", &c), Some("KELAS"));
        assert_eq!(suggest_closest("kelas", &c), Some("KELAS"));
        // 2 edits on 5 letters = 0.6, the cutoff, still suggested.
        assert_eq!(suggest_closest("KELXY", &c), Some("KELAS"));
        // 3 edits on 5 letters = 0.4.
        assert_eq!(suggest_closest("KXYZS", &c), None);
        assert_eq!(suggest_closest("KELAS_TYPO", &c), None);
        assert_eq!(suggest_closest("x", &[]), None);
    }

    #[test]
    fn issues_report_all_problems_at_once() {
        assert!(Issues::default().finish().is_ok());
        let mut one = Issues::default();
        one.check(Ok(()));
        one.check(Err(anyhow::anyhow!("only one")));
        assert_eq!(one.finish().unwrap_err().to_string(), "only one");
        let mut two = Issues::default();
        two.push("a".into());
        two.check(Err(anyhow::anyhow!("b")));
        assert_eq!(
            two.finish().unwrap_err().to_string(),
            "2 problems found before running:\n1. a\n2. b"
        );
    }
}
