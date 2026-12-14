def cmd_layout_update(payload):
    mxd_path = payload["input"]
    mxd = arcpy.mapping.MapDocument(mxd_path)
    title = payload.get("title")
    subtitle = payload.get("subtitle")
    source = payload.get("source")
    zoom_layer = payload.get("zoom_layer")

    updated = 0
    for el in arcpy.mapping.ListLayoutElements(mxd, "TEXT_ELEMENT"):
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
        dfs = arcpy.mapping.ListDataFrames(mxd)
        if dfs:
            df = dfs[0]
            target = zoom_layer.lower()
            for cand in arcpy.mapping.ListLayers(mxd, "", df):
                if cand.name.lower() == target or target in cand.name.lower():
                    df.extent = cand.getExtent(True)
                    break

    out_path = payload.get("out")
    if out_path:
        parent = os.path.dirname(out_path)
        if parent and not os.path.exists(parent):
            os.makedirs(parent)
        mxd.saveACopy(out_path)
        print("OK Updated MXD layout (%d text element(s)) -> %s" % (updated, out_path))
    else:
        mxd.save()
        print("OK Updated MXD layout (%d text element(s)) -> %s" % (updated, mxd_path))
    return 0


def _parse_remap_ranges(rules_str):
    import re
    ranges = []
    for raw in rules_str.split(";"):
        seg = raw.strip()
        if not seg:
            continue
        if ":" in seg:
            cond, val_s = seg.rsplit(":", 1)
            cond = cond.strip()
            cls_v = int(float(val_s.strip()))
            if cond.startswith("<="):
                ranges.append([-1e9, float(cond[2:].strip()), cls_v])
            elif cond.startswith("<"):
                ranges.append([-1e9, float(cond[1:].strip()), cls_v])
            elif cond.startswith(">="):
                ranges.append([float(cond[2:].strip()), 1e9, cls_v])
            elif cond.startswith(">"):
                ranges.append([float(cond[1:].strip()), 1e9, cls_v])
            else:
                m = re.match(r"^\s*([+-]?\d+(?:\.\d+)?)\s*(?:-|to|\.\.)\s*([+-]?\d+(?:\.\d+)?)\s*$", cond, re.I)
                if m:
                    ranges.append([float(m.group(1)), float(m.group(2)), cls_v])
                else:
                    v = float(cond)
                    ranges.append([v, v, cls_v])
        else:
            parts = seg.split()
            if len(parts) == 3:
                ranges.append([float(parts[0]), float(parts[1]), int(float(parts[2]))])
            elif len(parts) == 2:
                v = float(parts[0])
                ranges.append([v, v, int(float(parts[1]))])
            else:
                return None
    return ranges if ranges else None


def cmd_raster_reclass(payload):
    in_r = payload["input"]
    rules = payload["rules"]
    out_r = payload["out"]
    smooth = bool(payload.get("smooth", False))
    overwrite = _is_overwrite(payload)

    # Validate rules and output safety BEFORE touching any existing output file!
    ranges = _parse_remap_ranges(rules)
    if not rules or not str(rules).strip():
        sys.stderr.write("Reclassify rules cannot be empty.\n")
        return 1
    err = _check_safe_output(out_r, [in_r], overwrite)
    if err:
        sys.stderr.write(err + "\n")
        return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Reclassify, RemapRange, MajorityFilter

    parent = os.path.dirname(out_r)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)
    if ranges:
        rc = Reclassify(in_r, "Value", RemapRange(ranges), "NODATA")
        out_obj = MajorityFilter(rc, "EIGHT", "MAJORITY") if smooth else rc
        if overwrite and arcpy.Exists(out_r):
            arcpy.Delete_management(out_r)
        out_obj.save(out_r)
    elif smooth:
        tmp_r = os.path.join(arcpy.env.scratchFolder, "geokit_reclass_raw.tif")
        arcpy.gp.Reclassify_sa(in_r, "Value", rules, tmp_r, "NODATA")
        if overwrite and arcpy.Exists(out_r):
            arcpy.Delete_management(out_r)
        arcpy.gp.MajorityFilter_sa(tmp_r, out_r, "EIGHT", "MAJORITY")
    else:
        arcpy.gp.Reclassify_sa(in_r, "Value", rules, out_r, "NODATA")
    print("OK Reclassified raster -> %s%s" % (out_r, " (smoothed)" if smooth else ""))
    return 0


def cmd_raster_weighted_sum(payload):
    import math

    pairs = payload.get("weighted_inputs") or []
    out_r = payload["out"]
    n_classes = payload.get("classes")
    poly_out = payload.get("polygon_out")
    smooth = bool(payload.get("smooth", False))
    overwrite = _is_overwrite(payload)

    if not pairs:
        sys.stderr.write("weighted-sum requires at least one raster:weight pair.\n")
        return 1
    in_paths = []
    w_sum = 0.0
    for r_path, weight in pairs:
        wf = float(weight)
        if math.isnan(wf) or math.isinf(wf) or wf < 0.0:
            sys.stderr.write("Invalid weight '%s' for %s (must be finite and >= 0).\n" % (weight, r_path))
            return 1
        w_sum += wf
        in_paths.append(r_path)
    if abs(w_sum - 1.0) > 0.01:
        sys.stderr.write("Note: Sum of weights is %.4f (expected 1.0 for normalized weighted overlay).\n" % w_sum)

    err = _check_safe_output(out_r, in_paths, overwrite)
    if err:
        sys.stderr.write(err + "\n")
        return 1
    if poly_out:
        err_p = _check_safe_output(poly_out, in_paths + [out_r], overwrite)
        if err_p:
            sys.stderr.write(err_p + "\n")
            return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Raster, Reclassify, RemapRange, MajorityFilter

    parent = os.path.dirname(out_r)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)

    total = None
    for r_path, weight in pairs:
        term = Raster(r_path) * float(weight)
        total = term if total is None else (total + term)
    if overwrite and arcpy.Exists(out_r):
        arcpy.Delete_management(out_r)
    total.save(out_r)
    print("OK Weighted sum (%d rasters) -> %s" % (len(pairs), out_r))

    if n_classes or poly_out:
        n_cls = int(n_classes or 5)
        try:
            arcpy.CalculateStatistics_management(out_r)
        except Exception:
            pass
        rmin = float(arcpy.GetRasterProperties_management(out_r, "MINIMUM").getOutput(0).replace(",", "."))
        rmax = float(arcpy.GetRasterProperties_management(out_r, "MAXIMUM").getOutput(0).replace(",", "."))
        if rmax <= rmin:
            ranges = [[rmin - 0.1, rmax + 0.1, 1]]
        else:
            step = (rmax - rmin) / float(n_cls)
            ranges = []
            for i in range(n_cls):
                lo = rmin + i * step - (0.001 if i == 0 else 0.0)
                hi = rmax + 0.001 if i == n_cls - 1 else (rmin + (i + 1) * step)
                ranges.append([lo, hi, i + 1])
        cls_tif = os.path.join(arcpy.env.scratchFolder, "geokit_wsum_cls.tif")
        if arcpy.Exists(cls_tif):
            arcpy.Delete_management(cls_tif)
        Reclassify(out_r, "Value", RemapRange(ranges), "NODATA").save(cls_tif)
        if smooth:
            sm_tif = os.path.join(arcpy.env.scratchFolder, "geokit_wsum_sm.tif")
            if arcpy.Exists(sm_tif):
                arcpy.Delete_management(sm_tif)
            MajorityFilter(cls_tif, "EIGHT", "MAJORITY").save(sm_tif)
            cls_tif = sm_tif
        if poly_out:
            p_parent = os.path.dirname(poly_out)
            if p_parent and not os.path.exists(p_parent):
                os.makedirs(p_parent)
            raw_poly = os.path.join(arcpy.env.scratchGDB, "geokit_wsum_raw_poly")
            if arcpy.Exists(raw_poly):
                arcpy.Delete_management(raw_poly)
            arcpy.RasterToPolygon_conversion(cls_tif, raw_poly, "SIMPLIFY", "Value")
            if overwrite and arcpy.Exists(poly_out):
                arcpy.Delete_management(poly_out)
            arcpy.Dissolve_management(raw_poly, poly_out, ["gridcode"])
            if n_cls == 5:
                lbls = {1: "Sangat Rendah", 2: "Rendah", 3: "Sedang", 4: "Tinggi", 5: "Sangat Tinggi"}
            elif n_cls == 3:
                lbls = {1: "Rendah", 2: "Sedang", 3: "Tinggi"}
            else:
                lbls = dict((i + 1, "Kelas %d" % (i + 1)) for i in range(n_cls))
            arcpy.AddField_management(poly_out, "KELAS", "TEXT", field_length=32)
            arcpy.AddField_management(poly_out, "AREA_HA", "DOUBLE")
            with arcpy.da.UpdateCursor(poly_out, ["gridcode", "KELAS"]) as cur:
                for row in cur:
                    row[1] = lbls.get(int(row[0]), "Kelas %s" % row[0])
                    cur.updateRow(row)
            try:
                arcpy.CalculateField_management(poly_out, "AREA_HA", "!shape.geodesicArea@hectares!", "PYTHON_9.3")
            except Exception:
                arcpy.CalculateField_management(poly_out, "AREA_HA", "!shape.area@hectares!", "PYTHON_9.3")
            print("OK Classified polygon (%d classes) -> %s" % (n_cls, poly_out))
    return 0


def cmd_raster_interpolate(payload):
    in_pts = payload["input"]
    field = payload["field"]
    out_r = payload["out"]
    method = (payload.get("method") or "idw").lower()
    cell_size = payload.get("cell_size")
    mask = payload.get("mask")
    overwrite = _is_overwrite(payload)

    if method not in ALLOWED_INTERP_METHODS:
        sys.stderr.write("Invalid interpolation method '%s'. Allowed: idw, spline, kriging.\n" % method)
        return 1
    err = _check_safe_output(out_r, [in_pts, mask], overwrite)
    if err:
        sys.stderr.write(err + "\n")
        return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Idw, Spline, Kriging, KrigingModelOrdinary, ExtractByMask

    parent = os.path.dirname(out_r)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)

    prev_mask = arcpy.env.mask
    prev_ext = arcpy.env.extent
    try:
        if mask:
            arcpy.env.extent = mask
        if method == "spline":
            surf = Spline(in_pts, field, cell_size) if cell_size else Spline(in_pts, field)
        elif method == "kriging":
            surf = Kriging(in_pts, field, KrigingModelOrdinary("SPHERICAL"), cell_size) if cell_size else Kriging(in_pts, field, KrigingModelOrdinary("SPHERICAL"))
        else:
            surf = Idw(in_pts, field, cell_size) if cell_size else Idw(in_pts, field)
        if mask:
            surf = ExtractByMask(surf, mask)
        if overwrite and arcpy.Exists(out_r):
            arcpy.Delete_management(out_r)
        surf.save(out_r)
    finally:
        arcpy.env.mask = prev_mask
        arcpy.env.extent = prev_ext

    print("OK Interpolated (%s, field=%s) -> %s" % (method.upper(), field, out_r))
    return 0


def _spectral_result(idx_type, payload):
    """Builds the spectral index raster expression from two band files OR a multi-band stack."""
    from arcpy.sa import Con, Float, Raster

    mb = payload.get("multiband")
    if not mb:
        a = Float(Raster(payload["band_a"]))
        b = Float(Raster(payload["band_b"]))
        denom = a + b
        if idx_type == "savi":
            return Con((denom + 0.5) != 0, ((a - b) / (denom + 0.5)) * 1.5, 0.0)
        return Con(denom != 0, (a - b) / denom, 0.0)

    band_map = payload.get("band_map") or {}
    R = {}
    for role, num in band_map.items():
        R[role] = Float(Raster(os.path.join(mb, "Band_%d" % int(num))))
    if idx_type in INDEX_ROLE_PAIRS:
        ra, rb = INDEX_ROLE_PAIRS[idx_type]
        a, b = R[ra], R[rb]
        denom = a + b
        if idx_type == "savi":
            return Con((denom + 0.5) != 0, ((a - b) / (denom + 0.5)) * 1.5, 0.0)
        return Con(denom != 0, (a - b) / denom, 0.0)
    if idx_type == "evi":  # inputs must be surface reflectance scaled 0-1
        den = R["nir"] + 6.0 * R["red"] - 7.5 * R["blue"] + 1.0
        return Con(den != 0, 2.5 * (R["nir"] - R["red"]) / den, 0.0)
    if idx_type == "bsi":
        pos = R["swir1"] + R["red"]
        neg = R["nir"] + R["blue"]
        return Con((pos + neg) != 0, (pos - neg) / (pos + neg), 0.0)
    if idx_type == "vari":
        den = R["green"] + R["red"] - R["blue"]
        return Con(den != 0, (R["green"] - R["red"]) / den, 0.0)
    if idx_type == "exg":
        tot = R["red"] + R["green"] + R["blue"]
        return Con(tot != 0, (2.0 * R["green"] - R["red"] - R["blue"]) / tot, 0.0)
    if idx_type == "nsmi":  # relative suspended-matter index (NOT calibrated mg/L)
        tot = R["red"] + R["green"] + R["blue"]
        return Con(tot != 0, (R["red"] + R["green"] - R["blue"]) / tot, 0.0)
    if idx_type == "lst":  # Landsat Collection 2 Level 2 ST band -> degrees Celsius
        return R["thermal"] * 0.00341802 + 149.0 - 273.15
    raise ValueError("Unsupported multi-band index: %s" % idx_type)


def cmd_raster_composite(payload):
    mb = payload["input"]
    out_r = payload["out"]
    bands = payload.get("composite_bands") or []
    aoi = payload.get("aoi")
    epsg = payload.get("epsg")
    overwrite = _is_overwrite(payload)
    if len(bands) != 3:
        sys.stderr.write("RGB composite needs exactly 3 bands.\n")
        return 1
    err = _check_safe_output(out_r, [mb, aoi], overwrite)
    if err:
        sys.stderr.write(err + "\n")
        return 1
    parent = os.path.dirname(out_r)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)

    tag = "%d" % os.getpid()
    stage1 = os.path.join(arcpy.env.scratchFolder, "geokit_comp_%s.tif" % tag)
    stage2 = os.path.join(arcpy.env.scratchFolder, "geokit_comp_prj_%s.tif" % tag)
    paths = [os.path.join(mb, "Band_%d" % int(n)) for n in bands]
    try:
        arcpy.CompositeBands_management(";".join(paths), stage1)
        cur = stage1
        if epsg:
            arcpy.ProjectRaster_management(cur, stage2, arcpy.SpatialReference(int(epsg)), "BILINEAR")
            cur = stage2
        if overwrite and arcpy.Exists(out_r):
            arcpy.Delete_management(out_r)
        if aoi:
            arcpy.Clip_management(cur, "#", out_r, aoi, "0", "ClippingGeometry", "NO_MAINTAIN_EXTENT")
        else:
            arcpy.CopyRaster_management(cur, out_r)
    finally:
        for tmp in (stage1, stage2):
            try:
                if arcpy.Exists(tmp):
                    arcpy.Delete_management(tmp)
            except Exception:
                pass
    print("OK RGB composite (bands %s,%s,%s) -> %s" % (bands[0], bands[1], bands[2], out_r))
    return 0


def cmd_raster_index(payload):
    idx_type = (payload.get("index_type") or "ndvi").lower()
    out_r = payload["out"]
    poly_out = payload.get("polygon_out")
    overwrite = _is_overwrite(payload)

    if idx_type not in ALLOWED_INDEX_TYPES:
        sys.stderr.write("Invalid spectral index type '%s'. Allowed: %s.\n" % (idx_type, ", ".join(sorted(ALLOWED_INDEX_TYPES))))
        return 1
    guard_inputs = [payload.get("band_a"), payload.get("band_b"), payload.get("multiband")]
    err = _check_safe_output(out_r, guard_inputs, overwrite)
    if err:
        sys.stderr.write(err + "\n")
        return 1
    if poly_out:
        err_p = _check_safe_output(poly_out, guard_inputs + [out_r], overwrite)
        if err_p:
            sys.stderr.write(err_p + "\n")
            return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Reclassify, RemapRange

    parent = os.path.dirname(out_r)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)

    res = _spectral_result(idx_type, payload)
    if overwrite and arcpy.Exists(out_r):
        arcpy.Delete_management(out_r)
    res.save(out_r)
    print("OK Spectral index (%s) -> %s" % (idx_type.upper(), out_r))

    n_classes = payload.get("classes")
    poly_out = payload.get("polygon_out")
    if n_classes or poly_out:
        n_cls = int(n_classes or 5)
        try:
            arcpy.CalculateStatistics_management(out_r)
            rmin = float(str(arcpy.GetRasterProperties_management(out_r, "MINIMUM").getOutput(0)).replace(",", "."))
            rmax = float(str(arcpy.GetRasterProperties_management(out_r, "MAXIMUM").getOutput(0)).replace(",", "."))
        except Exception:
            rmin, rmax = -1.0, 1.0
        if idx_type in UNBOUNDED_INDEX_TYPES:
            lo_b, hi_b = rmin, rmax
            if hi_b - lo_b <= 0:
                hi_b = lo_b + 1.0
        else:
            lo_b, hi_b = -1.0, 1.0
        step = (hi_b - lo_b) / float(n_cls)
        ranges = []
        for i in range(n_cls):
            lo = (min(lo_b, rmin) - 0.001) if i == 0 else round(lo_b + i * step, 6)
            hi = (max(hi_b, rmax) + 0.001) if i == n_cls - 1 else round(lo_b + (i + 1) * step, 6)
            ranges.append([lo, hi, i + 1])
        cls_tif = os.path.join(arcpy.env.scratchFolder, "geokit_idx_cls.tif")
        if arcpy.Exists(cls_tif):
            arcpy.Delete_management(cls_tif)
        Reclassify(out_r, "Value", RemapRange(ranges), "NODATA").save(cls_tif)
        if poly_out:
            p_parent = os.path.dirname(poly_out)
            if p_parent and not os.path.exists(p_parent):
                os.makedirs(p_parent)
            raw_poly = os.path.join(arcpy.env.scratchGDB, "geokit_idx_raw_poly")
            if arcpy.Exists(raw_poly):
                arcpy.Delete_management(raw_poly)
            arcpy.RasterToPolygon_conversion(cls_tif, raw_poly, "SIMPLIFY", "Value")
            if overwrite and arcpy.Exists(poly_out):
                arcpy.Delete_management(poly_out)
            arcpy.Dissolve_management(raw_poly, poly_out, ["gridcode"])
            arcpy.AddField_management(poly_out, "KELAS", "TEXT", field_length=32)
            arcpy.AddField_management(poly_out, "AREA_HA", "DOUBLE")
            with arcpy.da.UpdateCursor(poly_out, ["gridcode", "KELAS"]) as cur:
                for row in cur:
                    row[1] = "%s Kelas %s" % (idx_type.upper(), row[0])
                    cur.updateRow(row)
            try:
                arcpy.CalculateField_management(poly_out, "AREA_HA", "!shape.area@hectares!", "PYTHON_9.3")
            except Exception:
                pass
            print("OK Classified %s polygon (%d classes) -> %s" % (idx_type.upper(), n_cls, poly_out))
    return 0


def cmd_raster_contour(payload):
    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Contour

    in_dem = payload["input"]
    out_fc = payload["out"]
    interval = float(payload.get("interval") or 25.0)
    base_c = float(payload.get("base_contour") or 0.0)
    idx_every = int(payload.get("index_every") or 4)
    parent = os.path.dirname(out_fc)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)
    overwrite = _is_overwrite(payload)
    tmp_fc = os.path.join(arcpy.env.scratchGDB, "geokit_contour_%d" % os.getpid())
    if arcpy.Exists(tmp_fc):
        arcpy.Delete_management(tmp_fc)
    try:
        Contour(in_dem, tmp_fc, interval, base_c)
        if overwrite and arcpy.Exists(out_fc):
            arcpy.Delete_management(out_fc)
        arcpy.CopyFeatures_management(tmp_fc, out_fc)
    finally:
        try:
            if arcpy.Exists(tmp_fc):
                arcpy.Delete_management(tmp_fc)
        except Exception:
            pass
    arcpy.AddField_management(out_fc, "INDEX_KTR", "SHORT")
    idx_step = interval * float(idx_every)
    cnt = 0
    with arcpy.da.UpdateCursor(out_fc, ["Contour", "INDEX_KTR"]) as cur:
        for row in cur:
            cnt += 1
            val = float(row[0] or 0.0)
            rem = abs((val - base_c) % idx_step)
            is_idx = 1 if (rem < 1e-3 or abs(rem - idx_step) < 1e-3) else 0
            row[1] = is_idx
            cur.updateRow(row)
    print("OK Contours (interval=%.2f, index every %d -> %d lines) -> %s" % (interval, idx_every, cnt, out_fc))
    return 0


