//! Rules of `geokit qa --profile figure` (PR-K3): journal figures. The numbers are from
//! `figure_jurnal_internasional_sinta.toml`; page widths and heights from the K2 journal table.

use super::live_figure::Journal;
use super::qa_rules::{
    check, contrast, unique, white, Check, Facts, Status, Text, DIM_COLOR, DIM_ELEMENTS, DIM_PRINT,
    DIM_SCALE,
};

const SIZE_TOL_PT: f64 = 0.05;
const WIDTH_TOL_MM: f64 = 0.5;

/// Text and line limits per journal, from the catalog. None = the catalog gives no number.
struct FigureLimits {
    text: Option<(f64, f64, &'static str)>,
    /// Text below this size is a WARN (Elsevier: 6 pt only for sub- and superscript).
    text_warn_below: Option<f64>,
    /// Required panel label size (Nature 8 pt).
    panel_pt: Option<f64>,
    line: Option<(f64, f64, &'static str)>,
    /// Lines below this width are a WARN (Springer's two guides differ: 0.3 and 0.5 pt).
    line_warn_below: Option<f64>,
    rgb: Option<&'static str>,
    contrast: Option<(f64, &'static str)>,
}

fn figure_limits(id: &str) -> FigureLimits {
    let none = FigureLimits {
        text: None,
        text_warn_below: None,
        panel_pt: None,
        line: None,
        line_warn_below: None,
        rgb: None,
        contrast: None,
    };
    match id {
        "elsevier" => FigureLimits {
            text: Some((6.0, f64::INFINITY, "Elsevier artwork instructions: 7 pt text, 6 pt sub/superscript")),
            text_warn_below: Some(7.0),
            line: Some((0.10, 1.5, "Elsevier artwork instructions: lines 0.10-1.5 pt")),
            rgb: Some("Elsevier artwork instructions: RGB preferred"),
            ..none
        },
        "nature" => FigureLimits {
            text: Some((5.0, 7.0, "Nature final submission: text 5-7 pt")),
            panel_pt: Some(8.0),
            line: Some((0.25, 1.0, "Nature final submission: lines 0.25-1 pt")),
            rgb: Some("Nature final submission: RGB at submission"),
            ..none
        },
        "springer" => FigureLimits {
            text: Some((8.0, 12.0, "Springer figure guidelines: text 8-12 pt (2-3 mm)")),
            line: Some((0.3, f64::INFINITY, "Springer IfA p. 6: lines at least 0.1 mm (0.3 pt); 41356 Figure.pdf: 0.18 mm (0.5 pt)")),
            line_warn_below: Some(0.5),
            rgb: Some("Springer IfA: RGB, 8 bits per channel"),
            contrast: Some((4.5, "Springer IfA p. 9: contrast at least 4.5:1")),
            ..none
        },
        "iop" => FigureLimits {
            text: Some((8.0, 12.0, "IOP figures guide: text 8-12 pt")),
            ..none
        },
        "tf" => FigureLimits {
            line: Some((0.3, f64::INFINITY, "Taylor & Francis electronic artwork 2017: lines at least 0.3 pt")),
            ..none
        },
        _ => none,
    }
}

const FIG_SOURCE: &str = "GeoKit journal catalog (figure_jurnal_internasional_sinta.toml)";

pub fn figure(f: &Facts, j: &Journal) -> Vec<Check> {
    let lim = figure_limits(j.id);
    let mut out = fig_page(f, j);
    out.extend(fig_texts(f, j, &lim));
    out.extend(fig_lines(f, j, &lim));
    out.extend(fig_color(f, j, &lim));
    out.extend(fig_elements(f, j));
    out
}

fn fig_page(f: &Facts, j: &Journal) -> Vec<Check> {
    let [w, h] = f.page_mm;
    let mut out = Vec::new();
    let col = ["single", "1.5", "double"]
        .iter()
        .zip(j.cols)
        .find(|(_, c)| c.is_some_and(|c| (c - w).abs() <= WIDTH_TOL_MM))
        .map(|(n, _)| *n)
        .or_else(|| {
            j.col15_range
                .filter(|(lo, hi)| w >= lo - WIDTH_TOL_MM && w <= hi + WIDTH_TOL_MM)
                .map(|_| "1.5")
        });
    out.push(match (j.max_w, col) {
        (Some(max), _) if w > max + WIDTH_TOL_MM => check(
            DIM_SCALE,
            Status::Fail,
            format!("Width {w:.1} mm is above {}'s {max} mm.", j.name),
            FIG_SOURCE,
        ),
        (_, Some(c)) => check(
            DIM_SCALE,
            Status::Pass,
            format!("Width {w:.1} mm: {} {c} column.", j.name),
            FIG_SOURCE,
        ),
        _ if j.cols.iter().any(Option::is_some) => check(
            DIM_SCALE,
            Status::Warn,
            format!("Width {w:.1} mm is not one of {}'s column widths.", j.name),
            FIG_SOURCE,
        ),
        _ => check(
            DIM_SCALE,
            Status::Info,
            format!(
                "Width {w:.1} mm; the catalog gives no column width for {}.",
                j.name
            ),
            FIG_SOURCE,
        ),
    });
    out.push(match j.max_h {
        Some(max) if h > max + WIDTH_TOL_MM => check(
            DIM_SCALE,
            Status::Fail,
            format!("Height {h:.1} mm is above {}'s {max} mm.", j.name),
            FIG_SOURCE,
        ),
        Some(max) => check(
            DIM_SCALE,
            Status::Pass,
            format!("Height {h:.1} mm (at most {max} mm)."),
            FIG_SOURCE,
        ),
        None => check(
            DIM_SCALE,
            Status::Info,
            format!(
                "Height {h:.1} mm; the catalog gives no maximum for {}.",
                j.name
            ),
            FIG_SOURCE,
        ),
    });
    out
}

fn is_panel_label(t: &Text) -> bool {
    if t.element.as_deref() == Some("label_panel") {
        return true;
    }
    let s = t.text.as_deref().unwrap_or("").trim();
    let core = s.trim_start_matches('(').trim_end_matches(')');
    t.role == "element" && core.chars().count() == 1 && core.chars().all(char::is_alphabetic)
}

fn fig_texts(f: &Facts, j: &Journal, lim: &FigureLimits) -> Vec<Check> {
    let Some((lo, hi, source)) = lim.text else {
        return vec![check(
            DIM_PRINT,
            Status::Info,
            format!("The catalog gives no text size for {}.", j.name),
            FIG_SOURCE,
        )];
    };
    let (mut fail, mut warn, mut panel) = (Vec::new(), Vec::new(), Vec::new());
    for t in &f.texts {
        if is_panel_label(t) {
            if let Some(p) = lim.panel_pt {
                if (t.size_pt - p).abs() > SIZE_TOL_PT {
                    panel.push(format!("{:.1} pt", t.size_pt));
                }
                continue;
            }
        }
        if t.size_pt < lo - SIZE_TOL_PT || t.size_pt > hi + SIZE_TOL_PT {
            fail.push(format!("{} {:.1} pt", t.place, t.size_pt));
        } else if lim
            .text_warn_below
            .is_some_and(|w| t.size_pt < w - SIZE_TOL_PT)
        {
            warn.push(format!("{} {:.1} pt", t.place, t.size_pt));
        }
    }
    let range = if hi.is_finite() {
        format!("{lo}-{hi} pt")
    } else {
        format!("at least {lo} pt")
    };
    let mut out = Vec::new();
    if !panel.is_empty() {
        out.push(check(
            DIM_PRINT,
            Status::Fail,
            format!(
                "Panel label {}; {} asks for {} pt bold.",
                panel.join(", "),
                j.name,
                lim.panel_pt.unwrap_or_default()
            ),
            source,
        ));
    }
    if !fail.is_empty() {
        out.push(check(
            DIM_PRINT,
            Status::Fail,
            format!(
                "Text outside {range}: {}.",
                unique(&fail.iter().map(String::as_str).collect::<Vec<_>>()).join(", ")
            ),
            source,
        ));
    }
    if !warn.is_empty() {
        out.push(check(
            DIM_PRINT,
            Status::Warn,
            format!(
                "Text under {} pt, the size for normal text: {}.",
                lim.text_warn_below.unwrap_or(lo),
                unique(&warn.iter().map(String::as_str).collect::<Vec<_>>()).join(", ")
            ),
            source,
        ));
    }
    if out.is_empty() {
        out.push(check(
            DIM_PRINT,
            Status::Pass,
            format!("{} texts within {range}.", f.texts.len()),
            source,
        ));
    }
    out
}

fn fig_lines(f: &Facts, j: &Journal, lim: &FigureLimits) -> Vec<Check> {
    let Some((lo, hi, source)) = lim.line else {
        return vec![check(
            DIM_PRINT,
            Status::Info,
            format!("The catalog gives no line width for {}.", j.name),
            FIG_SOURCE,
        )];
    };
    let drawn = f.strokes.iter().filter(|s| s.width_pt > 0.0);
    let (mut fail, mut warn) = (Vec::new(), Vec::new());
    for s in drawn {
        let label = format!("{} {:.2} pt", s.place, s.width_pt);
        if s.width_pt < lo - 1e-9 || s.width_pt > hi + 1e-9 {
            fail.push(label);
        } else if lim.line_warn_below.is_some_and(|w| s.width_pt < w - 1e-9) {
            warn.push(label);
        }
    }
    let uniq = |v: &[String]| unique(&v.iter().map(String::as_str).collect::<Vec<_>>()).join(", ");
    let range = if hi.is_finite() {
        format!("{lo}-{hi} pt")
    } else {
        format!("at least {lo} pt")
    };
    let mut out = Vec::new();
    if !fail.is_empty() {
        out.push(check(
            DIM_PRINT,
            Status::Fail,
            format!("Lines outside {range}: {}.", uniq(&fail)),
            source,
        ));
    }
    if !warn.is_empty() {
        out.push(check(
            DIM_PRINT,
            Status::Warn,
            format!(
                "Lines under {} pt, which one Springer guide asks for: {}.",
                lim.line_warn_below.unwrap_or(lo),
                uniq(&warn)
            ),
            source,
        ));
    }
    if out.is_empty() {
        out.push(check(
            DIM_PRINT,
            Status::Pass,
            format!("Lines within {range}."),
            source,
        ));
    }
    out
}

fn fig_color(f: &Facts, j: &Journal, lim: &FigureLimits) -> Vec<Check> {
    let mut out = Vec::new();
    if let Some(source) = lim.rgb {
        let cmyk = f.colors.get("CMYK").copied().unwrap_or(0) > 0
            || [&f.color_model.layout, &f.color_model.map]
                .iter()
                .any(|m| m.as_deref() == Some("CMYK"));
        out.push(if cmyk {
            check(
                DIM_COLOR,
                Status::Warn,
                format!("CMYK colours or colour model; {} asks for RGB.", j.name),
                source,
            )
        } else {
            check(DIM_COLOR, Status::Pass, "RGB colours.".into(), source)
        });
    }
    if let Some((min, source)) = lim.contrast {
        out.extend(fig_contrast(f, min, source));
    }
    out
}

fn fig_contrast(f: &Facts, min: f64, source: &'static str) -> Vec<Check> {
    let frame = f.main().and_then(|m| m.bbox_mm);
    let inside = |p: [f64; 2]| {
        frame.is_some_and(|b| p[0] >= b[0] && p[0] <= b[2] && p[1] >= b[1] && p[1] <= b[3])
    };
    let (mut low, mut unknown) = (Vec::new(), 0);
    for t in &f.texts {
        let Some(fg) = t.color.as_ref().filter(|c| c.alpha > 0.0) else {
            continue;
        };
        // Text without its own background lies on the page (white in ArcGIS Pro) unless it sits on the map.
        let bg = match (&t.background, t.anchor_mm) {
            (Some(b), _) => Some(b.clone()),
            (None, Some(p)) if !inside(p) && t.role != "label" => Some(white()),
            _ => None,
        };
        match bg.and_then(|b| contrast(fg, &b)) {
            Some(r) if r < min => low.push(format!("{} {r:.2}:1", t.place)),
            Some(_) => {}
            None => unknown += 1,
        }
    }
    let mut out = Vec::new();
    if !low.is_empty() {
        out.push(check(
            DIM_COLOR,
            Status::Fail,
            format!("Text contrast under {min}:1: {}.", low.join(", ")),
            source,
        ));
    } else {
        out.push(check(
            DIM_COLOR,
            Status::Pass,
            format!("Text contrast at least {min}:1 where the background is known."),
            source,
        ));
    }
    if unknown > 0 {
        out.push(check(DIM_COLOR, Status::Info, format!("{unknown} texts sit on the map or use a non-RGB colour; their contrast is not measured."), source));
    }
    out
}

const FG_SOURCE: &str = "Forum Geografi author guidelines (map requirements)";
const IJG_SOURCE: &str = "IJG guideline: 'Indicate latitude and longitude on maps'";
const MGI_SOURCE: &str = "MGI submissions: no logo, latitude/longitude and orientation on maps";

fn fig_elements(f: &Facts, j: &Journal) -> Vec<Check> {
    let mut out = Vec::new();
    let need = |ok: bool, what: &str, source: &'static str| {
        if ok {
            check(
                DIM_ELEMENTS,
                Status::Pass,
                format!("{what} present."),
                source,
            )
        } else {
            check(
                DIM_ELEMENTS,
                Status::Fail,
                format!("{what} missing; {} asks for it.", j.name),
                source,
            )
        }
    };
    let north = f.has_kind("NorthArrow");
    let picture = f.has_kind("Picture");
    match j.id {
        "forum-geografi" => {
            let rf = f.texts.iter().filter_map(|t| t.text.as_deref()).any(|t| {
                let s: String = t.chars().filter(|c| !c.is_whitespace()).collect();
                s.contains("1:") && s.chars().filter(char::is_ascii_digit).count() > 1
            });
            out.push(need(
                f.has_kind("ScaleBar") || f.has_kind("ScaleLine") || rf,
                "Scale (scale bar or 1:n)",
                FG_SOURCE,
            ));
            out.push(need(north, "North arrow", FG_SOURCE));
            out.push(need(f.has_kind("Legend"), "Legend", FG_SOURCE));
            out.push(check(
                DIM_ELEMENTS,
                Status::Info,
                "CRS and data source are not checked; they may be in the caption.".into(),
                FG_SOURCE,
            ));
        }
        "ijg" => {
            out.push(need(
                f.graticule(),
                "Latitude/longitude graticule",
                IJG_SOURCE,
            ));
            if !north {
                out.push(check(
                    DIM_ELEMENTS,
                    Status::Info,
                    "No north arrow; IJG asks for one where the orientation is not obvious.".into(),
                    IJG_SOURCE,
                ));
            }
        }
        "mgi" => {
            out.push(need(
                f.graticule(),
                "Latitude/longitude graticule",
                MGI_SOURCE,
            ));
            out.push(need(north, "North arrow", MGI_SOURCE));
        }
        _ => {}
    }
    if picture && matches!(j.id, "forum-geografi" | "mgi") {
        let source = if j.id == "mgi" { MGI_SOURCE } else { FG_SOURCE };
        out.push(check(
            DIM_ELEMENTS,
            Status::Warn,
            format!(
                "The layout has a picture; {} forbids institutional logos in figures.",
                j.name
            ),
            source,
        ));
    }
    out
}
