//! `geokit live layout --template figure` (PR-K2): journal figure rules from the catalog
//! `referensi_parameter/kartografi/figure_jurnal_internasional_sinta.toml` (verified from the
//! publishers' pages and PDFs, 2026-12-04). Numbers the catalog does not give are asked from the
//! user (owner decisions 2026-12-08): width, text size and DPI.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;

/// Line width of every figure line in pt: a GeoKit style choice, at or above every catalog
/// minimum (Elsevier 0.10, Nature 0.25, Springer 0.3 / 0.5, Taylor & Francis 0.3).
pub const FIGURE_LINE_PT: f64 = 0.5;
const MM_PER_INCH: f64 = 25.4;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Panel {
    /// Any text.
    Free,
    /// Nature: one lowercase letter, no brackets ("a").
    Lower,
    /// IOP: "(a)".
    Bracketed,
    /// Springer: "a" or "(a)".
    LowerOrBracketed,
    /// MDPI: "(a)" or "(A)".
    BracketedAnyCase,
}

pub(crate) struct Journal {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    /// single, 1.5 and double column widths in mm.
    pub(crate) cols: [Option<f64>; 3],
    /// Nature's 1.5 column is a range: --width-mm must fall in it.
    pub(crate) col15_range: Option<(f64, f64)>,
    pub(crate) max_w: Option<f64>,
    pub(crate) max_h: Option<f64>,
    font_pt: Option<f64>,
    panel_pt: Option<f64>,
    font_family: &'static str,
    /// Minimum DPI for halftone, combination and line art.
    dpi: [Option<u32>; 3],
    /// Accepted export formats (file extensions); empty = the catalog names none.
    formats: &'static [&'static str],
    refused_formats: &'static [&'static str],
    min_px: Option<u32>,
    max_mb: Option<f64>,
    panel: Panel,
    pub(crate) lat_long: bool,
}

const ALL: &[&str] = &[];

#[rustfmt::skip]
const JOURNALS: &[Journal] = &[
    Journal { id: "elsevier", name: "Elsevier", cols: [Some(90.0), Some(140.0), Some(190.0)], col15_range: None,
        max_w: Some(190.0), max_h: Some(240.0), font_pt: Some(7.0), panel_pt: None, font_family: "Arial",
        dpi: [Some(300), Some(500), Some(1000)], formats: &["eps", "pdf", "tif", "jpg"], refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Free, lat_long: false },
    Journal { id: "nature", name: "Nature Portfolio", cols: [Some(89.0), None, Some(183.0)], col15_range: Some((120.0, 136.0)),
        max_w: Some(183.0), max_h: Some(247.0), font_pt: Some(7.0), panel_pt: Some(8.0), font_family: "Arial",
        dpi: [Some(300), None, None], formats: &["eps", "pdf", "tif"], refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Lower, lat_long: false },
    Journal { id: "springer", name: "Springer Nature", cols: [Some(84.0), Some(129.0), Some(174.0)], col15_range: None,
        max_w: Some(174.0), max_h: Some(234.0), font_pt: Some(8.0), panel_pt: None, font_family: "Arial",
        dpi: [Some(300), Some(600), Some(1200)], formats: &["eps", "tif", "jpg"], refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::LowerOrBracketed, lat_long: false },
    Journal { id: "iop", name: "IOP Publishing", cols: [Some(85.0), None, Some(150.0)], col15_range: None,
        max_w: Some(150.0), max_h: None, font_pt: Some(8.0), panel_pt: None, font_family: "Times New Roman",
        dpi: [None, None, None], formats: &["eps", "pdf", "tif", "png", "jpg"], refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Bracketed, lat_long: false },
    Journal { id: "wiley", name: "Wiley", cols: [Some(80.0), None, Some(180.0)], col15_range: None,
        max_w: Some(180.0), max_h: None, font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [Some(300), None, Some(600)], formats: &["eps", "pdf", "tif", "png"], refused_formats: ALL,
        min_px: Some(1800), max_mb: Some(10.0), panel: Panel::Free, lat_long: false },
    Journal { id: "mdpi", name: "MDPI", cols: [None, None, None], col15_range: None,
        max_w: None, max_h: None, font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [Some(600), Some(600), Some(600)], formats: &["tif", "jpg", "png", "eps", "pdf"], refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::BracketedAnyCase, lat_long: false },
    Journal { id: "tf", name: "Taylor & Francis", cols: [None, None, None], col15_range: None,
        max_w: None, max_h: None, font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [Some(300), Some(600), Some(1200)], formats: &["eps", "jpg", "tif"], refused_formats: &["pdf"],
        min_px: None, max_mb: None, panel: Panel::Free, lat_long: false },
    Journal { id: "forum-geografi", name: "Forum Geografi", cols: [None, None, None], col15_range: None,
        max_w: None, max_h: None, font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [Some(300), Some(300), Some(300)], formats: ALL, refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Free, lat_long: false },
    Journal { id: "ijg", name: "Indonesian Journal of Geography", cols: [None, None, None], col15_range: None,
        max_w: None, max_h: None, font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [None, None, None], formats: ALL, refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Free, lat_long: true },
    Journal { id: "mgi", name: "Majalah Geografi Indonesia", cols: [None, None, None], col15_range: None,
        max_w: None, max_h: None, font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [None, None, None], formats: ALL, refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Free, lat_long: true },
    Journal { id: "jil", name: "Jurnal Ilmu Lingkungan", cols: [None, None, None], col15_range: None,
        max_w: Some(150.0), max_h: Some(200.0), font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [None, None, None], formats: ALL, refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Free, lat_long: false },
    Journal { id: "jgsm", name: "Jurnal Geologi dan Sumberdaya Mineral", cols: [Some(80.0), None, None], col15_range: None,
        max_w: None, max_h: None, font_pt: None, panel_pt: None, font_family: "Arial",
        dpi: [Some(300), Some(300), Some(300)], formats: &["png", "jpg"], refused_formats: ALL,
        min_px: None, max_mb: None, panel: Panel::Free, lat_long: false },
];

const COLS: [&str; 3] = ["single", "1.5", "double"];
const ARTWORKS: [&str; 3] = ["halftone", "combination", "line"];

/// Flags of `live layout` that only `--template figure` takes.
#[derive(Debug, Default)]
pub struct FigureFlags<'a> {
    pub journal: Option<&'a str>,
    pub col: Option<&'a str>,
    pub width_mm: Option<f64>,
    pub height_mm: Option<f64>,
    pub artwork: Option<&'a str>,
    pub dpi: Option<u32>,
    pub font_pt: Option<f64>,
    pub panel: Option<&'a str>,
    pub legend: bool,
    pub out: Option<&'a Path>,
}

impl FigureFlags<'_> {
    pub fn any(&self) -> bool {
        self.journal.is_some()
            || self.col.is_some()
            || self.width_mm.is_some()
            || self.height_mm.is_some()
            || self.artwork.is_some()
            || self.dpi.is_some()
            || self.font_pt.is_some()
            || self.panel.is_some()
            || self.legend
            || self.out.is_some()
    }
}

pub(crate) fn journal(id: Option<&str>) -> Result<&'static Journal> {
    let ids: Vec<&str> = JOURNALS.iter().map(|j| j.id).collect();
    let Some(id) = id else {
        bail!("--template figure needs --journal: {}.", ids.join(", "));
    };
    JOURNALS
        .iter()
        .find(|j| j.id.eq_ignore_ascii_case(id.trim()))
        .ok_or_else(|| anyhow::anyhow!("Unknown --journal '{id}': {}.", ids.join(", ")))
}

fn width_mm(j: &Journal, col: Option<&str>, width: Option<f64>) -> Result<f64> {
    match (col, width) {
        (Some(_), Some(_)) => bail!("Give --col or --width-mm, not both."),
        (Some(c), None) => {
            let i = COLS
                .iter()
                .position(|k| *k == c)
                .ok_or_else(|| anyhow::anyhow!("--col takes single, 1.5 or double; got '{c}'."))?;
            if let (1, Some((lo, hi))) = (i, j.col15_range) {
                bail!(
                    "{} gives the 1.5 column as {lo}-{hi} mm: use --width-mm in that range.",
                    j.name
                );
            }
            j.cols[i].ok_or_else(|| {
                anyhow::anyhow!(
                    "The catalog has no {c} column width for {}: use --width-mm.",
                    j.name
                )
            })
        }
        (None, Some(w)) => {
            if !w.is_finite() || w <= 0.0 {
                bail!("--width-mm must be a positive number; got {w}.");
            }
            if let Some(max) = j.max_w {
                if w > max {
                    bail!(
                        "{} figures are at most {max} mm wide; got --width-mm {w}.",
                        j.name
                    );
                }
            }
            Ok(w)
        }
        (None, None) if j.cols.iter().all(Option::is_none) => bail!(
            "The catalog has no column widths for {}: give --width-mm.",
            j.name
        ),
        (None, None) => bail!("Give --col single|1.5|double or --width-mm for {}.", j.name),
    }
}

fn check_panel(j: &Journal, panel: &str) -> Result<()> {
    let c: Vec<char> = panel.chars().collect();
    let letter = |ch: char, lower_only: bool| {
        ch.is_ascii_alphabetic() && (!lower_only || ch.is_ascii_lowercase())
    };
    let bracketed =
        |lower_only: bool| c.len() == 3 && c[0] == '(' && c[2] == ')' && letter(c[1], lower_only);
    let ok = match j.panel {
        Panel::Free => !panel.trim().is_empty(),
        Panel::Lower => c.len() == 1 && letter(c[0], true),
        Panel::Bracketed => bracketed(true),
        Panel::LowerOrBracketed => (c.len() == 1 && letter(c[0], true)) || bracketed(true),
        Panel::BracketedAnyCase => bracketed(false),
    };
    if !ok {
        let want = match j.panel {
            Panel::Free => "a label",
            Panel::Lower => "one lowercase letter without brackets, e.g. a",
            Panel::Bracketed => "a lowercase letter in brackets, e.g. (a)",
            Panel::LowerOrBracketed => "a lowercase letter, e.g. a or (a)",
            Panel::BracketedAnyCase => "a letter in brackets, e.g. (a) or (A)",
        };
        bail!("{} panel labels are {want}; got --panel '{panel}'.", j.name);
    }
    Ok(())
}

fn font_pt(j: &Journal, given: Option<f64>) -> Result<f64> {
    match (j.font_pt, given) {
        (Some(min), Some(f)) if f < min => {
            bail!(
                "{} asks for text of at least {min} pt; got --font-pt {f}.",
                j.name
            )
        }
        (_, Some(f)) if !f.is_finite() || f <= 0.0 => bail!("--font-pt must be positive; got {f}."),
        (_, Some(f)) => Ok(f),
        (Some(min), None) => Ok(min),
        (None, None) => bail!(
            "The catalog gives no text size for {}: give --font-pt.",
            j.name
        ),
    }
}

fn export_format(j: &Journal, out: &Path) -> Result<&'static str> {
    let ext = out
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let fmt = match ext.as_str() {
        "tif" | "tiff" => "tif",
        "jpg" | "jpeg" => "jpg",
        "png" => "png",
        "pdf" => "pdf",
        "eps" => "eps",
        _ => bail!(
            "--out must be .tif, .jpg, .png, .pdf or .eps; got '{}'.",
            out.display()
        ),
    };
    if j.refused_formats.contains(&fmt) {
        bail!("{} does not accept {} files.", j.name, fmt.to_uppercase());
    }
    if !j.formats.is_empty() && !j.formats.contains(&fmt) {
        bail!(
            "{} accepts {}; got {}.",
            j.name,
            j.formats.join(", ").to_uppercase(),
            fmt.to_uppercase()
        );
    }
    Ok(fmt)
}

fn dpi(j: &Journal, artwork: Option<&str>, given: Option<u32>) -> Result<u32> {
    let Some(a) = artwork else {
        bail!("--out needs --artwork halftone|combination|line (a map on a basemap or raster with text is usually combination).");
    };
    let i = ARTWORKS.iter().position(|k| *k == a).ok_or_else(|| {
        anyhow::anyhow!("--artwork takes halftone, combination or line; got '{a}'.")
    })?;
    match (j.dpi[i], given) {
        (Some(min), Some(d)) if d < min => {
            bail!(
                "{} asks for at least {min} dpi for {a} artwork; got --dpi {d}.",
                j.name
            )
        }
        (_, Some(d)) => Ok(d),
        (Some(min), None) => Ok(min),
        (None, None) => bail!("The catalog gives no {a} DPI for {}: give --dpi.", j.name),
    }
}

/// Request fields for the Pro figure generator, after every catalog rule is checked.
pub fn figure_request(f: &FigureFlags, grid_mode: &str, logo: bool) -> Result<Value> {
    let j = journal(f.journal)?;
    if logo {
        bail!(
            "--template figure takes no --logo (Forum Geografi and MGI forbid logos in figures)."
        );
    }
    if j.lat_long && !matches!(grid_mode, "dms" | "dual") {
        bail!(
            "{} asks for latitude and longitude on maps: use --grid-mode dms or dual.",
            j.name
        );
    }
    let w = width_mm(j, f.col, f.width_mm)?;
    if let Some(h) = f.height_mm {
        if !h.is_finite() || h <= 0.0 {
            bail!("--height-mm must be a positive number; got {h}.");
        }
        if let Some(max) = j.max_h {
            if h > max {
                bail!(
                    "{} figures are at most {max} mm tall; got --height-mm {h}.",
                    j.name
                );
            }
        }
    }
    let font = font_pt(j, f.font_pt)?;
    let panel_pt = j.panel_pt.unwrap_or(font).max(font);
    if let Some(p) = f.panel {
        check_panel(j, p)?;
    }
    let (out, dpi_v) = match f.out {
        Some(o) => {
            export_format(j, o)?;
            let d = dpi(j, f.artwork, f.dpi)?;
            if let Some(px) = j.min_px {
                let got = (w / MM_PER_INCH * f64::from(d)).floor();
                if got < f64::from(px) {
                    bail!("{} asks for images at least {px} px wide; {w} mm at {d} dpi gives {got} px. Raise --dpi.", j.name);
                }
            }
            (Some(o), Some(d))
        }
        None if f.artwork.is_some() || f.dpi.is_some() => {
            bail!("--artwork and --dpi are for the export: add --out <figure.tif>.")
        }
        None => (None, None),
    };
    Ok(json!({
        "journal": j.id,
        "width_mm": w,
        "height_mm": f.height_mm,
        "max_height_mm": j.max_h,
        "font_pt": font,
        "panel_pt": panel_pt,
        "font_family": j.font_family,
        "line_pt": FIGURE_LINE_PT,
        "panel": f.panel,
        "legend": f.legend,
        "grid_mode": grid_mode,
        "out": out.map(crate::engine::abs_string),
        "dpi": dpi_v,
        "max_mb": j.max_mb,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(f: FigureFlags, grid: &str) -> Result<Value> {
        figure_request(&f, grid, false)
    }

    #[test]
    fn widths_come_from_the_catalog_or_the_user() {
        let r = req(
            FigureFlags {
                journal: Some("elsevier"),
                col: Some("1.5"),
                ..Default::default()
            },
            "utm",
        )
        .unwrap();
        assert_eq!(r["width_mm"], 140.0);
        assert_eq!(r["font_pt"], 7.0);
        let e = |f: FigureFlags| req(f, "utm").unwrap_err().to_string();
        assert!(e(FigureFlags {
            journal: Some("tf"),
            col: Some("single"),
            font_pt: Some(8.0),
            ..Default::default()
        })
        .contains("no single column width for Taylor & Francis"));
        assert!(e(FigureFlags {
            journal: Some("nature"),
            col: Some("1.5"),
            ..Default::default()
        })
        .contains("120-136 mm"));
        assert!(e(FigureFlags {
            journal: Some("jil"),
            width_mm: Some(160.0),
            font_pt: Some(9.0),
            ..Default::default()
        })
        .contains("at most 150 mm wide"));
        assert!(e(FigureFlags {
            journal: Some("springer"),
            col: Some("single"),
            height_mm: Some(240.0),
            ..Default::default()
        })
        .contains("at most 234 mm tall"));
        assert!(e(FigureFlags {
            journal: Some("bogus"),
            ..Default::default()
        })
        .contains("elsevier, nature"));
    }

    #[test]
    fn text_size_dpi_and_formats() {
        let e = |f: FigureFlags| req(f, "utm").unwrap_err().to_string();
        assert!(e(FigureFlags {
            journal: Some("mdpi"),
            width_mm: Some(100.0),
            ..Default::default()
        })
        .contains("give --font-pt"));
        assert!(e(FigureFlags {
            journal: Some("springer"),
            col: Some("single"),
            font_pt: Some(7.0),
            ..Default::default()
        })
        .contains("at least 8 pt"));
        let out = Path::new("fig.tif");
        let r = req(
            FigureFlags {
                journal: Some("elsevier"),
                col: Some("single"),
                out: Some(out),
                artwork: Some("combination"),
                ..Default::default()
            },
            "utm",
        )
        .unwrap();
        assert_eq!(r["dpi"], 500);
        assert!(e(FigureFlags {
            journal: Some("elsevier"),
            col: Some("single"),
            out: Some(out),
            artwork: Some("line"),
            dpi: Some(600),
            ..Default::default()
        })
        .contains("at least 1000 dpi"));
        assert!(e(FigureFlags {
            journal: Some("elsevier"),
            col: Some("single"),
            out: Some(out),
            ..Default::default()
        })
        .contains("--artwork"));
        assert!(e(FigureFlags {
            journal: Some("nature"),
            col: Some("single"),
            out: Some(out),
            artwork: Some("line"),
            ..Default::default()
        })
        .contains("give --dpi"));
        let pdf = Path::new("fig.pdf");
        assert!(e(FigureFlags {
            journal: Some("tf"),
            width_mm: Some(120.0),
            font_pt: Some(8.0),
            out: Some(pdf),
            artwork: Some("halftone"),
            ..Default::default()
        })
        .contains("does not accept PDF"));
        assert!(e(FigureFlags {
            journal: Some("jgsm"),
            col: Some("single"),
            font_pt: Some(8.0),
            out: Some(out),
            artwork: Some("halftone"),
            ..Default::default()
        })
        .contains("PNG, JPG"));
        // Wiley: 80 mm at 300 dpi = 944 px < 1800.
        assert!(e(FigureFlags {
            journal: Some("wiley"),
            col: Some("single"),
            font_pt: Some(8.0),
            out: Some(out),
            artwork: Some("halftone"),
            ..Default::default()
        })
        .contains("1800 px"));
        assert!(e(FigureFlags {
            journal: Some("elsevier"),
            col: Some("single"),
            dpi: Some(600),
            ..Default::default()
        })
        .contains("add --out"));
    }

    #[test]
    fn panels_logo_and_lat_long() {
        let e = |f: FigureFlags, g: &str| req(f, g).unwrap_err().to_string();
        let nat = |p| FigureFlags {
            journal: Some("nature"),
            col: Some("single"),
            panel: Some(p),
            ..Default::default()
        };
        assert_eq!(req(nat("a"), "utm").unwrap()["panel_pt"], 8.0);
        assert!(e(nat("(a)"), "utm").contains("without brackets"));
        let iop = |p| FigureFlags {
            journal: Some("iop"),
            col: Some("single"),
            panel: Some(p),
            ..Default::default()
        };
        assert!(req(iop("(b)"), "utm").is_ok());
        assert!(e(iop("b"), "utm").contains("(a)"));
        assert!(e(
            FigureFlags {
                journal: Some("ijg"),
                width_mm: Some(120.0),
                font_pt: Some(8.0),
                ..Default::default()
            },
            "utm"
        )
        .contains("latitude and longitude"));
        assert!(req(
            FigureFlags {
                journal: Some("ijg"),
                width_mm: Some(120.0),
                font_pt: Some(8.0),
                ..Default::default()
            },
            "dms"
        )
        .is_ok());
        let f = FigureFlags {
            journal: Some("elsevier"),
            col: Some("single"),
            ..Default::default()
        };
        assert!(figure_request(&f, "utm", true)
            .unwrap_err()
            .to_string()
            .contains("no --logo"));
    }
}
