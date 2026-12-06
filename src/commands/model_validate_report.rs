//! Text reports of `geokit model validate` (CSV and Markdown), rendered from its JSON payload.

use serde_json::Value;

fn num(v: &Value, digits: usize) -> String {
    v.as_f64()
        .map(|f| format!("{f:.digits$}"))
        .unwrap_or_else(|| "n/a".into())
}

fn by_area(p: &Value) -> bool {
    p["inventory_mode"] == "area"
}

pub(super) fn render_csv(p: &Value) -> String {
    let area = by_area(p);
    let mut s = String::from(if area {
        "CLASS,AREA_HA,AREA_PCT,EVENT_AREA_HA,EVENTS_PCT,RATIO_OF_EFFECTIVENESS,EFFECTIVENESS,CUM_AREA,CUM_EVENTS\n"
    } else {
        "CLASS,AREA_HA,AREA_PCT,EVENTS,EVENTS_PCT,DENSITY_PER_KM2,RATIO_OF_EFFECTIVENESS,EFFECTIVENESS,CUM_AREA,CUM_EVENTS\n"
    });
    for c in p["classes"].as_array().into_iter().flatten() {
        let name = c["class"].as_str().unwrap_or("");
        let name = if name.contains([',', '"']) {
            format!("\"{}\"", name.replace('"', "\"\""))
        } else {
            name.to_string()
        };
        let events = if area {
            format!(
                "{},{}",
                num(&c["event_area_ha"], 4),
                num(&c["events_pct"], 3)
            )
        } else {
            format!(
                "{},{},{}",
                c["events"],
                num(&c["events_pct"], 3),
                num(&c["density_per_km2"], 4)
            )
        };
        s += &format!(
            "{name},{},{},{events},{},{},{},{}\n",
            num(&c["area_ha"], 4),
            num(&c["area_pct"], 3),
            num(&c["ratio_of_effectiveness"], 4),
            c["effectiveness"].as_str().unwrap_or(""),
            num(&c["cum_area"], 4),
            num(&c["cum_events"], 4)
        );
    }
    s
}

fn render_header(p: &Value) -> String {
    let sm = &p["summary"];
    let inp = &p["inputs"];
    let mut s = format!(
        "# Class map validation ({} curve)\n\n- Class map: `{}` ({}{}) · Inventory: `{}` ({}, counted as {}) · CRS: {}\n",
        p["curve"].as_str().unwrap_or(""),
        inp["class_map"].as_str().unwrap_or(""),
        inp["class_kind"].as_str().unwrap_or(""),
        inp["class_field"]
            .as_str()
            .map(|f| format!(", field `{f}`"))
            .unwrap_or_default(),
        inp["inventory"].as_str().unwrap_or(""),
        inp["inventory_kind"].as_str().unwrap_or(""),
        p["inventory_mode"].as_str().unwrap_or(""),
        inp["crs"].as_str().unwrap_or(""),
    );
    s += &match inp["inventory_where"].as_str() {
        Some(w) => format!("- Inventory filter: `{w}`\n"),
        None => format!("- {}\n", inp["inventory_where_note"].as_str().unwrap_or("")),
    };
    if let Some(aoi) = inp["aoi"].as_str() {
        s += &format!("- Study area (--aoi): `{aoi}`\n");
    }
    let placed = if by_area(p) {
        format!(
            "{} ha event area in classes",
            num(&sm["event_area_in_classes_ha"], 4)
        )
    } else {
        format!("{} in classes", sm["events_in_classes"])
    };
    s += &format!(
        "- Expect events in: {} classes · Events: {} total, {placed}, {} outside, {} on NoData, {} outside the AOI, {} in overlapping polygons\n- AUC: {} (random map: 0.5)\n- Counting: {}\n",
        p["expect"].as_str().unwrap_or(""),
        sm["events_total"], sm["events_outside"], sm["events_in_nodata"],
        sm["events_outside_aoi"], sm["events_in_overlap"],
        num(&sm["auc"], 4),
        p["counting_rule"].as_str().unwrap_or(""),
    );
    let event_area: Vec<String> = [
        ("event_area_total_ha", "total"),
        ("event_area_on_nodata_ha", "on NoData (not counted)"),
        ("event_area_outside_aoi_ha", "outside the AOI (not counted)"),
        (
            "event_area_not_in_classes_ha",
            "not in any class (not counted)",
        ),
    ]
    .iter()
    .filter_map(|(k, label)| sm[*k].as_f64().map(|v| format!("{label} {v:.4} ha")))
    .collect();
    if !event_area.is_empty() {
        s += &format!("- Event area: {}\n", event_area.join(", "));
    }
    if let Some(n) = sm["score_events_left_out"].as_u64() {
        s += &format!(
            "- Score curve: {n} events off the scored cells of the class map (not counted)\n"
        );
    }
    s + "\n"
}

fn render_class_table(p: &Value) -> String {
    let area = by_area(p);
    let mut s = String::from(if area {
        "| Class | Area (ha) | Area % | Event area (ha) | Events % | Ratio of effectiveness | | Cum. area | Cum. events |\n|---|---:|---:|---:|---:|---:|---|---:|---:|\n"
    } else {
        "| Class | Area (ha) | Area % | Events | Events % | Per km² | Ratio of effectiveness | | Cum. area | Cum. events |\n|---|---:|---:|---:|---:|---:|---:|---|---:|---:|\n"
    });
    for c in p["classes"].as_array().into_iter().flatten() {
        let events = if area {
            format!(
                "{} | {}",
                num(&c["event_area_ha"], 4),
                num(&c["events_pct"], 2)
            )
        } else {
            format!(
                "{} | {} | {}",
                c["events"],
                num(&c["events_pct"], 2),
                num(&c["density_per_km2"], 3)
            )
        };
        s += &format!(
            "| {} | {} | {} | {events} | {} | {} | {} | {} |\n",
            c["class"].as_str().unwrap_or(""),
            num(&c["area_ha"], 2),
            num(&c["area_pct"], 2),
            num(&c["ratio_of_effectiveness"], 3),
            c["effectiveness"].as_str().unwrap_or(""),
            num(&c["cum_area"], 3),
            num(&c["cum_events"], 3)
        );
    }
    s
}

pub(super) fn render_markdown(p: &Value) -> String {
    let mut s = render_header(p) + &render_class_table(p);
    for (key, title) in [
        ("events_outside", "Events outside every class"),
        (
            "events_in_nodata",
            "Events on NoData cells of the class map (not counted)",
        ),
        (
            "events_outside_aoi",
            "Events outside the study area (not counted)",
        ),
        (
            "events_in_overlap",
            "Events in more than one polygon (not counted)",
        ),
    ] {
        let list = p[key].as_array().cloned().unwrap_or_default();
        if !list.is_empty() {
            let names: Vec<&str> = list.iter().filter_map(|e| e["event"].as_str()).collect();
            s += &format!("\n{title}: {}\n", names.join(", "));
        }
    }
    let sc = &p["score_curve"];
    if !sc.is_null() {
        s += &format!(
            "\n## Score curve (`{}`)\n\n- {} distinct values over {} ha · AUC: {}\n- {}\n",
            sc["raster"].as_str().unwrap_or(""),
            sc["values"],
            num(&sc["area_ha"], 2),
            num(&sc["auc"], 4),
            sc["note"].as_str().unwrap_or("")
        );
    }
    s += &format!(
        "\n{}\n\n{}\n\n{}\n\nSource: {}\n",
        p["curve_note"].as_str().unwrap_or(""),
        p["threshold_note"].as_str().unwrap_or(""),
        p["auc_note"].as_str().unwrap_or(""),
        p["method_source"].as_str().unwrap_or("")
    );
    s
}
