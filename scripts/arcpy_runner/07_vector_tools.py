def cmd_select(payload):
    src = payload["input"]
    out_path = payload["out"]
    where = payload.get("where_clause") or ""
    ensure_output_container(out_path, is_batch=False)
    arcpy.analysis.Select(src, out_path, where)
    cnt = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Selected {cnt} feature(s) ({where}) -> {out_path}")
    return 0


def cmd_export_table(payload):
    import csv

    src = payload["input"]
    out_path = payload["out"]
    parent = os.path.dirname(out_path)
    if parent:
        os.makedirs(parent, exist_ok=True)
    fields = [f.name for f in arcpy.ListFields(src) if f.type not in ("Geometry", "Blob", "Raster")]
    if not fields:
        print(f"No exportable attribute fields in {src}", file=sys.stderr)
        return 1
    rows = 0
    with open(out_path, "w", encoding="utf-8", newline="") as fh:
        writer = csv.writer(fh)
        writer.writerow(fields)
        with arcpy.da.SearchCursor(src, fields) as cur:
            for row in cur:
                writer.writerow(["" if v is None else v for v in row])
                rows += 1
    print(f"OK Exported {rows} row(s) x {len(fields)} col(s) -> {out_path}")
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
                print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
                continue
            err = _check_safe_output(dst, [src], overwrite)
            if err:
                failures += 1
                print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {err}", file=sys.stderr)
                continue
            try:
                arcpy.management.CopyFeatures(src, dst)
                print(f"[{idx}/{len(items)}] OK   Flattened 2D {os.path.basename(src)} -> {dst}")
            except Exception as exc:
                failures += 1
                print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    finally:
        arcpy.env.outputZFlag = prev_z
        arcpy.env.outputMFlag = prev_m
    return 1 if failures else 0


def cmd_define_crs(payload):
    src = payload["input"]
    epsg = int(payload["epsg"])
    sr = arcpy.SpatialReference(epsg)
    arcpy.management.DefineProjection(src, sr)
    print(f"OK Defined CRS EPSG:{epsg} ({sr.name}) -> {src}")
    return 0


def cmd_split(payload):
    src = payload["input"]
    req_field = payload["field"]
    out_dir = payload["out"]
    os.makedirs(out_dir, exist_ok=True)
    existing = {f.name.lower(): f for f in arcpy.ListFields(src)}
    fobj = existing.get(req_field.lower())
    if not fobj:
        print(f"Field '{req_field}' not found in {src}", file=sys.stderr)
        return 1
    fname = fobj.name
    is_str = fobj.type == "String"
    delim = arcpy.AddFieldDelimiters(src, fname)
    vals = []
    seen = set()
    with arcpy.da.SearchCursor(src, [fname]) as cur:
        for (v,) in cur:
            if v is None:
                continue
            sv = str(v).strip()
            if sv and sv not in seen:
                seen.add(sv)
                vals.append(v)
    if not vals:
        print(f"No non-empty values found in field '{fname}'.", file=sys.stderr)
        return 1
    overwrite = _is_overwrite(payload)
    used_dsts = set()
    for idx, v in enumerate(vals, 1):
        safe = sanitize_gdb_name(str(v))
        dst = _unique_output_path(os.path.join(out_dir, f"{safe}.shp"), used_dsts)
        err = _check_safe_output(dst, [src], overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
        if is_str:
            esc = str(v).replace("'", "''")
            where = f"{delim} = '{esc}'"
        else:
            where = f"{delim} = {v}"
        arcpy.analysis.Select(src, dst, where)
        print(f"[{idx}/{len(vals)}] OK   {fname}={v} -> {dst}")
    return 0


def cmd_clean_fields(payload):
    src = payload["input"]
    keep_raw = payload.get("keep_fields")
    drop_raw = payload.get("drop_fields")
    fields = arcpy.ListFields(src)
    removable = [f.name for f in fields if not f.required and f.type not in ("OID", "Geometry")]
    if keep_raw:
        keep_set = {s.strip().lower() for s in keep_raw.split(",") if s.strip()}
        to_drop = [n for n in removable if n.lower() not in keep_set]
    elif drop_raw:
        drop_set = {s.strip().lower() for s in drop_raw.split(",") if s.strip()}
        to_drop = [n for n in removable if n.lower() in drop_set]
    else:
        junk_re = re.compile(r"^(fid_.*|orig_fid|shape_le_.*|shape_ar_.*|objectid_.*|id_\d+)$", re.I)
        to_drop = [n for n in removable if junk_re.match(n)]
    if not to_drop:
        print(f"No matching fields to drop in {src}.")
        return 0
    arcpy.management.DeleteField(src, to_drop)
    print(f"OK Dropped {len(to_drop)} field(s) ({', '.join(to_drop)}) from {src}")
    return 0


def cmd_explode(payload):
    src = payload["input"]
    out_path = payload["out"]
    ensure_output_container(out_path, is_batch=False)
    arcpy.management.MultipartToSinglepart(src, out_path)
    cnt = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Exploded multipart -> singlepart ({cnt} feature(s)) -> {out_path}")
    return 0


def cmd_centroid(payload):
    src = payload["input"]
    out_path = payload["out"]
    inside = bool(payload.get("inside", False))
    ensure_output_container(out_path, is_batch=False)
    try:
        arcpy.management.FeatureToPoint(src, out_path, "INSIDE" if inside else "CENTROID")
    except Exception:
        # License-independent fallback (works on ArcGIS Basic!)
        desc = arcpy.Describe(src)
        sr = getattr(desc, "spatialReference", None)
        parent = os.path.dirname(out_path) or "."
        name = os.path.basename(out_path)
        arcpy.management.CreateFeatureclass(parent, name, "POINT", template=src, spatial_reference=sr)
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
    cnt = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Created {cnt} centroid point(s) -> {out_path}")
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
    non_empty = [v.strip() for v in values if v is not None and str(v).strip() != ""]
    if not non_empty:
        return "TEXT", 64
    all_int = True
    all_float = True
    max_len = 16
    for s in non_empty:
        max_len = max(max_len, len(s))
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
    clean = re.sub(r"[^A-Za-z0-9_]", "_", raw_name.strip())
    if not clean or clean[0].isdigit():
        clean = "F_" + clean
    max_len = 10 if is_shp else 60
    cand = clean[:max_len]
    idx = 1
    while cand.lower() in existing_lower:
        suf = f"_{idx}"
        cand = clean[: max(1, max_len - len(suf))] + suf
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

    in_fields = {f.name.lower(): f.name for f in arcpy.ListFields(src)}
    if in_field_req.lower() not in in_fields:
        print(f"Input key field '{in_field_req}' not found in {src}", file=sys.stderr)
        return 1
    in_key = in_fields[in_field_req.lower()]

    with open(csv_path, "r", encoding="utf-8-sig", newline="") as fh:
        reader = csv.DictReader(fh)
        if not reader.fieldnames:
            print(f"CSV table has no header row: {csv_path}", file=sys.stderr)
            return 1
        csv_map = {c.strip().lower(): c for c in reader.fieldnames if c}
        if join_field_req.lower() not in csv_map:
            print(f"Join key column '{join_field_req}' not found in {csv_path}", file=sys.stderr)
            return 1
        join_col = csv_map[join_field_req.lower()]
        extra_cols = [c for c in reader.fieldnames if c and c != join_col]
        lookup = {}
        col_samples = {c: [] for c in extra_cols}
        for row in reader:
            k_raw = row.get(join_col)
            if k_raw is None:
                continue
            k = str(k_raw).strip().lower()
            if not k:
                continue
            lookup[k] = row
            for c in extra_cols:
                col_samples[c].append(row.get(c, ""))

    if not extra_cols:
        print("CSV table has no extra columns to join beyond key column.", file=sys.stderr)
        return 1

    arcpy.management.CopyFeatures(src, out_path)
    is_shp = out_path.lower().endswith(".shp")
    existing_lower = {f.name.lower() for f in arcpy.ListFields(out_path)}
    added = []  # (csv_col, out_field, ftype)
    for col in extra_cols:
        ftype, flen = _infer_csv_field_type(col_samples[col])
        out_f = _unique_field_name(col, existing_lower, is_shp)
        if ftype == "TEXT":
            arcpy.management.AddField(out_path, out_f, "TEXT", field_length=flen)
        else:
            arcpy.management.AddField(out_path, out_f, ftype)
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
            rec = lookup.get(str(k_val).strip().lower())
            if not rec:
                continue
            matched += 1
            for i, (col, _, ftype) in enumerate(added, 1):
                raw_v = (rec.get(col) or "").strip()
                if raw_v == "":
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

    print(f"OK Joined {len(added)} field(s) ({matched}/{total} features matched) -> {out_path}")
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
        print("No valid distances provided in --dists (e.g. '500,1000,2000').", file=sys.stderr)
        return 1
    unit = payload.get("unit") or "Meters"
    dissolve = (payload.get("dissolve_option") or "ALL").upper()
    ensure_output_container(out_path, is_batch=False)
    arcpy.analysis.MultipleRingBuffer(src, out_path, dists, unit, "distance", dissolve)
    cnt = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Multi-ring buffer ({dists} {unit}, {cnt} polygon(s)) -> {out_path}")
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
        arcpy.analysis.CreateThiessenPolygons(src, out_path, "ALL")
    finally:
        arcpy.env.extent = prev_ext
    cnt = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Created {cnt} Thiessen polygon(s) -> {out_path}")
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
        arcpy.analysis.Near(src, near_fc, radius if radius else None)
        print(f"OK Computed NEAR_FID & NEAR_DIST against {os.path.basename(near_fc)} -> {src}")
        return 0
    except Exception:
        # License-independent fallback (works on ArcGIS Basic!)
        near_geoms = []
        with arcpy.da.SearchCursor(near_fc, ["OID@", "SHAPE@"]) as sc:
            for oid, g in sc:
                if g is not None:
                    near_geoms.append((int(oid), g))
        if not near_geoms:
            print(f"Near layer has no valid geometries: {near_fc}", file=sys.stderr)
            return 1
        existing = {f.name.lower() for f in arcpy.ListFields(src)}
        if "near_fid" not in existing:
            arcpy.management.AddField(src, "NEAR_FID", "LONG")
        if "near_dist" not in existing:
            arcpy.management.AddField(src, "NEAR_DIST", "DOUBLE")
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
        print(f"OK Computed NEAR_FID & NEAR_DIST ({cnt} feature(s), Basic fallback) -> {src}")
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

    # Try ArcGIS Eliminate_management first (Advanced license)
    sliver_oids = {oid for oid, _, _ in slivers}
    try:
        oid_field = desc.OIDFieldName
        lyr = "geokit_elim_lyr"
        if arcpy.Exists(lyr):
            arcpy.management.Delete(lyr)
        arcpy.management.MakeFeatureLayer(fc, lyr)
        oid_csv = ",".join(str(x) for x in sorted(sliver_oids))
        arcpy.management.SelectLayerByAttribute(lyr, "NEW_SELECTION", f"{oid_field} IN ({oid_csv})")
        tmp_out = os.path.join("in_memory", "gk_elim_tmp")
        if arcpy.Exists(tmp_out):
            arcpy.management.Delete(tmp_out)
        arcpy.management.Eliminate(lyr, tmp_out, "LENGTH")
        arcpy.management.Delete(lyr)
        prev_ow = arcpy.env.overwriteOutput
        arcpy.env.overwriteOutput = True
        try:
            arcpy.management.CopyFeatures(tmp_out, fc)
        finally:
            arcpy.env.overwriteOutput = prev_ow
            if arcpy.Exists(tmp_out):
                arcpy.management.Delete(tmp_out)
        return len(sliver_oids)
    except Exception:
        # License-independent Basic fallback: merge each sliver into longest-shared-border non-sliver neighbor
        keepers = {oid: g for oid, g, a in records if a >= min_area}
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
                    shared = sg.intersect(kg, 2)  # 2 = polyline shared boundary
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
    arcpy.management.CopyFeatures(src, out_path)
    removed = _eliminate_slivers_inplace(out_path, min_area)
    remaining = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Eliminated {removed} sliver polygon(s) (< {min_area:.2f} m2), {remaining} remaining -> {out_path}")
    return 0


def _delete_duplicates_inplace(fc, tolerance=None):
    before = int(arcpy.management.GetCount(fc)[0])
    try:
        arcpy.management.DeleteIdentical(fc, ["Shape"], tolerance if tolerance else None)
        after = int(arcpy.management.GetCount(fc)[0])
        return max(0, before - after)
    except Exception:
        # License-independent fallback (works on ArcGIS Basic!)
        seen = set()
        removed = 0
        with arcpy.da.UpdateCursor(fc, ["SHAPE@"]) as uc:
            for (g,) in uc:
                if g is None:
                    continue
                try:
                    sig = g.WKB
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
    arcpy.management.CopyFeatures(src, out_path)
    removed = _delete_duplicates_inplace(out_path, tol)
    remaining = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Removed {removed} duplicate geometry feature(s), {remaining} remaining -> {out_path}")
    return 0


