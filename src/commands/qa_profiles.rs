//! Rules of `geokit qa --profile perkabig` (PR-K3): PerKaBIG 3/2016 Peta Desa. The numbers are from
//! `perkabig_3_2016_peta_desa.toml`.

use anyhow::{bail, Result};
use serde_json::Value;

use super::qa_rules::{
    check, id_decimal, Check, Facts, Status, DIM_CRS, DIM_ELEMENTS, DIM_PRINT, DIM_SCALE,
};

const PK_SCALES: [f64; 3] = [2500.0, 5000.0, 10000.0];
const PK_SCALE_SOURCE: &str = "PerKaBIG 3/2016 Lampiran I §4.1-4.2, Tabel 1-2";
const PK_PAPER_SOURCE: &str = "PerKaBIG 3/2016 Lampiran I §4.3, Gambar D.1-D.2";
const PK_CRS_SOURCE: &str = "PerKaBIG 3/2016 Lampiran I §4.1 (UTM, datum SRGI 2013)";
const PK_D1_SOURCE: &str = "PerKaBIG 3/2016 Lampiran D, Tabel D-1";
const PK_CE90_SOURCE: &str = "PerKaBIG 3/2016 Lampiran I §4.4 Tabel 3 and §D.2.13";
/// ISO A sizes (landscape, mm); A0 and A1 are the papers PerKaBIG sets.
const ISO_A: [(&str, f64, f64); 5] = [
    ("A0", 1189.0, 841.0),
    ("A1", 841.0, 594.0),
    ("A2", 594.0, 420.0),
    ("A3", 420.0, 297.0),
    ("A4", 297.0, 210.0),
];
const PAPER_TOL_MM: f64 = 1.0;
const SCALE_TOL: f64 = 0.5;
const SIZE_TOL_PT: f64 = 0.05;

/// Tabel D-1 text sizes (pt) on A1 and A0 for the GeoKit element names that carry them.
struct D1 {
    no: u8,
    item: &'static str,
    names: &'static [&'static str],
    a1: (f64, f64),
    a0: (f64, f64),
}

const D1_SIZES: [D1; 11] = [
    D1 {
        no: 1,
        item: "Judul Peta",
        names: &["lbl_judul"],
        a1: (14.0, 18.0),
        a0: (32.0, 36.0),
    },
    D1 {
        no: 2,
        item: "Skala Angka",
        names: &["skala_angka"],
        a1: (13.0, 13.0),
        a0: (26.0, 26.0),
    },
    D1 {
        no: 4,
        item: "Nomor Lembar Peta",
        names: &["lbl_nomor_lembar"],
        a1: (13.0, 13.0),
        a0: (26.0, 26.0),
    },
    D1 {
        no: 5,
        item: "Nama Desa / Kelurahan",
        names: &["lbl_nama_wilayah"],
        a1: (25.0, 25.0),
        a0: (50.0, 50.0),
    },
    D1 {
        no: 6,
        item: "Petunjuk Arah Utara (U)",
        names: &["arah_utara_u"],
        a1: (10.0, 10.0),
        a0: (18.0, 18.0),
    },
    D1 {
        no: 7,
        item: "Edisi dan Tahun",
        names: &["lbl_edisi"],
        a1: (8.0, 8.0),
        a0: (16.0, 16.0),
    },
    D1 {
        no: 10,
        item: "Sistem Proyeksi, Grid, Datum",
        names: &["lbl_proyeksi", "lbl_proyeksi_nilai"],
        a1: (7.0, 7.0),
        a0: (14.0, 14.0),
    },
    D1 {
        no: 11,
        item: "Alamat Pembuat / Instansi",
        names: &["lbl_instansi_hdr", "lbl_instansi"],
        a1: (6.0, 6.0),
        a0: (12.0, 12.0),
    },
    D1 {
        no: 12,
        item: "Hak Cipta",
        names: &["lbl_hak_cipta"],
        a1: (6.0, 6.0),
        a0: (9.0, 9.0),
    },
    D1 {
        no: 14,
        item: "Sumber Data dan Riwayat Peta",
        names: &[
            "lbl_sumber_hdr",
            "lbl_sumber_riwayat",
            "lbl_sumber_peta_dasar",
        ],
        a1: (9.0, 9.0),
        a0: (18.0, 18.0),
    },
    D1 {
        no: 15,
        item: "Catatan",
        names: &["lbl_catatan"],
        a1: (9.0, 9.0),
        a0: (18.0, 18.0),
    },
];
/// Tabel D-1 no. 3: scale bar text.
const D1_SCALEBAR: (f64, f64) = (7.0, 14.0);
/// PerKaBIG Tabel 3: CE90 class limits (m) for 1:2.500, 1:5.000 and 1:10.000.
const PK_CE90: [(f64, [f64; 3]); 3] = [
    (2500.0, [0.5, 0.75, 1.25]),
    (5000.0, [1.0, 1.5, 2.5]),
    (10000.0, [2.0, 3.0, 5.0]),
];

fn paper(f: &Facts) -> Option<(&'static str, bool)> {
    let [w, h] = f.page_mm;
    ISO_A.iter().find_map(|(n, lw, lh)| {
        let near = |a: f64, b: f64| (a - b).abs() <= PAPER_TOL_MM;
        if near(w, *lw) && near(h, *lh) {
            Some((*n, true))
        } else if near(w, *lh) && near(h, *lw) {
            Some((*n, false))
        } else {
            None
        }
    })
}

pub fn perkabig(f: &Facts, accuracy: Option<&Value>) -> Result<Vec<Check>> {
    let mut out = vec![pk_scale(f), pk_paper(f)];
    out.extend(pk_crs(f));
    out.extend(pk_text_sizes(f));
    out.extend(pk_elements(f));
    out.push(pk_ce90_sentence(f));
    if let Some(acc) = accuracy {
        out.extend(pk_accuracy(f, acc)?);
    }
    Ok(out)
}

fn pk_scale(f: &Facts) -> Check {
    let Some(s) = f.scale() else {
        return check(
            DIM_SCALE,
            Status::Fail,
            "The main map frame has no scale.".into(),
            PK_SCALE_SOURCE,
        );
    };
    if PK_SCALES.iter().any(|v| (s - v).abs() <= SCALE_TOL) {
        return check(
            DIM_SCALE,
            Status::Pass,
            format!("Scale 1:{s:.0}."),
            PK_SCALE_SOURCE,
        );
    }
    check(
        DIM_SCALE,
        Status::Fail,
        format!("Scale 1:{s:.0}; Peta Desa uses 1:2.500, 1:5.000 or 1:10.000."),
        PK_SCALE_SOURCE,
    )
}

fn pk_paper(f: &Facts) -> Check {
    let [w, h] = f.page_mm;
    match paper(f) {
        Some((n @ ("A0" | "A1"), true)) => check(
            DIM_SCALE,
            Status::Pass,
            format!("{n} landscape."),
            PK_PAPER_SOURCE,
        ),
        Some((n, landscape)) => check(
            DIM_SCALE,
            Status::Warn,
            format!(
                "{n} {}: a GeoKit adaptation; PerKaBIG sets A0 and A1 landscape.",
                if landscape { "landscape" } else { "portrait" }
            ),
            PK_PAPER_SOURCE,
        ),
        None => check(
            DIM_SCALE,
            Status::Warn,
            format!(
                "Page {w:.0} x {h:.0} mm is not an ISO A size; PerKaBIG sets A0 and A1 landscape."
            ),
            PK_PAPER_SOURCE,
        ),
    }
}

fn pk_crs(f: &Facts) -> Vec<Check> {
    let c = &f.crs;
    let utm = c.kind == "Projected" && c.name.to_uppercase().contains("UTM");
    let srgi = format!("{} {}", c.gcs, c.datum)
        .to_uppercase()
        .contains("SRGI");
    vec![
        if utm {
            check(
                DIM_CRS,
                Status::Pass,
                format!("Projection {}.", c.name),
                PK_CRS_SOURCE,
            )
        } else {
            check(
                DIM_CRS,
                Status::Fail,
                format!("The map is in {} ({}); Peta Desa uses UTM.", c.name, c.kind),
                PK_CRS_SOURCE,
            )
        },
        if srgi {
            check(
                DIM_CRS,
                Status::Pass,
                format!("Datum {}.", c.datum),
                PK_CRS_SOURCE,
            )
        } else {
            check(
                DIM_CRS,
                Status::Fail,
                format!("Datum {} ({}); Peta Desa uses SRGI 2013.", c.datum, c.gcs),
                PK_CRS_SOURCE,
            )
        },
    ]
}

fn size_text((lo, hi): (f64, f64)) -> String {
    if (hi - lo).abs() < f64::EPSILON {
        format!("{lo} pt")
    } else {
        format!("{lo}-{hi} pt")
    }
}

fn pk_text_sizes(f: &Facts) -> Vec<Check> {
    let a0 = match paper(f) {
        Some(("A0", true)) => true,
        Some(("A1", true)) => false,
        _ => {
            return vec![check(
                DIM_PRINT,
                Status::Info,
                "Text sizes not checked: Tabel D-1 gives them for A1 and A0 landscape only.".into(),
                PK_D1_SOURCE,
            )]
        }
    };
    let mut bad = Vec::new();
    let mut seen = 0;
    let mut test = |what: String, size: f64, range: (f64, f64)| {
        seen += 1;
        if size < range.0 - SIZE_TOL_PT || size > range.1 + SIZE_TOL_PT {
            bad.push(format!(
                "{what} {size:.1} pt (Tabel D-1: {})",
                size_text(range)
            ));
        }
    };
    for d in &D1_SIZES {
        for t in f
            .texts
            .iter()
            .filter(|t| d.names.contains(&t.element.as_deref().unwrap_or("")))
        {
            let range = if a0 { d.a0 } else { d.a1 };
            test(
                format!(
                    "no. {} {} ({})",
                    d.no,
                    d.item,
                    t.element.as_deref().unwrap_or("")
                ),
                t.size_pt,
                range,
            );
        }
    }
    let sb = if a0 { D1_SCALEBAR.1 } else { D1_SCALEBAR.0 };
    for t in f.texts.iter().filter(|t| t.role == "scalebar") {
        test(
            format!("no. 3 Skala Garis ({})", t.place),
            t.size_pt,
            (sb, sb),
        );
    }
    if bad.is_empty() {
        return vec![check(
            DIM_PRINT,
            Status::Pass,
            format!("{seen} texts match Tabel D-1."),
            PK_D1_SOURCE,
        )];
    }
    vec![check(
        DIM_PRINT,
        Status::Fail,
        format!("Text sizes off Tabel D-1: {}.", bad.join("; ")),
        PK_D1_SOURCE,
    )]
}

fn pk_elements(f: &Facts) -> Vec<Check> {
    let frame = |needle: &str| {
        f.frames
            .iter()
            .any(|fr| fr.visible && fr.name.contains(needle))
    };
    let named = |names: &[&str]| names.iter().any(|n| f.element(n).is_some());
    let items: [(u8, &str, bool, &str); 15] = [
        (
            1,
            "Judul Peta",
            named(&["lbl_judul"]),
            "text element lbl_judul",
        ),
        (
            2,
            "Skala Angka",
            named(&["skala_angka"]),
            "text element skala_angka",
        ),
        (
            3,
            "Skala Garis",
            f.has_kind("ScaleBar") || f.has_kind("ScaleLine"),
            "a scale bar",
        ),
        (
            4,
            "Nomor Lembar Peta",
            named(&["lbl_nomor_lembar"]),
            "lbl_nomor_lembar (GeoKit's --sheet-number)",
        ),
        (
            5,
            "Nama Desa / Kelurahan",
            named(&["lbl_nama_wilayah"]),
            "text element lbl_nama_wilayah",
        ),
        (
            6,
            "Petunjuk Arah Utara",
            f.has_kind("NorthArrow")
                || f.elements.iter().any(|e| {
                    e.visible
                        && e.name
                            .as_deref()
                            .is_some_and(|n| n.starts_with("arah_utara"))
                }),
            "a north arrow or elements named arah_utara*",
        ),
        (
            7,
            "Edisi dan Tahun",
            named(&["lbl_edisi"]) || f.any_text_contains("edisi"),
            "lbl_edisi or a text with 'Edisi'",
        ),
        (
            8,
            "Petunjuk Letak Peta",
            frame("Petunjuk Letak"),
            "a map frame named '... Petunjuk Letak Peta'",
        ),
        (
            9,
            "Diagram Lokasi",
            frame("Diagram Lokasi"),
            "a map frame named '... Diagram Lokasi'",
        ),
        (
            10,
            "Sistem Proyeksi, Grid, Datum",
            named(&["lbl_proyeksi"]),
            "text element lbl_proyeksi",
        ),
        (
            11,
            "Logo & Alamat Instansi",
            f.has_kind("Picture") && named(&["lbl_instansi"]),
            "a picture (logo) and lbl_instansi",
        ),
        (
            12,
            "Hak Cipta",
            named(&["lbl_hak_cipta"]) || f.any_text_contains("hak cipta"),
            "a text with 'Hak cipta'",
        ),
        (13, "Keterangan / Legenda", f.has_kind("Legend"), "a legend"),
        (
            14,
            "Sumber Data dan Riwayat Peta",
            named(&["lbl_sumber_riwayat"]),
            "text element lbl_sumber_riwayat",
        ),
        (
            15,
            "Catatan",
            named(&["lbl_catatan"]),
            "text element lbl_catatan",
        ),
    ];
    let missing: Vec<String> = items
        .iter()
        .filter(|(_, _, ok, _)| !ok)
        .map(|(no, item, _, looked)| format!("no. {no} {item} (looked for {looked})"))
        .collect();
    if missing.is_empty() {
        return vec![check(
            DIM_ELEMENTS,
            Status::Pass,
            "All 15 Tabel D-1 elements found.".into(),
            PK_D1_SOURCE,
        )];
    }
    vec![check(
        DIM_ELEMENTS,
        Status::Fail,
        format!(
            "{} of 15 Tabel D-1 elements missing: {}.",
            missing.len(),
            missing.join("; ")
        ),
        PK_D1_SOURCE,
    )]
}

fn pk_ce90_sentence(f: &Facts) -> Check {
    let text = f.text_of("lbl_sumber_riwayat").unwrap_or("");
    if text.to_uppercase().contains("CE90") {
        return check(
            DIM_ELEMENTS,
            Status::Pass,
            "The source block states the CE90 accuracy.".into(),
            PK_CE90_SOURCE,
        );
    }
    check(
        DIM_ELEMENTS,
        Status::Fail,
        "The source block (lbl_sumber_riwayat) has no CE90 sentence: 'Peta ini memiliki ketelitian horizontal sebesar xx,xx m pada tingkat kepercayaan 90% (CE90)'.".into(),
        PK_CE90_SOURCE,
    )
}

/// --accuracy-json: the report of `geokit accuracy` with --scale (PerBIG 6/2018 classes).
fn pk_accuracy(f: &Facts, acc: &Value) -> Result<Vec<Check>> {
    let (Some(scale), Some(ce90)) = (acc["scale"].as_f64(), acc["ce90"].as_f64()) else {
        bail!("--accuracy-json needs a `geokit accuracy` JSON report with CE90 and a BIG scale (run it with --scale).");
    };
    let mut out = Vec::new();
    let map_scale = f.scale().unwrap_or(0.0);
    if (scale - map_scale).abs() > SCALE_TOL {
        out.push(check(
            DIM_ELEMENTS,
            Status::Fail,
            format!("The accuracy report is for 1:{scale:.0}; the map is 1:{map_scale:.0}."),
            PK_CE90_SOURCE,
        ));
        return Ok(out);
    }
    let Some((_, limits)) = PK_CE90.iter().find(|(s, _)| (s - scale).abs() <= SCALE_TOL) else {
        out.push(check(
            DIM_ELEMENTS,
            Status::Info,
            format!("PerKaBIG Tabel 3 has no CE90 classes for 1:{scale:.0}."),
            PK_CE90_SOURCE,
        ));
        return Ok(out);
    };
    match limits.iter().position(|l| ce90 <= *l) {
        Some(k) => out.push(check(
            DIM_ELEMENTS,
            Status::Pass,
            format!("CE90 {ce90:.2} m: Kelas {} at 1:{scale:.0} (limits {:?} m).", k + 1, limits),
            PK_CE90_SOURCE,
        )),
        None => out.push(check(
            DIM_ELEMENTS,
            Status::Fail,
            format!(
                "CE90 {ce90:.2} m is above Kelas 3 ({} m) at 1:{scale:.0}: the map must not claim a PerKaBIG accuracy class.",
                limits[2]
            ),
            PK_CE90_SOURCE,
        )),
    }
    let text = f.text_of("lbl_sumber_riwayat").unwrap_or("");
    if text.to_uppercase().contains("CE90") && !text.contains(&id_decimal(ce90)) {
        out.push(check(
            DIM_ELEMENTS,
            Status::Fail,
            format!(
                "The CE90 sentence does not show the measured {} m.",
                id_decimal(ce90)
            ),
            PK_CE90_SOURCE,
        ));
    }
    Ok(out)
}
