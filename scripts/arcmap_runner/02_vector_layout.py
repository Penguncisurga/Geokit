def cmd_info(payload):
    items = collect_datasets(payload["input"], include_rasters=True)
    results = []
    for ds_path, kind in items:
        desc = arcpy.Describe(ds_path)
        sr = getattr(desc, "spatialReference", None)
        entry = {
            "name": os.path.basename(ds_path),
            "path": ds_path,
            "kind": kind,
            "crs": sr.name if sr else "Unknown",
            "epsg": sr.factoryCode if (sr and getattr(sr, "factoryCode", 0)) else None,
        }
        if kind == "vector":
            entry["geometry_type"] = getattr(desc, "shapeType", "Unknown")
            entry["feature_count"] = int(arcpy.GetCount_management(ds_path).getOutput(0))
            entry["fields"] = [f.name for f in arcpy.ListFields(ds_path)]
        else:
            entry["band_count"] = getattr(desc, "bandCount", None)
            entry["pixel_type"] = getattr(desc, "pixelType", None)
        results.append(entry)

    if payload.get("json"):
        print(json.dumps(results, indent=2))
        return 0
    if not results:
        print("No GIS datasets found.")
        return 0
    for item in results:
        epsg_str = ("EPSG:%s" % item["epsg"]) if item["epsg"] else "No EPSG"
        if item["kind"] == "vector":
            print(
                "- %s [%s] | %s features | %s (%s)"
                % (item["name"], item["geometry_type"], item["feature_count"], item["crs"], epsg_str)
            )
            print("    Fields: %s" % ", ".join(item["fields"]))
        else:
            print(
                "- %s [Raster, %s band(s)] | %s (%s)"
                % (item["name"], item["band_count"], item["crs"], epsg_str)
            )
    return 0


def cmd_project(payload):
    items = collect_datasets(payload["input"], include_rasters=True)
    if not items:
        print("No datasets found to project.")
        return 0
    sr = arcpy.SpatialReference(int(payload["epsg"]))
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, (src, kind) in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, kind, payload["out"], ctype)
            if kind == "vector":
                arcpy.Project_management(src, dst, sr)
            else:
                arcpy.ProjectRaster_management(src, dst, sr)
            print("[%d/%d] OK   %s -> %s" % (idx, len(items), os.path.basename(src), dst))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    print("Summary: %d succeeded, %d failed." % (len(items) - failures, failures))
    return 1 if failures else 0


def cmd_clip(payload):
    items = collect_datasets(payload["input"], include_rasters=True)
    if not items:
        print("No datasets found to clip.")
        return 0
    aoi = payload["aoi"]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, (src, kind) in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, kind, payload["out"], ctype)
            if kind == "vector":
                arcpy.Clip_analysis(src, aoi, dst)
            else:
                arcpy.Clip_management(src, "#", dst, aoi, "#", "ClippingGeometry", "NO_MAINTAIN_EXTENT")
            print("[%d/%d] OK   %s -> %s" % (idx, len(items), os.path.basename(src), dst))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    print("Summary: %d succeeded, %d failed." % (len(items) - failures, failures))
    return 1 if failures else 0


def cmd_merge(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if len(items) < 2:
        sys.stderr.write("Need at least 2 vector datasets to merge.\n")
        return 1
    ensure_output_container(payload["out"], is_batch=False)
    arcpy.Merge_management(items, payload["out"])
    print("OK Merged %d dataset(s) -> %s" % (len(items), payload["out"]))
    return 0


def cmd_pack(payload):
    include_rasters = bool(payload.get("include_rasters", False))
    items = collect_datasets(payload["input"], include_rasters=include_rasters)
    if not items:
        print("No datasets found to pack.")
        return 0
    out_gdb = payload["out"]
    if not out_gdb.lower().endswith(".gdb"):
        out_gdb = out_gdb + ".gdb"
    ensure_output_container(out_gdb, is_batch=True)
    failures = 0
    for idx, (src, kind) in enumerate(items, 1):
        name = sanitize_gdb_name(src)
        try:
            if kind == "vector":
                arcpy.FeatureClassToFeatureClass_conversion(src, out_gdb, name)
            else:
                arcpy.RasterToGeodatabase_conversion(src, out_gdb)
            print("[%d/%d] OK   %s -> %s\\%s" % (idx, len(items), os.path.basename(src), out_gdb, name))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    print("Summary: %d packed, %d failed." % (len(items) - failures, failures))
    return 1 if failures else 0


def cmd_unpack(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No feature classes found to unpack.")
        return 0
    out_dir = payload["out"]
    if not os.path.exists(out_dir):
        os.makedirs(out_dir)
    failures = 0
    for idx, src in enumerate(items, 1):
        name = os.path.basename(src)
        try:
            arcpy.FeatureClassToShapefile_conversion(src, out_dir)
            print("[%d/%d] OK   %s -> %s\\%s.shp" % (idx, len(items), name, out_dir, name))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), name, exc))
    print("Summary: %d unpacked, %d failed." % (len(items) - failures, failures))
    return 1 if failures else 0


def cmd_repair(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            arcpy.RepairGeometry_management(src, "DELETE_NULL")
            print("[%d/%d] OK   Repaired %s" % (idx, len(items), os.path.basename(src)))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    print("Summary: %d repaired, %d failed." % (len(items) - failures, failures))
    return 1 if failures else 0


def cmd_buffer(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    dissolve_opt = "ALL" if payload.get("dissolve") else "NONE"
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.Buffer_analysis(src, dst, payload["dist"], dissolve_option=dissolve_opt)
            print("[%d/%d] OK   %s -> %s" % (idx, len(items), os.path.basename(src), dst))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    return 1 if failures else 0


def cmd_dissolve(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    fields = [f.strip() for f in payload["field"].split(",") if f.strip()]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.Dissolve_management(src, dst, fields)
            print("[%d/%d] OK   %s -> %s" % (idx, len(items), os.path.basename(src), dst))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    return 1 if failures else 0


def _safe_shape_type(src):
    try:
        return arcpy.Describe(src).shapeType
    except Exception:
        tmp = "geokit_desc_tmp_lyr"
        if arcpy.Exists(tmp):
            arcpy.Delete_management(tmp)
        arcpy.MakeFeatureLayer_management(src, tmp)
        try:
            return arcpy.Describe(tmp).shapeType
        finally:
            if arcpy.Exists(tmp):
                arcpy.Delete_management(tmp)


def cmd_calc_geom(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    unit_req = (payload.get("unit") or "").lower()
    custom_field = payload.get("field")
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            shape_type = _safe_shape_type(src)
            if shape_type == "Polygon":
                unit = unit_req or "ha"
                area_map = {
                    "ha": ("!shape.geodesicArea@hectares!", "AREA_HA"),
                    "m2": ("!shape.geodesicArea@squaremeters!", "AREA_M2"),
                    "km2": ("!shape.geodesicArea@squarekilometers!", "AREA_KM2"),
                }
                expr, default_field = area_map[unit]
                field_name = custom_field or default_field
            elif shape_type == "Polyline":
                unit = unit_req or "km"
                len_map = {
                    "km": ("!shape.geodesicLength@kilometers!", "LEN_KM"),
                    "m": ("!shape.geodesicLength@meters!", "LEN_M"),
                }
                expr, default_field = len_map[unit]
                field_name = custom_field or default_field
            else:
                print("[%d/%d] SKIP %s (%s)" % (idx, len(items), os.path.basename(src), shape_type))
                continue
            existing = [f.name.upper() for f in arcpy.ListFields(src)]
            if field_name.upper() not in existing:
                arcpy.AddField_management(src, field_name, "DOUBLE")
            arcpy.CalculateField_management(src, field_name, expr, "PYTHON_9.3")
            print("[%d/%d] OK   %s -> calculated %s" % (idx, len(items), os.path.basename(src), field_name))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    return 1 if failures else 0


def cmd_intersect(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    overlay = payload["overlay"]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.Intersect_analysis([src, overlay], dst)
            print("[%d/%d] OK   %s -> %s" % (idx, len(items), os.path.basename(src), dst))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    return 1 if failures else 0


def cmd_erase(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    mask = payload["overlay"]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.Erase_analysis(src, mask, dst)
            print("[%d/%d] OK   %s -> %s" % (idx, len(items), os.path.basename(src), dst))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    return 1 if failures else 0


def cmd_spatial_join(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    join_fc = payload["overlay"]
    match_opt = (payload.get("match_option") or "intersect").upper()
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.SpatialJoin_analysis(src, join_fc, dst, match_option=match_opt)
            print("[%d/%d] OK   %s -> %s" % (idx, len(items), os.path.basename(src), dst))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[%d/%d] ERR  %s: %s\n" % (idx, len(items), os.path.basename(src), exc))
    return 1 if failures else 0


def cmd_layout_list(payload):
    mxd_files = collect_mxd_files(payload["input"])
    results = []
    for mxd_path in mxd_files:
        mxd = arcpy.mapping.MapDocument(mxd_path)
        results.append({
            "project": os.path.basename(mxd_path),
            "project_path": mxd_path,
            "layout": mxd.title or os.path.splitext(os.path.basename(mxd_path))[0],
            "page_width": mxd.pageSize.width,
            "page_height": mxd.pageSize.height,
        })
        del mxd
    if payload.get("json"):
        print(json.dumps(results, indent=2))
        return 0
    for item in results:
        print("- [%s] %s (%s x %s)" % (item["project"], item["layout"], item["page_width"], item["page_height"]))
    return 0


def cmd_layout_export(payload):
    mxd_files = collect_mxd_files(payload["input"])
    out_dir = payload["out"]
    if not os.path.exists(out_dir):
        os.makedirs(out_dir)
    fmt = (payload.get("format") or "pdf").lower()
    dpi = int(payload.get("dpi") or 300)
    ext = "jpg" if fmt == "jpeg" else fmt
    exported = 0
    failures = 0
    overwrite = _is_overwrite(payload)
    used_files = set()
    for mxd_path in mxd_files:
        stem = sanitize_gdb_name(mxd_path)
        out_file = _unique_output_path(os.path.join(out_dir, "%s.%s" % (stem, ext)), used_files)
        err = _check_safe_output(out_file, [mxd_path], overwrite)
        if err:
            failures += 1
            sys.stderr.write("[ERR] %s: %s\n" % (os.path.basename(mxd_path), err))
            continue
        try:
            mxd = arcpy.mapping.MapDocument(mxd_path)
            if ext == "pdf":
                arcpy.mapping.ExportToPDF(mxd, out_file, resolution=dpi)
            elif ext == "png":
                arcpy.mapping.ExportToPNG(mxd, out_file, resolution=dpi)
            elif ext == "jpg":
                arcpy.mapping.ExportToJPEG(mxd, out_file, resolution=dpi)
            del mxd
            exported += 1
            print("[OK]  %s -> %s" % (os.path.basename(mxd_path), out_file))
        except Exception as exc:
            failures += 1
            sys.stderr.write("[ERR] %s: %s\n" % (os.path.basename(mxd_path), exc))
    print("Summary: %d MXD(s) exported (%d DPI, %s), %d failed." % (exported, dpi, fmt.upper(), failures))
    return 1 if failures else 0


def cmd_map_broken_links(payload):
    mxd_files = collect_mxd_files(payload["input"])
    broken = []
    for mxd_path in mxd_files:
        mxd = arcpy.mapping.MapDocument(mxd_path)
        for lyr in arcpy.mapping.ListBrokenDataSources(mxd):
            ds = ""
            try:
                ds = lyr.dataSource
            except Exception:
                ds = "(unavailable)"
            broken.append({
                "project": os.path.basename(mxd_path),
                "project_path": mxd_path,
                "layer": lyr.longName,
                "data_source": ds,
            })
        del mxd
    if payload.get("json"):
        print(json.dumps(broken, indent=2))
        return 0
    if not broken:
        print("All MXD layers have valid data sources! No broken links found.")
        return 0
    for item in broken:
        print("[BROKEN] %s | Layer: %s | Source: %s" % (item["project"], item["layer"], item["data_source"]))
    return 0


def cmd_map_fix_links(payload):
    mxd_path = payload["input"]
    mxd = arcpy.mapping.MapDocument(mxd_path)
    mxd.findAndReplaceWorkspacePaths(payload["find"], payload["replace"])
    out_path = payload.get("out")
    if out_path:
        parent = os.path.dirname(out_path)
        if parent and not os.path.exists(parent):
            os.makedirs(parent)
        mxd.saveACopy(out_path)
        print("OK Updated MXD workspace paths and saved copy -> %s" % out_path)
    else:
        mxd.save()
        print("OK Updated MXD workspace paths and saved -> %s" % mxd_path)
    del mxd
    return 0


