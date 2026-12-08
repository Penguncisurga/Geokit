def _esc_html(val):
    s = str(val)
    return (
        s.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace('"', "&quot;")
        .replace("'", "&#39;")
    )


def _find_field_ci(dataset, target):
    for f in arcpy.ListFields(dataset):
        if f.name.lower() == target.lower():
            return f.name
    return None


def _safe_geodesic_ha(geom, is_geo=False):
    if geom is None:
        return 0.0
    try:
        return float(geom.getArea("GEODESIC", "HECTARES"))
    except Exception:
        return _geom_area_m2(geom, is_geo) / 10000.0


def cmd_change(payload):
    t1 = payload["input"]
    t2 = payload["overlay"]
    f1_req = payload["in_field"]
    f2_req = payload.get("join_field") or f1_req
    out_path = payload["out"]
    table_out = payload.get("table")
    as_json = bool(payload.get("json", False))
    overwrite = _is_overwrite(payload)

    err = _check_safe_output(out_path, [t1, t2], overwrite)
    if err:
        print(err, file=sys.stderr)
        return 1
    if table_out:
        err_tbl = _check_safe_output(table_out, [t1, t2], overwrite)
        if err_tbl:
            print(err_tbl, file=sys.stderr)
            return 1

    f1 = _find_field_ci(t1, f1_req)
    if not f1:
        print(f"Field '{f1_req}' not found in T1 dataset: {t1}", file=sys.stderr)
        return 1
    f2 = _find_field_ci(t2, f2_req)
    if not f2:
        print(f"Field '{f2_req}' not found in T2 dataset: {t2}", file=sys.stderr)
        return 1

    ensure_output_container(out_path, is_batch=False)
    tmp_t1 = os.path.join("in_memory", "gk_chg_t1")
    tmp_t2 = os.path.join("in_memory", "gk_chg_t2")
    tmp_inter = os.path.join("in_memory", "gk_chg_inter")

    totals = {}
    try:
        for tmp in (tmp_t1, tmp_t2, tmp_inter):
            if arcpy.Exists(tmp):
                arcpy.management.Delete(tmp)

        arcpy.management.CopyFeatures(t1, tmp_t1)
        arcpy.management.AddField(tmp_t1, "GK_T1", "TEXT", field_length=64)
        with arcpy.da.UpdateCursor(tmp_t1, [f1, "GK_T1"]) as uc:
            for row in uc:
                val = "<NULL>" if row[0] is None or str(row[0]).strip() == "" else str(row[0]).strip()
                row[1] = val[:64]
                uc.updateRow(row)

        arcpy.management.CopyFeatures(t2, tmp_t2)
        arcpy.management.AddField(tmp_t2, "GK_T2", "TEXT", field_length=64)
        with arcpy.da.UpdateCursor(tmp_t2, [f2, "GK_T2"]) as uc:
            for row in uc:
                val = "<NULL>" if row[0] is None or str(row[0]).strip() == "" else str(row[0]).strip()
                row[1] = val[:64]
                uc.updateRow(row)

        arcpy.analysis.Intersect([tmp_t1, tmp_t2], tmp_inter)
        arcpy.management.Dissolve(tmp_inter, out_path, ["GK_T1", "GK_T2"])

        existing = {f.name.upper() for f in arcpy.ListFields(out_path)}
        if "KLAS_T1" not in existing:
            arcpy.management.AddField(out_path, "KLAS_T1", "TEXT", field_length=64)
        if "KLAS_T2" not in existing:
            arcpy.management.AddField(out_path, "KLAS_T2", "TEXT", field_length=64)
        if "PERUBAHAN" not in existing:
            arcpy.management.AddField(out_path, "PERUBAHAN", "TEXT", field_length=128)
        if "AREA_HA" not in existing:
            arcpy.management.AddField(out_path, "AREA_HA", "DOUBLE")

        sr = getattr(arcpy.Describe(out_path), "spatialReference", None)
        is_geo = bool(sr and getattr(sr, "type", "") == "Geographic")

        with arcpy.da.UpdateCursor(
            out_path,
            ["GK_T1", "GK_T2", "KLAS_T1", "KLAS_T2", "PERUBAHAN", "AREA_HA", "SHAPE@"],
        ) as uc:
            for row in uc:
                c1 = str(row[0]) if row[0] is not None else "<NULL>"
                c2 = str(row[1]) if row[1] is not None else "<NULL>"
                ha = _safe_geodesic_ha(row[6], is_geo)
                label = f"{c1} -> {c2}" if c1 != c2 else f"{c1} (Tetap)"
                row[2] = c1[:64]
                row[3] = c2[:64]
                row[4] = label[:128]
                row[5] = ha
                uc.updateRow(row)
                totals[(c1, c2)] = totals.get((c1, c2), 0.0) + ha

        try:
            arcpy.management.DeleteField(out_path, ["GK_T1", "GK_T2"])
        except Exception:
            pass
    finally:
        for tmp in (tmp_t1, tmp_t2, tmp_inter):
            if arcpy.Exists(tmp):
                try:
                    arcpy.management.Delete(tmp)
                except Exception:
                    pass

    total_ha = sum(totals.values())
    changed_ha = sum(v for (c1, c2), v in totals.items() if c1 != c2)
    unchanged_ha = total_ha - changed_ha
    rows_sorted = sorted(totals.items(), key=lambda kv: (-kv[1], kv[0][0], kv[0][1]))
    transitions = []
    for (c1, c2), ha in rows_sorted:
        pct = (ha / total_ha * 100.0) if total_ha > 0 else 0.0
        transitions.append({
            "klas_t1": c1,
            "klas_t2": c2,
            "perubahan": f"{c1} -> {c2}" if c1 != c2 else f"{c1} (Tetap)",
            "changed": c1 != c2,
            "area_ha": round(ha, 4),
            "pct": round(pct, 2),
        })

    report = {
        "action": "change",
        "t1": t1,
        "t2": t2,
        "field_t1": f1,
        "field_t2": f2,
        "output": out_path,
        "total_area_ha": round(total_ha, 4),
        "changed_area_ha": round(changed_ha, 4),
        "unchanged_area_ha": round(unchanged_ha, 4),
        "changed_pct": round((changed_ha / total_ha * 100.0) if total_ha > 0 else 0.0, 2),
        "transitions": transitions,
    }

    if table_out:
        t_parent = os.path.dirname(table_out)
        if t_parent:
            os.makedirs(t_parent, exist_ok=True)
        ext = os.path.splitext(table_out)[1].lower()
        if ext == ".json":
            with open(table_out, "w", encoding="utf-8") as fh:
                json.dump(report, fh, indent=2)
        elif ext == ".csv":
            import csv
            with open(table_out, "w", newline="", encoding="utf-8") as fh:
                w = csv.writer(fh)
                w.writerow(["KLAS_T1", "KLAS_T2", "PERUBAHAN", "AREA_HA", "PERSEN"])
                for item in transitions:
                    w.writerow([item["klas_t1"], item["klas_t2"], item["perubahan"], item["area_ha"], item["pct"]])
        elif ext == ".html":
            body_rows = "".join(
                f"<tr><td>{_esc_html(i['klas_t1'])}</td><td>{_esc_html(i['klas_t2'])}</td>"
                f"<td>{_esc_html(i['perubahan'])}</td><td style='text-align:right'>{i['area_ha']:.2f}</td>"
                f"<td style='text-align:right'>{i['pct']:.2f}%</td></tr>"
                for i in transitions
            )
            html_doc = (
                "<!DOCTYPE html><html><head><meta charset='utf-8'>"
                "<title>GeoKit Land Cover Change Matrix</title>"
                "<style>body{font-family:system-ui,sans-serif;max-width:920px;margin:2rem auto;padding:0 1rem;color:#1e293b}"
                "table{border-collapse:collapse;width:100%;margin-top:1rem}th,td{border:1px solid #cbd5e1;padding:6px 10px}"
                "th{background:#f1f5f9;text-align:left}</style></head><body>"
                "<h1>Matriks Perubahan Penutupan Lahan</h1>"
                f"<p>Total: <b>{total_ha:.2f} ha</b> | Berubah: <b>{changed_ha:.2f} ha ({report['changed_pct']:.2f}%)</b> | "
                f"Tetap: <b>{unchanged_ha:.2f} ha</b></p>"
                "<table><thead><tr><th>KLAS_T1</th><th>KLAS_T2</th><th>PERUBAHAN</th><th>AREA_HA</th><th>PERSEN</th></tr></thead>"
                f"<tbody>{body_rows}</tbody></table></body></html>"
            )
            with open(table_out, "w", encoding="utf-8") as fh:
                fh.write(html_doc)
        else:
            lines = [
                "# Matriks Perubahan Penutupan Lahan\n",
                f"- **Total Area:** {total_ha:.2f} ha",
                f"- **Berubah (Changed):** {changed_ha:.2f} ha ({report['changed_pct']:.2f}%)",
                f"- **Tetap (Unchanged):** {unchanged_ha:.2f} ha\n",
                "| KLAS_T1 | KLAS_T2 | PERUBAHAN | AREA_HA | % |",
                "| --- | --- | --- | ---: | ---: |",
            ]
            for item in transitions:
                lines.append(
                    f"| {item['klas_t1']} | {item['klas_t2']} | {item['perubahan']} | {item['area_ha']:.2f} | {item['pct']:.2f}% |"
                )
            with open(table_out, "w", encoding="utf-8") as fh:
                fh.write("\n".join(lines) + "\n")

    if as_json:
        print(json.dumps(report, indent=2))
    else:
        print(f"OK Change detection -> {out_path}")
        print(f"   Total: {total_ha:.2f} ha | Changed: {changed_ha:.2f} ha ({report['changed_pct']:.2f}%) | Unchanged: {unchanged_ha:.2f} ha")
        for item in transitions[:15]:
            print(f"   - {item['perubahan']}: {item['area_ha']:.2f} ha ({item['pct']:.2f}%)")
        if table_out:
            print(f"   Table matrix -> {table_out}")
    return 0


def _parse_damage_ratios(raw):
    ratios = {}
    if not raw:
        return ratios
    for tok in str(raw).split(","):
        tok = tok.strip()
        if not tok or "=" not in tok:
            continue
        k, v = tok.split("=", 1)
        try:
            ratios[k.strip().lower()] = max(0.0, min(1.0, float(v.strip())))
        except Exception:
            pass
    return ratios


def _format_level_tag(level_m):
    s = ("%.3f" % float(level_m)).rstrip("0").rstrip(".")
    return s.replace("-", "neg").replace(".", "_") + "m"


def _raster_text_map(raster, field):
    """Pixel value -> text of `field` in the raster attribute table, or None when the table has
    no such field (the pixel value is then the text)."""
    try:
        names = {f.name.lower(): f.name for f in arcpy.ListFields(raster)}
    except (RuntimeError, OSError):
        return None
    real = names.get(str(field).lower())
    if real is None or "value" not in names:
        return None
    out = {}
    with arcpy.da.SearchCursor(raster, [names["value"], real]) as cur:
        for v, t in cur:
            out[int(v)] = "" if t is None else str(t).strip()
    return out


def _raster_cell_count(raster):
    """Cells with a value, from the attribute table's Count, or None without a table."""
    try:
        names = {f.name.lower(): f.name for f in arcpy.ListFields(raster)}
    except (RuntimeError, OSError):
        return None
    if "count" not in names:
        return None
    with arcpy.da.SearchCursor(raster, [names["count"]]) as cur:
        return int(sum(int(r[0] or 0) for r in cur))


def _hsg_grid(hsg, hsg_field, work, cell_w):
    """Soil groups on the land-cover grid (the caller sets snap, extent and CRS): polygons are
    rasterized on `hsg_field`. Returns (raster path, value -> text map or None)."""
    d = arcpy.Describe(hsg)
    if d.dataType in ("ShapeFile", "FeatureClass", "FeatureLayer"):
        if not hsg_field:
            raise ValueError("--hsg-layer is a polygon layer: pass --hsg-field.")
        if hsg_field.lower() not in {f.name.lower() for f in arcpy.ListFields(hsg)}:
            raise ValueError(f"Field '{hsg_field}' not found in {hsg}.")
        out = os.path.join(work, "hsg.tif")
        arcpy.conversion.PolygonToRaster(hsg, hsg_field, out, "CELL_CENTER", "", cell_w)
        # A text field is carried into the raster table; a numeric one becomes the pixel value.
        return out, _raster_text_map(out, hsg_field)
    if not getattr(d, "isInteger", False):
        raise ValueError(f"Soil-group raster {hsg} must be an integer raster.")
    if hsg_field:
        names = _raster_text_map(hsg, hsg_field)
        if names is None:
            raise ValueError(f"Field '{hsg_field}' not found in the attribute table of {hsg}.")
        return hsg, names
    return hsg, None


def cmd_hydro_cn_tabulate(payload):
    """hydro cn raster mode, step 1: cells per land-cover class x soil group (Combine)."""
    lulc = payload["input"]
    lulc_field = payload.get("lulc_field")
    work = payload["work_dir"]
    checkout_spatial_analyst()
    from arcpy.sa import Combine

    desc = arcpy.Describe(lulc)
    sr = desc.spatialReference
    if sr is None or sr.type != "Projected" or abs(float(sr.metersPerUnit) - 1.0) > 1e-6:
        print(
            f"Land-cover raster {lulc} must be in a projected CRS in metres "
            f"(got {getattr(sr, 'name', 'unknown')}). Reproject it first.",
            file=sys.stderr,
        )
        return 1
    if not getattr(desc, "isInteger", False):
        print(f"Land-cover raster {lulc} must be an integer class raster.", file=sys.stderr)
        return 1
    cell_w, cell_h = float(desc.meanCellWidth), float(desc.meanCellHeight)
    lulc_names = None
    if lulc_field:
        lulc_names = _raster_text_map(lulc, lulc_field)
        if lulc_names is None:
            print(f"Field '{lulc_field}' not found in the attribute table of {lulc}.", file=sys.stderr)
            return 1
    combo_path = os.path.join(work, "combo.tif")
    try:
        with arcpy.EnvManager(snapRaster=lulc, extent=lulc, cellSize=lulc, outputCoordinateSystem=sr):
            hsg_r, hsg_names = _hsg_grid(payload["hsg"], payload.get("hsg_field"), work, cell_w)
            Combine([lulc, hsg_r]).save(combo_path)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1

    fields = [f for f in arcpy.ListFields(combo_path) if f.type != "OID"]
    extra = [f.name for f in fields if f.name.lower() not in ("value", "count", "rowid")]
    if len(extra) < 2:
        print(f"Unexpected Combine table fields: {[f.name for f in fields]}", file=sys.stderr)
        return 1
    combos = []
    with arcpy.da.SearchCursor(combo_path, ["Value", "Count", extra[0], extra[1]]) as cur:
        for value, count, lv, hv in cur:
            lv, hv = int(lv), int(hv)
            cls = lulc_names.get(lv, "") if lulc_names is not None else ""
            hsg_text = hsg_names.get(hv, "") if hsg_names is not None else ""
            combos.append({
                "value": int(value),
                "lulc_class": cls or str(lv),
                "hsg_text": hsg_text or str(hv),
                "count": int(count),
            })
    epsg = getattr(sr, "factoryCode", 0) or 0
    result = {
        "crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
        "cell_w": cell_w,
        "cell_h": cell_h,
        "combo_raster": combo_path,
        "lulc_cells": _raster_cell_count(lulc),
        "combos": combos,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Combined land cover x soil group: {len(combos)} combinations")
    return 0


def cmd_hydro_cn_write(payload):
    """hydro cn raster mode, step 2: CN per cell from the resolved combinations, then runoff Q
    (NEH-630 eq. 10-9/10-11: S = 25400/CN - 254, Ia = ratio*S, Q = (P-Ia)^2/(P-Ia+S) for P > Ia)."""
    combo = payload["combo_raster"]
    mapping = {int(v): float(c) for v, c in payload["cn_map"]}
    rain = float(payload["rain_mm"])
    ratio = float(payload["ia_ratio"])
    cn_out, q_out = payload["cn_out"], payload["q_out"]
    inputs = payload.get("inputs") or []
    overwrite = _is_overwrite(payload)
    for out in (cn_out, q_out):
        err = _check_safe_output(out, inputs, overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
    checkout_spatial_analyst()
    from arcpy.sa import Con, Lookup, SetNull, Square

    arcpy.management.AddField(combo, "GK_CN", "DOUBLE")
    with arcpy.da.UpdateCursor(combo, ["Value", "GK_CN"]) as cur:
        for row in cur:
            v = int(row[0])
            if v not in mapping:
                print(f"Combination {v} has no CN from GeoKit.", file=sys.stderr)
                return 1
            row[1] = mapping[v]
            cur.updateRow(row)
    looked = Lookup(combo, "GK_CN")
    cn_r = SetNull(looked < 0, looked)  # -1 = excluded (cloud)
    s_r = 25400.0 / cn_r - 254.0
    ia_r = s_r * ratio
    q_r = Con(ia_r < rain, Square(rain - ia_r) / (rain - ia_r + s_r), 0.0)
    for r, out in ((cn_r, cn_out), (q_r, q_out)):
        parent = os.path.dirname(out)
        if parent:
            os.makedirs(parent, exist_ok=True)
        if overwrite and arcpy.Exists(out):
            arcpy.management.Delete(out)
        r.save(out)
        print(f"OK Raster -> {out}")
    return 0


