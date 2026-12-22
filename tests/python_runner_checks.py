#!/usr/bin/env python3
"""
GeoKit Automated Python Validation & Golden Algorithmic Checks (CI + Local).
Verifies:
  1. Syntax compilation (py_compile) of Python 3 runners & add-in builder.
  2. Core HANDLERS parity between arcpy_runner.py and arcmap_runner.py.
  3. Golden Reference tests for AST Safe Math Evaluator (weighted overlay + RCE blocking).
  4. Golden Reference tests for classify interval boundary semantics & NULL handling.
  5. ArcMap Add-In packaging integrity (Config.xml + Install/arcobjects.py + Install/geokit_addin.py).
"""

import ast
import contextlib
import json
import math
import os
import py_compile
import re
import sys
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _assemble_pro_runner():
    """scripts/arcpy_runner/*.py in name order, joined as the Rust build embeds them
    (src/engine/mod.rs ARCPY_RUNNER_SCRIPT); the checks read and import this file."""
    import tempfile

    parts_dir = os.path.join(ROOT, "scripts", "arcpy_runner")
    names = sorted(n for n in os.listdir(parts_dir) if n.endswith(".py"))
    path = os.path.join(tempfile.mkdtemp(prefix="geokit_runner_"), "arcpy_runner.py")
    with open(path, "wb") as out:
        for name in names:
            with open(os.path.join(parts_dir, name), "rb") as fh:
                out.write(fh.read())
    return path


PRO_RUNNER = _assemble_pro_runner()


def check_syntax():
    py3_files = [
        PRO_RUNNER,
        "scripts/arcgis_pro_live_bridge.py",
        "scripts/arcgis_pro_layout_perkabig.py",
        "scripts/arcgis_pro_layout_perkabig_geometry.py",
        "scripts/arcgis_pro_layout_figure.py",
        "addin/arcmap/build_addin.py",
    ]
    for rel in py3_files:
        full = os.path.join(ROOT, rel)
        py_compile.compile(full, doraise=True)
    print("[OK] Python 3 py_compile passed (%d files)" % len(py3_files))


def check_handlers_parity():
    def extract_handlers(rel):
        src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
        m = re.search(r"HANDLERS\s*=\s*\{(.*?)\}", src, re.S)
        assert m, f"HANDLERS dict not found in {rel}"
        return set(re.findall(r'"([a-z0-9_]+)"\s*:', m.group(1)))

    pro_h = extract_handlers(PRO_RUNNER)
    am_h = extract_handlers("scripts/arcmap_runner.py")
    # Every ArcMap handler must exist in ArcGIS Pro runner
    missing_in_pro = am_h - pro_h
    assert not missing_in_pro, f"Handlers in arcmap_runner missing from arcpy_runner: {missing_in_pro}"
    # Core GIS/raster/hydro/QA handlers must exist in BOTH
    core_required = {
        "info", "project", "clip", "merge", "pack", "unpack", "repair",
        "buffer", "dissolve", "calc_geom", "intersect", "erase", "spatial_join",
        "gp_tools", "gp_tool_usage", "gp_run", "xy2shp", "convert",
        "values", "classify", "calc_field", "union", "qa_check",
        "select", "export_table", "flatten_2d", "define_crs", "split",
        "clean_fields", "explode", "centroid",
        "join", "multi_buffer", "thiessen", "near", "eliminate", "delete_duplicates", "change", "exposure",
        "topo_check", "topo_fix",
        "raster_mosaic", "raster_terrain", "raster_zonal_stats", "raster_reclass",
        "raster_weighted_sum", "raster_interpolate", "raster_index", "raster_contour",
        "raster_align", "raster_extract_points", "raster_morphometry", "raster_georef",
        "raster_composite",
        "hydro_delineate", "hydro_basin", "hydro_flood_inundation",
    }
    assert core_required.issubset(pro_h), f"Missing core handlers in Pro: {core_required - pro_h}"
    assert core_required.issubset(am_h), f"Missing core handlers in ArcMap: {core_required - am_h}"
    print(f"[OK] HANDLERS parity verified (Pro={len(pro_h)}, ArcMap={len(am_h)}, Core={len(core_required)})")


def check_golden_safe_math_and_classify():
    src = open(os.path.join(ROOT, PRO_RUNNER), "r", encoding="utf-8").read()

    # 1. AST Safe Math Golden Reference
    s1 = src.index("def _compile_safe_math(")
    e1 = src.index("def sanitize_gdb_name(")
    ns = {}
    exec(src[s1:e1], ns)

    funcs = {
        "abs": abs, "min": min, "max": max, "round": round,
        "int": int, "float": float, "str": str, "len": len,
        "sqrt": math.sqrt, "log": math.log, "pow": math.pow,
    }
    # Golden weighted overlay: 0.30*4 + 0.50*3 + 0.20*3.5 = 1.2 + 1.5 + 0.7 = 3.4
    tree = ns["_compile_safe_math"]("0.30 * S_LERENG + 0.50 * S_HUJAN + 0.20 * S_TANAH")
    res = ns["_eval_safe_math_node"](tree, {"S_LERENG": 4, "S_HUJAN": 3, "S_TANAH": 3.5}, funcs)
    assert abs(res - 3.4) < 1e-9, f"Expected 3.4, got {res}"

    # Golden conditional expression
    t2 = ns["_compile_safe_math"]("1 if X < 0 else round(sqrt(X), 2)")
    assert ns["_eval_safe_math_node"](t2, {"X": -5}, funcs) == 1
    assert ns["_eval_safe_math_node"](t2, {"X": 9}, funcs) == 3.0

    # Security: RCE payloads MUST raise ValueError
    for bad in [
        "().__class__.__base__.__subclasses__()",
        "__import__('os').system('echo pwn')",
        "open('/etc/passwd')",
        "_hidden + 1",
    ]:
        try:
            ns["_eval_safe_math_node"](ns["_compile_safe_math"](bad), {}, funcs)
            raise AssertionError(f"Unsafe expression was NOT blocked: {bad}")
        except ValueError:
            pass

    # 2. Classify Boundary Golden Reference
    s2 = src.index("def _cast_value(")
    e2 = src.index("def cmd_values(")
    ns2 = {}
    exec(src[s2:e2], ns2)

    rules, ftype = ns2["_parse_classify_rules"]("<=8:1;8-15:2;15-25:3;>25:4", None)
    assert ftype == "LONG"
    assert ns2["_match_classify_rule"](-2.0, rules) == (1, True)
    assert ns2["_match_classify_rule"](8.0, rules) == (1, True)     # exact boundary: first rule wins
    assert ns2["_match_classify_rule"](8.01, rules) == (2, True)
    assert ns2["_match_classify_rule"](15.0, rules) == (2, True)
    assert ns2["_match_classify_rule"](25.0, rules) == (3, True)
    assert ns2["_match_classify_rule"](25.1, rules) == (4, True)
    assert ns2["_match_classify_rule"](None, rules) == (None, False)
    assert ns2["_match_classify_rule"]("not-a-number", rules) == (None, False)

    cat_rules, cat_type = ns2["_parse_classify_rules"]("Hutan=1;Sawah=3;Permukiman=5", None)
    assert cat_type == "LONG"
    assert ns2["_match_classify_rule"]("  hutan ", cat_rules) == (1, True)
    assert ns2["_match_classify_rule"]("Sawah", cat_rules) == (3, True)
    assert ns2["_match_classify_rule"]("Unknown", cat_rules) == (None, False)
    print("[OK] Golden AST Safe Math & Classify boundary tests passed")


def check_addin_zip():
    addin = os.path.join(ROOT, "addin/arcmap/geokit-arcmap.esriaddin")
    assert os.path.isfile(addin), f"Missing add-in archive: {addin}"
    with zipfile.ZipFile(addin, "r") as zf:
        names = set(zf.namelist())
    required = {
        "Config.xml",
        "Install/geokit_addin.py",
        "Install/arcobjects.py",
        "Install/com_core.py",
        "Install/symbology.py",
        "Install/layout_perkabig.py",
    }
    missing = required - names
    assert not missing, f"Add-in ZIP missing required files: {missing} (found: {names})"
    print(f"[OK] ArcMap Add-In ZIP verified ({len(names)} files)")


def check_jenks_klhk_and_perkabig_papers():
    core_src = open(os.path.join(ROOT, "addin/arcmap/Install/com_core.py"), "r", encoding="utf-8").read()
    sym_src = open(os.path.join(ROOT, "addin/arcmap/Install/symbology.py"), "r", encoding="utf-8").read()
    lay_src = open(os.path.join(ROOT, "addin/arcmap/Install/layout_perkabig.py"), "r", encoding="utf-8").read()

    ns = {"unicode": str, "basestring": str}
    s_tf = core_src.index("def _to_float(")
    e_tf = core_src.index("# Verified ArcObjects")
    exec(core_src[s_tf:e_tf], ns)

    # 0. Verify locale-safe anti-comma float parser
    assert abs(ns["_to_float"]("1,5") - 1.5) < 1e-9
    assert abs(ns["_to_float"]("1.250,75") - 1250.75) < 1e-9
    assert abs(ns["_to_float"](None, 3.0) - 3.0) < 1e-9

    s_pal = sym_src.index("PALETTES = {")
    e_pal = sym_src.index("LINE_STYLES = {")
    exec(sym_src[s_pal:e_pal], ns)

    s_spec = lay_src.index("PAPER_SPECS = {")
    e_spec = lay_src.index("def build_perkabig_layout(")
    exec(lay_src[s_spec:e_spec], ns)

    # 1. Verify A4/A3/A1/A0 paper specs
    for p in ("a4", "a3", "a1", "a0"):
        assert p in ns["PAPER_SPECS"], f"Missing PerKaBIG paper size: {p}"
    assert ns["PAPER_SPECS"]["a1"][:2] == (84.1, 59.4)
    assert ns["PAPER_SPECS"]["a0"][:2] == (118.9, 84.1)

    # 2. Verify physical ScaleBar division selection fits slot cleanly
    use_m, div_val, bar_cm = ns["_select_scalebar_division"](50000, 5.8)
    assert not use_m and div_val == 1.0 and abs(bar_cm - 4.0) < 0.05, (use_m, div_val, bar_cm)

    # 3. Verify KLHK 23-class official palette & semantic matching
    assert len(ns["PALETTES"]["klhk"]) == 23
    assert ns["match_klhk_color"]("Hutan Lahan Kering Primer") == (0, 68, 27)
    assert ns["match_klhk_color"]("Sawah") == (204, 255, 102)
    assert ns["match_klhk_color"]("Permukiman") == (227, 26, 28)
    assert ns["match_klhk_color"]("Badan Air") == (33, 113, 181)

    # 4. Verify Fisher-Jenks Natural Breaks finds natural clusters [1..3], [10..12], [50..53]
    vals = [1, 2, 2.5, 3, 10, 11, 12, 50, 51, 53]
    brks = ns["compute_jenks_breaks"](vals, 3)
    assert len(brks) == 3 and brks == [3.0, 12.0, 53.0], f"Unexpected Jenks breaks: {brks}"
    print("[OK] Modularized Add-In (_to_float, A4/A3/A1/A0, ScaleBar, KLHK 23-class, Jenks) passed")


def check_live_atlas_helpers():
    addin_src = open(os.path.join(ROOT, "addin/arcmap/Install/geokit_addin.py"), "r", encoding="utf-8").read()
    pro_src = open(os.path.join(ROOT, "scripts/arcgis_pro_live_bridge.py"), "r", encoding="utf-8").read()

    assert 'action == "atlas_export"' in addin_src, "ArcMap add-in missing atlas_export handler"
    assert 'action == "atlas_export"' in pro_src, "ArcGIS Pro bridge missing atlas_export handler"

    s_a = addin_src.index("def _atlas_to_text(")
    e_a = addin_src.index("def _drain_queue_callback(")
    ns = {"re": re}
    exec(addin_src[s_a:e_a], ns)

    assert ns["_atlas_sanitize_filename"]("Kec. Boja / Utara") == "Kec._Boja_Utara"
    assert ns["_atlas_sanitize_filename"]("  ..//  ") == "page"
    assert ns["_atlas_sanitize_filename"]("Zona 01", "peta_longsor") == "peta_longsor_Zona_01"
    assert ns["_atlas_sql_where"]('"NAMA"', "O'Brien", False) == "\"NAMA\" = 'O''Brien'"
    assert ns["_atlas_sql_where"]('"KODE"', 42, True) == '"KODE" = 42'
    assert ns["_atlas_format_region"]("Boja", "KECAMATAN") == "KECAMATAN Boja"
    assert ns["_atlas_format_region"]("Kecamatan Boja", "KECAMATAN") == "Kecamatan Boja"
    assert ns["_atlas_snap_scale"](42000, "auto") == 50000
    assert ns["_atlas_snap_scale"](42000, "25000") == 25000.0
    assert ns["_atlas_snap_scale"](42000, None) is None

    s_p = pro_src.index("def _pro_atlas_sanitize_filename(")
    e_p = pro_src.index("def _handle_request(")
    nsp = {"re": re}
    exec(pro_src[s_p:e_p], nsp)
    assert nsp["_pro_atlas_sanitize_filename"]("Desa A/B", "atlas_") == "atlas_Desa_A_B"

    # Golden checks for flood_inundation & exposure helpers in arcpy_runner.py
    pro_r = open(os.path.join(ROOT, PRO_RUNNER), "r", encoding="utf-8").read()
    s_d = pro_r.index("def _parse_damage_ratios(")
    e_d = pro_r.index("def cmd_hydro_flood_inundation(")
    nsd = {}
    exec(pro_r[s_d:e_d], nsd)
    ratios = nsd["_parse_damage_ratios"]("Rendah=0.1, Sedang=0.45, Tinggi=1.5")
    assert abs(ratios["rendah"] - 0.1) < 1e-9
    assert abs(ratios["sedang"] - 0.45) < 1e-9
    assert abs(ratios["tinggi"] - 1.0) < 1e-9  # clamped to 1.0
    assert nsd["_format_level_tag"](0.5) == "0_5m"
    assert nsd["_format_level_tag"](2.0) == "2m"
    print("[OK] Live Atlas + Flood Inundation/Exposure helpers parity passed")


def check_arcobjects_facade_exports():
    """Regression test for P0-1: every `_ao.<name>` used in geokit_addin.py must be exported by arcobjects.py."""
    import ctypes
    import types

    install_dir = os.path.join(ROOT, "addin", "arcmap", "Install")
    addin_src = open(os.path.join(install_dir, "geokit_addin.py"), "r", encoding="utf-8").read()
    used_attrs = set(re.findall(r"\b_ao\.([A-Za-z_][A-Za-z0-9_]*)", addin_src))

    # Stub ctypes.windll on Linux/macOS CI so arcobjects/com_core can be imported cleanly
    added_windll = False
    if not hasattr(ctypes, "windll"):
        class _DummyFn:
            argtypes = []
            restype = None
            def __call__(self, *a, **kw):
                return 0
        class _DummyLib:
            def __getattr__(self, _name):
                return _DummyFn()
        ctypes.windll = types.SimpleNamespace(ole32=_DummyLib(), oleaut32=_DummyLib())
        added_windll = True

    sys.path.insert(0, install_dir)
    try:
        import importlib
        import arcobjects as ao_mod
        importlib.reload(ao_mod)
        missing = sorted(a for a in used_attrs if not hasattr(ao_mod, a))
        assert not missing, f"arcobjects.py facade missing attributes used by geokit_addin.py: {missing}"
        assert hasattr(ao_mod, "_release") and callable(ao_mod._release), "arcobjects.py must export _release"
        assert hasattr(ao_mod, "release") and callable(ao_mod.release), "arcobjects.py must export release alias"
    finally:
        if install_dir in sys.path:
            sys.path.remove(install_dir)
        if added_windll:
            delattr(ctypes, "windll")

    # Verify _safe_release never raises even when _ao._release throws
    s_sr = addin_src.index("def _safe_release(")
    e_sr = addin_src.index("HOST =", s_sr)
    class _BrokenAo:
        def _release(self, _p):
            raise RuntimeError("boom")
    ns = {"_ao": _BrokenAo()}
    exec(addin_src[s_sr:e_sr], ns)
    ns["_safe_release"](object(), None, object())  # must not raise
    print(f"[OK] ArcObjects facade exports & non-raising _safe_release verified ({len(used_attrs)} symbols)")


def check_pyflakes_and_runner_stubs():
    """Regression test for P0-2 & P3 math: pyflakes undefined-name/format checks + stubbed arcpy execution."""
    import ast
    import importlib.util
    import tempfile
    import types

    py_targets = [
        (PRO_RUNNER, False),
        ("scripts/arcmap_runner.py", True),
        ("scripts/arcgis_pro_live_bridge.py", False),
        ("scripts/arcgis_pro_layout_perkabig.py", False),
        ("scripts/arcgis_pro_layout_perkabig_geometry.py", False),
        ("scripts/arcgis_pro_layout_figure.py", False),
        ("addin/arcmap/Install/geokit_addin.py", True),
        ("addin/arcmap/Install/com_core.py", True),
        ("addin/arcmap/Install/symbology.py", True),
        ("addin/arcmap/Install/layout_perkabig.py", True),
    ]
    py2_builtins = {"unicode", "basestring", "long", "xrange"}

    try:
        from pyflakes.api import check as pyflakes_check

        class _Collector:
            def __init__(self, is_py2):
                self.is_py2 = is_py2
                self.errors = []

            def unexpectedError(self, filename, msg):
                self.errors.append(f"{filename}: {msg}")

            def syntaxError(self, filename, msg, lineno, offset, text):
                self.errors.append(f"{filename}:{lineno}: syntax error: {msg}")

            def flake(self, msg):
                txt = str(msg)
                # Allow Py2 builtins in Py2.7 ArcMap files when checked under Py3
                if self.is_py2 and any(f"undefined name '{b}'" in txt for b in py2_builtins):
                    return
                if "imported but unused" in txt:
                    return
                self.errors.append(txt)

        all_errs = []
        for rel, is_py2 in py_targets:
            full = os.path.join(ROOT, rel)
            src = open(full, "r", encoding="utf-8").read()
            rep = _Collector(is_py2)
            pyflakes_check(src, rel, rep)
            all_errs.extend(rep.errors)
        assert not all_errs, "pyflakes errors found:\n" + "\n".join(all_errs)
        print(f"[OK] pyflakes clean across {len(py_targets)} Python files (0 undefined names / format bugs)")
    except ImportError:
        # Fallback: verify critical names & module-level `import math` via AST
        for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
            src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
            tree = ast.parse(src, filename=rel)
            top_imports = {
                alias.name
                for node in tree.body
                if isinstance(node, ast.Import)
                for alias in node.names
            }
            assert "math" in top_imports, f"{rel} missing top-level `import math`"
            for forbidden in ("build_output_path", "ensure_spatial_analyst", "check_safe_output"):
                # Whole-name match: `_check_safe_output(` is the real helper and must not trip this.
                assert not re.search(rf"(?<![\w.]){forbidden}\(", src), f"{rel} calls undefined helper {forbidden}()"
        print("[OK] AST runner static checks passed (pyflakes not installed)")

    # Execute cmd_flatten_2d, cmd_hydro_flood_inundation, and cmd_exposure with a stubbed arcpy
    from contextlib import contextmanager

    import numpy as np  # the flood statistics and edge check need it (CI installs it)

    @contextmanager
    def _runner_with_stub(rel_path):
        class _Res:
            def __init__(self, v):
                self._v = v
            def getOutput(self, _i=0):
                return self._v
            def __getitem__(self, _i):
                return self._v

        class _FakeRaster:
            def __init__(self, v=1.0):
                self.v = v
            def __le__(self, other):
                return _FakeRaster(1.0)
            def __sub__(self, other):
                return _FakeRaster(0.5)
            def __rsub__(self, other):
                return _FakeRaster(0.5)
            def __eq__(self, other):
                return _FakeRaster(1.0)
            def __and__(self, other):
                return _FakeRaster(1.0)
            def save(self, path):
                open(path, "wb").write(b"TIF")

        class _FakeCursor:
            def __init__(self, rows):
                self._rows = rows
            def __enter__(self):
                return self
            def __iter__(self):
                return iter(self._rows)
            def __exit__(self, *a):
                return False
            def updateRow(self, _row):
                pass

        class _FakeGeom:
            def getArea(self, *_a):
                return 2.5
            def getLength(self, *_a):
                return 1.2

        stub_sa = types.ModuleType("arcpy.sa")
        stub_sa.Raster = lambda p: _FakeRaster(1.0)
        stub_sa.Con = lambda cond, a, *_rest: _FakeRaster(0.5)
        stub_sa.Float = lambda x: _FakeRaster(float(x))
        stub_sa.Int = lambda x: _FakeRaster(1)
        stub_sa.ExtractByMask = lambda r, _m: r
        stub_sa.IsNull = lambda r: _FakeRaster(0.0)
        stub_sa.RegionGroup = lambda r, *_a: _FakeRaster(1.0)
        stub_sa.ZonalStatistics = lambda *_a: _FakeRaster(1.0)

        def _make_stub_row(fields):
            row = []
            for f in fields:
                fu = str(f).upper()
                if fu == "SHAPE@":
                    row.append(_FakeGeom())
                elif fu == "KELAS":
                    row.append("Tinggi")
                elif fu == "ASSET":
                    row.append("Bangunan")
                elif fu == "EXP_UNIT":
                    row.append("ha")
                else:
                    row.append(100.0)
            return row

        stub_da = types.ModuleType("arcpy.da")
        stub_da.UpdateCursor = lambda _p, fields: _FakeCursor([_make_stub_row(fields)])
        stub_da.SearchCursor = lambda _p, fields: _FakeCursor([_make_stub_row(fields)])

        stub_mgmt = types.SimpleNamespace(
            CopyFeatures=lambda src, dst: open(dst, "wb").write(b"SHP"),
            CreateFileGDB=lambda parent, name: os.makedirs(os.path.join(parent, name), exist_ok=True),
            GetCount=lambda _p: _Res("1"),
        )

        stub_arcpy = types.ModuleType("arcpy")
        stub_arcpy.sa = stub_sa
        stub_arcpy.da = stub_da
        stub_arcpy.management = stub_mgmt
        stub_arcpy.conversion = types.SimpleNamespace(
            JSONToFeatures=lambda src, dst, *_gt: open(dst, "wb").write(b"SHP")
        )
        stub_arcpy.JSONToFeatures_conversion = stub_arcpy.conversion.JSONToFeatures
        stub_arcpy.env = types.SimpleNamespace(
            overwriteOutput=False, outputZFlag="Same As Input", outputMFlag="Same As Input", compression=""
        )
        stub_arcpy.Exists = lambda p: os.path.exists(p)
        stub_arcpy.CopyFeatures_management = stub_mgmt.CopyFeatures
        stub_arcpy.CheckExtension = lambda _e: "Available"
        stub_arcpy.CheckOutExtension = lambda _e: "CheckedOut"
        stub_arcpy.Describe = lambda _p: types.SimpleNamespace(
            spatialReference=types.SimpleNamespace(type="Projected", name="UTM", factoryCode=32749),
            shapeType="Polygon", OIDFieldName="FID",
        )
        stub_arcpy.GetRasterProperties_management = lambda _p, prop: _Res("10.0" if "CELL" in prop else "0.5")
        stub_arcpy.RasterToPolygon_conversion = lambda _r, out, *_a: None
        stub_arcpy.FeatureToRaster_conversion = lambda _f, _fld, out, *_a: open(out, "wb").write(b"TIF")
        # numpy as in ArcGIS Pro / ArcMap (installed in CI); the same 1 x 2 grid for every raster
        stub_arcpy.RasterToNumPyArray = lambda _p, nodata_to_value=None: np.array([[0.5, 0.25]])
        stub_arcpy.GetCount_management = lambda _p: _Res("1")
        stub_arcpy.Dissolve_management = lambda _i, out: open(out, "wb").write(b"SHP")
        stub_arcpy.AddField_management = lambda *_a, **_kw: None
        stub_arcpy.Delete_management = lambda *_a, **_kw: None
        stub_arcpy.Intersect_analysis = lambda _ins, out, *_a: open(out, "wb").write(b"SHP")
        stub_arcpy.ListFields = lambda _p: [
            types.SimpleNamespace(name="KELAS"),
            types.SimpleNamespace(name="ASSET"),
            types.SimpleNamespace(name="NILAI"),
        ]

        old_arcpy = sys.modules.get("arcpy")
        old_sa = sys.modules.get("arcpy.sa")
        old_da = sys.modules.get("arcpy.da")
        sys.modules["arcpy"] = stub_arcpy
        sys.modules["arcpy.sa"] = stub_sa
        sys.modules["arcpy.da"] = stub_da
        try:
            spec = importlib.util.spec_from_file_location("gk_stub_runner", os.path.join(ROOT, rel_path))
            mod = importlib.util.module_from_spec(spec)
            if "arcmap" in rel_path:
                mod.unicode = str
                mod.basestring = str
            spec.loader.exec_module(mod)
            yield mod
        finally:
            if old_arcpy is not None:
                sys.modules["arcpy"] = old_arcpy
            else:
                sys.modules.pop("arcpy", None)
            if old_sa is not None:
                sys.modules["arcpy.sa"] = old_sa
            else:
                sys.modules.pop("arcpy.sa", None)
            if old_da is not None:
                sys.modules["arcpy.da"] = old_da
            else:
                sys.modules.pop("arcpy.da", None)

    for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
        with _runner_with_stub(rel) as mod, tempfile.TemporaryDirectory() as tmp:
            src_shp = os.path.join(tmp, "in.shp")
            haz_shp = os.path.join(tmp, "haz.shp")
            dem_tif = os.path.join(tmp, "dem.tif")
            sea_shp = os.path.join(tmp, "laut.shp")
            for p in (src_shp, haz_shp, dem_tif, sea_shp):
                open(p, "wb").write(b"dummy")

            # 1. cmd_flatten_2d
            flat_out = os.path.join(tmp, "flat_out.shp")
            rc = mod.cmd_flatten_2d({"input": src_shp, "out": flat_out, "overwrite": True})
            assert rc == 0 and os.path.exists(flat_out), f"{rel} cmd_flatten_2d failed"

            # 2. cmd_hydro_flood_inundation
            flood_dir = os.path.join(tmp, "flood")
            # T10: without --sea nothing is computed or written
            rc_nosea = mod.cmd_hydro_flood_inundation({
                "dem": dem_tif, "out": flood_dir, "levels": [0.5], "polygons": True, "overwrite": False
            })
            assert rc_nosea != 0 and not os.path.exists(flood_dir), f"{rel} flood ran without --sea"
            flood = {"dem": dem_tif, "sea": sea_shp, "out": flood_dir, "levels": [0.5], "polygons": True,
                     "overwrite": False}
            rc = mod.cmd_hydro_flood_inundation(dict(flood))
            assert rc == 0 and os.path.exists(os.path.join(flood_dir, "depth_0_5m.tif")), f"{rel} flood failed"
            summary = open(os.path.join(flood_dir, "inundation_summary.md"), encoding="utf-8").read()
            assert "connected to --sea" in summary and "| 0.50 | 0.02 | 0.38 | 0.50 |" in summary, summary
            # M1: the stub grid is sea everywhere, and sea cells are never reported as an edge
            assert "touch the edge" not in summary, summary
            # Safe Mode check: second run without overwrite must return non-zero
            rc_dup = mod.cmd_hydro_flood_inundation(dict(flood))
            assert rc_dup != 0, f"{rel} flood Safe Mode did not block overwrite"

            # 3. cmd_exposure (including .html table export!)
            exp_out = os.path.join(tmp, "exp.shp")
            exp_html = os.path.join(tmp, "exp.html")
            rc = mod.cmd_exposure({
                "input": haz_shp, "overlay": src_shp, "in_field": "KELAS",
                "join_field": "ASSET", "field": "NILAI", "out": exp_out,
                "table": exp_html, "overwrite": False,
            })
            assert rc == 0 and os.path.exists(exp_out) and os.path.exists(exp_html), f"{rel} exposure failed"
            check_t3_exposure_ratios(mod, rel, tmp, haz_shp, src_shp)

            # 4. _stage_geojson_payload (P0-4): Pro converts .geojson inputs to temp .shp and cleans
            #    up; ArcMap 10.x cannot read GeoJSON and refuses it (details: check_p0_4_geojson_staging)
            gj_in = _write_geojson(os.path.join(tmp, "sample.geojson"), [{"type": "Point", "coordinates": [0, 0]}])
            if "arcmap" in rel:
                try:
                    mod._stage_geojson_payload({"input": gj_in, "aoi": gj_in})
                    raise AssertionError(f"{rel} did not refuse GeoJSON")
                except mod.GeoJSONStagingError:
                    pass
            else:
                staged, cleanup = mod._stage_geojson_payload({"input": gj_in, "aoi": gj_in})
                assert staged["input"].endswith(".shp") and os.path.exists(staged["input"]), f"{rel} did not stage GeoJSON"
                assert staged["aoi"].endswith(".shp") and os.path.exists(staged["aoi"])
                cleanup()
                assert not os.path.exists(staged["input"]), f"{rel} failed to clean up staged GeoJSON temp dir"

            # 5. cmd_gp_run (P0-6) must NOT corrupt expressions/SQL/dates containing '/' while still resolving real relative paths
            captured_args = []
            def _fake_tool(*a):
                captured_args.extend(a)
                return types.SimpleNamespace(getOutput=lambda _i=0: "done")
            mod.arcpy.FakeTool_analysis = _fake_tool
            rc_gp = mod.cmd_gp_run({
                "tool": "FakeTool_analysis",
                "cwd": tmp,
                "args": ["!POP! / !AREA!", "NAME = 'A/B'", "1/1/2020", "./out_rel.shp"],
            })
            assert rc_gp == 0
            assert captured_args[0] == "!POP! / !AREA!", f"{rel} corrupted expression arg: {captured_args[0]}"
            assert captured_args[1] == "NAME = 'A/B'", f"{rel} corrupted SQL arg: {captured_args[1]}"
            assert captured_args[2] == "1/1/2020", f"{rel} corrupted date arg: {captured_args[2]}"
            assert os.path.normcase(captured_args[3]) == os.path.normcase(os.path.join(tmp, "out_rel.shp")), (
                f"{rel} did not resolve relative path against cwd: {captured_args[3]}"
            )
            # L2: bare field/keyword matching a file in cwd must NOT be absolutized;
            # relative path with separator and no extension MUST resolve against base_cwd
            open(os.path.join(tmp, "data"), "w", encoding="utf-8").write("x")
            assert mod._maybe_absolutize_gp_arg("data", tmp) == "data", f"{rel} L2 absolutized bare 'data'"
            assert mod._maybe_absolutize_gp_arg(".", tmp) == ".", f"{rel} L2 absolutized bare '.'"
            rel_noext = mod._maybe_absolutize_gp_arg(os.path.join("outputs", "roads_buf"), tmp)
            assert os.path.normcase(rel_noext) == os.path.normcase(os.path.join(tmp, "outputs", "roads_buf")), (
                f"{rel} L2 did not resolve relative no-ext path against cwd: {rel_noext}"
            )
    print("[OK] Stubbed arcpy execution passed for flatten-2d, flood-inundation, exposure, GeoJSON staging, and gp run args (Pro + ArcMap)")


def check_live_protocol_parity():
    """Regression test for P0-5: verify Rust live.rs actions/keys match ArcMap add-in and ArcGIS Pro bridge."""
    import importlib.util
    import types

    live_rs = open(os.path.join(ROOT, "src", "commands", "live.rs"), "r", encoding="utf-8").read()
    addin_src = open(os.path.join(ROOT, "addin", "arcmap", "Install", "geokit_addin.py"), "r", encoding="utf-8").read()
    pro_src = open(os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py"), "r", encoding="utf-8").read()

    rust_actions = set(re.findall(r'"action"\s*:\s*"([a-z0-9_]+)"', live_rs))
    assert len(rust_actions) >= 15, f"Expected >=15 live actions in live.rs, found {rust_actions}"

    def _extract_dispatched_actions(src_text):
        tree = ast.parse(src_text)
        found = set()
        for node in ast.walk(tree):
            if isinstance(node, ast.Compare) and isinstance(node.left, ast.Name) and node.left.id == "action":
                for op, comp in zip(node.ops, node.comparators):
                    if isinstance(op, ast.Eq) and isinstance(comp, ast.Constant) and isinstance(comp.value, str):
                        found.add(comp.value)
                    elif isinstance(op, ast.In) and isinstance(comp, (ast.Tuple, ast.List, ast.Set)):
                        for el in comp.elts:
                            if isinstance(el, ast.Constant) and isinstance(el.value, str):
                                found.add(el.value)
        return found

    addin_actions = _extract_dispatched_actions(addin_src)
    pro_actions = _extract_dispatched_actions(pro_src)
    for act in sorted(rust_actions):
        assert act in addin_actions, f"ArcMap add-in missing AST dispatch handler for Rust action '{act}'"
        assert act in pro_actions, f"ArcGIS Pro bridge missing AST dispatch handler for Rust action '{act}'"

    # Behavioral check on arcgis_pro_live_bridge.py with stubbed arcpy
    class _FakeExtent:
        def __init__(self, x0=0.0, y0=0.0, x1=10.0, y1=10.0):
            self.XMin, self.YMin, self.XMax, self.YMax = x0, y0, x1, y1

    class _FakeLayer:
        def __init__(self, name):
            self.name = name
            self.visible = True
            self.definitionQuery = ""
            self.isFeatureLayer = True
            self.isRasterLayer = False
            self.showLabels = False
            self.dataSource = ""

        def supports(self, _prop):
            return True

        def getDefinition(self, _version):
            return types.SimpleNamespace()  # no label classes: nothing to keep

    class _FakeCamera:
        def __init__(self):
            self.extent = None
            self.scale = 50000.0
        def setExtent(self, ext):
            self.extent = ext

    class MapView:  # the bridge recognises map views by this class name
        def __init__(self, m):
            self.map = m
            self.camera = _FakeCamera()
        def getLayerExtent(self, _lyr, *_a):
            return _FakeExtent(100.0, 200.0, 300.0, 400.0)

    class _FakeFrame:
        def __init__(self, m):
            self.map = m

    class _FakeTextElem:
        def __init__(self, name, text=""):
            self.name = name
            self.text = text

    class _FakeLayout:
        def __init__(self, name, frames=()):
            self.name = name
            self.elems = [_FakeTextElem("lbl_judul", "OLD")]
            self.frames = list(frames)
        def listElements(self, kind=None):
            if kind == "MAPFRAME_ELEMENT":
                return self.frames
            return self.elems if kind in (None, "TEXT_ELEMENT") else []
        def createMapFrame(self, ext, m, name):
            fr = _FakeFrame(m)
            fr.ext, fr.name, fr.zoomToAllLayers = ext, name, lambda: None
            self.frames.append(fr)
            return fr

    lyr = _FakeLayer("desa")
    fake_map = types.SimpleNamespace(name="Map3", listLayers=lambda: [lyr])
    other_map = types.SimpleNamespace(name="Peta Klien", listLayers=lambda: [])
    # The only layout belongs to another map (the client layout of the 2026-12-04 atlas bug).
    lyt = _FakeLayout("Peta Geologi", [_FakeFrame(other_map)])
    layouts = [lyt]
    mv = MapView(fake_map)
    created = []

    def _create_layout(w, h, units, name):
        created.append((w, h, units, name))
        new = _FakeLayout(name)
        layouts.append(new)
        return new

    fake_aprx = types.SimpleNamespace(
        activeMap=fake_map,
        listMaps=lambda: [fake_map, other_map],
        activeView=mv,
        listLayouts=lambda: list(layouts),
        createLayout=_create_layout,
        filePath="test.aprx",
        save=lambda: None,
        saveACopy=lambda _p: None,
    )
    applied_sym = []
    stub_arcpy = types.ModuleType("arcpy")
    stub_arcpy.mp = types.SimpleNamespace(ArcGISProject=lambda _s: fake_aprx)
    stub_arcpy.Extent = _FakeExtent
    stub_arcpy.GetInstallInfo = lambda: {"Version": "3.4"}
    stub_arcpy.management = types.SimpleNamespace(
        ApplySymbologyFromLayer=lambda l, f: applied_sym.append((l.name, f))
    )
    # T4: set_definition_query tries the clause with a cursor first
    stub_arcpy.da = types.SimpleNamespace(SearchCursor=lambda *a: contextlib.nullcontext(iter([])))

    old_arcpy = sys.modules.get("arcpy")
    sys.modules["arcpy"] = stub_arcpy
    try:
        spec = importlib.util.spec_from_file_location(
            "gk_pro_bridge_test", os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py")
        )
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)

        # 1. set_visibility must honor `visible: False` (Rust protocol key)
        r_vis = mod._handle_request({"action": "set_visibility", "layer": "desa", "visible": False})
        assert r_vis["ok"] and lyr.visible is False, f"set_visibility failed to hide layer: {r_vis}, visible={lyr.visible}"

        # 2. set_definition_query (Rust action name)
        r_dq = mod._handle_request({"action": "set_definition_query", "layer": "desa", "where": "ID = 1"})
        assert r_dq["ok"] and lyr.definitionQuery == "ID = 1", f"set_definition_query failed: {r_dq}"

        # 3. apply_symbology must honor `lyr_file` (Rust protocol key)
        r_sym = mod._handle_request({"action": "apply_symbology", "layer": "desa", "lyr_file": "C:/s.lyrx"})
        assert r_sym["ok"] and applied_sym == [("desa", "C:/s.lyrx")], f"apply_symbology failed: {r_sym}, {applied_sym}"

        # 4. zoom_to_layer full extent (`__full__`)
        r_zm = mod._handle_request({"action": "zoom_to_layer", "layer": "__full__"})
        assert r_zm["ok"] and mv.camera.extent is not None, f"zoom __full__ failed: {r_zm}"

        # 5. layout_update never edits a layout that does not show the target map
        try:
            mod._handle_request({"action": "layout_update", "title": "NEW TITLE"})
            raise AssertionError("layout_update edited an unrelated layout")
        except RuntimeError as exc:
            assert "No layout shows map 'Map3'" in str(exc), exc
        assert lyt.elems[0].text == "OLD", "client layout text changed"
        # ... but does with an explicit --layout
        r_lyt = mod._handle_request({"action": "layout_update", "title": "NEW TITLE", "layout": "Peta Geologi"})
        assert r_lyt["ok"] and lyt.elems[0].text == "NEW TITLE", f"layout_update failed: {r_lyt}"
        lyt.elems[0].text = "OLD"
        # atlas pages need a frame showing the map: the client layout is refused
        try:
            mod._target_layout(fake_aprx, fake_map, {})
            raise AssertionError("atlas would use a layout that does not show the map")
        except RuntimeError as exc:
            assert "No layout shows map" in str(exc), exc

        # 5b. --map targets a map by exact name; unknown names are refused
        assert mod._target_map(fake_aprx, {"map": "Peta Klien"}) is other_map
        for bad in ("map3", "Map*"):
            try:
                mod._target_map(fake_aprx, {"map": bad})
                raise AssertionError(f"map {bad!r} accepted")
            except RuntimeError as exc:
                assert "Map not found" in str(exc), exc

        # 5c. create_layout: A3 portrait page, frame inside the margin, showing the target map
        r_cl = mod._handle_request({"action": "create_layout", "name": "Uji A3", "paper": "a3", "orientation": "portrait", "margin_mm": 15})
        assert r_cl["ok"] and created == [(297.0, 420.0, "MILLIMETER", "Uji A3")], (r_cl, created)
        fr = layouts[-1].frames[0]
        assert fr.map is fake_map and (fr.ext.XMin, fr.ext.YMin, fr.ext.XMax, fr.ext.YMax) == (15, 15, 282.0, 405.0), vars(fr.ext)
        r_dup = mod._handle_request({"action": "create_layout", "name": "Map3"})
        assert not r_dup["ok"] and "already exists" in r_dup["error"], r_dup
        # now exactly one layout shows Map3, so layout_update finds it without --layout
        r_lyt2 = mod._handle_request({"action": "layout_update", "title": "T2"})
        assert r_lyt2["layout"] == "Uji A3", r_lyt2

        # 5d. ping advertises map targeting and lists layouts
        r_ping = mod._handle_request({"action": "ping"})
        assert r_ping["supports_map_target"] is True and "Uji A3" in r_ping["layouts"], r_ping
        assert r_ping["active_view"] == "map:Map3", r_ping

        # 6. stop_bridge exists and cleanly stops a running bridge
        assert hasattr(mod, "stop_bridge") and callable(mod.stop_bridge), "arcgis_pro_live_bridge missing stop_bridge()"
        mod.start_bridge(port=0)
        mod.stop_bridge()
        assert mod._SERVER is None, "stop_bridge() did not clear _SERVER"
    finally:
        if old_arcpy is not None:
            sys.modules["arcpy"] = old_arcpy
        else:
            sys.modules.pop("arcpy", None)
    print(f"[OK] Live protocol parity verified across Rust, ArcMap Add-In, and ArcGIS Pro ({len(rust_actions)} actions)")


def check_no_non_ascii_prints_and_piped_cp1252():
    """Regression test for P0-7: zero non-ASCII literals in runner print() calls & real cp1252 piped stdout run."""
    import subprocess
    import tempfile

    for rel in (PRO_RUNNER, "scripts/arcmap_runner.py", "scripts/arcgis_pro_live_bridge.py"):
        src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
        bad = []
        for idx, line in enumerate(src.splitlines(), 1):
            if "print(" in line and any(ord(c) > 127 for c in line):
                bad.append(f"{rel}:{idx}: {line.strip()}")
        assert not bad, "Non-ASCII print() calls found (crash under cp1252 pipes):\n" + "\n".join(bad)

    # Actually spawn a child Python process with PYTHONIOENCODING=cp1252 and piped stdout
    # running cmd_intersect (which previously crashed with UnicodeEncodeError on '∩')
    with tempfile.TemporaryDirectory() as tmp:
        a_shp = os.path.join(tmp, "a.shp")
        b_shp = os.path.join(tmp, "b.shp")
        out_shp = os.path.join(tmp, "out.shp")
        open(a_shp, "wb").write(b"shp")
        open(b_shp, "wb").write(b"shp")
        probe = (
            "import importlib.util, os, sys, types; "
            "stub = types.ModuleType('arcpy'); "
            "stub.env = types.SimpleNamespace(overwriteOutput=False, scratchFolder=sys.argv[2], scratchGDB=sys.argv[2], compression='LZW'); "
            "stub.Exists = os.path.exists; "
            "stub.analysis = types.SimpleNamespace(Intersect=lambda ins, dst: open(dst, 'wb').write(b'ok')); "
            "stub.Intersect_analysis = lambda ins, dst: open(dst, 'wb').write(b'ok'); "
            "sys.modules['arcpy'] = stub; "
            "spec = importlib.util.spec_from_file_location('r', sys.argv[1]); "
            "mod = importlib.util.module_from_spec(spec); "
            "mod.unicode = str; mod.basestring = str; "
            "spec.loader.exec_module(mod); "
            "rc = mod.cmd_intersect({'input': sys.argv[3], 'overlay': sys.argv[4], 'out': sys.argv[5]}); "
            "sys.exit(rc)"
        )
        env = dict(os.environ)
        env["PYTHONIOENCODING"] = "cp1252"
        env.pop("PYTHONUTF8", None)
        for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
            if os.path.exists(out_shp):
                os.remove(out_shp)
            res = subprocess.run(
                [sys.executable, "-c", probe, os.path.join(ROOT, rel), tmp, a_shp, b_shp, out_shp],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=env,
            )
            assert res.returncode == 0, (
                f"{rel} failed under piped cp1252 stdout: rc={res.returncode}, "
                f"stderr={res.stderr.decode('cp1252', 'replace')}"
            )
    print("[OK] Zero non-ASCII print() calls & real piped cp1252 execution passed (Pro + ArcMap)")


@contextlib.contextmanager
def _stub_runner(rel_path, scratch_dir):
    """Load a runner module with a minimal stubbed arcpy (restores sys.modules afterwards)."""
    import importlib.util
    import types

    stub_sa = types.ModuleType("arcpy.sa")
    stub_sa.Reclassify = lambda *a, **kw: types.SimpleNamespace(save=lambda _p: None)
    stub_sa.RemapRange = lambda r: r
    stub_da = types.ModuleType("arcpy.da")
    stub_arcpy = types.ModuleType("arcpy")
    stub_arcpy.sa = stub_sa
    stub_arcpy.da = stub_da
    stub_arcpy.env = types.SimpleNamespace(
        overwriteOutput=False,
        scratchFolder=scratch_dir,
        scratchGDB=scratch_dir,
        compression="LZW",
    )
    stub_arcpy.Exists = lambda p: os.path.exists(p)
    stub_arcpy.CheckOutExtension = lambda _e: "CheckedOut"
    stub_arcpy.management = types.SimpleNamespace(Delete=lambda _p: None, AddField=lambda *a, **kw: None)
    stub_arcpy.Delete_management = lambda _p: None
    stub_arcpy.AddField_management = lambda *a, **kw: None
    stub_arcpy.ListFields = lambda _p: []

    old_arcpy = sys.modules.get("arcpy")
    old_sa = sys.modules.get("arcpy.sa")
    old_da = sys.modules.get("arcpy.da")
    sys.modules["arcpy"] = stub_arcpy
    sys.modules["arcpy.sa"] = stub_sa
    sys.modules["arcpy.da"] = stub_da
    try:
        spec = importlib.util.spec_from_file_location("gk_ds_runner", os.path.join(ROOT, rel_path))
        mod = importlib.util.module_from_spec(spec)
        if "arcmap" in rel_path:
            mod.unicode = str
            mod.basestring = str
        spec.loader.exec_module(mod)
        yield mod
    finally:
        for k, old in (("arcpy", old_arcpy), ("arcpy.sa", old_sa), ("arcpy.da", old_da)):
            if old is not None:
                sys.modules[k] = old
            else:
                sys.modules.pop(k, None)


def _write_geojson(path, geometries, bom=False):
    feats = [{"type": "Feature", "properties": {"ID": i}, "geometry": g} for i, g in enumerate(geometries)]
    text = json.dumps({"type": "FeatureCollection", "features": feats})
    with open(path, "w", encoding="utf-8-sig" if bom else "utf-8") as f:
        f.write(text)
    return path


def check_p0_4_geojson_staging():
    """P0-4 live follow-up (v2.19.0 closing test, 2026-12-03).

    Pro: arcpy.conversion.JSONToFeatures defaults geometry_type to POLYGON, so a point or
    line GeoJSON was staged as an empty polygon class and `gp clip` reported OK with 0
    features. The runner must pass the GeoJSON's own geometry type, refuse mixed types, and
    refuse a staged class whose feature count differs from the file.
    ArcMap 10.7.1: JSONToFeatures_conversion does not read GeoJSON at all, so the ArcMap
    runner must refuse GeoJSON with a clear message instead of an ArcPy error.
    """
    import tempfile
    import types

    pt = {"type": "Point", "coordinates": [110.42, -7.0]}
    mpt = {"type": "MultiPoint", "coordinates": [[110.42, -7.0], [110.43, -7.0]]}
    line = {"type": "LineString", "coordinates": [[110.4, -7.0], [110.5, -7.0]]}
    mline = {"type": "MultiLineString", "coordinates": [[[110.4, -7.0], [110.5, -7.0]]]}
    poly = {"type": "Polygon", "coordinates": [[[110.4, -7.02], [110.45, -7.02], [110.45, -6.98], [110.4, -7.02]]]}
    mpoly = {"type": "MultiPolygon", "coordinates": [poly["coordinates"]]}

    # --- ArcGIS Pro runner -------------------------------------------------------------
    with tempfile.TemporaryDirectory() as tmp:
        with _stub_runner(PRO_RUNNER, tmp) as mod:
            calls = []
            _expected = [0]  # feature count the stubbed GetCount reports for a staged class

            def _json_to_features(src, dst, geometry_type="POLYGON"):
                calls.append((src, geometry_type))
                open(dst, "wb").write(b"SHP")

            mod.arcpy.conversion = types.SimpleNamespace(JSONToFeatures=_json_to_features)
            mod.arcpy.management.GetCount = lambda _p: [str(_expected[0])]

            cases = [
                ([pt, pt], "POINT"),
                ([mpt], "MULTIPOINT"),
                ([line, mline], "POLYLINE"),
                ([poly, mpoly], "POLYGON"),
            ]
            for geoms, want in cases:
                gj = _write_geojson(os.path.join(tmp, "in_%s.geojson" % want.lower()), geoms)
                calls.clear()
                _expected[0] = len(geoms)
                staged, cleanup = mod._stage_geojson_payload({"input": gj, "dem": "x.tif"})
                assert calls == [(gj, want)], "P0-4 Pro: %s staged with %r, want %s" % (want, calls, want)
                assert staged["input"].endswith(".shp") and os.path.exists(staged["input"])
                assert staged["dem"] == "x.tif", "P0-4 Pro: non-GeoJSON keys must stay unchanged"
                cleanup()
                assert not os.path.exists(staged["input"]), "P0-4 Pro: staged temp dir not cleaned up"

            # A UTF-8 BOM (Excel/Notepad exports) must not break type detection.
            gj_bom = _write_geojson(os.path.join(tmp, "bom.geojson"), [pt], bom=True)
            calls.clear()
            _expected[0] = 1
            _staged, cleanup = mod._stage_geojson_payload({"aoi": gj_bom})
            assert calls == [(gj_bom, "POINT")], "P0-4 Pro: BOM GeoJSON not detected as POINT: %r" % calls
            cleanup()

            # Mixed geometry types: refused before ArcPy runs, with a clear message.
            gj_mixed = _write_geojson(os.path.join(tmp, "mixed.geojson"), [pt, poly])
            calls.clear()
            try:
                mod._stage_geojson_payload({"input": gj_mixed})
                raise AssertionError("P0-4 Pro: mixed Point/Polygon GeoJSON was not refused")
            except mod.GeoJSONStagingError as exc:
                msg = str(exc)
                assert "mixed.geojson" in msg and "Point" in msg and "Polygon" in msg, msg
            assert calls == [], "P0-4 Pro: JSONToFeatures ran on a mixed GeoJSON"

            # Staged count differs from the file (the silent-empty-output bug): refused.
            gj_pts = _write_geojson(os.path.join(tmp, "pts.geojson"), [pt, pt])
            _expected[0] = 0
            try:
                mod._stage_geojson_payload({"input": gj_pts})
                raise AssertionError("P0-4 Pro: staged 0 of 2 features was not refused")
            except mod.GeoJSONStagingError as exc:
                assert "0" in str(exc) and "2" in str(exc), str(exc)

            # A failure on the second key must remove the first key's staged files too.
            before = set(os.listdir(tempfile.gettempdir()))
            _expected[0] = 2
            try:
                mod._stage_geojson_payload({"input": gj_pts, "aoi": gj_mixed})
                raise AssertionError("P0-4 Pro: mixed AOI was not refused")
            except mod.GeoJSONStagingError:
                pass
            leaked = [d for d in set(os.listdir(tempfile.gettempdir())) - before if d.startswith("gk_gj_")]
            assert not leaked, "P0-4 Pro: staged temp dir leaked after a failure: %r" % leaked

            # The daemon path reports the message, exit 1, no traceback.
            action = next(iter(mod.HANDLERS))
            code, _out, err = mod._run_payload_captured({"action": action, "input": gj_mixed})
            assert code == 1, "P0-4 Pro: daemon path exit %r for a refused GeoJSON" % code
            assert "mixed.geojson" in err and "Traceback" not in err, err

    # --- ArcMap 10.x runner ------------------------------------------------------------
    with tempfile.TemporaryDirectory() as tmp:
        with _stub_runner("scripts/arcmap_runner.py", tmp) as mod:
            ran = []
            mod.arcpy.JSONToFeatures_conversion = lambda *a: ran.append(a)
            gj = _write_geojson(os.path.join(tmp, "pts.geojson"), [pt])
            same, cleanup = mod._stage_geojson_payload({"input": "a.shp", "aoi": "b.shp"})
            assert same == {"input": "a.shp", "aoi": "b.shp"}, "P0-4 ArcMap: non-GeoJSON payload changed"
            cleanup()
            try:
                mod._stage_geojson_payload({"input": "a.shp", "aoi": gj})
                raise AssertionError("P0-4 ArcMap: GeoJSON was not refused")
            except mod.GeoJSONStagingError as exc:
                msg = str(exc)
                assert "pts.geojson" in msg and "--engine arcgis" in msg and "--engine gdal" in msg, msg
            assert ran == [], "P0-4 ArcMap: JSONToFeatures_conversion ran on GeoJSON"
            action = next(iter(mod.HANDLERS))
            # _run_payload_captured imports Py2's StringIO; give it io.StringIO under Py3.
            import io
            import types
            prev_sio = sys.modules.get("StringIO")
            sys.modules["StringIO"] = types.SimpleNamespace(StringIO=io.StringIO)
            try:
                code, _out, err = mod._run_payload_captured({"action": action, "input": gj})
            finally:
                if prev_sio is None:
                    sys.modules.pop("StringIO", None)
                else:
                    sys.modules["StringIO"] = prev_sio
            assert code == 1 and "--engine arcgis" in err and "Traceback" not in err, (code, err)

    print("[OK] P0-4 GeoJSON staging: Pro geometry_type + count check, ArcMap refuses GeoJSON clearly")


def check_p1_data_safety_runners():
    """Regression tests for P1 Data Safety (DS-1, DS-2, DS-3, DS-5, DS-6) in both Python runners."""
    import tempfile
    import types

    with tempfile.TemporaryDirectory() as tmp:
        in_dir = os.path.join(tmp, "in_dir")
        sub1 = os.path.join(in_dir, "sub1")
        sub2 = os.path.join(in_dir, "sub2")
        out_dir = os.path.join(tmp, "out_dir")
        os.makedirs(sub1, exist_ok=True)
        os.makedirs(sub2, exist_ok=True)
        os.makedirs(out_dir, exist_ok=True)

        src_a = os.path.join(in_dir, "roads.shp")
        src_b = os.path.join(in_dir, "parcels.shp")
        src_sub1 = os.path.join(sub1, "roads.shp")
        src_sub2 = os.path.join(sub2, "roads.shp")
        for p in (src_a, src_b, src_sub1, src_sub2):
            open(p, "wb").write(b"shp")

        for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
            with _stub_runner(rel, tmp) as mod:
                # DS-1: resolve_out_target MUST refuse dst == src even with overwriteOutput = True
                mod._BATCH_USED_TARGETS.clear()
                mod.arcpy.env.overwriteOutput = True
                try:
                    mod.resolve_out_target(src_a, "vector", in_dir, "dir")
                    raise AssertionError(f"{rel}: resolve_out_target allowed overwriting input dataset when out==input dir")
                except RuntimeError as exc:
                    assert "Refusing to overwrite input" in str(exc), f"{rel}: unexpected error: {exc}"

                # DS-1b: resolve_out_target MUST refuse existing output in dir when overwriteOutput = False
                existing_out = os.path.join(out_dir, "parcels.shp")
                open(existing_out, "wb").write(b"old")
                mod._BATCH_USED_TARGETS.clear()
                mod.arcpy.env.overwriteOutput = False
                try:
                    mod.resolve_out_target(src_b, "vector", out_dir, "dir")
                    raise AssertionError(f"{rel}: resolve_out_target allowed overwriting existing target in Safe Mode")
                except RuntimeError as exc:
                    assert "already exists" in str(exc).lower() or "overwrite" in str(exc).lower(), f"{rel}: {exc}"
                os.remove(existing_out)

                # DS-2: _collect_payload_inputs must include overlay/table/extent/near_layer and block out == overlay
                in_list = mod._collect_payload_inputs({
                    "action": "intersect",
                    "input": src_a,
                    "overlay": src_b,
                    "table": os.path.join(tmp, "t.dbf"),
                    "extent": os.path.join(tmp, "e.shp"),
                    "near_layer": os.path.join(tmp, "n.shp"),
                })
                assert src_b in in_list, f"{rel}: overlay missing from _collect_payload_inputs"
                assert os.path.join(tmp, "t.dbf") in in_list
                assert os.path.join(tmp, "e.shp") in in_list
                assert os.path.join(tmp, "n.shp") in in_list
                err_ov = mod._check_safe_output(src_b, in_list, True)
                assert err_ov is not None, f"{rel}: _check_safe_output failed to block out == overlay even with overwrite=True"
                # change/exposure treat `table` as an output, not an input
                assert os.path.join(tmp, "rep.csv") not in mod._collect_payload_inputs({
                    "action": "change", "input": src_a, "overlay": src_b, "table": os.path.join(tmp, "rep.csv")
                })

                # DS-3: batch name collisions across subfolders must disambiguate instead of clobbering
                mod._BATCH_USED_TARGETS.clear()
                mod.arcpy.env.overwriteOutput = True
                d1 = mod.resolve_out_target(src_sub1, "vector", out_dir, "dir")
                d2 = mod.resolve_out_target(src_sub2, "vector", out_dir, "dir")
                assert os.path.normcase(d1) != os.path.normcase(d2), f"{rel}: batch collision not disambiguated: {d1} == {d2}"
                assert d2.endswith("roads_2.shp"), f"{rel}: unexpected disambiguated path: {d2}"

                # DS-5: raster index failure must NOT delete pre-existing output before compute completes
                prev_out = os.path.join(out_dir, "existing_ndvi.tif")
                open(prev_out, "wb").write(b"precious_old_raster")
                deleted_paths = []
                def _rec_del(p):
                    deleted_paths.append(p)
                if hasattr(mod.arcpy, "management"):
                    mod.arcpy.management.Delete = _rec_del
                mod.arcpy.Delete_management = _rec_del
                orig_spec = mod._spectral_result
                def _boom(*_a, **_kw):
                    raise RuntimeError("simulated raster compute failure")
                mod._spectral_result = _boom
                try:
                    try:
                        mod.cmd_raster_index({
                            "index_type": "ndvi",
                            "band_a": src_a,
                            "band_b": src_b,
                            "out": prev_out,
                            "overwrite": True,
                        })
                    except RuntimeError:
                        pass
                finally:
                    mod._spectral_result = orig_spec
                assert prev_out not in deleted_paths and os.path.exists(prev_out), (
                    f"{rel}: DS-5 violated — existing output deleted before compute succeeded!"
                )

                # DS-6a: unbounded ast.Pow and pow() must raise ValueError immediately (no DoS hang)
                try:
                    tree = mod._compile_safe_math("9 ** 9 ** 9 ** 9")
                    mod._eval_safe_math_node(tree, {}, {"pow": mod._safe_pow})
                    raise AssertionError(f"{rel}: 9**9**9**9 did not raise ValueError")
                except ValueError:
                    pass
                try:
                    mod._safe_pow(9, 99999)
                    raise AssertionError(f"{rel}: _safe_pow(9, 99999) did not raise ValueError")
                except ValueError:
                    pass

                # DS-6b: calc-field two-pass guard must leave dataset untouched on mid-cursor ZeroDivisionError
                mutated = []
                added_fields = []
                rows_data = [[10.0, 2.0], [20.0, 0.0]]
                class _FakeSC:
                    def __init__(self, _ds, _flds):
                        pass
                    def __enter__(self):
                        return iter(rows_data)
                    def __exit__(self, *a):
                        return False
                class _FakeUC:
                    def __init__(self, _ds, _flds):
                        mutated.append("update_cursor_opened")
                    def __enter__(self):
                        return self
                    def __exit__(self, *a):
                        return False
                mod.arcpy.ListFields = lambda _p: [
                    types.SimpleNamespace(name="A", type="Double"),
                    types.SimpleNamespace(name="B", type="Double"),
                ]
                mod.arcpy.da.SearchCursor = _FakeSC
                mod.arcpy.da.UpdateCursor = _FakeUC
                if hasattr(mod.arcpy, "management"):
                    mod.arcpy.management.AddField = lambda *a, **kw: added_fields.append(a)
                mod.arcpy.AddField_management = lambda *a, **kw: added_fields.append(a)
                rc_cf = mod.cmd_calc_field({
                    "input": src_a,
                    "field": "RATIO",
                    "expr": "A / B",
                    "field_type": "DOUBLE",
                })
                assert rc_cf == 1, f"{rel}: calc-field should return 1 on ZeroDivisionError, got {rc_cf}"
                assert not added_fields and not mutated, (
                    f"{rel}: calc-field mutated dataset despite mid-cursor error: added={added_fields}, mutated={mutated}"
                )

    # L4: arcmap_runner._norm_path must decode non-UTF-8 byte paths with
    # sys.getfilesystemencoding() (or "mbcs") before falling back to "latin-1",
    # and must reject lossy U+FFFD replacement so distinct byte paths never collide.
    arcmap_src = open(os.path.join(ROOT, "scripts/arcmap_runner.py"), "r", encoding="utf-8").read()
    ns_start = arcmap_src.index("def _norm_path(")
    ns_end = arcmap_src.index("\ndef ", ns_start + 1)
    norm_src = arcmap_src[ns_start:ns_end]

    def _load_norm_path(fs_enc):
        fake_sys = types.SimpleNamespace(getfilesystemencoding=lambda: fs_enc)
        ns = {"os": os, "sys": fake_sys, "unicode": str, "bytes": bytes}
        exec(norm_src, ns)
        return ns["_norm_path"]

    # 1) CP1252 ANSI bytes (\x96 = U+2013 en-dash) must match JSON unicode when fs_enc is cp1252
    norm_cp1252 = _load_norm_path("cp1252")
    assert norm_cp1252(b"peta_\x96_2026.shp") == norm_cp1252("peta_\u2013_2026.shp"), (
        "L4: _norm_path must decode non-UTF-8 ANSI bytes via sys.getfilesystemencoding() before latin-1"
    )
    # 2) Valid UTF-8 bytes still decode via UTF-8 first
    assert norm_cp1252("peta_\u2013_2026.shp".encode("utf-8")) == norm_cp1252("peta_\u2013_2026.shp")
    # 3) Unknown/unavailable fs encoding (e.g. non-Windows) falls back cleanly to latin-1
    norm_unknown = _load_norm_path("nonexistent-codec-l4")
    assert norm_unknown(b"peta_\x96.shp") != norm_unknown(b"peta_\x97.shp")
    # 4) Even under real system fs encoding (including Windows ACP=65001 lossy mbcs),
    #    two distinct invalid-UTF-8 byte paths must never collapse onto U+FFFD
    norm_real = _load_norm_path(sys.getfilesystemencoding())
    assert norm_real(b"peta_\x96.shp") != norm_real(b"peta_\x97.shp")
    assert "\ufffd" not in norm_real(b"peta_\x96.shp")

    print("[OK] P1 Data Safety runner guards verified (DS-1, DS-2, DS-3, DS-5, DS-6 on Pro + ArcMap; L4 _norm_path)")


def check_m2_batch_continues_after_safe_mode_conflict():
    """M2: a Safe Mode conflict on one batch item must count as a failure, not abort the whole batch."""
    import tempfile
    import types

    with tempfile.TemporaryDirectory() as tmp:
        in_dir = os.path.join(tmp, "in_dir")
        out_dir = os.path.join(tmp, "out_dir")
        os.makedirs(in_dir)
        os.makedirs(out_dir)
        for name in ("a_conflict.shp", "b_ok.shp"):
            open(os.path.join(in_dir, name), "wb").write(b"shp")
        open(os.path.join(out_dir, "a_conflict.shp"), "wb").write(b"existing")  # Safe Mode must refuse this one

        for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
            with _stub_runner(rel, tmp) as mod:
                items = [os.path.basename(p) for p, _k in mod.collect_datasets(in_dir, include_rasters=False)]
                assert items[0] == "a_conflict.shp", f"{rel}: test precondition — conflicting item must run first, got {items}"
                processed = []

                def _record(src, dst, *_a, **_kw):
                    processed.append(os.path.basename(src))

                mod.arcpy.analysis = types.SimpleNamespace(Buffer=_record)
                mod.arcpy.Buffer_analysis = _record
                mod.arcpy.management.CopyFeatures = _record
                mod.arcpy.CopyFeatures_management = _record
                mod.arcpy.env.outputZFlag = "Same"
                mod.arcpy.env.outputMFlag = "Same"

                for action, call in (
                    ("buffer", lambda: mod.cmd_buffer({"input": in_dir, "out": out_dir, "dist": "10 Meters"})),
                    ("flatten-2d", lambda: mod.cmd_flatten_2d({"input": in_dir, "out": out_dir})),
                ):
                    processed.clear()
                    mod._BATCH_USED_TARGETS.clear()
                    mod.arcpy.env.overwriteOutput = False
                    rc = call()
                    assert rc == 1, f"{rel} {action}: expected exit 1 (one item refused), got {rc}"
                    assert processed == ["b_ok.shp"], f"{rel} {action}: batch did not continue after conflict: {processed}"
    print("[OK] M2 batch continues after a Safe Mode conflict (buffer, flatten-2d on Pro + ArcMap)")


def check_s3_fail_closed_local_token():
    """S3: bridge/daemon auth must fail closed and the server must create the token itself."""
    import tempfile

    servers = (
        ("addin/arcmap/Install/geokit_addin.py", "def _serve_client(", "def start_bridge("),
        ("scripts/arcgis_pro_live_bridge.py", "def _client_worker(", "def start_bridge("),
        (PRO_RUNNER, "def _serve_daemon(", "def _serve_daemon("),
        ("scripts/arcmap_runner.py", "def _serve_daemon(", "def _serve_daemon("),
    )
    saved = {k: os.environ.get(k) for k in ("GEOKIT_AUTH_TOKEN", "USERPROFILE", "HOME")}
    try:
        for rel, end_marker, start_fn in servers:
            src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
            s = src.index("def _ensure_local_token(")
            e = src.index(end_marker, s)
            ns = {"os": os, "basestring": str}
            exec(src[s:e], ns)
            ensure, verify = ns["_ensure_local_token"], ns["_verify_local_token"]

            # The server start function must create the token before accepting connections.
            st = src.index(start_fn)
            body = src[st : src.index(".bind(", st)]
            assert "_ensure_local_token()" in body, f"{rel}: {start_fn.strip()} must call _ensure_local_token() before bind"

            with tempfile.TemporaryDirectory() as home:
                os.environ.pop("GEOKIT_AUTH_TOKEN", None)
                os.environ["USERPROFILE"] = home
                os.environ["HOME"] = home
                tok_path = os.path.join(home, ".geokit", "token")

                # No token anywhere yet: missing/empty/wrong tokens are rejected (fail closed).
                for bad in (None, "", "x" * 64, 123):
                    assert verify(bad) is False, f"{rel}: _verify_local_token({bad!r}) must be False"
                assert os.path.isfile(tok_path), f"{rel}: server did not create ~/.geokit/token"

                tok = open(tok_path, "r").read().strip()
                assert re.fullmatch(r"[0-9a-f]{64}", tok), f"{rel}: token is not 64 hex chars: {tok!r}"
                assert ensure() == tok, f"{rel}: _ensure_local_token() changed an existing token"
                assert verify(tok) is True, f"{rel}: the correct token was rejected"

                # An existing token (e.g. written by the CLI) is reused, never overwritten.
                with open(tok_path, "w") as fh:
                    fh.write("cli-written-token\n")
                assert ensure() == "cli-written-token", f"{rel}: existing token was not reused"
                assert verify("cli-written-token") is True
                assert verify(tok) is False

                # Non-ASCII tokens are rejected, not raised.
                assert verify("töken") is False, f"{rel}: non-ASCII token must be rejected"

                # A stale 0-byte file (writer died between create and write) is replaced.
                open(tok_path, "w").close()
                os.utime(tok_path, (0, 0))
                fresh = ensure()
                assert re.fullmatch(r"[0-9a-f]{64}", fresh), f"{rel}: stale empty token file not recovered"
                # ...but a fresh empty file (writer still busy) is left alone.
                open(tok_path, "w").close()
                assert ensure() == "" and verify("") is False
                with open(tok_path, "w") as fh:
                    fh.write("cli-written-token\n")

                # GEOKIT_AUTH_TOKEN still takes precedence.
                os.environ["GEOKIT_AUTH_TOKEN"] = "env-token"
                assert verify("env-token") is True and verify("cli-written-token") is False
                os.environ.pop("GEOKIT_AUTH_TOKEN", None)
    finally:
        for k, v in saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
    print("[OK] S3 fail-closed local token auth (ArcMap add-in, Pro bridge, arcpy + arcmap daemons)")


def check_t3_exposure_ratios(mod, rel, tmp, haz_shp, src_shp):
    """T3: --damage-ratios must cover every hazard class; without it only the exposed value is
    reported. The stub hazard layer has one class, Tinggi, and every asset is worth 100."""

    def run(name, ratios):
        out = os.path.join(tmp, f"t3_{name}.shp")
        table = os.path.join(tmp, f"t3_{name}.json")
        payload = {"input": haz_shp, "overlay": src_shp, "in_field": "KELAS", "join_field": "ASSET",
                   "field": "NILAI", "out": out, "table": table, "overwrite": False}
        if ratios:
            payload["damage_ratios"] = ratios
        rc = mod.cmd_exposure(payload)
        assert rc == 0, f"{rel} T3 {name}: rc {rc}"
        return json.load(open(table, encoding="utf-8"))

    plain = run("plain", None)
    assert plain["total_exp_value"] == 100.0 and plain["total_est_loss"] is None, f"{rel} T3 plain: {plain}"
    assert plain["by_hazard"][0]["est_loss"] is None and plain["damage_ratios"] is None
    assert any("No --damage-ratios" in n for n in plain["notes"]), f"{rel} T3 plain notes"

    full = run("full", "Tinggi=0.5,Rendah=0.1")
    assert full["total_est_loss"] == 50.0 and full["total_exp_value"] == 100.0, f"{rel} T3 full: {full}"
    assert any("rendah" in n for n in full["notes"]), f"{rel} T3 unused ratio not reported"

    out = os.path.join(tmp, "t3_missing.shp")
    try:
        mod.cmd_exposure({"input": haz_shp, "overlay": src_shp, "in_field": "KELAS", "out": out,
                          "unit_value": 10, "damage_ratios": "Rendah=0.1", "overwrite": False})
        raise AssertionError(f"{rel} T3: a class without a ratio was accepted")
    except RuntimeError as e:
        assert "Tinggi" in str(e), f"{rel} T3 message: {e}"
    assert not os.path.exists(out), f"{rel} T3: output written before the ratio check"


def check_t6_live_save_copy():
    """T6: a project copy is .aprx on Pro and .mxd on ArcMap, and must exist after saveACopy."""
    import tempfile
    import textwrap
    import types

    cases = (("scripts/arcgis_pro_live_bridge.py", ".aprx", ".mxd"),
             ("addin/arcmap/Install/geokit_addin.py", ".mxd", ".aprx"))
    for rel, good, bad in cases:
        src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
        s = src.index('    if action == "save_mxd":')
        e = src.index("\n    if action ==", s + 10)
        body = textwrap.indent(textwrap.dedent(src[s:e]), "    ")
        ns = {"os": os}
        exec("def handle(action, req, aprx, mxd):\n" + body + "\n    return None\n", ns)
        with tempfile.TemporaryDirectory() as tmp:
            def doc(writes):
                return types.SimpleNamespace(
                    saveACopy=lambda p: open(p, "wb").write(b"x") if writes else None,
                    save=lambda: None, filePath=os.path.join(tmp, "open" + good))

            ok = ns["handle"]("save_mxd", {"out": os.path.join(tmp, "copy" + good)}, doc(True), doc(True))
            assert ok["ok"], f"{rel}: {ok}"
            wrong = ns["handle"]("save_mxd", {"out": os.path.join(tmp, "copy" + bad)}, doc(True), doc(True))
            assert not wrong["ok"] and not os.path.exists(os.path.join(tmp, "copy" + bad)), f"{rel}: {wrong}"
            lost = ns["handle"]("save_mxd", {"out": os.path.join(tmp, "lost" + good)}, doc(False), doc(False))
            assert not lost["ok"] and "not written" in lost["error"], f"{rel}: {lost}"
    print("[OK] T6 live save copy: extension per app, file checked after saveACopy")


def _handler_block(rel, start):
    """Source of one `if action ...` block of a bridge, as the body of a function."""
    import textwrap
    src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
    s = src.index(start)
    e = src.index("\n    if action", s + 10)
    return textwrap.indent(textwrap.dedent(src[s:e]), "    ")


def check_t7_t8_t9_layer_names_and_groups():
    """T8: layers are found by exact name or group path only; duplicates are refused and a near
    miss is named, never used (Pro bridge and ArcMap add-in). T7: `add --group` puts the layer on
    top of the group. T9: `group` with a missing layer changes nothing (Pro bridge)."""
    import types

    def lyr(long_name, group=False):
        return types.SimpleNamespace(name=long_name.split("\\")[-1], longName=long_name,
                                     isGroupLayer=group, visible=True)

    toc = [lyr("Dasar", True), lyr("Dasar\\Jaringan_Jalan"), lyr("Dasar\\Batas"),
           lyr("Uji", True), lyr("Uji\\Batas"), lyr("Sungai")]

    def load(rel, names):
        tree = ast.parse(open(os.path.join(ROOT, rel), "r", encoding="utf-8").read())
        keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
        ns = {"re": re}
        exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
        return ns

    pro = load("scripts/arcgis_pro_live_bridge.py", ("_group_parts", "_long_name", "_find_layer", "_find_layer_exact", "_split_gpkg_path", "_resolve_gpkg_target"))
    m = types.SimpleNamespace(listLayers=lambda: list(toc))
    arcmap = load("addin/arcmap/Install/geokit_addin.py", ("_long_name", "_find_layer", "_find_layer_exact"))
    arcmap["arcpy"] = types.SimpleNamespace(mapping=types.SimpleNamespace(ListLayers=lambda *a: list(toc)))
    finders = (("Pro", lambda n: pro["_find_layer"](m, n)),
               ("ArcMap", lambda n: arcmap["_find_layer"](None, None, n)))
    for app, find in finders:
        assert find("sungai").longName == "Sungai", app
        assert find("Uji/Batas").longName == "Uji\\Batas" and find("Dasar\\Batas").longName == "Dasar\\Batas", app
        for name, want in (("Batas", "Dasar/Batas, Uji/Batas"), ("jalan", "Did you mean: Dasar/Jaringan_Jalan")):
            try:
                find(name)
                raise AssertionError(f"{app} T8: '{name}' was resolved")
            except ValueError as e:
                assert want in str(e), f"{app} T8 '{name}': {e}"
        assert find("Tidak_Ada") is None, app

    # T9 and T7 on the Pro bridge handlers
    calls = []
    pro.update({"_ensure_group": lambda m_, path: calls.append(("ensure", path)) or toc[3],
                "_move_into_group": lambda m_, l, g, pos="BOTTOM": calls.append(("move", l.name, pos)) or l})
    rel = "scripts/arcgis_pro_live_bridge.py"
    body = _handler_block(rel, '    if action == "group_layers":') + _handler_block(rel, '    if action == "add_layer":')
    exec("def handle(action, req, m=None):\n" + body + "\n    return None\n", pro)
    out = pro["handle"]("group_layers", {"group": "Baru", "layers": ["Sungai", "Tidak_Ada"]}, m)
    assert not out["ok"] and out["not_found"] == ["Tidak_Ada"] and not calls, f"T9: {out} {calls}"
    out = pro["handle"]("group_layers", {"group": "Baru", "layers": ["Sungai"]}, m)
    assert out["ok"] and calls == [("ensure", "Baru"), ("move", "Sungai", "BOTTOM")], f"T9 ok: {calls}"
    del calls[:]
    pro["arcpy"] = types.SimpleNamespace()
    m.addDataFromPath = lambda p: lyr("titik")
    out = pro["handle"]("add_layer", {"path": "C:/d/titik.shp", "group": "Uji"}, m)
    assert out["ok"] and calls[-1] == ("move", "titik", "TOP"), f"T7: {calls}"
    print("[OK] T7/T8/T9 live layers: exact names or group paths, duplicates refused, group all-or-nothing, add on top")


def check_t1_t2_pro_style_and_geojson():
    """T1: in single-symbol mode the Pro bridge gives points `marker` and `size`, lines
    `width`, polygons the outline. T2: `add` refuses .geojson with a clear message."""
    import types

    rel = "scripts/arcgis_pro_live_bridge.py"
    tree = ast.parse(open(os.path.join(ROOT, rel), "r", encoding="utf-8").read())
    keep = [n for n in tree.body if (isinstance(n, ast.FunctionDef) and n.name in (
        "_parse_hex", "_style_class_symbol", "_apply_blend")) or (isinstance(n, ast.Assign) and any(
        getattr(t, "id", "") in ("PRO_MARKERS", "BLEND_MODES") for t in n.targets))]
    ns = {}
    exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)

    class Symbol:
        def __init__(self):
            self.size, self.outlineWidth, self.gallery = 99.0, 0.7, None

        def applySymbolFromGallery(self, name):
            self.gallery, self.size, self.color = name, 4.0, None

    def style(shape, req):
        sym = types.SimpleNamespace(renderer=types.SimpleNamespace(symbol=Symbol()),
                                    updateRenderer=lambda name: None)
        lyr = types.SimpleNamespace(name="L", isFeatureLayer=True, isRasterLayer=False, symbology=sym)
        ns.update({"_find_layer": lambda *a: lyr, "_shape_type": lambda l: shape})
        base = {"layer": "L", "width": 1.4, "size": 7.0, "outline_width": 0.0, "marker": "circle"}
        base.update(req)
        out = ns["handle"]("style_layer", base)
        return out, sym.renderer.symbol

    body = _handler_block(rel, '    if action == "style_layer":') + _handler_block(
        rel, '    if action == "add_layer":')
    exec("def handle(action, req, m=None):\n" + body + "\n    return None\n", ns)

    out, s = style("Point", {"size": 12.0, "marker": "square", "color": "#ff0000"})
    assert out["ok"] and s.size == 12.0 and s.gallery == "Square 1", f"T1 point: {vars(s)}"
    assert s.color == {"RGB": [255, 0, 0, 100]}, f"T1 point colour after gallery: {s.color}"
    _, s = style("Polyline", {"width": 2.5})
    assert s.size == 2.5 and s.gallery is None, f"T1 line: {vars(s)}"
    _, s = style("Polygon", {"outline_width": 1.2, "outline_color": "#000000"})
    assert s.outlineWidth == 1.2 and s.outlineColor == {"RGB": [0, 0, 0, 100]}, f"T1 polygon: {vars(s)}"
    try:
        style("Point", {"marker": "star"})
        raise AssertionError("T1: unknown marker accepted")
    except ValueError as e:
        assert "star" in str(e), e

    out = ns["handle"]("add_layer", {"path": "C:/data/titik.GeoJSON"})
    assert not out["ok"] and "GeoJSON" in out["error"] and "gp convert" in out["error"], f"T2: {out}"
    print("[OK] T1/T2 Pro bridge: point marker/size, line width, polygon outline; .geojson refused")


def check_t4_t5_live_checks():
    """T4: a definition query is tried before it reaches the layer; a bad one is refused and
    the layer keeps its query. T5: tool-usage refuses a tool ArcPy does not list."""
    import types

    class Cursor:
        def __init__(self, src, fields, where):
            if "NOPE" in where:
                raise RuntimeError("An invalid SQL statement was used.")
        def __enter__(self):
            return iter([])
        def __exit__(self, *a):
            return False

    arcpy = types.SimpleNamespace(
        da=types.SimpleNamespace(SearchCursor=Cursor),
        ListTools=lambda pat: ["Buffer_analysis"] if pat.lower() == "buffer_analysis" else [],
        Usage=lambda tool: "Buffer_analysis(in_features, ...)")
    cases = (("scripts/arcgis_pro_live_bridge.py", '    if action in ("set_definition_query"'),
             ("addin/arcmap/Install/geokit_addin.py", '    if action == "set_definition_query":'))
    for rel, start in cases:
        lyr = types.SimpleNamespace(name="Jalan", dataSource="C:/x.gdb/Jalan", definitionQuery="KELAS = 1",
                                    supports=lambda prop: True)
        ns = {"arcpy": arcpy, "_find_layer": lambda *a: lyr, "_force_refresh": lambda: None}
        body = _handler_block(rel, start) + _handler_block(rel, '    if action == "tool_usage":')
        exec("def handle(action, req, m=None, mxd=None, df=None):\n" + body + "\n    return None\n", ns)
        bad = ns["handle"]("set_definition_query", {"layer": "Jalan", "where": "NOPE = 1"})
        assert not bad["ok"] and "Invalid definition query" in bad["error"], f"{rel}: {bad}"
        assert lyr.definitionQuery == "KELAS = 1", f"{rel}: bad query reached the layer"
        good = ns["handle"]("set_definition_query", {"layer": "Jalan", "where": "KELAS = 2"})
        assert good["ok"] and lyr.definitionQuery == "KELAS = 2", f"{rel}: {good}"
        cleared = ns["handle"]("set_definition_query", {"layer": "Jalan", "where": ""})
        assert cleared["ok"] and lyr.definitionQuery == "", f"{rel}: {cleared}"
        unknown = ns["handle"]("tool_usage", {"tool": "Bufer_analysis"})
        assert not unknown["ok"] and "Unknown ArcPy tool" in unknown["error"], f"{rel}: {unknown}"
        known = ns["handle"]("tool_usage", {"tool": "buffer_analysis"})
        assert known["ok"] and known["usage"].startswith("Buffer"), f"{rel}: {known}"
    print("[OK] T4/T5 live checks: bad definition query refused, layer untouched; unknown tool refused")


def check_s8_exclusive_bind():
    """S8: every listener binds its port exclusively, so no other process can take it."""
    import socket

    rels = (
        "addin/arcmap/Install/geokit_addin.py",
        "scripts/arcgis_pro_live_bridge.py",
        PRO_RUNNER,
        "scripts/arcmap_runner.py",
    )
    for rel in rels:
        src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
        assert "socket.SO_REUSEADDR" not in src, f"{rel}: SO_REUSEADDR lets another process bind the port"
        bind_at = src.index(".bind((")
        assert "_exclusive_addr(srv)" in src[src.rindex("\n\n", 0, bind_at) : bind_at], (
            f"{rel}: _exclusive_addr(srv) must come right before bind()"
        )
        s = src.index("def _exclusive_addr(")
        ns = {}
        exec(src[s : src.index("def _ensure_local_token(", s)], ns)
        if not hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            continue  # Windows-only option; the behaviour check needs Windows
        first = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        ns["_exclusive_addr"](first)
        first.bind(("127.0.0.1", 0))
        first.listen(1)
        port = first.getsockname()[1]
        rival = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        rival.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            rival.bind(("127.0.0.1", port))
            raise AssertionError(f"{rel}: another socket bound the exclusive port {port}")
        except OSError:
            pass
        finally:
            rival.close()
        first.close()
        again = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        ns["_exclusive_addr"](again)
        again.bind(("127.0.0.1", port))  # a restart can bind the port again at once
        again.close()
    print("[OK] S8 exclusive bind on the add-in, Pro bridge and both daemons")


def check_n2_gp_arg_absolutize_rules():
    """N2: real files with spaces/()/+ are absolutized; expressions, dates and keywords are not."""
    import tempfile

    for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
        src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
        s = src.index("_GP_PATH_EXTS =")
        e = src.index("def cmd_gp_run(", s)
        ns = {"os": os, "basestring": str}
        exec(src[s:e], ns)
        absol = ns["_maybe_absolutize_gp_arg"]
        with tempfile.TemporaryDirectory() as tmp:
            os.makedirs(os.path.join(tmp, "sub (1)"))
            open(os.path.join(tmp, "sub (1)", "f.xyz"), "w").close()
            os.makedirs(os.path.join(tmp, "hasil"))
            open(os.path.join(tmp, "data"), "w").close()

            def under(p):
                return os.path.normcase(os.path.normpath(os.path.join(tmp, p)))

            for arg in ("roads (1).shp", "a+b.shp", os.path.join("sub (1)", "f.xyz"),
                        "outputs\\roads_buf", "hasil/klip_desa", "./out", "proyek.gdb\\batas"):
                got = absol(arg, tmp)
                assert os.path.normcase(got) == under(arg), f"{rel}: {arg!r} should be a path, got {got!r}"
            for arg in ("POP/AREA", "ALL/NONE", "12/25/2020 10:30:00", "1/1/2020", "[POP]/[AREA]",
                        "!POP! / !AREA!", "NAME = 'A/B'", "data", ".", "10 Meters", "-x/y"):
                assert absol(arg, tmp) == arg, f"{rel}: {arg!r} must stay as-is, got {absol(arg, tmp)!r}"
    print("[OK] N2 gp run arg rules: real paths absolutized, expressions/dates/keywords untouched (Pro + ArcMap)")


def check_pro_layer_fields_off_main_thread():
    """Pro bridge requests run on worker threads, where arcpy.ListFields(<Layer>) raises
    OSError('"name" does not exist') (seen live on Pro 3.4: layer-info failed for every feature
    layer). Fields must come from the layer's data source there."""
    import importlib.util
    import types

    pro_path = os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py")
    pro_src = open(pro_path, "r", encoding="utf-8").read()
    class _Field:
        def __init__(self, name, ftype):
            self.name, self.type = name, ftype

    class _Layer:
        name = "desa"
        longName = "01 Batas\\desa"
        visible = True
        isFeatureLayer = True
        isRasterLayer = False
        isGroupLayer = False
        dataSource = "C:/data/desa.shp"

        def supports(self, prop):
            return prop == "DATASOURCE"

    lyr = _Layer()

    def list_fields(target):
        if not isinstance(target, str):
            raise OSError('"%s" does not exist' % target.name)
        return [_Field("FID", "OID"), _Field("Shape", "Geometry"), _Field("NAMOBJ", "String")]

    fake_map = types.SimpleNamespace(name="Map", listLayers=lambda: [lyr])
    fake_aprx = types.SimpleNamespace(activeMap=fake_map, listMaps=lambda: [fake_map])
    stub_arcpy = types.ModuleType("arcpy")
    stub_arcpy.mp = types.SimpleNamespace(ArcGISProject=lambda _s: fake_aprx)
    stub_arcpy.ListFields = list_fields
    stub_arcpy.Describe = lambda _t: types.SimpleNamespace(shapeType="Polygon")
    stub_arcpy.management = types.SimpleNamespace(GetCount=lambda _t: ["3"])

    old_arcpy = sys.modules.get("arcpy")
    sys.modules["arcpy"] = stub_arcpy
    try:
        spec = importlib.util.spec_from_file_location("gk_pro_bridge_fields", pro_path)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        for name in ("desa", "01 Batas\\desa"):
            r = mod._handle_request({"action": "layer_info", "layer": name})
            assert r.get("ok"), "layer_info(%s) failed: %s" % (name, r)
            assert r["fields"] == [{"name": "NAMOBJ", "type": "String"}], r
            assert r["feature_count"] == 3 and r["shape_type"] == "Polygon", r
    finally:
        if old_arcpy is not None:
            sys.modules["arcpy"] = old_arcpy
        else:
            sys.modules.pop("arcpy", None)
    # atlas_export lists fields the same way: only the _layer_fields() fallback (a layer without
    # a data source) may call ListFields on a layer object.
    helper = pro_src.split("def _layer_fields(", 1)[1].split("\ndef ", 1)[0]
    assert pro_src.count("arcpy.ListFields(lyr)") == helper.count("arcpy.ListFields(lyr)") == 1, (
        "Pro bridge calls arcpy.ListFields(lyr) outside _layer_fields()"
    )
    print("[OK] Pro bridge reads layer fields from the data source (worker-thread safe)")


def check_bridge_version_parity():
    """ArcMap add-in and Pro bridge report the geokit version on ping (version-mismatch warning)."""
    cargo = open(os.path.join(ROOT, "Cargo.toml"), "r", encoding="utf-8").read()
    want = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M).group(1)
    cfg = open(os.path.join(ROOT, "addin/arcmap/config.xml"), "r", encoding="utf-8").read()
    got = re.search(r"<Version>([^<]+)</Version>", cfg).group(1)
    assert got == want, f"addin/arcmap/config.xml <Version> {got} != Cargo.toml {want}"
    for rel in ("addin/arcmap/Install/geokit_addin.py", "scripts/arcgis_pro_live_bridge.py"):
        src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
        m = re.search(r'^BRIDGE_VERSION = "([^"]+)"', src, re.M)
        assert m and m.group(1) == want, f"{rel}: BRIDGE_VERSION must be {want!r}"
        ping = src[src.index('if action == "ping":') :]
        ping = ping[: ping.index("}")]
        assert '"bridge_version": BRIDGE_VERSION' in ping, f"{rel}: ping must return bridge_version"
    print(f"[OK] Bridge version parity: Cargo.toml == config.xml == add-in == Pro bridge ({want})")


def check_pro_unique_style_line_width_and_class_order():
    """Pro bridge unique/graduated styles: polyline width comes from `width` (an outline width
    of 0 made every line invisible), polygons keep `outline_width`, and `classes` sets the
    order the colors are given in."""
    import importlib.util
    import types

    class _Sym:
        """Records what the bridge sets; a line symbol has no outline of its own."""

        def __init__(self, shape):
            self.shape = shape
            self.set = {}

        def __setattr__(self, key, value):
            if key in ("shape", "set"):
                object.__setattr__(self, key, value)
            else:
                self.set[key] = value

    def _item(label, shape):
        return types.SimpleNamespace(label=label, values=[[label]], symbol=_Sym(shape))

    def _layer(name, shape, labels):
        items = [_item(lbl, shape) for lbl in labels]
        brks = [types.SimpleNamespace(symbol=_Sym(shape)) for _ in range(2)]
        renderer = types.SimpleNamespace(groups=[types.SimpleNamespace(items=items)], classBreaks=brks)
        sym = types.SimpleNamespace(renderer=renderer, updateRenderer=lambda _r: None)
        lyr = types.SimpleNamespace(name=name, longName=name, isFeatureLayer=True, isRasterLayer=False,
                                    symbology=sym, shape=shape, supports=lambda _p: False)
        return lyr, items, brks

    line, line_items, line_brks = _layer("transek", "Polyline", ["Abrasi", "Akresi", "Stabil"])
    poly, poly_items, _ = _layer("kelas", "Polygon", ["Rendah", "Tinggi"])
    fake_map = types.SimpleNamespace(listLayers=lambda: [line, poly])
    stub_arcpy = types.ModuleType("arcpy")
    stub_arcpy.mp = types.SimpleNamespace(
        ArcGISProject=lambda _s: types.SimpleNamespace(activeMap=fake_map, listMaps=lambda: [fake_map]))
    stub_arcpy.Describe = lambda lyr: types.SimpleNamespace(shapeType=lyr.shape)
    old_arcpy = sys.modules.get("arcpy")
    sys.modules["arcpy"] = stub_arcpy
    try:
        spec = importlib.util.spec_from_file_location(
            "gk_pro_bridge_style", os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py"))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        # What `geokit live style` sends: width 1.4 and outline_width 0 are always present.
        r = mod._handle_request({
            "action": "style_layer", "layer": "transek", "field": "KELAS", "mode": "unique",
            "classes": "Abrasi,Stabil,Akresi", "colors": "#D73027,#9E9E9E,#1A9850",
            "width": 1.6, "outline_width": 0.0,
        })
        assert r["ok"], r
        by_label = {it.label: it.symbol.set for it in line_items}
        for lbl, s in by_label.items():
            assert s.get("size") == 1.6, f"line width not applied to {lbl}: {s}"
            assert "outlineWidth" not in s, f"outline width set on line symbol {lbl} (draws it 0 pt wide): {s}"
        assert by_label["Abrasi"]["color"]["RGB"][:3] == [215, 48, 39], by_label
        assert by_label["Stabil"]["color"]["RGB"][:3] == [158, 158, 158], "classes order ignored: %s" % by_label
        assert by_label["Akresi"]["color"]["RGB"][:3] == [26, 152, 80], "classes order ignored: %s" % by_label

        r = mod._handle_request({"action": "style_layer", "layer": "transek", "field": "LRR_MYR",
                                 "mode": "graduated", "width": 2.0, "outline_width": 0.0})
        assert r["ok"], r
        for b in line_brks:
            assert b.symbol.set.get("size") == 2.0 and "outlineWidth" not in b.symbol.set, b.symbol.set

        r = mod._handle_request({"action": "style_layer", "layer": "kelas", "field": "KELAS", "mode": "unique",
                                 "width": 1.4, "outline_width": 0.5})
        assert r["ok"], r
        for it in poly_items:
            assert it.symbol.set.get("outlineWidth") == 0.5 and "size" not in it.symbol.set, it.symbol.set
    finally:
        if old_arcpy is not None:
            sys.modules["arcpy"] = old_arcpy
        else:
            sys.modules.pop("arcpy", None)
    print("[OK] Pro bridge unique/graduated styles: line width, polygon outline, classes order")


def check_pro_live_ui_fixes():
    """Pro bridge live UI: an empty layer name matches nothing, clear-selection refuses a misspelt
    layer and clears every feature layer without one, labels get font size and halo through CIM,
    symbology keeps the labels on, and run-gp swaps a layer name for its data source (refusing a
    filtered layer) and adds only new dataset outputs to the map."""
    import importlib.util
    import types

    calls = {"clear": [], "gp": []}

    def _label_cim():
        sym = types.SimpleNamespace(height=10.0, haloSize=1.0, haloSymbol=None)
        return types.SimpleNamespace(labelVisibility=False,
                                     labelClasses=[types.SimpleNamespace(textSymbol=types.SimpleNamespace(symbol=sym))])

    def _layer(name, source, feature=True, defq="", selected=None):
        lyr = types.SimpleNamespace(name=name, longName=name, isFeatureLayer=feature, isRasterLayer=False,
                                    dataSource=source, definitionQuery=defq, showLabels=False)
        lyr.cim = _label_cim()
        lyr.supports = lambda prop: True
        lyr.getSelectionSet = lambda: selected
        lyr.getDefinition = lambda _v: lyr.cim
        lyr.setDefinition = lambda c: setattr(lyr, "cim", c)
        lyr.listLabelClasses = lambda: [types.SimpleNamespace(expression="")]
        return lyr

    basemap = _layer("World Imagery", "https://example.invalid/MapServer", feature=False)
    desa = _layer("desa4", r"C:\data\desa4.shp")
    rusak = _layer("rusak", r"C:\data\rusak.shp")
    filtered = _layer("desa_f", r"C:\data\desa4.shp", defq="VAL > 2")
    picked = _layer("desa_s", r"C:\data\desa4.shp", selected={1, 2})
    added = []
    fake_map = types.SimpleNamespace(
        name="Map3", listLayers=lambda: [basemap, desa, rusak, filtered, picked],
        addDataFromPath=lambda p: added.append(p) or types.SimpleNamespace(name=os.path.basename(p)))
    existing = {os.path.normcase(r"C:\data\desa4.shp")}

    def _select(lyr, how, where=None):
        if lyr is rusak:
            raise RuntimeError("ERROR 000840")
        calls["clear"].append(lyr.name)

    def _apply_sym(lyr, _src):
        lyr.cim = _label_cim()  # what Pro does: label classes reset and labels off

    def _buffer(*args):
        calls["gp"].append(args)
        existing.add(os.path.normcase(args[1]))
        return types.SimpleNamespace(outputCount=1, getOutput=lambda i: args[1])

    def _add_field(*args):
        return types.SimpleNamespace(outputCount=1, getOutput=lambda i: args[0])

    stub = types.ModuleType("arcpy")
    stub.mp = types.SimpleNamespace(ArcGISProject=lambda _s: types.SimpleNamespace(activeMap=fake_map, listMaps=lambda: [fake_map]))
    stub.management = types.SimpleNamespace(SelectLayerByAttribute=_select, ApplySymbologyFromLayer=_apply_sym)
    stub.cim = types.SimpleNamespace(CreateCIMObjectFromClassName=lambda cls, _v: types.SimpleNamespace(cls=cls))
    stub.env = types.SimpleNamespace(overwriteOutput=False)
    stub.Exists = lambda p: os.path.normcase(str(p)) in existing
    stub.CheckExtension = lambda _e: "Unavailable"
    stub.Buffer_analysis = _buffer
    stub.AddField_management = _add_field
    old_arcpy = sys.modules.get("arcpy")
    sys.modules["arcpy"] = stub
    try:
        spec = importlib.util.spec_from_file_location(
            "gk_pro_bridge_live_ui", os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py"))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        assert mod._find_layer(fake_map, "") is None, "empty name must not match the first layer"

        r = mod._handle_request({"action": "clear_selection", "layer": "salah_ketik"})
        assert not r["ok"] and "Layer not found" in r["error"] and not calls["clear"], r
        r = mod._handle_request({"action": "clear_selection", "layer": None})
        assert r["ok"] and r["cleared"] == ["desa4", "desa_f", "desa_s"], r
        assert len(r["skipped"]) == 1 and r["skipped"][0].startswith("rusak"), r

        r = mod._handle_request({"action": "set_labels", "layer": "desa4", "show": True, "field": "NAMA",
                                 "halo": True, "font_size": 10})
        ts = desa.cim.labelClasses[0].textSymbol.symbol
        assert r["ok"] and ts.height == 10.0 and ts.haloSize == mod.LABEL_HALO_SIZE_PT, (r, ts)
        fill = ts.haloSymbol.symbolLayers[0]
        assert fill.cls == "CIMSolidFill" and fill.color.values == [255, 255, 255, 100], fill
        mod._handle_request({"action": "set_labels", "layer": "desa4", "show": True, "halo": False, "font_size": 9})
        assert desa.cim.labelClasses[0].textSymbol.symbol.haloSymbol is None, "--halo false must remove the halo"

        mod._handle_request({"action": "set_labels", "layer": "desa4", "show": True, "halo": True, "font_size": 12})
        desa.cim.labelVisibility = True
        r = mod._handle_request({"action": "apply_symbology", "layer": "desa4", "lyr_file": r"C:\data\k.lyrx"})
        ts = desa.cim.labelClasses[0].textSymbol.symbol
        assert r["ok"] and desa.cim.labelVisibility is True, "symbology turned labels off"
        assert ts.height == 12 and ts.haloSymbol is not None, "symbology reset the label text symbol: %s" % ts

        out = r"C:\data\buf.shp"
        r = mod._handle_request({"action": "run_gp", "tool": "Buffer_analysis", "args": ["desa4", out, "100 Meters"]})
        assert r["ok"] and calls["gp"][-1][0] == r"C:\data\desa4.shp", (r, calls["gp"])
        assert r["layers_resolved"] == {"desa4": r"C:\data\desa4.shp"} and r["added"] == ["buf.shp"], r
        r = mod._handle_request({"action": "run_gp", "tool": "AddField_management", "args": ["desa4", "LUAS", "DOUBLE"]})
        assert r["ok"] and r["added"] == [], "an output that existed before the run was added again: %s" % r
        for name in ("desa_f", "desa_s"):
            r = mod._handle_request({"action": "run_gp", "tool": "Buffer_analysis", "args": [name, out, "1 Meters"]})
            assert not r["ok"] and "would read every feature" in r["error"], r
        assert len(calls["gp"]) == 1, "a refused layer still ran the tool"
    finally:
        if old_arcpy is not None:
            sys.modules["arcpy"] = old_arcpy
        else:
            sys.modules.pop("arcpy", None)
    print("[OK] Pro bridge live UI: clear-selection, labels, symbology, run-gp layer names and outputs")


def check_pro_toolbox_start_reloads_bridge():
    """`Start GeoKit Live Bridge` must run the bridge file now on disk: after
    `install-pro-bridge`, a Stop -> Start in the same ArcGIS Pro session kept the old code.
    The old server is stopped before the reload, so its port is free again."""
    import tempfile
    import types

    src = open(os.path.join(ROOT, "src", "commands", "live.rs"), "r", encoding="utf-8").read()
    start = src.index('let pyt_content = r#"') + len('let pyt_content = r#"')
    pyt_src = src[start:src.index('"#;', start)]

    bridge_v = """
VERSION = {v}
EVENTS = __import__("sys").modules["gk_events"]
_SERVER = None
def start_bridge(port=9877):
    global _SERVER
    _SERVER = ("v{v}", port)
    EVENTS.append(("start", VERSION, port))
def stop_bridge():
    global _SERVER
    if _SERVER is not None:
        EVENTS.append(("stop", VERSION))
    _SERVER = None
"""

    class _Param:
        def __init__(self, value=None, **_kw):
            self.value = value

    events = []
    stub_arcpy = types.ModuleType("arcpy")
    stub_arcpy.Parameter = _Param
    saved = {k: sys.modules.get(k) for k in ("arcpy", "geokit_pro_bridge", "gk_events")}
    sys.modules["arcpy"] = stub_arcpy
    sys.modules["gk_events"] = events
    sys.modules.pop("geokit_pro_bridge", None)
    with tempfile.TemporaryDirectory() as tmp:
        bridge_path = os.path.join(tmp, "geokit_pro_bridge.py")
        pyt_path = os.path.join(tmp, "GeoKit_Live_Bridge.pyt")
        with open(pyt_path, "w", encoding="utf-8") as f:
            f.write(pyt_src)
        old_path = list(sys.path)
        try:
            def write_bridge(v):
                with open(bridge_path, "w", encoding="utf-8") as f:
                    f.write(bridge_v.format(v=v))
                # A new mtime and no stale bytecode, as after a real reinstall.
                os.utime(bridge_path, (1_000_000 + v, 1_000_000 + v))
                cache = os.path.join(tmp, "__pycache__")
                if os.path.isdir(cache):
                    for name in os.listdir(cache):
                        os.remove(os.path.join(cache, name))

            ns = {"__file__": pyt_path, "__name__": "gk_pyt"}
            exec(compile(pyt_src, pyt_path, "exec"), ns)
            msgs = types.SimpleNamespace(addMessage=lambda _m: None)

            write_bridge(1)
            ns["StartGeoKitBridge"]().execute([_Param(9878)], msgs)
            assert events == [("start", 1, 9878)], events

            write_bridge(2)  # install-pro-bridge while Pro keeps running
            ns["StopGeoKitBridge"]().execute([], msgs)
            ns["StartGeoKitBridge"]().execute([_Param(9878)], msgs)
            assert events[1:] == [("stop", 1), ("start", 2, 9878)], \
                "Start did not load the reinstalled bridge: %s" % events

            # Start while running: the old server is stopped before the new code starts.
            write_bridge(3)
            ns["StartGeoKitBridge"]().execute([_Param(None)], msgs)
            assert events[3:] == [("stop", 2), ("start", 3, 9877)], events
            assert sys.modules["geokit_pro_bridge"].VERSION == 3

            # Restart: listed in the toolbox, and does what Start does.
            assert ns["RestartGeoKitBridge"] in ns["Toolbox"]().tools
            assert ns["RestartGeoKitBridge"]().label == "Restart GeoKit Live Bridge"
            write_bridge(4)
            ns["RestartGeoKitBridge"]().execute([_Param(None)], msgs)
            assert events[5:] == [("stop", 3), ("start", 4, 9877)], "Restart did not reload the bridge: %s" % events
        finally:
            sys.path[:] = old_path
            for k, v in saved.items():
                if v is not None:
                    sys.modules[k] = v
                else:
                    sys.modules.pop(k, None)
    print("[OK] Pro toolbox Start reloads the installed bridge and frees the old port first")


def check_pro_sni_layout_specs():
    """RBI (SNI 6502) and KLHK (Perdirjen PKTL P.6/2017) numbers and page geometry."""
    import importlib.util

    def load(name, rel):
        spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, "scripts", rel))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod

    sp = load("gk_sni_specs", "arcgis_pro_layout_sni_specs.py")
    # The SNI values as written (Docs/GEOKIT_RISET_SNI_RBI_GEOLOGI_HASIL.md).
    assert sp.rbi_spec(25000)["tick_m"] == 1000 and sp.rbi_spec(25000)["label_m"] == 5000
    assert sp.rbi_spec(250000)["tick_m"] == 10000 and sp.rbi_spec(250000)["label_m"] == 50000
    assert sp.rbi_spec(10000)["tick_m"] == 200 and sp.rbi_spec(10000)["page"] == (59.5, 54.5)
    assert [sp.rbi_spec(k)["graticule_s"] for k in (10000, 25000, 50000, 250000)] == [600, 30, 60, 600]
    assert [sp.rbi_spec(k)["contour_m"] for k in (10000, 25000, 50000, 250000)] == [5.0, 12.5, 25.0, 100.0]
    for bad in (100000, 0, None):
        try:
            sp.rbi_spec(bad)
            raise AssertionError("RBI scale %r must be refused" % bad)
        except ValueError as exc:
            assert "SNI 6502" in str(exc)
    k = sp.klhk_spec(100000)
    assert k["format"] == "50k" and k["graticule_s"] == 600, k
    assert sp.klhk_spec(250000)["face"] == (66.65, 44.49) and sp.klhk_spec(25000)["graticule_s"] == 150

    # RBI: the Lampiran D boxes stay on the page, the column right of the face, the row below it.
    g = sp.rbi_geometry((82.5, 52.5))
    fx1, fy1, fx2, fy2 = g["face"]
    assert abs(fx1 - 1.2) < 1e-9 and abs(fy2 - (52.5 - 1.2)) < 1e-9
    for key, (x1, y1, x2, y2) in g["items"].items():
        assert 0 < x1 < x2 <= 82.5 and 0 < y1 < y2 <= 52.5, (key, x1, y1, x2, y2)
    assert all(g["items"][i][0] > fx2 for i in (1, "2", "3", 4, 5, 6, 7, 8, 9, 10))
    assert all(g["items"][i][3] < fy1 for i in (11, 12, 13, 14, 15, 16))
    assert g["items"][1][3] > g["items"][10][3], "item 1 is at the top of the column"
    assert abs(sp.rbi_geometry((29.7, 21.0))["s"] - 1.0) < 1e-9

    # KLHK Tabel 3: face, 1 cm gap and 16.5 cm panel, centred; Gambar 11 adds a 15 cm row.
    g = sp.klhk_geometry(sp.klhk_spec(50000), "sni", False)
    fx1, fy1, fx2, fy2 = g["face"]
    px1, py1, px2, py2 = g["panel"]
    assert g["page"] == (80.0, 60.0) and g["factor"] == 1.0
    assert abs((fx2 - fx1) - 55.6) < 1e-9 and abs((fy2 - fy1) - 55.6) < 1e-9
    assert abs((px1 - fx2) - 1.0) < 1e-9 and abs((px2 - px1) - 16.5) < 1e-9
    assert abs(fx1 - (80.0 - px2)) < 1e-9 and abs(fy1 - (60.0 - fy2)) < 1e-9, "centred"
    assert g["signature_row"] is None and abs(g["items"][16][1] - py1) < 1e-9
    g = sp.klhk_geometry(sp.klhk_spec(250000), "sni", True)
    assert g["page"] == (90.0, 66.0) and abs(g["signature_row"][3] - (g["face"][1] - 1.0)) < 1e-9
    g = sp.klhk_geometry(sp.klhk_spec(50000), "a3", False)
    assert abs(g["factor"] - min(42.0 / 80.0, 29.7 / 60.0)) < 1e-9 and g["page"] == (42.0, 29.7)
    assert sp.snap_scale(50000 / g["factor"]) == 125000
    try:
        sp.page_size("a5", (1, 1))
        raise AssertionError("unknown paper must be refused")
    except ValueError:
        pass

    # Perdirjen p. 24 area decimals; convergence; texts.
    assert sp.area_text(1234.4) == "1.234 ha" and sp.area_text(500) == "500 ha"
    assert sp.area_text(123.456) == "123,46 ha" and sp.area_text(12.3456) == "12,346 ha"
    assert sp.area_text(49.9996) == "50,000 ha"  # below 50 keeps 3 decimals even when it rounds up
    assert abs(sp.grid_convergence_deg(111.0, 0.0, 111.0)) < 1e-12
    assert abs(sp.grid_convergence_deg(112.0, -7.0, 111.0) - (-0.12188)) < 1e-4
    assert sp.dms_text(-0.12188) == "0°07'19\" B" and sp.dms_text(0.5) == "0°30'00\" T"
    assert sp.interval_text(150) == "2'30\"" and sp.interval_text(1200) == "20'"
    assert sp.interval_text(30) == '30"' and sp.interval_text(15) == '15"'
    assert sp.contour_text(12.5) == "12,5 m" and sp.utm_wkid(110.4, -7.0) == 32749

    sni = load("gk_sni_layout", "arcgis_pro_layout_sni.py")
    bridge = open(os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py"), encoding="utf-8").read()
    geo = load("gk_geologi_layout", "arcgis_pro_layout_geologi.py")
    prefixes = [sni.LAYOUT_PREFIX[k] for k in ("rbi", "klhk")] + [geo.LAYOUT_PREFIX]
    want = "SNI_LAYOUT_PREFIXES = (%s)" % ", ".join('"%s - "' % p for p in prefixes)
    assert want in bridge, "bridge RBI/KLHK/Geologi prefixes drifted"
    assert geo.INSET.startswith(geo.LAYOUT_PREFIX + " - ")
    assert geo.TITLES[4] == ("KORELASI SATUAN PETA", "CORRELATION MAP UNITS"), "SNI Gambar 7 wording"
    assert set(geo.TITLES) | {2, 3, 13} == set(sp.GEOLOGI_ITEMS), "every Gambar 7 item has a title"

    # SNI 13-4691-1998: 2.7 grid intervals, 2.5.2 paper, Gambar 7 boxes on a portrait page.
    assert [sp.geologi_spec(k)["grid_s"] for k in (25000, 50000, 100000, 250000)] == [15, 30, 60, 60]
    assert all(v["label_s"] % v["grid_s"] == 0 for v in sp.GEOLOGI_SPECS.values()), "labels on grid lines"
    for bad in (10000, 500000):
        try:
            sp.geologi_spec(bad)
            raise AssertionError("geological scale %r must be refused" % bad)
        except ValueError as exc:
            assert "SNI 13-4691-1998" in str(exc)
    g = sp.geologi_geometry("sni")
    assert g["page"] == (65.0, 100.0)
    fx1, fy1, fx2, fy2 = g["face"]
    for key, (x1, y1, x2, y2) in g["items"].items():
        assert 0 < x1 < x2 < 65.0 and 0 < y1 < y2 < 100.0, (key, x1, y1, x2, y2)
        overlap = x1 < fx2 and x2 > fx1 and y1 < fy2 and y2 > fy1
        assert not overlap, "item %s overlaps the map face" % key
    assert all(g["items"][i][0] > fx2 for i in (4, 5, 6)), "legend column right of the face"
    assert all(g["items"][i][3] < fy1 for i in (7, 8, 9, 10, 11, 12, 13, 14)), "rows under the face"
    assert sp.geologi_geometry("a3")["page"] == (29.7, 42.0), "A sizes turn upright"
    assert sni._north_text(None, None).count("(diisi manual)") == 1
    live = open(os.path.join(ROOT, "src", "commands", "live.rs"), encoding="utf-8").read()
    for f in ("geokit_pro_layout_sni.py", "geokit_pro_layout_sni_specs.py", "geokit_pro_layout_geologi.py",
              "geokit_pro_layout_figure.py"):
        assert '"%s"' % f in live, "install-pro-bridge must ship " + f
    assert "RBI_SCALES: [u32; 4] = [10_000, 25_000, 50_000, 250_000]" in live
    assert "KLHK_SCALES: [u32; 4] = [25_000, 50_000, 100_000, 250_000]" in live
    assert "GEOLOGI_SCALES: [u32; 4] = [25_000, 50_000, 100_000, 250_000]" in live
    print("[OK] Pro RBI/KLHK/Geologi layout specs (SNI 6502, Perdirjen P.6/2017, SNI 13-4691-1998)")


def check_pro_esri_layout_pure_helpers():
    """Esri templates come from the user's ArcGIS Pro install: never bundled, found by name."""
    import importlib.util

    spec = importlib.util.spec_from_file_location(
        "gk_pro_layout_esri", os.path.join(ROOT, "scripts", "arcgis_pro_layout_esri.py"))
    esri = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(esri)

    # Esri Master Agreement Attachment B: no .pagx in the repository.
    for dp, dn, fn in os.walk(ROOT):
        dn[:] = [d for d in dn if d not in (".git", "target")]
        bundled = [f for f in fn if f.lower().endswith(".pagx")]
        assert not bundled, "Esri template bundled in the repo: %s" % os.path.join(dp, bundled[0])

    install = os.path.join("C:", os.sep, "Pro")
    folders = esri.template_folders(install)
    assert folders == [os.path.join(install, "Resources", "LayoutTemplates", "en-US"),
                       os.path.join(install, "Resources", "ArcToolBox", "Templates", "ExportWebMapTemplates")]
    listing = {folders[0]: ["Title Bar A4 Landscape.pagx", "readme.txt"],
               folders[1]: ["A4 Portrait.pagx", "Title Bar A4 Landscape.pagx", "List.rptt"]}
    found = esri.available_templates(folders, listdir=lambda f: listing[f], isdir=lambda f: f in listing)
    assert sorted(found) == ["A4 Portrait", "Title Bar A4 Landscape"]
    assert found["Title Bar A4 Landscape"].startswith(folders[0]), "first folder must win a name clash"
    assert esri.find_template(found, "title bar a4 landscape.PAGX")[0] == "Title Bar A4 Landscape"
    try:
        esri.find_template(found, "A0 Landscape")
        raise AssertionError("an unknown template must not fall back to another one")
    except ValueError as exc:
        assert "A4 Portrait, Title Bar A4 Landscape" in str(exc), exc
    assert esri.available_templates([os.path.join(install, "missing")], isdir=lambda f: False) == {}

    name = esri.layout_name("Summary A4 Portrait", "Map - 3")
    assert name == "GeoKit Esri - Summary A4 Portrait - Map - 3"
    # Only fields the template has an element for are filled; the rest are reported.
    upd, skipped = esri.text_updates({"title": "PETA X", "author": "Satrio", "source": None},
                                     ["Map Title", "Service Layer Credits", "Year"])
    assert upd == [("Map Title", "PETA X")] and skipped == ["author"], (upd, skipped)
    upd, skipped = esri.text_updates({"title": "T", "author": "A", "source": "S"},
                                     ["Title", "Author", "Credits", "{Date}"])
    assert upd == [("Title", "T"), ("Author", "A"), ("Credits", "S")] and skipped == []
    assert esri.padded(0, 0, 100, 50) == (-8.0, -4.0, 108.0, 54.0)
    assert esri.union_extent([(0, 0, 1, 1), (-2, 0.5, 0.5, 3)]) == (-2, 0, 1, 3)
    assert esri.union_extent([]) is None

    bridge = open(os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py"), encoding="utf-8").read()
    assert 'ESRI_LAYOUT_PREFIX = "%s - "' % esri.LAYOUT_PREFIX in bridge, "bridge Esri prefix drifted"
    assert '"geokit_pro_layout_esri", "build_esri_layout"' in bridge
    live = open(os.path.join(ROOT, "src", "commands", "live.rs"), encoding="utf-8").read()
    assert '("geokit_pro_layout_esri.py", PRO_ESRI_LAYOUT_SCRIPT)' in live, "install-pro-bridge must ship the Esri importer"
    print("[OK] Pro Esri layout templates (from the Pro install, never bundled; found by name; text targets)")


def check_pro_perkabig_layout_pure_helpers():
    """The Pro PerKaBIG generator's arcpy-free half: page geometry, scales, texts, legend rules."""
    import importlib.util

    spec = importlib.util.spec_from_file_location(
        "gk_pro_layout", os.path.join(ROOT, "scripts", "arcgis_pro_layout_perkabig.py"))
    lay = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(lay)

    # Basemap credits go in the SUMBER DATA panel as Pro's layout dynamic text (the mapFrame
    # tag does not resolve); the layout name is an XML attribute, so it is escaped.
    assert lay.credits_text("GeoKit PerKaBIG - Demo") == (
        'Peta dasar: <dyn type="layout" name="GeoKit PerKaBIG - Demo" property="serviceLayerCredits"/>')
    assert 'name="A &amp; B &quot;x&quot; &lt;y&gt;"' in lay.credits_text('A & B "x" <y>')
    # Credits one line long (5 cm, 0.25 cm per line) fit a 8 cm x 0.6 cm box at full size;
    # 30 cm of credits (4-5 lines) do not, so the font shrinks until the wrapped lines fit.
    assert lay.credits_font_factor(5.0, 0.25, 8.0, 0.6) == 1.0
    # A single line that fits the width needs no wrap slack: no shrink for one line of room.
    assert lay.credits_font_factor(7.9, 0.25, 8.0, 0.27) == 1.0
    f = lay.credits_font_factor(30.0, 0.25, 8.0, 0.6)
    assert 0.6 <= f < 1.0
    assert -(-30.0 * f * 1.1 // 8.0) * 0.25 * f <= 0.6
    # Room for less than one line at the smallest factor: give the smallest, caller warns.
    assert lay.credits_font_factor(30.0, 0.25, 8.0, 0.05) == 0.6

    # Same A3 geometry as the ArcMap generator: 8 cm panel at s=1.414 on the right.
    g = lay.page_geometry("a3", "utm")
    assert g["page"] == (42.0, 29.7)
    px1, py1, px2, py2 = g["panel"]
    assert abs((px2 - px1) - 8.0 * 1.414) < 1e-9 and abs(px2 - (42.0 - 0.72 * 1.414)) < 1e-9
    nx1, _, nx2, _ = g["neat"]
    mx1, _, mx2, _ = g["map"]
    assert abs((mx1 - nx1) - 1.08 * 1.414) < 1e-9 and nx2 < px1
    assert lay.page_geometry("a3", "none")["map"] == g["neat"]
    # An unknown paper is refused, not silently drawn as A4.
    try:
        lay.page_geometry("bogus", "utm")
        raise AssertionError("unknown paper accepted")
    except ValueError as exc:
        assert "a4, a3, a2, a1 or a0" in str(exc)
    # Landscape: every panel section spans the whole panel width.
    assert g["x_info"] == g["x_legend"] == g["x_side"] == (px1, px2) and not g["portrait"]
    # A2 (owner decision 2026-12-04, GeoKit addition like A4/A3): 59.4 x 42.0 cm, factor 2.
    a2 = lay.page_geometry("a2", "utm")
    assert a2["page"] == (59.4, 42.0) and a2["s"] == 2.0
    assert lay.paper_label("a2", "landscape") == "A2 Landscape (59.4 x 42.0 cm)"
    assert lay.paper_label("a4", "portrait") == "A4 Portrait (21.0 x 29.7 cm)"
    # Portrait (owner decision 2026-12-04): map face on top, full width; the panel below in three
    # columns (info | legend | insets + source); every section inside its column and the panel.
    for paper in ("a4", "a2", "a0"):
        pg = lay.page_geometry(paper, "utm", "portrait")
        pw, ph = pg["page"]
        assert pw < ph and pg["portrait"]
        qx1, qy1, qx2, qy2 = pg["panel"]
        n1, ny1, n2, ny2 = pg["neat"]
        assert (n1, n2) == (qx1, qx2) and ny1 > qy2 and ny2 < ph
        cols = [pg["x_info"], pg["x_legend"], pg["x_side"]]
        assert cols[0][0] == qx1 and cols[2][1] == qx2
        assert all(abs(c[1] - d[0]) < 1e-9 for c, d in zip(cols, cols[1:]))
        low = lay.lower_sections(pg, True)
        assert qy1 <= low["org"][0] < low["org"][1] == low["projection"][0] < pg["north_scale"][0]
        assert pg["north_scale"][1] == pg["header"][0] and pg["header"][1] == qy2
        assert low["footer"] == (qy1, pg["insets"][0]) and pg["insets"][1] == qy2
        assert qy1 < low["legend"][0] < low["legend"][1] < qy2
        boxes = lay.inset_boxes(pg, True, True)
        assert all(pg["x_side"][0] < b[2][0] < b[2][2] < pg["x_side"][1] for b in boxes)
        # Without insets the source and note take the whole side column, from its top.
        assert lay.lower_sections(pg, False)["footer"] == (qy1, qy2)
        # The info column is narrower than the landscape panel: scale bar labels on divisions only.
        slot = (pg["x_info"][1] - pg["x_info"][0]) - 2.0 * pg["s"]
        assert lay.scalebar_label_frequency(slot, pg["s"]) == "Divisions"
    land = lay.page_geometry("a0", "utm")
    assert lay.scalebar_label_frequency((land["x_info"][1] - land["x_info"][0]) - 2.0 * land["s"],
                                        land["s"]) is None
    # Midpoint label crowding, measured in Pro: A0 1:5.000 (48 pt, 250 m, 10 cm bar) had "125" on
    # "250"; A3 1:2.500 (17 pt, 50 m, 4 cm) and A1 1:5.000 (33.9 pt, 250 m, 10 cm) read clearly.
    assert lay.scalebar_midpoint_crowded(10.0, 250.0, 48.0)
    assert not lay.scalebar_midpoint_crowded(4.0, 50.0, 17.0)
    assert not lay.scalebar_midpoint_crowded(10.0, 250.0, 33.9)
    assert not lay.scalebar_midpoint_crowded(0.0, 250.0, 48.0) and not lay.scalebar_midpoint_crowded(10.0, 250.0, None)
    assert lay.lower_sections(land, False)["footer"] == lay.lower_sections(land, True)["footer"]
    head_bot = g["header"][0]
    assert g["insets"][1] == g["north_scale"][0] < head_bot < py2

    # Two insets split the band side by side; one inset takes it alone; none -> nothing.
    both = lay.inset_boxes(g, True, True)
    assert [b[1] for b in both] == ["PETUNJUK LETAK PETA", "DIAGRAM LOKASI"]
    assert both[0][2][2] < both[1][2][0]
    assert len(lay.inset_boxes(g, False, True)) == 1 and lay.inset_boxes(g, False, False) == []

    assert lay.snap_scale(61234) == 75000 and lay.snap_scale(5000) == 5000
    assert lay.snap_scale(5e7) == lay.STD_SCALES[-1]
    assert lay.nice_grid_interval(75000) == 5000.0 and lay.nice_grid_interval(1e6) == 50000.0
    assert abs(lay.nice_dms_interval(75000) - 2.0 / 60.0) < 1e-12
    assert lay.scale_text(75000) == "SKALA 1 : 75.000"
    use_m, div, bar = lay.select_scalebar_division(75000, 6.0)
    assert not use_m and div == 1.0 and bar <= 6.0 * 0.78
    assert lay.wrap_text("PETA PERUBAHAN GARIS PANTAI", 26) == "PETA PERUBAHAN GARIS\nPANTAI"

    assert lay.projection_text("WGS_1984_UTM_Zone_49S", "D_WGS_1984", "utm") == [
        ("Proyeksi", "UTM Zona 49S"), ("Sistem Grid", "Grid UTM (Meter)"), ("Datum Horizontal", "WGS 1984")]
    # PerKaBIG 3/2016 Tabel 1-2: 1:2.500 is an official scale (village <= 10 km2 on A1/A0).
    assert lay.STD_SCALES[0] == 2500 and lay.snap_scale(2167) == 2500 and lay.snap_scale(2600) == 5000
    # A grid on a CRS that is not UTM is not called UTM (owner decision 2026-12-04).
    assert lay.is_utm("WGS_1984_UTM_Zone_49S") and not lay.is_utm("WGS_1984_Web_Mercator_Auxiliary_Sphere")
    assert lay.projection_text("WGS_1984_Web_Mercator_Auxiliary_Sphere", "D_WGS_1984", "utm")[1] == (
        "Sistem Grid", "Grid Proyeksi (Meter)")
    assert lay.projection_text("WGS_1984_Web_Mercator_Auxiliary_Sphere", "D_WGS_1984", "dual")[1] == (
        "Sistem Grid", "Grid Proyeksi & Gratikul Geografi")

    # Legend and scale bar sizes from the A4 style grow with the paper factor; unset values stay unset.
    class _Cim(object):
        pass
    o = _Cim()
    o.labelWidth, o.itemGap, o.patchGap = 72.0, 5.0, None
    lay.scale_props(o, ("labelWidth", "itemGap", "patchGap", "missing"), 4.0)
    assert (o.labelWidth, o.itemGap, o.patchGap) == (288.0, 20.0, None) and not hasattr(o, "missing")

    # Extent fitting keeps the center and only grows to the frame's aspect.
    ext = lay.fit_extent_to_frame((0.0, 0.0, 100.0, 100.0), 20.0, 10.0)
    assert ext == (-50.0, 0.0, 150.0, 100.0)

    # Legend: categorized layers show their name over the classes; a single symbol shows one row.
    assert lay.legend_item_style("UniqueValueRenderer") == (True, True)
    assert lay.legend_item_style("GraduatedColorsRenderer") == (True, True)
    assert lay.legend_item_style("SimpleRenderer") == (False, True)
    # The bridge finds the main map of a GeoKit PerKaBIG layout view by this name prefix.
    bridge = open(os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py"), encoding="utf-8").read()
    assert 'PERKABIG_LAYOUT_PREFIX = "%s - "' % lay.LAYOUT_PREFIX in bridge, "bridge PerKaBIG prefix drifted"

    # Text sizes (owner decision D1, 2026-12-09): Tabel D-1 on A1/A0, never the paper factor.
    assert lay.text_pt("lbl_judul", 11.0, "a1") == 18.0 and lay.text_pt("lbl_judul", 11.0, "a0") == 36.0
    assert lay.text_pt("lbl_hak_cipta", 5.9, "a0") == 9.0 and lay.text_pt("skala_batang", 10.0, "a1") == 7.0
    # A4-A2: A4 size times the paper factor, capped at the A1 size.
    assert lay.text_pt("skala_angka", 9.6, "a4") == 9.6
    # The basemap credits line is part of no. 14 Sumber Data, so it sizes like the source lines.
    assert lay.text_pt("lbl_sumber_peta_dasar", 6.1, "a1") == lay.text_pt("lbl_sumber_riwayat", 6.1, "a1") == 9.0
    assert lay.text_pt("lbl_sumber_peta_dasar", 6.1, "a0") == 18.0
    assert abs(lay.text_pt("lbl_nama_wilayah", 12.6, "a3") - 12.6 * 1.414) < 1e-9
    assert lay.text_pt("skala_angka", 9.6, "a3") == 13.0 and lay.text_pt("lbl_proyeksi", 7.2, "a4") == 7.0
    # Texts outside Tabel D-1 keep the paper factor everywhere.
    assert abs(lay.text_pt("lbl_subjudul", 7.2, "a1") - 7.2 * 2.828) < 1e-9
    # The generator's sizes are the ones `geokit qa --profile perkabig` checks.
    rs = open(os.path.join(ROOT, "src", "commands", "qa_profiles.rs"), encoding="utf-8").read()
    audit = {}
    for names, a1, a0 in re.findall(r'names: &\[([^\]]*)\],\s*a1: \(([\d.]+), [\d.]+\),\s*a0: \(([\d.]+), [\d.]+\)',
                                     rs):
        for n in re.findall(r'"(\w+)"', names):
            audit[n] = (float(a1), float(a0))
    hi = {n: (float(a1), float(a0)) for names, a1, a0 in re.findall(
        r'names: &\[([^\]]*)\],\s*a1: \([\d.]+, ([\d.]+)\),\s*a0: \([\d.]+, ([\d.]+)\)', rs) for n in
        re.findall(r'"(\w+)"', names)}
    sb = re.search(r"D1_SCALEBAR: \(f64, f64\) = \(([\d.]+), ([\d.]+)\)", rs)
    audit["skala_batang"] = hi["skala_batang"] = (float(sb.group(1)), float(sb.group(2)))
    assert set(audit) == set(lay._geo.D1_TEXT_PT), (sorted(audit), sorted(lay._geo.D1_TEXT_PT))
    for n, (a1, a0) in lay._geo.D1_TEXT_PT.items():
        assert audit[n][0] <= a1 <= hi[n][0] and audit[n][1] <= a0 <= hi[n][1], (n, a1, a0, audit[n], hi[n])
    print("[OK] Pro PerKaBIG layout helpers (geometry, scales, texts, legend rules)")


def check_gp_model_param_matching():
    """gp model-run: NAME=VALUE pairs are matched to the tool's parameters before anything runs."""
    import tempfile

    params = [
        {"name": "in_features", "type": "Required", "direction": "Input", "default": None},
        {"name": "distance", "type": "Required", "direction": "Input", "default": "100 Meters"},
        {"name": "dissolve", "type": "Optional", "direction": "Input", "default": "NONE"},
        {"name": "out_features", "type": "Required", "direction": "Output", "default": None},
        {"name": "result_count", "type": "Derived", "direction": "Output", "default": None},
    ]
    for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
        with tempfile.TemporaryDirectory() as tmp:
            with _stub_runner(rel, tmp) as mod:
                kw, ins, outs = mod._model_kwargs(
                    params, ["IN_FEATURES=a.shp", "out_features = b.shp"], lambda v: "ABS:" + v)
                assert kw == {"in_features": "ABS:a.shp", "out_features": "ABS: b.shp"}, (rel, kw)
                assert ins == ["ABS:a.shp"] and outs == ["ABS: b.shp"], (rel, ins, outs)
                for pairs, needle in (
                    (["jarak=5", "in_features=a", "out_features=b"], "Unknown parameter 'jarak'"),
                    (["result_count=3", "in_features=a", "out_features=b"], "derived output"),
                    (["in_features=a", "In_Features=b", "out_features=c"], "given twice"),
                    (["in_features"], "NAME=VALUE"),
                    (["distance=5"], "Missing required parameter(s): in_features, out_features"),
                ):
                    try:
                        mod._model_kwargs(params, pairs)
                        raise AssertionError("%s: %r was accepted" % (rel, pairs))
                    except ValueError as exc:
                        assert needle in str(exc), (rel, pairs, str(exc))
                bad = os.path.join(tmp, "model.zip")
                open(bad, "w").close()
                for path, needle in ((bad, ".atbx, .tbx or .pyt"), (os.path.join(tmp, "x.atbx"), "not found")):
                    try:
                        mod._import_model_toolbox(path)
                        raise AssertionError("%s: toolbox %s was accepted" % (rel, path))
                    except ValueError as exc:
                        assert needle in str(exc), (rel, str(exc))
    # The live Pro bridge carries a copy of the same helpers: they must not drift apart.
    def block(rel):
        src = open(os.path.join(ROOT, rel), encoding="utf-8").read()
        end = "def _handle_model" if "bridge" in rel else "def _checkout_model_extensions"
        return src[src.index("_MODEL_TOOLBOX_EXTS = ("):src.index(end)].rstrip()
    assert block(PRO_RUNNER) == block("scripts/arcgis_pro_live_bridge.py"),         "model helpers differ between arcpy_runner.py and the Pro bridge"
    assert block(PRO_RUNNER) == block("scripts/arcmap_runner.py"), "model helpers differ between the runners"
    print("[OK] gp model-run matches NAME=VALUE parameters and refuses bad ones (Pro + ArcMap runners, bridge copy in sync)")


def check_bridge_fingerprint():
    """`ping` reports bridge_fingerprint: FNV-1a 64 of the bridge file, CRLF read as LF.

    The Rust side (live::code_fingerprint) hashes the copies inside the binary; both are
    pinned to the same vectors, and the add-in zip must carry the repo's geokit_addin.py.
    """
    import tempfile

    for rel in ("scripts/arcgis_pro_live_bridge.py", "addin/arcmap/Install/geokit_addin.py"):
        src = open(os.path.join(ROOT, rel), encoding="utf-8").read()
        start = src.index("def _source_fingerprint():")
        end = src.index("BRIDGE_FINGERPRINT = _source_fingerprint()")
        assert '"bridge_fingerprint": BRIDGE_FINGERPRINT' in src, rel
        for content, want in ((b"a", "af63dc4c8601ec8c"), (b"a\r\nb\n", "78ed6781f136a14e")):
            with tempfile.TemporaryDirectory() as tmp:
                fake = os.path.join(tmp, "bridge.py")
                with open(fake, "wb") as fh:
                    fh.write(content)
                ns = {"os": os, "__file__": fake}
                exec(src[start:end], ns)
                got = ns["_source_fingerprint"]()
                assert got == want, (rel, content, got)
    with zipfile.ZipFile(os.path.join(ROOT, "addin/arcmap/geokit-arcmap.esriaddin")) as zf:
        zipped = zf.read("Install/geokit_addin.py").replace(b"\r\n", b"\n")
    with open(os.path.join(ROOT, "addin/arcmap/Install/geokit_addin.py"), "rb") as fh:
        repo = fh.read().replace(b"\r\n", b"\n")
    assert zipped == repo, "geokit-arcmap.esriaddin is stale: run python addin/arcmap/build_addin.py"
    print("[OK] Bridge fingerprint: same FNV-1a vectors as Rust; .esriaddin carries the repo add-in source")


def check_release_notes_from_changelog():
    """release.yml takes the GitHub Release body from the tag's CHANGELOG section: the section
    is found without its heading, stops at the next version, and a missing version fails."""
    import importlib.util
    import subprocess

    path = os.path.join(ROOT, ".github", "scripts", "release_notes.py")
    spec = importlib.util.spec_from_file_location("gk_release_notes", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)

    text = ("# Changelog\n\n## [Unreleased]\n\n## [1.2.0] - 2026-01-02\n\n### Added\n- New\n\n"
            "## [1.1.0] - 2026-01-01\n\n### Fixed\n- Old\n")
    assert mod.section(text, "1.2.0") == "### Added\n- New", repr(mod.section(text, "1.2.0"))
    assert mod.section(text, "1.1.0") == "### Fixed\n- Old", repr(mod.section(text, "1.1.0"))
    assert mod.section(text, "1.3.0") == "", "a missing version must give no notes"
    assert mod.section(text.replace("1.2.0", "1x2x0"), "1.2.0") == "", "the version dots must match literally"

    with open(os.path.join(ROOT, "CHANGELOG.md"), encoding="utf-8") as fh:
        real = fh.read()
    notes = mod.section(real, "3.2.0")
    assert notes.startswith("### Added") and "## [" not in notes, notes[:200]

    r = subprocess.run([sys.executable, path, "0.0.0-missing"], cwd=ROOT, capture_output=True, text=True)
    assert r.returncode != 0 and "no [0.0.0-missing] section" in r.stderr, (r.returncode, r.stderr)
    print("[OK] Release notes: CHANGELOG section per tag, missing version fails")


def check_usle_ls_flow_golden():
    """hydro usle LS from flow accumulation: catalog golden cases and the Rust parity values of
    src/commands/usle_ls_dem.rs. Needs numpy (ArcGIS Pro Python); skipped without it."""
    try:
        import numpy as np
    except ImportError:
        print("[SKIP] USLE LS flow golden checks: numpy not installed")
        return
    src = open(os.path.join(ROOT, PRO_RUNNER), "r", encoding="utf-8").read()
    start = src.index("def _ls_flow_arrays(")
    ns = {}
    exec(src[start:src.index("def _usle_ls_flow(")], ns)
    spec = {
        "unit_length_m": 22.13, "unit_sin": 0.0896, "mb_m": 0.4, "mb_n": 1.3, "rill_factor": 1.0,
        "beta": [3.0, 0.8, 0.56], "s_break_pct": 9.0, "s_low": [10.8, 0.03], "s_high": [16.8, -0.50],
        "max_length_m": None,
    }
    acc = np.array([0.0, 1.0, 4.0, 4.0, 25.0, 0.0])
    slope = np.array([15.0, 15.0, 15.0, 15.0, 15.0, 0.0])
    aspect = np.array([0.0, 0.0, 0.0, 45.0, 0.0, -1.0])
    mb, dg, flat = ns["_ls_flow_arrays"](np, acc, slope, aspect, 8.0, spec)
    for got, want in zip(dg[:4], (1.992702, 4.247166, 8.676945, 6.934503)):
        assert abs(got - want) < 1e-5, (got, want)
    assert abs(mb[4] - 9.578866) < 1e-5, mb[4]  # catalog moore_burch_1986_demnas_8m
    assert mb[0] == 0.0 and mb[5] == 0.0
    assert abs(dg[5] - 0.03) < 1e-12 and flat.tolist() == [False] * 5 + [True]
    capped = dict(spec, max_length_m=100.0)
    mb_c, _, _ = ns["_ls_flow_arrays"](np, acc, slope, aspect, 8.0, capped)
    assert abs(mb_c[4] - 7.259423) < 1e-5, mb_c[4]
    print("[OK] USLE LS flow (Moore & Burch, Desmet & Govers) golden and Rust parity values passed")


def check_model_validate_runner_helpers():
    """PR 1b: pure helpers of model_validate_tabulate (class text, cell lookup, raster keys)."""
    rel = PRO_RUNNER
    tree = ast.parse(open(os.path.join(ROOT, rel), "r", encoding="utf-8").read())
    names = ("_mv_text", "_mv_cell", "_mv_raster_key")
    keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
    assert len(keep) == len(names), [n.name for n in keep]
    ns = {"math": __import__("math")}
    exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
    assert ns["_mv_text"](3.0) == "3" and ns["_mv_text"](" Tinggi ") == "Tinggi"
    assert ns["_mv_text"](2.5) == "2.5" and ns["_mv_text"](None) == ""
    g = {"xmin": 0.0, "ymax": 100.0, "cw": 10.0, "ch": 10.0, "nrows": 10, "ncols": 10}
    assert ns["_mv_cell"](g, 5.0, 95.0) == (0, 0)
    assert ns["_mv_cell"](g, 99.9, 0.1) == (9, 9)
    assert ns["_mv_cell"](g, 100.0, 50.0) is None and ns["_mv_cell"](g, -0.1, 50.0) is None
    assert ns["_mv_raster_key"](None)(3) == "3"
    key = ns["_mv_raster_key"]({1: "Rendah", 2: ""})
    assert key(1) == "Rendah"
    try:
        key(2)
        raise AssertionError("a cell value without class text must be refused")
    except ValueError as exc:
        assert "no text" in str(exc)
    src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
    assert '"model_validate_tabulate": cmd_model_validate_tabulate' in src
    assert '"hsg", "inventory")' in src, "GeoJSON inventory must be staged"
    print("[OK] model validate runner helpers (class text, cell lookup, raster keys, staging)")


def check_insar_runner_helpers():
    """insar validate-points window helpers and the zonal-stats coverage share."""
    rel = PRO_RUNNER
    src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
    tree = ast.parse(src)
    names = ("_window_stats", "_window_bounds", "_coverage_pct")
    keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
    assert len(keep) == len(names), [n.name for n in keep]
    ns = {"statistics": __import__("statistics")}
    exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
    nan = float("nan")
    assert ns["_window_stats"]([1.0, nan, 3.0, 10.0], None) == (3.0, 3)
    assert ns["_window_stats"]([-9999, 4, 6], -9999) == (5.0, 2)
    assert ns["_window_stats"]([nan, nan], None) == (None, 0)
    assert ns["_window_bounds"](0, 0, 1, 10, 10) == (0, 2, 0, 2)
    assert ns["_window_bounds"](5, 9, 1, 10, 10) == (4, 7, 8, 10)
    assert ns["_window_bounds"](-1, 3, 1, 10, 10) is None
    assert ns["_window_bounds"](3, 10, 1, 10, 10) is None
    assert ns["_coverage_pct"](45, 100) == 45.0 and ns["_coverage_pct"](0, None) is None
    assert '"insar_los_to_vertical": cmd_insar_los_to_vertical' in src
    assert '"insar_validate_points": cmd_insar_validate_points' in src
    print("[OK] insar runner helpers (window median, window bounds, coverage share)")


def check_model_overlay_runner_helpers():
    """PR 2a: numpy rules of model_overlay_compute, pinned to the same golden values as the Rust
    tests in src/commands/model_overlay.rs (ranges, top range inclusive, rounding, classes).
    Needs numpy (ArcGIS Pro Python); skipped without it."""
    try:
        import numpy as np
    except ImportError:
        print("[SKIP] model overlay runner rules: numpy not installed")
        return
    rel = PRO_RUNNER
    src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
    tree = ast.parse(src)
    names = ("_mv_text", "_ov_ranges", "_ov_values", "_ov_total", "_ov_classify", "_ov_count_values")
    keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
    keep += [n for n in tree.body if isinstance(n, ast.Assign)
             and any(getattr(t, "id", "") in ("OV_DECIMALS", "OV_NODATA") for t in n.targets)]
    assert len(keep) == len(names) + 2, [getattr(n, "name", "assign") for n in keep]
    ns = {"math": math}
    exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
    nan = float("nan")
    # Same table as Rust ranges_half_open_top_inclusive: [0,8)=1, [8,15)=2, [15,40]=3.
    rules = [[0.0, 8.0, False, 1.0], [8.0, 15.0, False, 2.0], [15.0, 40.0, True, 3.0]]
    vals = np.array([0.0, 8.0, 14.999, 40.0, 40.0001, -0.1, nan])
    got = ns["_ov_ranges"](np, vals, rules)
    want = [1.0, 2.0, 2.0, 3.0, nan, nan, nan]
    assert all((np.isnan(a) and np.isnan(b)) or a == b for a, b in zip(got.tolist(), want)), got
    # Open ends.
    open_rules = [[None, 8.0, False, 1.0], [8.0, None, False, 3.0]]
    assert ns["_ov_ranges"](np, np.array([-5.0, 1e9]), open_rules).tolist() == [1.0, 3.0]
    assert ns["_ov_values"](np, np.array([1.0, 2.0, 5.0]), [[1.0, 1.0], [2.0, 3.0]]).tolist()[:2] == [1.0, 3.0]
    # Permen PU classes as Rust classes_permen_pu_boundaries; 0 = no class, -1 = NoData.
    classes = [[1.00, 1.70, False, 1], [1.70, 2.40, False, 2], [2.40, 3.00, True, 3]]
    totals = np.array([1.00, 1.695, 1.70, 2.39, 2.40, 3.00, 3.0001, 0.99, nan])
    assert ns["_ov_classify"](np, totals, classes).tolist() == [1, 1, 2, 2, 3, 3, 0, 0, -1]
    # Binary rounding (Rust binary_rounding_does_not_move_a_boundary): 1.70 stays Sedang.
    scores = [np.array([1.0]), np.array([2.0]), np.array([2.0]), np.array([2.0])]
    total = ns["_ov_total"](np, scores, [0.3, 0.2, 0.15, 0.35])
    assert ns["_ov_classify"](np, total, classes).tolist() == [2], total
    # NoData in one criterion makes the cell NoData; weights are not redistributed.
    t2 = ns["_ov_total"](np, [np.array([3.0, 3.0]), np.array([nan, 3.0])], [0.5, 0.5])
    assert np.isnan(t2[0]) and t2[1] == 3.0
    counted = ns["_ov_count_values"](np, np.array([8.5, 8.5, 9.0, 1.0]), np.array([True, True, True, False]))
    assert counted == [["8.5", 2], ["9", 1]], counted
    assert '"model_overlay_compute": cmd_model_overlay_compute' in src
    print("[OK] model overlay runner rules (ranges, top inclusive, rounding, classes) match the Rust golden values")


def check_benchmark_runner_helpers():
    """N1: wet/dry agreement codes and counts of model_validate_benchmark on GT-N1 (same counts
    as the Rust test gt_n1_scores_and_areas), NoData rules, --aoi, and the grid checks."""
    try:
        import numpy as np
    except ImportError:
        print("[SKIP] model validate --benchmark runner helpers: numpy not installed")
        return
    rel = PRO_RUNNER
    src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
    tree = ast.parse(src)
    names = ("_bm_codes", "_bm_counts", "_bm_window")
    keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
    keep += [n for n in tree.body if isinstance(n, ast.Assign)
             and any(getattr(t, "id", "") in ("BM_OUTSIDE",) for t in n.targets)
             or isinstance(n, ast.Assign) and isinstance(n.targets[0], ast.Tuple)
             and getattr(n.targets[0].elts[0], "id", "") == "BM_TN"]
    assert len(keep) == len(names) + 2, [getattr(n, "name", "assign") for n in keep]
    ns = {}
    exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
    nan = float("nan")
    pred = np.array([1, 1, 0, 0, 1, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0, nan], dtype=float).reshape(4, 4)
    bench = np.array([1, 0, 1, 0, 1, 1, 0, 0, 0, 1, 1, 0, 0, 0, 0, 1], dtype=float).reshape(4, 4)
    inside = np.ones((4, 4), dtype=bool)
    codes = ns["_bm_codes"](np, pred, bench, 0.0, 0.0, "masked", "masked", inside)
    assert codes.ravel().tolist() == [3, 2, 1, 0, 3, 3, 2, 0, 0, 1, 3, 0, 0, 0, 0, 4], codes
    c = ns["_bm_counts"](np, codes)
    assert (c["tp"], c["fp"], c["fn"], c["tn"], c["masked"], c["outside_aoi"]) == (4, 2, 2, 7, 1, 0), c
    # NoData of the prediction as dry (flood-inundation depth rasters): the last cell is a miss.
    dry = ns["_bm_codes"](np, pred, bench, 0.0, 0.0, "dry", "masked", inside)
    assert dry.ravel().tolist()[-1] == 1
    # Thresholds are strict (> thr) and --aoi cells outside are 255.
    inside2 = inside.copy()
    inside2[0, 0] = False
    t = ns["_bm_codes"](np, pred, bench, 1.0, 0.0, "masked", "masked", inside2)
    assert t[0, 0] == 255 and t[0, 1] == 0 and t[1, 0] == 1, t
    g = {"xmin": 0.0, "ymax": 100.0, "ncols": 10, "nrows": 10, "cw": 10.0, "ch": 10.0}
    w = ns["_bm_window"](g, dict(g, xmin=30.0, ymax=80.0))
    assert (w["xmin"], w["ymax"], w["ncols"], w["nrows"]) == (30.0, 80.0, 7, 8), w
    for bad in (dict(g, cw=5.0), dict(g, xmin=3.0), dict(g, xmin=200.0)):
        try:
            ns["_bm_window"](g, bad)
        except ValueError:
            continue
        raise AssertionError(f"grid {bad} was accepted")
    assert '"model_validate_benchmark": cmd_model_validate_benchmark' in src
    print("[OK] model validate --benchmark runner helpers (GT-N1 codes and counts, NoData rules, grids)")


def check_flood_edge_helpers():
    """MRRpy idea M1: flooded cells that are not sea but touch DEM NoData, --aoi or the raster
    border are reported, in the Pro and the ArcMap runner alike."""
    import numpy as np
    for rel in (PRO_RUNNER, "scripts/arcmap_runner.py"):
        src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
        tree = ast.parse(src)
        names = ("_flood_edge_mask", "_flood_edge")
        keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
        assert len(keep) == 2, rel
        ns = {"NODATA_DEPTH": -9999.0}
        exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
        nd = -9999.0
        # 5 x 5: sea in the left column, DEM NoData at (2, 4); water from the sea to column 2.
        sea = np.zeros((5, 5), dtype=bool)
        sea[:, 0] = True
        no_dem = np.zeros((5, 5), dtype=bool)
        no_dem[2, 4] = True
        depth = np.full((5, 5), nd)
        depth[1:4, 0:3] = 0.4
        outside = ns["_flood_edge_mask"](no_dem, sea)
        # sea cells never count; (1..3, 1..2) touch no edge and (3, 3) is dry -> nothing
        assert ns["_flood_edge"](depth, outside, sea) == (0, []), rel
        depth[2, 3] = 0.1  # next to the NoData cell
        assert ns["_flood_edge"](depth, outside, sea) == (1, ["DEM NoData or --aoi edge"]), rel
        depth[4, 1] = 0.2  # bottom row
        assert ns["_flood_edge"](depth, outside, sea) == (2, ["bottom row", "DEM NoData or --aoi edge"]), rel
        try:
            ns["_flood_edge_mask"](no_dem, sea[:4])
            raise AssertionError("grid mismatch accepted")
        except RuntimeError as exc:
            assert "does not match" in str(exc)
    print("[OK] flood-inundation edge check (M1) in the Pro and ArcMap runners")


def check_m4_bridge_no_silent_excepts():
    """MRRpy idea M4: no `except` in the Pro bridge swallows an error without a stated reason;
    an unreadable geometry type and a bad atlas limit fail instead of being ignored."""
    import re
    import types
    rel = "scripts/arcgis_pro_live_bridge.py"
    src = open(os.path.join(ROOT, rel), "r", encoding="utf-8").read()
    lines = src.splitlines()
    silent = re.compile(r"\s*(pass|continue|return None|return \"\"|return)\s*$")
    bare = []
    for i, line in enumerate(lines[:-1]):
        if re.match(r"\s*except(\s.*)?:\s*$", line) and silent.match(lines[i + 1]):
            bare.append(i + 2)
    # The fingerprint returns None on an unreadable file by design (documented, OSError only).
    allowed = {i + 2 for i, line in enumerate(lines[:-1]) if line.strip() == "except (IOError, OSError):"}
    left = [n for n in bare if n not in allowed]
    assert not left, f"silent except without a reason at lines {left}"

    tree = ast.parse(src)
    keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "_shape_type"]
    def _boom(_src):
        raise RuntimeError("ERROR 000732")
    ns = {"arcpy": types.SimpleNamespace(Describe=_boom)}
    exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
    lyr = types.SimpleNamespace(name="Sungai", dataSource="x.shp", supports=lambda _k: True)
    try:
        ns["_shape_type"](lyr)
        raise AssertionError("_shape_type swallowed a Describe error")
    except RuntimeError as exc:
        assert "geometry type of 'Sungai'" in str(exc), exc
    assert "Atlas limit must be a whole number above 0" in src
    assert src.count("Could not restore") == 1 and "_restore(" in src
    print("[OK] M4: Pro bridge has no silent except; geometry type and atlas limit fail loudly")


def check_t12_t13_t14_live_bridge_fixes():
    """T12: .gpkg single/multi-layer resolution on live add.
    T13: literal layer names with '/' match before group-path splitting; ambiguity refused.
    T14: Pro CIM raster stretch colorizer with custom bounds, --colors/--preset and --midpoint."""
    import tempfile
    import types

    def load_funcs(rel, names, extra_ns=None):
        tree = ast.parse(open(os.path.join(ROOT, rel), "r", encoding="utf-8").read())
        keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
        ns = dict(extra_ns or {})
        exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
        return ns

    # --- T12: GeoPackage resolution ---
    pro = load_funcs(
        "scripts/arcgis_pro_live_bridge.py",
        ("_split_gpkg_path", "_gpkg_datasets", "_resolve_gpkg_target",
         "_group_parts", "_long_name", "_find_layer", "_find_layer_exact",
         "_resolve_stretch_stops", "_build_raster_stretch_ramp",
         "_apply_raster_stretch_cim", "_apply_blend", "_stretch_classes", "_sample_palette", "_parse_hex", "_shape_type",
         "_style_class_symbol", "_class_order", "_feature_class_rank", "_match_klhk_rgba",
         "_item_key", "_class_colors"),
        {"os": os, "re": re, "math": __import__("math"), "BLEND_MODES": {"normal": "Alpha", "multiply": "Multiply"}, "PALETTES": {
            "hazard-pastel": [[82, 183, 136, 100], [183, 228, 199, 100], [255, 230, 109, 100], [244, 162, 97, 100], [230, 57, 70, 100]],
            "viridis": [[68, 1, 84, 100], [59, 82, 139, 100], [33, 145, 140, 100], [94, 201, 98, 100], [253, 231, 37, 100]],
            "terrain": [[46, 125, 50, 100], [139, 195, 74, 100], [255, 238, 88, 100], [245, 124, 0, 100], [121, 85, 72, 100], [245, 245, 245, 100]],
            "gray": [[30, 30, 30, 100], [140, 140, 140, 100], [245, 245, 245, 100]],
            "category": [[31, 119, 180, 100]],
            "klhk": [[0, 68, 27, 100]],
        }, "KLHK_CLASS_COLORS": [], "HAZARD_RANK": {}},
    )
    with tempfile.TemporaryDirectory() as tmp:
        single_gpkg = os.path.join(tmp, "satu.gpkg")
        multi_gpkg = os.path.join(tmp, "banyak.gpkg")
        for gp in (single_gpkg, multi_gpkg):
            with open(gp, "wb") as fh:
                fh.write(b"SQLite format 3\0")
        walk_map = {
            single_gpkg: ["main.batas_desa"],
            multi_gpkg: ["main.batas_desa", "main.jalan"],
        }
        pro["arcpy"] = types.SimpleNamespace(
            da=types.SimpleNamespace(Walk=lambda p, datatype=None: [(p, [], walk_map[p])]),
        )
        assert pro["_resolve_gpkg_target"](single_gpkg) == os.path.join(single_gpkg, "main.batas_desa")
        assert pro["_resolve_gpkg_target"](multi_gpkg + "/jalan") == os.path.join(multi_gpkg, "main.jalan")
        assert pro["_resolve_gpkg_target"](multi_gpkg + "\\main.batas_desa") == os.path.join(multi_gpkg, "main.batas_desa")
        for bad, want in (
            (multi_gpkg, "main.batas_desa"),
            (multi_gpkg + "/tidak_ada", "Available: main.batas_desa, main.jalan"),
        ):
            try:
                pro["_resolve_gpkg_target"](bad)
                raise AssertionError(f"T12 expected failure for {bad}")
            except ValueError as exc:
                assert want in str(exc), f"T12 {bad}: {exc}"

    # --- T13: Layer names containing '/' ---
    def mk_lyr(long_name, group=False):
        return types.SimpleNamespace(
            name=long_name.split("\\")[-1], longName=long_name, isGroupLayer=group, visible=True
        )

    toc_slash = [
        mk_lyr("Laju vertikal (mm/tahun)"),
        mk_lyr("05 Hasil", True),
        mk_lyr("05 Hasil\\Subsidensi (cm/thn)"),
        mk_lyr("Dasar", True),
        mk_lyr("Dasar\\Batas"),
        mk_lyr("A/B"),
        mk_lyr("A", True),
        mk_lyr("A\\B"),
    ]
    m_slash = types.SimpleNamespace(listLayers=lambda: list(toc_slash))
    arcmap = load_funcs(
        "addin/arcmap/Install/geokit_addin.py",
        ("_long_name", "_find_layer", "_find_layer_exact"),
        {"re": re, "arcpy": types.SimpleNamespace(mapping=types.SimpleNamespace(ListLayers=lambda *a: list(toc_slash)))},
    )
    for app, find in (("Pro", lambda n: pro["_find_layer"](m_slash, n)), ("ArcMap", lambda n: arcmap["_find_layer"](None, None, n))):
        assert find("laju vertikal (mm/tahun)").name == "Laju vertikal (mm/tahun)", app
        assert find("05 Hasil/Subsidensi (cm/thn)").longName == "05 Hasil\\Subsidensi (cm/thn)", app
        assert find("Subsidensi (cm/thn)").longName == "05 Hasil\\Subsidensi (cm/thn)", app
        assert find("Dasar/Batas").longName == "Dasar\\Batas", app
        try:
            find("A/B")
            raise AssertionError(f"{app} T13 expected ambiguity error on A/B")
        except ValueError as exc:
            assert "2 layers match 'A/B'" in str(exc), f"{app} T13 ambiguity: {exc}"

    # --- T14: Pro CIM raster stretch ---
    def mk_cim_obj(cls_name, _ver="V3"):
        return types.SimpleNamespace(__class_name__=cls_name)

    pro["arcpy"] = types.SimpleNamespace(cim=types.SimpleNamespace(CreateCIMObjectFromClassName=mk_cim_obj))
    rel = "scripts/arcgis_pro_live_bridge.py"
    style_body = _handler_block(rel, '    if action == "style_layer":')
    exec("def handle_style(action, req, m=None):\n" + style_body + "\n    return None\n", pro)

    saved_cims = []
    CIMRasterStretchColorizer = type("CIMRasterStretchColorizer", (), {})
    col_obj = CIMRasterStretchColorizer()
    # Pro draws a MinimumMaximum stretch from stretchStats (the dataset's own min/max), not from
    # customStretchMin/Max: the requested bounds must go there too (found 2026-12-09, 0 rendered blue).
    col_obj.stretchStats = types.SimpleNamespace(min=-159.5, max=110.8)
    cim_doc = types.SimpleNamespace(colorizer=col_obj)
    r_lyr = types.SimpleNamespace(
        name="laju_vertikal",
        isFeatureLayer=False,
        isRasterLayer=True,
        symbology=types.SimpleNamespace(updateColorizer=lambda *a: None),
        getDefinition=lambda ver: cim_doc,
        setDefinition=lambda doc: saved_cims.append(doc),
        transparency=0,
    )
    pro["_find_layer"] = lambda m_, n: r_lyr
    res = pro["handle_style"](
        "style_layer",
        {
            "layer": "laju_vertikal",
            "mode": "stretch",
            "colors": "#B2182B,#F7F7F7,#2166AC",
            "min": -130,
            "max": 10,
            "midpoint": 0,
            "transparency": 25,
            "blend": "multiply",
        },
        None,
    )
    assert res["ok"] and res["mode"] == "stretch", res
    # --blend multiply: the layer's CIM blending mode (Pro's default is "Alpha", i.e. normal).
    assert cim_doc.blendingMode == "Multiply" and res["blend"] == "multiply", res
    assert res["weights"] == [130.0, 10.0], res
    assert saved_cims and cim_doc.colorizer.stretchType == "MinimumMaximum"
    assert cim_doc.colorizer.useCustomStretchMinMax is True
    assert cim_doc.colorizer.customStretchMin == -130.0 and cim_doc.colorizer.customStretchMax == 10.0
    stats = cim_doc.colorizer.stretchStats
    assert (stats.min, stats.max) == (-130.0, 10.0) and cim_doc.colorizer.statsType == "GlobalStats"
    # Legend labels come from stretchClasses: the requested bounds, and the midpoint when given.
    classes = [(c.value, c.label) for c in cim_doc.colorizer.stretchClasses]
    assert classes == [(-130.0, "-130"), (0.0, "0"), (10.0, "10")], classes
    assert pro["_stretch_classes"](0.0, 2.5, None) == [(0.0, "0"), (1.25, ""), (2.5, "2.5")]
    assert cim_doc.colorizer.colorRamp.weights == [130.0, 10.0]
    assert len(cim_doc.colorizer.colorRamp.colorRamps) == 2
    assert r_lyr.transparency == 25
    assert pro["handle_style"]("style_layer", {"layer": "laju_vertikal", "mode": "stretch", "colors": "#B2182B,#2166AC",
                                               "min": 0, "max": 1, "blend": "normal"}, None)["blend"] == "normal"
    assert cim_doc.blendingMode == "Alpha"
    bad = pro["handle_style"]("style_layer", {"layer": "laju_vertikal", "mode": "stretch", "colors": "#B2182B,#2166AC",
                                              "min": 0, "max": 1, "blend": "screen"}, None)
    assert not bad["ok"] and "normal or multiply" in bad["error"], bad

    # Preset without midpoint gives equal weights
    res_eq = pro["handle_style"](
        "style_layer",
        {"layer": "laju_vertikal", "mode": "stretch", "preset": "viridis", "min": 0, "max": 100},
        None,
    )
    assert res_eq["ok"] and res_eq["weights"] == [1.0, 1.0, 1.0, 1.0], res_eq

    # Missing bounds or invalid midpoint / even stops fail cleanly
    for bad_req in (
        {"layer": "laju_vertikal", "mode": "stretch"},
        {"layer": "laju_vertikal", "mode": "stretch", "min": 10, "max": 0},
        {"layer": "laju_vertikal", "mode": "stretch", "min": -10, "max": 10, "midpoint": 10},
        {"layer": "laju_vertikal", "mode": "stretch", "preset": "terrain", "min": -10, "max": 10, "midpoint": 0},
        {"layer": "laju_vertikal", "mode": "stretch", "colors": "#B2182B,#ZZZ", "min": 0, "max": 10},
    ):
        err = pro["handle_style"]("style_layer", bad_req, None)
        assert not err["ok"], f"T14 expected rejection for {bad_req}: {err}"

    # Unique value colorizer on rasters still works untouched
    uv_items = [
        types.SimpleNamespace(values=[2], label="2", color=None),
        types.SimpleNamespace(values=[1], label="1", color=None),
    ]
    uv_sym = types.SimpleNamespace(
        colorizer=types.SimpleNamespace(field="", groups=[types.SimpleNamespace(items=uv_items)]),
        updateColorizer=lambda name: None,
    )
    uv_lyr = types.SimpleNamespace(name="kelas", isFeatureLayer=False, isRasterLayer=True, symbology=uv_sym)
    pro["_find_layer"] = lambda m_, n: uv_lyr
    uv_res = pro["handle_style"]("style_layer", {"layer": "kelas", "mode": "unique", "preset": "hazard-pastel"}, None)
    assert uv_res["ok"] and uv_items[0].color is not None and uv_items[1].color is not None, uv_res

    # --- class colors keep their position in `classes` when a class has no cell ---
    item = lambda v, lbl=None: types.SimpleNamespace(values=[v], label=lbl or str(v))
    pastel = pro["PALETTES"]["hazard-pastel"]
    three = pro["_sample_palette"]("hazard-pastel", 3)
    got = pro["_class_colors"]("hazard-pastel", [item("Sedang"), item("Tinggi")], ["Rendah", "Sedang", "Tinggi"], None)
    assert got == [three[1], three[2]], got
    assert three[1] == pastel[2], three  # Sedang: the middle (yellow) stop, not the green end
    # numeric raster values (`2.0`) match `classes` by text; an unlisted value comes after
    got = pro["_class_colors"]("hazard-pastel", [item(2.0, "2"), item(9.0, "9")], ["1", "2", "3"], None)
    assert got == [pro["_sample_palette"]("hazard-pastel", 4)[1], pro["_sample_palette"]("hazard-pastel", 4)[3]], got
    # without `classes`: unchanged, the palette spans the items present
    assert pro["_class_colors"]("hazard-pastel", [item("A"), item("B")], [], None) == pro["_sample_palette"]("hazard-pastel", 2)
    print("[OK] Pro unique-value colors keep their `classes` position when a class is empty")
    print("[OK] T12/T13/T14 live bridge fixes: .gpkg resolution, '/' layer names, Pro CIM raster stretch")


def _ast_funcs(rel, names, ns=None):
    """Top-level functions `names` of a script, without running the rest of it."""
    tree = ast.parse(open(os.path.join(ROOT, rel), "r", encoding="utf-8").read())
    keep = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in names]
    assert len(keep) == len(names), (rel, names)
    ns = {} if ns is None else ns
    exec(compile(ast.Module(body=keep, type_ignores=[]), rel, "exec"), ns)
    return ns


def check_k1_cartography():
    """PR-K1: hex colors are refused instead of turning blue, ColorBrewer palettes are taken for
    the exact class count (Pro bridge and ArcMap add-in), the PerKaBIG logo is sized from its
    width and the PNG, and --orientation auto takes the larger scale."""
    import importlib.util
    import tempfile

    def raises(fn, *a):
        try:
            fn(*a)
        except ValueError as exc:
            return str(exc)
        raise AssertionError("no ValueError from %s%r" % (fn.__name__, a))

    by_count = {"3": ["#FFEDA0", "#FEB24C", "#F03B20"], "4": ["#FFFFB2", "#FECC5C", "#FD8D3C", "#E31A1C"]}
    pro = _ast_funcs("scripts/arcgis_pro_live_bridge.py",
                     ("_parse_hex", "_colorbrewer_palette", "_resolve_stretch_stops", "_sample_palette"),
                     {"PALETTES": {}})
    assert pro["_parse_hex"]("#0f0") == [0, 255, 0, 100]
    for bad in ("#GG0000", "12345", "", "blue"):
        assert "Invalid hex color" in raises(pro["_parse_hex"], bad)
    assert pro["_sample_palette"]("colorbrewer-ylorrd", 3, by_count) == [
        [255, 237, 160, 100], [254, 178, 76, 100], [240, 59, 32, 100]]
    assert "3 to 4 classes; the layer has 6" in raises(pro["_sample_palette"], "x", 6, by_count)
    assert "classed maps" in raises(pro["_resolve_stretch_stops"], "x", by_count)

    am = _ast_funcs("addin/arcmap/Install/symbology.py",
                    ("parse_hex_color", "colorbrewer_palette", "sample_palette"), {"PALETTES": {}})
    for bad in ("#-10000", "# 1 2 3", "#12345"):
        assert "Invalid hex color" in raises(am["parse_hex_color"], bad)
    assert am["sample_palette"]("x", 4, by_count)[3] == (227, 26, 28)
    assert "the layer has 2" in raises(am["sample_palette"], "x", 2, by_count)

    spec = importlib.util.spec_from_file_location(
        "gk_pk_geo", os.path.join(ROOT, "scripts", "arcgis_pro_layout_perkabig_geometry.py"))
    geo = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(geo)
    tall, wide = (0.0, 0.0, 1000.0, 3000.0), (0.0, 0.0, 3000.0, 1000.0)
    assert geo.pick_orientation(tall, "a3", "utm")[0] == "portrait"
    assert geo.pick_orientation(wide, "a3", "utm")[0] == "landscape"
    o, r = geo.pick_orientation(tall, "a3", "utm")
    assert r["portrait"] < r["landscape"]
    am_lay = _ast_funcs("addin/arcmap/Install/layout_perkabig.py", ("png_size",))
    with tempfile.TemporaryDirectory() as tmp:
        png = os.path.join(tmp, "logo.png")
        with open(png, "wb") as fh:
            fh.write(b"\x89PNG\r\n\x1a\n" + b"\x00\x00\x00\x0dIHDR" + (200).to_bytes(4, "big")
                     + (100).to_bytes(4, "big") + b"rest")
        jpg = os.path.join(tmp, "logo.jpg")
        with open(jpg, "wb") as fh:
            fh.write(b"\xff\xd8\xff\xe0" + b"\x00" * 30)
        for mod in (geo.png_size, am_lay["png_size"]):
            assert mod(png) == (200, 100)
            assert "PNG" in raises(mod, jpg)
    g = geo.page_geometry("a1", "utm")
    low = geo.lower_sections(g, True)
    x1, y1, x2, y2 = geo.logo_box(g, low, 1.5, (200, 100))
    assert abs((x2 - x1) - 1.5) < 1e-9 and abs((y2 - y1) - 0.75) < 1e-9
    assert abs(x1 - (g["x_info"][0] + g["pad"])) < 1e-9
    assert "tall" in raises(geo.logo_box, g, low, 1.5, (100, 1000))
    print("[OK] K1: strict hex, exact ColorBrewer palettes, PerKaBIG logo size and auto orientation")


def check_k2_figure_helpers():
    """PR-K2: the figure page is exactly the journal width, its height follows the map or is
    checked against the journal maximum, and grid and scale bar steps are round."""
    import importlib.util

    spec = importlib.util.spec_from_file_location(
        "gk_fig", os.path.join(ROOT, "scripts", "arcgis_pro_layout_figure.py"))
    fig = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fig)
    g = fig.figure_geometry(90.0, None, (0.0, 0.0, 2000.0, 6000.0), 7.0, True)
    band = g["band"]
    assert abs(band - (fig.TICK_MM + fig.LABEL_GAP_MM + 7.0 * fig.PT_MM * 1.2)) < 1e-9
    x1, y1, x2, y2 = g["frame"]
    assert g["page"][0] == 90.0 and abs((y2 - y1) - 3.0 * (x2 - x1)) < 1e-9
    assert abs(g["page"][1] - (y2 + band)) < 1e-9
    fixed = fig.figure_geometry(85.0, 120.0, (0.0, 0.0, 1.0, 1.0), 8.0, False)
    assert fixed["page"] == (85.0, 120.0) and fixed["band"] == fig.LINE_MARGIN_MM
    for bad in ((5.0, None, (0, 0, 1, 1), 7.0, True), (90.0, None, (0, 0, 0, 1), 7.0, True),
                (90.0, 5.0, (0, 0, 1, 1), 7.0, True)):
        try:
            fig.figure_geometry(*bad)
        except ValueError:
            continue
        raise AssertionError("figure_geometry accepted %r" % (bad,))
    fig.check_height(240.0, 240.0)
    fig.check_height(500.0, None)
    try:
        fig.check_height(251.7, 240.0)
        raise AssertionError("check_height accepted 251.7 > 240")
    except ValueError as exc:
        assert "251.7 mm" in str(exc) and "240.0 mm" in str(exc)
    assert fig.nice_step(1200.0, fig.DMS_STEPS_S) == 300
    assert fig.nice_step(10.0 ** 9, [1, 2]) == 2
    assert fig.scale_division(4000.0) == (False, 500.0)
    assert fig.scale_division(60000.0) == (True, 5.0)
    assert fig.scale_division(700.0) == (False, 100.0)
    print("[OK] K2: figure page and frame sizes, journal height limit, round grid and scale bar steps")


def check_k3_qa_standard_helpers():
    """PR-K3: the qa --profile runner reads strokes, colours, legend texts and layer visibility
    from a layout's CIM JSON as printed (grid hiding strokes flagged, groups hide members)."""
    rel = "scripts/arcpy_runner/12b_qa_standard.py"
    consts = {}
    tree = ast.parse(open(os.path.join(ROOT, rel), encoding="utf-8").read())
    exec(compile(ast.Module(body=[n for n in tree.body if isinstance(n, ast.Assign)], type_ignores=[]),
                 rel, "exec"), consts)
    f = _ast_funcs(rel, ("_qs_walk", "_qs_color", "_qs_color_models", "_qs_fill", "_qs_strokes", "_qs_text",
                         "_qs_legend_texts", "_qs_map_layers", "_qs_ring_bbox"), consts)
    rgb = lambda v, a=100: {"type": "CIMRGBColor", "values": [v, v, v, a]}
    stroke = lambda w, **k: dict({"type": "CIMSolidStroke", "width": w, "color": rgb(0)}, **k)
    text_sym = {"type": "CIMSymbolReference", "symbol": {"type": "CIMTextSymbol", "height": 7, "fontFamilyName": "Arial",
                "symbol": {"type": "CIMPolygonSymbol", "symbolLayers": [
                    {"type": "CIMSolidStroke", "width": 0, "color": rgb(0)},
                    {"type": "CIMSolidFill", "enable": True, "color": rgb(0)}]}}}
    frame = {"type": "CIMMapFrame", "graphicFrame": {"borderSymbol": {"symbol": {"symbolLayers": [stroke(0.5)]}}},
             "grids": [{"type": "CIMGraticule", "gridLines": [{"symbol": {"symbolLayers": [stroke(0)]}},
                                                              {"label": text_sym}]}]}
    got = f["_qs_strokes"](frame, "frame", 1.0)
    assert [(s["width_pt"], s["grid"]) for s in got] == [(0.5, False), (0.0, True)], got
    assert f["_qs_strokes"]({"a": [stroke(1.0, enable=False), stroke(1.0, color=rgb(0, 0))]}, "x", 1.0) == []
    assert f["_qs_strokes"]({"a": stroke(1.0)}, "x", 2.5)[0]["width_pt"] == 2.5, "reference scale factor"
    assert f["_qs_color"]({"type": "CIMCMYKColor", "values": [0, 100, 100, 0]})["alpha"] == 100.0
    assert f["_qs_color_models"]({"a": rgb(1), "b": [{"type": "CIMCMYKColor", "values": [0, 0, 0, 100, 50]}]}) ==         {"RGB": 1, "CMYK": 1}
    legend = {"graphicFrame": {"backgroundSymbol": {"symbol": {"symbolLayers": [
        {"type": "CIMSolidFill", "color": rgb(255)}]}}},
              "items": [{"name": "a", "showLabels": True, "labelSymbol": text_sym, "showHeading": False,
                         "headingSymbol": text_sym},
                        {"name": "b", "isVisible": False, "showLabels": True, "labelSymbol": text_sym}]}
    t = f["_qs_legend_texts"](legend, "legenda")
    assert len(t) == 1 and t[0]["size_pt"] == 7.0 and t[0]["background"]["values"] == [255.0] * 3, t
    layers = {"g": {"type": "CIMGroupLayer", "name": "g", "visibility": False, "layers": ["f"]},
              "f": {"type": "CIMFeatureLayer", "name": "f", "visibility": True},
              "b": {"type": "CIMTiledServiceLayer", "name": "b", "layerType": "BasemapBackground"}}
    got = [(l["name"], l["kind"], l["visible"]) for l in f["_qs_map_layers"]({"layers": ["g", "b"]}, layers)]
    assert got == [("f", "feature", False), ("b", "basemap", True)], got
    assert f["_qs_ring_bbox"]({"rings": [[[1, 2], [3, 2], [3, 5], [1, 2]]]}, 10.0) == [10, 20, 30, 50]
    print("[OK] K3: qa --profile runner reads strokes, colours, legend texts and layer visibility from CIM")


def check_live_bridge_gaps():
    """Digitising session 2026-12: empty .lyrx, CURRENT script tools, map CRS, scale snap warning."""
    import importlib.util
    import types

    class _SR:
        def __init__(self, code):
            if code not in (32748, 3857):
                raise RuntimeError("ERROR 999999")
            self.factoryCode = code
            self.name = {32748: "WGS_1984_UTM_Zone_48S", 3857: "WGS_1984_Web_Mercator_Auxiliary_Sphere"}[code]

    fake_map = types.SimpleNamespace(name="Map4", spatialReference=_SR(3857), listLayers=lambda: [],
                                     addLayer=lambda lf, pos: [])
    made = []
    fake_aprx = types.SimpleNamespace(activeMap=fake_map, listMaps=lambda *a: [fake_map], listLayouts=lambda *a: [],
                                      createMap=lambda n, t: made.append(types.SimpleNamespace(
                                          name=n, spatialReference=_SR(3857))) or made[-1])
    stub = types.ModuleType("arcpy")
    stub.mp = types.SimpleNamespace(ArcGISProject=lambda _s: fake_aprx, LayerFile=lambda p: p)
    stub.SpatialReference = _SR
    old = sys.modules.get("arcpy")
    sys.modules["arcpy"] = stub
    try:
        spec = importlib.util.spec_from_file_location(
            "gk_pro_bridge_gaps", os.path.join(ROOT, "scripts", "arcgis_pro_live_bridge.py"))
        br = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(br)
        # an empty .lyrx used to fail with an empty error (IndexError from [0])
        r = br._handle_request({"action": "add_layer", "path": "C:/x/kosong.lyrx"})
        assert not r["ok"] and "holds no usable layer" in r["error"], r
        # ... and Pro itself raises with an empty message for a 0-byte file
        def _raise_empty(*_a):
            raise OSError()
        fake_map.addLayer = _raise_empty
        r = br._handle_request({"action": "add_layer", "path": "C:/x/kosong.lyrx"})
        assert not r["ok"] and "holds no usable layer" in r["error"] and r["error"].endswith("OSError"), r
        # map CRS on an existing map, and an unknown WKID refused before anything changes
        r = br._handle_request({"action": "set_map_crs", "crs": 32748})
        assert r["ok"] and r["wkid"] == 32748 and r["previous"].endswith("Sphere"), r
        r = br._handle_request({"action": "set_map_crs", "crs": 99999})
        assert not r["ok"] and "99999" in r["error"] and fake_map.spatialReference.factoryCode == 32748, r
        r = br._handle_request({"action": "create_map", "name": "Baru", "crs": 99999})
        assert not r["ok"] and not made, r
        r = br._handle_request({"action": "create_map", "name": "Baru", "crs": 32748})
        assert r["ok"] and r["crs"] == "WGS_1984_UTM_Zone_48S", r
        # a script tool that opens ArcGISProject("CURRENT") gets a hint; other failures do not
        assert "Geoprocessing pane" in br._current_project_hint("Traceback ... OSError: CURRENT")
        assert br._current_project_hint("ERROR 000732: Input does not exist") == ""
        assert br._current_project_hint("CURRENT_DATE is not a field") == ""
    finally:
        if old is None:
            sys.modules.pop("arcpy", None)
        else:
            sys.modules["arcpy"] = old

    spec = importlib.util.spec_from_file_location(
        "gk_pk_geo_gaps", os.path.join(ROOT, "scripts", "arcgis_pro_layout_perkabig_geometry.py"))
    geo = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(geo)
    assert "1:1200" in geo.scale_snap_warning(1200) and "1:2500" in geo.scale_snap_warning(1200)
    assert geo.scale_snap_warning(2500) is None and geo.scale_snap_warning(42000) is None
    assert "cropped" in geo.scale_snap_warning(1500000)


if __name__ == "__main__":
    check_syntax()
    check_handlers_parity()
    check_golden_safe_math_and_classify()
    check_addin_zip()
    check_jenks_klhk_and_perkabig_papers()
    check_live_atlas_helpers()
    check_arcobjects_facade_exports()
    check_pyflakes_and_runner_stubs()
    check_live_protocol_parity()
    check_no_non_ascii_prints_and_piped_cp1252()
    check_p0_4_geojson_staging()
    check_p1_data_safety_runners()
    check_m2_batch_continues_after_safe_mode_conflict()
    check_s3_fail_closed_local_token()
    check_s8_exclusive_bind()
    check_t6_live_save_copy()
    check_t4_t5_live_checks()
    check_t1_t2_pro_style_and_geojson()
    check_t7_t8_t9_layer_names_and_groups()
    check_bridge_version_parity()
    check_n2_gp_arg_absolutize_rules()
    check_pro_layer_fields_off_main_thread()
    check_pro_unique_style_line_width_and_class_order()
    check_pro_live_ui_fixes()
    check_pro_toolbox_start_reloads_bridge()
    check_pro_perkabig_layout_pure_helpers()
    check_pro_esri_layout_pure_helpers()
    check_pro_sni_layout_specs()
    check_gp_model_param_matching()
    check_bridge_fingerprint()
    check_release_notes_from_changelog()
    check_usle_ls_flow_golden()
    check_model_validate_runner_helpers()
    check_insar_runner_helpers()
    check_model_overlay_runner_helpers()
    check_t12_t13_t14_live_bridge_fixes()
    check_benchmark_runner_helpers()
    check_flood_edge_helpers()
    check_m4_bridge_no_silent_excepts()
    check_k1_cartography()
    check_k2_figure_helpers()
    check_k3_qa_standard_helpers()
    check_live_bridge_gaps()
    print("ALL PYTHON & GOLDEN CHECKS PASSED!")
