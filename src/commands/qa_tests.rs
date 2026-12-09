//! Tests of `geokit qa --profile` rules (PR-K3) on hand-written layout facts.

use serde_json::{json, Value};

use super::qa_rules::{contrast, Check, Color, Facts, Status};
use super::qa_standard::evaluate;

fn facts(v: Value) -> Facts {
    serde_json::from_value(v).unwrap()
}

/// A clean 90 x 120 mm figure: one map frame with a graticule, legend, scale bar, north arrow.
fn figure_facts() -> Value {
    json!({
        "layout": "fig", "page_mm": [90.0, 120.0],
        "color_model": {"layout": "RGB", "map": "RGB"}, "colors": {"RGB": 20},
        "frames": [{"name": "Peta Utama", "visible": true, "bbox_mm": [4.0, 4.0, 86.0, 116.0],
                    "scale": 62774.3, "grids": ["CIMGraticule"]}],
        "main_frame": "Peta Utama",
        "crs": {"name": "WGS_1984_UTM_Zone_49S", "type": "Projected", "gcs": "GCS_WGS_1984", "datum": "D_WGS_1984"},
        "elements": [
            {"name": "Peta Utama", "type": "CIMMapFrame", "kind": "CIMMapFrame", "visible": true},
            {"name": "skala_batang", "type": "CIMDoubleFillScaleBar", "kind": "CIMDoubleFillScaleBar", "visible": true},
            {"name": "arah_utara", "type": "CIMMarkerNorthArrow", "kind": "CIMMarkerNorthArrow", "visible": true},
            {"name": "legenda", "type": "CIMLegend", "kind": "CIMLegend", "visible": true},
            {"name": "label_panel", "type": "CIMGraphicElement", "kind": "CIMTextGraphic", "visible": true}
        ],
        "texts": [
            {"where": "grid labels of Peta Utama", "role": "grid", "size_pt": 7.0, "color": rgb(0.0), "element": null,
             "text": null, "background": null, "anchor_mm": null},
            {"where": "text element label_panel", "role": "element", "size_pt": 7.0, "color": rgb(0.0),
             "element": "label_panel", "text": "a", "background": null, "anchor_mm": [6.5, 113.0]}
        ],
        "strokes": [{"where": "layer tall", "width_pt": 0.7, "grid": false},
                    {"where": "map frame Peta Utama", "width_pt": 0.0, "grid": true},
                    {"where": "map frame Peta Utama", "width_pt": 0.5, "grid": true}],
        "legend_items": [{"name": "tall", "layer": "CIMPATH=m/tall.json", "visible": true}],
        "layers": [{"name": "tall", "uri": "CIMPATH=m/tall.json", "kind": "feature", "visible": true, "pattern_fill": false},
                   {"name": "Topographic", "uri": "CIMPATH=m/topo.json", "kind": "basemap", "visible": true, "pattern_fill": false}],
        "polygons": [{"layer": "tall", "features": 1, "below": [0, 0], "min_mm2": 3045.2}]
    })
}

fn rgb(v: f64) -> Value {
    json!({"model": "RGB", "values": [v, v, v], "alpha": 100.0})
}

fn statuses(checks: &[Check], s: Status) -> Vec<&str> {
    checks
        .iter()
        .filter(|c| c.status == s)
        .map(|c| c.message.as_str())
        .collect()
}

fn run(profile: &str, journal: Option<&str>, v: Value, acc: Option<&Value>) -> Vec<Check> {
    evaluate(profile, journal, &facts(v), acc).unwrap()
}

#[test]
fn elsevier_figure_passes_and_grid_zero_lines_are_ignored() {
    let c = run("figure", Some("elsevier"), figure_facts(), None);
    assert!(
        statuses(&c, Status::Fail).is_empty(),
        "{:?}",
        statuses(&c, Status::Fail)
    );
    assert!(
        statuses(&c, Status::Warn).is_empty(),
        "{:?}",
        statuses(&c, Status::Warn)
    );
}

#[test]
fn nature_panel_and_width() {
    let c = run("figure", Some("nature"), figure_facts(), None);
    let fail = statuses(&c, Status::Fail);
    assert_eq!(fail.len(), 1, "{fail:?}");
    assert!(fail[0].starts_with("Panel label 7.0 pt") && fail[0].contains("8 pt bold"));
    assert!(statuses(&c, Status::Warn)[0].contains("not one of Nature Portfolio's column widths"));
}

#[test]
fn springer_lines_text_and_contrast() {
    let mut v = figure_facts();
    v["strokes"][0]["width_pt"] = json!(0.4);
    v["texts"][1]["color"] = rgb(150.0);
    v["texts"][1]["anchor_mm"] = json!([1.0, 1.0]); // outside the frame: on the white page
    v["texts"][1]["text"] = json!("Sumber: BIG");
    v["texts"][1]["element"] = json!("lbl_sumber");
    v["texts"][1]["size_pt"] = json!(8.0);
    let c = run("figure", Some("springer"), v, None);
    let fail = statuses(&c, Status::Fail);
    assert!(
        fail.iter()
            .any(|m| m.contains("grid labels of Peta Utama 7.0 pt")),
        "{fail:?}"
    );
    assert!(
        fail.iter()
            .any(|m| m.contains("contrast under 4.5:1") && m.contains("2.96:1")),
        "{fail:?}"
    );
    assert!(statuses(&c, Status::Warn)
        .iter()
        .any(|m| m.contains("layer tall 0.40 pt")));
}

#[test]
fn sinta_map_requirements() {
    let mut v = figure_facts();
    v["frames"][0]["grids"] = json!([]);
    v["elements"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "logo", "type": "CIMGraphicElement", "kind": "CIMPictureGraphic", "visible": true}));
    let c = run("figure", Some("mgi"), v.clone(), None);
    assert!(statuses(&c, Status::Fail)
        .iter()
        .any(|m| m.starts_with("Latitude/longitude graticule missing")));
    assert!(statuses(&c, Status::Warn)
        .iter()
        .any(|m| m.contains("forbids institutional logos")));
    v["elements"]
        .as_array_mut()
        .unwrap()
        .retain(|e| e["name"] != "arah_utara");
    let c = run("figure", Some("forum-geografi"), v, None);
    assert!(statuses(&c, Status::Fail)
        .iter()
        .any(|m| m.starts_with("North arrow missing")));
}

#[test]
fn common_checks() {
    let mut v = figure_facts();
    v["strokes"][0]["width_pt"] = json!(0.0);
    v["colors"] = json!({"RGB": 3, "CMYK": 1});
    v["layers"][0]["pattern_fill"] = json!(true);
    v["polygons"][0] = json!({"layer": "tall", "features": 9, "below": [1, 4], "min_mm2": 0.5});
    v["legend_items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "old", "layer": "CIMPATH=m/old.json", "visible": true}));
    let c = run("figure", Some("jil"), v, None);
    let fail = statuses(&c, Status::Fail);
    assert!(
        fail.contains(&"Visible lines of 0 pt: layer tall."),
        "{fail:?}"
    );
    assert!(fail.iter().any(|m| m.contains("mixes 1 CMYK and 3 RGB")));
    let warn = statuses(&c, Status::Warn);
    assert!(
        warn.iter()
            .any(|m| m.contains("4 of 9 patterned polygons print smaller than 1 cm2")),
        "{warn:?}"
    );
    assert!(warn.iter().any(|m| m.contains("lists 'old'")));
}

/// A1 landscape PerKaBIG layout at 1:5.000 in SRGI 2013 / UTM with all 15 elements.
fn perkabig_facts() -> Value {
    let mut v = figure_facts();
    v["page_mm"] = json!([841.0, 594.0]);
    v["frames"] = json!([
        {"name": "Peta Utama", "visible": true, "bbox_mm": [10.0, 10.0, 470.0, 470.0], "scale": 5000.0, "grids": []},
        {"name": "GeoKit - Petunjuk Letak Peta", "visible": true, "bbox_mm": [600.0, 300.0, 640.0, 340.0], "scale": 50000.0, "grids": []},
        {"name": "GeoKit - Diagram Lokasi", "visible": true, "bbox_mm": [650.0, 300.0, 690.0, 340.0], "scale": 500000.0, "grids": []}
    ]);
    v["crs"] = json!({"name": "SRGI2013_UTM_Zone_49S", "type": "Projected", "gcs": "SRGI2013", "datum": "Sistem_Referensi_Geospasial_Indonesia_2013"});
    let text = |name: &str, size: f64, t: &str| {
        json!({"where": format!("text element {name}"), "role": "element", "size_pt": size, "color": rgb(0.0),
               "element": name, "text": t, "background": null, "anchor_mm": [700.0, 500.0]})
    };
    v["texts"] = json!([
        text("lbl_judul", 16.0, "PETA CITRA"), text("skala_angka", 13.0, "SKALA 1 : 5.000"),
        text("lbl_nomor_lembar", 13.0, "33.24.01.2001"), text("lbl_nama_wilayah", 25.0, "DESA UJI"),
        text("arah_utara_u", 10.0, "U"), text("lbl_edisi", 8.0, "Edisi 1 - Tahun 2026"),
        text("lbl_proyeksi", 7.0, "Proyeksi"), text("lbl_instansi", 6.0, "Lab"),
        text("lbl_hak_cipta", 6.0, "Hak cipta dilindungi undang-undang"),
        text("lbl_sumber_riwayat", 9.0, "Peta ini memiliki ketelitian horizontal sebesar 1,41 m pada tingkat kepercayaan 90% (CE90)"),
        text("lbl_catatan", 9.0, "Batas indikatif")
    ]);
    let mut els: Vec<Value> = ["lbl_judul", "skala_angka", "lbl_nomor_lembar", "lbl_nama_wilayah", "lbl_edisi",
        "lbl_proyeksi", "lbl_instansi", "lbl_hak_cipta", "lbl_sumber_riwayat", "lbl_catatan", "arah_utara_u"]
        .iter()
        .map(|n| json!({"name": n, "type": "CIMGraphicElement", "kind": "CIMTextGraphic", "visible": true}))
        .collect();
    els.extend([
        json!({"name": "skala_batang", "type": "CIMAlternatingScaleBar", "kind": "CIMAlternatingScaleBar", "visible": true}),
        json!({"name": "legenda", "type": "CIMLegend", "kind": "CIMLegend", "visible": true}),
        json!({"name": "logo_instansi", "type": "CIMGraphicElement", "kind": "CIMPictureGraphic", "visible": true}),
    ]);
    v["elements"] = Value::Array(els);
    v
}

#[test]
fn perkabig_clean_layout_passes() {
    let acc = json!({"big_standard": "PerBIG 6/2018", "scale": 5000, "ce90": 1.4123});
    let c = run("perkabig", None, perkabig_facts(), Some(&acc));
    assert!(
        statuses(&c, Status::Fail).is_empty(),
        "{:?}",
        statuses(&c, Status::Fail)
    );
    assert!(c
        .iter()
        .any(|x| x.message.starts_with("CE90 1.41 m: Kelas 2 at 1:5000")));
    assert!(c
        .iter()
        .any(|x| x.message == "All 15 Tabel D-1 elements found."));
}

#[test]
fn perkabig_failures() {
    let mut v = perkabig_facts();
    v["frames"][0]["scale"] = json!(25000.0);
    v["page_mm"] = json!([420.0, 297.0]);
    v["crs"]["gcs"] = json!("GCS_WGS_1984");
    v["crs"]["datum"] = json!("D_WGS_1984");
    v["elements"]
        .as_array_mut()
        .unwrap()
        .retain(|e| e["name"] != "lbl_catatan");
    v["texts"][9]["text"] = json!("Sumber: citra");
    let c = run("perkabig", None, v, None);
    let fail = statuses(&c, Status::Fail);
    assert!(
        fail.iter().any(|m| m.starts_with("Scale 1:25000")),
        "{fail:?}"
    );
    assert!(fail.iter().any(|m| m.starts_with("Datum D_WGS_1984")));
    assert!(fail
        .iter()
        .any(|m| m.starts_with("1 of 15") && m.contains("no. 15 Catatan")));
    assert!(fail.iter().any(|m| m.contains("no CE90 sentence")));
    assert!(statuses(&c, Status::Warn)
        .iter()
        .any(|m| m.starts_with("A3 landscape: a GeoKit adaptation")));
    assert!(statuses(&c, Status::Info)
        .iter()
        .any(|m| m.contains("A1 and A0 landscape only")));
}

#[test]
fn perkabig_subtitle_is_not_a_sheet_number() {
    // Owner decision D2 (2026-12-09): GeoKit writes --sheet-number to lbl_nomor_lembar only, so a
    // subtitle no longer counts as Nomor Lembar Peta.
    let mut v = perkabig_facts();
    for e in v["elements"].as_array_mut().unwrap() {
        if e["name"] == "lbl_nomor_lembar" {
            e["name"] = json!("lbl_subjudul");
        }
    }
    let c = run("perkabig", None, v, None);
    let fail = statuses(&c, Status::Fail);
    assert!(
        fail.iter()
            .any(|m| m.starts_with("1 of 15") && m.contains("no. 4 Nomor Lembar Peta")),
        "{fail:?}"
    );
}

#[test]
fn perkabig_text_sizes_and_accuracy() {
    let mut v = perkabig_facts();
    v["texts"][0]["size_pt"] = json!(33.4);
    let acc = json!({"big_standard": "PerBIG 6/2018", "scale": 5000, "ce90": 3.0});
    let c = run("perkabig", None, v, Some(&acc));
    let fail = statuses(&c, Status::Fail);
    assert!(
        fail.iter()
            .any(|m| m.contains("no. 1 Judul Peta (lbl_judul) 33.4 pt (Tabel D-1: 14-18 pt)")),
        "{fail:?}"
    );
    assert!(fail.iter().any(|m| m.contains("above Kelas 3 (2.5 m)")));
    assert!(fail
        .iter()
        .any(|m| m.contains("does not show the measured 3,00 m")));
    let acc = json!({"big_standard": "PerBIG 6/2018", "scale": 10000, "ce90": 1.0});
    let c = run("perkabig", None, perkabig_facts(), Some(&acc));
    assert!(statuses(&c, Status::Fail)
        .iter()
        .any(|m| m.contains("report is for 1:10000; the map is 1:5000")));
    let bad = json!({"scale": 5000});
    assert!(evaluate("perkabig", None, &facts(perkabig_facts()), Some(&bad)).is_err());
}

#[test]
fn perkabig_basemap_credits_line_is_a_source_text() {
    // The "Peta dasar:" credits line belongs to no. 14 Sumber Data: it takes that Tabel D-1 size.
    let mut v = perkabig_facts();
    let credits = json!({"where": "text element lbl_sumber_peta_dasar", "role": "element", "size_pt": 7.6,
        "color": rgb(0.0), "element": "lbl_sumber_peta_dasar", "text": "Peta dasar: Esri",
        "background": null, "anchor_mm": [700.0, 480.0]});
    v["texts"].as_array_mut().unwrap().push(credits);
    let c = run("perkabig", None, v, None);
    assert!(
        statuses(&c, Status::Fail)
            .iter()
            .any(|m| m.contains("(lbl_sumber_peta_dasar) 7.6 pt (Tabel D-1: 9 pt)")),
        "{:?}",
        statuses(&c, Status::Fail)
    );
}

#[test]
fn contrast_ratio() {
    let c = |v: f64| Color {
        model: "RGB".into(),
        values: vec![v, v, v],
        alpha: 100.0,
    };
    assert!((contrast(&c(0.0), &c(255.0)).unwrap() - 21.0).abs() < 1e-9);
    assert!((contrast(&c(150.0), &c(255.0)).unwrap() - 2.96).abs() < 0.01);
    let cmyk = Color {
        model: "CMYK".into(),
        values: vec![0.0, 0.0, 0.0, 100.0],
        alpha: 100.0,
    };
    assert!(contrast(&cmyk, &c(255.0)).is_none());
}
