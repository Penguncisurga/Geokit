//! Unit tests of `model_overlay` (kept apart to hold the module under 800 lines).

use super::*;

fn r(lo: Option<f64>, hi: Option<f64>, s: f64) -> (Option<f64>, Option<f64>, f64) {
    (lo, hi, s)
}

#[test]
fn ranges_half_open_top_inclusive() {
    let rules = range_rules(
        &[
            r(Some(8.0), Some(15.0), 2.0),
            r(Some(0.0), Some(8.0), 1.0),
            r(Some(15.0), Some(40.0), 3.0),
        ],
        "t",
    )
    .unwrap();
    assert_eq!(score_of(&rules, 0.0), Some(1.0));
    assert_eq!(score_of(&rules, 8.0), Some(2.0));
    assert_eq!(score_of(&rules, 14.999), Some(2.0));
    assert_eq!(score_of(&rules, 40.0), Some(3.0));
    assert_eq!(score_of(&rules, 40.0001), None);
    assert_eq!(score_of(&rules, -0.1), None);
}

#[test]
fn ranges_refuse_overlap_and_inner_open_ends() {
    assert!(range_rules(
        &[r(Some(0.0), Some(10.0), 1.0), r(Some(8.0), None, 2.0)],
        "t"
    )
    .is_err());
    assert!(range_rules(&[r(Some(0.0), None, 1.0), r(Some(8.0), None, 2.0)], "t").is_err());
    assert!(range_rules(&[r(None, Some(5.0), 1.0), r(None, Some(9.0), 2.0)], "t").is_err());
    assert!(range_rules(&[r(Some(5.0), Some(5.0), 1.0)], "t").is_err());
    assert!(range_rules(&[r(None, None, 1.0)], "t").is_err());
    // A gap is allowed: values in it stop the run.
    let g = range_rules(
        &[r(Some(0.0), Some(8.0), 1.0), r(Some(9.0), Some(15.0), 2.0)],
        "t",
    )
    .unwrap();
    assert_eq!(score_of(&g, 8.5), None);
}

fn pu_classes() -> Vec<Class> {
    class_table(&[
        RawBreak {
            name: "Rendah".into(),
            min: 1.00,
            max: None,
        },
        RawBreak {
            name: "Sedang".into(),
            min: 1.70,
            max: None,
        },
        RawBreak {
            name: "Tinggi".into(),
            min: 2.40,
            max: Some(3.00),
        },
    ])
    .unwrap()
}

#[test]
fn classes_permen_pu_boundaries() {
    let c = pu_classes();
    assert_eq!(class_of(&c, 1.00), Some(0));
    assert_eq!(class_of(&c, 1.695), Some(0));
    assert_eq!(class_of(&c, 1.70), Some(1));
    assert_eq!(class_of(&c, 2.39), Some(1));
    assert_eq!(class_of(&c, 2.40), Some(2));
    assert_eq!(class_of(&c, 3.00), Some(2));
    assert_eq!(class_of(&c, 3.0001), None);
    assert_eq!(class_of(&c, 0.99), None);
}

#[test]
fn binary_rounding_does_not_move_a_boundary() {
    // 0.3*1 + 0.2*2 + 0.15*2 + 0.35*2 = 1.70 exactly in decimal.
    let raw = 0.3 * 1.0 + 0.2 * 2.0 + 0.15 * 2.0 + 0.35 * 2.0;
    assert_eq!(class_of(&pu_classes(), round_score(raw)), Some(1));
}

#[test]
fn classes_refuse_inner_max_and_duplicates() {
    let b = |n: &str, min: f64, max: Option<f64>| RawBreak {
        name: n.into(),
        min,
        max,
    };
    assert!(class_table(&[b("A", 1.0, Some(2.0)), b("B", 2.0, None)]).is_err());
    assert!(class_table(&[b("A", 1.0, None), b("a", 2.0, None)]).is_err());
    assert!(class_table(&[b("A", 1.0, None), b("B", 1.0, None)]).is_err());
}

const CONFIG: &str = r#"
grid = "dem.tif"
[classes]
source = "test"
breaks = [ { name = "Rendah", min = 1.0 }, { name = "Tinggi", min = 2.0, max = 3.0 } ]
[[criterion]]
name = "lereng"
raster = "lereng.tif"
weight = 0.6
weight_source = "test"
scores = [ { min = 0, max = 15, score = 1 }, { min = 15, score = 3 } ]
score_source = "test"
[[criterion]]
name = "geologi"
polygon = "geologi.shp"
field = "FORMASI"
weight = 0.4
weight_source = "test"
scores = [ { value = "Qa", score = 1 }, { value = "Tmb", score = 3 } ]
score_source = "test"
"#;

#[test]
fn parses_config_and_resolves_paths() {
    let plan = parse_plan(CONFIG, Path::new("D:/data")).unwrap();
    assert_eq!(plan.grid, Path::new("D:/data").join("dem.tif"));
    assert_eq!(plan.criteria.len(), 2);
    assert!((plan.weight_sum - 1.0).abs() < 1e-12);
    assert!(matches!(&plan.criteria[1].scores, Scores::Values(v) if v.len() == 2));
}

#[test]
fn refuses_bad_weights_and_missing_sources() {
    let bad_sum = CONFIG.replace("weight = 0.4", "weight = 0.39");
    assert!(parse_plan(&bad_sum, Path::new("."))
        .unwrap_err()
        .to_string()
        .contains("sum to"));
    let ok_sum = CONFIG.replace("weight = 0.4", "weight = 0.4009");
    assert!(parse_plan(&ok_sum, Path::new(".")).is_ok());
    let no_src = CONFIG.replacen("score_source = \"test\"", "score_source = \" \"", 1);
    assert!(parse_plan(&no_src, Path::new(".")).is_err());
    let unknown = CONFIG.replace("grid = \"dem.tif\"", "grid = \"dem.tif\"\nnormalise = true");
    assert!(parse_plan(&unknown, Path::new(".")).is_err());
}

#[test]
fn ahp_weights_match_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let ahp = json!({"cr": 0.0, "cr_max": 0.1, "consistent": true, "weights": [
        {"criterion": "geologi", "weight": 0.25}, {"criterion": "lereng", "weight": 0.75}]});
    fs::write(dir.path().join("ahp.json"), ahp.to_string()).unwrap();
    let cfg = CONFIG
        .replace("weight = 0.6\nweight_source = \"test\"\n", "")
        .replace("weight = 0.4\nweight_source = \"test\"\n", "")
        .replace("[classes]", "[weights]\nahp = \"ahp.json\"\n[classes]");
    let plan = parse_plan(&cfg, dir.path()).unwrap();
    assert_eq!(plan.criteria[0].weight, 0.75);
    assert_eq!(plan.criteria[1].weight, 0.25);
    let bad = json!({"cr": 0.2, "cr_max": 0.1, "consistent": false, "weights": []});
    fs::write(dir.path().join("ahp.json"), bad.to_string()).unwrap();
    assert!(parse_plan(&cfg, dir.path())
        .unwrap_err()
        .to_string()
        .contains("not consistent"));
}
