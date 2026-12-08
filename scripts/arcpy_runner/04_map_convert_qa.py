def cmd_layout_map_series(payload):
    aprx = arcpy.mp.ArcGISProject(payload["input"])
    target_name = payload.get("layout_name")
    layouts = aprx.listLayouts(target_name) if target_name else aprx.listLayouts()
    lyt = None
    for candidate in layouts:
        ms = getattr(candidate, "mapSeries", None)
        if ms and ms.enabled:
            lyt = candidate
            break
    if lyt is None:
        print("No enabled Map Series found in the specified .aprx layout(s).", file=sys.stderr)
        return 1

    ms = lyt.mapSeries
    out_path = payload["out"]
    fmt = (payload.get("format") or "pdf").lower()
    dpi = int(payload.get("dpi") or 300)
    multi = bool(payload.get("multiple_files", False))

    if fmt == "pdf" and not multi:
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)
        ms.exportToPDF(out_path, page_range_type="ALL", resolution=dpi)
        print(f"OK Exported {ms.pageCount} Map Series page(s) -> {out_path}")
        return 0

    os.makedirs(out_path, exist_ok=True)
    for page_num in range(1, ms.pageCount + 1):
        ms.currentPageNumber = page_num
        page_name = sanitize_gdb_name(str(getattr(ms.pageRow, ms.pageNameField.name, page_num)))
        dst = os.path.join(out_path, f"{page_num:03d}_{page_name}.{fmt}")
        if fmt == "pdf":
            lyt.exportToPDF(dst, resolution=dpi)
        else:
            lyt.exportToPNG(dst, resolution=dpi)
        print(f"[{page_num}/{ms.pageCount}] OK {dst}")
    print(f"Summary: Exported {ms.pageCount} Map Series page(s) -> {out_path}")
    return 0


def cmd_map_add_layer(payload):
    aprx_path = payload["input"]
    aprx = arcpy.mp.ArcGISProject(aprx_path)
    map_name = payload.get("map_name")
    maps = aprx.listMaps(map_name) if map_name else aprx.listMaps()
    if not maps:
        print("No matching map found in .aprx project.", file=sys.stderr)
        return 1
    m = maps[0]
    added = m.addDataFromPath(payload["layer"])
    if payload.get("lyrx"):
        arcpy.management.ApplySymbologyFromLayer(added, payload["lyrx"])
    out_path = payload.get("out")
    if out_path:
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)
        aprx.saveACopy(out_path)
        print(f"OK Added '{added.name}' to map '{m.name}' and saved copy -> {out_path}")
    else:
        aprx.save()
        print(f"OK Added '{added.name}' to map '{m.name}' and saved -> {aprx_path}")
    return 0


def cmd_map_style(payload):
    aprx_path = payload["input"]
    aprx = arcpy.mp.ArcGISProject(aprx_path)
    map_name = payload.get("map_name")
    maps = aprx.listMaps(map_name) if map_name else aprx.listMaps()
    if not maps:
        print("No matching map found in .aprx project.", file=sys.stderr)
        return 1
    m = maps[0]
    target_name = (payload.get("layer") or "").lower()
    lyr = None
    for cand in m.listLayers():
        if cand.name.lower() == target_name or target_name in cand.name.lower():
            lyr = cand
            break
    if lyr is None:
        print(f"Layer '{payload.get('layer')}' not found in map '{m.name}'.", file=sys.stderr)
        return 1

    field = payload.get("field") or ""
    preset = (payload.get("preset") or "hazard").lower()
    transparency = int(payload.get("transparency") or 0)
    no_outline = bool(payload.get("no_outline", True))
    classes_raw = payload.get("classes")

    palettes = {
        "hazard": [[46, 125, 50, 100], [251, 192, 45, 100], [211, 47, 47, 100]],
        "hazard3": [[46, 125, 50, 100], [251, 192, 45, 100], [211, 47, 47, 100]],
        "hazard5": [[27, 94, 32, 100], [102, 187, 106, 100], [253, 216, 53, 100], [251, 140, 0, 100], [198, 40, 40, 100]],
        "blue": [[144, 202, 249, 100], [30, 136, 229, 100], [13, 71, 161, 100]],
        "earth": [[161, 136, 127, 100], [156, 204, 101, 100], [46, 125, 50, 100]],
        "category": [
            [31, 120, 180, 100], [51, 160, 44, 100], [227, 26, 28, 100], [255, 127, 0, 100],
            [106, 61, 154, 100], [177, 89, 40, 100], [166, 206, 227, 100], [178, 223, 138, 100],
            [251, 154, 153, 100], [253, 191, 111, 100], [202, 178, 214, 100], [255, 255, 153, 100],
        ],
    }
    colors = palettes.get(preset, palettes["hazard"])

    sym = lyr.symbology
    sym.updateRenderer("UniqueValueRenderer")
    sym.renderer.fields = [field]

    severity_rank = {
        "sangat rendah": 1, "very low": 1, "aman": 1, "tidak rawan": 1,
        "rendah": 2, "low": 2, "agak rendah": 2,
        "sedang": 3, "medium": 3, "moderate": 3,
        "tinggi": 4, "high": 4, "agak tinggi": 4,
        "sangat tinggi": 5, "very high": 5, "ekstrem": 5,
    }
    custom_order = [c.strip().lower() for c in classes_raw.split(",") if c.strip()] if classes_raw else []

    def _item_rank(it):
        low = str(it.label).strip().lower()
        if custom_order and low in custom_order:
            return (0, custom_order.index(low), low)
        if low in severity_rank:
            return (1, severity_rank[low], low)
        try:
            return (2, float(low), low)
        except ValueError:
            return (3, 0, low)

    for grp in sym.renderer.groups:
        items_sorted = sorted(grp.items, key=_item_rank)
        for idx, item in enumerate(items_sorted):
            rgba = colors[idx % len(colors)]
            item.symbol.color = {"RGB": rgba}
            if no_outline:
                item.symbol.outlineColor = {"RGB": [0, 0, 0, 0]}
                try:
                    item.symbol.outlineWidth = 0
                except Exception:
                    pass
    lyr.symbology = sym
    if transparency > 0:
        lyr.transparency = transparency

    out_path = payload.get("out")
    if out_path:
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)
        aprx.saveACopy(out_path)
        print(f"OK Styled '{lyr.name}' ({preset}, field={field}, transparency={transparency}%) -> {out_path}")
    else:
        aprx.save()
        print(f"OK Styled '{lyr.name}' ({preset}, field={field}, transparency={transparency}%) -> {aprx_path}")
    return 0


def cmd_layout_update(payload):
    aprx_path = payload["input"]
    aprx = arcpy.mp.ArcGISProject(aprx_path)
    layout_name = payload.get("layout_name")
    layouts = aprx.listLayouts(layout_name) if layout_name else aprx.listLayouts()
    if not layouts:
        print("No matching layout found in .aprx project.", file=sys.stderr)
        return 1
    lyt = layouts[0]
    title = payload.get("title")
    subtitle = payload.get("subtitle")
    source = payload.get("source")
    zoom_layer = payload.get("zoom_layer")

    updated = 0
    for el in lyt.listElements("TEXT_ELEMENT"):
        ename = (el.name or "").lower()
        etext = (el.text or "").lower()
        if title and ("title" in ename or "judul" in ename or "title" in etext or "judul" in etext):
            el.text = title
            updated += 1
        elif subtitle and ("subtitle" in ename or "subjudul" in ename or "subtitle" in etext or "subjudul" in etext):
            el.text = subtitle
            updated += 1
        elif source and ("source" in ename or "sumber" in ename or "source" in etext or "sumber" in etext):
            el.text = source
            updated += 1

    if zoom_layer:
        mfs = lyt.listElements("MAPFRAME_ELEMENT")
        if mfs:
            mf = mfs[0]
            target = zoom_layer.lower()
            for cand in mf.map.listLayers():
                if cand.name.lower() == target or target in cand.name.lower():
                    mf.camera.setExtent(mf.getLayerExtent(cand, False, True))
                    break

    out_path = payload.get("out")
    if out_path:
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)
        aprx.saveACopy(out_path)
        print(f"OK Updated layout '{lyt.name}' ({updated} text element(s)) -> {out_path}")
    else:
        aprx.save()
        print(f"OK Updated layout '{lyt.name}' ({updated} text element(s)) -> {aprx_path}")
    return 0


def cmd_xy2shp(payload):
    in_csv = payload["input"]
    out_path = payload["out"]
    x_field = payload.get("x_field") or "lon"
    y_field = payload.get("y_field") or "lat"
    epsg = int(payload.get("epsg") or 4326)
    ensure_output_container(out_path, is_batch=False)
    sr = arcpy.SpatialReference(epsg)
    arcpy.management.XYTableToPoint(in_csv, out_path, x_field, y_field, coordinate_system=sr)
    print(f"OK Created point dataset from CSV ({x_field}, {y_field}, EPSG:{epsg}) -> {out_path}")
    return 0


def cmd_convert(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found to convert.")
        return 0
    fmt = (payload.get("target_format") or "shp").lower()
    out_path = payload["out"]
    is_batch = len(items) > 1 or os.path.isdir(out_path) or not os.path.splitext(out_path)[1]
    if is_batch:
        os.makedirs(out_path, exist_ok=True)
    else:
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)

    failures = 0
    overwrite = _is_overwrite(payload)
    used_dsts = set()
    for idx, src in enumerate(items, 1):
        stem = sanitize_gdb_name(src)
        dst = _unique_output_path(os.path.join(out_path, f"{stem}.{fmt}"), used_dsts) if is_batch else out_path
        err = _check_safe_output(dst, [src], overwrite)
        if err:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {err}", file=sys.stderr)
            continue
        try:
            if fmt == "geojson":
                arcpy.conversion.FeaturesToJSON(src, dst, geoJSON="GEOJSON")
            elif fmt == "shp":
                arcpy.management.CopyFeatures(src, dst)
            elif fmt == "gpkg":
                if not os.path.exists(dst):
                    arcpy.management.CreateSQLiteDatabase(dst, "GEOPACKAGE")
                arcpy.conversion.FeatureClassToFeatureClass(src, dst, stem)
            else:
                raise ValueError(f"Format '{fmt}' via ArcPy not supported; install GDAL/QGIS or use `--engine gdal`.")
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} -> {dst}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} converted, {failures} failed.")
    return 1 if failures else 0


def cmd_qa_check(payload):
    items = collect_datasets(payload["input"], include_rasters=True)
    expected_epsg = payload.get("expected_epsg")
    check_nulls = [f.strip() for f in (payload.get("check_nulls") or "").split(",") if f.strip()]
    check_overlaps = bool(payload.get("check_overlaps", False))

    report = []
    crs_set = set()
    total_issues = 0

    for ds_path, kind in items:
        desc = arcpy.Describe(ds_path)
        sr = getattr(desc, "spatialReference", None)
        epsg = sr.factoryCode if (sr and getattr(sr, "factoryCode", 0)) else None
        crs_name = sr.name if sr else "Unknown"
        crs_set.add(f"{crs_name} ({epsg})")
        issues = []

        if not sr or crs_name == "Unknown":
            issues.append("Missing/Unknown CRS")
        elif expected_epsg and epsg != int(expected_epsg):
            issues.append(f"CRS mismatch: got EPSG:{epsg}, expected EPSG:{expected_epsg}")

        if kind == "vector":
            # Geometry validity check
            try:
                chk_tbl = os.path.join(arcpy.env.scratchGDB, "geokit_qa_geom")
                if arcpy.Exists(chk_tbl):
                    arcpy.management.Delete(chk_tbl)
                arcpy.management.CheckGeometry(ds_path, chk_tbl)
                bad_count = int(arcpy.management.GetCount(chk_tbl)[0])
                if bad_count > 0:
                    issues.append(f"{bad_count} invalid geometry problem(s)")
                arcpy.management.Delete(chk_tbl)
            except Exception as exc:
                issues.append(f"CheckGeometry skipped: {exc}")

            # Required NULL/empty field checks
            if check_nulls:
                existing_fields = {f.name.lower(): f.name for f in arcpy.ListFields(ds_path)}
                for req_f in check_nulls:
                    actual = existing_fields.get(req_f.lower())
                    if not actual:
                        issues.append(f"Missing required field '{req_f}'")
                    else:
                        null_cnt = 0
                        with arcpy.da.SearchCursor(ds_path, [actual]) as cur:
                            for (val,) in cur:
                                if val is None or (isinstance(val, str) and not val.strip()):
                                    null_cnt += 1
                        if null_cnt > 0:
                            issues.append(f"Field '{actual}' has {null_cnt} NULL/empty value(s)")

            # Polygon pairwise overlap check (license-independent via bounding-box prefilter + geometry predicates)
            if check_overlaps and getattr(desc, "shapeType", "") == "Polygon":
                try:
                    polys = []
                    with arcpy.da.SearchCursor(ds_path, ["OID@", "SHAPE@"]) as cur:
                        for oid, geom in cur:
                            if geom is not None and geom.area > 0:
                                ext = geom.extent
                                polys.append((oid, ext.XMin, ext.YMin, ext.XMax, ext.YMax, geom))
                    ov_count = 0
                    n_p = len(polys)
                    for i in range(n_p):
                        _, ax1, ay1, ax2, ay2, ga = polys[i]
                        for j in range(i + 1, n_p):
                            _, bx1, by1, bx2, by2, gb = polys[j]
                            if ax2 <= bx1 or bx2 <= ax1 or ay2 <= by1 or by2 <= ay1:
                                continue
                            if ga.overlaps(gb) or ga.contains(gb) or gb.contains(ga) or ga.equals(gb):
                                ov_count += 1
                    if ov_count > 0:
                        issues.append(f"{ov_count} overlapping polygon pair(s)")
                except Exception as exc:
                    issues.append(f"Overlap check skipped: {exc}")

        total_issues += len(issues)
        report.append({
            "name": os.path.basename(ds_path),
            "path": ds_path,
            "kind": kind,
            "crs": crs_name,
            "epsg": epsg,
            "status": "PASS" if not issues else "WARN",
            "issues": issues,
        })

    mixed_crs = len(crs_set) > 1
    strict = bool(payload.get("strict", False))
    exit_code = 1 if (strict and (total_issues > 0 or mixed_crs)) else 0

    if payload.get("json"):
        print(json.dumps({
            "scope": "technical_dataset_qa",
            "datasets_checked": len(report),
            "unique_crs_count": len(crs_set),
            "mixed_crs_warning": mixed_crs,
            "crs_list": sorted(crs_set),
            "total_issues": total_issues,
            "strict_failed": exit_code != 0,
            "results": report,
        }, indent=2))
        return exit_code

    print(f"Spatial Technical QA Report ({len(report)} dataset(s) checked - CRS/geometry/NULL/overlaps):")
    if mixed_crs:
        print(f"  [WARN] Multiple CRS detected across workspace: {', '.join(sorted(crs_set))}")
    for item in report:
        tag = "[PASS]" if item["status"] == "PASS" else "[WARN]"
        epsg_s = f"EPSG:{item['epsg']}" if item["epsg"] else "No EPSG"
        print(f"  {tag} {item['name']} ({item['crs']} / {epsg_s})")
        for iss in item["issues"]:
            print(f"         - {iss}")
    print(f"Summary: {len(report)} checked, {total_issues} issue(s) found.")
    return exit_code


