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
    total_features = int(arcpy.management.GetCount(src)[0])

    if out_dir:
        os.makedirs(out_dir, exist_ok=True)

    # 1. Invalid geometries via CheckGeometry
    invalid_count = 0
    try:
        chk_tbl = os.path.join("in_memory", "gk_topo_chk")
        if arcpy.Exists(chk_tbl):
            arcpy.management.Delete(chk_tbl)
        arcpy.management.CheckGeometry(src, chk_tbl)
        invalid_count = int(arcpy.management.GetCount(chk_tbl)[0])
        arcpy.management.Delete(chk_tbl)
    except Exception:
        invalid_count = 0

    # 2. Load geometries
    geoms = []
    seen_wkb = set()
    duplicate_count = 0
    sliver_count = 0
    with arcpy.da.SearchCursor(src, ["OID@", "SHAPE@"]) as sc:
        for oid, g in sc:
            if g is None:
                continue
            try:
                sig = g.WKB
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
        # 3a. Pairwise polygon overlaps (bbox prefiltered)
        n = len(geoms)
        for i in range(n):
            oid_a, ga, ea = geoms[i]
            for j in range(i + 1, n):
                oid_b, gb, eb = geoms[j]
                if ea.XMax <= eb.XMin or ea.XMin >= eb.XMax or ea.YMax <= eb.YMin or ea.YMin >= eb.YMax:
                    continue
                try:
                    inter = ga.intersect(gb, 4)  # 4 = polygon
                    if inter is not None and inter.area > 0:
                        overlap_geoms.append((oid_a, oid_b, inter))
                except Exception:
                    pass

        # 3b. Interior gaps (dissolve all polygons -> inspect interior rings of dissolved parts)
        try:
            diss_fc = os.path.join("in_memory", "gk_topo_diss")
            if arcpy.Exists(diss_fc):
                arcpy.management.Delete(diss_fc)
            arcpy.management.Dissolve(src, diss_fc)
            with arcpy.da.SearchCursor(diss_fc, ["SHAPE@"]) as sc:
                for (dg,) in sc:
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
                        # Rings after index 0 are interior holes (gaps)
                        for hole in rings[1:]:
                            if len(hole) >= 4:
                                arr = arcpy.Array(hole)
                                poly_gap = arcpy.Polygon(arr, sr)
                                if poly_gap.area > 0:
                                    gap_geoms.append(poly_gap)
            arcpy.management.Delete(diss_fc)
        except Exception:
            pass

        if out_dir and overlap_geoms:
            ov_path = os.path.join(out_dir, "topo_overlaps.shp")
            if arcpy.Exists(ov_path):
                arcpy.management.Delete(ov_path)
            arcpy.management.CreateFeatureclass(out_dir, "topo_overlaps.shp", "POLYGON", spatial_reference=sr)
            arcpy.management.AddField(ov_path, "OID_A", "LONG")
            arcpy.management.AddField(ov_path, "OID_B", "LONG")
            with arcpy.da.InsertCursor(ov_path, ["SHAPE@", "OID_A", "OID_B"]) as ic:
                for oa, ob, ig in overlap_geoms:
                    ic.insertRow([ig, oa, ob])
            exported_files.append(ov_path)

        if out_dir and gap_geoms:
            gp_path = os.path.join(out_dir, "topo_gaps.shp")
            if arcpy.Exists(gp_path):
                arcpy.management.Delete(gp_path)
            arcpy.management.CreateFeatureclass(out_dir, "topo_gaps.shp", "POLYGON", spatial_reference=sr)
            with arcpy.da.InsertCursor(gp_path, ["SHAPE@"]) as ic:
                for gg in gap_geoms:
                    ic.insertRow([gg])
            exported_files.append(gp_path)

    elif shape_type == "polyline":
        # 3c. Polyline dangling endpoints (node degree == 1) & crossings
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
                arcpy.management.Delete(dg_path)
            arcpy.management.CreateFeatureclass(out_dir, "topo_dangles.shp", "POINT", spatial_reference=sr)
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
        status = "PASS" if total_errors == 0 else f"ISSUES ({total_errors})"
        print(f"Topology Check [{status}]: {os.path.basename(src)} ({shape_type}, {total_features} features)")
        print(f"  Invalid geometries : {invalid_count}")
        print(f"  Duplicate features : {duplicate_count}")
        if shape_type == "polygon":
            print(f"  Overlaps           : {len(overlap_geoms)}")
            print(f"  Interior gaps      : {len(gap_geoms)}")
            print(f"  Slivers (<{min_sliver:g} m2): {sliver_count}")
        elif shape_type == "polyline":
            print(f"  Dangling nodes     : {len(dangle_pts)}")
            print(f"  Line crossings     : {self_intersections}")
        for ef in exported_files:
            print(f"  Exported error shp : {ef}")
    return 1 if (strict and total_errors > 0) else 0


def cmd_topo_fix(payload):
    src = payload["input"]
    out_path = payload["out"]
    min_sliver = float(payload.get("min_sliver") or 100.0)
    ensure_output_container(out_path, is_batch=False)
    arcpy.management.CopyFeatures(src, out_path)
    arcpy.management.RepairGeometry(out_path, "DELETE_NULL")
    dups_removed = _delete_duplicates_inplace(out_path)
    desc = arcpy.Describe(out_path)
    slivers_removed = 0
    if (getattr(desc, "shapeType", "") or "").lower() == "polygon" and min_sliver > 0:
        slivers_removed = _eliminate_slivers_inplace(out_path, min_sliver)
    final_cnt = int(arcpy.management.GetCount(out_path)[0])
    print(
        f"OK Topology Fix complete -> {out_path} "
        f"(repaired geometry, removed {dups_removed} duplicates, eliminated {slivers_removed} slivers, {final_cnt} feature(s) remaining)"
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
    cell_x = float(arcpy.management.GetRasterProperties(ref_raster, "CELLSIZEX")[0])
    cell_y = float(arcpy.management.GetRasterProperties(ref_raster, "CELLSIZEY")[0])
    cell_str = f"{cell_x} {cell_y}"

    is_batch = len(inputs) > 1 or os.path.isdir(out_path) or not os.path.splitext(out_path)[1]
    if is_batch:
        os.makedirs(out_path, exist_ok=True)
    else:
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)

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
                dst = os.path.join(out_path, f"{stem}_aligned.tif")
            else:
                dst = out_path
            arcpy.management.ProjectRaster(src, dst, ref_sr, resamp, cell_str)
            print(f"[{idx}/{len(inputs)}] OK   Aligned {os.path.basename(src)} -> {dst} ({cell_x:g}x{cell_y:g}, {resamp})")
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
            existing = {f.name.lower() for f in arcpy.ListFields(out_path)}
            if field_name.lower() not in existing:
                arcpy.management.AddField(out_path, field_name, "DOUBLE")
            with arcpy.da.UpdateCursor(out_path, ["RASTERVALU", field_name]) as uc:
                for row in uc:
                    row[1] = row[0]
                    uc.updateRow(row)
            arcpy.management.DeleteField(out_path, ["RASTERVALU"])
    except Exception:
        # License-independent fallback using GetCellValue_management!
        arcpy.management.CopyFeatures(pts, out_path)
        existing = {f.name.lower() for f in arcpy.ListFields(out_path)}
        if field_name.lower() not in existing:
            arcpy.management.AddField(out_path, field_name, "DOUBLE")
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
                    res = arcpy.management.GetCellValue(ras, f"{pt.X} {pt.Y}")[0]
                    row[1] = None if str(res).lower() in ("nodata", "") else float(res)
                except Exception:
                    row[1] = None
                uc.updateRow(row)
    cnt = int(arcpy.management.GetCount(out_path)[0])
    mode = "Spatial Analyst" if used_sa else "GetCellValue fallback"
    print(f"OK Extracted raster values ({field_name}, {cnt} points, {mode}) -> {out_path}")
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

    os.makedirs(out_dir, exist_ok=True)
    stem = os.path.splitext(os.path.basename(dem))[0]
    overwrite = _is_overwrite(payload)
    cell_x = float(arcpy.management.GetRasterProperties(dem, "CELLSIZEX")[0])

    if do_twi:
        twi_out = os.path.join(out_dir, f"{stem}_twi.tif")
        err = _check_safe_output(twi_out, [dem], overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
        filled = Fill(dem)
        fdir = FlowDirection(filled)
        facc = FlowAccumulation(fdir)
        sca = (facc + 1.0) * cell_x
        slp_rad = Slope(filled, "DEGREE") * (math.pi / 180.0)
        tan_slp = Con(slp_rad > 0.001, Tan(slp_rad), 0.001)
        twi = Ln(sca / tan_slp)
        twi.save(twi_out)
        print(f"[OK] TWI       -> {twi_out}")

    if do_tpi:
        tpi_out = os.path.join(out_dir, f"{stem}_tpi.tif")
        err = _check_safe_output(tpi_out, [dem], overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
        focal_mean = FocalStatistics(dem, NbrCircle(tpi_rad, "CELL"), "MEAN", "DATA")
        tpi = Raster(dem) - focal_mean
        tpi.save(tpi_out)
        print(f"[OK] TPI (r={tpi_rad}) -> {tpi_out}")

    if do_curv:
        curv_out = os.path.join(out_dir, f"{stem}_curvature.tif")
        err = _check_safe_output(curv_out, [dem], overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
        curv = Curvature(dem)
        curv.save(curv_out)
        print(f"[OK] Curvature -> {curv_out}")

    return 0


def cmd_raster_georef(payload):
    src = payload["input"]
    out_path = payload["out"]
    epsg = int(payload["epsg"])
    order = max(1, min(3, int(payload.get("order") or 1)))
    gcps = payload.get("gcps") or []
    if len(gcps) < 3:
        print("At least 3 GCPs are required for georeferencing.", file=sys.stderr)
        return 1

    parent = os.path.dirname(out_path)
    if parent:
        os.makedirs(parent, exist_ok=True)

    # ArcGIS Warp uses raster coordinate space (origin at bottom-left or top-left depending on image);
    # convert pixel (col, row) into source extent coordinates when raster has an unreferenced pixel grid.
    desc = arcpy.Describe(src)
    ext = desc.extent
    rows = float(arcpy.management.GetRasterProperties(src, "ROWCOUNT")[0])
    cols = float(arcpy.management.GetRasterProperties(src, "COLUMNCOUNT")[0])
    dx = (ext.XMax - ext.XMin) / cols if cols > 0 else 1.0
    dy = (ext.YMax - ext.YMin) / rows if rows > 0 else 1.0

    src_pts = []
    dst_pts = []
    for g in gcps:
        sx = ext.XMin + float(g["pixel_x"]) * dx
        sy = ext.YMax - float(g["pixel_y"]) * dy
        src_pts.append(f"'{sx} {sy}'")
        dst_pts.append(f"'{g['map_x']} {g['map_y']}'")

    tx_type = {1: "POLYORDER1", 2: "POLYORDER2", 3: "POLYORDER3"}[order]
    arcpy.management.Warp(src, ";".join(src_pts), ";".join(dst_pts), out_path, tx_type, "BILINEAR")
    arcpy.management.DefineProjection(out_path, arcpy.SpatialReference(epsg))
    print(f"OK Georeferenced {os.path.basename(src)} ({len(gcps)} GCPs, {tx_type}, EPSG:{epsg}) -> {out_path}")
    return 0


