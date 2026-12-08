//! Cartography checks of `geokit live style` and `geokit live layout` (PR-K1): hex colors,
//! ColorBrewer presets, the PerKaBIG logo width and the PerKaBIG adaptation note.

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::path::Path;

use super::colorbrewer::SCHEMES;
use crate::engine::preflight::{suggest_closest, Issues};

const COLORBREWER_PREFIX: &str = "colorbrewer-";
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const MM_PER_CM: f64 = 10.0;

/// True for `#RRGGBB` or `#RGB` (the `#` may be left out).
fn is_hex_color(s: &str) -> bool {
    let h = s.trim().trim_start_matches('#');
    matches!(h.len(), 3 | 6) && h.chars().all(|c| c.is_ascii_hexdigit())
}

/// `--colors`, `--color` and `--outline-color` of `live style`: every color must be valid hex
/// (the Pro bridge used to turn a bad one into blue without a word).
pub fn check_style_colors(
    colors: Option<&str>,
    color: Option<&str>,
    outline_color: Option<&str>,
) -> Result<()> {
    let mut issues = Issues::default();
    let lists = [
        ("--colors", colors),
        ("--color", color),
        ("--outline-color", outline_color),
    ];
    for (flag, value) in lists {
        let Some(v) = value else { continue };
        let bad: Vec<&str> = v
            .split(',')
            .map(str::trim)
            .filter(|c| !is_hex_color(c))
            .collect();
        if !bad.is_empty() {
            issues.push(format!(
                "{flag}: invalid hex color(s) {} (expected #RRGGBB or #RGB).",
                bad.iter()
                    .map(|c| format!("'{c}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    issues.finish()
}

/// `--preset colorbrewer-<scheme>`: the scheme's palettes by class count (`{"3": [...], ...}`),
/// sent in place of `--colors` so the bridge takes the palette made for the layer's class count.
/// None for any other preset.
pub fn colorbrewer_colors(
    preset: &str,
    mode: &str,
    colors: Option<&str>,
    classes_count: usize,
) -> Result<Option<Value>> {
    let lower = preset.trim().to_ascii_lowercase();
    let Some(want) = lower.strip_prefix(COLORBREWER_PREFIX) else {
        return Ok(None);
    };
    let Some((name, _, palettes)) = SCHEMES
        .iter()
        .find(|(n, _, _)| n.eq_ignore_ascii_case(want))
    else {
        let names: Vec<&str> = SCHEMES.iter().map(|(n, _, _)| *n).collect();
        let hint = suggest_closest(want, &names)
            .map(|s| format!(" Did you mean 'colorbrewer-{}'?", s.to_ascii_lowercase()))
            .unwrap_or_default();
        bail!(
            "Unknown ColorBrewer scheme '{want}'.{hint} Schemes: {}.",
            names.join(", ")
        );
    };
    if colors.is_some() {
        bail!("--preset {preset} and --colors both set the colors; give one of them.");
    }
    if matches!(mode, "stretch" | "raster") {
        bail!("ColorBrewer schemes are made for classed maps; use --mode graduated or unique, not {mode}.");
    }
    let min = palettes[0].len();
    let max = palettes[palettes.len() - 1].len();
    if mode == "graduated" && !(min..=max).contains(&classes_count) {
        bail!("ColorBrewer {name} has palettes for {min} to {max} classes; --classes-count is {classes_count}.");
    }
    let mut by_count = Map::new();
    for p in palettes.iter() {
        by_count.insert(p.len().to_string(), json!(p));
    }
    Ok(Some(Value::Object(by_count)))
}

/// Logo width of PerKaBIG 3/2016 Tabel D-1 no. 11, in cm, for the papers it covers.
fn regulation_logo_width_cm(paper: &str) -> Option<f64> {
    match paper {
        "a1" => Some(1.5),
        "a0" => Some(3.0),
        _ => None,
    }
}

/// Width (cm) of the `--logo` of a PerKaBIG layout: 1.5 cm on A1 and 3 cm on A0 (Tabel D-1
/// no. 11); A2, A3 and A4 are outside the regulation, so the user gives `--logo-width-mm`
/// (owner decision 2026-12-08). The logo must be a PNG file.
pub fn perkabig_logo_width_cm(
    logo: Option<&Path>,
    logo_width_mm: Option<f64>,
    paper: &str,
) -> Result<Option<f64>> {
    let Some(path) = logo else {
        if logo_width_mm.is_some() {
            bail!("--logo-width-mm needs --logo.");
        }
        return Ok(None);
    };
    check_png(path)?;
    match (regulation_logo_width_cm(paper), logo_width_mm) {
        (Some(_), Some(_)) => bail!(
            "PerKaBIG 3/2016 (Tabel D-1 no. 11) sets the logo 1.5 cm wide on A1 and 3 cm on A0; --logo-width-mm is for A2, A3 and A4 only."
        ),
        (Some(cm), None) => Ok(Some(cm)),
        (None, Some(mm)) if mm.is_finite() && mm > 0.0 => Ok(Some(mm / MM_PER_CM)),
        (None, Some(mm)) => bail!("--logo-width-mm must be a positive number; got {mm}."),
        (None, None) => bail!(
            "PerKaBIG 3/2016 sets the logo width for A1 (1.5 cm) and A0 (3 cm) only; give --logo-width-mm for {}.",
            paper.to_uppercase()
        ),
    }
}

fn check_png(path: &Path) -> Result<()> {
    let mut head = [0u8; 8];
    let mut f = std::fs::File::open(path)
        .with_context(|| format!("--logo not found: {}", path.display()))?;
    std::io::Read::read_exact(&mut f, &mut head)
        .with_context(|| format!("--logo is not a PNG file: {}", path.display()))?;
    if head != PNG_SIGNATURE {
        bail!("--logo must be a PNG file: {}", path.display());
    }
    Ok(())
}

/// Non-blocking note for a PerKaBIG layout on paper or in an orientation the regulation does not
/// set (Lampiran I §4.3: A0 and A1 landscape).
pub fn perkabig_adaptation_note(paper: &str, orientation: &str) -> Option<String> {
    if matches!(paper, "a0" | "a1") && orientation == "landscape" {
        return None;
    }
    Some(format!(
        "{} {orientation} is a GeoKit adaptation: PerKaBIG 3/2016 (Lampiran I §4.3) sets A0 and A1 landscape.",
        paper.to_uppercase()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn hex_colors_are_checked_together() {
        assert!(check_style_colors(Some("#2E7D32, 81c784,#FFF"), Some("#0288D1"), None).is_ok());
        let err = check_style_colors(Some("#2E7D32,#GG0000,#12345"), None, Some("blue"))
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("2 problems"), "{err}");
        assert!(
            err.contains("'#GG0000', '#12345'")
                && err.contains("--outline-color: invalid hex color(s) 'blue'")
        );
    }

    #[test]
    fn colorbrewer_gives_every_class_count() {
        let v = colorbrewer_colors("colorbrewer-YlOrRd", "graduated", None, 5)
            .unwrap()
            .unwrap();
        let five = v["5"].as_array().unwrap();
        // ColorBrewer YlOrRd 5: rgb(255,255,178) ... rgb(189,0,38).
        assert_eq!(five.len(), 5);
        assert_eq!(five[0], "#FFFFB2");
        assert_eq!(five[4], "#BD0026");
        // YlOrRd runs from 3 to 8 classes in the colorbrewer2.org export; Blues to 9.
        assert!(v.get("3").is_some() && v.get("8").is_some() && v.get("9").is_none());
        let blues = colorbrewer_colors("colorbrewer-blues", "unique", None, 5)
            .unwrap()
            .unwrap();
        assert!(blues.get("9").is_some() && blues.get("10").is_none());
        assert!(colorbrewer_colors("hazard", "graduated", None, 5)
            .unwrap()
            .is_none());
    }

    #[test]
    fn colorbrewer_refusals() {
        let e = |p: &str, m: &str, c: Option<&str>, n: usize| {
            colorbrewer_colors(p, m, c, n).unwrap_err().to_string()
        };
        assert!(e("colorbrewer-ylord", "unique", None, 5)
            .contains("Did you mean 'colorbrewer-ylorrd'?"));
        assert!(
            e("colorbrewer-blues", "unique", Some("#000,#fff"), 5).contains("both set the colors")
        );
        assert!(e("colorbrewer-blues", "stretch", None, 5).contains("classed maps"));
        assert!(e("colorbrewer-blues", "graduated", None, 12).contains("3 to 9 classes"));
        // Qualitative Paired goes to 12 classes.
        assert!(colorbrewer_colors("colorbrewer-paired", "graduated", None, 12).is_ok());
    }

    #[test]
    fn perkabig_logo_widths() {
        let dir = tempdir().unwrap();
        let png = dir.path().join("logo.png");
        fs::write(&png, b"\x89PNG\r\n\x1a\n rest").unwrap();
        let jpg = dir.path().join("logo.jpg");
        fs::write(&jpg, b"\xFF\xD8\xFF\xE0 jpeg").unwrap();
        let w = |p: &Path, mm: Option<f64>, paper: &str| perkabig_logo_width_cm(Some(p), mm, paper);
        assert_eq!(w(&png, None, "a1").unwrap(), Some(1.5));
        assert_eq!(w(&png, None, "a0").unwrap(), Some(3.0));
        assert_eq!(w(&png, Some(12.0), "a3").unwrap(), Some(1.2));
        assert!(w(&png, None, "a4")
            .unwrap_err()
            .to_string()
            .contains("give --logo-width-mm for A4"));
        assert!(w(&png, Some(20.0), "a1")
            .unwrap_err()
            .to_string()
            .contains("A2, A3 and A4 only"));
        assert!(w(&png, Some(-1.0), "a3").is_err());
        assert!(w(&jpg, None, "a1").unwrap_err().to_string().contains("PNG"));
        assert!(perkabig_logo_width_cm(None, Some(10.0), "a3").is_err());
        assert_eq!(perkabig_logo_width_cm(None, None, "a3").unwrap(), None);
    }

    #[test]
    fn adaptation_note_outside_a0_a1_landscape() {
        assert!(perkabig_adaptation_note("a1", "landscape").is_none());
        assert!(perkabig_adaptation_note("a0", "landscape").is_none());
        assert!(perkabig_adaptation_note("a3", "landscape")
            .unwrap()
            .starts_with("A3 landscape"));
        assert!(perkabig_adaptation_note("a1", "portrait")
            .unwrap()
            .contains("A0 and A1 landscape"));
    }
}
