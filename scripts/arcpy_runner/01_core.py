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


