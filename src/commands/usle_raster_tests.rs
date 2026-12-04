//! Unit tests of `usle_raster` (kept apart to hold the module under 800 lines).

use super::*;

fn run_cfg() -> UsleRasterRun {
    UsleRasterRun {
        ls: LsSource::Dem {
            dem: "dem.tif".into(),
            slope_length: Factor::Value(50.0),
        },
        r: RRaster::Factor(Factor::Value(1500.0)),
        k: Factor::Polygons {
            path: "tanah.shp".into(),
            field: "K".into(),
        },
        c: Factor::Raster("c.tif".into()),
        p: Factor::Value(1.0),
        solum: Some(Factor::Value(100.0)),
        t: None,
        soil_depth: None,
        subbasins: None,
        aoi: None,
        sdr: Some(SdrMethod::Vanoni),
        bulk_density: 1.2,
        raster_out: None,
        out: None,
        json: true,
        overwrite: false,
        override_propy: None,
    }
}

fn stats() -> Stats {
    let m = |v: &[(u8, u64)]| v.iter().map(|(k, n)| (k.to_string(), *n)).collect();
    Stats {
        crs_label: "WGS 84 / UTM zone 49S".into(),
        cell_w: 10.0,
        cell_h: 10.0,
        grid_cells: 1200,
        a_cells: 1000,
        a_sum: 50_000.0,
        a_max: 900.0,
        class_cells: m(&[(1, 400), (2, 300), (3, 200), (5, 100)]),
        tbe_cells: Some(m(&[(1, 400), (2, 300), (3, 200), (5, 100)])),
        factor_range: [
            ("K".to_string(), [0.1, 0.8]),
            ("C".to_string(), [0.01, 1.0]),
        ]
        .into_iter()
        .collect(),
        subbasins: None,
        ie_class_cells: None,
        t_sum: None,
        t_mismatch_cells: None,
        ls_compare: None,
        flat_cells: None,
        fill_raised_cells: None,
        fill_max_rise_m: None,
        dem_integer: None,
        work: BTreeMap::new(),
    }
}

#[test]
fn factor_parse_number_raster_polygons() {
    assert_eq!(
        Factor::parse("0,25", None, "k").unwrap(),
        Factor::Value(0.25)
    );
    assert_eq!(
        Factor::parse("k.TIF", None, "k").unwrap(),
        Factor::Raster("k.TIF".into())
    );
    assert_eq!(
        Factor::parse("tanah.shp", Some("K"), "k").unwrap(),
        Factor::Polygons {
            path: "tanah.shp".into(),
            field: "K".into()
        }
    );
    assert!(Factor::parse("tanah.shp", None, "k")
        .unwrap_err()
        .to_string()
        .contains("--k-field"));
    assert!(Factor::parse("0.3", Some("K"), "k").is_err());
    assert!(Factor::parse("k.tif", Some("K"), "k").is_err());
}

#[test]
fn tbe_matrix_codes_match_tabel_17() {
    // Rows: Dalam, Sedang, Dangkal, Sangat dangkal; codes 1=SR-0 .. 5=SB-IV.
    assert_eq!(
        tbe_matrix_codes(),
        vec![
            vec![1, 2, 3, 4, 5],
            vec![2, 3, 4, 5, 5],
            vec![3, 4, 5, 5, 5],
            vec![4, 5, 5, 5, 5],
        ]
    );
}

#[test]
fn payload_from_cell_counts() {
    let r = run_cfg();
    let s = stats();
    check_ranges(&s).unwrap();
    let p = build_payload(&r, &s, json!({"source": "value"}), None);
    // 1000 cells of 0.01 ha; erosion = sum(A) * cell_ha.
    assert_eq!(p["summary"]["area_ha"], 10.0);
    assert_eq!(p["summary"]["erosion_t_yr"], 500.0);
    assert_eq!(p["summary"]["mean_a_t_ha_yr"], 50.0);
    assert_eq!(p["erosion_classes"][3]["area_ha"], 0.0);
    assert_eq!(p["erosion_classes"][4]["area_pct"], 10.0);
    assert_eq!(p["tbe"][2]["area_ha"], 2.0);
    let sed = &p["sediment"]["subbasins"][0];
    assert_eq!(sed["subbasin"], "(whole grid)");
    let sdr = 0.4724 * 0.1f64.powf(-0.125);
    assert!((sed["sdr"].as_f64().unwrap() - (sdr * 1e4).round() / 1e4).abs() < 1e-9);
    let notes = p["provenance"]["notes"].to_string();
    assert!(notes.contains("K reaches 0.8"), "{notes}");
    assert!(notes.contains("2.00 ha of grid cells"), "{notes}");
    assert!(notes.contains("not recommended"), "{notes}");
    assert!(report::render_csv(&p)
        .starts_with("GROUP,CLASS,AREA_HA,AREA_PCT\nerosion_class,I,4.0,40.0\n"));
    assert!(report::render_markdown(&p).contains("## Raster"));
}

#[test]
fn aoi_is_noted_and_sent_to_the_runner() {
    let mut r = run_cfg();
    r.aoi = Some("das.shp".into());
    let p = build_payload(&r, &stats(), json!({"source": "value"}), None);
    let notes = p["provenance"]["notes"].to_string();
    assert!(notes.contains("inside --aoi"), "{notes}");
    assert_eq!(p["sediment"]["subbasins"][0]["subbasin"], "(AOI)");
    assert_eq!(p["raster"]["aoi"], "das.shp");
    assert_eq!(
        compute_payload(&r, None, Path::new("w"), Path::new("w/s.json"))["aoi"]
            .as_str()
            .map(|v| v.ends_with("das.shp")),
        Some(true)
    );
}

#[test]
fn erosion_index_per_catchment_and_targets() {
    let mut r = run_cfg();
    r.t = Some(Factor::Value(10.0));
    r.soil_depth = Some(Factor::Value(120.0));
    let mut s = stats();
    // 1000 cells of 0.01 ha with A summing to 50,000 t/ha/yr; T = 10 on each -> 10,000.
    s.t_sum = Some(10_000.0);
    s.ie_class_cells = Some([("5".to_string(), 1000u64)].into_iter().collect());
    s.t_mismatch_cells = Some(1000);
    let p = build_payload(&r, &s, json!({"source": "value"}), None);
    let ie = &p["erosion_index"];
    assert_eq!(ie["catchments"][0]["ie"], 5.0);
    assert_eq!(ie["catchments"][0]["class"], "Sangat tinggi");
    assert_eq!(ie["catchments"][0]["score"], 1.5);
    assert_eq!(ie["classes"][4]["area_ha"], 10.0);
    let notes = p["provenance"]["notes"].to_string();
    assert!(
        notes.contains("10.00 ha have T outside the Tabel 4 range"),
        "{notes}"
    );
    let names: Vec<_> = raster_targets(&r, Path::new("o"))
        .iter()
        .map(|(n, _)| *n)
        .collect();
    assert!(names.contains(&"ie") && names.contains(&"ie_class"));
    let cp = compute_payload(&r, None, Path::new("w"), Path::new("w/s.json"));
    assert_eq!(cp["ie"]["breaks"][0], 0.5);
    assert_eq!(cp["factors"]["T"]["value"], 10.0);
    assert!(report::render_markdown(&p).contains("## Erosion index"));
    assert!(report::render_csv(&p).contains("erosion_index,Sangat tinggi,10.0,100.0"));
    assert_eq!(
        raster_labels("ie_class").unwrap()[3].1,
        "Tinggi (1.5 < IE <= 2.0)"
    );
}

#[test]
fn legend_labels_follow_p32_tabel_17() {
    let class = raster_labels("class").unwrap();
    assert_eq!(class[0], (1, "I: < 15 t/ha/th".to_string()));
    assert_eq!(class[1], (2, "II: 15-60 t/ha/th".to_string()));
    assert_eq!(class[4], (5, "V: > 480 t/ha/th".to_string()));
    let tbe = raster_labels("tbe").unwrap();
    assert_eq!(tbe[0], (1, "SR-0 Sangat Ringan".to_string()));
    assert_eq!(tbe[4], (5, "SB-IV Sangat Berat".to_string()));
    assert!(raster_labels("a").is_none());
}

#[test]
fn ranges_refuse_negative_and_ratios_above_one() {
    let mut s = stats();
    s.factor_range.insert("P".into(), [0.0, 1.2]);
    assert!(check_ranges(&s)
        .unwrap_err()
        .to_string()
        .contains("P has cells above 1"));
    let mut s = stats();
    s.factor_range.insert("L".into(), [-1.0, 10.0]);
    assert!(check_ranges(&s)
        .unwrap_err()
        .to_string()
        .contains("below 0"));
    let mut s = stats();
    s.a_cells = 0;
    assert!(check_ranges(&s).is_err());
    let mut r = run_cfg();
    r.c = Factor::Value(1.5);
    assert!(check_constants(&r).is_err());
}

fn dem_args(method: Option<LsMethod>, slope_length: Option<&str>) -> RasterArgs {
    RasterArgs {
        dem: Some("dem.tif".into()),
        ls: None,
        slope_length: slope_length.map(String::from),
        slope_length_field: None,
        ls_method: method,
        flow: FlowArgs {
            ls_m: None,
            ls_n: None,
            rill: None,
            max_length: None,
            no_fill: false,
        },
        r: Some("1500".into()),
        r_field: None,
        r_csv: None,
        k: (Some("0.3".into()), None),
        c: (Some("0.5".into()), None),
        p: (Some("1".into()), None),
        solum: (None, None),
        t: (None, None),
        soil_depth: (None, None),
        ls_field: None,
        subbasins: None,
        aoi: None,
        sdr: None,
        bulk_density: 1.2,
        raster_out: None,
        out: None,
        json: true,
        overwrite: false,
        override_propy: None,
    }
}

#[test]
fn from_args_ls_methods() {
    let run = from_args(dem_args(None, Some("50"))).unwrap();
    assert!(matches!(run.ls, LsSource::Dem { .. }));
    let run = from_args(dem_args(Some(LsMethod::MooreBurch), None)).unwrap();
    assert!(matches!(&run.ls, LsSource::Flow { flow, .. } if flow.primary == LsMethod::MooreBurch));
    // p32 needs --slope-length; the flow methods refuse it.
    assert!(from_args(dem_args(None, None)).is_err());
    assert!(from_args(dem_args(Some(LsMethod::DesmetGovers), Some("50"))).is_err());
    // Flow settings are refused with p32 and with --ls.
    let mut a = dem_args(None, Some("50"));
    a.flow.max_length = Some(304.8);
    assert!(from_args(a).is_err());
    let mut a = dem_args(Some(LsMethod::MooreBurch), None);
    a.dem = None;
    a.ls = Some("ls.tif".into());
    assert!(from_args(a).is_err());
    // --no-fill is a flow setting.
    let mut a = dem_args(Some(LsMethod::MooreBurch), None);
    a.flow.no_fill = true;
    assert!(matches!(from_args(a).unwrap().ls, LsSource::Flow { flow, .. } if !flow.fill));
    let mut a = dem_args(None, Some("50"));
    a.flow.no_fill = true;
    assert!(from_args(a).is_err());
}

#[test]
fn flow_payload_and_report() {
    let mut cfg = run_cfg();
    cfg.ls = from_args(dem_args(Some(LsMethod::DesmetGovers), None))
        .unwrap()
        .ls;
    let p = compute_payload(&cfg, None, Path::new("w"), Path::new("w/s.json"));
    assert_eq!(
        p["grid"]["dem"].as_str().map(|s| s.ends_with("dem.tif")),
        Some(true)
    );
    assert_eq!(p["ls_flow"]["primary"], "desmet_govers");
    assert!(p["ls_p32"].is_null());
    let mut st = stats();
    st.ls_compare = Some(
        [
            ("moore_burch".to_string(), [0.0, 2.0, 9.0]),
            ("desmet_govers".to_string(), [0.03, 1.5, 7.0]),
        ]
        .into_iter()
        .collect(),
    );
    st.flat_cells = Some(2);
    st.fill_raised_cells = Some(300);
    st.fill_max_rise_m = Some(20.0);
    st.dem_integer = Some(true);
    let out = build_payload(&cfg, &st, json!({}), None);
    let notes = out["provenance"]["notes"].to_string();
    assert!(
        notes.contains("Fill raised 3.00 ha (25.0% of the grid cells computed) by up to 20.00 m")
    );
    assert!(notes.contains("integer elevations"));
    assert!(notes.contains("Upstream flow not capped"));
    assert!(notes.contains("0.0200 ha of flat cells"));
    assert_eq!(out["raster"]["ls_method"], "Desmet & Govers (1996)");
    assert_eq!(out["ls_comparison"]["methods"][0]["used_for_a"], true);
    assert_eq!(out["ls_comparison"]["flat_cells"], 2);
    let md = report::render_markdown(&out);
    assert!(md.contains("## LS from the DEM"));
    assert!(out["provenance"]["catalog"]
        .as_str()
        .is_some_and(|c| c.contains("usle-ls-dem")));
    assert!(raster_targets(&cfg, Path::new("o"))
        .iter()
        .any(|(n, _)| *n == "ls"));
}
