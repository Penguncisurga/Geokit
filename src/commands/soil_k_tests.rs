use super::*;
use std::fs;

const TOL: f64 = 1e-6;

fn soil(sand: f64, silt: f64, clay: f64, vfs: Option<f64>, om: f64, ss: u8, pr: u8) -> Soil {
    Soil {
        sand,
        silt,
        clay,
        vfs,
        om,
        structure: ss,
        permeability: pr,
    }
}

#[test]
fn golden_case_1_silt_plus_vfs_at_most_68() {
    // rusle.toml golden case 1: P_sl 40, P_vfs 10, P_cl 20, O_m 2, S_s 2, P_r 3
    let k = erodibility(
        &soil(40.0, 40.0, 20.0, Some(10.0), 2.0, 2, 3),
        KMethod::Nomograph,
    );
    assert!((k.k_t - 2.68267267).abs() < TOL);
    assert!((k.k_us - 0.26826727).abs() < TOL);
    assert!((k.k_si - 0.03533080).abs() < TOL);
    assert!(!k.knee && !k.vfs_estimated);
}

#[test]
fn case_2_uses_eq_4_5_as_printed() {
    // P_sl 60 + P_vfs 15 > 68. Eq. 4.5: k_t = k_tb - 0.67 (k_tb - k_t68)^0.82 (RUSLE2 p. 92);
    // the catalog's 4.0607 swapped 0.67 and 0.82.
    let s = soil(40.0, 60.0, 15.0, Some(15.0), 1.5, 4, 4);
    let std = erodibility(&s, KMethod::Nomograph);
    assert!((std.k_tb - 4.56380112).abs() < TOL);
    assert!((std.k_t - 4.19532020).abs() < TOL);
    assert!((std.k_us - 0.53050862).abs() < TOL);
    let modi = erodibility(&s, KMethod::Rusle2);
    assert!((modi.k_s - -6.5).abs() < TOL);
    assert!((modi.k_us - 0.40050862).abs() < TOL);
    assert!((modi.k_si - 0.05274699).abs() < TOL);
}

#[test]
fn fine_granular_gives_the_same_k_in_both_nomographs() {
    // Sec. 4.1.2.1: both nomographs agree at the midpoint structure (fine granular, 2)
    let s = soil(30.0, 45.0, 25.0, None, 3.0, 2, 4);
    assert_eq!(
        erodibility(&s, KMethod::Nomograph).k_us,
        erodibility(&s, KMethod::Rusle2).k_us
    );
}

#[test]
fn knee_raises_low_texture_and_structure_to_7() {
    // clayey, very fine granular: k_t k_o + k_s = 0.239 x 9 - 3.25 < 7 -> 7 (Eq. 4.8)
    let k = erodibility(
        &soil(28.0, 10.0, 60.0, Some(2.0), 3.0, 1, 3),
        KMethod::Nomograph,
    );
    assert!(k.knee);
    assert!((k.k_us - 0.07).abs() < TOL);
}

#[test]
fn very_fine_sand_from_sand_eq_4_11() {
    assert!((vfs_from_sand(30.0) - 16.62).abs() < TOL);
    let k = erodibility(&soil(30.0, 45.0, 25.0, None, 3.0, 2, 3), KMethod::Nomograph);
    assert!(k.vfs_estimated && (k.vfs - 16.62).abs() < TOL);
}

#[test]
fn check_soil_refuses_out_of_range_and_warns_on_the_sum() {
    let ok = soil(30.0, 45.0, 25.0, None, 3.0, 2, 3);
    assert!(check_soil(&ok, "L2").unwrap().is_none());
    let bad = [
        (
            Soil {
                clay: 120.0,
                ..ok.clone()
            },
            "clay 120",
        ),
        (
            Soil {
                vfs: Some(40.0),
                ..ok.clone()
            },
            "more than sand",
        ),
        (
            Soil {
                structure: 5,
                ..ok.clone()
            },
            "structure class 5",
        ),
        (
            Soil {
                permeability: 0,
                ..ok.clone()
            },
            "permeability class 0",
        ),
    ];
    for (s, want) in bad {
        let e = check_soil(&s, "L2").unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
    let w = check_soil(&Soil { silt: 50.0, ..ok }, "L2")
        .unwrap()
        .unwrap();
    assert!(w.contains("105.0"), "{w}");
}

fn args(input: &Path, out: Option<&Path>) -> SoilKArgs {
    SoilKArgs {
        input: input.to_path_buf(),
        method: KMethod::Nomograph,
        sand_field: "SAND".into(),
        silt_field: "SILT".into(),
        clay_field: "CLAY".into(),
        vfs_field: None,
        om_field: None,
        orgc_field: Some("C_ORG".into()),
        structure: Some(2),
        structure_field: None,
        permeability: None,
        permeability_field: Some("PERM".into()),
        id_field: Some("ID".into()),
        out: out.map(Path::to_path_buf),
        json: false,
    }
}

use std::path::Path;

#[test]
fn csv_with_semicolons_keeps_the_lines_and_adds_k() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("tanah.csv");
    fs::write(
        &input,
        "\u{feff}ID;SAND;SILT;CLAY;C_ORG;PERM\r\nT1;30;45;25;1,5;3\r\n",
    )
    .unwrap();
    let out = dir.path().join("tanah_k.csv");
    run(args(&input, Some(&out))).unwrap();
    let text = fs::read_to_string(&out).unwrap();
    assert!(
        text.starts_with("\u{feff}ID;SAND;SILT;CLAY;C_ORG;PERM;K_US;K_SI\r\n"),
        "{text}"
    );
    // O_m = 1.72 x 1.5 = 2.58
    let k = erodibility(
        &soil(30.0, 45.0, 25.0, None, 2.58, 2, 3),
        KMethod::Nomograph,
    );
    let want = format!(
        "T1;30;45;25;1,5;3;{};{}\r\n",
        format!("{:.6}", k.k_us).replace('.', ","),
        format!("{:.6}", k.k_si).replace('.', ",")
    );
    assert!(text.ends_with(&want), "{text}");
}

#[test]
fn csv_errors_name_the_line_and_the_column() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("t.csv");
    fs::write(&input, "ID,SAND,SILT,CLAY,C_ORG,PERM\nT1,30,45,25,,3\n").unwrap();
    let e = run(args(&input, None)).unwrap_err().to_string();
    assert!(e.contains("CSV line 2: column C_ORG is empty"), "{e}");
    fs::write(&input, "ID,SAND,SILT,CLAY,PERM\nT1,30,45,25,3\n").unwrap();
    let e = run(args(&input, None)).unwrap_err().to_string();
    assert!(e.contains("Column(s) not found: C_ORG"), "{e}");
    fs::write(
        &input,
        "ID,SAND,SILT,CLAY,C_ORG,PERM,K_US\nT1,30,45,25,1,3,0.2\n",
    )
    .unwrap();
    let e = run(args(&input, None)).unwrap_err().to_string();
    assert!(e.contains("already has a column K_US"), "{e}");
}

#[test]
fn shapefile_output_copies_geometry_and_appends_k() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("tanah.shp");
    let rows: Vec<Map<String, Value>> = [
        json!({"ID": "A", "SAND": 30, "SILT": 45, "CLAY": 25, "C_ORG": 1.5, "PERM": 3}),
        json!({"ID": "B", "SAND": 20, "SILT": 50, "CLAY": 30, "C_ORG": 2.0, "PERM": 4}),
    ]
    .into_iter()
    .map(|v| v.as_object().unwrap().clone())
    .collect();
    crate::gis::shp::write_dbf(&input, &rows).unwrap();
    fs::write(&input, b"geometry bytes").unwrap();
    fs::write(input.with_extension("shx"), b"index bytes").unwrap();
    fs::write(input.with_extension("prj"), b"PROJCS[\"UTM 48S\"]").unwrap();
    let out = dir.path().join("hasil").join("tanah_k.shp");
    run(args(&input, Some(&out))).unwrap();
    assert_eq!(fs::read(&out).unwrap(), b"geometry bytes");
    assert_eq!(fs::read(out.with_extension("shx")).unwrap(), b"index bytes");
    assert_eq!(
        fs::read(out.with_extension("prj")).unwrap(),
        b"PROJCS[\"UTM 48S\"]"
    );
    let recs = crate::gis::shp::read_dbf_records(&out.with_extension("dbf")).unwrap();
    let k = erodibility(
        &soil(20.0, 50.0, 30.0, None, 3.44, 2, 4),
        KMethod::Nomograph,
    );
    assert_eq!(recs[1]["ID"], json!("B"));
    assert!((recs[1]["K_US"].as_f64().unwrap() - k.k_us).abs() < 1e-6);
    assert!((recs[1]["K_SI"].as_f64().unwrap() - k.k_si).abs() < 1e-6);
}
