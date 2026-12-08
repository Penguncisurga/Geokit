"""
geokit embedded ArcPy batch runner.
Imports arcpy once per batch invocation to avoid repeated Python startup overhead.
"""

import json
import math
import os
import re
import statistics
import sys

try:
    import arcpy
except ImportError as exc:
    sys.stderr.write(f"[geokit] Failed to import arcpy: {exc}\n")
    sys.exit(2)

arcpy.env.overwriteOutput = False

VECTOR_EXTS = {".shp", ".gpkg"}
RASTER_EXTS = {".tif", ".tiff", ".img", ".jp2", ".ecw", ".asc", ".hgt"}
ALLOWED_INTERP_METHODS = {"idw", "spline", "kriging"}
ALLOWED_INDEX_TYPES = {
    "ndvi", "ndwi", "ndbi", "savi", "nbr", "mndwi", "ndre", "ndti", "ndci",
    "evi", "bsi", "vari", "exg", "nsmi", "lst",
}
# Band roles for plain (A - B) / (A + B) normalized-difference indices
INDEX_ROLE_PAIRS = {
    "ndvi": ("nir", "red"), "savi": ("nir", "red"), "ndwi": ("green", "nir"),
    "ndbi": ("swir1", "nir"), "nbr": ("nir", "swir2"), "mndwi": ("green", "swir1"),
    "ndre": ("nir", "rededge"), "ndti": ("red", "green"), "ndci": ("rededge", "red"),
}
# Indices that do not live in [-1, 1] and need data-driven class ranges
UNBOUNDED_INDEX_TYPES = {"evi", "vari", "exg", "lst"}


def _norm_path(p) -> str:
    if not p:
        return ""
    try:
        return os.path.normcase(os.path.abspath(str(p)))
    except Exception:
        return str(p).lower()


def _is_overwrite(payload) -> bool:
    return bool(payload.get("overwrite")) or os.environ.get("GEOKIT_OVERWRITE") in ("1", "true", "TRUE")


def _check_safe_output(out_path, input_paths, overwrite: bool):
    if not out_path:
        return None
    norm_out = _norm_path(out_path)
    for inp in input_paths:
        if inp and _norm_path(inp) == norm_out:
            return f"Refusing to overwrite input/reference dataset: {out_path}"
    if not overwrite and (os.path.exists(out_path) or arcpy.Exists(out_path)):
        return f"Output already exists: {out_path}. Pass --overwrite to replace it."
    return None


def _compile_safe_math(expr: str):
    import ast
    tree = ast.parse(expr, mode="eval")
    allowed_nodes = (
        ast.Expression, ast.Constant, ast.Name, ast.Load,
        ast.UnaryOp, ast.UAdd, ast.USub, ast.Not,
        ast.BinOp, ast.Add, ast.Sub, ast.Mult, ast.Div, ast.FloorDiv, ast.Mod, ast.Pow,
        ast.BoolOp, ast.And, ast.Or,
        ast.Compare, ast.Eq, ast.NotEq, ast.Lt, ast.LtE, ast.Gt, ast.GtE,
        ast.IfExp, ast.Call,
    )
    for node in ast.walk(tree):
        if not isinstance(node, allowed_nodes):
            raise ValueError(f"Disallowed expression syntax: {type(node).__name__}")
        if isinstance(node, ast.Name) and node.id.startswith("_"):
            raise ValueError(f"Disallowed identifier in expression: {node.id}")
        if isinstance(node, ast.Call):
            if not isinstance(node.func, ast.Name) or node.keywords:
                raise ValueError("Only direct calls to safe math functions are allowed.")
    return tree


def _eval_safe_math_node(node, env, funcs):
    import ast
    import operator
    if isinstance(node, ast.Expression):
        return _eval_safe_math_node(node.body, env, funcs)
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.Name):
        if node.id in env:
            return env[node.id]
        raise ValueError(f"Unknown field or variable '{node.id}' in expression.")
    if isinstance(node, ast.UnaryOp):
        v = _eval_safe_math_node(node.operand, env, funcs)
        if isinstance(node.op, ast.UAdd):
            return +v
        if isinstance(node.op, ast.USub):
            return -v
        if isinstance(node.op, ast.Not):
            return not v
    if isinstance(node, ast.BinOp):
        l = _eval_safe_math_node(node.left, env, funcs)
        r = _eval_safe_math_node(node.right, env, funcs)
        if isinstance(node.op, ast.Pow):
            if abs(float(r)) > 1000.0 or (abs(float(l)) > 1e9 and float(r) > 4.0):
                raise ValueError("Exponent too large in safe math expression.")
        ops = {
            ast.Add: operator.add, ast.Sub: operator.sub,
            ast.Mult: operator.mul, ast.Div: operator.truediv,
            ast.FloorDiv: operator.floordiv, ast.Mod: operator.mod,
            ast.Pow: operator.pow,
        }
        return ops[type(node.op)](l, r)
    if isinstance(node, ast.BoolOp):
        if isinstance(node.op, ast.And):
            res = True
            for v in node.values:
                res = _eval_safe_math_node(v, env, funcs)
                if not res:
                    return res
            return res
        res = False
        for v in node.values:
            res = _eval_safe_math_node(v, env, funcs)
            if res:
                return res
        return res
    if isinstance(node, ast.Compare):
        left = _eval_safe_math_node(node.left, env, funcs)
        cmps = {
            ast.Eq: operator.eq, ast.NotEq: operator.ne,
            ast.Lt: operator.lt, ast.LtE: operator.le,
            ast.Gt: operator.gt, ast.GtE: operator.ge,
        }
        for op, comp in zip(node.ops, node.comparators):
            right = _eval_safe_math_node(comp, env, funcs)
            if not cmps[type(op)](left, right):
                return False
            left = right
        return True
    if isinstance(node, ast.IfExp):
        return _eval_safe_math_node(node.body, env, funcs) if _eval_safe_math_node(node.test, env, funcs) else _eval_safe_math_node(node.orelse, env, funcs)
    if isinstance(node, ast.Call):
        fn = funcs.get(node.func.id)
        if fn is None:
            raise ValueError(f"Disallowed function '{node.func.id}' in expression.")
        args = [_eval_safe_math_node(a, env, funcs) for a in node.args]
        return fn(*args)
    raise ValueError(f"Unsupported expression node: {type(node).__name__}")


def sanitize_gdb_name(name: str) -> str:
    stem = os.path.splitext(os.path.basename(name))[0]
    clean = re.sub(r"[^a-zA-Z0-9_]+", "_", stem).strip("_").lower()
    if not clean:
        clean = "layer"
    if clean[0].isdigit():
        clean = f"l_{clean}"
    return clean


def is_gdb(path: str) -> bool:
    return path.lower().endswith(".gdb") and os.path.isdir(path)


def collect_datasets(input_path: str, include_rasters: bool = True):
    """Returns list of tuples: (dataset_path, kind) where kind is 'vector' or 'raster'."""
    items = []
    if os.path.isfile(input_path):
        ext = os.path.splitext(input_path)[1].lower()
        if ext in RASTER_EXTS:
            if include_rasters:
                items.append((input_path, "raster"))
        else:
            items.append((input_path, "vector"))
        return items

    if is_gdb(input_path):
        arcpy.env.workspace = input_path
        for fc in arcpy.ListFeatureClasses() or []:
            items.append((os.path.join(input_path, fc), "vector"))
        for ds in arcpy.ListDatasets("", "Feature") or []:
            for fc in arcpy.ListFeatureClasses(feature_dataset=ds) or []:
                items.append((os.path.join(input_path, ds, fc), "vector"))
        if include_rasters:
            for r in arcpy.ListRasters() or []:
                items.append((os.path.join(input_path, r), "raster"))
        return items

    if os.path.isdir(input_path):
        for root, dirs, files in os.walk(input_path):
            # Do not walk inside .gdb folders as plain files
            dirs[:] = [d for d in dirs if not d.lower().endswith(".gdb")]
            for fname in sorted(files):
                ext = os.path.splitext(fname)[1].lower()
                full = os.path.join(root, fname)
                if ext in VECTOR_EXTS:
                    items.append((full, "vector"))
                elif include_rasters and ext in RASTER_EXTS:
                    items.append((full, "raster"))
        return items

    return items


def ensure_output_container(out_path: str, is_batch: bool):
    if out_path.lower().endswith(".gdb"):
        if not os.path.exists(out_path):
            parent = os.path.dirname(out_path) or "."
            os.makedirs(parent, exist_ok=True)
            arcpy.management.CreateFileGDB(parent, os.path.basename(out_path))
        return "gdb"

    if is_batch or os.path.isdir(out_path) or not os.path.splitext(out_path)[1]:
        os.makedirs(out_path, exist_ok=True)
        return "dir"

    parent = os.path.dirname(out_path)
    if parent:
        os.makedirs(parent, exist_ok=True)
    return "file"


_BATCH_USED_TARGETS = set()


def _unique_output_path(dst: str, used_targets: set, is_gdb: bool = False) -> str:
    key = _norm_path(dst)
    if key not in used_targets:
        used_targets.add(key)
        return dst
    parent = os.path.dirname(dst)
    base = os.path.basename(dst)
    stem, ext = (base, "") if is_gdb else os.path.splitext(base)
    n = 2
    while True:
        cand_name = f"{stem}_{n}{ext}"
        cand = os.path.join(parent, cand_name) if parent else cand_name
        ckey = _norm_path(cand)
        if ckey not in used_targets:
            used_targets.add(ckey)
            return cand
        n += 1


def _collect_payload_inputs(payload):
    action = payload.get("action")
    in_list = [
        payload.get("input"),
        payload.get("aoi"),
        payload.get("overlay"),
        payload.get("mask"),
        payload.get("dem"),
        payload.get("zones"),
        payload.get("extent"),
        payload.get("near_layer"),
        payload.get("points"),
        payload.get("raster"),
        payload.get("band_a"),
        payload.get("band_b"),
        payload.get("multiband"),
        payload.get("pour_point"),
    ]
    if action not in ("change", "exposure"):
        in_list.append(payload.get("table"))
    if isinstance(payload.get("inputs"), list):
        in_list.extend(payload.get("inputs"))
    return in_list


def resolve_out_target(src_path: str, kind: str, out_path: str, container_type: str, suffix: str = "") -> str:
    if container_type == "file":
        dst = out_path
    elif container_type == "gdb":
        name = sanitize_gdb_name(src_path)
        if suffix:
            name = f"{name}_{suffix}"
        dst = os.path.join(out_path, name)
        dst = _unique_output_path(dst, _BATCH_USED_TARGETS, is_gdb=True)
    else:
        stem = os.path.splitext(os.path.basename(src_path))[0]
        ext = os.path.splitext(src_path)[1]
        if not ext:
            ext = ".tif" if kind == "raster" else ".shp"
        if suffix:
            stem = f"{stem}_{suffix}"
        dst = os.path.join(out_path, f"{stem}{ext}")
        dst = _unique_output_path(dst, _BATCH_USED_TARGETS, is_gdb=False)
    if src_path and _norm_path(dst) == _norm_path(src_path):
        raise RuntimeError(
            f"Refusing to overwrite input dataset '{src_path}' (output target equals input; choose a different output directory or file)."
        )
    if container_type != "file":
        err = _check_safe_output(dst, [src_path], bool(getattr(arcpy.env, "overwriteOutput", False)))
        if err:
            raise RuntimeError(err)
    return dst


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
            entry["feature_count"] = int(arcpy.management.GetCount(ds_path)[0])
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
        epsg_str = f"EPSG:{item['epsg']}" if item["epsg"] else "No EPSG"
        if item["kind"] == "vector":
            print(
                f"- {item['name']} [{item['geometry_type']}] | {item['feature_count']} features | "
                f"{item['crs']} ({epsg_str})"
            )
            print(f"    Fields: {', '.join(item['fields'])}")
        else:
            print(
                f"- {item['name']} [Raster, {item['band_count']} band(s)] | "
                f"{item['crs']} ({epsg_str})"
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
                arcpy.management.Project(src, dst, sr)
            else:
                arcpy.management.ProjectRaster(src, dst, sr)
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} -> {dst}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} succeeded, {failures} failed.")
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
                arcpy.analysis.Clip(src, aoi, dst)
            else:
                arcpy.management.Clip(
                    in_raster=src,
                    rectangle="#",
                    out_raster=dst,
                    in_template_dataset=aoi,
                    clipping_geometry="ClippingGeometry",
                    maintain_clipping_extent="NO_MAINTAIN_EXTENT",
                )
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} -> {dst}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} succeeded, {failures} failed.")
    return 1 if failures else 0


def cmd_merge(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if len(items) < 2:
        print("Need at least 2 vector datasets to merge.", file=sys.stderr)
        return 1
    ensure_output_container(payload["out"], is_batch=False)
    arcpy.management.Merge(items, payload["out"])
    print(f"OK Merged {len(items)} dataset(s) -> {payload['out']}")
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
                arcpy.conversion.FeatureClassToFeatureClass(src, out_gdb, name)
            else:
                arcpy.conversion.RasterToGeodatabase(src, out_gdb)
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} -> {out_gdb}\\{name}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} packed, {failures} failed.")
    return 1 if failures else 0


def cmd_unpack(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No feature classes found to unpack.")
        return 0
    out_dir = payload["out"]
    os.makedirs(out_dir, exist_ok=True)
    failures = 0
    for idx, src in enumerate(items, 1):
        name = os.path.basename(src)
        try:
            arcpy.conversion.FeatureClassToShapefile(src, out_dir)
            print(f"[{idx}/{len(items)}] OK   {name} -> {out_dir}\\{name}.shp")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {name}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} unpacked, {failures} failed.")
    return 1 if failures else 0


def cmd_repair(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found to repair.")
        return 0
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            arcpy.management.RepairGeometry(src, "DELETE_NULL")
            print(f"[{idx}/{len(items)}] OK   Repaired {os.path.basename(src)}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} repaired, {failures} failed.")
    return 1 if failures else 0


def cmd_buffer(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found to buffer.")
        return 0
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    dissolve_opt = "ALL" if payload.get("dissolve") else "NONE"
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.analysis.Buffer(src, dst, payload["dist"], dissolve_option=dissolve_opt)
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} -> {dst}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} buffered, {failures} failed.")
    return 1 if failures else 0


def cmd_dissolve(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found to dissolve.")
        return 0
    fields = [f.strip() for f in payload["field"].split(",") if f.strip()]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.management.Dissolve(src, dst, fields)
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} -> {dst}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} dissolved, {failures} failed.")
    return 1 if failures else 0


def cmd_calc_geom(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found for geometry calculation.")
        return 0
    unit_req = (payload.get("unit") or "").lower()
    custom_field = payload.get("field")
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            shape_type = arcpy.Describe(src).shapeType
            if shape_type == "Polygon":
                unit = unit_req or "ha"
                area_map = {
                    "ha": ("HECTARES", "AREA_HA"),
                    "m2": ("SQUARE_METERS", "AREA_M2"),
                    "km2": ("SQUARE_KILOMETERS", "AREA_KM2"),
                }
                if unit not in area_map:
                    raise ValueError(f"Unsupported polygon unit '{unit}'. Use ha, m2, or km2.")
                arc_unit, default_field = area_map[unit]
                field_name = custom_field or default_field
                arcpy.management.CalculateGeometryAttributes(
                    src, [[field_name, "AREA_GEODESIC"]], area_unit=arc_unit
                )
            elif shape_type == "Polyline":
                unit = unit_req or "km"
                len_map = {
                    "km": ("KILOMETERS", "LEN_KM"),
                    "m": ("METERS", "LEN_M"),
                }
                if unit not in len_map:
                    raise ValueError(f"Unsupported line unit '{unit}'. Use km or m.")
                arc_unit, default_field = len_map[unit]
                field_name = custom_field or default_field
                arcpy.management.CalculateGeometryAttributes(
                    src, [[field_name, "LENGTH_GEODESIC"]], length_unit=arc_unit
                )
            else:
                print(f"[{idx}/{len(items)}] SKIP {os.path.basename(src)} (geometry type: {shape_type})")
                continue
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} -> calculated {field_name}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} processed, {failures} failed.")
    return 1 if failures else 0


def collect_aprx_files(input_path: str):
    if os.path.isfile(input_path):
        return [input_path] if input_path.lower().endswith(".aprx") else []
    aprx_files = []
    for root, dirs, files in os.walk(input_path):
        dirs[:] = [d for d in dirs if not d.lower().endswith(".gdb")]
        for fname in sorted(files):
            if fname.lower().endswith(".aprx"):
                aprx_files.append(os.path.join(root, fname))
    return aprx_files


def cmd_layout_list(payload):
    aprx_files = collect_aprx_files(payload["input"])
    results = []
    for aprx_path in aprx_files:
        aprx = arcpy.mp.ArcGISProject(aprx_path)
        for lyt in aprx.listLayouts():
            results.append(
                {
                    "project": os.path.basename(aprx_path),
                    "project_path": aprx_path,
                    "layout": lyt.name,
                    "page_width": lyt.pageWidth,
                    "page_height": lyt.pageHeight,
                    "page_units": lyt.pageUnits,
                }
            )
    if payload.get("json"):
        print(json.dumps(results, indent=2))
        return 0
    if not results:
        print("No layouts found.")
        return 0
    for item in results:
        print(
            f"- [{item['project']}] {item['layout']} "
            f"({item['page_width']} x {item['page_height']} {item['page_units']})"
        )
    return 0


def cmd_layout_export(payload):
    aprx_files = collect_aprx_files(payload["input"])
    if not aprx_files:
        print("No .aprx files found to export.")
        return 0
    out_dir = payload["out"]
    os.makedirs(out_dir, exist_ok=True)
    fmt = (payload.get("format") or "pdf").lower()
    dpi = int(payload.get("dpi") or 300)
    filt = (payload.get("filter") or "").lower()

    exported = 0
    failures = 0
    multi_project = len(aprx_files) > 1
    overwrite = _is_overwrite(payload)
    used_files = set()

    for aprx_path in aprx_files:
        proj_stem = sanitize_gdb_name(aprx_path)
        aprx = arcpy.mp.ArcGISProject(aprx_path)
        for lyt in aprx.listLayouts():
            if filt and filt not in lyt.name.lower():
                continue
            lyt_stem = sanitize_gdb_name(lyt.name)
            base_name = f"{proj_stem}__{lyt_stem}" if multi_project else lyt_stem
            ext = "jpg" if fmt == "jpeg" else fmt
            out_file = _unique_output_path(os.path.join(out_dir, f"{base_name}.{ext}"), used_files)
            err = _check_safe_output(out_file, [aprx_path], overwrite)
            if err:
                failures += 1
                print(f"[ERR] {os.path.basename(aprx_path)} :: {lyt.name}: {err}", file=sys.stderr)
                continue
            try:
                if ext == "pdf":
                    lyt.exportToPDF(out_file, resolution=dpi)
                elif ext == "png":
                    lyt.exportToPNG(out_file, resolution=dpi)
                elif ext == "jpg":
                    lyt.exportToJPEG(out_file, resolution=dpi)
                exported += 1
                print(f"[OK]  {os.path.basename(aprx_path)} :: {lyt.name} -> {out_file}")
            except Exception as exc:
                failures += 1
                print(
                    f"[ERR] {os.path.basename(aprx_path)} :: {lyt.name}: {exc}",
                    file=sys.stderr,
                )

    print(f"Summary: {exported} layout(s) exported ({dpi} DPI, {fmt.upper()}), {failures} failed.")
    return 1 if failures else 0


def cmd_map_broken_links(payload):
    aprx_files = collect_aprx_files(payload["input"])
    broken = []
    for aprx_path in aprx_files:
        aprx = arcpy.mp.ArcGISProject(aprx_path)
        for m in aprx.listMaps():
            for lyr in m.listLayers():
                if getattr(lyr, "isBroken", False):
                    ds = ""
                    try:
                        ds = lyr.dataSource
                    except Exception:
                        ds = "(unavailable)"
                    broken.append(
                        {
                            "project": os.path.basename(aprx_path),
                            "project_path": aprx_path,
                            "map": m.name,
                            "layer": lyr.longName,
                            "data_source": ds,
                        }
                    )
    if payload.get("json"):
        print(json.dumps(broken, indent=2))
        return 0
    if not broken:
        print("All layers have valid data sources! No broken links found.")
        return 0
    for item in broken:
        print(
            f"[BROKEN] {item['project']} | Map: {item['map']} | "
            f"Layer: {item['layer']} | Source: {item['data_source']}"
        )
    print(f"Summary: {len(broken)} broken layer(s) found across {len(aprx_files)} project(s).")
    return 0


def cmd_map_fix_links(payload):
    aprx_path = payload["input"]
    find_str = payload["find"]
    replace_str = payload["replace"]
    out_path = payload.get("out")

    aprx = arcpy.mp.ArcGISProject(aprx_path)
    aprx.updateConnectionProperties(find_str, replace_str)

    if out_path:
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)
        aprx.saveACopy(out_path)
        print(f"OK Updated connection properties and saved copy -> {out_path}")
    else:
        aprx.save()
        print(f"OK Updated connection properties and saved -> {aprx_path}")
    return 0


def cmd_intersect(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found to intersect.")
        return 0
    overlay = payload["overlay"]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.analysis.Intersect([src, overlay], dst)
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
        else:
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} x {os.path.basename(overlay)} -> {dst}")
    print(f"Summary: {len(items) - failures} intersected, {failures} failed.")
    return 1 if failures else 0


def cmd_erase(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found to erase.")
        return 0
    mask = payload["overlay"]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.analysis.Erase(src, mask, dst)
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} - {os.path.basename(mask)} -> {dst}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} erased, {failures} failed.")
    return 1 if failures else 0


def cmd_spatial_join(payload):
    items = [p for p, kind in collect_datasets(payload["input"], include_rasters=False) if kind == "vector"]
    if not items:
        print("No vector datasets found for spatial join.")
        return 0
    join_fc = payload["overlay"]
    match_map = {
        "intersect": "INTERSECT",
        "within": "WITHIN",
        "contains": "CONTAINS",
        "closest": "CLOSEST",
    }
    raw_match = (payload.get("match_option") or "intersect").lower()
    if raw_match not in match_map:
        print(f"Unsupported match option '{raw_match}'. Use intersect, within, contains, or closest.", file=sys.stderr)
        return 1
    match_opt = match_map[raw_match]
    ctype = ensure_output_container(payload["out"], len(items) > 1)
    failures = 0
    for idx, src in enumerate(items, 1):
        try:
            dst = resolve_out_target(src, "vector", payload["out"], ctype)
            arcpy.analysis.SpatialJoin(src, join_fc, dst, match_option=match_opt)
            print(f"[{idx}/{len(items)}] OK   {os.path.basename(src)} + {os.path.basename(join_fc)} ({match_opt}) -> {dst}")
        except Exception as exc:
            failures += 1
            print(f"[{idx}/{len(items)}] ERR  {os.path.basename(src)}: {exc}", file=sys.stderr)
    print(f"Summary: {len(items) - failures} joined, {failures} failed.")
    return 1 if failures else 0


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


def _cast_value(raw_str, field_type):
    if raw_str is None:
        return None
    ft = field_type.upper()
    if ft in ("LONG", "SHORT"):
        return int(float(raw_str))
    if ft in ("DOUBLE", "FLOAT"):
        return float(raw_str)
    return str(raw_str)


def _parse_classify_rules(rules_str, field_type=None):
    raw_rules = [r.strip() for r in rules_str.split(";") if r.strip()]
    if not raw_rules:
        raise ValueError("No valid rules found. Example: 'Hutan=1;Sawah=3' or '<=8:1;8-15:2;>15:3'")

    parsed = []
    out_samples = []
    for r in raw_rules:
        if "=" in r and not r.startswith("<=") and not r.startswith(">="):
            lhs, rhs = r.split("=", 1)
        elif ":" in r:
            lhs, rhs = r.split(":", 1)
        else:
            raise ValueError(f"Invalid rule syntax '{r}'. Use 'key=val' or 'range:val'.")
        lhs = lhs.strip()
        rhs = rhs.strip()
        out_samples.append(rhs)

        if lhs.startswith("<="):
            parsed.append(("le", float(lhs[2:].strip()), None, rhs))
        elif lhs.startswith(">="):
            parsed.append(("ge", float(lhs[2:].strip()), None, rhs))
        elif lhs.startswith("<"):
            parsed.append(("lt", float(lhs[1:].strip()), None, rhs))
        elif lhs.startswith(">"):
            parsed.append(("gt", float(lhs[1:].strip()), None, rhs))
        else:
            # Check numeric range a-b (allowing negative a)
            range_match = None
            for idx in range(1, len(lhs)):
                if lhs[idx] == "-":
                    try:
                        lo = float(lhs[:idx].strip())
                        hi = float(lhs[idx + 1:].strip())
                        range_match = (lo, hi)
                        break
                    except ValueError:
                        pass
            if range_match is not None:
                parsed.append(("range", range_match[0], range_match[1], rhs))
            else:
                parsed.append(("eq", lhs.lower(), None, rhs))

    if not field_type:
        all_int = True
        all_float = True
        for s in out_samples:
            try:
                int(s)
            except ValueError:
                all_int = False
            try:
                float(s)
            except ValueError:
                all_float = False
        if all_int:
            field_type = "LONG"
        elif all_float:
            field_type = "DOUBLE"
        else:
            field_type = "TEXT"
    else:
        field_type = field_type.upper()

    typed_rules = [(op, a, b, _cast_value(rhs, field_type)) for op, a, b, rhs in parsed]
    return typed_rules, field_type


def _match_classify_rule(val, rules):
    if val is None:
        return None, False
    for op, a, b, out_val in rules:
        if op == "eq":
            if str(val).strip().lower() == a:
                return out_val, True
            try:
                if float(val) == float(a):
                    return out_val, True
            except (ValueError, TypeError):
                pass
        else:
            try:
                num = float(val)
            except (ValueError, TypeError):
                continue
            if op == "le" and num <= a:
                return out_val, True
            if op == "lt" and num < a:
                return out_val, True
            if op == "ge" and num >= a:
                return out_val, True
            if op == "gt" and num > a:
                return out_val, True
            if op == "range" and a <= num <= b:
                return out_val, True
    return None, False


def cmd_values(payload):
    import math
    from collections import Counter

    items = collect_datasets(payload["input"], include_rasters=True)
    target_field = payload.get("field")
    limit = int(payload.get("limit") or 50)
    results = []

    for ds_path, kind in items:
        entry = {"name": os.path.basename(ds_path), "path": ds_path, "kind": kind}
        if kind == "raster":
            try:
                arcpy.management.CalculateStatistics(ds_path)
            except Exception:
                pass
            stats = {}
            for prop in ("MINIMUM", "MAXIMUM", "MEAN", "STD"):
                try:
                    val = arcpy.management.GetRasterProperties(ds_path, prop).getOutput(0)
                    stats[prop.lower()] = float(val.replace(",", "."))
                except Exception:
                    stats[prop.lower()] = None
            entry["raster_stats"] = stats
        else:
            fields = [f for f in arcpy.ListFields(ds_path) if f.type not in ("Geometry", "OID", "Blob", "Raster")]
            if target_field:
                fields = [f for f in fields if f.name.lower() == target_field.lower()]
                if not fields:
                    print(f"Field '{target_field}' not found in {ds_path}", file=sys.stderr)
                    return 1
            field_names = [f.name for f in fields]
            numeric_types = {"Integer", "SmallInteger", "Single", "Double"}
            counters = {f.name: Counter() for f in fields}
            num_vals = {f.name: [] for f in fields if f.type in numeric_types}
            null_counts = {f.name: 0 for f in fields}
            total_rows = 0

            if field_names:
                with arcpy.da.SearchCursor(ds_path, field_names) as cur:
                    for row in cur:
                        total_rows += 1
                        for idx, f in enumerate(fields):
                            v = row[idx]
                            if v is None or (isinstance(v, str) and not v.strip()):
                                null_counts[f.name] += 1
                            else:
                                if f.type in numeric_types:
                                    num_vals[f.name].append(float(v))
                                counters[f.name][v] += 1

            field_summaries = []
            for f in fields:
                c = counters[f.name]
                fs = {
                    "field": f.name,
                    "type": f.type,
                    "total_rows": total_rows,
                    "null_count": null_counts[f.name],
                    "distinct_count": len(c),
                }
                if f.type in numeric_types and num_vals[f.name]:
                    vals = num_vals[f.name]
                    mean = sum(vals) / len(vals)
                    var = sum((x - mean) ** 2 for x in vals) / len(vals)
                    fs["min"] = min(vals)
                    fs["max"] = max(vals)
                    fs["mean"] = round(mean, 4)
                    fs["std"] = round(math.sqrt(var), 4)
                if len(c) <= limit or f.type not in numeric_types:
                    fs["top_values"] = [{"value": str(k), "count": cnt} for k, cnt in c.most_common(limit)]
                field_summaries.append(fs)
            entry["fields"] = field_summaries
        results.append(entry)

    if payload.get("json"):
        print(json.dumps(results, indent=2))
        return 0

    for item in results:
        print(f"Dataset: {item['name']} ({item['kind']})")
        if item["kind"] == "raster":
            st = item["raster_stats"]
            print(f"  Raster stats: min={st['minimum']}  max={st['maximum']}  mean={st['mean']}  std={st['std']}")
        else:
            for fs in item["fields"]:
                head = f"  - {fs['field']} ({fs['type']}): {fs['distinct_count']} unique, {fs['null_count']} null"
                if "min" in fs:
                    head += f" | min={fs['min']}, max={fs['max']}, mean={fs['mean']}, std={fs['std']}"
                print(head)
                if fs.get("top_values"):
                    preview = ", ".join(f"{tv['value']} ({tv['count']})" for tv in fs["top_values"][:12])
                    more = f" ... (+{len(fs['top_values']) - 12} more)" if len(fs["top_values"]) > 12 else ""
                    print(f"      Values: {preview}{more}")
    return 0


def cmd_classify(payload):
    ds_path = payload["input"]
    src_field = payload["field"]
    out_field = payload["out_field"]
    rules_str = payload["rules"]
    req_type = payload.get("field_type")
    default_raw = payload.get("default_value")

    rules, field_type = _parse_classify_rules(rules_str, req_type)
    default_val = _cast_value(default_raw, field_type) if default_raw is not None else None

    existing = {f.name.lower(): f.name for f in arcpy.ListFields(ds_path)}
    actual_src = existing.get(src_field.lower())
    if not actual_src:
        print(f"Source field '{src_field}' not found in {ds_path}", file=sys.stderr)
        return 1

    actual_out = existing.get(out_field.lower())
    if not actual_out:
        if field_type == "TEXT":
            arcpy.management.AddField(ds_path, out_field, "TEXT", field_length=64)
        else:
            arcpy.management.AddField(ds_path, out_field, field_type)
        actual_out = out_field

    matched = 0
    unmatched = 0
    with arcpy.da.UpdateCursor(ds_path, [actual_src, actual_out]) as cur:
        for row in cur:
            val, hit = _match_classify_rule(row[0], rules)
            if hit:
                row[1] = val
                matched += 1
            else:
                if default_val is not None:
                    row[1] = default_val
                unmatched += 1
            cur.updateRow(row)

    print(f"OK Classified '{actual_src}' -> '{actual_out}' ({field_type}): {matched} matched, {unmatched} unmatched/defaulted.")
    return 0


def _safe_pow(base, exp):
    bf = float(base)
    ef = float(exp)
    if abs(ef) > 1000.0 or (abs(bf) > 1e9 and ef > 4.0):
        raise ValueError(f"Exponent too large in safe math expression: {base} ** {exp}")
    return math.pow(bf, ef)


def cmd_calc_field(payload):
    ds_path = payload["input"]
    out_field = payload["field"]
    expr = payload["expr"]
    field_type = (payload.get("field_type") or "DOUBLE").upper()

    safe_funcs = {
        "abs": abs, "min": min, "max": max, "round": round,
        "int": int, "float": float, "str": str, "len": len,
        "sqrt": math.sqrt, "log": math.log, "pow": _safe_pow,
    }
    try:
        expr_tree = _compile_safe_math(expr)
    except Exception as exc:
        print(f"Invalid/unsafe calc-field expression '{expr}': {exc}", file=sys.stderr)
        return 1

    existing = {f.name.lower(): f.name for f in arcpy.ListFields(ds_path)}
    actual_out = existing.get(out_field.lower())
    read_fields = [f.name for f in arcpy.ListFields(ds_path) if f.type not in ("Geometry", "Blob", "Raster")]

    # Pass 1: evaluate all rows read-only so any NULL / division-by-zero / type error
    # aborts cleanly BEFORE mutating schema or rows (no half-updated dataset).
    computed = []
    with arcpy.da.SearchCursor(ds_path, read_fields) as cur:
        for row_idx, row in enumerate(cur, 1):
            env = {}
            for idx, fname in enumerate(read_fields):
                v = row[idx]
                env[fname] = v
                env.setdefault(fname.upper(), v)
                env.setdefault(fname.lower(), v)
            try:
                val = _eval_safe_math_node(expr_tree, env, safe_funcs)
                casted = _cast_value(val, field_type) if val is not None else None
            except Exception as exc:
                print(
                    f"calc-field aborted at feature #{row_idx} (dataset left unmodified): {exc}",
                    file=sys.stderr,
                )
                return 1
            computed.append(casted)

    if not actual_out:
        if field_type == "TEXT":
            arcpy.management.AddField(ds_path, out_field, "TEXT", field_length=128)
        else:
            arcpy.management.AddField(ds_path, out_field, field_type)
        actual_out = out_field

    updated = 0
    with arcpy.da.UpdateCursor(ds_path, [actual_out]) as cur:
        for row, new_val in zip(cur, computed):
            row[0] = new_val
            cur.updateRow(row)
            updated += 1

    print(f"OK Calculated field '{actual_out}' ({field_type}) = {expr} on {updated} feature(s).")
    return 0


def cmd_union(payload):
    raw_inputs = payload.get("inputs") or [payload["input"]]
    out_path = payload["out"]
    layers = []
    for item in raw_inputs:
        if os.path.isdir(item):
            for ds_p, kind in collect_datasets(item, include_rasters=False):
                if kind == "vector":
                    layers.append(ds_p)
        else:
            layers.append(item)

    if len(layers) < 2:
        print(f"Union requires at least 2 vector layers (found {len(layers)}).", file=sys.stderr)
        return 1

    ensure_output_container(out_path, is_batch=False)
    arcpy.analysis.Union(layers, out_path, "ALL")
    cnt = int(arcpy.management.GetCount(out_path)[0])
    print(f"OK Unioned {len(layers)} layer(s) -> {out_path} ({cnt} feature(s))")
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

    ranges = _parse_remap_ranges(rules)
    if not rules or not str(rules).strip():
        print("Reclassify rules cannot be empty.", file=sys.stderr)
        return 1
    err = _check_safe_output(out_r, [in_r], overwrite)
    if err:
        print(err, file=sys.stderr)
        return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Reclassify, RemapRange, MajorityFilter

    parent = os.path.dirname(out_r)
    if parent:
        os.makedirs(parent, exist_ok=True)
    if ranges:
        rc = Reclassify(in_r, "Value", RemapRange(ranges), "NODATA")
        final_r = MajorityFilter(rc, "EIGHT", "MAJORITY") if smooth else rc
        if overwrite and arcpy.Exists(out_r):
            arcpy.management.Delete(out_r)
        final_r.save(out_r)
    elif smooth:
        tmp_r = os.path.join(arcpy.env.scratchFolder, "geokit_reclass_raw.tif")
        arcpy.gp.Reclassify_sa(in_r, "Value", rules, tmp_r, "NODATA")
        if overwrite and arcpy.Exists(out_r):
            arcpy.management.Delete(out_r)
        arcpy.gp.MajorityFilter_sa(tmp_r, out_r, "EIGHT", "MAJORITY")
    else:
        tmp_r = os.path.join(arcpy.env.scratchFolder, "geokit_reclass_stage.tif")
        if arcpy.Exists(tmp_r):
            arcpy.management.Delete(tmp_r)
        arcpy.gp.Reclassify_sa(in_r, "Value", rules, tmp_r, "NODATA")
        if overwrite and arcpy.Exists(out_r):
            arcpy.management.Delete(out_r)
        arcpy.management.CopyRaster(tmp_r, out_r)
        try:
            arcpy.management.Delete(tmp_r)
        except Exception:
            pass
    print(f"OK Reclassified raster -> {out_r}" + (" (smoothed)" if smooth else ""))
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
        print("weighted-sum requires at least one raster:weight pair.", file=sys.stderr)
        return 1
    in_paths = []
    w_sum = 0.0
    for r_path, weight in pairs:
        wf = float(weight)
        if math.isnan(wf) or math.isinf(wf) or wf < 0.0:
            print(f"Invalid weight '{weight}' for {r_path} (must be finite and >= 0).", file=sys.stderr)
            return 1
        w_sum += wf
        in_paths.append(r_path)
    if abs(w_sum - 1.0) > 0.01:
        print(f"Note: Sum of weights is {w_sum:.4f} (expected 1.0 for normalized weighted overlay).", file=sys.stderr)

    err = _check_safe_output(out_r, in_paths, overwrite)
    if err:
        print(err, file=sys.stderr)
        return 1
    if poly_out:
        err_p = _check_safe_output(poly_out, in_paths + [out_r], overwrite)
        if err_p:
            print(err_p, file=sys.stderr)
            return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Raster, Reclassify, RemapRange, MajorityFilter

    parent = os.path.dirname(out_r)
    if parent:
        os.makedirs(parent, exist_ok=True)

    total = None
    for r_path, weight in pairs:
        term = Raster(r_path) * float(weight)
        total = term if total is None else (total + term)
    if overwrite and arcpy.Exists(out_r):
        arcpy.management.Delete(out_r)
    total.save(out_r)
    print(f"OK Weighted sum ({len(pairs)} rasters) -> {out_r}")

    if n_classes or poly_out:
        n_cls = int(n_classes or 5)
        try:
            arcpy.management.CalculateStatistics(out_r)
        except Exception:
            pass
        rmin = float(arcpy.management.GetRasterProperties(out_r, "MINIMUM").getOutput(0).replace(",", "."))
        rmax = float(arcpy.management.GetRasterProperties(out_r, "MAXIMUM").getOutput(0).replace(",", "."))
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
            arcpy.management.Delete(cls_tif)
        Reclassify(out_r, "Value", RemapRange(ranges), "NODATA").save(cls_tif)
        if smooth:
            sm_tif = os.path.join(arcpy.env.scratchFolder, "geokit_wsum_sm.tif")
            if arcpy.Exists(sm_tif):
                arcpy.management.Delete(sm_tif)
            MajorityFilter(cls_tif, "EIGHT", "MAJORITY").save(sm_tif)
            cls_tif = sm_tif
        if poly_out:
            p_parent = os.path.dirname(poly_out)
            if p_parent:
                os.makedirs(p_parent, exist_ok=True)
            raw_poly = os.path.join(arcpy.env.scratchGDB, "geokit_wsum_raw_poly")
            if arcpy.Exists(raw_poly):
                arcpy.management.Delete(raw_poly)
            arcpy.conversion.RasterToPolygon(cls_tif, raw_poly, "SIMPLIFY", "Value")
            if overwrite and arcpy.Exists(poly_out):
                arcpy.management.Delete(poly_out)
            arcpy.management.Dissolve(raw_poly, poly_out, ["gridcode"])
            if n_cls == 5:
                lbls = {1: "Sangat Rendah", 2: "Rendah", 3: "Sedang", 4: "Tinggi", 5: "Sangat Tinggi"}
            elif n_cls == 3:
                lbls = {1: "Rendah", 2: "Sedang", 3: "Tinggi"}
            else:
                lbls = {i + 1: f"Kelas {i + 1}" for i in range(n_cls)}
            arcpy.management.AddField(poly_out, "KELAS", "TEXT", field_length=32)
            arcpy.management.AddField(poly_out, "AREA_HA", "DOUBLE")
            with arcpy.da.UpdateCursor(poly_out, ["gridcode", "KELAS"]) as cur:
                for row in cur:
                    row[1] = lbls.get(int(row[0]), f"Kelas {row[0]}")
                    cur.updateRow(row)
            try:
                arcpy.management.CalculateField(poly_out, "AREA_HA", "!shape.geodesicArea@hectares!", "PYTHON3")
            except Exception:
                arcpy.management.CalculateField(poly_out, "AREA_HA", "!shape.area@hectares!", "PYTHON3")
            print(f"OK Classified polygon ({n_cls} classes) -> {poly_out}")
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
        print(f"Invalid interpolation method '{method}'. Allowed: idw, spline, kriging.", file=sys.stderr)
        return 1
    err = _check_safe_output(out_r, [in_pts, mask], overwrite)
    if err:
        print(err, file=sys.stderr)
        return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Idw, Spline, Kriging, KrigingModelOrdinary, ExtractByMask

    parent = os.path.dirname(out_r)
    if parent:
        os.makedirs(parent, exist_ok=True)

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
            arcpy.management.Delete(out_r)
        surf.save(out_r)
    finally:
        arcpy.env.mask = prev_mask
        arcpy.env.extent = prev_ext

    print(f"OK Interpolated ({method.upper()}, field={field}) -> {out_r}")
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
        print("RGB composite needs exactly 3 bands.", file=sys.stderr)
        return 1
    err = _check_safe_output(out_r, [mb, aoi], overwrite)
    if err:
        print(err, file=sys.stderr)
        return 1
    parent = os.path.dirname(out_r)
    if parent:
        os.makedirs(parent, exist_ok=True)

    tag = "%d" % os.getpid()
    stage1 = os.path.join(arcpy.env.scratchFolder, "geokit_comp_%s.tif" % tag)
    stage2 = os.path.join(arcpy.env.scratchFolder, "geokit_comp_prj_%s.tif" % tag)
    paths = [os.path.join(mb, "Band_%d" % int(n)) for n in bands]
    try:
        arcpy.management.CompositeBands(paths, stage1)
        cur = stage1
        if epsg:
            arcpy.management.ProjectRaster(cur, stage2, arcpy.SpatialReference(int(epsg)), "BILINEAR")
            cur = stage2
        if overwrite and arcpy.Exists(out_r):
            arcpy.management.Delete(out_r)
        if aoi:
            arcpy.management.Clip(cur, "#", out_r, aoi, "0", "ClippingGeometry", "NO_MAINTAIN_EXTENT")
        else:
            arcpy.management.CopyRaster(cur, out_r)
    finally:
        for tmp in (stage1, stage2):
            try:
                if arcpy.Exists(tmp):
                    arcpy.management.Delete(tmp)
            except Exception:
                pass
    print(f"OK RGB composite (bands {bands[0]},{bands[1]},{bands[2]}) -> {out_r}")
    return 0


def cmd_raster_index(payload):
    idx_type = (payload.get("index_type") or "ndvi").lower()
    out_r = payload["out"]
    poly_out = payload.get("polygon_out")
    overwrite = _is_overwrite(payload)

    if idx_type not in ALLOWED_INDEX_TYPES:
        print(f"Invalid spectral index type '{idx_type}'. Allowed: {', '.join(sorted(ALLOWED_INDEX_TYPES))}.", file=sys.stderr)
        return 1
    guard_inputs = [payload.get("band_a"), payload.get("band_b"), payload.get("multiband")]
    err = _check_safe_output(out_r, guard_inputs, overwrite)
    if err:
        print(err, file=sys.stderr)
        return 1
    if poly_out:
        err_p = _check_safe_output(poly_out, guard_inputs + [out_r], overwrite)
        if err_p:
            print(err_p, file=sys.stderr)
            return 1

    arcpy.CheckOutExtension("Spatial")
    from arcpy.sa import Reclassify, RemapRange

    parent = os.path.dirname(out_r)
    if parent:
        os.makedirs(parent, exist_ok=True)

    res = _spectral_result(idx_type, payload)
    if overwrite and arcpy.Exists(out_r):
        arcpy.management.Delete(out_r)
    res.save(out_r)
    print(f"OK Spectral index ({idx_type.upper()}) -> {out_r}")

    n_classes = payload.get("classes")
    poly_out = payload.get("polygon_out")
    if n_classes or poly_out:
        n_cls = int(n_classes or 5)
        try:
            arcpy.management.CalculateStatistics(out_r)
            rmin = float(str(arcpy.management.GetRasterProperties(out_r, "MINIMUM").getOutput(0)).replace(",", "."))
            rmax = float(str(arcpy.management.GetRasterProperties(out_r, "MAXIMUM").getOutput(0)).replace(",", "."))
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
            arcpy.management.Delete(cls_tif)
        Reclassify(out_r, "Value", RemapRange(ranges), "NODATA").save(cls_tif)
        if poly_out:
            p_parent = os.path.dirname(poly_out)
            if p_parent:
                os.makedirs(p_parent, exist_ok=True)
            raw_poly = os.path.join(arcpy.env.scratchGDB, "geokit_idx_raw_poly")
            if arcpy.Exists(raw_poly):
                arcpy.management.Delete(raw_poly)
            arcpy.conversion.RasterToPolygon(cls_tif, raw_poly, "SIMPLIFY", "Value")
            if overwrite and arcpy.Exists(poly_out):
                arcpy.management.Delete(poly_out)
            arcpy.management.Dissolve(raw_poly, poly_out, ["gridcode"])
            arcpy.management.AddField(poly_out, "KELAS", "TEXT", field_length=32)
            arcpy.management.AddField(poly_out, "AREA_HA", "DOUBLE")
            with arcpy.da.UpdateCursor(poly_out, ["gridcode", "KELAS"]) as cur:
                for row in cur:
                    row[1] = f"{idx_type.upper()} Kelas {row[0]}"
                    cur.updateRow(row)
            try:
                arcpy.management.CalculateField(poly_out, "AREA_HA", "!shape.geodesicArea@hectares!", "PYTHON3")
            except Exception:
                pass
            print(f"OK Classified {idx_type.upper()} polygon ({n_cls} classes) -> {poly_out}")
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
    if parent:
        os.makedirs(parent, exist_ok=True)
    overwrite = _is_overwrite(payload)
    tmp_fc = os.path.join(arcpy.env.scratchGDB, "geokit_contour_%d" % os.getpid())
    if arcpy.Exists(tmp_fc):
        arcpy.management.Delete(tmp_fc)
    try:
        Contour(in_dem, tmp_fc, interval, base_c)
        if overwrite and arcpy.Exists(out_fc):
            arcpy.management.Delete(out_fc)
        arcpy.management.CopyFeatures(tmp_fc, out_fc)
    finally:
        try:
            if arcpy.Exists(tmp_fc):
                arcpy.management.Delete(tmp_fc)
        except Exception:
            pass
    arcpy.management.AddField(out_fc, "INDEX_KTR", "SHORT")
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
    print(f"OK Contours (interval={interval:.2f}, index every {idx_every} -> {cnt} lines) -> {out_fc}")
    return 0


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


def _esc_html(val):
    s = str(val)
    return (
        s.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace('"', "&quot;")
        .replace("'", "&#39;")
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
        print(err, file=sys.stderr)
        return 1
    if table_out:
        err_tbl = _check_safe_output(table_out, [t1, t2], overwrite)
        if err_tbl:
            print(err_tbl, file=sys.stderr)
            return 1

    f1 = _find_field_ci(t1, f1_req)
    if not f1:
        print(f"Field '{f1_req}' not found in T1 dataset: {t1}", file=sys.stderr)
        return 1
    f2 = _find_field_ci(t2, f2_req)
    if not f2:
        print(f"Field '{f2_req}' not found in T2 dataset: {t2}", file=sys.stderr)
        return 1

    ensure_output_container(out_path, is_batch=False)
    tmp_t1 = os.path.join("in_memory", "gk_chg_t1")
    tmp_t2 = os.path.join("in_memory", "gk_chg_t2")
    tmp_inter = os.path.join("in_memory", "gk_chg_inter")

    totals = {}
    try:
        for tmp in (tmp_t1, tmp_t2, tmp_inter):
            if arcpy.Exists(tmp):
                arcpy.management.Delete(tmp)

        arcpy.management.CopyFeatures(t1, tmp_t1)
        arcpy.management.AddField(tmp_t1, "GK_T1", "TEXT", field_length=64)
        with arcpy.da.UpdateCursor(tmp_t1, [f1, "GK_T1"]) as uc:
            for row in uc:
                val = "<NULL>" if row[0] is None or str(row[0]).strip() == "" else str(row[0]).strip()
                row[1] = val[:64]
                uc.updateRow(row)

        arcpy.management.CopyFeatures(t2, tmp_t2)
        arcpy.management.AddField(tmp_t2, "GK_T2", "TEXT", field_length=64)
        with arcpy.da.UpdateCursor(tmp_t2, [f2, "GK_T2"]) as uc:
            for row in uc:
                val = "<NULL>" if row[0] is None or str(row[0]).strip() == "" else str(row[0]).strip()
                row[1] = val[:64]
                uc.updateRow(row)

        arcpy.analysis.Intersect([tmp_t1, tmp_t2], tmp_inter)
        arcpy.management.Dissolve(tmp_inter, out_path, ["GK_T1", "GK_T2"])

        existing = {f.name.upper() for f in arcpy.ListFields(out_path)}
        if "KLAS_T1" not in existing:
            arcpy.management.AddField(out_path, "KLAS_T1", "TEXT", field_length=64)
        if "KLAS_T2" not in existing:
            arcpy.management.AddField(out_path, "KLAS_T2", "TEXT", field_length=64)
        if "PERUBAHAN" not in existing:
            arcpy.management.AddField(out_path, "PERUBAHAN", "TEXT", field_length=128)
        if "AREA_HA" not in existing:
            arcpy.management.AddField(out_path, "AREA_HA", "DOUBLE")

        sr = getattr(arcpy.Describe(out_path), "spatialReference", None)
        is_geo = bool(sr and getattr(sr, "type", "") == "Geographic")

        with arcpy.da.UpdateCursor(
            out_path,
            ["GK_T1", "GK_T2", "KLAS_T1", "KLAS_T2", "PERUBAHAN", "AREA_HA", "SHAPE@"],
        ) as uc:
            for row in uc:
                c1 = str(row[0]) if row[0] is not None else "<NULL>"
                c2 = str(row[1]) if row[1] is not None else "<NULL>"
                ha = _safe_geodesic_ha(row[6], is_geo)
                label = f"{c1} -> {c2}" if c1 != c2 else f"{c1} (Tetap)"
                row[2] = c1[:64]
                row[3] = c2[:64]
                row[4] = label[:128]
                row[5] = ha
                uc.updateRow(row)
                totals[(c1, c2)] = totals.get((c1, c2), 0.0) + ha

        try:
            arcpy.management.DeleteField(out_path, ["GK_T1", "GK_T2"])
        except Exception:
            pass
    finally:
        for tmp in (tmp_t1, tmp_t2, tmp_inter):
            if arcpy.Exists(tmp):
                try:
                    arcpy.management.Delete(tmp)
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
            "perubahan": f"{c1} -> {c2}" if c1 != c2 else f"{c1} (Tetap)",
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
        if t_parent:
            os.makedirs(t_parent, exist_ok=True)
        ext = os.path.splitext(table_out)[1].lower()
        if ext == ".json":
            with open(table_out, "w", encoding="utf-8") as fh:
                json.dump(report, fh, indent=2)
        elif ext == ".csv":
            import csv
            with open(table_out, "w", newline="", encoding="utf-8") as fh:
                w = csv.writer(fh)
                w.writerow(["KLAS_T1", "KLAS_T2", "PERUBAHAN", "AREA_HA", "PERSEN"])
                for item in transitions:
                    w.writerow([item["klas_t1"], item["klas_t2"], item["perubahan"], item["area_ha"], item["pct"]])
        elif ext == ".html":
            body_rows = "".join(
                f"<tr><td>{_esc_html(i['klas_t1'])}</td><td>{_esc_html(i['klas_t2'])}</td>"
                f"<td>{_esc_html(i['perubahan'])}</td><td style='text-align:right'>{i['area_ha']:.2f}</td>"
                f"<td style='text-align:right'>{i['pct']:.2f}%</td></tr>"
                for i in transitions
            )
            html_doc = (
                "<!DOCTYPE html><html><head><meta charset='utf-8'>"
                "<title>GeoKit Land Cover Change Matrix</title>"
                "<style>body{font-family:system-ui,sans-serif;max-width:920px;margin:2rem auto;padding:0 1rem;color:#1e293b}"
                "table{border-collapse:collapse;width:100%;margin-top:1rem}th,td{border:1px solid #cbd5e1;padding:6px 10px}"
                "th{background:#f1f5f9;text-align:left}</style></head><body>"
                "<h1>Matriks Perubahan Penutupan Lahan</h1>"
                f"<p>Total: <b>{total_ha:.2f} ha</b> | Berubah: <b>{changed_ha:.2f} ha ({report['changed_pct']:.2f}%)</b> | "
                f"Tetap: <b>{unchanged_ha:.2f} ha</b></p>"
                "<table><thead><tr><th>KLAS_T1</th><th>KLAS_T2</th><th>PERUBAHAN</th><th>AREA_HA</th><th>PERSEN</th></tr></thead>"
                f"<tbody>{body_rows}</tbody></table></body></html>"
            )
            with open(table_out, "w", encoding="utf-8") as fh:
                fh.write(html_doc)
        else:
            lines = [
                "# Matriks Perubahan Penutupan Lahan\n",
                f"- **Total Area:** {total_ha:.2f} ha",
                f"- **Berubah (Changed):** {changed_ha:.2f} ha ({report['changed_pct']:.2f}%)",
                f"- **Tetap (Unchanged):** {unchanged_ha:.2f} ha\n",
                "| KLAS_T1 | KLAS_T2 | PERUBAHAN | AREA_HA | % |",
                "| --- | --- | --- | ---: | ---: |",
            ]
            for item in transitions:
                lines.append(
                    f"| {item['klas_t1']} | {item['klas_t2']} | {item['perubahan']} | {item['area_ha']:.2f} | {item['pct']:.2f}% |"
                )
            with open(table_out, "w", encoding="utf-8") as fh:
                fh.write("\n".join(lines) + "\n")

    if as_json:
        print(json.dumps(report, indent=2))
    else:
        print(f"OK Change detection -> {out_path}")
        print(f"   Total: {total_ha:.2f} ha | Changed: {changed_ha:.2f} ha ({report['changed_pct']:.2f}%) | Unchanged: {unchanged_ha:.2f} ha")
        for item in transitions[:15]:
            print(f"   - {item['perubahan']}: {item['area_ha']:.2f} ha ({item['pct']:.2f}%)")
        if table_out:
            print(f"   Table matrix -> {table_out}")
    return 0


def _parse_damage_ratios(raw):
    ratios = {}
    if not raw:
        return ratios
    for tok in str(raw).split(","):
        tok = tok.strip()
        if not tok or "=" not in tok:
            continue
        k, v = tok.split("=", 1)
        try:
            ratios[k.strip().lower()] = max(0.0, min(1.0, float(v.strip())))
        except Exception:
            pass
    return ratios


def _format_level_tag(level_m):
    s = ("%.3f" % float(level_m)).rstrip("0").rstrip(".")
    return s.replace("-", "neg").replace(".", "_") + "m"


def _raster_text_map(raster, field):
    """Pixel value -> text of `field` in the raster attribute table, or None when the table has
    no such field (the pixel value is then the text)."""
    try:
        names = {f.name.lower(): f.name for f in arcpy.ListFields(raster)}
    except (RuntimeError, OSError):
        return None
    real = names.get(str(field).lower())
    if real is None or "value" not in names:
        return None
    out = {}
    with arcpy.da.SearchCursor(raster, [names["value"], real]) as cur:
        for v, t in cur:
            out[int(v)] = "" if t is None else str(t).strip()
    return out


def _raster_cell_count(raster):
    """Cells with a value, from the attribute table's Count, or None without a table."""
    try:
        names = {f.name.lower(): f.name for f in arcpy.ListFields(raster)}
    except (RuntimeError, OSError):
        return None
    if "count" not in names:
        return None
    with arcpy.da.SearchCursor(raster, [names["count"]]) as cur:
        return int(sum(int(r[0] or 0) for r in cur))


def _hsg_grid(hsg, hsg_field, work, cell_w):
    """Soil groups on the land-cover grid (the caller sets snap, extent and CRS): polygons are
    rasterized on `hsg_field`. Returns (raster path, value -> text map or None)."""
    d = arcpy.Describe(hsg)
    if d.dataType in ("ShapeFile", "FeatureClass", "FeatureLayer"):
        if not hsg_field:
            raise ValueError("--hsg-layer is a polygon layer: pass --hsg-field.")
        if hsg_field.lower() not in {f.name.lower() for f in arcpy.ListFields(hsg)}:
            raise ValueError(f"Field '{hsg_field}' not found in {hsg}.")
        out = os.path.join(work, "hsg.tif")
        arcpy.conversion.PolygonToRaster(hsg, hsg_field, out, "CELL_CENTER", "", cell_w)
        # A text field is carried into the raster table; a numeric one becomes the pixel value.
        return out, _raster_text_map(out, hsg_field)
    if not getattr(d, "isInteger", False):
        raise ValueError(f"Soil-group raster {hsg} must be an integer raster.")
    if hsg_field:
        names = _raster_text_map(hsg, hsg_field)
        if names is None:
            raise ValueError(f"Field '{hsg_field}' not found in the attribute table of {hsg}.")
        return hsg, names
    return hsg, None


def cmd_hydro_cn_tabulate(payload):
    """hydro cn raster mode, step 1: cells per land-cover class x soil group (Combine)."""
    lulc = payload["input"]
    lulc_field = payload.get("lulc_field")
    work = payload["work_dir"]
    checkout_spatial_analyst()
    from arcpy.sa import Combine

    desc = arcpy.Describe(lulc)
    sr = desc.spatialReference
    if sr is None or sr.type != "Projected" or abs(float(sr.metersPerUnit) - 1.0) > 1e-6:
        print(
            f"Land-cover raster {lulc} must be in a projected CRS in metres "
            f"(got {getattr(sr, 'name', 'unknown')}). Reproject it first.",
            file=sys.stderr,
        )
        return 1
    if not getattr(desc, "isInteger", False):
        print(f"Land-cover raster {lulc} must be an integer class raster.", file=sys.stderr)
        return 1
    cell_w, cell_h = float(desc.meanCellWidth), float(desc.meanCellHeight)
    lulc_names = None
    if lulc_field:
        lulc_names = _raster_text_map(lulc, lulc_field)
        if lulc_names is None:
            print(f"Field '{lulc_field}' not found in the attribute table of {lulc}.", file=sys.stderr)
            return 1
    combo_path = os.path.join(work, "combo.tif")
    try:
        with arcpy.EnvManager(snapRaster=lulc, extent=lulc, cellSize=lulc, outputCoordinateSystem=sr):
            hsg_r, hsg_names = _hsg_grid(payload["hsg"], payload.get("hsg_field"), work, cell_w)
            Combine([lulc, hsg_r]).save(combo_path)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1

    fields = [f for f in arcpy.ListFields(combo_path) if f.type != "OID"]
    extra = [f.name for f in fields if f.name.lower() not in ("value", "count", "rowid")]
    if len(extra) < 2:
        print(f"Unexpected Combine table fields: {[f.name for f in fields]}", file=sys.stderr)
        return 1
    combos = []
    with arcpy.da.SearchCursor(combo_path, ["Value", "Count", extra[0], extra[1]]) as cur:
        for value, count, lv, hv in cur:
            lv, hv = int(lv), int(hv)
            cls = lulc_names.get(lv, "") if lulc_names is not None else ""
            hsg_text = hsg_names.get(hv, "") if hsg_names is not None else ""
            combos.append({
                "value": int(value),
                "lulc_class": cls or str(lv),
                "hsg_text": hsg_text or str(hv),
                "count": int(count),
            })
    epsg = getattr(sr, "factoryCode", 0) or 0
    result = {
        "crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
        "cell_w": cell_w,
        "cell_h": cell_h,
        "combo_raster": combo_path,
        "lulc_cells": _raster_cell_count(lulc),
        "combos": combos,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Combined land cover x soil group: {len(combos)} combinations")
    return 0


def cmd_hydro_cn_write(payload):
    """hydro cn raster mode, step 2: CN per cell from the resolved combinations, then runoff Q
    (NEH-630 eq. 10-9/10-11: S = 25400/CN - 254, Ia = ratio*S, Q = (P-Ia)^2/(P-Ia+S) for P > Ia)."""
    combo = payload["combo_raster"]
    mapping = {int(v): float(c) for v, c in payload["cn_map"]}
    rain = float(payload["rain_mm"])
    ratio = float(payload["ia_ratio"])
    cn_out, q_out = payload["cn_out"], payload["q_out"]
    inputs = payload.get("inputs") or []
    overwrite = _is_overwrite(payload)
    for out in (cn_out, q_out):
        err = _check_safe_output(out, inputs, overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
    checkout_spatial_analyst()
    from arcpy.sa import Con, Lookup, SetNull, Square

    arcpy.management.AddField(combo, "GK_CN", "DOUBLE")
    with arcpy.da.UpdateCursor(combo, ["Value", "GK_CN"]) as cur:
        for row in cur:
            v = int(row[0])
            if v not in mapping:
                print(f"Combination {v} has no CN from GeoKit.", file=sys.stderr)
                return 1
            row[1] = mapping[v]
            cur.updateRow(row)
    looked = Lookup(combo, "GK_CN")
    cn_r = SetNull(looked < 0, looked)  # -1 = excluded (cloud)
    s_r = 25400.0 / cn_r - 254.0
    ia_r = s_r * ratio
    q_r = Con(ia_r < rain, Square(rain - ia_r) / (rain - ia_r + s_r), 0.0)
    for r, out in ((cn_r, cn_out), (q_r, q_out)):
        parent = os.path.dirname(out)
        if parent:
            os.makedirs(parent, exist_ok=True)
        if overwrite and arcpy.Exists(out):
            arcpy.management.Delete(out)
        r.save(out)
        print(f"OK Raster -> {out}")
    return 0


def _props_float(raster, prop):
    return float(str(arcpy.management.GetRasterProperties(raster, prop).getOutput(0)).replace(",", "."))


def _usle_factor(name, spec, work, cell_w):
    """One USLE factor on the grid (the caller sets snap, extent, cell size and CRS): a float
    constant, or a Raster saved in `work` (rasters by nearest-neighbour, polygons by cell centre)."""
    from arcpy.sa import Float, Raster

    if "value" in spec:
        return float(spec["value"])
    out = os.path.join(work, f"f_{name.lower()}.tif")
    if "raster" in spec:
        Float(Raster(spec["raster"])).save(out)
        return Raster(out)
    poly, field = spec["polygons"], spec["field"]
    fields = {f.name.lower(): f for f in arcpy.ListFields(poly)}
    f = fields.get(str(field).lower())
    if f is None:
        raise ValueError(f"Field '{field}' not found in {poly}.")
    if f.type not in ("Double", "Single", "Integer", "SmallInteger", "BigInteger"):
        raise ValueError(f"Field '{field}' of {poly} must be numeric for {name} (got {f.type}).")
    tmp = os.path.join(work, f"p_{name.lower()}.tif")
    arcpy.conversion.PolygonToRaster(poly, f.name, tmp, "CELL_CENTER", "", cell_w)
    Float(Raster(tmp)).save(out)
    return Raster(out)


def _usle_ls(grid, spec, work, cell_w):
    """LS of P.32/2009 p. 45-46 from the DEM slope (percent) and slope length L (m):
    s <= threshold: sqrt(L)(a + b s + c s^2); above it Gregory (constants from GeoKit)."""
    from arcpy.sa import ATan, Con, Cos, Sin, Slope, SquareRoot

    length = _usle_factor("L", spec["slope_length"], work, cell_w)
    s = Slope(grid, "PERCENT_RISE")
    a, b, c = (float(x) for x in spec["ws"])
    g = spec["gregory"]
    sd = ATan(s / 100.0)
    ws = SquareRoot(length) * (a + b * s + c * s * s)
    greg = ((length / float(g["l0"])) ** float(g["m"])) * float(g["c"]) * (Cos(sd) ** float(g["ec"])) * (
        float(g["h"]) * (Sin(sd) ** float(g["e1"])) + Sin(sd) ** float(g["e2"])
    )
    out = os.path.join(work, "ls.tif")
    Con(s <= float(spec["threshold_pct"]), ws, greg).save(out)
    return out, length


def _ls_flow_arrays(np, acc, slope_deg, aspect, d, spec):
    """LS from flow accumulation per cell (float64 arrays, NaN = NoData), GeoKit constants:
    Moore & Burch (1986) and Desmet & Govers (1996) with McCool S (1987) and m (1989).
    Returns (moore_burch, desmet_govers, flat) where flat marks cells without aspect (x = 1)."""
    u, us = float(spec["unit_length_m"]), float(spec["unit_sin"])
    lmax = spec.get("max_length_m")
    rad = np.radians(slope_deg)
    sin_b = np.sin(rad)
    a_s = acc * d
    a_in = acc * d * d
    if lmax is not None:
        a_s = np.minimum(a_s, float(lmax))
        a_in = np.minimum(a_in, float(lmax) * d)
    mb = (a_s / u) ** float(spec["mb_m"]) * (sin_b / us) ** float(spec["mb_n"])
    ba, bb, bc = (float(x) for x in spec["beta"])
    beta = float(spec["rill_factor"]) * (sin_b / us) / (ba * sin_b ** bb + bc)
    m = beta / (1.0 + beta)
    flat = aspect < 0
    arad = np.radians(np.where(flat, 0.0, aspect))
    x = np.where(flat, 1.0, np.abs(np.sin(arad)) + np.abs(np.cos(arad)))
    length = ((a_in + d * d) ** (m + 1.0) - a_in ** (m + 1.0)) / (x ** m * d ** (m + 2.0) * u ** m)
    lo, hi = spec["s_low"], spec["s_high"]
    s = np.where(np.tan(rad) * 100.0 < float(spec["s_break_pct"]),
                 float(lo[0]) * sin_b + float(lo[1]), float(hi[0]) * sin_b + float(hi[1]))
    return mb, length * s, flat & ~np.isnan(slope_deg)


def _usle_ls_flow(grid, spec, work, cell_w, cell_h):
    """LS of both flow methods from the DEM (Fill unless spec["fill"] is false, D8 Flow Direction,
    Flow Accumulation, Slope and Aspect of that surface). Returns (LS of the primary method,
    {method: path}, flat path, path of the rise by Fill or None)."""
    import numpy as np
    from arcpy.sa import Aspect, Fill, Float, FlowAccumulation, FlowDirection, Raster, Slope

    if abs(cell_w - cell_h) > 1e-6 * cell_w:
        raise ValueError(f"LS from flow accumulation needs square cells (got {cell_w} x {cell_h}).")
    filled = Fill(Float(grid)) if spec.get("fill", True) else Float(grid)
    filled.save(os.path.join(work, "dem_fill.tif"))
    rise_path = None
    if spec.get("fill", True):
        rise_path = os.path.join(work, "fill_rise.tif")
        (filled - Float(grid)).save(rise_path)
    acc_path = os.path.join(work, "flow_acc.tif")
    FlowAccumulation(FlowDirection(filled, "NORMAL", None, "D8"), None, "FLOAT", "D8").save(acc_path)
    slope_path, aspect_path = os.path.join(work, "slope_deg.tif"), os.path.join(work, "aspect.tif")
    Slope(filled, "DEGREE").save(slope_path)
    Aspect(filled).save(aspect_path)
    ref = Raster(acc_path)
    arrays = [arcpy.RasterToNumPyArray(p, nodata_to_value=np.nan).astype(np.float64)
              for p in (acc_path, slope_path, aspect_path)]
    if len({a.shape for a in arrays}) != 1:
        raise ValueError("Flow accumulation, slope and aspect grids differ in size.")
    acc, slope, aspect = arrays
    with np.errstate(invalid="ignore", divide="ignore"):
        mb, dg, flat = _ls_flow_arrays(np, acc, slope, aspect, cell_w, spec)
    corner = arcpy.Point(ref.extent.XMin, ref.extent.YMin)
    nodata = -9999.0
    paths = {}
    invalid = np.isnan(acc) | np.isnan(slope)
    for name, arr in (("moore_burch", mb), ("desmet_govers", dg)):
        out = os.path.join(work, f"ls_{name}.tif")
        arcpy.NumPyArrayToRaster(np.where(invalid | np.isnan(arr), nodata, arr), corner, cell_w, cell_h, nodata).save(out)
        arcpy.management.DefineProjection(out, ref.spatialReference)
        paths[name] = out
    flat_path = os.path.join(work, "ls_flat.tif")
    flat_int = np.where(invalid, -1, flat.astype(np.int32)).astype(np.int32)
    arcpy.NumPyArrayToRaster(flat_int, corner, cell_w, cell_h, -1).save(flat_path)
    arcpy.management.DefineProjection(flat_path, ref.spatialReference)
    return paths[spec["primary"]], paths, flat_path, rise_path


def _usle_class(a, breaks):
    """Erosion class 1 + (number of lower bounds that A reaches); NoData where A is NoData."""
    from arcpy.sa import Con, Int

    cls = Con(a >= float(breaks[0]), 2, 1)
    for b in breaks[1:]:
        cls = cls + Con(a >= float(b), 1, 0)
    return Int(cls)


def _solum_row_const(v, payload):
    for op, bound, r in payload["solum_rules"]:
        if (v > float(bound)) if op == ">" else (v >= float(bound)):
            return int(r)
    return int(payload["solum_default_row"])


def _usle_tbe(cls, solum, payload, out):
    """TBE code index 1..5 per cell from the solum row (GeoKit rules) and the erosion class."""
    from arcpy.sa import Con, Int, Reclassify, RemapValue

    if isinstance(solum, float):
        row = _solum_row_const(solum, payload)
    else:
        # First matching rule wins: nest from the last rule outwards.
        row = int(payload["solum_default_row"])
        for op, bound, r in reversed(payload["solum_rules"]):
            hit = solum > float(bound) if op == ">" else solum >= float(bound)
            row = Con(hit, int(r), row)
    key = Int(row * 5 + cls - 1)
    remap = [[ri * 5 + ci, int(code)] for ri, codes in enumerate(payload["tbe_matrix"]) for ci, code in enumerate(codes)]
    Reclassify(key, "Value", RemapValue(remap), "NODATA").save(out)


def _value_counts(raster):
    arcpy.management.BuildRasterAttributeTable(raster, "Overwrite")
    with arcpy.da.SearchCursor(raster, ["Value", "Count"]) as cur:
        return {str(int(v)): int(c) for v, c in cur}


def _zonal_rows(zones, a_path, table):
    from arcpy.sa import ZonalStatisticsAsTable

    ZonalStatisticsAsTable(zones, "Value", a_path, table, "DATA", "ALL")
    with arcpy.da.SearchCursor(table, ["Value", "COUNT", "SUM", "MAX"]) as cur:
        return [(int(v), int(n), float(s), float(m)) for v, n, s, m in cur]


def _t_mismatch(table, t, depth, work):
    """Cells whose T lies outside the P.61/2014 Tabel 4 range for their soil thickness."""
    from arcpy.sa import Con

    bad = Con(t >= 0, 0, 0)
    for row in table:
        in_bin = None
        if row["depth_lo"] is not None:
            lo = float(row["depth_lo"])
            in_bin = depth >= lo if row["depth_lo_incl"] else depth > lo
        if row["depth_hi"] is not None:
            hi_v = float(row["depth_hi"])
            hi = depth <= hi_v if row["depth_hi_incl"] else depth < hi_v
            in_bin = hi if in_bin is None else in_bin & hi
        outside = t <= float(row["t_lo"])
        if row["t_hi"] is not None:
            outside = outside | (t > float(row["t_hi"]))
        bad = bad + Con(in_bin & outside, 1, 0)
    path = os.path.join(work, "t_mismatch.tif")
    bad.save(path)
    return _value_counts(path).get("1", 0)


def _usle_ie(spec, t, depth, work, work_out):
    """Erosion index IE = A / T per cell and its class (P.61/2014 Tabel 5, upper bounds
    inclusive), the sum of T over the cells with A, and the Tabel 4 check with soil depth."""
    from arcpy.sa import Con, Int, IsNull, Raster

    has_a = IsNull(Raster(work_out["a"])) == 0
    t_path = os.path.join(work, "t_on_a.tif")
    Con(has_a, t).save(t_path)
    t_r = Raster(t_path)
    (Raster(work_out["a"]) / t_r).save(work_out["ie"])
    ie = Raster(work_out["ie"])
    cls = Con(ie > float(spec["breaks"][0]), 2, 1)
    for b in spec["breaks"][1:]:
        cls = cls + Con(ie > float(b), 1, 0)
    Int(cls).save(work_out["ie_class"])
    rows = _zonal_rows(work_out["class"], t_path, os.path.join(work, "t_stats.dbf"))
    out = {
        "ie_class_cells": _value_counts(work_out["ie_class"]),
        "t_sum": sum(s for _, _, s, _ in rows),
        "t_path": t_path,
        "t_mismatch_cells": None,
    }
    if depth is not None:
        out["t_mismatch_cells"] = _t_mismatch(spec["t_table"], t_r, Con(has_a, depth), work)
    return out


def _usle_subbasins(spec, a_path, work, cell_w, t_path=None):
    poly, field = spec["polygons"], spec["field"]
    if str(field).lower() not in {f.name.lower() for f in arcpy.ListFields(poly)}:
        raise ValueError(f"Field '{field}' not found in {poly}.")
    zones = os.path.join(work, "subbasins.tif")
    arcpy.conversion.PolygonToRaster(poly, field, zones, "CELL_CENTER", "", cell_w)
    names = _raster_text_map(zones, field)
    rows = _zonal_rows(zones, a_path, os.path.join(work, "sub_stats.dbf"))
    t_by = {}
    if t_path:
        t_by = {v: s for v, _, s, _ in _zonal_rows(zones, t_path, os.path.join(work, "sub_t.dbf"))}
    return [
        {"name": (names or {}).get(v) or str(v), "cells": n, "a_sum": s, "t_sum": t_by.get(v)}
        for v, n, s, _ in rows
    ]


def _usle_aoi(aoi, work, cell_w):
    """AOI polygons on the grid (the caller sets the environment): raster with data inside."""
    if not aoi:
        return None
    d = arcpy.Describe(aoi)
    if getattr(d, "shapeType", "") != "Polygon":
        raise ValueError(f"--aoi {aoi} must be a polygon layer.")
    out = os.path.join(work, "aoi.tif")
    arcpy.conversion.PolygonToRaster(aoi, d.OIDFieldName, out, "CELL_CENTER", "", cell_w)
    return out


def _inside(mask, r):
    """`r` inside the AOI (NoData outside), or `r` itself without an AOI."""
    from arcpy.sa import Con, IsNull, Raster

    return r if mask is None else Con(IsNull(Raster(mask)) == 0, r)


def cmd_hydro_usle_compute(payload):
    """hydro usle raster mode, step 1: A = R x K x LS x C x P per cell on the DEM/LS grid, erosion
    class and TBE in the work folder, and the counts and sums GeoKit needs for the report."""
    grid_spec = payload["grid"]
    grid = grid_spec.get("dem") or grid_spec.get("ls")
    work = payload["work_dir"]
    checkout_spatial_analyst()
    from arcpy.sa import Float, IsNull, Raster

    desc = arcpy.Describe(grid)
    sr = desc.spatialReference
    if sr is None or sr.type != "Projected" or abs(float(sr.metersPerUnit) - 1.0) > 1e-6:
        print(
            f"Grid raster {grid} must be in a projected CRS in metres "
            f"(got {getattr(sr, 'name', 'unknown')}). Reproject it first.",
            file=sys.stderr,
        )
        return 1
    cell_w, cell_h = float(desc.meanCellWidth), float(desc.meanCellHeight)
    work_out = {k: os.path.join(work, f"{k}.tif") for k in ("a", "class", "tbe", "ie", "ie_class")}
    ranges = {}
    try:
        with arcpy.EnvManager(snapRaster=grid, extent=grid, cellSize=grid, outputCoordinateSystem=sr):
            mask = _usle_aoi(payload.get("aoi"), work, cell_w)
            facs = {}
            for name in ("R", "K", "C", "P", "SOLUM", "T", "SOIL_DEPTH"):
                spec = payload["factors"].get(name)
                if spec is not None:
                    facs[name] = _usle_factor(name, spec, work, cell_w)
            ls_compare, flat_cells, fill_raised, fill_max = None, None, None, None
            if payload.get("ls_flow"):
                ls_path, ls_paths, flat_path, rise_path = _usle_ls_flow(
                    grid, payload["ls_flow"], work, cell_w, cell_h
                )
                if rise_path is not None:
                    from arcpy.sa import Con

                    raised = os.path.join(work, "fill_raised.tif")
                    _inside(mask, Con(Raster(rise_path) > 0, 1, 0)).save(raised)
                    fill_raised = _value_counts(raised).get("1", 0)
                    rise_aoi = _inside(mask, Raster(rise_path))
                    rise_aoi.save(os.path.join(work, "fill_rise_aoi.tif"))
                    arcpy.management.CalculateStatistics(rise_aoi)
                    fill_max = _props_float(rise_aoi, "MAXIMUM")
                ls_compare = {}
                for name, path in ls_paths.items():
                    r = _inside(mask, Raster(path))
                    r.save(os.path.join(work, f"cmp_{name}.tif"))
                    arcpy.management.CalculateStatistics(r)
                    ls_compare[name] = [_props_float(r, k) for k in ("MINIMUM", "MEAN", "MAXIMUM")]
                flat_aoi = os.path.join(work, "flat_aoi.tif")
                _inside(mask, Raster(flat_path)).save(flat_aoi)
                flat_cells = _value_counts(flat_aoi).get("1", 0)
                if mask is not None:
                    _inside(mask, Raster(ls_path)).save(os.path.join(work, "ls_aoi.tif"))
                    ls_path = os.path.join(work, "ls_aoi.tif")
                work_out["ls"] = ls_path
                ls = Raster(ls_path)
            elif "dem" in grid_spec:
                ls_path, length = _usle_ls(grid, payload["ls_p32"], work, cell_w)
                if mask is not None:
                    _inside(mask, Raster(ls_path)).save(os.path.join(work, "ls_aoi.tif"))
                    ls_path = os.path.join(work, "ls_aoi.tif")
                work_out["ls"] = ls_path
                if not isinstance(length, float):
                    facs["L"] = length
                ls = Raster(ls_path)
            else:
                # A copy, so statistics are never written next to the user's raster.
                ls_copy = os.path.join(work, "ls_in.tif")
                Float(Raster(grid)).save(ls_copy)
                ls = Raster(ls_copy)
                facs["LS"] = ls
            for name, f in facs.items():
                if not isinstance(f, float):
                    # Ranges inside the AOI only: values outside it are never used.
                    if mask is not None:
                        f = _inside(mask, f)
                        f.save(os.path.join(work, f"range_{name.lower()}.tif"))
                    arcpy.management.CalculateStatistics(f)
                    ranges[name] = [_props_float(f, "MINIMUM"), _props_float(f, "MAXIMUM")]
            a = _inside(mask, facs["R"] * facs["K"] * ls * facs["C"] * facs["P"])
            a.save(work_out["a"])
            cls = _usle_class(Raster(work_out["a"]), payload["class_breaks"])
            cls.save(work_out["class"])
            if "SOLUM" in facs:
                _usle_tbe(Raster(work_out["class"]), facs["SOLUM"], payload, work_out["tbe"])
            else:
                del work_out["tbe"]
            ie_stats = {}
            if payload.get("ie"):
                ie_stats = _usle_ie(payload["ie"], facs["T"], facs.get("SOIL_DEPTH"), work, work_out)
            else:
                del work_out["ie"], work_out["ie_class"]
            null_path = os.path.join(work, "grid_null.tif")
            _inside(mask, IsNull(grid)).save(null_path)
            grid_cells = _value_counts(null_path).get("0", 0)
            rows = _zonal_rows(work_out["class"], work_out["a"], os.path.join(work, "class_stats.dbf"))
            subs = None
            if payload.get("subbasins"):
                subs = _usle_subbasins(
                    payload["subbasins"], work_out["a"], work, cell_w, ie_stats.get("t_path")
                )
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    epsg = getattr(sr, "factoryCode", 0) or 0
    result = {
        "crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
        "cell_w": cell_w,
        "cell_h": cell_h,
        "grid_cells": grid_cells,
        "a_cells": sum(n for _, n, _, _ in rows),
        "a_sum": sum(s for _, _, s, _ in rows),
        "a_max": max((m for _, _, _, m in rows), default=0.0),
        "class_cells": {str(v): n for v, n, _, _ in rows},
        "tbe_cells": _value_counts(work_out["tbe"]) if "tbe" in work_out else None,
        "factor_range": ranges,
        "subbasins": subs,
        "ie_class_cells": ie_stats.get("ie_class_cells"),
        "t_sum": ie_stats.get("t_sum"),
        "t_mismatch_cells": ie_stats.get("t_mismatch_cells"),
        "ls_compare": ls_compare,
        "flat_cells": flat_cells,
        "fill_raised_cells": fill_raised,
        "fill_max_rise_m": fill_max,
        "dem_integer": bool(getattr(desc, "isInteger", False)) if payload.get("ls_flow") else None,
        "work": work_out,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK USLE on {result['a_cells']} cells")
    return 0


def _criteria_grid(ref):
    """Spatial reference and cell size of a criterion's reference raster (projected, metres)."""
    desc = arcpy.Describe(ref)
    sr = desc.spatialReference
    if sr is None or sr.type != "Projected" or abs(float(sr.metersPerUnit) - 1.0) > 1e-6:
        raise ValueError(
            f"Reference raster {ref} must be in a projected CRS in metres "
            f"(got {getattr(sr, 'name', 'unknown')}). Reproject it first."
        )
    return sr, float(desc.meanCellWidth), float(desc.meanCellHeight)


def _numeric_field(layer, field, what):
    fields = {f.name.lower(): f for f in arcpy.ListFields(layer)}
    f = fields.get(str(field).lower())
    if f is None:
        raise ValueError(f"Field '{field}' not found in {layer}.")
    if f.type not in ("Double", "Single", "Integer", "SmallInteger", "BigInteger"):
        raise ValueError(f"Field '{field}' of {layer} must be numeric for {what} (got {f.type}).")
    return f.name


def _criteria_raster(tool, src, spec, work, cell_w):
    """The criterion raster of `tool` on the current environment grid."""
    from arcpy.sa import EucDistance, KernelDensity, Raster

    shape = getattr(arcpy.Describe(src), "shapeType", "")
    if tool == "distance":
        if shape not in ("Point", "Multipoint", "Polyline", "Polygon"):
            raise ValueError(f"{src} must be a point, line or polygon layer (got {shape or 'no geometry'}).")
        dist = spec.get("max_distance")
        return EucDistance(src, float(dist) if dist is not None else "#", cell_w, "#", "PLANAR")
    if tool == "density":
        if shape not in ("Point", "Multipoint", "Polyline"):
            raise ValueError(f"{src} must be a point or line layer for kernel density (got {shape or 'no geometry'}).")
        pop = spec.get("population_field")
        pop = _numeric_field(src, pop, "the population field") if pop else "NONE"
        return KernelDensity(src, pop, cell_w, float(spec["radius"]), spec["area_unit"], "DENSITIES", "PLANAR")
    if shape != "Polygon":
        raise ValueError(f"{src} must be a polygon layer to rasterize (got {shape or 'no geometry'}).")
    field = _numeric_field(src, spec["field"], "rasterize")
    tmp = os.path.join(work, "rasterized.tif")
    arcpy.conversion.PolygonToRaster(src, field, tmp, "CELL_CENTER", "", cell_w)
    return Raster(tmp)


def _criteria_cmd(tool, payload):
    """raster distance | density | rasterize on the grid of the reference raster, AOI-masked,
    written as an LZW GeoTIFF; statistics go to result_json."""
    checkout_spatial_analyst()
    from arcpy.sa import IsNull, Raster

    ref, out, work = payload["reference"], payload["out"], payload["work_dir"]
    try:
        sr, cell_w, cell_h = _criteria_grid(ref)
        with arcpy.EnvManager(snapRaster=ref, extent=ref, cellSize=ref, outputCoordinateSystem=sr):
            mask = _usle_aoi(payload.get("aoi"), work, cell_w)
            r = _inside(mask, _criteria_raster(tool, payload["input"], payload["spec"], work, cell_w))
            tmp = os.path.join(work, "criterion.tif")
            r.save(tmp)
            null_path = os.path.join(work, "null.tif")
            IsNull(Raster(tmp)).save(null_path)
            cells = _value_counts(null_path).get("0", 0)
            if cells == 0:
                raise ValueError(f"No cell of {ref} got a value: check that the layers overlap it.")
            arcpy.management.CalculateStatistics(tmp)
            stats = {k: _props_float(tmp, prop) for k, prop in (("min", "MINIMUM"), ("mean", "MEAN"), ("max", "MAXIMUM"))}
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    parent = os.path.dirname(out)
    if parent:
        os.makedirs(parent, exist_ok=True)
    if _is_overwrite(payload) and arcpy.Exists(out):
        arcpy.management.Delete(out)
    with arcpy.EnvManager(compression="LZW"):
        arcpy.management.CopyRaster(tmp, out)
    epsg = getattr(sr, "factoryCode", 0) or 0
    result = {
        "crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
        "cell_w": cell_w,
        "cell_h": cell_h,
        "cells": cells,
        **stats,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Raster -> {out}")
    return 0


def cmd_raster_distance(payload):
    return _criteria_cmd("distance", payload)


def cmd_raster_density(payload):
    return _criteria_cmd("density", payload)


def cmd_raster_rasterize(payload):
    return _criteria_cmd("rasterize", payload)


def _same_crs(a, b):
    sa_, sb = arcpy.Describe(a).spatialReference, arcpy.Describe(b).spatialReference
    if sa_.factoryCode and sb.factoryCode:
        return sa_.factoryCode == sb.factoryCode
    return sa_.name == sb.name


def _incidence_cos(spec, los):
    """cos(incidence) as a Raster or a float, and the incidence range in degrees.
    spec: {"deg": f} | {"raster": path} (degrees) | {"lv_theta": path} (HyP3, radians from horizontal)."""
    from arcpy.sa import Cos, Raster, Sin

    if "deg" in spec:
        deg = float(spec["deg"])
        return math.cos(math.radians(deg)), deg, deg
    path = spec.get("raster") or spec.get("lv_theta")
    if not _same_crs(path, los):
        raise ValueError(f"{path} must be in the same CRS as {los}.")
    arcpy.management.CalculateStatistics(path)
    lo, hi = _props_float(path, "MINIMUM"), _props_float(path, "MAXIMUM")
    if "raster" in spec:
        if not (0.0 < lo and hi < 90.0):
            raise ValueError(f"Incidence raster {path} must hold degrees between 0 and 90 (got {lo} to {hi}).")
        return Cos(Raster(path) * (math.pi / 180.0)), lo, hi
    if not (0.0 < lo and hi < math.pi / 2):
        raise ValueError(
            f"lv_theta raster {path} must hold radians between 0 and pi/2 (got {lo} to {hi}); "
            "is it in degrees?"
        )
    # HyP3 lv_theta is the look-vector elevation from the horizontal: incidence = 90 deg - lv_theta.
    return Sin(Raster(path)), 90.0 - math.degrees(hi), 90.0 - math.degrees(lo)


def cmd_insar_los_to_vertical(payload):
    """Vertical displacement or velocity = sign x scale x LOS / cos(incidence), on the LOS grid,
    positive up. Assumes the motion is vertical only."""
    checkout_spatial_analyst()
    from arcpy.sa import Float, IsNull, Raster

    los, out, work = payload["input"], payload["out"], payload["work_dir"]
    factor = float(payload["sign"]) * float(payload["scale"])
    try:
        with arcpy.EnvManager(snapRaster=los, extent=los, cellSize=los,
                              outputCoordinateSystem=arcpy.Describe(los).spatialReference):
            cos_inc, inc_lo, inc_hi = _incidence_cos(payload["incidence"], los)
            vert = Float(Raster(los)) * factor / cos_inc
            tmp = os.path.join(work, "vertical.tif")
            vert.save(tmp)
            null_path = os.path.join(work, "null.tif")
            IsNull(Raster(tmp)).save(null_path)
            cells = _value_counts(null_path).get("0", 0)
            if cells == 0:
                raise ValueError(f"No cell of {los} got a value: check that the incidence covers it.")
            arcpy.management.CalculateStatistics(tmp)
            stats = {k: _props_float(tmp, p) for k, p in (("min", "MINIMUM"), ("mean", "MEAN"), ("max", "MAXIMUM"))}
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    parent = os.path.dirname(out)
    if parent:
        os.makedirs(parent, exist_ok=True)
    if _is_overwrite(payload) and arcpy.Exists(out):
        arcpy.management.Delete(out)
    with arcpy.EnvManager(compression="LZW"):
        arcpy.management.CopyRaster(tmp, out)
    desc = arcpy.Describe(los)
    result = {"cells": cells, "cell_w": float(desc.meanCellWidth), "cell_h": float(desc.meanCellHeight),
              "incidence_min_deg": inc_lo, "incidence_max_deg": inc_hi, **stats}
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Vertical -> {out}")
    return 0


def _window_stats(values, nodata):
    """Median and count of the valid cells of a window (plain lists: NaN and nodata are invalid)."""
    valid = [float(v) for v in values if v == v and (nodata is None or v != nodata)]
    if not valid:
        return None, 0
    return statistics.median(valid), len(valid)


def _window_bounds(row, col, half, rows, cols):
    """Clipped [r0, r1) x [c0, c1) window around (row, col); None when the centre is off the raster."""
    if not (0 <= row < rows and 0 <= col < cols):
        return None
    return max(row - half, 0), min(row + half + 1, rows), max(col - half, 0), min(col + half + 1, cols)


def cmd_insar_validate_points(payload):
    """Median of a window x window block of the raster around each point, beside the point's
    reference value; result_json gets one row per point (metrics are computed by GeoKit)."""
    raster, points = payload["input"], payload["points"]
    ref_field, id_field, window = payload["ref_field"], payload.get("id_field"), int(payload["window"])
    desc = arcpy.Describe(raster)
    sr = desc.spatialReference
    ext, cw, ch = desc.extent, float(desc.meanCellWidth), float(desc.meanCellHeight)
    rows, cols = int(desc.height), int(desc.width)
    is_float = str(arcpy.Raster(raster).pixelType).startswith("F")
    nodata = None if is_float else getattr(arcpy.Raster(raster), "noDataValue", None)
    try:
        fields = ["SHAPE@", _numeric_field(points, ref_field, "the reference value")]
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    if id_field:
        fields.append(id_field)
    half, out_rows = window // 2, []
    with arcpy.da.SearchCursor(points, fields) as cur:
        for i, rec in enumerate(cur, start=1):
            shape, ref = rec[0], rec[1]
            if shape is None:
                continue
            pt = shape.projectAs(sr).firstPoint
            row, col = int((ext.YMax - pt.Y) // ch), int((pt.X - ext.XMin) // cw)
            bounds = _window_bounds(row, col, half, rows, cols)
            value, n = None, 0
            if bounds:
                r0, r1, c0, c1 = bounds
                corner = arcpy.Point(ext.XMin + c0 * cw, ext.YMax - r1 * ch)
                kw = {"nodata_to_value": float("nan")} if is_float else {}
                block = arcpy.RasterToNumPyArray(raster, corner, c1 - c0, r1 - r0, **kw).tolist()
                value, n = _window_stats([v for line in block for v in line], nodata)
            out_rows.append({"id": str(rec[2]) if id_field else str(i), "x": pt.X, "y": pt.Y,
                             "reference": None if ref is None else float(ref), "raster": value,
                             "valid_cells": n})
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump({"crs_label": sr.name, "window_cells": window * window, "rows": out_rows}, fh)
    print(f"OK {len(out_rows)} points sampled")
    return 0


def cmd_hydro_usle_write(payload):
    """hydro usle raster mode, step 2: copy the checked work rasters to their targets (LZW)."""
    pairs = payload["rasters"]
    inputs = payload.get("inputs") or []
    overwrite = _is_overwrite(payload)
    for _, out, *_ in pairs:
        err = _check_safe_output(out, inputs, overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
    with arcpy.EnvManager(compression="LZW"):
        for src, out, *rest in pairs:
            parent = os.path.dirname(out)
            if parent:
                os.makedirs(parent, exist_ok=True)
            if overwrite and arcpy.Exists(out):
                arcpy.management.Delete(out)
            arcpy.management.CopyRaster(src, out)
            labels = rest[0] if rest else None
            if labels:
                _write_class_labels(out, labels)
            print(f"OK Raster -> {out}")
    return 0


def _write_class_labels(raster, labels):
    """Legend text per pixel value in the attribute table (KELAS), so a unique-value legend
    shows the class names instead of 1..5."""
    # CopyRaster carries the work raster's table; rebuilding it on the copy fails (ERROR 000049).
    if "value" not in {f.name.lower() for f in arcpy.ListFields(raster)}:
        arcpy.management.BuildRasterAttributeTable(raster)
    arcpy.management.AddField(raster, "KELAS", "TEXT", field_length=40)
    names = {int(v): str(t) for v, t in labels}
    with arcpy.da.UpdateCursor(raster, ["Value", "KELAS"]) as cur:
        for row in cur:
            row[1] = names.get(int(row[0]), str(row[0]))
            cur.updateRow(row)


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
    return str(val)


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
        print(err, file=sys.stderr)
        return 1
    if table_out:
        err = _check_safe_output(table_out, [hazard, assets], overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
    parent = os.path.dirname(out_path)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)

    haz_field = _find_field_ci(hazard, haz_field_req)
    if not haz_field:
        raise RuntimeError(f"Field '{haz_field_req}' not found in hazard layer '{hazard}'")
    asset_field = _find_field_ci(assets, asset_field_req) if asset_field_req else None
    if asset_field_req and not asset_field:
        raise RuntimeError(f"Field '{asset_field_req}' not found in assets layer '{assets}'")
    val_field = _find_field_ci(assets, val_field_req) if val_field_req else None
    if val_field_req and not val_field:
        raise RuntimeError(f"Field '{val_field_req}' not found in assets layer '{assets}'")

    shape_type = (getattr(arcpy.Describe(assets), "shapeType", "Polygon") or "Polygon").lower()
    qty_unit = "ha" if "poly" in shape_type and "line" not in shape_type else ("km" if "line" in shape_type else "count")

    unused = _exposure_ratio_check(hazard, haz_field, ratios) if ratios else []
    arcpy.Intersect_analysis([assets, hazard], out_path, "ALL")
    out_fields = {f.name.lower(): f.name for f in arcpy.ListFields(out_path)}

    # Resolve intersected field names (ArcPy appends _1 when hazard & assets share a field name)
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


HANDLERS = {
    "info": cmd_info,
    "project": cmd_project,
    "clip": cmd_clip,
    "merge": cmd_merge,
    "pack": cmd_pack,
    "unpack": cmd_unpack,
    "repair": cmd_repair,
    "buffer": cmd_buffer,
    "dissolve": cmd_dissolve,
    "calc_geom": cmd_calc_geom,
    "intersect": cmd_intersect,
    "erase": cmd_erase,
    "spatial_join": cmd_spatial_join,
    "gp_tools": cmd_gp_tools,
    "gp_tool_usage": cmd_gp_tool_usage,
    "gp_run": cmd_gp_run,
    "gp_model_info": cmd_gp_model_info,
    "gp_model_run": cmd_gp_model_run,
    "xy2shp": cmd_xy2shp,
    "convert": cmd_convert,
    "values": cmd_values,
    "classify": cmd_classify,
    "calc_field": cmd_calc_field,
    "union": cmd_union,
    "select": cmd_select,
    "export_table": cmd_export_table,
    "flatten_2d": cmd_flatten_2d,
    "define_crs": cmd_define_crs,
    "split": cmd_split,
    "clean_fields": cmd_clean_fields,
    "explode": cmd_explode,
    "centroid": cmd_centroid,
    "join": cmd_join,
    "multi_buffer": cmd_multi_buffer,
    "thiessen": cmd_thiessen,
    "near": cmd_near,
    "eliminate": cmd_eliminate,
    "delete_duplicates": cmd_delete_duplicates,
    "change": cmd_change,
    "exposure": cmd_exposure,
    "topo_check": cmd_topo_check,
    "topo_fix": cmd_topo_fix,
    "qa_check": cmd_qa_check,
    "layout_list": cmd_layout_list,
    "layout_export": cmd_layout_export,
    "layout_map_series": cmd_layout_map_series,
    "layout_update": cmd_layout_update,
    "map_broken_links": cmd_map_broken_links,
    "map_fix_links": cmd_map_fix_links,
    "map_add_layer": cmd_map_add_layer,
    "map_style": cmd_map_style,
    "raster_mosaic": cmd_raster_mosaic,
    "raster_terrain": cmd_raster_terrain,
    "raster_zonal_stats": cmd_raster_zonal_stats,
    "raster_reclass": cmd_raster_reclass,
    "raster_weighted_sum": cmd_raster_weighted_sum,
    "raster_interpolate": cmd_raster_interpolate,
    "raster_index": cmd_raster_index,
    "raster_composite": cmd_raster_composite,
    "raster_contour": cmd_raster_contour,
    "raster_distance": cmd_raster_distance,
    "raster_density": cmd_raster_density,
    "raster_rasterize": cmd_raster_rasterize,
    "insar_los_to_vertical": cmd_insar_los_to_vertical,
    "insar_validate_points": cmd_insar_validate_points,
    "raster_align": cmd_raster_align,
    "raster_extract_points": cmd_raster_extract_points,
    "raster_morphometry": cmd_raster_morphometry,
    "raster_georef": cmd_raster_georef,
    "hydro_delineate": cmd_hydro_delineate,
    "hydro_basin": cmd_hydro_basin,
    "hydro_flood_inundation": cmd_hydro_flood_inundation,
    "hydro_cn_tabulate": cmd_hydro_cn_tabulate,
    "hydro_cn_write": cmd_hydro_cn_write,
    "model_validate_tabulate": cmd_model_validate_tabulate,
    "model_overlay_compute": cmd_model_overlay_compute,
    "hydro_usle_compute": cmd_hydro_usle_compute,
    "hydro_usle_write": cmd_hydro_usle_write,
}


PROVENANCE_ACTIONS = {
    "classify",
    "calc_field",
    "union",
    "change",
    "exposure",
    "hydro_flood_inundation",
    "topo_fix",
    "raster_reclass",
    "raster_weighted_sum",
    "raster_interpolate",
    "raster_index",
    "raster_composite",
    "raster_contour",
    "raster_distance",
    "raster_density",
    "raster_rasterize",
    "insar_los_to_vertical",
    "raster_align",
    "raster_morphometry",
    "raster_georef",
    "hydro_delineate",
    "hydro_basin",
}


def _write_provenance(action, payload, engine_name, elapsed_sec):
    if action not in PROVENANCE_ACTIONS:
        return
    if os.environ.get("GEOKIT_NO_PROVENANCE") in ("1", "true", "TRUE"):
        return
    import datetime

    target = payload.get("out") or payload.get("input")
    if not target:
        return
    try:
        if os.path.isdir(target):
            sidecar = os.path.join(target, "geokit_provenance.json")
        else:
            sidecar = target + ".geokit.json"
        parent = os.path.dirname(sidecar)
        if parent and not os.path.isdir(parent):
            return
        safe_params = {
            k: v
            for k, v in payload.items()
            if k not in ("token", "gcps") and v is not None
        }
        record = {
            "geokit_provenance_version": 1,
            "action": action,
            "engine": engine_name,
            "timestamp_utc": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
            "duration_sec": round(float(elapsed_sec), 3),
            "output": target,
            "parameters": safe_params,
        }
        with open(sidecar, "w", encoding="utf-8") as fh:
            json.dump(record, fh, indent=2)
    except Exception:
        pass


class GeoJSONStagingError(Exception):
    """A GeoJSON input that cannot be staged safely; the message is shown to the user as is."""


# GeoJSON geometry type -> JSONToFeatures geometry_type. JSONToFeatures defaults to POLYGON and
# silently drops every other type, so a point/line GeoJSON became an empty class (audit P0-4).
_GEOJSON_GEOMETRY_TYPES = {
    "Point": "POINT",
    "MultiPoint": "MULTIPOINT",
    "LineString": "POLYLINE",
    "MultiLineString": "POLYLINE",
    "Polygon": "POLYGON",
    "MultiPolygon": "POLYGON",
}


def _geojson_geometry_type(path):
    """Return (JSONToFeatures geometry_type, number of features with a geometry) for a GeoJSON file."""
    name = os.path.basename(path)
    try:
        with open(path, encoding="utf-8-sig") as f:
            data = json.load(f)
    except (OSError, ValueError) as exc:
        raise GeoJSONStagingError(f"Cannot read GeoJSON '{name}': {exc}") from exc
    kind = data.get("type") if isinstance(data, dict) else None
    if kind == "FeatureCollection":
        features = data.get("features") or []
    elif kind == "Feature":
        features = [data]
    else:
        raise GeoJSONStagingError(
            f"GeoJSON '{name}' must be a FeatureCollection or a Feature (found type: {kind!r})."
        )
    found = {}
    count = 0
    for feat in features:
        geom = feat.get("geometry") if isinstance(feat, dict) else None
        if not geom:
            continue
        gtype = geom.get("type")
        if gtype not in _GEOJSON_GEOMETRY_TYPES:
            raise GeoJSONStagingError(
                f"GeoJSON '{name}' has unsupported geometry type {gtype!r}; "
                "use Point, LineString, Polygon or their Multi* forms."
            )
        found.setdefault(_GEOJSON_GEOMETRY_TYPES[gtype], set()).add(gtype)
        count += 1
    if len(found) > 1:
        seen = ", ".join(sorted(t for types in found.values() for t in types))
        raise GeoJSONStagingError(
            f"GeoJSON '{name}' mixes geometry types ({seen}); ArcGIS needs one type per layer. "
            "Split it by geometry type, or run with --engine gdal."
        )
    return (next(iter(found)) if found else "POLYGON"), count


def _stage_geojson_payload(payload):
    """Converts any .geojson input/AOI/overlay paths in payload to temp .shp via JSONToFeatures
    so ArcGIS GP tools never fail with ERROR 000732 on GeoJSON files.

    Raises GeoJSONStagingError (after removing anything already staged) when a file cannot be
    staged without losing features."""
    import shutil
    import tempfile

    keys = ("input", "aoi", "overlay", "mask", "extent", "near", "zones", "points", "hsg", "inventory")
    staged_dir = None
    updated = dict(payload)

    def _cleanup():
        if staged_dir and os.path.isdir(staged_dir):
            shutil.rmtree(staged_dir, ignore_errors=True)

    try:
        for k in keys:
            val = updated.get(k)
            if isinstance(val, str) and val.lower().endswith(".geojson") and os.path.isfile(val):
                geometry_type, expected = _geojson_geometry_type(val)
                if staged_dir is None:
                    staged_dir = tempfile.mkdtemp(prefix="gk_gj_")
                stem = re.sub(r"[^A-Za-z0-9_]", "_", os.path.splitext(os.path.basename(val))[0])[:24] or "layer"
                dst_shp = os.path.join(staged_dir, f"{k}_{stem}.shp")
                arcpy.conversion.JSONToFeatures(val, dst_shp, geometry_type)
                staged = int(arcpy.management.GetCount(dst_shp)[0])
                if staged != expected:
                    raise GeoJSONStagingError(
                        f"GeoJSON '{os.path.basename(val)}' staged {staged} of {expected} features "
                        f"as {geometry_type}; refusing to continue with incomplete data."
                    )
                updated[k] = dst_shp
    except Exception:
        _cleanup()
        raise

    return updated, _cleanup


def _run_payload_captured(payload):
    import io
    import time
    import traceback

    action = payload.get("action")
    handler = HANDLERS.get(action)
    if not handler:
        return 2, "", f"Unknown geokit gp action: {action}\n"

    old_out, old_err = sys.stdout, sys.stderr
    buf_out, buf_err = io.StringIO(), io.StringIO()
    sys.stdout, sys.stderr = buf_out, buf_err
    code = 0
    started = time.time()
    prev_comp = getattr(arcpy.env, "compression", None)
    cleanup_gj = lambda: None
    try:
        _BATCH_USED_TARGETS.clear()
        arcpy.env.overwriteOutput = _is_overwrite(payload)
        try:
            arcpy.env.compression = "LZW"
        except Exception:
            pass
        out_p = payload.get("out")
        if out_p and action not in ("layout_export", "raster_reclass", "raster_weighted_sum", "raster_interpolate", "raster_index"):
            in_list = _collect_payload_inputs(payload)
            chk_err = _check_safe_output(out_p, in_list, arcpy.env.overwriteOutput)
            if chk_err and not os.path.isdir(out_p):
                return 1, "", chk_err + "\n"
        eff_payload, cleanup_gj = _stage_geojson_payload(payload)
        code = int(handler(eff_payload) or 0)
        if code == 0:
            _write_provenance(action, payload, "arcgis", time.time() - started)
    except SystemExit as se:
        code = int(se.code) if isinstance(se.code, int) else 1
    except GeoJSONStagingError as exc:
        code = 1
        buf_err.write(f"ERROR: {exc}\n")
    except Exception:
        code = 1
        traceback.print_exc(file=buf_err)
    finally:
        cleanup_gj()
        sys.stdout, sys.stderr = old_out, old_err
        try:
            arcpy.env.workspace = None
            arcpy.env.overwriteOutput = False
            if prev_comp is not None:
                arcpy.env.compression = prev_comp
        except Exception:
            pass
    return code, buf_out.getvalue(), buf_err.getvalue()


def _exclusive_addr(srv):
    """Audit S8: no other process may bind this listener's port.

    SO_REUSEADDR on Windows let a second process bind the same port and receive
    the clients' requests; SO_EXCLUSIVEADDRUSE refuses that. Call before bind().
    """
    import socket
    if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
        srv.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)


def _ensure_local_token():
    """Return the local auth token, creating ~/.geokit/token if it is missing (audit S3).

    GEOKIT_AUTH_TOKEN wins. Otherwise the server creates the token itself from the OS
    CSPRNG (O_EXCL, so a token written by the CLI or another server is never replaced)
    and restricts it to the current user. Returns "" if no token can be obtained.
    """
    import binascii
    import errno
    import time

    env_tok = os.environ.get("GEOKIT_AUTH_TOKEN", "").strip()
    if env_tok:
        return env_tok
    home = os.environ.get("USERPROFILE") or os.path.expanduser("~")
    tok_dir = os.path.join(home, ".geokit")
    tok_path = os.path.join(tok_dir, "token")
    try:
        # A 0-byte file left by a writer that died between create and write would
        # lock everyone out; once it is clearly stale, remove it and start over.
        if os.path.getsize(tok_path) == 0 and time.time() - os.path.getmtime(tok_path) > 10:
            os.remove(tok_path)
    except OSError:
        pass
    if not os.path.isfile(tok_path):
        try:
            if not os.path.isdir(tok_dir):
                os.makedirs(tok_dir)
            fd = os.open(tok_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        except OSError as exc:
            if exc.errno != errno.EEXIST:
                return ""
        else:
            try:
                os.write(fd, (binascii.hexlify(os.urandom(32)).decode("ascii") + "\n").encode("ascii"))
            finally:
                os.close(fd)
            _restrict_to_current_user(tok_path)
    try:
        with open(tok_path, "r") as fh:
            return fh.read().strip()
    except (IOError, OSError):
        return ""


def _restrict_to_current_user(path):
    """Windows: grant the current user, then drop inherited ACEs (POSIX uses mode 0600).

    The grant runs first and inheritance is only removed if it succeeded, so a failed
    grant can never leave the owner without access; if the file still ends up
    unreadable, its default ACL is restored.
    """
    if os.name != "nt":
        return
    import subprocess

    user = os.environ.get("USERNAME", "")
    if not user:
        return
    domain = os.environ.get("USERDOMAIN", "")
    principal = (domain + "\\" + user) if domain else user
    icacls = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "icacls.exe")

    def _icacls(*args):
        with open(os.devnull, "w") as devnull:
            return subprocess.call(
                [icacls, path] + list(args),
                stdout=devnull,
                stderr=devnull,
                creationflags=0x08000000,  # CREATE_NO_WINDOW: no console flash inside ArcMap/Pro
            )

    try:
        if _icacls("/grant:r", principal + ":F") == 0:
            _icacls("/inheritance:r")
        with open(path, "r") as fh:
            fh.read()
    except Exception:
        try:
            _icacls("/reset")
        except Exception:
            pass


def _verify_local_token(req_token) -> bool:
    import hmac

    expected = _ensure_local_token()
    if not expected:
        return False
    if not isinstance(req_token, str):
        return False
    # Compare bytes: compare_digest raises TypeError on non-ASCII str.
    return hmac.compare_digest(req_token.encode("utf-8"), expected.encode("utf-8"))


def _serve_daemon(port: int, idle_minutes: int = 30):
    import socket
    import time

    _ensure_local_token()  # S3: token exists before the first client connects
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    _exclusive_addr(srv)
    srv.bind(("127.0.0.1", int(port)))
    srv.listen(8)
    srv.settimeout(1.0)

    started = time.time()
    last_req = started
    served = 0
    idle_sec = float(idle_minutes) * 60.0 if idle_minutes and idle_minutes > 0 else 0.0

    try:
        while True:
            if idle_sec > 0.0 and (time.time() - last_req) >= idle_sec:
                break
            try:
                conn, _ = srv.accept()
            except socket.timeout:
                continue
            last_req = time.time()
            try:
                conn.settimeout(30.0)
                max_bytes = 10 * 1024 * 1024
                chunks = []
                total_len = 0
                too_large = False
                while True:
                    data = conn.recv(65536)
                    if not data:
                        break
                    total_len += len(data)
                    if total_len > max_bytes:
                        too_large = True
                        break
                    chunks.append(data)
                    if b"\n" in data:
                        break
                if too_large:
                    err_resp = {"ok": False, "code": 1, "stdout": "", "stderr": "Request payload exceeds 10 MB limit\n"}
                    conn.sendall((json.dumps(err_resp) + "\n").encode("utf-8"))
                    continue
                raw = b"".join(chunks).decode("utf-8", errors="replace").strip()
                if not raw:
                    continue
                payload = json.loads(raw)
                if not _verify_local_token(payload.get("token")):
                    err_resp = {"ok": False, "code": 401, "stdout": "", "stderr": "Unauthorized: invalid or missing GeoKit local auth token\n"}
                    conn.sendall((json.dumps(err_resp) + "\n").encode("utf-8"))
                    continue
                action = payload.get("action")
                if action == "__ping__":
                    resp = {
                        "ok": True,
                        "code": 0,
                        "engine": "arcgis",
                        "pid": os.getpid(),
                        "port": int(port),
                        "requests": served,
                        "uptime_sec": round(time.time() - started, 1),
                    }
                    conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    continue
                if action == "__shutdown__":
                    conn.sendall((json.dumps({"ok": True, "code": 0, "stopped": True}) + "\n").encode("utf-8"))
                    break
                if action == "__batch__":
                    steps = payload.get("steps") or []
                    all_out = []
                    all_err = []
                    final_code = 0
                    for step in steps:
                        c, o, e = _run_payload_captured(step)
                        served += 1
                        if o:
                            all_out.append(o)
                        if e:
                            all_err.append(e)
                        if c != 0:
                            final_code = c
                            break
                    resp = {
                        "ok": final_code == 0,
                        "code": final_code,
                        "stdout": "".join(all_out),
                        "stderr": "".join(all_err),
                    }
                    conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    continue

                code, out_s, err_s = _run_payload_captured(payload)
                served += 1
                resp = {
                    "ok": code == 0,
                    "code": code,
                    "stdout": out_s,
                    "stderr": err_s,
                }
                conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
            except Exception as exc:
                try:
                    err_resp = {"ok": False, "code": 1, "stdout": "", "stderr": f"{exc}\n"}
                    conn.sendall((json.dumps(err_resp) + "\n").encode("utf-8"))
                except Exception:
                    pass
            finally:
                try:
                    conn.close()
                except Exception:
                    pass
    finally:
        try:
            srv.close()
        except Exception:
            pass


def main():
    if len(sys.argv) >= 3 and sys.argv[1] == "--serve":
        port = int(sys.argv[2])
        idle_min = 30
        if len(sys.argv) >= 5 and sys.argv[3] == "--idle-minutes":
            idle_min = int(sys.argv[4])
        _serve_daemon(port, idle_minutes=idle_min)
        sys.exit(0)
    if len(sys.argv) < 2:
        sys.stderr.write("Usage: arcpy_runner.py <payload.json> | --serve <port>\n")
        sys.exit(2)
    with open(sys.argv[1], "r", encoding="utf-8") as fh:
        payload = json.load(fh)
    action = payload.get("action")
    handler = HANDLERS.get(action)
    if not handler:
        sys.stderr.write(f"Unknown geokit gp action: {action}\n")
        sys.exit(2)
    import time

    _BATCH_USED_TARGETS.clear()
    arcpy.env.overwriteOutput = _is_overwrite(payload)
    try:
        arcpy.env.compression = "LZW"
    except Exception:
        pass
    out_p = payload.get("out")
    if out_p and action not in ("layout_export", "raster_reclass", "raster_weighted_sum", "raster_interpolate", "raster_index"):
        in_list = _collect_payload_inputs(payload)
        chk_err = _check_safe_output(out_p, in_list, arcpy.env.overwriteOutput)
        if chk_err and not os.path.isdir(out_p):
            sys.stderr.write(chk_err + "\n")
            sys.exit(1)
    t0 = time.time()
    try:
        eff_payload, cleanup_gj = _stage_geojson_payload(payload)
    except GeoJSONStagingError as exc:
        sys.stderr.write(f"ERROR: {exc}\n")
        sys.exit(1)
    try:
        code = handler(eff_payload)
    finally:
        cleanup_gj()
    if int(code or 0) == 0:
        _write_provenance(action, payload, "arcgis", time.time() - t0)
    sys.exit(code)


if __name__ == "__main__":
    main()
