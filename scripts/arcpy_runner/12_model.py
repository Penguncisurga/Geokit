# --- model validate (PR 1b): this runner only measures; ratios, curves and the report are Rust's ---

MV_RULE_RASTER = (
    "Raster class map: class area = cells x cell area; an event point counts in the cell that holds it; "
    "event polygons and --aoi count by cell centre on the class grid."
)
MV_RULE_POLYGON = (
    "Polygon class map: planar polygon areas (clipped to --aoi); an event point counts in the class "
    "polygon that contains it; an event polygon counts by its exact overlap with each class."
)
MV_VECTOR_EXTS = (".shp", ".geojson", ".json")


def _mv_text(value):
    """A class attribute as text, whole numbers without decimals (as the native reader does)."""
    if value is None:
        return ""
    if isinstance(value, float) and value.is_integer() and abs(value) < 1e15:
        return str(int(value))
    return str(value).strip()


def _mv_sr(path, label):
    sr = arcpy.Describe(path).spatialReference
    if sr is None or sr.type != "Projected" or abs(float(sr.metersPerUnit) - 1.0) > 1e-6:
        raise ValueError(
            f"{label} {path} must be in a projected CRS in metres "
            f"(got {getattr(sr, 'name', 'unknown')}). Reproject it first."
        )
    return sr


def _mv_same_sr(path, sr, label):
    other = _mv_sr(path, label)
    same = (other.factoryCode == sr.factoryCode) if (other.factoryCode and sr.factoryCode) else (other.name == sr.name)
    if not same:
        raise ValueError(
            f"{label} is in {other.name} but the class map is in {sr.name}. "
            "Reproject one with `geokit gp project`."
        )


def _mv_check_field(fc, field, label):
    if field and not [f for f in arcpy.ListFields(fc) if f.name.lower() == field.lower()]:
        raise ValueError(f"Field '{field}' not found in {label} {fc}.")


def _mv_inventory(p, gdb):
    """Inventory after --inventory-where, as (mode, feature class, feature count): "point" and
    "centroid" give points; "area" gives the dissolved event polygons."""
    inv = p["inventory"]
    shape = arcpy.Describe(inv).shapeType
    if shape not in ("Point", "Polygon"):
        raise ValueError(f"The inventory must hold points or polygons (got {shape}).")
    mode = p.get("inventory_mode")
    if shape == "Point" and mode:
        raise ValueError("--inventory-mode is for a polygon inventory; the inventory holds points.")
    where = p.get("inventory_where") or ""
    layer = "gk_mv_inventory"
    if arcpy.Exists(layer):
        arcpy.management.Delete(layer)
    try:
        arcpy.management.MakeFeatureLayer(inv, layer, where)
        count = int(arcpy.management.GetCount(layer).getOutput(0))
    except arcpy.ExecuteError as exc:
        raise ValueError(f"Invalid --inventory-where for {inv}: {exc}") from exc
    if count == 0:
        raise ValueError(
            f"No inventory feature matches --inventory-where \"{where}\"." if where
            else f"The inventory {inv} is empty; validation needs events.")
    _mv_check_field(layer, p.get("id_field"), "the inventory")
    if shape == "Point":
        return "point", layer, count
    if mode == "centroid":
        pts = os.path.join(gdb, "inv_centroids")
        arcpy.management.FeatureToPoint(layer, pts, "CENTROID")
        return "centroid", pts, count
    diss = os.path.join(gdb, "inv_dissolved")
    arcpy.management.Dissolve(layer, diss)
    return "area", diss, count


def _mv_events(fc, id_field):
    """[(name, x, y)] of a point feature class; names from --id-field, otherwise #n."""
    fields = ["SHAPE@XY"] + ([id_field] if id_field else [])
    out = []
    with arcpy.da.SearchCursor(fc, fields) as cur:
        for i, row in enumerate(cur):
            if row[0] is None or row[0][0] is None:
                continue
            name = _mv_text(row[1]) if id_field else ""
            out.append((name or f"#{i + 1}", float(row[0][0]), float(row[0][1])))
    return out


def _mv_union(fc):
    """All shapes of a polygon feature class as one geometry (None when empty)."""
    geom = None
    with arcpy.da.SearchCursor(fc, ["SHAPE@"]) as cur:
        for (g,) in cur:
            if g is not None:
                geom = g if geom is None else geom.union(g)
    return geom


def _mv_grid(raster):
    d = arcpy.Describe(raster)
    e = d.extent
    return {"raster": raster, "xmin": e.XMin, "ymax": e.YMax, "ll": arcpy.Point(e.XMin, e.YMin),
            "ncols": int(d.width), "nrows": int(d.height),
            "cw": float(d.meanCellWidth), "ch": float(d.meanCellHeight)}


def _mv_array(raster, g, nodata):
    """Values of `raster` over grid g's window (cells beyond the raster get `nodata`)."""
    return arcpy.RasterToNumPyArray(raster, g["ll"], g["ncols"], g["nrows"], nodata_to_value=nodata)


def _mv_cell(g, x, y):
    col = int(math.floor((x - g["xmin"]) / g["cw"]))
    row = int(math.floor((g["ymax"] - y) / g["ch"]))
    return (row, col) if 0 <= row < g["nrows"] and 0 <= col < g["ncols"] else None


def _mv_mask(features, g, work, name):
    """Cells of grid g whose centre lies in the polygons of `features`."""
    tif = os.path.join(work, name + ".tif")
    oid = arcpy.Describe(features).OIDFieldName
    with arcpy.EnvManager(snapRaster=g["raster"], extent=g["raster"], cellSize=g["raster"]):
        arcpy.conversion.PolygonToRaster(features, oid, tif, "CELL_CENTER", "", g["raster"])
    return _mv_array(tif, g, -1) >= 0


def _mv_valid(raster, g, work, name):
    """Cells of grid g where `raster` has a value (resampled by nearest cell when grids differ)."""
    from arcpy.sa import IsNull, Raster
    tif = os.path.join(work, name + ".tif")
    with arcpy.EnvManager(snapRaster=g["raster"], extent=g["raster"], cellSize=g["raster"]):
        IsNull(Raster(raster)).save(tif)
    return _mv_array(tif, g, 1) == 0


def _mv_tally(keys, weights):
    """{key: summed weight} over parallel arrays (numpy)."""
    import numpy as np
    out = {}
    if keys.size == 0:
        return out
    uniq, inverse = np.unique(keys, return_inverse=True)
    sums = np.bincount(inverse, weights=weights)
    for k, s in zip(uniq.tolist(), sums.tolist()):
        out[k] = out.get(k, 0.0) + s
    return out


def _mv_raster_key(names):
    """Cell value -> class text: the attribute-table field when given, else the value."""
    def key(v):
        if names is None:
            return str(int(v))
        text = names.get(int(v), "")
        if not text:
            raise ValueError(f"Cell value {int(v)} has no text in the class field.")
        return text
    return key


def _mv_raster_classes(p, inv_mode, inv, work):
    import numpy as np
    r = p["input"]
    if not getattr(arcpy.Describe(r), "isInteger", False):
        raise ValueError(f"Class raster {r} must be an integer class raster.")
    names = None
    if p.get("class_field"):
        names = _raster_text_map(r, p["class_field"])
        if names is None:
            raise ValueError(f"Field '{p['class_field']}' not found in the attribute table of {r}.")
    key = _mv_raster_key(names)
    g = _mv_grid(r)
    cell_m2 = g["cw"] * g["ch"]
    valid = _mv_valid(r, g, work, "class_valid")
    vals = _mv_array(r, g, 0)
    inside = _mv_mask(p["aoi"], g, work, "aoi_mask") if p.get("aoi") else np.ones_like(valid)
    use = valid & inside
    area = {}
    for v, a in _mv_tally(vals[use], np.full(int(use.sum()), cell_m2)).items():
        area[key(v)] = area.get(key(v), 0.0) + a
    res = {"outside": [], "nodata": [], "outside_aoi": [], "overlap": [], "extra": {}}
    if inv_mode == "area":
        events = _mv_raster_event_area(inv, g, work, vals, valid, inside, key, res)
    else:
        events = _mv_raster_event_points(p, inv, g, vals, valid, inside, key, res)
    res["classes"] = [{"key": k, "area_m2": area.get(k, 0.0), "events": events.get(k, 0.0)}
                      for k in sorted(set(area) | set(events))]
    res["cover"] = ("raster", r)
    return res


def _mv_raster_event_points(p, inv, g, vals, valid, inside, key, res):
    events = {}
    for name, x, y in _mv_events(inv, p.get("id_field")):
        rc = _mv_cell(g, x, y)
        item = {"event": name, "x": x, "y": y}
        if rc is None:
            res["outside"].append(item)
        elif not valid[rc]:
            res["nodata"].append(item)
        elif not inside[rc]:
            res["outside_aoi"].append(item)
        else:
            k = key(vals[rc])
            events[k] = events.get(k, 0.0) + 1.0
    return events


def _mv_raster_event_area(inv, g, work, vals, valid, inside, key, res):
    import numpy as np
    cell_m2 = g["cw"] * g["ch"]
    ev = _mv_mask(inv, g, work, "inv_mask")
    hit = ev & valid & inside
    events = {}
    for v, a in _mv_tally(vals[hit], np.full(int(hit.sum()), cell_m2)).items():
        events[key(v)] = events.get(key(v), 0.0) + a
    res["extra"] = {
        "event_area_total_ha": _mv_union(inv).area / 1e4,
        "event_area_on_nodata_ha": int((ev & ~valid).sum()) * cell_m2 / 1e4,
        "event_area_outside_aoi_ha": int((ev & valid & ~inside).sum()) * cell_m2 / 1e4,
    }
    return events


def _mv_class_polygons(p, gdb):
    """(class feature class clipped to --aoi, [(key, geometry, extent tuple)])."""
    classes, field = p["input"], p.get("class_field")
    if not field:
        raise ValueError("--class-field is required for a polygon class map.")
    _mv_check_field(classes, field, "the class map")
    if p.get("aoi"):
        clipped = os.path.join(gdb, "classes_aoi")
        arcpy.analysis.Clip(classes, p["aoi"], clipped)
        classes = clipped
    polys = []
    with arcpy.da.SearchCursor(classes, [field, "SHAPE@"]) as cur:
        for i, (v, geom) in enumerate(cur):
            if geom is None:
                continue
            k = _mv_text(v)
            if not k:
                raise ValueError(f"Polygon {i + 1} of {classes} has no value in '{field}'.")
            e = geom.extent
            polys.append((k, geom, (e.XMin, e.YMin, e.XMax, e.YMax)))
    return classes, polys


def _mv_polygon_classes(p, inv_mode, inv, gdb, sr):
    classes, polys = _mv_class_polygons(p, gdb)
    area = {}
    for k, geom, _ in polys:
        area[k] = area.get(k, 0.0) + geom.area
    res = {"outside": [], "nodata": [], "outside_aoi": [], "overlap": [], "extra": {}}
    if inv_mode == "area":
        events = _mv_polygon_event_area(classes, polys, inv, gdb, res)
    else:
        events = _mv_polygon_event_points(p, polys, inv, sr, res)
    res["classes"] = [{"key": k, "area_m2": area.get(k, 0.0), "events": events.get(k, 0.0)}
                      for k in sorted(set(area) | set(events))]
    res["cover"] = ("polygon", classes)
    return res


def _mv_polygon_event_points(p, polys, inv, sr, res):
    aoi = _mv_union(p["aoi"]) if p.get("aoi") else None
    events = {}
    for name, x, y in _mv_events(inv, p.get("id_field")):
        pt = arcpy.PointGeometry(arcpy.Point(x, y), sr)
        hits = [k for k, geom, e in polys
                if e[0] <= x <= e[2] and e[1] <= y <= e[3] and geom.contains(pt)]
        item = {"event": name, "x": x, "y": y}
        if len(hits) == 1:
            events[hits[0]] = events.get(hits[0], 0.0) + 1.0
        elif hits:
            item["classes"] = hits
            res["overlap"].append(item)
        elif aoi is not None and not aoi.contains(pt):
            res["outside_aoi"].append(item)
        else:
            res["outside"].append(item)
    return events


def _mv_polygon_event_area(classes, polys, inv, gdb, res):
    total = sum(geom.area for _, geom, _ in polys)
    dissolved = os.path.join(gdb, "classes_dissolved")
    arcpy.management.Dissolve(classes, dissolved)
    union_area = sum(r[0] for r in arcpy.da.SearchCursor(dissolved, ["SHAPE@AREA"]))
    if total - union_area > 1e-6 * total:
        raise ValueError(
            f"Class polygons overlap by {total - union_area:.2f} m2: event area there would count "
            "in two classes. Fix the overlaps first (`geokit qa`), or use --inventory-mode centroid.")
    inv_geom = _mv_union(inv)
    events = {}
    for k, geom, _ in polys:
        a = geom.intersect(inv_geom, 4).area
        if a > 0:
            events[k] = events.get(k, 0.0) + a
    res["extra"] = {
        "event_area_total_ha": inv_geom.area / 1e4,
        "event_area_not_in_classes_ha": (inv_geom.area - sum(events.values())) / 1e4,
    }
    return events


def _mv_score(p, inv_mode, inv, cover, work):
    """Area and events per --score value on the score grid, where the class map has a class."""
    import numpy as np
    s = p["score"]
    g = _mv_grid(s)
    cell_m2 = g["cw"] * g["ch"]
    use = _mv_valid(s, g, work, "score_valid")
    if cover[0] == "raster":
        use &= _mv_valid(cover[1], g, work, "score_cover")
        if p.get("aoi"):
            use &= _mv_mask(p["aoi"], g, work, "score_aoi")
    else:
        use &= _mv_mask(cover[1], g, work, "score_cover")
    vals = _mv_array(s, g, 0).astype("float64")
    area = _mv_tally(vals[use], np.full(int(use.sum()), cell_m2))
    left_out = 0
    if inv_mode == "area":
        hit = use & _mv_mask(inv, g, work, "score_inv")
        events = _mv_tally(vals[hit], np.full(int(hit.sum()), cell_m2))
    else:
        events = {}
        for _, x, y in _mv_events(inv, None):
            rc = _mv_cell(g, x, y)
            if rc is None or not use[rc]:
                left_out += 1
                continue
            events[float(vals[rc])] = events.get(float(vals[rc]), 0.0) + 1.0
    steps = [{"value": v, "area_m2": a, "events": events.get(v, 0.0)} for v, a in area.items()]
    return steps, left_out


def _mv_tabulate(p):
    work = p["work_dir"]
    gdb = arcpy.management.CreateFileGDB(work, "mv.gdb").getOutput(0)
    is_raster = not p["input"].lower().endswith(MV_VECTOR_EXTS)
    if is_raster or p.get("score"):
        checkout_spatial_analyst()
    sr = _mv_sr(p["input"], "Class map")
    for key, label in (("inventory", "The inventory"), ("aoi", "--aoi"), ("score", "--score")):
        if p.get(key):
            _mv_same_sr(p[key], sr, label)
    inv_mode, inv, count = _mv_inventory(p, gdb)
    if is_raster:
        res = _mv_raster_classes(p, inv_mode, inv, work)
    else:
        res = _mv_polygon_classes(p, inv_mode, inv, gdb, sr)
    cover = res.pop("cover")
    if p.get("score"):
        res["score_values"], left_out = _mv_score(p, inv_mode, inv, cover, work)
        if inv_mode != "area":
            res["extra"]["score_events_left_out"] = left_out
    epsg = getattr(sr, "factoryCode", 0) or 0
    res.update({
        "crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
        "class_kind": "raster" if is_raster else "polygon",
        "inventory_kind": "point" if inv_mode == "point" else "polygon",
        "by_area": inv_mode == "area",
        "rule": MV_RULE_RASTER if is_raster else MV_RULE_POLYGON,
        "events_total": count,
    })
    return res


def cmd_model_validate_tabulate(payload):
    """model validate on ArcGIS Pro: area and events per class key (and per --score value)."""
    try:
        result = _mv_tabulate(payload)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Tabulated {len(result['classes'])} classes for model validate")
    return 0


OV_NODATA = -3.4028235e38
OV_DECIMALS = 9


def _ov_ranges(np, vals, rules):
    """Score per cell from range rules [lo, hi, hi_inclusive, score] (lo <= v < hi, or <= hi when
    hi_inclusive); NaN where the cell has no value or no rule matches. Same rule as Rust."""
    out = np.full(vals.shape, np.nan)
    have = ~np.isnan(vals)
    for lo, hi, hi_inc, score in rules:
        m = have & np.isnan(out)
        if lo is not None:
            m &= vals >= lo
        if hi is not None:
            m &= (vals <= hi) if hi_inc else (vals < hi)
        out[m] = score
    return out


def _ov_values(np, vals, rules):
    """Score per cell from value rules [value, score] (exact match); NaN elsewhere."""
    out = np.full(vals.shape, np.nan)
    for value, score in rules:
        out[vals == value] = score
    return out


def _ov_total(np, scores, weights):
    """Weighted sum rounded to OV_DECIMALS (removes binary rounding error before classing); NaN
    where any criterion has no score."""
    total = np.zeros(scores[0].shape)
    for s, w in zip(scores, weights):
        total = total + s * w
    return np.round(total, OV_DECIMALS)


def _ov_classify(np, total, classes):
    """Class code per cell from [lo, hi, hi_inclusive, code] (lo <= s < hi, the top class may
    include hi); 0 where no class matches, -1 where the total is NaN."""
    out = np.where(np.isnan(total), -1, 0).astype(np.int32)
    have = ~np.isnan(total)
    for lo, hi, hi_inc, code in classes:
        m = have & (out == 0) & (total >= lo)
        if hi is not None:
            m &= (total <= hi) if hi_inc else (total < hi)
        out[m] = code
    return out


def _ov_count_values(np, vals, mask, limit=20):
    """[[value text, cells]] of `vals` under `mask`, most cells first, at most `limit`."""
    if not mask.any():
        return []
    uniq, counts = np.unique(vals[mask], return_counts=True)
    pairs = sorted(zip(uniq.tolist(), counts.tolist()), key=lambda p: -p[1])
    return [[_mv_text(v), int(c)] for v, c in pairs[:limit]]


def _ov_feature_raster(fc, g, work, name):
    """OID of the polygon holding each cell centre (-1 outside). Polygons that overlap on a cell
    centre are refused, because the cell would silently take one of them."""
    shape = getattr(arcpy.Describe(fc), "shapeType", "")
    if shape != "Polygon":
        raise ValueError(f"{fc} must be a polygon layer (got {shape or 'no geometry'}).")
    over = os.path.join(arcpy.env.scratchGDB, f"gk_ov_{name}_overlap")
    if arcpy.Exists(over):
        arcpy.management.Delete(over)
    arcpy.analysis.CountOverlappingFeatures(fc, over, 2)
    if int(arcpy.management.GetCount(over).getOutput(0)) > 0:
        cells = int(_mv_mask(over, g, work, f"{name}_overlap").sum())
        if cells > 0:
            raise ValueError(f"Polygons of {fc} overlap on {cells} cell centres; dissolve or fix them first.")
    tif = os.path.join(work, name + "_oid.tif")
    oid = arcpy.Describe(fc).OIDFieldName
    with arcpy.EnvManager(snapRaster=g["raster"], extent=g["raster"], cellSize=g["raster"]):
        arcpy.conversion.PolygonToRaster(fc, oid, tif, "CELL_CENTER", "", g["raster"])
    return _mv_array(tif, g, -1)


def _ov_feature_values(fc, field):
    """{OID: value} of `field`, and whether it is a text field."""
    f = [x for x in arcpy.ListFields(fc) if x.name.lower() == str(field).lower()]
    if not f:
        raise ValueError(f"Field '{field}' not found in {fc}.")
    text = f[0].type in ("String", "GUID")
    with arcpy.da.SearchCursor(fc, ["OID@", f[0].name]) as cur:
        return {int(o): v for o, v in cur}, text


def _ov_feature_scores(np, c, values, text):
    """{OID: score or None} of a polygon criterion."""
    rules = c["rules"]
    if c["kind"] == "value":
        if any(isinstance(v, str) != text for v, _ in rules):
            kind = "text" if text else "numeric"
            raise ValueError(
                f"Criterion '{c['name']}': field '{c['field']}' is {kind}; write the score values as {kind}."
            )
        table = {v: s for v, s in rules}
        key = _mv_text if text else float
        return {o: (None if v is None else table.get(key(v))) for o, v in values.items()}
    if text:
        raise ValueError(f"Criterion '{c['name']}': range scores need a numeric field; '{c['field']}' is text.")
    oids = list(values.keys())
    arr = np.array([np.nan if values[o] is None else float(values[o]) for o in oids])
    sc = _ov_ranges(np, arr, rules)
    return {o: (None if math.isnan(s) else float(s)) for o, s in zip(oids, sc.tolist())}


def _ov_polygon_scores(np, c, g, work, i, inside):
    """Score per cell of a polygon criterion, the cells it covers, and the values without a score
    on grid cells (cells where the grid raster has NoData are not looked at)."""
    oids = _ov_feature_raster(c["polygon"], g, work, f"c{i}")
    oids = np.where(inside, oids, -1)
    values, text = _ov_feature_values(c["polygon"], c["field"])
    per = _ov_feature_scores(np, c, values, text)
    score = np.full(oids.shape, np.nan)
    unmatched = {}
    for o in np.unique(oids[oids >= 0]).tolist():
        cells = oids == o
        s = per.get(int(o))
        if s is None:
            v = values.get(int(o))
            label = "(empty)" if v is None else _mv_text(v)
            unmatched[label] = unmatched.get(label, 0) + int(cells.sum())
        else:
            score[cells] = s
    pairs = sorted(unmatched.items(), key=lambda p: -p[1])[:20]
    return score, oids >= 0, [[k, n] for k, n in pairs]


def _ov_raster_scores(np, c, g, work, i, inside):
    """Score per cell of a raster criterion (nearest cell on the grid), the cells with a value,
    and the values without a score on grid cells."""
    from arcpy.sa import Float, Raster
    tif = os.path.join(work, f"c{i}_values.tif")
    with arcpy.EnvManager(snapRaster=g["raster"], extent=g["raster"], cellSize=g["raster"]):
        Float(Raster(c["raster"])).save(tif)
    vals = _mv_array(tif, g, np.nan).astype(np.float64)
    fn = _ov_values if c["kind"] == "value" else _ov_ranges
    score = fn(np, vals, c["rules"])
    have = ~np.isnan(vals)
    return score, have, _ov_count_values(np, vals, inside & have & np.isnan(score))


def _ov_zones(np, p, g, work):
    """Zone text per cell ('' outside every zone)."""
    oids = _ov_feature_raster(p["zones"], g, work, "zones")
    values, _ = _ov_feature_values(p["zones"], p["zone_field"])
    out = np.full(oids.shape, "", dtype=object)
    for o in np.unique(oids[oids >= 0]).tolist():
        out[oids == o] = _mv_text(values.get(int(o))) or "(empty)"
    return out


def _ov_zone_rows(np, zone, inside, valid, cls):
    rows = {}
    for z in sorted(set(zone[inside].tolist())):
        zc = inside & (zone == z)
        k, n = np.unique(cls[zc & valid], return_counts=True)
        rows[z] = {"class_cells": {str(int(a)): int(b) for a, b in zip(k, n)},
                   "nodata_cells": int((zc & ~valid).sum())}
    return rows


def _ov_write(np, arr, g, nodata, path, sr):
    arcpy.NumPyArrayToRaster(arr, g["ll"], g["cw"], g["ch"], nodata).save(path)
    arcpy.management.DefineProjection(path, sr)


def _ov_compute(p):
    import numpy as np
    grid, work = p["grid"], p["work_dir"]
    sr, _, _ = _criteria_grid(grid)
    g = _mv_grid(grid)
    inside = _mv_valid(grid, g, work, "grid_valid")
    scores, crit = [], []
    for i, c in enumerate(p["criteria"]):
        fn = _ov_polygon_scores if c.get("polygon") else _ov_raster_scores
        score, have, unmatched = fn(np, c, g, work, i, inside)
        scores.append(score)
        crit.append({"name": c["name"], "nodata_cells": int((inside & ~have).sum()), "unmatched": unmatched})
    epsg = getattr(sr, "factoryCode", 0) or 0
    result = {"crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
              "cell_w": g["cw"], "cell_h": g["ch"], "grid_cells": int(inside.sum()), "criteria": crit}
    if any(c["unmatched"] for c in crit):
        return result
    total = _ov_total(np, scores, [c["weight"] for c in p["criteria"]])
    total[~inside] = np.nan
    cls = _ov_classify(np, total, p["classes"])
    valid = ~np.isnan(total)
    result["nodata_cells"] = int((inside & ~valid).sum())
    result["out_of_class"] = _ov_count_values(np, total, cls == 0)
    if result["out_of_class"]:
        return result
    if valid.any():
        result["score"] = [float(np.min(total[valid])), float(np.mean(total[valid])), float(np.max(total[valid]))]
    codes, counts = np.unique(cls[valid], return_counts=True)
    result["class_cells"] = {str(int(k)): int(n) for k, n in zip(codes, counts)}
    if p.get("zones"):
        result["zones"] = _ov_zone_rows(np, _ov_zones(np, p, g, work), inside, valid, cls)
    work_out = {"score": os.path.join(work, "overlay_score.tif"), "class": os.path.join(work, "overlay_class.tif")}
    _ov_write(np, np.where(valid, total, OV_NODATA), g, OV_NODATA, work_out["score"], sr)
    _ov_write(np, np.where(valid, cls, 0).astype(np.int32), g, 0, work_out["class"], sr)
    result["work"] = work_out
    return result


def cmd_model_overlay_compute(payload):
    """model overlay on ArcGIS Pro, step 1: criterion scores, weighted sum and classes on the grid
    raster, in the work folder, with the counts GeoKit checks before anything is written."""
    checkout_spatial_analyst()
    try:
        result = _ov_compute(payload)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Overlay of {len(result['criteria'])} criteria on {result['grid_cells']} cells")
    return 0


