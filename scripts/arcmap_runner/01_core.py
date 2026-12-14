# -*- coding: utf-8 -*-
"""
geokit embedded ArcMap 10.x (Python 2.7) batch runner.
Supports ArcGIS Desktop 10.3 - 10.8 geoprocessing and .mxd mapping operations.
"""

from __future__ import print_function
import json
import math
import os
import re
import sys

try:
    import arcpy
except ImportError as exc:
    sys.stderr.write("[geokit] Failed to import ArcMap arcpy: %s\n" % exc)
    sys.exit(2)

arcpy.env.overwriteOutput = False

VECTOR_EXTS = set([".shp"])
RASTER_EXTS = set([".tif", ".tiff", ".img", ".jp2", ".ecw", ".asc", ".hgt"])
ALLOWED_INTERP_METHODS = set(["idw", "spline", "kriging"])
ALLOWED_INDEX_TYPES = set([
    "ndvi", "ndwi", "ndbi", "savi", "nbr", "mndwi", "ndre", "ndti", "ndci",
    "evi", "bsi", "vari", "exg", "nsmi", "lst",
])
# Band roles for plain (A - B) / (A + B) normalized-difference indices
INDEX_ROLE_PAIRS = {
    "ndvi": ("nir", "red"), "savi": ("nir", "red"), "ndwi": ("green", "nir"),
    "ndbi": ("swir1", "nir"), "nbr": ("nir", "swir2"), "mndwi": ("green", "swir1"),
    "ndre": ("nir", "rededge"), "ndti": ("red", "green"), "ndci": ("rededge", "red"),
}
# Indices that do not live in [-1, 1] and need data-driven class ranges
UNBOUNDED_INDEX_TYPES = set(["evi", "vari", "exg", "lst"])


def _norm_path(p):
    if not p:
        return u""
    if isinstance(p, unicode):
        up = p
    elif isinstance(p, bytes):
        try:
            up = p.decode("utf-8")
        except Exception:
            fs_enc = sys.getfilesystemencoding() or "mbcs"
            try:
                cand = p.decode(fs_enc)
                # On Windows 10/11 with UTF-8 Beta (ACP=65001), Py2.7 mbcs decodes
                # invalid bytes silently into U+FFFD instead of raising; reject lossy
                # output so distinct byte paths never collapse onto the same normalized key.
                if u"\ufffd" in cand:
                    raise ValueError("lossy filesystem decode")
                up = cand
            except Exception:
                up = p.decode("latin-1", "replace")
    else:
        up = unicode(p)
    try:
        return os.path.normcase(os.path.abspath(up))
    except Exception:
        return up.lower()


def _is_overwrite(payload):
    return bool(payload.get("overwrite")) or os.environ.get("GEOKIT_OVERWRITE") in ("1", "true", "TRUE")


def _check_safe_output(out_path, input_paths, overwrite):
    """Validates that output never collides with any input and respects Safe Mode (no overwrite by default)."""
    if not out_path:
        return None
    norm_out = _norm_path(out_path)
    for inp in input_paths:
        if inp and _norm_path(inp) == norm_out:
            return "Refusing to overwrite input/reference dataset: %s" % out_path
    if not overwrite and (os.path.exists(out_path) or arcpy.Exists(out_path)):
        return "Output already exists: %s. Pass --overwrite to replace it." % out_path
    return None


def _compile_safe_math(expr):
    import ast
    tree = ast.parse(expr, mode="eval")
    allowed_nodes = (
        ast.Expression, ast.Num, ast.Str, ast.Name, ast.Load,
        ast.UnaryOp, ast.UAdd, ast.USub, ast.Not,
        ast.BinOp, ast.Add, ast.Sub, ast.Mult, ast.Div, ast.FloorDiv, ast.Mod, ast.Pow,
        ast.BoolOp, ast.And, ast.Or,
        ast.Compare, ast.Eq, ast.NotEq, ast.Lt, ast.LtE, ast.Gt, ast.GtE,
        ast.IfExp, ast.Call,
    )
    if hasattr(ast, "Constant"):
        allowed_nodes = allowed_nodes + (ast.Constant,)
    for node in ast.walk(tree):
        if not isinstance(node, allowed_nodes):
            raise ValueError("Disallowed expression syntax: %s" % type(node).__name__)
        if isinstance(node, ast.Name) and node.id.startswith("_"):
            raise ValueError("Disallowed identifier in expression: %s" % node.id)
        if isinstance(node, ast.Call):
            if not isinstance(node.func, ast.Name) or node.keywords or getattr(node, "starargs", None) or getattr(node, "kwargs", None):
                raise ValueError("Only direct calls to safe math functions are allowed.")
    return tree


def _eval_safe_math_node(node, env, funcs):
    import ast
    import operator
    if isinstance(node, ast.Expression):
        return _eval_safe_math_node(node.body, env, funcs)
    if hasattr(ast, "Constant") and isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.Num):
        return node.n
    if isinstance(node, ast.Str):
        return node.s
    if isinstance(node, ast.Name):
        if node.id in env:
            return env[node.id]
        raise ValueError("Unknown field or variable '%s' in expression." % node.id)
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
            raise ValueError("Disallowed function '%s' in expression." % node.func.id)
        args = [_eval_safe_math_node(a, env, funcs) for a in node.args]
        return fn(*args)
    raise ValueError("Unsupported expression node: %s" % type(node).__name__)


def sanitize_gdb_name(name):
    stem = os.path.splitext(os.path.basename(name))[0]
    clean = re.sub(r"[^a-zA-Z0-9_]+", "_", stem).strip("_").lower()
    if not clean:
        clean = "layer"
    if clean[0].isdigit():
        clean = "l_" + clean
    return clean


def is_gdb(path):
    return path.lower().endswith(".gdb") and os.path.isdir(path)


def collect_datasets(input_path, include_rasters=True):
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


def ensure_output_container(out_path, is_batch):
    if out_path.lower().endswith(".gdb"):
        if not os.path.exists(out_path):
            parent = os.path.dirname(out_path) or "."
            if not os.path.exists(parent):
                os.makedirs(parent)
            arcpy.CreateFileGDB_management(parent, os.path.basename(out_path))
        return "gdb"

    if is_batch or os.path.isdir(out_path) or not os.path.splitext(out_path)[1]:
        if not os.path.exists(out_path):
            os.makedirs(out_path)
        return "dir"

    parent = os.path.dirname(out_path)
    if parent and not os.path.exists(parent):
        os.makedirs(parent)
    return "file"


_BATCH_USED_TARGETS = set()


def _unique_output_path(dst, used_targets, is_gdb=False):
    key = _norm_path(dst)
    if key not in used_targets:
        used_targets.add(key)
        return dst
    parent = os.path.dirname(dst)
    base = os.path.basename(dst)
    stem, ext = (base, "") if is_gdb else os.path.splitext(base)
    n = 2
    while True:
        cand_name = "%s_%d%s" % (stem, n, ext)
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


def resolve_out_target(src_path, kind, out_path, container_type):
    if container_type == "file":
        dst = out_path
    elif container_type == "gdb":
        dst = os.path.join(out_path, sanitize_gdb_name(src_path))
        dst = _unique_output_path(dst, _BATCH_USED_TARGETS, is_gdb=True)
    else:
        stem = os.path.splitext(os.path.basename(src_path))[0]
        ext = os.path.splitext(src_path)[1]
        if not ext:
            ext = ".tif" if kind == "raster" else ".shp"
        dst = os.path.join(out_path, stem + ext)
        dst = _unique_output_path(dst, _BATCH_USED_TARGETS, is_gdb=False)
    if src_path and _norm_path(dst) == _norm_path(src_path):
        raise RuntimeError(
            "Refusing to overwrite input dataset '%s' (output target equals input; choose a different output directory or file)."
            % src_path
        )
    if container_type != "file":
        err = _check_safe_output(dst, [src_path], bool(getattr(arcpy.env, "overwriteOutput", False)))
        if err:
            raise RuntimeError(err)
    return dst


def collect_mxd_files(input_path):
    if os.path.isfile(input_path):
        return [input_path] if input_path.lower().endswith(".mxd") else []
    mxd_files = []
    for root, dirs, files in os.walk(input_path):
        dirs[:] = [d for d in dirs if not d.lower().endswith(".gdb")]
        for fname in sorted(files):
            if fname.lower().endswith(".mxd"):
                mxd_files.append(os.path.join(root, fname))
    return mxd_files


