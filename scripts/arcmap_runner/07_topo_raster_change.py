def cmd_topo_check(payload):
    src = payload["input"]
    out_dir = payload.get("out_dir")
    min_sliver = float(payload.get("min_sliver") or 100.0)
    strict = bool(payload.get("strict", False))
    as_json = bool(payload.get("json", False))

    desc = arcpy.Describe(src)
    shape_type = (getattr(desc, "shapeType", "") or "").lower()
    sr = getattr(desc, "spatialReference", None)
    is_geo = bool(sr and getattr(sr, "type", "") == "Geographic")
    total_features = int(arcpy.GetCount_management(src).getOutput(0))

    if out_dir and not os.path.exists(out_dir):
        os.makedirs(out_dir)

    invalid_count = 0
    try:
        chk_tbl = os.path.join("in_memory", "gk_topo_chk")
        if arcpy.Exists(chk_tbl):
            arcpy.Delete_management(chk_tbl)
        arcpy.CheckGeometry_management(src, chk_tbl)
        invalid_count = int(arcpy.GetCount_management(chk_tbl).getOutput(0))
        arcpy.Delete_management(chk_tbl)
    except Exception:
        invalid_count = 0

    geoms = []
    seen_wkb = set()
    duplicate_count = 0
    sliver_count = 0
    with arcpy.da.SearchCursor(src, ["OID@", "SHAPE@"]) as sc:
        for oid, g in sc:
            if g is None:
                continue
            try:
                sig = str(g.WKB)
            except Exception:
                c = g.centroid
                sig = (round(c.X, 4), round(c.Y, 4), round(g.area, 4), round(g.length, 4))
            if sig in seen_wkb:
                duplicate_count += 1
            else:
                seen_wkb.add(sig)
            if shape_type == "polygon" and _geom_area_m2(g, is_geo) < min_sliver:
                sliver_count += 1
            geoms.append((int(oid), g, g.extent))

    overlap_geoms = []
    gap_geoms = []
    dangle_pts = []
    self_intersections = 0
    exported_files = []

    if shape_type == "polygon":
        n = len(geoms)
        for i in range(n):
            oid_a, ga, ea = geoms[i]
            for j in range(i + 1, n):
                oid_b, gb, eb = geoms[j]
                if ea.XMax <= eb.XMin or ea.XMin >= eb.XMax or ea.YMax <= eb.YMin or ea.YMin >= eb.YMax:
                    continue
                try:
                    inter = ga.intersect(gb, 4)
                    if inter is not None and inter.area > 0:
                        overlap_geoms.append((oid_a, oid_b, inter))
                except Exception:
                    pass

        try:
            diss_fc = os.path.join("in_memory", "gk_topo_diss")
            if arcpy.Exists(diss_fc):
                arcpy.Delete_management(diss_fc)
            arcpy.Dissolve_management(src, diss_fc)
            with arcpy.da.SearchCursor(diss_fc, ["SHAPE@"]) as sc:
                for row in sc:
                    dg = row[0]
                    if dg is None:
                        continue
                    for part in dg:
                        rings = []
                        cur_ring = []
                        for pt in part:
                            if pt is None:
                                if cur_ring:
                                    rings.append(cur_ring)
                                    cur_ring = []
                            else:
                                cur_ring.append(pt)
                        if cur_ring:
                            rings.append(cur_ring)
                        for hole in rings[1:]:
                            if len(hole) >= 4:
                                arr = arcpy.Array(hole)
                                poly_gap = arcpy.Polygon(arr, sr)
                                if poly_gap.area > 0:
                                    gap_geoms.append(poly_gap)
            arcpy.Delete_management(diss_fc)
        except Exception:
            pass

        if out_dir and overlap_geoms:
            ov_path = os.path.join(out_dir, "topo_overlaps.shp")
            if arcpy.Exists(ov_path):
                arcpy.Delete_management(ov_path)
            arcpy.CreateFeatureclass_management(out_dir, "topo_overlaps.shp", "POLYGON", spatial_reference=sr)
            arcpy.AddField_management(ov_path, "OID_A", "LONG")
            arcpy.AddField_management(ov_path, "OID_B", "LONG")
            with arcpy.da.InsertCursor(ov_path, ["SHAPE@", "OID_A", "OID_B"]) as ic:
                for oa, ob, ig in overlap_geoms:
                    ic.insertRow([ig, oa, ob])
            exported_files.append(ov_path)

        if out_dir and gap_geoms:
            gp_path = os.path.join(out_dir, "topo_gaps.shp")
            if arcpy.Exists(gp_path):
                arcpy.Delete_management(gp_path)
            arcpy.CreateFeatureclass_management(out_dir, "topo_gaps.shp", "POLYGON", spatial_reference=sr)
            with arcpy.da.InsertCursor(gp_path, ["SHAPE@"]) as ic:
                for gg in gap_geoms:
                    ic.insertRow([gg])
            exported_files.append(gp_path)

    elif shape_type == "polyline":
        node_counts = {}
        node_coords = {}
        prec = 6 if is_geo else 2
        for _, g, _ in geoms:
            for part in g:
                pts = [p for p in part if p is not None]
                if len(pts) < 2:
                    continue
                for end_pt in (pts[0], pts[-1]):
                    key = (round(end_pt.X, prec), round(end_pt.Y, prec))
                    node_counts[key] = node_counts.get(key, 0) + 1
                    node_coords[key] = end_pt
        for key, cnt in node_counts.items():
            if cnt == 1:
                dangle_pts.append(node_coords[key])

        n = len(geoms)
        for i in range(n):
            _, ga, ea = geoms[i]
            for j in range(i + 1, n):
                _, gb, eb = geoms[j]
                if ea.XMax < eb.XMin or ea.XMin > eb.XMax or ea.YMax < eb.YMin or ea.YMin > eb.YMax:
                    continue
                try:
                    if ga.crosses(gb):
                        self_intersections += 1
                except Exception:
                    pass

        if out_dir and dangle_pts:
            dg_path = os.path.join(out_dir, "topo_dangles.shp")
            if arcpy.Exists(dg_path):
                arcpy.Delete_management(dg_path)
            arcpy.CreateFeatureclass_management(out_dir, "topo_dangles.shp", "POINT", spatial_reference=sr)
            with arcpy.da.InsertCursor(dg_path, ["SHAPE@XY"]) as ic:
                for pt in dangle_pts:
                    ic.insertRow([(pt.X, pt.Y)])
            exported_files.append(dg_path)

    total_errors = (
        invalid_count
        + duplicate_count
        + sliver_count
        + len(overlap_geoms)
        + len(gap_geoms)
        + len(dangle_pts)
        + self_intersections
    )
    report = {
        "dataset": src,
        "shape_type": shape_type,
        "features": total_features,
        "min_sliver_m2": min_sliver,
        "invalid_geometries": invalid_count,
        "duplicate_geometries": duplicate_count,
        "sliver_polygons": sliver_count,
        "overlaps": len(overlap_geoms),
        "interior_gaps": len(gap_geoms),
        "dangles": len(dangle_pts),
        "line_crossings": self_intersections,
        "total_errors": total_errors,
        "exported_error_layers": exported_files,
        "passed": total_errors == 0,
    }
    if as_json:
        print(json.dumps(report, indent=2))
    else:
        status = "PASS" if total_errors == 0 else ("ISSUES (%d)" % total_errors)
        print("Topology Check [%s]: %s (%s, %d features)" % (status, os.path.basename(src), shape_type, total_features))
        print("  Invalid geometries : %d" % invalid_count)
        print("  Duplicate features : %d" % duplicate_count)
        if shape_type == "polygon":
            print("  Overlaps           : %d" % len(overlap_geoms))
            print("  Interior gaps      : %d" % len(gap_geoms))
            print("  Slivers (<%g m2): %d" % (min_sliver, sliver_count))
        elif shape_type == "polyline":
            print("  Dangling nodes     : %d" % len(dangle_pts))
            print("  Line crossings     : %d" % self_intersections)
        for ef in exported_files:
            print("  Exported error shp : %s" % ef)
    return 1 if (strict and total_errors > 0) else 0


def cmd_topo_fix(payload):
    src = payload["input"]
    out_path = payload["out"]
    min_sliver = float(payload.get("min_sliver") or 100.0)
    ensure_output_container(out_path, is_batch=False)
    arcpy.CopyFeatures_management(src, out_path)
    arcpy.RepairGeometry_management(out_path, "DELETE_NULL")
    dups_removed = _delete_duplicates_inplace(out_path)
    desc = arcpy.Describe(out_path)
    slivers_removed = 0
    if (getattr(desc, "shapeType", "") or "").lower() == "polygon" and min_sliver > 0:
        slivers_removed = _eliminate_slivers_inplace(out_path, min_sliver)
    final_cnt = int(arcpy.GetCount_management(out_path).getOutput(0))
    print(
        "OK Topology Fix complete -> %s (repaired geometry, removed %d duplicates, eliminated %d slivers, %d feature(s) remaining)"
        % (out_path, dups_removed, slivers_removed, final_cnt)
    )
    return 0


def cmd_raster_align(payload):
    inputs = payload.get("inputs") or [payload["input"]]
    ref_raster = payload["reference"]
    out_path = payload["out"]
    resamp = (payload.get("resampling") or "BILINEAR").upper()
    if resamp not in ("NEAREST", "BILINEAR", "CUBIC", "MAJORITY"):
        resamp = "BILINEAR"

    ref_desc = arcpy.Describe(ref_raster)
    ref_sr = ref_desc.spatialReference
    cell_x = float(arcpy.GetRasterProperties_management(ref_raster, "CELLSIZEX").getOutput(0))
    cell_y = float(arcpy.GetRasterProperties_management(ref_raster, "CELLSIZEY").getOutput(0))
    cell_str = "%s %s" % (cell_x, cell_y)

    is_batch = len(inputs) > 1 or os.path.isdir(out_path) or not os.path.splitext(out_path)[1]
    if is_batch:
        if not os.path.exists(out_path):
            os.makedirs(out_path)
    else:
        parent = os.path.dirname(out_path)
        if parent and not os.path.exists(parent):
            os.makedirs(parent)

    prev_snap = arcpy.env.snapRaster
    prev_ext = arcpy.env.extent
    prev_cs = arcpy.env.cellSize
    arcpy.env.snapRaster = ref_raster
    arcpy.env.extent = ref_desc.extent
    arcpy.env.cellSize = ref_raster
    try:
        for idx, src in enumerate(inputs, 1):
            if is_batch:
                stem = os.path.splitext(os.path.basename(src))[0]
                dst = os.path.join(out_path, "%s_aligned.tif" % stem)
            else:
                dst = out_path
            arcpy.ProjectRaster_management(src, dst, ref_sr, resamp, cell_str)
            print("[%d/%d] OK   Aligned %s -> %s (%gx%g, %s)" % (idx, len(inputs), os.path.basename(src), dst, cell_x, cell_y, resamp))
    finally:
        arcpy.env.snapRaster = prev_snap
        arcpy.env.extent = prev_ext
        arcpy.env.cellSize = prev_cs
    return 0


def cmd_raster_extract_points(payload):
    pts = payload["points"]
    ras = payload["raster"]
    field_name = payload.get("field") or "RAST_VAL"
    out_path = payload["out"]
    ensure_output_container(out_path, is_batch=False)

    used_sa = False
    try:
        arcpy.CheckOutExtension("Spatial")
        from arcpy.sa import ExtractValuesToPoints

        ExtractValuesToPoints(pts, ras, out_path, "NONE", "VALUE_ONLY")
        used_sa = True
        if field_name.upper() != "RASTERVALU":
            existing = set(f.name.lower() for f in arcpy.ListFields(out_path))
            if field_name.lower() not in existing:
                arcpy.AddField_management(out_path, field_name, "DOUBLE")
            with arcpy.da.UpdateCursor(out_path, ["RASTERVALU", field_name]) as uc:
                for row in uc:
                    row[1] = row[0]
                    uc.updateRow(row)
            arcpy.DeleteField_management(out_path, ["RASTERVALU"])
    except Exception:
        arcpy.CopyFeatures_management(pts, out_path)
        existing = set(f.name.lower() for f in arcpy.ListFields(out_path))
        if field_name.lower() not in existing:
            arcpy.AddField_management(out_path, field_name, "DOUBLE")
        ras_sr = arcpy.Describe(ras).spatialReference
        pts_sr = arcpy.Describe(out_path).spatialReference
        need_proj = bool(ras_sr and pts_sr and ras_sr.factoryCode != pts_sr.factoryCode)
        with arcpy.da.UpdateCursor(out_path, ["SHAPE@", field_name]) as uc:
            for row in uc:
                g = row[0]
                if g is None:
                    continue
                if need_proj:
                    g = g.projectAs(ras_sr)
                pt = g.firstPoint
                try:
                    res = arcpy.GetCellValue_management(ras, "%s %s" % (pt.X, pt.Y)).getOutput(0)
                    row[1] = None if str(res).lower() in ("nodata", "") else float(res)
                except Exception:
                    row[1] = None
                uc.updateRow(row)
    cnt = int(arcpy.GetCount_management(out_path).getOutput(0))
    mode = "Spatial Analyst" if used_sa else "GetCellValue fallback"
    print("OK Extracted raster values (%s, %d points, %s) -> %s" % (field_name, cnt, mode, out_path))
    return 0


def cmd_raster_morphometry(payload):
    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import (
        Con,
        Curvature,
        Fill,
        FlowAccumulation,
        FlowDirection,
        FocalStatistics,
        Ln,
        NbrCircle,
        Raster,
        Slope,
        Tan,
    )

    dem = payload["input"]
    out_dir = payload["out"]
    do_twi = bool(payload.get("twi", True))
    do_tpi = bool(payload.get("tpi", True))
    do_curv = bool(payload.get("curvature", True))
    tpi_rad = max(1, int(payload.get("tpi_radius") or 3))

    if not os.path.exists(out_dir):
        os.makedirs(out_dir)
    stem = os.path.splitext(os.path.basename(dem))[0]
    overwrite = _is_overwrite(payload)
    cell_x = float(arcpy.GetRasterProperties_management(dem, "CELLSIZEX").getOutput(0))

    if do_twi:
        twi_out = os.path.join(out_dir, "%s_twi.tif" % stem)
        err = _check_safe_output(twi_out, [dem], overwrite)
        if err:
            sys.stderr.write(err + "\n")
            return 1
        filled = Fill(dem)
        fdir = FlowDirection(filled)
        facc = FlowAccumulation(fdir)
        sca = (facc + 1.0) * cell_x
        slp_rad = Slope(filled, "DEGREE") * (math.pi / 180.0)
        tan_slp = Con(slp_rad > 0.001, Tan(slp_rad), 0.001)
        twi = Ln(sca / tan_slp)
        twi.save(twi_out)
        print("[OK] TWI       -> %s" % twi_out)

    if do_tpi:
        tpi_out = os.path.join(out_dir, "%s_tpi.tif" % stem)
        err = _check_safe_output(tpi_out, [dem], overwrite)
        if err:
            sys.stderr.write(err + "\n")
            return 1
        focal_mean = FocalStatistics(dem, NbrCircle(tpi_rad, "CELL"), "MEAN", "DATA")
        tpi = Raster(dem) - focal_mean
        tpi.save(tpi_out)
        print("[OK] TPI (r=%d) -> %s" % (tpi_rad, tpi_out))

    if do_curv:
        curv_out = os.path.join(out_dir, "%s_curvature.tif" % stem)
        err = _check_safe_output(curv_out, [dem], overwrite)
        if err:
            sys.stderr.write(err + "\n")
            return 1
        curv = Curvature(dem)
        curv.save(curv_out)
        print("[OK] Curvature -> %s" % curv_out)

    return 0


def cmd_raster_georef(payload):
    src = payload["input"]
    out_path = payload["out"]
    epsg = int(payload["epsg"])
    order = max(1, min(3, int(payload.get("order") or 1)))
    gcps = payload.get("gcps") or []
    if len(gcps) < 3:
        sys.stderr.write("At least 3 GCPs are required for georeferencing.\n")
        return 1

    parent = os.path.dirname(out_path)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)

    desc = arcpy.Describe(src)
    ext = desc.extent
    rows = float(arcpy.GetRasterProperties_management(src, "ROWCOUNT").getOutput(0))
    cols = float(arcpy.GetRasterProperties_management(src, "COLUMNCOUNT").getOutput(0))
    dx = (ext.XMax - ext.XMin) / cols if cols > 0 else 1.0
    dy = (ext.YMax - ext.YMin) / rows if rows > 0 else 1.0

    src_pts = []
    dst_pts = []
    for g in gcps:
        sx = ext.XMin + float(g["pixel_x"]) * dx
        sy = ext.YMax - float(g["pixel_y"]) * dy
        src_pts.append("'%s %s'" % (sx, sy))
        dst_pts.append("'%s %s'" % (g["map_x"], g["map_y"]))

    tx_type = {1: "POLYORDER1", 2: "POLYORDER2", 3: "POLYORDER3"}[order]
    arcpy.Warp_management(src, ";".join(src_pts), ";".join(dst_pts), out_path, tx_type, "BILINEAR")
    arcpy.DefineProjection_management(out_path, arcpy.SpatialReference(epsg))
    print("OK Georeferenced %s (%d GCPs, %s, EPSG:%d) -> %s" % (os.path.basename(src), len(gcps), tx_type, epsg, out_path))
    return 0


def _esc_html(val):
    s = _safe_u(val)
    return (
        s.replace(u"&", u"&amp;")
        .replace(u"<", u"&lt;")
        .replace(u">", u"&gt;")
        .replace(u'"', u"&quot;")
        .replace(u"'", u"&#39;")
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
        sys.stderr.write(err + "\n")
        return 1
    if table_out:
        err_tbl = _check_safe_output(table_out, [t1, t2], overwrite)
        if err_tbl:
            sys.stderr.write(err_tbl + "\n")
            return 1

    f1 = _find_field_ci(t1, f1_req)
    if not f1:
        sys.stderr.write("Field '%s' not found in T1 dataset: %s\n" % (f1_req, t1))
        return 1
    f2 = _find_field_ci(t2, f2_req)
    if not f2:
        sys.stderr.write("Field '%s' not found in T2 dataset: %s\n" % (f2_req, t2))
        return 1

    ensure_output_container(out_path, is_batch=False)
    tmp_t1 = os.path.join("in_memory", "gk_chg_t1")
    tmp_t2 = os.path.join("in_memory", "gk_chg_t2")
    tmp_inter = os.path.join("in_memory", "gk_chg_inter")

    totals = {}
    try:
        for tmp in (tmp_t1, tmp_t2, tmp_inter):
            if arcpy.Exists(tmp):
                arcpy.Delete_management(tmp)

        arcpy.CopyFeatures_management(t1, tmp_t1)
        arcpy.AddField_management(tmp_t1, "GK_T1", "TEXT", "", "", 64)
        with arcpy.da.UpdateCursor(tmp_t1, [f1, "GK_T1"]) as uc:
            for row in uc:
                val = u"<NULL>" if row[0] is None or _safe_u(row[0]).strip() == u"" else _safe_u(row[0]).strip()
                row[1] = val[:64]
                uc.updateRow(row)

        arcpy.CopyFeatures_management(t2, tmp_t2)
        arcpy.AddField_management(tmp_t2, "GK_T2", "TEXT", "", "", 64)
        with arcpy.da.UpdateCursor(tmp_t2, [f2, "GK_T2"]) as uc:
            for row in uc:
                val = u"<NULL>" if row[0] is None or _safe_u(row[0]).strip() == u"" else _safe_u(row[0]).strip()
                row[1] = val[:64]
                uc.updateRow(row)

        arcpy.Intersect_analysis([tmp_t1, tmp_t2], tmp_inter)
        arcpy.Dissolve_management(tmp_inter, out_path, ["GK_T1", "GK_T2"])

        existing = set([f.name.upper() for f in arcpy.ListFields(out_path)])
        if "KLAS_T1" not in existing:
            arcpy.AddField_management(out_path, "KLAS_T1", "TEXT", "", "", 64)
        if "KLAS_T2" not in existing:
            arcpy.AddField_management(out_path, "KLAS_T2", "TEXT", "", "", 64)
        if "PERUBAHAN" not in existing:
            arcpy.AddField_management(out_path, "PERUBAHAN", "TEXT", "", "", 128)
        if "AREA_HA" not in existing:
            arcpy.AddField_management(out_path, "AREA_HA", "DOUBLE")

        sr = getattr(arcpy.Describe(out_path), "spatialReference", None)
        is_geo = bool(sr and getattr(sr, "type", "") == "Geographic")

        with arcpy.da.UpdateCursor(
            out_path,
            ["GK_T1", "GK_T2", "KLAS_T1", "KLAS_T2", "PERUBAHAN", "AREA_HA", "SHAPE@"],
        ) as uc:
            for row in uc:
                c1 = _safe_u(row[0]) if row[0] is not None else u"<NULL>"
                c2 = _safe_u(row[1]) if row[1] is not None else u"<NULL>"
                ha = _safe_geodesic_ha(row[6], is_geo)
                label = (u"%s -> %s" % (c1, c2)) if c1 != c2 else (u"%s (Tetap)" % c1)
                row[2] = c1[:64]
                row[3] = c2[:64]
                row[4] = label[:128]
                row[5] = ha
                uc.updateRow(row)
                totals[(c1, c2)] = totals.get((c1, c2), 0.0) + ha

        try:
            arcpy.DeleteField_management(out_path, ["GK_T1", "GK_T2"])
        except Exception:
            pass
    finally:
        for tmp in (tmp_t1, tmp_t2, tmp_inter):
            if arcpy.Exists(tmp):
                try:
                    arcpy.Delete_management(tmp)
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
            "perubahan": (u"%s -> %s" % (c1, c2)) if c1 != c2 else (u"%s (Tetap)" % c1),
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
        if t_parent and not os.path.exists(t_parent):
            os.makedirs(t_parent)
        ext = os.path.splitext(table_out)[1].lower()
        if ext == ".json":
            with open(table_out, "wb") as fh:
                fh.write(json.dumps(report, indent=2).encode("utf-8"))
        elif ext == ".csv":
            import csv
            with open(table_out, "wb") as fh:
                w = csv.writer(fh)
                w.writerow(["KLAS_T1", "KLAS_T2", "PERUBAHAN", "AREA_HA", "PERSEN"])
                for item in transitions:
                    w.writerow([
                        item["klas_t1"].encode("utf-8"),
                        item["klas_t2"].encode("utf-8"),
                        item["perubahan"].encode("utf-8"),
                        item["area_ha"],
                        item["pct"],
                    ])
        elif ext == ".html":
            body_rows = u"".join(
                u"<tr><td>%s</td><td>%s</td><td>%s</td><td style='text-align:right'>%.2f</td><td style='text-align:right'>%.2f%%</td></tr>"
                % (_esc_html(i["klas_t1"]), _esc_html(i["klas_t2"]), _esc_html(i["perubahan"]), i["area_ha"], i["pct"])
                for i in transitions
            )
            html_doc = (
                u"<!DOCTYPE html><html><head><meta charset='utf-8'>"
                u"<title>GeoKit Land Cover Change Matrix</title>"
                u"<style>body{font-family:system-ui,sans-serif;max-width:920px;margin:2rem auto;padding:0 1rem;color:#1e293b}"
                u"table{border-collapse:collapse;width:100%%;margin-top:1rem}th,td{border:1px solid #cbd5e1;padding:6px 10px}"
                u"th{background:#f1f5f9;text-align:left}</style></head><body>"
                u"<h1>Matriks Perubahan Penutupan Lahan</h1>"
                u"<p>Total: <b>%.2f ha</b> | Berubah: <b>%.2f ha (%.2f%%)</b> | Tetap: <b>%.2f ha</b></p>"
                u"<table><thead><tr><th>KLAS_T1</th><th>KLAS_T2</th><th>PERUBAHAN</th><th>AREA_HA</th><th>PERSEN</th></tr></thead>"
                u"<tbody>%s</tbody></table></body></html>"
                % (total_ha, changed_ha, report["changed_pct"], unchanged_ha, body_rows)
            )
            with open(table_out, "wb") as fh:
                fh.write(html_doc.encode("utf-8"))
        else:
            lines = [
                u"# Matriks Perubahan Penutupan Lahan\n",
                u"- **Total Area:** %.2f ha" % total_ha,
                u"- **Berubah (Changed):** %.2f ha (%.2f%%)" % (changed_ha, report["changed_pct"]),
                u"- **Tetap (Unchanged):** %.2f ha\n" % unchanged_ha,
                u"| KLAS_T1 | KLAS_T2 | PERUBAHAN | AREA_HA | % |",
                u"| --- | --- | --- | ---: | ---: |",
            ]
            for item in transitions:
                lines.append(
                    u"| %s | %s | %s | %.2f | %.2f%% |"
                    % (item["klas_t1"], item["klas_t2"], item["perubahan"], item["area_ha"], item["pct"])
                )
            with open(table_out, "wb") as fh:
                fh.write((u"\n".join(lines) + u"\n").encode("utf-8"))

    if as_json:
        print(json.dumps(report, indent=2))
    else:
        print("OK Change detection -> %s" % out_path)
        print("   Total: %.2f ha | Changed: %.2f ha (%.2f%%) | Unchanged: %.2f ha" % (total_ha, changed_ha, report["changed_pct"], unchanged_ha))
        for item in transitions[:15]:
            print("   - %s: %.2f ha (%.2f%%)" % (item["perubahan"], item["area_ha"], item["pct"]))
        if table_out:
            print("   Table matrix -> %s" % table_out)
    return 0


