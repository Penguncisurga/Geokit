def _parse_damage_ratios(raw):
    ratios = {}
    if not raw:
        return ratios
    for tok in _safe_u(raw).split(u","):
        tok = tok.strip()
        if not tok or u"=" not in tok:
            continue
        k, v = tok.split(u"=", 1)
        try:
            ratios[k.strip().lower()] = max(0.0, min(1.0, float(v.strip())))
        except Exception:
            pass
    return ratios


def _format_level_tag(level_m):
    s = ("%.3f" % float(level_m)).rstrip("0").rstrip(".")
    return s.replace("-", "neg").replace(".", "_") + "m"


FLOOD_METHOD = u"Bathtub, only water connected to --sea (8 neighbours)"
NODATA_DEPTH = -9999.0


def _flood_text(value):
    """Text in both Python 2 (ArcMap) and 3 (ArcGIS Pro)."""
    if value is None:
        return u""
    return value if isinstance(value, type(u"")) else str(value).decode("utf-8")


def _flood_sea_seed(sea, dem_path, work_dir):
    """--sea on the DEM grid: 1 on sea cells, NoData elsewhere (audit T10). Polygons, lines or
    points; a sea cell counts even where the DEM itself has NoData, as SRTM often has offshore."""
    from arcpy.sa import Raster
    seed_tif = os.path.join(work_dir, "sea_seed.tif")
    oid = arcpy.Describe(sea).OIDFieldName
    arcpy.FeatureToRaster_conversion(sea, oid, seed_tif, dem_path)
    # object IDs start at 0 in a shapefile, so NoData is read as -1
    sea_cells = arcpy.RasterToNumPyArray(seed_tif, nodata_to_value=-1) >= 0
    if int(sea_cells.sum()) == 0:
        raise RuntimeError(
            "--sea '%s' does not overlap the DEM: draw the sea, the shoreline or a water point "
            "inside the DEM extent." % sea)
    return Raster(seed_tif), sea_cells


def _flood_depth(dem_r, seed, level):
    """Depth (level - DEM) on cells at or below `level` that are joined to the sea, 8 neighbours."""
    from arcpy.sa import Con, Float, IsNull, RegionGroup, ZonalStatistics
    water = Con(IsNull(seed), Con(dem_r <= level, 1), 1)
    regions = RegionGroup(water, "EIGHT", "WITHIN", "NO_LINK")
    touches_sea = ZonalStatistics(regions, "VALUE", Con(IsNull(seed), 0, 1), "MAXIMUM", "DATA")
    return Con((touches_sea == 1) & (dem_r <= level), Float(level) - dem_r)


def _flood_stats(depth_tif):
    """(flooded cells, mean depth, max depth) of a saved depth raster."""
    arr = arcpy.RasterToNumPyArray(depth_tif, nodata_to_value=NODATA_DEPTH)
    wet = arr[arr > NODATA_DEPTH + 1.0]
    if wet.size == 0:
        return 0, 0.0, 0.0
    return int(wet.size), float(wet.mean()), float(wet.max())


def _flood_edge_mask(no_dem, sea):
    """Cells whose terrain is unknown and that are not sea: DEM NoData (or outside --aoi), with a
    ring of such cells around the raster. Returned with that ring (one cell larger each side)."""
    import numpy
    if no_dem.shape != sea.shape:
        raise RuntimeError("The --sea grid %s does not match the DEM grid %s."
                           % (sea.shape, no_dem.shape))
    return numpy.pad(no_dem & ~sea, 1, mode="constant", constant_values=True)


def _flood_edge(depth, outside, sea):
    """(cells, places) of flooded cells that are not sea but touch `outside` (8 neighbours):
    there the flood may be held back by the edge of the data, not by the terrain (MRRpy idea M1)."""
    import numpy
    wet = (depth > NODATA_DEPTH + 1.0) & ~sea
    rows, cols = wet.shape
    near = numpy.zeros(wet.shape, dtype=bool)
    for dy in (0, 1, 2):
        for dx in (0, 1, 2):
            near |= outside[dy:dy + rows, dx:dx + cols]
    hit = wet & near
    border = numpy.zeros(wet.shape, dtype=bool)
    border[0, :] = border[-1, :] = border[:, 0] = border[:, -1] = True
    places = [name for name, cells in (
        (u"top row", hit[0, :]), (u"bottom row", hit[-1, :]),
        (u"left column", hit[:, 0]), (u"right column", hit[:, -1]),
        (u"DEM NoData or --aoi edge", hit & ~border)) if cells.any()]
    return int(hit.sum()), places


def _flood_polygon(depth_r, tag, poly_shp, level, is_projected):
    """Dissolved flood polygon with LEVEL_M and AREA_HA; returns the summed area in ha."""
    from arcpy.sa import Con, Int, IsNull
    raw_poly = os.path.join("in_memory", "gk_flood_%s" % tag)
    area_ha = 0.0
    try:
        arcpy.RasterToPolygon_conversion(Int(Con(IsNull(depth_r) == 0, 1)), raw_poly, "SIMPLIFY", "VALUE")
        arcpy.Dissolve_management(raw_poly, poly_shp)
        arcpy.AddField_management(poly_shp, "LEVEL_M", "DOUBLE")
        arcpy.AddField_management(poly_shp, "AREA_HA", "DOUBLE")
        with arcpy.da.UpdateCursor(poly_shp, ["SHAPE@", "LEVEL_M", "AREA_HA"]) as cur:
            for row in cur:
                ha = _safe_geodesic_ha(row[0], not is_projected)
                area_ha += ha
                row[1] = level
                row[2] = round(ha, 4)
                cur.updateRow(row)
    finally:
        if arcpy.Exists(raw_poly):
            arcpy.Delete_management(raw_poly)
    return area_ha


def _flood_scenario(ctx, level):
    """One water level: depth raster, optional polygon, area and depth statistics."""
    tag = _format_level_tag(level)
    depth_tif = os.path.join(ctx["out_dir"], "depth_%s.tif" % tag)
    poly_shp = os.path.join(ctx["out_dir"], "flood_%s.shp" % tag)
    depth_r = _flood_depth(ctx["dem_r"], ctx["seed"], level)
    depth_r.save(depth_tif)
    cells, mean_d, max_d = _flood_stats(depth_tif)
    depth = arcpy.RasterToNumPyArray(depth_tif, nodata_to_value=NODATA_DEPTH)
    edge_cells, edge_places = _flood_edge(depth, ctx["outside"], ctx["sea_cells"])
    poly_written, poly_ha = None, None
    if ctx["polygons"] and cells:
        poly_ha = _flood_polygon(depth_r, tag, poly_shp, level, ctx["is_projected"])
        poly_written = poly_shp
    area_ha = cells * ctx["cell_ha"] if ctx["cell_ha"] else poly_ha
    note = None if cells else u"No cell at or below +%.2f m is connected to the sea." % level
    if edge_cells:
        note = (u"+%.2f m: %d flooded cell(s) touch the edge of the data (%s), not the sea; the "
                u"flood may go on beyond the DEM or --aoi there." % (
                    level, edge_cells, u", ".join(edge_places)))
    return {"level_m": level, "depth_raster": depth_tif, "polygon": poly_written,
            "flooded_cells": cells, "area_ha": None if area_ha is None else round(area_ha, 4),
            "mean_depth_m": round(mean_d, 3), "max_depth_m": round(max_d, 3),
            "edge_cells": edge_cells, "edge_places": edge_places, "note": note}


def _flood_num(value):
    return u"-" if value is None else u"%.2f" % value


def _flood_summary_text(ext, dem_path, sea, scenarios):
    if ext == ".json":
        return _flood_text(json.dumps({"dem": dem_path, "sea": sea, "method": FLOOD_METHOD,
                                       "scenarios": scenarios}, indent=2))
    if ext == ".csv":
        lines = [u"level_m,area_ha,mean_depth_m,max_depth_m,flooded_cells,depth_raster,polygon,edge_cells"]
        for s in scenarios:
            lines.append(u"%s,%s,%s,%s,%s,%s,%s,%s" % (
                s["level_m"], u"" if s["area_ha"] is None else s["area_ha"], s["mean_depth_m"],
                s["max_depth_m"], s["flooded_cells"], _flood_text(s["depth_raster"]),
                _flood_text(s["polygon"]), s["edge_cells"]))
        return u"\n".join(lines) + u"\n"
    lines = [u"# Coastal / Rob Flood Inundation Summary", u"",
             u"- Method: %s" % FLOOD_METHOD, u"- Sea: %s" % _flood_text(sea), u"",
             u"| Water Level (m) | Inundated Area (ha) | Mean Depth (m) | Max Depth (m) |",
             u"| ---: | ---: | ---: | ---: |"]
    for s in scenarios:
        lines.append(u"| %.2f | %s | %.2f | %.2f |" % (
            s["level_m"], _flood_num(s["area_ha"]), s["mean_depth_m"], s["max_depth_m"]))
    notes = [s["note"] for s in scenarios if s["note"]]
    if notes:
        lines += [u""] + [u"> " + n for n in notes]
    return u"\n".join(lines) + u"\n"


def _flood_print(report):
    if report["json"]:
        print(json.dumps(dict((k, v) for k, v in report.items() if k != "json"), indent=2))
        return
    print("OK Flood inundation (%d scenario(s)) -> %s" % (len(report["scenarios"]), report["out_dir"]))
    print("   Method: %s" % FLOOD_METHOD)
    for s in report["scenarios"]:
        print("   - +%.2f m: %s ha (mean %.2f m, max %.2f m)" % (
            s["level_m"], _flood_num(s["area_ha"]), s["mean_depth_m"], s["max_depth_m"]))
        if s["note"]:
            print("     Note: %s" % s["note"])
    print("   Summary -> %s" % report["summary"])


def _flood_outputs(payload, levels):
    """Every output path of the run, checked against Safe Mode before anything is written."""
    out_dir = payload["out"]
    paths = []
    for lv in levels:
        tag = _format_level_tag(float(lv))
        paths.append(os.path.join(out_dir, "depth_%s.tif" % tag))
        if bool(payload.get("polygons", True)):
            paths.append(os.path.join(out_dir, "flood_%s.shp" % tag))
    paths.append(payload.get("table") or os.path.join(out_dir, "inundation_summary.md"))
    return paths


def cmd_hydro_flood_inundation(payload):
    """Coastal/rob flood inundation (bathtub) across water levels, counting only water joined to
    the sea given with --sea (audit T10: inland hollows below the level are no longer flooded)."""
    import shutil
    import tempfile
    dem_path, out_dir, sea, aoi = payload["dem"], payload["out"], payload.get("sea"), payload.get("aoi")
    levels = payload.get("levels") or [0.5, 1.0, 1.5]
    if not sea:
        sys.stderr.write("ERROR: --sea is required: a polygon of the sea, the shoreline or a water "
                         "point, so that only water joined to it floods the land.\n")
        return 1
    overwrite = _is_overwrite(payload)
    for path in _flood_outputs(payload, levels):
        err = _check_safe_output(path, [dem_path, aoi, sea], overwrite)
        if err:
            sys.stderr.write(err + "\n")
            return 1
    if not os.path.exists(out_dir):
        os.makedirs(out_dir)
    checkout_spatial_analyst()
    from arcpy.sa import ExtractByMask, IsNull, Raster
    sr = getattr(arcpy.Describe(dem_path), "spatialReference", None)
    is_projected = bool(sr and getattr(sr, "type", "") == "Projected")
    cell_x = float(arcpy.GetRasterProperties_management(dem_path, "CELLSIZEX").getOutput(0))
    cell_y = float(arcpy.GetRasterProperties_management(dem_path, "CELLSIZEY").getOutput(0))
    env_keys = ("snapRaster", "extent", "outputCoordinateSystem")
    saved_env = [getattr(arcpy.env, k, None) for k in env_keys]
    work_dir = tempfile.mkdtemp(prefix="gk_flood_")
    try:
        # the sea is rasterised on the DEM's grid and coordinate system
        arcpy.env.snapRaster, arcpy.env.extent, arcpy.env.outputCoordinateSystem = dem_path, dem_path, sr
        dem_r = Raster(dem_path)
        ctx = {"out_dir": out_dir, "dem_r": ExtractByMask(dem_r, aoi) if aoi else dem_r,
               "is_projected": is_projected,
               "polygons": bool(payload.get("polygons", True)),
               "cell_ha": (cell_x * cell_y) / 10000.0 if is_projected else None}
        ctx["seed"], ctx["sea_cells"] = _flood_sea_seed(sea, dem_path, work_dir)
        no_dem = arcpy.RasterToNumPyArray(IsNull(ctx["dem_r"])) == 1
        ctx["outside"] = _flood_edge_mask(no_dem, ctx["sea_cells"])
        scenarios = [_flood_scenario(ctx, float(lv)) for lv in levels]
    finally:
        for key, value in zip(env_keys, saved_env):
            setattr(arcpy.env, key, value)
        shutil.rmtree(work_dir, ignore_errors=True)
    summary_path = payload.get("table") or os.path.join(out_dir, "inundation_summary.md")
    text = _flood_summary_text(os.path.splitext(summary_path)[1].lower(), dem_path, sea, scenarios)
    with open(summary_path, "wb") as fh:
        fh.write(text.encode("utf-8"))
    _flood_print({"ok": True, "action": "hydro_flood_inundation", "dem": dem_path, "sea": sea,
                  "method": FLOOD_METHOD, "out_dir": out_dir, "summary": summary_path,
                  "scenarios": scenarios, "json": bool(payload.get("json"))})
    return 0


def _exposure_text(val):
    return _safe_u(val)


def _exposure_ratio_check(hazard, haz_field, ratios):
    """With --damage-ratios every hazard class needs a ratio: none is assumed (audit T3).
    Raises before any output is written; returns the ratio keys that match no class."""
    classes = set()
    empty = 0
    with arcpy.da.SearchCursor(hazard, [haz_field]) as cur:
        for row in cur:
            text = _exposure_text(row[0]).strip() if row[0] is not None else u""
            if text:
                classes.add(text)
            else:
                empty += 1
    if empty:
        raise RuntimeError(
            u"%d hazard feature(s) have an empty '%s'. With --damage-ratios every feature needs a "
            u"class: fill or remove them first." % (empty, haz_field))
    missing = sorted(c for c in classes if c.lower() not in ratios)
    if missing:
        example = u",".join(u"%s=<0..1>" % c for c in sorted(classes))
        raise RuntimeError(
            u"--damage-ratios gives no ratio for hazard class(es) %s of '%s'. GeoKit does not assume "
            u"one: list every class, e.g. \"%s\"." % (u", ".join(missing), haz_field, example))
    present = set(c.lower() for c in classes)
    return sorted(k for k in ratios if k not in present)


def _exposure_quantity(geom, qty_unit):
    """Hectares (polygons), kilometres (lines) or 1 (points) of one exposed piece."""
    if qty_unit == "ha":
        return _safe_geodesic_ha(geom, is_geo=True)
    if qty_unit == "km":
        try:
            return float(geom.getLength("GEODESIC", "KILOMETERS")) if geom else 0.0
        except Exception:
            return (float(geom.length) / 1000.0) if geom else 0.0
    return 1.0


def _exposure_add(table, key, base, qty, exp_val, loss):
    row = table.setdefault(key, dict(base, features=0, qty=0.0, exp_value=None, est_loss=None))
    row["features"] += 1
    row["qty"] += qty
    if exp_val is not None:
        row["exp_value"] = (row["exp_value"] or 0.0) + exp_val
    if loss is not None:
        row["est_loss"] = (row["est_loss"] or 0.0) + loss


def _exposure_fields(has_value, ratios):
    """Output fields: EXP_VALUE only with a value; DMG_RATIO and EST_LOSS only with
    --damage-ratios (a shapefile cannot store an empty number, it would read as 0)."""
    names = [("HAZ_CLASS", "TEXT", 64), ("ASSET_CAT", "TEXT", 64), ("EXP_QTY", "DOUBLE", None)]
    if has_value:
        names.append(("EXP_VALUE", "DOUBLE", None))
    if ratios:
        names.append(("DMG_RATIO", "DOUBLE", None))
    if ratios and has_value:
        names.append(("EST_LOSS", "DOUBLE", None))
    return names


def _exposure_update(out_path, names, src, ratios, unit_val, qty_unit):
    """Fill the output fields row by row. `src` = (hazard, asset, value) field names in the
    intersected layer; asset and value may be None. Returns (by_hazard, by_pair)."""
    haz_f, asset_f, val_f = src
    cols = ["SHAPE@"] + list(names) + [haz_f] + [f for f in (asset_f, val_f) if f]
    first = 1 + len(names)
    by_hazard, by_pair = {}, {}
    with arcpy.da.UpdateCursor(out_path, cols) as cur:
        for row in cur:
            h_val = _exposure_text(row[first]).strip() if row[first] is not None else u"Unknown"
            k = first + 1
            a_val = u"All Assets"
            if asset_f:
                a_val = _exposure_text(row[k]).strip() if row[k] is not None else u"Other"
                k += 1
            qty = _exposure_quantity(row[0], qty_unit)
            exp_val = None
            if val_f:
                try:
                    exp_val = float(row[k]) if row[k] is not None else 0.0
                except Exception:
                    exp_val = 0.0
            elif unit_val is not None:
                exp_val = qty * float(unit_val)
            dmg = ratios[h_val.lower()] if ratios else None
            loss = exp_val * dmg if (exp_val is not None and dmg is not None) else None
            values = {"HAZ_CLASS": h_val[:64], "ASSET_CAT": a_val[:64], "EXP_QTY": round(qty, 4),
                      "EXP_VALUE": None if exp_val is None else round(exp_val, 2),
                      "DMG_RATIO": None if dmg is None else round(dmg, 4),
                      "EST_LOSS": None if loss is None else round(loss, 2)}
            for i, name in enumerate(names):
                row[1 + i] = values[name]
            cur.updateRow(row)
            _exposure_add(by_hazard, h_val, {"hazard": h_val}, qty, exp_val, loss)
            _exposure_add(by_pair, (h_val, a_val), {"hazard": h_val, "asset": a_val}, qty, exp_val, loss)
    return by_hazard, by_pair


def _exposure_total(rows, key):
    vals = [r[key] for r in rows if r[key] is not None]
    return round(sum(vals), 2) if vals else None


def _exposure_notes(has_value, ratios, unused):
    notes = []
    if has_value and not ratios:
        notes.append(u"No --damage-ratios given: EXP_VALUE is the value of the exposed assets. No "
                     u"damage is applied and no loss is estimated (DMG_RATIO and EST_LOSS are not written).")
    if ratios and not has_value:
        notes.append(u"--damage-ratios given without --value-field or --unit-value: DMG_RATIO is "
                     u"written, but there is no value to estimate a loss from.")
    if unused:
        notes.append(u"Ratios for classes not in the hazard layer (not used): %s." % u", ".join(unused))
    return notes


def _exposure_report(base, by_hazard, by_pair, ratios, unused, has_value):
    def order(r):
        return (-(r["est_loss"] or 0.0), -(r["exp_value"] or 0.0), -r["qty"], r["hazard"], r.get("asset", u""))

    haz_rows = sorted(by_hazard.values(), key=order)
    pair_rows = sorted(by_pair.values(), key=order)
    report = dict(base)
    report.update({
        "total_features": sum(r["features"] for r in haz_rows),
        "total_qty": round(sum(r["qty"] for r in haz_rows), 4),
        "total_exp_value": _exposure_total(haz_rows, "exp_value"),
        "total_est_loss": _exposure_total(haz_rows, "est_loss"),
        "damage_ratios": dict(ratios) if ratios else None,
        "notes": _exposure_notes(has_value, ratios, unused),
    })
    for r in haz_rows + pair_rows:
        r["qty"] = round(r["qty"], 4)
        for key in ("exp_value", "est_loss"):
            if r[key] is not None:
                r[key] = round(r[key], 2)
    report["by_hazard"] = haz_rows
    report["breakdown"] = pair_rows
    return report


def _exposure_num(v):
    return u"-" if v is None else u"{:,.2f}".format(v)


def _exposure_table_lines(report, ext):
    """Report text for a .csv, .html or Markdown (.md / other) summary table."""
    unit = report["qty_unit"]
    rows = report["breakdown"]
    if ext == ".csv":
        lines = [u"hazard,asset,features,qty_%s,exp_value,est_loss" % unit]
        for r in rows:
            lines.append(u'"%s","%s",%d,%s,%s,%s' % (
                r["hazard"].replace(u'"', u'""'), r["asset"].replace(u'"', u'""'), r["features"], r["qty"],
                u"" if r["exp_value"] is None else r["exp_value"],
                u"" if r["est_loss"] is None else r["est_loss"]))
        return lines
    head = u"Total exposed features: %d | Total (%s): %s | Exposed value: %s | Estimated loss: %s" % (
        report["total_features"], unit, _exposure_num(report["total_qty"]),
        _exposure_num(report["total_exp_value"]), _exposure_num(report["total_est_loss"]))
    if ext == ".html":
        body = u"".join(
            u"<tr><td>%s</td><td>%s</td><td>%d</td><td>%s</td><td>%s</td><td>%s</td></tr>" % (
                _esc_html(r["hazard"]), _esc_html(r["asset"]), r["features"], _exposure_num(r["qty"]),
                _exposure_num(r["exp_value"]), _exposure_num(r["est_loss"]))
            for r in rows)
        notes = u"".join(u"<p><i>%s</i></p>" % _esc_html(n) for n in report["notes"])
        return [
            u"<!doctype html><html><head><meta charset='utf-8'><title>Hazard Exposure Report</title>"
            u"<style>body{font-family:Segoe UI,sans-serif;margin:24px}table{border-collapse:collapse;width:100%}"
            u"th,td{border:1px solid #cbd5e1;padding:6px 10px;text-align:right}th:first-child,td:first-child,"
            u"th:nth-child(2),td:nth-child(2){text-align:left}th{background:#f1f5f9}</style>"
            u"</head><body><h2>Hazard Exposure &amp; Economic Loss Report</h2><p>" + _esc_html(head) + u"</p>"
            + notes + u"<table><thead><tr><th>Hazard Class</th><th>Asset Category</th><th>Features</th>"
            u"<th>Exposed (" + unit + u")</th><th>Exposed Value</th><th>Est. Loss</th></tr></thead>"
            u"<tbody>" + body + u"</tbody></table></body></html>"]
    lines = [u"# Hazard Exposure & Economic Loss Summary", u"", u"- " + head, u""]
    lines += [u"> " + n for n in report["notes"]] + ([u""] if report["notes"] else [])
    lines += [u"| Hazard Class | Asset Category | Features | Exposed (%s) | Exposed Value | Est. Loss |" % unit,
              u"| :--- | :--- | ---: | ---: | ---: | ---: |"]
    for r in rows:
        lines.append(u"| %s | %s | %d | %s | %s | %s |" % (
            r["hazard"], r["asset"], r["features"], _exposure_num(r["qty"]),
            _exposure_num(r["exp_value"]), _exposure_num(r["est_loss"])))
    return lines


def _exposure_write_table(report, table_out):
    t_parent = os.path.dirname(table_out)
    if t_parent and not os.path.exists(t_parent):
        os.makedirs(t_parent)
    ext = os.path.splitext(table_out)[1].lower()
    if ext == ".json":
        text = json.dumps(report, indent=2)
    else:
        text = u"\n".join(_exposure_table_lines(report, ext)) + u"\n"
    if not isinstance(text, type(u"")):
        text = text.decode("utf-8")
    with open(table_out, "wb") as fh:
        fh.write(text.encode("utf-8"))


def _exposure_print(report, table_out):
    unit = report["qty_unit"]
    print("OK Hazard exposure -> %s" % report["out"])
    print("   Exposed features: %d | Total (%s): %.2f | Exposed value: %s | Est. loss: %s" % (
        report["total_features"], unit, report["total_qty"],
        _exposure_num(report["total_exp_value"]), _exposure_num(report["total_est_loss"])))
    for r in report["by_hazard"][:12]:
        print("   - %s: %d features, %.2f %s, value %s, loss %s" % (
            r["hazard"], r["features"], r["qty"], unit, _exposure_num(r["exp_value"]), _exposure_num(r["est_loss"])))
    for n in report["notes"]:
        print("   Note: %s" % n)
    if table_out:
        print("   Report -> %s" % table_out)


def cmd_exposure(payload):
    """Overlay hazard zones with assets (polygons/polylines/points) to quantify exposure & economic loss."""
    hazard = payload["input"]
    assets = payload["overlay"]
    haz_field_req = payload["in_field"]
    asset_field_req = payload.get("join_field")
    val_field_req = payload.get("field")
    unit_val = payload.get("unit_value")
    ratios = _parse_damage_ratios(payload.get("damage_ratios"))
    out_path = payload["out"]
    table_out = payload.get("table")
    as_json = bool(payload.get("json"))

    overwrite = _is_overwrite(payload)
    err = _check_safe_output(out_path, [hazard, assets], overwrite)
    if err:
        sys.stderr.write(err + "\n")
        return 1
    if table_out:
        err = _check_safe_output(table_out, [hazard, assets], overwrite)
        if err:
            sys.stderr.write(err + "\n")
            return 1
    parent = os.path.dirname(out_path)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)

    haz_field = _find_field_ci(hazard, haz_field_req)
    if not haz_field:
        raise RuntimeError("Field '%s' not found in hazard layer '%s'" % (haz_field_req, hazard))
    asset_field = _find_field_ci(assets, asset_field_req) if asset_field_req else None
    if asset_field_req and not asset_field:
        raise RuntimeError("Field '%s' not found in assets layer '%s'" % (asset_field_req, assets))
    val_field = _find_field_ci(assets, val_field_req) if val_field_req else None
    if val_field_req and not val_field:
        raise RuntimeError("Field '%s' not found in assets layer '%s'" % (val_field_req, assets))

    shape_type = (getattr(arcpy.Describe(assets), "shapeType", "Polygon") or "Polygon").lower()
    qty_unit = "ha" if ("poly" in shape_type and "line" not in shape_type) else ("km" if "line" in shape_type else "count")

    unused = _exposure_ratio_check(hazard, haz_field, ratios) if ratios else []
    arcpy.Intersect_analysis([assets, hazard], out_path, "ALL")
    out_fields = dict((f.name.lower(), f.name) for f in arcpy.ListFields(out_path))

    actual_haz = out_fields.get(haz_field.lower())
    if asset_field and haz_field.lower() == asset_field.lower():
        actual_haz = out_fields.get((haz_field + "_1").lower(), actual_haz)
    actual_asset = out_fields.get(asset_field.lower()) if asset_field else None
    actual_val = out_fields.get(val_field.lower()) if val_field else None

    has_value = bool(actual_val) or unit_val is not None
    fields = _exposure_fields(has_value, ratios)
    for fname, ftype, flen in fields:
        if fname.lower() not in out_fields:
            if flen:
                arcpy.AddField_management(out_path, fname, ftype, field_length=flen)
            else:
                arcpy.AddField_management(out_path, fname, ftype)
    by_hazard, by_pair = _exposure_update(
        out_path, [f[0] for f in fields], (actual_haz, actual_asset, actual_val), ratios, unit_val, qty_unit)
    base = {"ok": True, "action": "exposure", "hazard": hazard, "assets": assets, "out": out_path,
            "qty_unit": qty_unit}
    report = _exposure_report(base, by_hazard, by_pair, ratios, unused, has_value)
    if table_out:
        _exposure_write_table(report, table_out)
    if as_json:
        print(json.dumps(report, indent=2))
    else:
        _exposure_print(report, table_out)
    return 0


