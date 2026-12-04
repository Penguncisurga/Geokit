//! Erosion index IE = actual erosion / tolerated erosion T (Permenhut P.61/2014 Lampiran,
//! p. 15: Tabel 4 for T by soil thickness, Tabel 5 for the IE classes and scores).
//! T comes from the user (owner decision 2026-12-04: Tabel 4 gives ranges, not one value);
//! Tabel 4 only flags T outside the range of the cell's soil thickness.

use serde_json::{json, Value};
use std::collections::BTreeMap;

use super::usle_report::round;

/// Upper bounds (inclusive) of IE classes 1..4 (Tabel 5: IE <= 0.5, 0.5 < IE <= 1.0, ...).
pub const IE_BREAKS: [f64; 4] = [0.5, 1.0, 1.5, 2.0];
pub const IE_NAMES: [&str; 5] = [
    "Sangat rendah",
    "Rendah",
    "Sedang",
    "Tinggi",
    "Sangat tinggi",
];
/// Tabel 5 scores (sub-criterion weight 10).
pub const IE_SCORES: [f64; 5] = [0.5, 0.75, 1.0, 1.25, 1.5];
pub const IE_WEIGHT: u8 = 10;

/// Tabel 4 rows: soil thickness bin (cm) and the range of T (t/ha/yr), lower bound exclusive,
/// upper inclusive. Bins: < 20, 20 - < 50, 50 - < 100, 100 - 150, > 150.
pub struct TRow {
    pub depth_lo: Option<f64>,
    pub depth_lo_incl: bool,
    pub depth_hi: Option<f64>,
    pub depth_hi_incl: bool,
    pub t_lo: f64,
    pub t_hi: Option<f64>,
}

pub const T_TABLE: [TRow; 5] = [
    TRow {
        depth_lo: None,
        depth_lo_incl: false,
        depth_hi: Some(20.0),
        depth_hi_incl: false,
        t_lo: 0.1,
        t_hi: Some(1.0),
    },
    TRow {
        depth_lo: Some(20.0),
        depth_lo_incl: true,
        depth_hi: Some(50.0),
        depth_hi_incl: false,
        t_lo: 1.0,
        t_hi: Some(3.0),
    },
    TRow {
        depth_lo: Some(50.0),
        depth_lo_incl: true,
        depth_hi: Some(100.0),
        depth_hi_incl: false,
        t_lo: 3.0,
        t_hi: Some(7.0),
    },
    TRow {
        depth_lo: Some(100.0),
        depth_lo_incl: true,
        depth_hi: Some(150.0),
        depth_hi_incl: true,
        t_lo: 7.0,
        t_hi: Some(9.0),
    },
    TRow {
        depth_lo: Some(150.0),
        depth_lo_incl: false,
        depth_hi: None,
        depth_hi_incl: false,
        t_lo: 9.0,
        t_hi: None,
    },
];

/// IE class 1..5 (Tabel 5, upper bounds inclusive).
pub fn ie_class(ie: f64) -> usize {
    1 + IE_BREAKS.iter().filter(|b| ie > **b).count()
}

/// Legend text per class value for the KELAS field.
pub fn labels() -> Vec<(u8, String)> {
    let ranges = [
        "IE <= 0.5".to_string(),
        "0.5 < IE <= 1.0".into(),
        "1.0 < IE <= 1.5".into(),
        "1.5 < IE <= 2.0".into(),
        "IE > 2.0".into(),
    ];
    IE_NAMES
        .iter()
        .zip(ranges)
        .enumerate()
        .map(|(i, (n, r))| (i as u8 + 1, format!("{n} ({r})")))
        .collect()
}

/// What the runner needs: class bounds and Tabel 4 for the soil-thickness check.
pub fn runner_spec() -> Value {
    json!({
        "breaks": IE_BREAKS,
        "t_table": T_TABLE.iter().map(|r| json!({
            "depth_lo": r.depth_lo, "depth_lo_incl": r.depth_lo_incl,
            "depth_hi": r.depth_hi, "depth_hi_incl": r.depth_hi_incl,
            "t_lo": r.t_lo, "t_hi": r.t_hi,
        })).collect::<Vec<_>>(),
    })
}

/// Report section: area per IE class and IE per catchment as sum(A) / sum(T) over its cells
/// (owner decision 2026-12-04), with the Tabel 5 class and score.
pub fn section(
    class_ha: &[f64; 5],
    area: f64,
    groups: &BTreeMap<String, (f64, f64)>,
    t: Value,
) -> Value {
    let classes: Vec<Value> = IE_NAMES
        .iter()
        .zip(class_ha)
        .map(|(n, ha)| {
            let pct = if area > 0.0 { ha / area * 100.0 } else { 0.0 };
            json!({ "class": n, "area_ha": round(*ha, 4), "area_pct": round(pct, 2) })
        })
        .collect();
    let catchments: Vec<Value> = groups
        .iter()
        .map(|(name, (a_t, t_t))| {
            let ie = if *t_t > 0.0 { a_t / t_t } else { f64::NAN };
            let c = ie_class(ie) - 1;
            json!({
                "catchment": name,
                "erosion_t_yr": round(*a_t, 3),
                "tolerated_t_yr": round(*t_t, 3),
                "ie": round(ie, 4),
                "class": IE_NAMES[c],
                "score": IE_SCORES[c],
            })
        })
        .collect();
    json!({
        "source": "Permenhut P.61/2014 Lampiran p. 15, Tabel 4 and 5",
        "t": t,
        "weight": IE_WEIGHT,
        "classes": classes,
        "catchments": catchments,
    })
}

pub fn notes(mismatch_ha: Option<f64>) -> Vec<String> {
    let mut n = vec![
        "Erosion index IE = A / T per cell and sum(A) / sum(T) per catchment over its cells with A (owner decision 2026-12-04); classes and scores per P.61/2014 Tabel 5 (IE <= 0.5 Sangat rendah ... IE > 2.0 Sangat tinggi, upper bounds inclusive). T is given by the user: P.61/2014 Tabel 4 (PP 150/2000) gives T as a range per soil thickness, not one value.".to_string(),
    ];
    match mismatch_ha {
        Some(ha) if ha > 0.0 => n.push(format!(
            "{ha:.2} ha have T outside the Tabel 4 range for their soil thickness (< 20 cm: 0.1 < T <= 1; 20 - < 50: 1 < T <= 3; 50 - < 100: 3 < T <= 7; 100 - 150: 7 < T <= 9; > 150: T > 9 t/ha/yr): check T."
        )),
        Some(_) => n.push("T lies within the Tabel 4 range for the soil thickness on every cell.".into()),
        None => n.push("T not checked against Tabel 4: pass --soil-depth (cm) to check it.".into()),
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_follow_tabel_5_with_inclusive_upper_bounds() {
        assert_eq!(ie_class(0.0), 1);
        assert_eq!(ie_class(0.5), 1);
        assert_eq!(ie_class(0.5001), 2);
        assert_eq!(ie_class(1.0), 2);
        assert_eq!(ie_class(1.5), 3);
        assert_eq!(ie_class(2.0), 4);
        assert_eq!(ie_class(2.0001), 5);
        assert_eq!(labels()[0], (1, "Sangat rendah (IE <= 0.5)".to_string()));
        assert_eq!(labels()[4], (5, "Sangat tinggi (IE > 2.0)".to_string()));
    }

    #[test]
    fn catchment_ie_is_total_a_over_total_t() {
        let mut g = BTreeMap::new();
        // 120 t/yr actual, 100 t/yr tolerated -> IE 1.2, Sedang, score 1.0.
        g.insert("Hulu".to_string(), (120.0, 100.0));
        g.insert("Hilir".to_string(), (30.0, 100.0));
        let s = section(&[2.0, 1.0, 1.0, 0.0, 0.0], 4.0, &g, json!(5.0));
        let rows = s["catchments"].as_array().unwrap();
        let hulu = rows.iter().find(|r| r["catchment"] == "Hulu").unwrap();
        assert_eq!(hulu["ie"], 1.2);
        assert_eq!(hulu["class"], "Sedang");
        assert_eq!(hulu["score"], 1.0);
        let hilir = rows.iter().find(|r| r["catchment"] == "Hilir").unwrap();
        assert_eq!(hilir["class"], "Sangat rendah");
        assert_eq!(s["classes"][0]["area_pct"], 50.0);
    }

    #[test]
    fn tabel_4_rows_cover_every_thickness_once() {
        let inside = |r: &TRow, d: f64| {
            let lo = r
                .depth_lo
                .is_none_or(|l| if r.depth_lo_incl { d >= l } else { d > l });
            let hi = r
                .depth_hi
                .is_none_or(|h| if r.depth_hi_incl { d <= h } else { d < h });
            lo && hi
        };
        for d in [
            0.0, 19.9, 20.0, 49.9, 50.0, 99.9, 100.0, 150.0, 150.1, 500.0,
        ] {
            assert_eq!(
                T_TABLE.iter().filter(|r| inside(r, d)).count(),
                1,
                "depth {d}"
            );
        }
    }
}
