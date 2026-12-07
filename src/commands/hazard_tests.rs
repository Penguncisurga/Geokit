//! Unit tests of `hazard landslide` (kept apart to hold the module under 800 lines).

use super::*;
use crate::commands::model_overlay::{class_of, round_score};

/// A config with every indicator of the given aspects, each a polygon scored by a text field.
fn config(aspects: &[&Aspect], zone_type: &str, score: i64) -> String {
    let mut s = format!("grid = \"dem.tif\"\nzone_type = \"{zone_type}\"\n");
    for a in aspects {
        for (name, _) in a.weights {
            s.push_str(&format!(
                "\n[[indicator]]\naspect = \"{}\"\nname = \"{name}\"\npolygon = \"{name}.shp\"\nfield = \"KELAS\"\nscores = [{{ value = \"Rendah\", score = 1 }}, {{ value = \"Tinggi\", score = {score} }}]\nscore_source = \"peta tematik\"\n",
                a.key
            ));
        }
    }
    s
}

fn parse(text: &str, physical_only: bool) -> Result<Landslide> {
    parse_landslide(text, Path::new("."), physical_only)
}

#[test]
fn preset_weights_sum_to_one_and_follow_errata_e1() {
    for a in [&PHYSICAL, &HUMAN] {
        let sum: f64 = a.weights.iter().map(|(_, w)| w).sum();
        assert!((sum - 1.0).abs() < 1e-12, "{} sums to {sum}", a.key);
    }
    let veg = PHYSICAL
        .weights
        .iter()
        .find(|(k, _)| *k == "vegetasi")
        .unwrap();
    assert_eq!(veg.1, 0.10);
}

#[test]
fn full_config_gives_three_plans_with_halved_combined_weights() {
    let l = parse(&config(&[&PHYSICAL, &HUMAN], "b", 3), false).unwrap();
    assert_eq!(l.zone_type, "B");
    let keys: Vec<&str> = l.plans.iter().map(|p| p.key).collect();
    assert_eq!(keys, ["fisik_alami", "aktivitas_manusia", "gabungan"]);
    assert_eq!(l.plans[0].plan.criteria.len(), 7);
    assert_eq!(l.plans[1].plan.criteria.len(), 7);
    let combined = &l.plans[2].plan;
    assert_eq!(combined.criteria.len(), 14);
    let lereng = combined
        .criteria
        .iter()
        .find(|c| c.name == "kemiringan_lereng")
        .unwrap();
    assert!((lereng.weight - 0.15).abs() < 1e-12);
    assert!(lereng.weight_source.contains("x 1/2"));
    assert!((combined.weight_sum - 1.0).abs() < 1e-12);
    let names: Vec<&str> = combined.classes.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Rendah", "Sedang", "Tinggi"]);
    assert_eq!(combined.classes[0].hi, Some(1.70));
    assert_eq!(combined.classes[2].hi, Some(3.00));
    assert!(combined.classes[2].hi_inclusive);
    assert!(combined.class_source.contains("hal. 36"));
    assert!(l.plans[0].plan.class_source.contains("hal. 26"));
    assert!(l.plans[1].plan.class_source.contains("hal. 27"));
}

/// Hand-computed: physical all 2 except slope 3 -> 2 + 0.30 = 2.30 (Sedang); human all 3 ->
/// 3.00 (Tinggi, top bound included); combined (2.30 + 3.00) / 2 = 2.65 (Tinggi). The combined
/// plan's halved weights give the same 2.65.
#[test]
fn golden_scores_and_classes() {
    let l = parse(&config(&[&PHYSICAL, &HUMAN], "A", 3), false).unwrap();
    let score = |plan: &Plan, s: &dyn Fn(&str) -> f64| {
        round_score(plan.criteria.iter().map(|c| c.weight * s(&c.name)).sum())
    };
    let phys = |n: &str| if n == "kemiringan_lereng" { 3.0 } else { 2.0 };
    let both = |n: &str| {
        if HUMAN.weights.iter().any(|(k, _)| *k == n) {
            3.0
        } else {
            phys(n)
        }
    };
    let p = score(&l.plans[0].plan, &phys);
    let h = score(&l.plans[1].plan, &|_| 3.0);
    let g = score(&l.plans[2].plan, &both);
    assert_eq!((p, h, g), (2.3, 3.0, 2.65));
    let classes = &l.plans[2].plan.classes;
    assert_eq!(class_of(classes, p), Some(1));
    assert_eq!(class_of(classes, h), Some(2));
    assert_eq!(class_of(classes, g), Some(2));
    // the gap between 1.69 and 1.70: 1.695 is Rendah (min <= x < max)
    assert_eq!(class_of(classes, 1.695), Some(0));
    assert_eq!(class_of(classes, 1.0), Some(0));
}

#[test]
fn physical_only_runs_one_plan_and_warns() {
    let l = parse(&config(&[&PHYSICAL], "C", 2), true).unwrap();
    assert_eq!(l.plans.len(), 1);
    assert_eq!(l.plans[0].key, "fisik_alami");
    let a = LandslideArgs {
        config: "longsor.toml".into(),
        out: "hasil".into(),
        physical_only: true,
        zones: None,
        zone_field: None,
        json: true,
        inventory: InventoryFlags::default(),
        live: LiveFlags::default(),
    };
    let s = summary(&l, &a, &[("fisik_alami", json!({ "classes": [] }))]);
    assert!(s["warning"].as_str().unwrap().contains("hal. 36"));
    assert!(render_markdown(&s).contains("WARNING"));
}

#[test]
fn refusals() {
    let err = |text: &str, po: bool| {
        parse(text, po)
            .err()
            .map(|e| format!("{e:#}"))
            .unwrap_or_default()
    };
    // human aspect missing without the flag: refused, with the flag named
    let e = err(&config(&[&PHYSICAL], "A", 3), false);
    assert!(
        e.contains("Missing aktivitas_manusia") && e.contains("--physical-only"),
        "{e}"
    );
    // human indicators with --physical-only
    assert!(err(&config(&[&PHYSICAL, &HUMAN], "A", 3), true).contains("--physical-only"));
    // score outside 1/2/3
    assert!(err(&config(&[&PHYSICAL, &HUMAN], "A", 4), false).contains("hal. 26"));
    // zone type
    assert!(err(&config(&[&PHYSICAL, &HUMAN], "D", 3), false).contains("zone_type"));
    // unknown indicator, wrong aspect, duplicate
    let full = config(&[&PHYSICAL, &HUMAN], "A", 3);
    assert!(
        err(&full.replacen("\"kegempaan\"", "\"gempa\"", 1), false).contains("not an indicator")
    );
    assert!(
        err(&full.replacen("\"fisik_alami\"", "\"fisik\"", 1), false).contains("aspect must be")
    );
    assert!(err(&full.replacen("\"kegempaan\"", "\"vegetasi\"", 1), false).contains("twice"));
    // weights come from the preset only
    let w = full.replacen("score_source", "weight = 0.3\nscore_source", 1);
    assert!(err(&w, false).contains("weight"));
}
