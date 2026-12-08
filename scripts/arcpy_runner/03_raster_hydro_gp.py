def checkout_spatial_analyst():
    if arcpy.CheckExtension("Spatial") != "Available":
        raise RuntimeError(
            "ArcGIS Spatial Analyst extension is not available/licensed. "
            "Tip: For slope/aspect/hillshade or mosaic without Spatial Analyst, use `--engine gdal`."
        )
    arcpy.CheckOutExtension("Spatial")


def cmd_raster_mosaic(payload):
    rasters = [p for p, kind in collect_datasets(payload["input"], include_rasters=True) if kind == "raster"]
    if not rasters:
        print("No raster datasets found to mosaic.", file=sys.stderr)
        return 1
    out_path = payload["out"]
    out_dir = os.path.dirname(out_path) or "."
    os.makedirs(out_dir, exist_ok=True)
    out_name = os.path.basename(out_path)
    desc = arcpy.Describe(rasters[0])
    bands = getattr(desc, "bandCount", 1) or 1
    arcpy.management.MosaicToNewRaster(
        input_rasters=rasters,
        output_location=out_dir,
        raster_dataset_name_with_extension=out_name,
        pixel_type="32_BIT_FLOAT",
        number_of_bands=bands,
        mosaic_method="LAST",
    )
    print(f"OK Mosaicked {len(rasters)} raster(s) -> {out_path}")
    return 0


def cmd_raster_terrain(payload):
    checkout_spatial_analyst()
    from arcpy import sa

    dem = payload["input"]
    out_dir = payload["out"]
    os.makedirs(out_dir, exist_ok=True)
    stem = sanitize_gdb_name(dem)

    if payload.get("slope"):
        dst = os.path.join(out_dir, f"{stem}_slope.tif")
        sa.Slope(dem, "DEGREE").save(dst)
        print(f"[OK] Slope     -> {dst}")
    if payload.get("aspect"):
        dst = os.path.join(out_dir, f"{stem}_aspect.tif")
        sa.Aspect(dem).save(dst)
        print(f"[OK] Aspect    -> {dst}")
    if payload.get("hillshade"):
        dst = os.path.join(out_dir, f"{stem}_hillshade.tif")
        sa.Hillshade(dem).save(dst)
        print(f"[OK] Hillshade -> {dst}")
    return 0


def cmd_raster_zonal_stats(payload):
    checkout_spatial_analyst()
    from arcpy import sa

    raster = payload["input"]
    zones = payload["zones"]
    zone_field = payload["zone_field"]
    out_path = payload["out"]
    parent = os.path.dirname(out_path) or "."
    os.makedirs(parent, exist_ok=True)
    percentiles = payload.get("percentiles") or []
    coverage = bool(payload.get("coverage"))
    extra = {"percentile_values": [float(p) for p in percentiles]} if percentiles else {}

    if out_path.lower().endswith(".csv") or coverage:
        tmp_tbl = os.path.join(arcpy.env.scratchGDB, "geokit_zonal_tmp")
        sa.ZonalStatisticsAsTable(zones, zone_field, raster, tmp_tbl, "DATA", "ALL", **extra)
        if coverage:
            _add_zone_coverage(tmp_tbl, zones, zone_field, raster)
        arcpy.conversion.TableToTable(tmp_tbl, parent, os.path.basename(out_path))
        arcpy.management.Delete(tmp_tbl)
    else:
        sa.ZonalStatisticsAsTable(zones, zone_field, raster, out_path, "DATA", "ALL", **extra)
    print(f"OK Zonal statistics saved -> {out_path}")
    return 0


def _coverage_pct(valid, total):
    """Share of a zone's cells that hold a value, in percent (None for a zone with no cell)."""
    if not total:
        return None
    return 100.0 * float(valid) / float(total)


def _add_zone_coverage(table, zones, zone_field, raster):
    """Adds ZONE_CELLS (cells of the zone on the value raster's grid, NoData or not) and
    COVER_PCT (COUNT / ZONE_CELLS x 100) to a ZonalStatisticsAsTable table."""
    from arcpy import sa

    sr = arcpy.Describe(raster).spatialReference
    cell = float(arcpy.Describe(raster).meanCellWidth)
    totals_tbl = os.path.join(arcpy.env.scratchGDB, "geokit_zonal_cells")
    with arcpy.EnvManager(snapRaster=raster, cellSize=raster, extent=zones, outputCoordinateSystem=sr):
        ones = sa.CreateConstantRaster(1, "INTEGER", cell)
        sa.ZonalStatisticsAsTable(zones, zone_field, ones, totals_tbl, "DATA", "SUM")
    with arcpy.da.SearchCursor(totals_tbl, [zone_field, "SUM"]) as cur:
        totals = {z: int(s) for z, s in cur}
    arcpy.management.Delete(totals_tbl)
    arcpy.management.AddField(table, "ZONE_CELLS", "LONG")
    arcpy.management.AddField(table, "COVER_PCT", "DOUBLE")
    with arcpy.da.UpdateCursor(table, [zone_field, "COUNT", "ZONE_CELLS", "COVER_PCT"]) as cur:
        for z, count, _, _ in cur:
            total = totals.get(z)
            cur.updateRow([z, count, total, _coverage_pct(count, total)])


def cmd_hydro_delineate(payload):
    checkout_spatial_analyst()
    from arcpy import sa

    dem = payload["dem"]
    out_dir = payload["out"]
    threshold = int(payload.get("threshold") or 1000)
    pour_point = payload.get("pour_point")
    snap_dist = float(payload.get("snap_dist") or 100.0)
    os.makedirs(out_dir, exist_ok=True)

    print("[1/5] Filling DEM sinks...")
    filled_path = os.path.join(out_dir, "01_dem_filled.tif")
    filled = sa.Fill(dem)
    filled.save(filled_path)

    print("[2/5] Computing D8 Flow Direction...")
    fdir_path = os.path.join(out_dir, "02_flow_dir.tif")
    fdir = sa.FlowDirection(filled, "NORMAL")
    fdir.save(fdir_path)

    print("[3/5] Computing Flow Accumulation...")
    facc_path = os.path.join(out_dir, "03_flow_acc.tif")
    facc = sa.FlowAccumulation(fdir)
    facc.save(facc_path)

    print(f"[4/5] Extracting Stream Network (threshold >= {threshold} cells)...")
    streams_shp = os.path.join(out_dir, "streams.shp")
    stream_ras = sa.Con(facc >= threshold, 1)
    streams_ok = False
    try:
        sa.StreamToFeature(stream_ras, fdir, streams_shp, "SIMPLIFY")
        if arcpy.Exists(streams_shp) and int(arcpy.management.GetCount(streams_shp)[0]) > 0:
            streams_ok = True
            print(f"      -> {streams_shp}")
        else:
            print(f"      [WARN] Stream feature class is empty at threshold {threshold} (try a lower --threshold).")
    except Exception as exc:
        print(f"      [WARN] No streams extracted at threshold {threshold} ({exc})")

    if pour_point:
        print(f"[5/5] Snapping pour point ({snap_dist} map units) & delineating watershed...")
        snapped = sa.SnapPourPoint(pour_point, facc, snap_dist)
        ws_ras = sa.Watershed(fdir, snapped)
        ws_tif = os.path.join(out_dir, "watershed.tif")
        ws_ras.save(ws_tif)
        ws_shp = os.path.join(out_dir, "watershed.shp")
        arcpy.conversion.RasterToPolygon(ws_ras, ws_shp, "SIMPLIFY", "VALUE")
        print(f"      -> {ws_shp}")
    else:
        print("[5/5] No --pour-point provided; skipping single-outlet watershed polygon.")
        print("      Tip: Pass `--pour-point <outlet.shp>` or run `geokit hydro basin`.")

    if streams_ok:
        print(f"OK Hydrology delineation complete -> {out_dir}")
    else:
        print(f"PARTIAL Hydrology outputs written to {out_dir}, but stream network was NOT extracted (lower --threshold).")
    return 0


def cmd_hydro_basin(payload):
    checkout_spatial_analyst()
    from arcpy import sa

    dem = payload["dem"]
    out_dir = payload["out"]
    os.makedirs(out_dir, exist_ok=True)

    print("[1/4] Filling DEM sinks...")
    filled = sa.Fill(dem)
    filled.save(os.path.join(out_dir, "dem_filled.tif"))

    print("[2/4] Computing D8 Flow Direction...")
    fdir = sa.FlowDirection(filled, "NORMAL")
    fdir.save(os.path.join(out_dir, "flow_dir.tif"))

    print("[3/4] Delineating all drainage basins...")
    basin_ras = sa.Basin(fdir)
    basin_ras.save(os.path.join(out_dir, "basins.tif"))

    print("[4/4] Converting basins to polygon shapefile...")
    basins_shp = os.path.join(out_dir, "basins.shp")
    arcpy.conversion.RasterToPolygon(basin_ras, basins_shp, "SIMPLIFY", "VALUE")
    print(f"OK Drainage basins saved -> {basins_shp}")
    return 0


def auto_checkout_extension(tool_name: str):
    lower = tool_name.lower()
    ext_map = [
        ("_sa", "Spatial"),
        ("_3d", "3D"),
        ("_na", "Network"),
        ("_ia", "ImageAnalyst"),
        ("_ga", "GeoStats"),
        ("_ta", "Tracking"),
        ("_ba", "Business"),
    ]
    for suffix, ext_name in ext_map:
        if lower.endswith(suffix):
            try:
                if arcpy.CheckExtension(ext_name) == "Available":
                    arcpy.CheckOutExtension(ext_name)
            except Exception:
                pass
            return


def cmd_gp_tools(payload):
    pattern = payload.get("input") or "*"
    if "*" not in pattern:
        pattern = f"*{pattern}*"
    tools = sorted(arcpy.ListTools(pattern) or [])
    if payload.get("json"):
        print(json.dumps({"pattern": pattern, "count": len(tools), "tools": tools}, indent=2))
        return 0
    print(f"Found {len(tools)} ArcGIS Pro tool(s) matching '{pattern}':")
    for t in tools[:150]:
        print(f"  - {t}")
    if len(tools) > 150:
        print(f"  ... ({len(tools) - 150} more; narrow your search keyword)")
    return 0


def cmd_gp_tool_usage(payload):
    tool = payload.get("tool") or ""
    print(arcpy.Usage(tool))
    return 0


_GP_PATH_EXTS = {
    ".shp", ".gdb", ".tif", ".tiff", ".img", ".gpkg", ".geojson", ".json",
    ".csv", ".dbf", ".kml", ".kmz", ".gpx", ".lyr", ".lyrx", ".mxd", ".aprx",
    ".pdf", ".png", ".jpg", ".jpeg", ".asc", ".txt", ".fgb",
}


def _maybe_absolutize_gp_arg(arg, base_cwd=None):
    if not isinstance(arg, str):
        return arg
    s = arg.strip()
    if not s or os.path.isabs(s) or s.startswith(("http://", "https://", "in_memory\\", "in_memory/", "memory\\", "memory/")):
        return arg
    # Never touch expressions or SQL ("!POP! / !AREA!", "NAME = 'A/B'", "[POP]/[AREA]").
    # Parentheses and '+' are allowed: they occur in real file names ("roads (1).shp").
    if any(ch in s for ch in ("!", "=", "'", '"', ";", "<", ">", "*", "[", "]")):
        return arg
    root = base_cwd or os.getcwd()
    cand = os.path.normpath(os.path.join(root, s))
    ext = os.path.splitext(s)[1].lower()
    has_sep = ("\\" in s) or ("/" in s)
    lower = s.lower()
    # 1. Real paths first (N2): a known GIS extension, a .gdb dataset, or an existing
    #    file/folder. A bare word with neither separator nor extension ("data", ".") is a
    #    field or keyword even if a file of that name happens to exist (L2).
    if ext in _GP_PATH_EXTS or ".gdb\\" in lower or ".gdb/" in lower:
        return cand
    if (has_sep or ext) and os.path.exists(cand):
        return cand
    # 2. Not-yet-existing outputs: an explicit ./ or ../ prefix, or a separator path that
    #    has no spaces, is not a date ("1/1/2020", "12/25/2020 10:30:00") and either uses
    #    backslashes or points into an existing folder ("hasil/klip"), so that keywords
    #    such as "POP/AREA" or "ALL/NONE" stay as they are.
    if s.startswith(("./", ".\\", "../", "..\\")):
        return cand
    if not has_sep or s.startswith("-") or any(ch.isspace() for ch in s) or "(" in s or ")" in s or "+" in s:
        return arg
    if "\\" not in s:
        parts = s.split("/")
        if all(p.isdigit() for p in parts):
            return arg
        if not os.path.isdir(os.path.dirname(cand)):
            return arg
    return cand


def cmd_gp_run(payload):
    tool = (payload.get("tool") or "").strip()
    args = payload.get("args") or []
    base_cwd = payload.get("cwd") or None
    if not tool or tool.startswith("_") or not tool[0].isalpha() or not all(c.isalnum() or c == "_" for c in tool):
        print(f"Invalid ArcPy tool name '{tool}'.", file=sys.stderr)
        return 1
    auto_checkout_extension(tool)
    fn = getattr(arcpy, tool, None)
    if fn is None:
        fn = getattr(arcpy.gp, tool, None)
    if fn is None or not callable(fn) or isinstance(fn, type):
        print(f"Unknown ArcPy tool '{tool}'. Run `geokit gp tools <keyword>` to search.", file=sys.stderr)
        return 1
    norm_args = [_maybe_absolutize_gp_arg(a, base_cwd) for a in args]
    res = fn(*norm_args)
    out_val = res.getOutput(0) if res else ""
    print(f"OK {tool} completed" + (f" -> {out_val}" if out_val else ""))
    return 0

# --- gp model-info / model-run: ModelBuilder models and script tools in a toolbox -------
# Kept free of f-strings: the same block is used by the ArcMap (Python 2.7) runner.
_MODEL_TOOLBOX_EXTS = (".atbx", ".tbx", ".pyt")


def _import_model_toolbox(path):
    """Import a .atbx/.tbx/.pyt and return (module, alias); ValueError if it cannot be used."""
    path = (path or "").strip()
    if not path or not os.path.exists(path):
        raise ValueError("Toolbox not found: %s" % path)
    if os.path.splitext(path)[1].lower() not in _MODEL_TOOLBOX_EXTS:
        raise ValueError("Toolbox must be a .atbx, .tbx or .pyt file: %s" % path)
    try:
        tb = arcpy.ImportToolbox(path)
    except Exception as exc:
        raise ValueError("Could not import toolbox %s: %s" % (path, exc))
    alias = getattr(tb, "__alias__", None) or tb.__name__.split(".")[-1]
    return tb, alias


def _model_tools(tb):
    return sorted(n for n in dir(tb) if not n.startswith("_") and callable(getattr(tb, n, None)))


def _model_params(alias, tool):
    rows = []
    for p in arcpy.GetParameterInfo("%s_%s" % (tool, alias)) or []:
        flt = getattr(p, "filter", None)
        choices = None
        if flt is not None and getattr(flt, "type", "") == "ValueList" and flt.list:
            choices = [str(c) for c in flt.list]
        datatype = p.datatype
        if isinstance(datatype, (list, tuple)):
            datatype = " | ".join(str(d) for d in datatype)
        default = p.valueAsText
        if default is not None and default.strip() in ("", "#"):
            default = None  # "#" is ArcGIS for "no value"
        rows.append({
            "name": p.name,
            "label": p.displayName,
            "datatype": datatype,
            "type": p.parameterType,
            "direction": p.direction,
            "default": default,
            "choices": choices,
        })
    return rows


def _model_pick_tool(tb, tool):
    tools = _model_tools(tb)
    if tool not in tools:
        raise ValueError("Tool '%s' is not in this toolbox. Tools: %s" % (tool, ", ".join(tools) or "(none)"))
    return tool


def _model_kwargs(params, pairs, fix_value=None):
    """Match NAME=VALUE pairs to the tool's parameters by name, ignoring case.

    Returns (kwargs, inputs, outputs); ValueError names an unknown, derived, repeated
    or missing required parameter before anything runs.
    """
    by_name = dict((p["name"].lower(), p) for p in params)
    kwargs = {}
    for pair in pairs:
        name, sep, value = pair.partition("=")
        name = name.strip()
        if not sep or not name:
            raise ValueError("Parameter must be NAME=VALUE: %s" % pair)
        p = by_name.get(name.lower())
        if p is None:
            known = ", ".join(q["name"] for q in params) or "(none)"
            raise ValueError("Unknown parameter '%s'. Parameters: %s" % (name, known))
        if p["type"] == "Derived":
            raise ValueError("Parameter '%s' is a derived output and cannot be set." % p["name"])
        if p["name"] in kwargs:
            raise ValueError("Parameter '%s' is given twice." % p["name"])
        kwargs[p["name"]] = fix_value(value) if fix_value else value
    missing = [p["name"] for p in params
               if p["type"] == "Required" and p["name"] not in kwargs and not p["default"]]
    if missing:
        raise ValueError("Missing required parameter(s): %s" % ", ".join(missing))
    inputs = [kwargs[p["name"]] for p in params if p["direction"] != "Output" and p["name"] in kwargs]
    outputs = [kwargs[p["name"]] for p in params if p["direction"] == "Output" and p["name"] in kwargs]
    return kwargs, inputs, outputs


def _checkout_model_extensions():
    # A model may call tools from any extension; take the common ones when licensed.
    for ext_name in ("Spatial", "3D", "Network"):
        try:
            if arcpy.CheckExtension(ext_name) == "Available":
                arcpy.CheckOutExtension(ext_name)
        except Exception:
            pass


def cmd_gp_model_info(payload):
    path = payload.get("input")
    try:
        tb, alias = _import_model_toolbox(path)
        want = (payload.get("tool") or "").strip()
        tools = [_model_pick_tool(tb, want)] if want else _model_tools(tb)
        info = [{"tool": t, "params": _model_params(alias, t)} for t in tools]
    except ValueError as exc:
        sys.stderr.write("%s\n" % exc)
        return 1
    if payload.get("json"):
        print(json.dumps({"toolbox": path, "alias": alias, "tools": info}, indent=2))
        return 0
    print("Toolbox %s (alias %s): %d tool(s)" % (path, alias, len(info)))
    for t in info:
        print("  %s" % t["tool"])
        if not t["params"]:
            print("    (no parameters: it runs with the values saved in the model)")
        for p in t["params"]:
            extra = ""
            if p["default"]:
                extra += "  default=%s" % p["default"]
            if p["choices"]:
                extra += "  choices=%s" % "|".join(p["choices"])
            print("    %s  [%s, %s, %s]  %s%s" % (
                p["name"], p["datatype"], p["type"].lower(), p["direction"].lower(), p["label"], extra))
    return 0


def cmd_gp_model_run(payload):
    tool = (payload.get("tool") or "").strip()
    try:
        tb, alias = _import_model_toolbox(payload.get("input"))
        _model_pick_tool(tb, tool)
        params = _model_params(alias, tool)
        base_cwd = payload.get("cwd")
        kwargs, inputs, outputs = _model_kwargs(
            params, payload.get("args") or [], lambda v: _maybe_absolutize_gp_arg(v, base_cwd))
        for out in outputs:
            err = _check_safe_output(out, inputs, arcpy.env.overwriteOutput)
            if err:
                raise ValueError(err)
    except ValueError as exc:
        sys.stderr.write("%s\n" % exc)
        return 1
    _checkout_model_extensions()
    try:
        res = getattr(tb, tool)(**kwargs)
    except Exception as exc:
        sys.stderr.write("Model '%s' failed: %s\n" % (tool, arcpy.GetMessages(2) or exc))
        return 1
    msgs = res.getMessages()
    if msgs:
        print(msgs)
    outs = [str(res.getOutput(i)) for i in range(res.outputCount)]
    outs = [o for o in outs if o]
    print("OK model %s completed" % tool + (" -> " + ", ".join(outs) if outs else ""))
    return 0


