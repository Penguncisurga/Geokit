def cmd_select(payload):
    src = payload["input"]
    out_path = payload["out"]
    where = payload.get("where_clause") or ""
    ensure_output_container(out_path, is_batch=False)
    arcpy.Select_analysis(src, out_path, where)
    cnt = int(arcpy.GetCount_management(out_path).getOutput(0))
    print("OK Selected %d feature(s) (%s) -> %s" % (cnt, where, out_path))
    return 0


def cmd_export_table(payload):
    import csv

    src = payload["input"]
    out_path = payload["out"]
    parent = os.path.dirname(out_path)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)
    fields = [f.name for f in arcpy.ListFields(src) if f.type not in ("Geometry", "Blob", "Raster")]
    if not fields:
        sys.stderr.write("No exportable attribute fields in %s\n" % src)
        return 1
    rows = 0
    with open(out_path, "wb") as fh:
        writer = csv.writer(fh)
        writer.writerow([f.encode("utf-8") if isinstance(f, unicode) else str(f) for f in fields])
        with arcpy.da.SearchCursor(src, fields) as cur:
            for row in cur:
                out_r = []
                for v in row:
                    if v is None:
                        out_r.append("")
                    elif isinstance(v, unicode):
                        out_r.append(v.encode("utf-8"))
                    else:
                        out_r.append(str(v))
                writer.writerow(out_r)
                rows += 1
    print("OK Exported %d row(s) x %d col(s) -> %s" % (rows, len(fields), out_path))
    return 0


def cmd_flatten_2d(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found to flatten.")
        return 0
    out_path = payload["out"]
    is_batch = len(items) > 1 or os.path.isdir(out_path) or not os.path.splitext(out_path)[1]
    container_type = ensure_output_container(out_path, is_batch=is_batch)
    overwrite = _is_overwrite(payload)
    prev_z = arcpy.env.outputZFlag
    prev_m = arcpy.env.outputMFlag
    arcpy.env.outputZFlag = "Disabled"
    arcpy.env.outputMFlag = "Disabled"
    failures = 0
    try:
        for idx, src in enumerate(items, 1):
            try:
                dst = resolve_out_target(src, "vector", out_path, container_type)
            except RuntimeError as exc:
                failures += 1
                sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
                continue
            err = _check_safe_output(dst, [src], overwrite)
            if err:
                failures += 1
                sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), err))
                continue
            try:
                arcpy.CopyFeatures_management(src, dst)
                print("[%d/%d] OK   Flattened 2D %s -> %s" % (idx, len(items), os.path.basename(src), dst))
            except Exception as exc:
                failures += 1
                sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    finally:
        arcpy.env.outputZFlag = prev_z
        arcpy.env.outputMFlag = prev_m
    return 1 if failures else 0


def cmd_define_crs(payload):
    src = payload["input"]
    epsg = int(payload["epsg"])
    sr = arcpy.SpatialReference(epsg)
    arcpy.DefineProjection_management(src, sr)
    print("OK Defined CRS EPSG:%d (%s) -> %s" % (epsg, sr.name, src))
    return 0


def cmd_split(payload):
    src = payload["input"]
    req_field = payload["field"]
    out_dir = payload["out"]
    if not os.path.exists(out_dir):
        os.makedirs(out_dir)
    existing = dict((f.name.lower(), f) for f in arcpy.ListFields(src))
    fobj = existing.get(req_field.lower())
    if not fobj:
        sys.stderr.write("Field '%s' not found in %s\n" % (req_field, src))
        return 1
    fname = fobj.name
    is_str = fobj.type == "String"
    delim = arcpy.AddFieldDelimiters(src, fname)
    vals = []
    seen = set()
    with arcpy.da.SearchCursor(src, [fname]) as cur:
        for row in cur:
            v = row[0]
            if v is None:
                continue
            sv = unicode(v).strip()
            if sv and sv not in seen:
                seen.add(sv)
                vals.append(v)
    if not vals:
        sys.stderr.write("No non-empty values found in field '%s'.\n" % fname)
        return 1
    overwrite = _is_overwrite(payload)
    used_dsts = set()
    for idx, v in enumerate(vals, 1):
        safe = sanitize_gdb_name(unicode(v))
        dst = _unique_output_path(os.path.join(out_dir, "%s.shp" % safe), used_dsts)
        err = _check_safe_output(dst, [src], overwrite)
        if err:
            sys.stderr.write(err + "\n")
            return 1
        if is_str:
            esc = unicode(v).replace("'", "''")
            where = u"%s = '%s'" % (delim, esc)
        else:
            where = u"%s = %s" % (delim, v)
        arcpy.Select_analysis(src, dst, where)
        print("[%d/%d] OK   %s=%s -> %s" % (idx, len(vals), fname, v, dst))
    return 0


def cmd_clean_fields(payload):
    src = payload["input"]
    keep_raw = payload.get("keep_fields")
    drop_raw = payload.get("drop_fields")
    fields = arcpy.ListFields(src)
    removable = [f.name for f in fields if not f.required and f.type not in ("OID", "Geometry")]
    if keep_raw:
        keep_set = set(s.strip().lower() for s in keep_raw.split(",") if s.strip())
        to_drop = [n for n in removable if n.lower() not in keep_set]
    elif drop_raw:
        drop_set = set(s.strip().lower() for s in drop_raw.split(",") if s.strip())
        to_drop = [n for n in removable if n.lower() in drop_set]
    else:
        junk_re = re.compile(r"^(fid_.*|orig_fid|shape_le_.*|shape_ar_.*|objectid_.*|id_\d+)$", re.I)
        to_drop = [n for n in removable if junk_re.match(n)]
    if not to_drop:
        print("No matching fields to drop in %s." % src)
        return 0
    arcpy.DeleteField_management(src, to_drop)
    print("OK Dropped %d field(s) (%s) from %s" % (len(to_drop), ", ".join(to_drop), src))
    return 0


def cmd_explode(payload):
    src = payload["input"]
    out_path = payload["out"]
    ensure_output_container(out_path, is_batch=False)
    arcpy.MultipartToSinglepart_management(src, out_path)
    cnt = int(arcpy.GetCount_management(out_path).getOutput(0))
    print("OK Exploded multipart -> singlepart (%d feature(s)) -> %s" % (cnt, out_path))
    return 0


def cmd_centroid(payload):
    src = payload["input"]
    out_path = payload["out"]
    inside = bool(payload.get("inside", False))
    ensure_output_container(out_path, is_batch=False)
    try:
        arcpy.FeatureToPoint_management(src, out_path, "INSIDE" if inside else "CENTROID")
    except Exception:
        desc = arcpy.Describe(src)
        sr = getattr(desc, "spatialReference", None)
        parent = os.path.dirname(out_path) or "."
        name = os.path.basename(out_path)
        arcpy.CreateFeatureclass_management(parent, name, "POINT", template=src, spatial_reference=sr)
        attr_fields = [f.name for f in arcpy.ListFields(src) if not f.required and f.type not in ("OID", "Geometry", "Blob", "Raster")]
        read_cols = ["SHAPE@"] + attr_fields
        write_cols = ["SHAPE@XY"] + attr_fields
        with arcpy.da.SearchCursor(src, read_cols) as sc, arcpy.da.InsertCursor(out_path, write_cols) as ic:
            for row in sc:
                geom = row[0]
                if geom is None:
                    continue
                pt = geom.labelPoint if inside else geom.trueCentroid
                ic.insertRow([(pt.X, pt.Y)] + list(row[1:]))
    cnt = int(arcpy.GetCount_management(out_path).getOutput(0))
    print("OK Created %d centroid point(s) -> %s" % (cnt, out_path))
    return 0


def _geom_area_m2(geom, is_geo):
    if geom is None:
        return 0.0
    if is_geo:
        try:
            return float(geom.getArea("GEODESIC", "SQUAREMETERS"))
        except Exception:
            pass
    try:
        return float(geom.area)
    except Exception:
        return 0.0


def _infer_csv_field_type(values):
    non_empty = [unicode(v).strip() for v in values if v is not None and unicode(v).strip() != u""]
    if not non_empty:
        return "TEXT", 64
    all_int = True
    all_float = True
    max_len = 16
    for s in non_empty:
        if len(s) > max_len:
            max_len = len(s)
        try:
            int(s)
        except ValueError:
            all_int = False
        try:
            float(s)
        except ValueError:
            all_float = False
    if all_int:
        return "LONG", None
    if all_float:
        return "DOUBLE", None
    return "TEXT", min(254, max(32, max_len + 16))


def _unique_field_name(raw_name, existing_lower, is_shp):
    clean = re.sub(r"[^A-Za-z0-9_]", "_", str(raw_name).strip())
    if not clean or clean[0].isdigit():
        clean = "F_" + clean
    max_len = 10 if is_shp else 60
    cand = clean[:max_len]
    idx = 1
    while cand.lower() in existing_lower:
        suf = "_%d" % idx
        cand = clean[:max(1, max_len - len(suf))] + suf
        idx += 1
    existing_lower.add(cand.lower())
    return cand


def cmd_join(payload):
    import csv

    src = payload["input"]
    csv_path = payload["table"]
    in_field_req = payload["in_field"]
    join_field_req = payload["join_field"]
    out_path = payload["out"]
    ensure_output_container(out_path, is_batch=False)

    in_fields = dict((f.name.lower(), f.name) for f in arcpy.ListFields(src))
    if in_field_req.lower() not in in_fields:
        sys.stderr.write("Input key field '%s' not found in %s\n" % (in_field_req, src))
        return 1
    in_key = in_fields[in_field_req.lower()]

    with open(csv_path, "rb") as fh:
        raw_bytes = fh.read()
    if raw_bytes.startswith("\xef\xbb\xbf"):
        raw_bytes = raw_bytes[3:]
    lines = raw_bytes.splitlines()
    reader = csv.DictReader(lines)
    if not reader.fieldnames:
        sys.stderr.write("CSV table has no header row: %s\n" % csv_path)
        return 1
    csv_map = dict((c.strip().lower(), c) for c in reader.fieldnames if c)
    if join_field_req.lower() not in csv_map:
        sys.stderr.write("Join key column '%s' not found in %s\n" % (join_field_req, csv_path))
        return 1
    join_col = csv_map[join_field_req.lower()]
    extra_cols = [c for c in reader.fieldnames if c and c != join_col]
    lookup = {}
    col_samples = dict((c, []) for c in extra_cols)
    for row in reader:
        k_raw = row.get(join_col)
        if k_raw is None:
            continue
        k = _safe_u(k_raw).strip().lower()
        if not k:
            continue
        lookup[k] = row
        for c in extra_cols:
            col_samples[c].append(_safe_u(row.get(c, "")))

    if not extra_cols:
        sys.stderr.write("CSV table has no extra columns to join beyond key column.\n")
        return 1

    arcpy.CopyFeatures_management(src, out_path)
    is_shp = out_path.lower().endswith(".shp")
    existing_lower = set(f.name.lower() for f in arcpy.ListFields(out_path))
    added = []
    for col in extra_cols:
        ftype, flen = _infer_csv_field_type(col_samples[col])
        out_f = _unique_field_name(col, existing_lower, is_shp)
        if ftype == "TEXT":
            arcpy.AddField_management(out_path, out_f, "TEXT", field_length=flen)
        else:
            arcpy.AddField_management(out_path, out_f, ftype)
        added.append((col, out_f, ftype))

    matched = 0
    total = 0
    upd_cols = [in_key] + [x[1] for x in added]
    with arcpy.da.UpdateCursor(out_path, upd_cols) as cur:
        for row in cur:
            total += 1
            k_val = row[0]
            if k_val is None:
                continue
            rec = lookup.get(_safe_u(k_val).strip().lower())
            if not rec:
                continue
            matched += 1
            for i, (col, _, ftype) in enumerate(added, 1):
                raw_v = _safe_u(rec.get(col) or "").strip()
                if raw_v == u"":
                    row[i] = None
                elif ftype == "LONG":
                    try:
                        row[i] = int(float(raw_v))
                    except ValueError:
                        row[i] = None
                elif ftype == "DOUBLE":
                    try:
                        row[i] = float(raw_v)
                    except ValueError:
                        row[i] = None
                else:
                    row[i] = raw_v[:254]
            cur.updateRow(row)

    print("OK Joined %d field(s) (%d/%d features matched) -> %s" % (len(added), matched, total, out_path))
    return 0


def cmd_multi_buffer(payload):
    src = payload["input"]
    out_path = payload["out"]
    dists_raw = payload.get("dists") or ""
    dists = []
    for tok in dists_raw.split(","):
        tok = tok.strip()
        if tok:
            dists.append(float(tok))
    if not dists:
        sys.stderr.write("No valid distances provided in --dists (e.g. '500,1000,2000').\n")
        return 1
    unit = payload.get("unit") or "Meters"
    dissolve = (payload.get("dissolve_option") or "ALL").upper()
    ensure_output_container(out_path, is_batch=False)
    arcpy.MultipleRingBuffer_analysis(src, out_path, dists, unit, "distance", dissolve)
    cnt = int(arcpy.GetCount_management(out_path).getOutput(0))
    print("OK Multi-ring buffer (%s %s, %d polygon(s)) -> %s" % (dists, unit, cnt, out_path))
    return 0


def cmd_thiessen(payload):
    src = payload["input"]
    out_path = payload["out"]
    ext_layer = payload.get("extent")
    ensure_output_container(out_path, is_batch=False)
    prev_ext = arcpy.env.extent
    try:
        if ext_layer:
            arcpy.env.extent = arcpy.Describe(ext_layer).extent
        arcpy.CreateThiessenPolygons_analysis(src, out_path, "ALL")
    finally:
        arcpy.env.extent = prev_ext
    cnt = int(arcpy.GetCount_management(out_path).getOutput(0))
    print("OK Created %d Thiessen polygon(s) -> %s" % (cnt, out_path))
    return 0


def _parse_search_radius_num(raw):
    if not raw:
        return None
    m = re.match(r"^\s*([0-9]+(?:\.[0-9]+)?)", str(raw))
    if not m:
        return None
    val = float(m.group(1))
    low = str(raw).lower()
    if "kilometer" in low or low.endswith("km"):
        return val * 1000.0
    return val


def cmd_near(payload):
    src = payload["input"]
    near_fc = payload["near_layer"]
    radius = payload.get("search_radius") or ""
    try:
        arcpy.Near_analysis(src, near_fc, radius if radius else None)
        print("OK Computed NEAR_FID & NEAR_DIST against %s -> %s" % (os.path.basename(near_fc), src))
        return 0
    except Exception:
        near_geoms = []
        with arcpy.da.SearchCursor(near_fc, ["OID@", "SHAPE@"]) as sc:
            for oid, g in sc:
                if g is not None:
                    near_geoms.append((int(oid), g))
        if not near_geoms:
            sys.stderr.write("Near layer has no valid geometries: %s\n" % near_fc)
            return 1
        existing = set(f.name.lower() for f in arcpy.ListFields(src))
        if "near_fid" not in existing:
            arcpy.AddField_management(src, "NEAR_FID", "LONG")
        if "near_dist" not in existing:
            arcpy.AddField_management(src, "NEAR_DIST", "DOUBLE")
        max_d = _parse_search_radius_num(radius)
        cnt = 0
        with arcpy.da.UpdateCursor(src, ["SHAPE@", "NEAR_FID", "NEAR_DIST"]) as uc:
            for row in uc:
                g = row[0]
                if g is None:
                    continue
                best_oid = -1
                best_d = -1.0
                for noid, ng in near_geoms:
                    d = float(g.distanceTo(ng))
                    if max_d is not None and d > max_d:
                        continue
                    if best_oid == -1 or d < best_d:
                        best_oid = noid
                        best_d = d
                row[1] = best_oid
                row[2] = best_d
                uc.updateRow(row)
                cnt += 1
        print("OK Computed NEAR_FID & NEAR_DIST (%d feature(s), Basic fallback) -> %s" % (cnt, src))
        return 0


def _eliminate_slivers_inplace(fc, min_area):
    desc = arcpy.Describe(fc)
    sr = getattr(desc, "spatialReference", None)
    is_geo = bool(sr and getattr(sr, "type", "") == "Geographic")
    records = []
    with arcpy.da.SearchCursor(fc, ["OID@", "SHAPE@"]) as sc:
        for oid, g in sc:
            if g is not None:
                records.append((int(oid), g, _geom_area_m2(g, is_geo)))
    slivers = [(oid, g, a) for oid, g, a in records if a < min_area]
    if not slivers:
        return 0

    sliver_oids = set(oid for oid, _, _ in slivers)
    try:
        oid_field = desc.OIDFieldName
        lyr = "geokit_elim_lyr"
        if arcpy.Exists(lyr):
            arcpy.Delete_management(lyr)
        arcpy.MakeFeatureLayer_management(fc, lyr)
        oid_csv = ",".join(str(x) for x in sorted(sliver_oids))
        arcpy.SelectLayerByAttribute_management(lyr, "NEW_SELECTION", "%s IN (%s)" % (oid_field, oid_csv))
        tmp_out = os.path.join("in_memory", "gk_elim_tmp")
        if arcpy.Exists(tmp_out):
            arcpy.Delete_management(tmp_out)
        arcpy.Eliminate_management(lyr, tmp_out, "LENGTH")
        arcpy.Delete_management(lyr)
        prev_ow = arcpy.env.overwriteOutput
        arcpy.env.overwriteOutput = True
        try:
            arcpy.CopyFeatures_management(tmp_out, fc)
        finally:
            arcpy.env.overwriteOutput = prev_ow
            if arcpy.Exists(tmp_out):
                arcpy.Delete_management(tmp_out)
        return len(sliver_oids)
    except Exception:
        keepers = dict((oid, g) for oid, g, a in records if a >= min_area)
        if not keepers:
            return 0
        eliminated_oids = set()
        for soid, sg, _ in slivers:
            sext = sg.extent
            best_k = None
            best_score = -1.0
            for koid, kg in keepers.items():
                kext = kg.extent
                if sext.XMax < kext.XMin or sext.XMin > kext.XMax or sext.YMax < kext.YMin or sext.YMin > kext.YMax:
                    continue
                try:
                    shared = sg.intersect(kg, 2)
                    score = float(shared.length) if shared else 0.0
                except Exception:
                    score = 0.0
                if score == 0.0 and not sg.disjoint(kg):
                    score = 1e-6
                if score > best_score:
                    best_score = score
                    best_k = koid
            if best_k is not None and best_score > 0.0:
                try:
                    keepers[best_k] = keepers[best_k].union(sg)
                    eliminated_oids.add(soid)
                except Exception:
                    pass
        if not eliminated_oids:
            return 0
        with arcpy.da.UpdateCursor(fc, ["OID@", "SHAPE@"]) as uc:
            for row in uc:
                oid = int(row[0])
                if oid in eliminated_oids:
                    uc.deleteRow()
                elif oid in keepers:
                    row[1] = keepers[oid]
                    uc.updateRow(row)
        return len(eliminated_oids)


def cmd_eliminate(payload):
    src = payload["input"]
    out_path = payload["out"]
    min_area = float(payload.get("min_area") or 100.0)
    ensure_output_container(out_path, is_batch=False)
    arcpy.CopyFeatures_management(src, out_path)
    removed = _eliminate_slivers_inplace(out_path, min_area)
    remaining = int(arcpy.GetCount_management(out_path).getOutput(0))
    print("OK Eliminated %d sliver polygon(s) (< %.2f m2), %d remaining -> %s" % (removed, min_area, remaining, out_path))
    return 0


def _delete_duplicates_inplace(fc, tolerance=None):
    before = int(arcpy.GetCount_management(fc).getOutput(0))
    try:
        arcpy.DeleteIdentical_management(fc, ["Shape"], tolerance if tolerance else None)
        after = int(arcpy.GetCount_management(fc).getOutput(0))
        return max(0, before - after)
    except Exception:
        seen = set()
        removed = 0
        with arcpy.da.UpdateCursor(fc, ["SHAPE@"]) as uc:
            for row in uc:
                g = row[0]
                if g is None:
                    continue
                try:
                    sig = str(g.WKB)
                except Exception:
                    c = g.centroid
                    sig = (round(c.X, 4), round(c.Y, 4), round(g.area, 4), round(g.length, 4))
                if sig in seen:
                    uc.deleteRow()
                    removed += 1
                else:
                    seen.add(sig)
        return removed


def cmd_delete_duplicates(payload):
    src = payload["input"]
    out_path = payload["out"]
    tol = payload.get("tolerance")
    ensure_output_container(out_path, is_batch=False)
    arcpy.CopyFeatures_management(src, out_path)
    removed = _delete_duplicates_inplace(out_path, tol)
    remaining = int(arcpy.GetCount_management(out_path).getOutput(0))
    print("OK Removed %d duplicate geometry feature(s), %d remaining -> %s" % (removed, remaining, out_path))
    return 0


