# -*- coding: utf-8 -*-
"""
GeoKit Live-UI TCP Bridge for ArcGIS Pro 2.x / 3.x (Python 3).
Speaks the EXACT same JSON-over-TCP protocol (127.0.0.1:9877) as the ArcMap Add-In,
allowing `geokit live ...` and MCP `geokit_live` to control an open ArcGIS Pro project
in real time using `arcpy.mp.ArcGISProject("CURRENT")` and native Pro CIM symbology!

Quick start inside ArcGIS Pro:
  Option A: Double-click "Start GeoKit Live Bridge" inside GeoKit_Live_Bridge.pyt
  Option B: Paste into ArcGIS Pro Python Window:
      exec(open(r"%USERPROFILE%\.geokit\pro\geokit_pro_bridge.py", encoding="utf-8").read())
"""

import json
import math
import os
import re
import socket
import threading
import traceback

import arcpy

HOST = "127.0.0.1"
PORT = int(os.environ.get("GEOKIT_LIVE_PORT", "9877"))
# geokit version this bridge ships with; `geokit live ping` / `doctor` warn on mismatch.
# Keep equal to Cargo.toml and addin/arcmap/config.xml (tests/python_runner_checks.py).
BRIDGE_VERSION = "3.3.0"


def _source_fingerprint():
    """FNV-1a 64-bit of this file with CRLF read as LF. `geokit live ping` compares it with the
    copy inside the geokit binary, so a bridge from another build is caught even when
    BRIDGE_VERSION is the same. None if the file cannot be read."""
    path = os.path.abspath(__file__)
    if path.lower().endswith((".pyc", ".pyo")):
        path = path[:-1]
    try:
        with open(path, "rb") as fh:
            data = bytearray(fh.read().replace(b"\r\n", b"\n"))
    except (IOError, OSError):
        return None
    h = 0xCBF29CE484222325
    for byte in data:
        h = ((h ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return "%016x" % h


BRIDGE_FINGERPRINT = _source_fingerprint()

_SERVER = None
_SERVER_THREAD = None
_APRX = None  # project handle captured on Pro's main thread (see _current_project)

PALETTES = {
    "hazard": [
        [46, 125, 50, 100],
        [129, 199, 132, 100],
        [255, 241, 118, 100],
        [255, 167, 38, 100],
        [211, 47, 47, 100],
    ],
    "hazard5": [
        [27, 94, 32, 100],
        [102, 187, 106, 100],
        [255, 238, 88, 100],
        [251, 140, 0, 100],
        [198, 40, 40, 100],
    ],
    "hazard-pastel": [
        [82, 183, 136, 100],
        [183, 228, 199, 100],
        [255, 230, 109, 100],
        [244, 162, 97, 100],
        [230, 57, 70, 100],
    ],
    "viridis": [
        [68, 1, 84, 100],
        [59, 82, 139, 100],
        [33, 145, 140, 100],
        [94, 201, 98, 100],
        [253, 231, 37, 100],
    ],
    "blue": [
        [227, 242, 253, 100],
        [144, 202, 249, 100],
        [66, 165, 245, 100],
        [25, 118, 210, 100],
        [13, 71, 161, 100],
    ],
    "earth": [
        [46, 125, 50, 100],
        [156, 204, 101, 100],
        [255, 245, 157, 100],
        [215, 168, 110, 100],
        [141, 110, 99, 100],
    ],
    "terrain": [
        [46, 125, 50, 100],
        [139, 195, 74, 100],
        [255, 238, 88, 100],
        [245, 124, 0, 100],
        [121, 85, 72, 100],
        [245, 245, 245, 100],
    ],
    "gray": [
        [30, 30, 30, 100],
        [140, 140, 140, 100],
        [245, 245, 245, 100],
    ],
    "category": [
        [31, 119, 180, 100],
        [255, 127, 14, 100],
        [44, 160, 44, 100],
        [214, 39, 40, 100],
        [148, 103, 189, 100],
        [140, 86, 75, 100],
        [227, 119, 194, 100],
        [23, 190, 207, 100],
    ],
    "klhk": [
        [0, 68, 27, 100], [27, 120, 55, 100], [0, 104, 55, 100], [49, 163, 84, 100],
        [0, 90, 50, 100], [65, 171, 93, 100], [116, 196, 118, 100], [194, 230, 153, 100],
        [161, 217, 155, 100], [230, 245, 152, 100], [184, 225, 134, 100], [254, 224, 139, 100],
        [253, 174, 97, 100], [204, 255, 102, 100], [107, 174, 214, 100], [227, 26, 28, 100],
        [245, 222, 179, 100], [140, 81, 10, 100], [99, 99, 99, 100], [251, 154, 153, 100],
        [127, 205, 187, 100], [33, 113, 181, 100], [247, 247, 247, 100],
    ],
}

KLHK_CLASS_COLORS = [
    (("hutan lahan kering primer", "hutan primer"), [0, 68, 27, 100]),
    (("hutan lahan kering sekunder", "hutan sekunder"), [27, 120, 55, 100]),
    (("mangrove primer",), [0, 104, 55, 100]),
    (("mangrove sekunder", "mangrove", "bakau"), [49, 163, 84, 100]),
    (("hutan rawa primer",), [0, 90, 50, 100]),
    (("hutan rawa sekunder", "hutan rawa"), [65, 171, 93, 100]),
    (("hutan tanaman", "hutan industri", "hti"), [116, 196, 118, 100]),
    (("hutan", "forest"), [27, 120, 55, 100]),
    (("belukar rawa", "semak rawa"), [161, 217, 155, 100]),
    (("semak", "belukar", "shrub"), [194, 230, 153, 100]),
    (("savana", "sabana", "padang rumput", "rumput"), [230, 245, 152, 100]),
    (("perkebunan", "kebun", "plantation"), [184, 225, 134, 100]),
    (("lahan kering campur", "pertanian campur"), [253, 174, 97, 100]),
    (("pertanian lahan kering", "ladang", "tegalan"), [254, 224, 139, 100]),
    (("sawah", "padi", "rice"), [204, 255, 102, 100]),
    (("tambak", "empang", "kolam"), [107, 174, 214, 100]),
    (("permukiman", "pemukiman", "terbangun", "urban", "built"), [227, 26, 28, 100]),
    (("terbuka", "kosong", "gundul", "bare"), [245, 222, 179, 100]),
    (("tambang", "pertambangan", "mining"), [140, 81, 10, 100]),
    (("bandara", "pelabuhan"), [99, 99, 99, 100]),
    (("transmigrasi",), [251, 154, 153, 100]),
    (("rawa", "swamp", "wetland"), [127, 205, 187, 100]),
    (("tubuh air", "badan air", "perairan", "danau", "waduk", "sungai", "water"), [33, 113, 181, 100]),
    (("awan", "cloud"), [247, 247, 247, 100]),
]

HAZARD_RANK = {
    "sangat rendah": 1,
    "rendah": 2,
    "sedang": 3,
    "tinggi": 4,
    "sangat tinggi": 5,
    "very low": 1,
    "low": 2,
    "medium": 3,
    "moderate": 3,
    "high": 4,
    "very high": 5,
}


def _parse_hex(h):
    """RGBA of #RRGGBB or #RGB; anything else is refused (it used to turn blue silently)."""
    s = (h or "").strip().lstrip("#")
    if len(s) == 3:
        s = "".join(c * 2 for c in s)
    if len(s) != 6 or any(c not in "0123456789abcdefABCDEF" for c in s):
        raise ValueError(f"Invalid hex color: '{h}' (expected #RRGGBB or #RGB).")
    return [int(s[0:2], 16), int(s[2:4], 16), int(s[4:6], 16), 100]


def _colorbrewer_palette(by_count, n):
    """The ColorBrewer palette made for exactly `n` classes (`by_count`: class count -> hex list,
    sent by GeoKit for --preset colorbrewer-<scheme>); no interpolation."""
    key = str(n)
    if key not in by_count:
        ns = sorted(int(k) for k in by_count)
        raise ValueError(f"This ColorBrewer scheme has palettes for {ns[0]} to {ns[-1]} classes; "
                         f"the layer has {n}.")
    return [_parse_hex(c) for c in by_count[key]]


def _resolve_stretch_stops(preset, custom_colors=None):
    """Resolve ordered RGBA stops for continuous raster stretch."""
    if isinstance(custom_colors, dict):
        raise ValueError("ColorBrewer schemes are made for classed maps; use --mode graduated or "
                         "unique, not a continuous stretch.")
    if custom_colors:
        stops = [_parse_hex(c) for c in str(custom_colors).split(",") if c.strip()]
        if len(stops) < 2:
            raise ValueError("Custom --colors for raster stretch must contain at least 2 hex colors.")
        return stops
    key = (preset or "hazard-pastel").strip().lower()
    if key in ("klhk", "lulc-klhk", "tutupan-lahan", "category"):
        raise ValueError(f"Preset '{key}' is discrete/categorical and cannot be used for continuous raster stretch.")
    if key not in PALETTES:
        avail = ", ".join(sorted(k for k in PALETTES if k not in ("klhk", "category")))
        raise ValueError(f"Unknown stretch preset '{preset}'; expected one of: {avail}.")
    return [list(c) for c in PALETTES[key]]


def _build_raster_stretch_ramp(stops, min_val, max_val, midpoint=None):
    """Build sub-ramp color pairs and piecewise CIMMultipartColorRamp weights for [min_val, max_val]."""
    if len(stops) < 2:
        raise ValueError("Raster stretch needs at least 2 color stops.")
    lo = float(min_val)
    hi = float(max_val)
    if not (math.isfinite(lo) and math.isfinite(hi)) or lo >= hi:
        raise ValueError(f"Raster stretch requires finite min < max (got min={min_val}, max={max_val}).")
    pairs = [(list(stops[i]), list(stops[i + 1])) for i in range(len(stops) - 1)]
    if midpoint is None:
        return pairs, [1.0] * len(pairs)
    mid = float(midpoint)
    if not math.isfinite(mid) or not (lo < mid < hi):
        raise ValueError(f"Raster stretch --midpoint ({midpoint}) must satisfy min ({min_val}) < midpoint < max ({max_val}).")
    if len(stops) < 3 or len(stops) % 2 == 0:
        raise ValueError(
            f"--midpoint requires an odd number of color stops >= 3 (got {len(stops)}) "
            "so the center stop maps unambiguously to midpoint."
        )
    mid_idx = len(stops) // 2
    left_w = (mid - lo) / float(mid_idx)
    right_w = (hi - mid) / float(mid_idx)
    return pairs, ([left_w] * mid_idx) + ([right_w] * mid_idx)


# `live style --blend`: GeoKit name -> CIM blendingMode ("Alpha" is Pro's normal mode).
BLEND_MODES = {"normal": "Alpha", "multiply": "Multiply"}


def _apply_blend(lyr, blend):
    """Set the layer's blend mode; multiply lets the layers below (e.g. a hillshade) show through."""
    if blend is None:
        return
    cim = lyr.getDefinition("V3")
    cim.blendingMode = BLEND_MODES[blend]
    lyr.setDefinition(cim)


def _stretch_classes(min_val, max_val, midpoint=None):
    """(value, legend label) of a stretch's three legend classes: min, midpoint (or unlabelled middle), max."""
    def label(v):
        return ("%.6f" % v).rstrip("0").rstrip(".")
    lo, hi = float(min_val), float(max_val)
    mid = (float(midpoint), label(float(midpoint))) if midpoint is not None else ((lo + hi) / 2.0, "")
    return [(lo, label(lo)), mid, (hi, label(hi))]


def _apply_raster_stretch_cim(lyr, stops, min_val, max_val, midpoint=None):
    """Apply a continuous CIMRasterStretchColorizer (MinimumMaximum) via getDefinition/setDefinition('V3')."""
    pairs, weights = _build_raster_stretch_ramp(stops, min_val, max_val, midpoint)
    cim = lyr.getDefinition("V3")
    col = getattr(cim, "colorizer", None)
    if col is None or type(col).__name__ != "CIMRasterStretchColorizer":
        if hasattr(lyr, "symbology"):
            sym = lyr.symbology
            if hasattr(sym, "updateColorizer"):
                sym.updateColorizer("RasterStretchColorizer")
                lyr.symbology = sym
                cim = lyr.getDefinition("V3")
                col = getattr(cim, "colorizer", None)
        if col is None or type(col).__name__ != "CIMRasterStretchColorizer":
            col = arcpy.cim.CreateCIMObjectFromClassName("CIMRasterStretchColorizer", "V3")
            cim.colorizer = col
    ramp = arcpy.cim.CreateCIMObjectFromClassName("CIMMultipartColorRamp", "V3")
    sub_ramps = []
    for c_from, c_to in pairs:
        sub = arcpy.cim.CreateCIMObjectFromClassName("CIMLinearContinuousColorRamp", "V3")
        cs = arcpy.cim.CreateCIMObjectFromClassName("CIMICCColorSpace", "V3")
        cs.url = "Default RGB"
        sub.colorSpace = cs
        fc = arcpy.cim.CreateCIMObjectFromClassName("CIMRGBColor", "V3")
        fc.values = list(c_from)
        tc = arcpy.cim.CreateCIMObjectFromClassName("CIMRGBColor", "V3")
        tc.values = list(c_to)
        sub.fromColor = fc
        sub.toColor = tc
        sub_ramps.append(sub)
    ramp.colorRamps = sub_ramps
    ramp.weights = weights
    col.colorRamp = ramp
    col.stretchType = "MinimumMaximum"
    col.useCustomStretchMinMax = True
    col.customStretchMin = float(min_val)
    col.customStretchMax = float(max_val)
    # Pro draws a MinimumMaximum stretch from stretchStats (by default the dataset's own min/max)
    # and ignores customStretchMin/Max, so the requested bounds go into the statistics as well.
    stats = getattr(col, "stretchStats", None)
    if stats is None:
        stats = arcpy.cim.CreateCIMObjectFromClassName("StatsHistogram", "V3")
        col.stretchStats = stats
    stats.min, stats.max = float(min_val), float(max_val)
    col.statsType = "GlobalStats"
    # Legend labels: otherwise Pro keeps the dataset min/max it computed.
    classes = []
    for value, text in _stretch_classes(min_val, max_val, midpoint):
        sc = arcpy.cim.CreateCIMObjectFromClassName("CIMRasterStretchClass", "V3")
        sc.value, sc.label = value, text
        classes.append(sc)
    col.stretchClasses = classes
    lyr.setDefinition(cim)
    return weights


def _match_klhk_rgba(label, idx):
    low = str(label or "").strip().lower()
    for keys, rgba in KLHK_CLASS_COLORS:
        if any(k in low for k in keys):
            return list(rgba)
    base = PALETTES["klhk"]
    return list(base[idx % len(base)])


def _sample_palette(preset, n, custom_colors=None, labels=None):
    if isinstance(custom_colors, dict):
        return _colorbrewer_palette(custom_colors, n)
    if custom_colors:
        stops = [_parse_hex(c) for c in custom_colors.split(",") if c.strip()]
    else:
        key = (preset or "hazard-pastel").lower()
        if key in ("klhk", "lulc-klhk", "tutupan-lahan"):
            if labels:
                return [_match_klhk_rgba(lbl, i) for i, lbl in enumerate(labels)]
            base = PALETTES["klhk"]
            return [base[i % len(base)] for i in range(max(1, n))]
        if key == "category":
            base = PALETTES["category"]
            return [base[i % len(base)] for i in range(max(1, n))]
        stops = PALETTES.get(key, PALETTES["hazard-pastel"])
    if n <= 1:
        return [stops[0]]
    if n == len(stops):
        return list(stops)
    out = []
    max_i = float(len(stops) - 1)
    for i in range(n):
        t = (float(i) / float(n - 1)) * max_i
        lo = int(t)
        hi = min(lo + 1, len(stops) - 1)
        f = t - lo
        out.append([
            int(round(stops[lo][0] + (stops[hi][0] - stops[lo][0]) * f)),
            int(round(stops[lo][1] + (stops[hi][1] - stops[lo][1]) * f)),
            int(round(stops[lo][2] + (stops[hi][2] - stops[lo][2]) * f)),
            100,
        ])
    return out


def _current_project():
    # ArcGISProject("CURRENT") raises OSError('CURRENT') on any thread other than Pro's
    # main/Python thread, and every request runs on a socket worker thread. A project object
    # created on the main thread in start_bridge() does work from the workers, so reuse it.
    try:
        return arcpy.mp.ArcGISProject("CURRENT")
    except OSError:
        if _APRX is None:
            raise RuntimeError(
                "GeoKit Pro Bridge has no project handle; restart it from ArcGIS Pro "
                "(toolbox `Start GeoKit Live Bridge` or the Python window)."
            )
        return _APRX


PAPER_MM = {"a4": (297.0, 210.0), "a3": (420.0, 297.0), "a2": (594.0, 420.0), "a1": (841.0, 594.0), "a0": (1189.0, 841.0)}


def _named(items, name):
    """Exact (case-sensitive) name match; Pro's list*(wildcard) would treat * and ? specially."""
    return next((it for it in items if it.name == name), None)


def _frames_for(lyt, m):
    """Map frames of `lyt` that show map `m`."""
    return [f for f in lyt.listElements("MAPFRAME_ELEMENT") if getattr(f, "map", None) is not None and f.map.name == m.name]


# Name prefix of the layouts built by geokit_pro_layout.py (its LAYOUT_PREFIX + " - ").
LABEL_HALO_SIZE_PT = 1.5  # same as the ArcMap add-in (symbology.set_label_halo)
LABEL_HALO_RGBA = [255, 255, 255, 100]
_DATA_PARAM_KINDS = ("Layer", "Table", "Feature", "Raster", "Dataset")

PERKABIG_LAYOUT_PREFIX = "GeoKit PerKaBIG - "
# Layouts imported by geokit_pro_layout_esri.py: "GeoKit Esri - <template> - <map>".
ESRI_LAYOUT_PREFIX = "GeoKit Esri - "
# Layouts built by geokit_pro_layout_sni.py (its LAYOUT_PREFIX values + " - "): "<prefix><map>".
SNI_LAYOUT_PREFIXES = ("GeoKit RBI - ", "GeoKit KLHK - ", "GeoKit Geologi - ")


def _target_map(aprx, req):
    """The map a request works on: --map by name, else the active map, else the map of the only
    map frame of the active layout. Never a guess: an unrelated map would be edited silently."""
    want = (req.get("map") or "").strip()
    if want:
        m = _named(aprx.listMaps(), want)
        if m is None:
            raise RuntimeError(f"Map not found: {want}. Maps: {', '.join(x.name for x in aprx.listMaps()) or '(none)'}")
        return m
    if aprx.activeMap is not None:
        return aprx.activeMap
    av = aprx.activeView
    frames = av.listElements("MAPFRAME_ELEMENT") if hasattr(av, "listElements") else []
    maps = {f.map.name: f.map for f in frames if getattr(f, "map", None) is not None}
    if len(maps) == 1:
        return next(iter(maps.values()))
    # A GeoKit PerKaBIG layout ("GeoKit PerKaBIG - <map>") also frames its inset maps: its main
    # map is the one in its name, so it can be rebuilt from its own view.
    av_name = getattr(av, "name", "") or ""
    for prefix in (PERKABIG_LAYOUT_PREFIX,) + SNI_LAYOUT_PREFIXES:
        if av_name.startswith(prefix):
            named = _named(aprx.listMaps(), av_name[len(prefix):])
            if named is not None:
                return named
    # A GeoKit Esri layout also frames the template's overview basemap (template names hold no " - ").
    if av_name.startswith(ESRI_LAYOUT_PREFIX) and " - " in av_name[len(ESRI_LAYOUT_PREFIX):]:
        named = _named(aprx.listMaps(), av_name[len(ESRI_LAYOUT_PREFIX):].split(" - ", 1)[1])
        if named is not None:
            return named
    raise RuntimeError("No active map: open a map view in ArcGIS Pro or pass --map <name>.")


def _get_aprx_and_map(req=None):
    aprx = _current_project()
    return aprx, _target_map(aprx, req or {})


def _map_view(aprx, m):
    """The active map view of `m`, opening it when another view is active (Pro 3.0+ openView)."""
    av = aprx.activeView
    if type(av).__name__ == "MapView" and av.map.name == m.name:
        return av
    try:
        m.openView()
        av = aprx.activeView
    except Exception as exc:  # older Pro or a UI call refused off the main thread
        raise RuntimeError(f"Map '{m.name}' is not the active view and could not be opened ({exc}). Click its tab in ArcGIS Pro and retry.")
    if type(av).__name__ != "MapView" or av.map.name != m.name:
        raise RuntimeError(f"Map '{m.name}' is not the active view. Click its tab in ArcGIS Pro and retry.")
    return av


def _target_layout(aprx, m, req, need_map=True):
    """--layout by name, else the active layout, else the only layout with a frame showing `m`.
    With need_map the layout must have a frame showing `m` (atlas pages are drawn in it)."""
    layouts = aprx.listLayouts()
    names = ", ".join(l.name for l in layouts) or "(none)"
    want = (req.get("layout") or "").strip()
    if want:
        lyt = _named(layouts, want)
        if lyt is None:
            raise RuntimeError(f"Layout not found: {want}. Layouts: {names}")
    else:
        av = aprx.activeView
        lyt = av if hasattr(av, "listElements") else None
        if lyt is None:
            showing = [l for l in layouts if _frames_for(l, m)]
            if len(showing) == 1:
                lyt = showing[0]
            elif not showing:
                raise RuntimeError(f"No layout shows map '{m.name}'. Create one with `geokit live create-layout --name <name>` or pass --layout.")
            else:
                raise RuntimeError(f"Several layouts show map '{m.name}' ({', '.join(l.name for l in showing)}): pass --layout.")
    if need_map and not _frames_for(lyt, m):
        raise RuntimeError(f"Layout '{lyt.name}' has no map frame showing map '{m.name}'. Pass --layout or --map.")
    return lyt


def _long_name(lyr):
    """Group path of a layer (Group, Sub and name joined by backslashes); its name where there is none."""
    return getattr(lyr, "longName", None) or lyr.name


def _find_layer(m, name):
    """Exact match only; a near miss is never used but named in the error (audit T8)."""
    lyr = _find_layer_exact(m, name)
    if lyr is None and (name or "").strip():
        want = name.strip().lower()
        near = [_long_name(l).replace("\\", "/") for l in m.listLayers()
                if want in (l.name or "").lower()][:5]
        if near:
            raise ValueError("Layer not found: '%s' (exact name needed). Did you mean: %s?" % (
                name, ", ".join(near)))
    return lyr


def _layer_fields(lyr):
    """Fields of a feature layer. Requests run on worker threads, where
    arcpy.ListFields(<Layer>) raises OSError('"name" does not exist'); the data source works."""
    if lyr.supports("DATASOURCE") and lyr.dataSource:
        return arcpy.ListFields(lyr.dataSource)
    return arcpy.ListFields(lyr)


def _group_parts(path):
    return [p.strip() for p in re.split(r"[\\/]", path or "") if p.strip()]


def _find_group(m, parts):
    want = "\\".join(parts).lower()
    for lyr in m.listLayers():
        if lyr.isGroupLayer and (lyr.longName or "").lower() == want:
            return lyr
    return None


def _ensure_group(m, path):
    """Return the group layer at `path` ("A/B"), creating each missing level."""
    parts = _group_parts(path)
    if not parts:
        raise ValueError("Group name must not be empty.")
    if not hasattr(m, "createGroupLayer"):
        raise RuntimeError("Creating group layers needs ArcGIS Pro 3.x (Map.createGroupLayer).")
    parent = None
    for i in range(len(parts)):
        grp = _find_group(m, parts[: i + 1])
        if grp is None:
            grp = m.createGroupLayer(parts[i], parent)
        parent = grp
    return parent


def _shape_type(lyr):
    """Geometry type of a feature layer ("Polyline", "Polygon", "Point", ...); "" if unknown.
    Described through the data source, as in _layer_fields: requests run on worker threads."""
    try:
        src = lyr.dataSource if lyr.supports("DATASOURCE") and lyr.dataSource else lyr
        return str(getattr(arcpy.Describe(src), "shapeType", "") or "")
    except Exception as exc:
        # styling a line as a polygon would give it width 0 and hide it
        raise RuntimeError(f"Cannot read the geometry type of '{lyr.name}': {exc}") from exc


def _class_order(req):
    """Class names from `classes`, in the order the colors are given."""
    return [c.strip() for c in str(req.get("classes") or "").split(",") if c.strip()]


def _item_key(item):
    """Class value of a unique-value item as text (`3.0` -> `3`), to match `classes`."""
    value = item.values[0] if getattr(item, "values", None) else item.label
    if isinstance(value, (list, tuple)):
        value = value[0] if value else item.label
    key = str(value)
    return key[:-2] if key.endswith(".0") else key


def _class_colors(preset, items, order, custom_colors):
    """Colors of sorted unique-value items. With `classes`, the palette spans every listed
    class and each class keeps the color of its position, so a class missing from the data
    does not shift the others (Sedang stays yellow when no cell is Rendah); values not
    listed take the colors after them."""
    if not order:
        return _sample_palette(preset, len(items), custom_colors, labels=[it.label for it in items])
    extra = [it.label for it in items if _item_key(it) not in order]
    palette = _sample_palette(preset, len(order) + len(extra), custom_colors, labels=order + extra)
    cols, nxt = [], len(order)
    for it in items:
        key = _item_key(it)
        if key in order:
            cols.append(palette[order.index(key)])
        else:
            cols.append(palette[nxt])
            nxt += 1
    return cols


def _feature_class_rank(item, order):
    """Sort key for unique-value items: `classes` order first, then hazard rank, then label."""
    key = _item_key(item)
    if key in order:
        return (0, order.index(key), "")
    return (1, HAZARD_RANK.get(str(item.label).lower(), 999), str(item.label))


# `--marker` -> point symbol of the ArcGIS 2D style (names checked in ArcGIS Pro 3.x)
PRO_MARKERS = {"circle": "Circle 1", "square": "Square 1", "diamond": "Diamond 1",
               "cross": "Cross 1", "x": "X Marker"}


def _style_class_symbol(symbol, rgb, shape, req):
    """Color one class symbol. On a line symbol `outlineWidth` is the stroke width itself
    (0 would hide the line), so lines get `width` as their size; points get `marker` and
    `size`; points and polygons get the outline."""
    if shape in ("Point", "Multipoint"):
        marker = (req.get("marker") or "circle").lower()
        if marker not in PRO_MARKERS:
            raise ValueError(f"Unknown marker '{marker}': use one of {', '.join(PRO_MARKERS)}.")
        symbol.applySymbolFromGallery(PRO_MARKERS[marker])  # first: it resets colour and size
    symbol.color = {"RGB": rgb}
    if shape == "Polyline":
        symbol.size = float(req.get("width") or 1.4)
        return
    if shape in ("Point", "Multipoint"):
        symbol.size = float(req.get("size") or 7.0)
    symbol.outlineWidth = float(req.get("outline_width") or 0.0)
    if req.get("outline_color"):
        symbol.outlineColor = {"RGB": _parse_hex(req["outline_color"])}


def _load_layout_module(module="geokit_pro_layout"):
    """<module>.py next to this file, read fresh on every call so a reinstall applies without
    restarting the bridge. Started with exec() in the Python window there is no __file__: then the
    default install folder is used."""
    import importlib.util
    here = globals().get("__file__")
    folder = os.path.dirname(os.path.abspath(here)) if here else os.path.join(
        os.path.expanduser("~"), ".geokit", "pro")
    path = os.path.join(folder, module + ".py")
    if not os.path.exists(path):
        return None
    spec = importlib.util.spec_from_file_location(module, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _layout_opts(aprx, m, req):
    """Request values for a layout generator, plus the zoom layer object or the extent of the
    map's active view. Raises when --zoom-layer names no layer."""
    opts = dict(req)
    zoom = req.get("zoom_layer")
    if zoom:
        lyr = _find_layer(m, zoom)
        if lyr is None:
            raise RuntimeError("Layer not found: %s" % zoom)
        opts["zoom_layer_obj"] = lyr
    else:
        mv = aprx.activeView
        if type(mv).__name__ == "MapView" and mv.map.name == m.name:
            e = mv.camera.getExtent()
            opts["view_extent"] = (e.XMin, e.YMin, e.XMax, e.YMax)
    opts["hide_legend"] = [n.strip() for n in str(req.get("hide_legend") or "").split(",") if n.strip()]
    return opts


def _generated_layout(aprx, m, req, module, build):
    lay = _load_layout_module(module)
    if lay is None:
        return {"ok": False, "error": "%s.py is missing next to the bridge: "
                                      "run `geokit live install-pro-bridge` again." % module}
    try:
        opts = _layout_opts(aprx, m, req)
    except RuntimeError as exc:
        return {"ok": False, "error": str(exc)}
    return getattr(lay, build)(arcpy, aprx, m, opts)


def _split_gpkg_path(path):
    """Split '<file>.gpkg[/layer]' into (gpkg_file, sublayer_or_none); (None, None) otherwise."""
    raw = (path or "").strip()
    m_sub = re.match(r"^(.*\.gpkg)[\\/](.+)$", raw, re.IGNORECASE)
    if m_sub:
        return m_sub.group(1), m_sub.group(2).strip()
    if raw.lower().endswith(".gpkg"):
        return raw, None
    return None, None


def _gpkg_datasets(gpkg_path):
    """List feature classes, tables and rasters inside a GeoPackage via arcpy.da.Walk."""
    found = []
    seen = set()
    for _dp, _dn, names in arcpy.da.Walk(gpkg_path, datatype=["FeatureClass", "Table", "RasterDataset"]):
        for nm in names:
            key = nm.lower()
            if key not in seen:
                seen.add(key)
                found.append(nm)
    return sorted(found)


def _resolve_gpkg_target(path, list_fn=None):
    """Resolve a .gpkg path or .gpkg/<layer> specifier into a full ArcGIS Pro dataset path."""
    gpkg_path, sub = _split_gpkg_path(path)
    if gpkg_path is None:
        return None
    if not os.path.isfile(gpkg_path):
        raise ValueError(f"GeoPackage not found: '{gpkg_path}'.")
    datasets = _gpkg_datasets(gpkg_path) if list_fn is None else list(list_fn(gpkg_path))
    if not datasets:
        raise ValueError(f"GeoPackage '{gpkg_path}' contains no feature classes, tables or rasters.")
    if sub is None:
        if len(datasets) == 1:
            return os.path.join(gpkg_path, datasets[0])
        raise ValueError(
            f"GeoPackage '{gpkg_path}' contains {len(datasets)} layers ({', '.join(datasets)}). "
            f"Target one layer explicitly, e.g. '{gpkg_path}/{datasets[0]}' or '{gpkg_path}\\{datasets[0]}'."
        )
    want = sub.strip().lstrip("\\/").lower()
    if not want:
        raise ValueError(f"Empty layer name in GeoPackage path: '{path}'.")
    exact = [d for d in datasets if d.lower() == want]
    if len(exact) == 1:
        return os.path.join(gpkg_path, exact[0])
    if "." not in want:
        short_hits = [d for d in datasets if d.split(".", 1)[-1].lower() == want]
        if len(short_hits) == 1:
            return os.path.join(gpkg_path, short_hits[0])
        if len(short_hits) > 1:
            raise ValueError(f"Layer name '{sub}' is ambiguous in '{gpkg_path}': {', '.join(short_hits)}")
    raise ValueError(f"Layer '{sub}' not found in GeoPackage '{gpkg_path}'. Available: {', '.join(datasets)}")


def _find_layer_exact(m, name):
    """The one layer named `name` (case ignored) or at group path 'Group/Sub/layer' (/ or \\).
    Matches the literal full layer name first before splitting on '/' as a group separator (audit T13),
    and refuses when multiple layers or both interpretations match different layers (audit T8)."""
    raw = (name or "").strip().lower()
    if not raw:
        return None
    all_layers = m.listLayers()
    direct_hits = [
        l for l in all_layers
        if (l.name or "").strip().lower() == raw or _long_name(l).strip().lower() == raw
    ]
    target = "\\".join(_group_parts(name)).lower()
    group_hits = [
        l for l in all_layers
        if (target and _long_name(l).lower() == target)
        or _long_name(l).replace("\\", "/").lower() == raw
    ]
    seen = set()
    hits = []
    for lyr in direct_hits + group_hits:
        if id(lyr) not in seen:
            seen.add(id(lyr))
            hits.append(lyr)
    if len(hits) > 1:
        labels = [_long_name(l).replace("\\", "/") for l in hits]
        if len(set(labels)) < len(hits):
            labels = [_long_name(l) for l in hits]
        raise ValueError("%d layers match '%s': give the group path, one of: %s" % (
            len(hits), name, ", ".join(labels)))
    return hits[0] if hits else None


def _layer_arg(m, value):
    """An argument that is exactly a layer's name becomes that layer's data source: requests run on a
    worker thread, where geoprocessing does not see the map's layers by name. A layer whose
    definition query or selection that swap would drop is refused rather than read whole."""
    if m is None or not isinstance(value, str) or not value.strip():
        return value, None
    lyr = _find_layer_exact(m, value)
    if lyr is None or not lyr.supports("DATASOURCE") or not lyr.dataSource:
        return value, None
    if lyr.supports("DEFINITIONQUERY") and lyr.definitionQuery:
        raise ValueError(f"Layer '{lyr.name}' has a definition query ({lyr.definitionQuery}); the tool "
                         f"would read every feature of {lyr.dataSource}. Clear it, or pass a filtered copy.")
    if lyr.isFeatureLayer and lyr.getSelectionSet():
        raise ValueError(f"Layer '{lyr.name}' has selected features; the tool would read every feature "
                         f"of {lyr.dataSource}. Clear the selection, or pass a copy of it.")
    return lyr.dataSource, lyr.name


def _norm_path(p):
    # realpath expands 8.3 short names (PROGRA~1), so an input given short still matches the tool's output
    return os.path.normcase(os.path.realpath(str(p)))


def _add_new_outputs(m, res, existed_before):
    """Add a tool's new dataset outputs to the map, as ArcMap's addOutputsToMap does. An output that
    existed before the run (Add Field returns its input) and a non-dataset value are skipped."""
    added, not_added = [], []
    for i in range(res.outputCount):
        out = str(res.getOutput(i))
        if not out or _norm_path(out) in existed_before or not arcpy.Exists(out):
            continue
        try:
            added.append(m.addDataFromPath(out).name)
        except Exception as exc:
            not_added.append(f"{out}: {exc}")
    return added, not_added


def _style_label_text(lyr, font_size, halo):
    """Font size and white halo of every label class, through CIM: showLabels alone keeps Pro's defaults."""
    cim = lyr.getDefinition("V3")
    for lc in cim.labelClasses or []:
        ts = lc.textSymbol.symbol
        ts.height = font_size
        if halo:
            color = arcpy.cim.CreateCIMObjectFromClassName("CIMRGBColor", "V3")
            color.values = list(LABEL_HALO_RGBA)
            fill = arcpy.cim.CreateCIMObjectFromClassName("CIMSolidFill", "V3")
            fill.color = color
            poly = arcpy.cim.CreateCIMObjectFromClassName("CIMPolygonSymbol", "V3")
            poly.symbolLayers = [fill]
            ts.haloSize = LABEL_HALO_SIZE_PT
            ts.haloSymbol = poly
        else:
            ts.haloSymbol = None
    lyr.setDefinition(cim)


def _move_into_group(m, lyr, grp, position="BOTTOM"):
    """addLayerToGroup adds a copy, so remove the original afterwards."""
    if lyr.longName == grp.longName or grp.longName.lower().startswith(lyr.longName.lower() + "\\"):
        raise ValueError("Cannot move group '%s' into itself." % lyr.longName)
    name = lyr.name
    m.addLayerToGroup(grp, lyr, position)
    m.removeLayer(lyr)
    for sub in grp.listLayers():
        if sub.name == name and (sub.longName or "").lower() == (grp.longName + "\\" + name).lower():
            return sub
    raise RuntimeError("Layer '%s' was not found in group '%s' after the move." % (name, grp.longName))


def _get_cim(lyr):
    for ver in ("V3", "V2"):
        try:
            return lyr.getDefinition(ver), ver
        except Exception:
            continue  # try the older CIM version; None, None when neither is readable
    return None, None


def _pro_atlas_sanitize_filename(val, prefix=""):
    clean_val = re.sub(r'[\\/:*?"<>|\s]+', "_", str(val).strip())
    clean_val = re.sub(r"_+", "_", clean_val).strip("_.") or "page"
    raw_pref = str(prefix or "").strip()
    if raw_pref:
        clean_pref = re.sub(r'[\\/:*?"<>|\s]+', "_", raw_pref)
        clean_pref = re.sub(r"_+", "_", clean_pref).lstrip("_.")
        if clean_pref and not clean_pref.endswith(("_", "-")):
            clean_pref += "_"
        return clean_pref + clean_val
    return clean_val


def _view_label(av):
    if av is None:
        return None
    if type(av).__name__ == "MapView":
        return f"map:{av.map.name}"
    if hasattr(av, "listElements"):
        return f"layout:{av.name}"
    return type(av).__name__


def _spatial_ref(wkid):
    """arcpy.SpatialReference for a WKID; ValueError naming the code when Pro does not know it."""
    try:
        return arcpy.SpatialReference(int(wkid))
    except Exception as exc:  # arcpy raises RuntimeError, int() TypeError/ValueError
        raise ValueError(f"Unknown coordinate system WKID '{wkid}' ({exc}). Use an EPSG/Esri code, "
                         "for example 32748 for WGS 84 / UTM zone 48S.")


def _handle_views(action, req):
    """create_map, create_layout, activate_view (ArcGIS Pro 3.0+ for openView)."""
    aprx = _current_project()
    name = (req.get("name") or "").strip()
    if not name:
        return {"ok": False, "error": "Missing required parameter: name."}
    maps, layouts = aprx.listMaps(), aprx.listLayouts()
    if action == "activate_view":
        hits = [x for x in (_named(maps, name), _named(layouts, name)) if x is not None]
        if not hits:
            return {"ok": False, "error": f"No map or layout named '{name}'. Maps: {', '.join(x.name for x in maps)}; layouts: {', '.join(x.name for x in layouts) or '(none)'}"}
        if len(hits) > 1:
            return {"ok": False, "error": f"Both a map and a layout are named '{name}'; rename one in ArcGIS Pro."}
        hits[0].openView()
        return {"ok": True, "activated": name, "kind": "layout" if hits[0] in layouts else "map"}
    if _named(maps, name) is not None or _named(layouts, name) is not None:
        return {"ok": False, "error": f"A map or layout named '{name}' already exists; choose another name."}
    if action == "create_map":
        try:
            sr = _spatial_ref(req["crs"]) if req.get("crs") is not None else None
        except ValueError as exc:
            return {"ok": False, "error": str(exc)}
        new_m = aprx.createMap(name, "MAP")
        if sr is not None:
            new_m.spatialReference = sr
        if req.get("activate"):
            new_m.openView()
        return {"ok": True, "created": "map", "name": new_m.name, "crs": new_m.spatialReference.name}
    paper = (req.get("paper") or "a4").lower()
    if paper not in PAPER_MM:
        return {"ok": False, "error": f"Unknown paper '{paper}' (use a4, a3, a2, a1 or a0)."}
    w, h = PAPER_MM[paper]
    if (req.get("orientation") or "landscape").lower() == "portrait":
        w, h = h, w
    margin = float(req.get("margin_mm") if req.get("margin_mm") is not None else 10.0)
    if not (0 <= margin < min(w, h) / 2):
        return {"ok": False, "error": f"margin_mm {margin} does not fit a {paper} page."}
    m = _target_map(aprx, req)
    lyt = aprx.createLayout(w, h, "MILLIMETER", name)
    mf = lyt.createMapFrame(arcpy.Extent(margin, margin, w - margin, h - margin), m, "Map Frame")
    try:
        mf.zoomToAllLayers()
    except Exception:
        pass  # an empty map keeps the frame's default extent
    if req.get("activate"):
        lyt.openView()
    return {"ok": True, "created": "layout", "name": lyt.name, "map": m.name, "page_mm": [w, h], "margin_mm": margin}


# --- live model-info / model-run (same helpers as the arcpy runner) ---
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


def _handle_model(action, req):
    """model_info / model_run: ModelBuilder models and script tools of a toolbox (`geokit live model-*`)."""
    try:
        tb, alias = _import_model_toolbox(req.get("toolbox"))
        want = (req.get("tool") or "").strip()
        if action == "model_info":
            tools = [_model_pick_tool(tb, want)] if want else _model_tools(tb)
            return {"ok": True, "toolbox": req.get("toolbox"), "alias": alias,
                    "tools": [{"tool": t, "params": _model_params(alias, t)} for t in tools]}
        _model_pick_tool(tb, want)
        params = _model_params(alias, want)
        kwargs, inputs, outputs = _model_kwargs(params, req.get("params") or [])
        target_map = _get_aprx_and_map(req)[1]
        resolved = {}
        for p in params:
            if p["direction"] == "Output" or p["name"] not in kwargs:
                continue
            if not any(k in (p["datatype"] or "") for k in _DATA_PARAM_KINDS):
                continue
            value, layer_name = _layer_arg(target_map, kwargs[p["name"]])
            if layer_name:
                resolved[layer_name] = value
                kwargs[p["name"]] = value
        inputs = [kwargs[p["name"]] for p in params if p["direction"] != "Output" and p["name"] in kwargs]
        overwrite = bool(req.get("overwrite", False))
        norm = lambda p: os.path.normcase(os.path.abspath(str(p)))
        for out in outputs:
            if any(norm(out) == norm(i) for i in inputs if isinstance(i, str)):
                raise ValueError(f"Refusing to overwrite input/reference dataset: {out}")
            if not overwrite and arcpy.Exists(out):
                raise ValueError(f"Output already exists: {out}. Pass --overwrite to replace it.")
        m = target_map if req.get("add_to_map", True) else None
    except (ValueError, RuntimeError) as exc:
        return {"ok": False, "error": str(exc)}
    for ext in ("Spatial", "3D", "Network"):
        try:
            if arcpy.CheckExtension(ext) == "Available":
                arcpy.CheckOutExtension(ext)
        except Exception:
            pass  # best effort: a tool that needs a missing licence fails with its own error
    prev_ow = arcpy.env.overwriteOutput
    arcpy.env.overwriteOutput = overwrite
    try:
        res = getattr(tb, want)(**kwargs)
    except Exception as exc:
        msg = f"{arcpy.GetMessages(2) or ''} {exc}"
        return {"ok": False, "error": f"Model '{want}' failed: {arcpy.GetMessages(2) or exc}"
                + _locked_output_hint(m, outputs) + _current_project_hint(msg)}
    finally:
        arcpy.env.overwriteOutput = prev_ow
    outs = [str(res.getOutput(i)) for i in range(res.outputCount)]
    added, not_added = [], []
    for out in outputs:
        if m is None or not arcpy.Exists(out):
            continue
        try:
            added.append(m.addDataFromPath(out).name)
        except Exception as exc:
            not_added.append(f"{out}: {exc}")
    return {"ok": True, "tool": want, "outputs": [o for o in outs if o], "messages": res.getMessages(),
            "map": m.name if m is not None else None, "added": added, "not_added": not_added,
            "layers_resolved": resolved}


def _current_project_hint(message):
    """A script tool that opens ArcGISProject("CURRENT") fails off Pro's main thread, as model-run runs it."""
    if not re.search(r"\bCURRENT\b", message):
        return ""
    return (" The tool opens arcpy.mp.ArcGISProject('CURRENT'), which only works when it runs from Pro's own "
            "Geoprocessing pane, not through the GeoKit bridge. Run it from Pro, or give the tool the .aprx path "
            "as a parameter (save the project first) instead of 'CURRENT'.")


def _locked_output_hint(m, outputs):
    """Pro locks a dataset shown in a map, so overwriting it fails with ERROR 000464: name the layer."""
    if m is None or not outputs:
        return ""
    norm = lambda p: os.path.normcase(os.path.abspath(str(p)))
    wanted = {norm(o) for o in outputs if isinstance(o, str)}
    used = []
    for lyr in m.listLayers():
        try:
            if lyr.supports("DATASOURCE") and norm(lyr.dataSource) in wanted:
                used.append(lyr.name)
        except Exception:
            continue  # hint only: a layer with a broken source cannot be the locked output
    if not used:
        return ""
    names = ", ".join(f"'{n}'" for n in used)
    return (f" The output is shown in map '{m.name}' as {names}, and ArcGIS Pro locks it: remove that layer "
            f"first (geokit live remove <name>) or write to a new output.")


def _handle_request(req):
    action = req.get("action", "")
    if action == "ping":
        aprx = _current_project()
        m = aprx.activeMap
        av = aprx.activeView
        return {
            "ok": True,
            "app": "ArcGIS Pro",
            "version": arcpy.GetInstallInfo().get("Version", "3.x"),
            "bridge_version": BRIDGE_VERSION,
            "bridge_fingerprint": BRIDGE_FINGERPRINT,
            "aprx": aprx.filePath or "(Unsaved Project)",
            "active_map": m.name if m is not None else None,
            "active_view": _view_label(av),
            "maps": [mp.name for mp in aprx.listMaps()],
            "layouts": [l.name for l in aprx.listLayouts()],
            "layer_count": len(m.listLayers()) if m is not None else 0,
            "supports_map_target": True,
            "port": PORT,
        }
    if action in ("create_map", "create_layout", "activate_view"):
        return _handle_views(action, req)
    if action in ("model_info", "model_run"):
        return _handle_model(action, req)
    aprx, m = _get_aprx_and_map(req)

    if action == "set_map_crs":
        try:
            sr = _spatial_ref(req.get("crs"))
        except ValueError as exc:
            return {"ok": False, "error": str(exc)}
        old = m.spatialReference.name
        m.spatialReference = sr
        return {"ok": True, "map": m.name, "crs": m.spatialReference.name,
                "wkid": m.spatialReference.factoryCode, "previous": old}

    if action == "list_layers":
        items = []
        for idx, lyr in enumerate(m.listLayers()):
            items.append({
                "index": idx,
                "name": lyr.name,
                "visible": bool(lyr.visible),
                "is_feature": bool(lyr.isFeatureLayer),
                "is_raster": bool(lyr.isRasterLayer),
                "broken": bool(lyr.isBroken),
                "data_source": lyr.dataSource if lyr.supports("DATASOURCE") else None,
                "transparency": getattr(lyr, "transparency", None),
            })
        return {"ok": True, "map": m.name, "layers": items}

    if action == "layer_info":
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        info = {
            "ok": True,
            "name": lyr.name,
            "visible": bool(lyr.visible),
            "data_source": lyr.dataSource if lyr.supports("DATASOURCE") else None,
        }
        if lyr.isFeatureLayer:
            desc = arcpy.Describe(lyr)
            info["shape_type"] = getattr(desc, "shapeType", "Unknown")
            fields = [
                {"name": f.name, "type": f.type}
                for f in _layer_fields(lyr)
                if f.type not in ("Geometry", "OID", "Blob", "Raster")
            ]
            info["fields"] = fields
            info["feature_count"] = int(arcpy.management.GetCount(lyr)[0])
        return info

    if action == "add_layer":
        path = req.get("path", "")
        if not path:
            return {"ok": False, "error": "Missing 'path'"}
        group_path = (req.get("group") or "").strip()
        grp = _ensure_group(m, group_path) if group_path else None
        if path.lower().endswith(".geojson"):
            # audit T2: addDataFromPath fails on GeoJSON with "Possible credentials issue"
            return {"ok": False, "error": (
                f"ArcGIS Pro cannot add a GeoJSON file directly: '{path}'. Convert it first to "
                ".shp, .gpkg or a file geodatabase (for example with 'geokit gp convert').")}
        try:
            gpkg_target = _resolve_gpkg_target(path)
        except ValueError as exc:
            return {"ok": False, "error": str(exc)}
        if gpkg_target is not None:
            path = gpkg_target
        if path.lower().endswith(".lyrx"):
            bad_lyrx = (f"Layer file '{path}' holds no usable layer (empty or broken .lyrx). Write it again "
                        "from a layer with Layer.saveACopy, or add the data source itself.")
            try:
                added = m.addLayer(arcpy.mp.LayerFile(path), "TOP")
            except Exception as exc:  # Pro raises with an empty message for an empty file
                return {"ok": False, "error": f"{bad_lyrx} ArcGIS Pro: {str(exc) or type(exc).__name__}"}
            if not added:
                return {"ok": False, "error": bad_lyrx}
            lyr = added[0]
        else:
            lyr = m.addDataFromPath(path)
        if grp is not None and hasattr(lyr, "longName"):
            # audit T7: on top of the group, as add-manifest and Pro's own Add Data do
            pos = "BOTTOM" if (req.get("position") or "").lower() == "bottom" else "TOP"
            lyr = _move_into_group(m, lyr, grp, pos)
        if (req.get("name") or "").strip():
            lyr.name = req["name"].strip()
        if req.get("visible") is not None and hasattr(lyr, "visible"):
            lyr.visible = bool(req["visible"])
        if grp is not None:
            return {"ok": True, "added": lyr.name, "group": grp.longName, "path": path}
        return {"ok": True, "added": lyr.name, "path": path}

    if action == "group_layers":
        # audit T9: every name is resolved before the group is made or anything moves
        layers = [(n, _find_layer_exact(m, n)) for n in req.get("layers") or []]
        missing = [n for n, lyr in layers if lyr is None]
        if missing:
            return {"ok": False, "moved": [], "not_found": missing, "error": (
                "Layer(s) not found (exact TOC name needed): %s; nothing was changed." % ", ".join(missing))}
        grp = _ensure_group(m, req.get("group", ""))
        if req.get("visible") is not None:
            grp.visible = bool(req["visible"])
        moved = [_move_into_group(m, lyr, grp).longName for _, lyr in layers]
        return {"ok": True, "group": grp.longName, "moved": moved, "not_found": []}

    if action == "remove_layer":
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        nm = lyr.name
        m.removeLayer(lyr)
        return {"ok": True, "removed": nm}

    if action == "rename_layer":
        lyr = _find_layer(m, req.get("layer", ""))
        new_name = req.get("new_name", "")
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        old_name = lyr.name
        lyr.name = new_name
        return {"ok": True, "old_name": old_name, "new_name": lyr.name}

    if action == "set_visibility":
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        if "visible" in req:
            vis = bool(req.get("visible"))
        else:
            vis = bool(req.get("show", True))
        lyr.visible = vis
        return {"ok": True, "layer": lyr.name, "visible": lyr.visible}

    if action in ("set_definition_query", "definition_query"):
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        where = req.get("where") or ""
        if where:
            try:  # audit T4: a bad clause must not reach the layer
                src = lyr.dataSource if lyr.supports("DATASOURCE") and lyr.dataSource else lyr
                with arcpy.da.SearchCursor(src, ["OID@"], where) as cur:
                    next(cur, None)
            except Exception as e:
                return {"ok": False, "error": f"Invalid definition query for '{lyr.name}': {e}"}
        lyr.definitionQuery = where
        return {"ok": True, "layer": lyr.name, "definition_query": lyr.definitionQuery}

    if action == "apply_symbology":
        lyr = _find_layer(m, req.get("layer", ""))
        lyr_file = req.get("lyr_file") or req.get("lyr") or ""
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        if not lyr_file:
            return {"ok": False, "error": "Missing symbology layer file (`lyr_file`)."}
        before = lyr.getDefinition("V3")
        keep = hasattr(before, "labelClasses")
        arcpy.management.ApplySymbologyFromLayer(lyr, lyr_file)
        if keep:
            # the tool also resets the label classes (text symbol, halo) and turns labels off
            cim = lyr.getDefinition("V3")
            cim.labelClasses = before.labelClasses
            cim.labelVisibility = before.labelVisibility
            lyr.setDefinition(cim)
        return {"ok": True, "layer": lyr.name, "applied": lyr_file}

    if action == "zoom_to_layer":
        target = (req.get("layer") or "").strip()
        mv = _map_view(aprx, m)
        pad = float(req.get("padding") if req.get("padding") is not None else 0.12)
        if target in ("", "__full__"):
            exts = []
            for cand in m.listLayers():
                try:
                    e = mv.getLayerExtent(cand, False, True)
                    if e and e.XMax > e.XMin and e.YMax > e.YMin:
                        exts.append(e)
                except Exception:
                    pass  # layers without an extent (basemaps, tables); none at all is an error below
            if not exts:
                return {"ok": False, "error": "No valid layer extents found for full-extent zoom."}
            xmin = min(e.XMin for e in exts)
            ymin = min(e.YMin for e in exts)
            xmax = max(e.XMax for e in exts)
            ymax = max(e.YMax for e in exts)
            dx = (xmax - xmin) * pad
            dy = (ymax - ymin) * pad
            mv.camera.setExtent(arcpy.Extent(xmin - dx, ymin - dy, xmax + dx, ymax + dy))
            zoomed_name = "__full__"
        else:
            lyr = _find_layer(m, target)
            if not lyr:
                return {"ok": False, "error": f"Layer not found: {target}"}
            ext = mv.getLayerExtent(lyr, False, True)
            dx = (ext.XMax - ext.XMin) * pad
            dy = (ext.YMax - ext.YMin) * pad
            mv.camera.setExtent(arcpy.Extent(ext.XMin - dx, ext.YMin - dy, ext.XMax + dx, ext.YMax + dy))
            zoomed_name = lyr.name
        sc = req.get("scale")
        if sc:
            if str(sc).lower() == "auto":
                stds = [5000, 10000, 25000, 50000, 75000, 100000, 150000, 200000, 250000, 300000, 350000, 500000, 1000000]
                mv.camera.scale = next((s for s in stds if s >= mv.camera.scale), stds[-1])
            else:
                mv.camera.scale = float(sc)
        return {"ok": True, "zoomed_to": zoomed_name, "scale": int(round(mv.camera.scale))}

    if action == "order_layer":
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        pos = (req.get("position") or "top").lower()
        all_lyrs = m.listLayers()
        if len(all_lyrs) > 1:
            ref = all_lyrs[0] if pos == "top" else all_lyrs[-1]
            if ref.name != lyr.name:
                m.moveLayer(ref, lyr, "BEFORE" if pos == "top" else "AFTER")
        return {"ok": True, "layer": lyr.name, "position": pos}

    if action == "style_layer":
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        field = req.get("field")
        mode = (req.get("mode") or "auto").lower()
        preset = (req.get("preset") or "hazard-pastel").lower()
        custom_colors = req.get("colors")
        color_hex = req.get("color")
        transparency = req.get("transparency")
        hollow = bool(req.get("hollow", False)) or preset == "boundary"
        blend = req.get("blend")
        if blend is not None and blend not in BLEND_MODES:
            return {"ok": False, "error": f"--blend {blend}: use normal or multiply."}

        if lyr.isFeatureLayer and mode == "stretch":
            return {"ok": False, "error": "--mode stretch is only supported for raster layers."}

        sym = lyr.symbology
        if field and lyr.isFeatureLayer:
            if mode == "graduated":
                sym.updateRenderer("GraduatedColorsRenderer")
                sym.renderer.classificationField = field
                bm = (req.get("break_method") or "quantile").lower()
                if bm in ("jenks", "natural", "natural-breaks"):
                    sym.renderer.classificationMethod = "NaturalBreaks"
                elif bm == "equal":
                    sym.renderer.classificationMethod = "EqualInterval"
                else:
                    sym.renderer.classificationMethod = "Quantile"
                sym.renderer.breakCount = int(req.get("classes_count") or 5)
                cols = _sample_palette(preset, len(sym.renderer.classBreaks), custom_colors)
                shape = _shape_type(lyr)
                for i, brk in enumerate(sym.renderer.classBreaks):
                    _style_class_symbol(brk.symbol, cols[i], shape, req)
            else:
                sym.updateRenderer("UniqueValueRenderer")
                sym.renderer.fields = [field]
                items = []
                for grp in sym.renderer.groups:
                    items.extend(grp.items)
                order = _class_order(req)
                items.sort(key=lambda it: _feature_class_rank(it, order))
                cols = _class_colors(preset, items, order, custom_colors)
                shape = _shape_type(lyr)
                for i, it in enumerate(items):
                    _style_class_symbol(it.symbol, cols[i], shape, req)
            lyr.symbology = sym
        elif lyr.isFeatureLayer:
            sym.updateRenderer("SimpleRenderer")
            rgb = _parse_hex(color_hex) if color_hex else (
                [2, 136, 209, 100] if preset == "stream" else ([216, 67, 21, 100] if preset == "road" else [30, 136, 229, 100])
            )
            if hollow:
                sym.renderer.symbol.color = {"RGB": [0, 0, 0, 0]}
                sym.renderer.symbol.outlineColor = {"RGB": _parse_hex(req.get("outline_color") or "#263238")}
                sym.renderer.symbol.outlineWidth = float(req.get("outline_width") or 1.5)
            else:
                # audit T1: width for lines, marker and size for points, outline otherwise
                _style_class_symbol(sym.renderer.symbol, rgb, _shape_type(lyr), req)
            lyr.symbology = sym
        elif lyr.isRasterLayer:
            min_val = req.get("min")
            max_val = req.get("max")
            midpoint = req.get("midpoint")
            if mode == "unique":
                if min_val is not None or max_val is not None or midpoint is not None:
                    return {"ok": False, "error": "--min/--max/--midpoint apply to stretch mode, not 'unique'."}
                sym.updateColorizer("RasterUniqueValueColorizer")
                sym.colorizer.field = field or "Value"
                items = [it for grp in sym.colorizer.groups for it in grp.items]
                order = _class_order(req)

                def _rank(it):
                    key = _item_key(it)
                    if key in order:
                        return (0, order.index(key), 0.0)
                    try:
                        return (1, 0, float(key))
                    except ValueError:
                        return (2, 0, 0.0)

                items.sort(key=_rank)
                cols = _class_colors(preset, items, order, custom_colors)
                for i, it in enumerate(items):
                    it.color = {"RGB": cols[i]}
                lyr.symbology = sym
            elif mode in ("stretch", "raster") or (
                mode == "auto" and (min_val is not None or max_val is not None or midpoint is not None)
            ):
                if min_val is None or max_val is None:
                    return {"ok": False, "error": (
                        "Raster stretch requires both --min and --max (GeoKit will not guess stretch bounds).")}
                try:
                    stops = _resolve_stretch_stops(req.get("preset"), custom_colors)
                    weights = _apply_raster_stretch_cim(lyr, stops, min_val, max_val, midpoint=midpoint)
                except ValueError as exc:
                    return {"ok": False, "error": str(exc)}
                if transparency is not None:
                    lyr.transparency = int(transparency)
                _apply_blend(lyr, blend)
                return {
                    "ok": True,
                    "engine": "ArcGIS Pro CIM",
                    "layer": lyr.name,
                    "mode": "stretch",
                    "preset": None if custom_colors else preset,
                    "stretch_min": float(min_val),
                    "stretch_max": float(max_val),
                    "midpoint": float(midpoint) if midpoint is not None else None,
                    "weights": weights,
                    "color_stops": ["#%02X%02X%02X" % (c[0], c[1], c[2]) for c in stops],
                    "transparency": transparency,
                    "blend": blend,
                }
            else:
                return {"ok": False, "error": (
                    "For raster layers, use mode 'unique' (class rasters) or mode 'stretch' with "
                    "--min and --max (continuous rasters); '%s' is not supported without stretch bounds." % mode)}

        if transparency is not None:
            lyr.transparency = int(transparency)
        _apply_blend(lyr, blend)
        return {"ok": True, "engine": "ArcGIS Pro CIM", "layer": lyr.name, "field": field, "preset": preset,
                "blend": blend}

    if action == "set_labels":
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        show = bool(req.get("show", True))
        halo = bool(req.get("halo", True))
        font_size = float(req.get("font_size") or 8.5)
        lyr.showLabels = show
        field = req.get("field")
        if field and lyr.listLabelClasses():
            lc = lyr.listLabelClasses()[0]
            lc.expression = f"$feature.{field}"
        if show:
            _style_label_text(lyr, font_size, halo)
        return {"ok": True, "layer": lyr.name, "show_labels": lyr.showLabels, "field": field,
                "font_size": font_size, "halo": halo}

    if action == "select":
        lyr = _find_layer(m, req.get("layer", ""))
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {req.get('layer')}"}
        arcpy.management.SelectLayerByAttribute(lyr, "NEW_SELECTION", req.get("where", ""))
        cnt = int(arcpy.management.GetCount(lyr)[0])
        return {"ok": True, "layer": lyr.name, "selected_count": cnt}

    if action == "clear_selection":
        name = (req.get("layer") or "").strip()
        if name:
            lyr = _find_layer(m, name)
            if not lyr:
                return {"ok": False, "error": f"Layer not found: {name}"}
            if not lyr.isFeatureLayer:
                return {"ok": False, "error": f"Not a feature layer: {lyr.name}"}
            arcpy.management.SelectLayerByAttribute(lyr, "CLEAR_SELECTION")
            return {"ok": True, "cleared": [lyr.name]}
        cleared, skipped = [], []
        for cand in m.listLayers():
            if not cand.isFeatureLayer:
                continue
            try:
                arcpy.management.SelectLayerByAttribute(cand, "CLEAR_SELECTION")
                cleared.append(cand.name)
            except Exception as exc:
                skipped.append(f"{cand.name}: {exc}")
        return {"ok": True, "cleared": cleared, "skipped": skipped}

    if action == "layout_update":
        template = (req.get("template") or "").lower()
        if template == "perkabig":
            return _generated_layout(aprx, m, req, "geokit_pro_layout", "build_perkabig_layout")
        if template == "esri":
            return _generated_layout(aprx, m, req, "geokit_pro_layout_esri", "build_esri_layout")
        if template in ("rbi", "klhk"):
            return _generated_layout(aprx, m, req, "geokit_pro_layout_sni", "build_%s_layout" % template)
        if template == "geologi":
            return _generated_layout(aprx, m, req, "geokit_pro_layout_geologi", "build_geologi_layout")
        if template == "figure":
            return _generated_layout(aprx, m, req, "geokit_pro_layout_figure", "build_figure_layout")
        lyt = _target_layout(aprx, m, req, need_map=False)
        key_map = {
            "title": ("lbl_judul", "title", "judul"),
            "subtitle": ("lbl_subjudul", "subtitle", "subjudul"),
            "region": ("lbl_nama_wilayah", "region", "wilayah"),
            "source": ("lbl_sumber", "source", "sumber"),
            "author": ("lbl_pembuat", "author", "pembuat"),
            "edition": ("lbl_edisi", "edition", "edisi"),
            "note": ("lbl_catatan", "note", "catatan"),
        }
        updated = []
        for elem in lyt.listElements("TEXT_ELEMENT"):
            ename = (getattr(elem, "name", "") or "").lower()
            for req_key, aliases in key_map.items():
                val = req.get(req_key)
                if val is not None and any(a in ename for a in aliases):
                    elem.text = str(val)
                    updated.append(getattr(elem, "name", req_key))
                    break
        return {"ok": True, "engine": "ArcGIS Pro", "layout": lyt.name, "updated_elements": updated}

    if action == "export_view":
        out_path = req.get("out", "")
        dpi = int(req.get("dpi") or 300)
        parent = os.path.dirname(out_path)
        if parent:
            os.makedirs(parent, exist_ok=True)
        if req.get("layout"):
            av = _target_layout(aprx, m, req, need_map=False)
        elif req.get("map"):
            av = _map_view(aprx, m)
        else:
            av = aprx.activeView
        # MapView is not exported as arcpy.mp.MapView (it lives in arcpy._mp): check by name.
        if type(av).__name__ == "MapView":
            # MapView exports need an explicit pixel size (Layout exports do not).
            width = int(req.get("width") or 1920 * dpi / 96)
            height = int(req.get("height") or 1080 * dpi / 96)
            if out_path.lower().endswith(".pdf"):
                av.exportToPDF(out_path, width, height, resolution=dpi)
            else:
                av.exportToPNG(out_path, width, height, resolution=dpi)
        elif hasattr(av, "exportToPNG"):
            if out_path.lower().endswith(".pdf"):
                av.exportToPDF(out_path, resolution=dpi)
            else:
                av.exportToPNG(out_path, resolution=dpi)
        else:
            return {"ok": False, "error": "The active view is neither a map nor a layout: open one, or pass --map or --layout."}
        return {"ok": True, "exported": out_path, "dpi": dpi, "view": getattr(av, "name", None) or m.name}

    if action == "atlas_export":
        layer_name = (req.get("layer") or "").strip()
        field_req = (req.get("field") or "").strip()
        out_dir = (req.get("out_dir") or "").strip()
        fmt = (req.get("format") or "pdf").lower()
        dpi = int(req.get("dpi") or 300)
        padding = float(req.get("padding") if req.get("padding") is not None else 0.12)
        scale_req = req.get("scale")
        title_prefix = req.get("title_prefix") or ""
        region_prefix = req.get("region_prefix") or ""
        region_element = (req.get("region_element") or "").strip()
        title_element = (req.get("title_element") or "").strip()
        isolate = bool(req.get("isolate", False))
        only_raw = req.get("only") or ""
        file_prefix = req.get("file_prefix") or ""
        limit = req.get("limit")
        overwrite = bool(req.get("overwrite", False))

        if not layer_name or not field_req or not out_dir:
            return {"ok": False, "error": "Missing required atlas parameters: layer, field, out_dir."}
        if fmt not in ("pdf", "png", "jpg", "jpeg"):
            return {"ok": False, "error": f"Unsupported atlas format '{fmt}' (use pdf, png, or jpg)."}

        lyr = _find_layer(m, layer_name)
        if not lyr:
            return {"ok": False, "error": f"Layer not found: {layer_name}"}
        if not lyr.isFeatureLayer:
            return {"ok": False, "error": f"Atlas index layer must be a feature layer: {lyr.name}"}

        fields = [f for f in _layer_fields(lyr) if f.type not in ("Geometry", "Blob", "Raster")]
        matched = next((f for f in fields if f.name.lower() == field_req.lower()), None)
        if matched is None:
            avail = ", ".join(f.name for f in fields[:20])
            return {"ok": False, "error": f"Field '{field_req}' not found in '{lyr.name}'. Available: {avail}"}

        actual_field = matched.name
        is_numeric = matched.type in ("SmallInteger", "Integer", "Single", "Double", "OID")
        delim_field = arcpy.AddFieldDelimiters(lyr, actual_field)

        lyt = _target_layout(aprx, m, req)
        mf = _frames_for(lyt, m)[0]

        os.makedirs(out_dir, exist_ok=True)
        seen = {}
        with arcpy.da.SearchCursor(lyr, [actual_field]) as cur:
            for (raw_v,) in cur:
                if raw_v is None:
                    continue
                txt_v = str(raw_v).strip()
                if txt_v and txt_v not in seen:
                    seen[txt_v] = raw_v
        values = [seen[k] for k in sorted(seen.keys(), key=lambda s: s.lower())]
        if only_raw:
            wanted = {x.strip().lower() for x in str(only_raw).split(",") if x.strip()}
            values = [v for v in values if str(v).strip().lower() in wanted]
        if limit is not None:
            try:
                lim_n = int(limit)
            except (TypeError, ValueError):
                return {"ok": False, "error": f"Atlas limit must be a whole number above 0, not '{limit}'."}
            if lim_n <= 0:
                return {"ok": False, "error": f"Atlas limit must be a whole number above 0, not {lim_n}."}
            values = values[:lim_n]
        if not values:
            return {"ok": False, "error": f"No matching non-empty values found in field '{actual_field}' of '{lyr.name}'."}

        text_elems = lyt.listElements("TEXT_ELEMENT")
        by_lower = {(el.name or "").strip().lower(): el for el in text_elems if (el.name or "").strip()}
        region_el = by_lower.get(region_element.lower()) if region_element else by_lower.get("lbl_nama_wilayah")
        title_el = by_lower.get(title_element.lower()) if title_element else by_lower.get("lbl_judul")
        if title_el is None and not region_el:
            title_el = next((el for el in text_elems if "judul" in (el.name or "").lower() or "title" in (el.name or "").lower()), None)
        scale_el = by_lower.get("skala_angka")

        orig_defq = lyr.definitionQuery if lyr.supports("DEFINITIONQUERY") else ""
        orig_ext = mf.camera.getExtent()
        orig_texts = [(el, el.text) for el in (region_el, title_el, scale_el) if el is not None]

        ext_name = "jpg" if fmt in ("jpg", "jpeg") else fmt
        used_stems = {}
        exported, skipped, errors = [], [], []
        try:
            for val in values:
                val_txt = str(val).strip()
                base_stem = _pro_atlas_sanitize_filename(val_txt, file_prefix)
                sk = base_stem.lower()
                used_stems[sk] = used_stems.get(sk, 0) + 1
                stem = base_stem if used_stems[sk] == 1 else f"{base_stem}_{used_stems[sk]}"
                out_path = os.path.join(out_dir, f"{stem}.{ext_name}")

                if os.path.exists(out_path) and not overwrite:
                    skipped.append({"value": val_txt, "out": out_path, "reason": "exists (Safe Mode)"})
                    continue

                clause = f"{delim_field} = {val}" if is_numeric else f"{delim_field} = '{val_txt.replace(chr(39), chr(39)*2)}'"
                combined_clause = f"({orig_defq}) AND ({clause})" if orig_defq else clause
                try:
                    if isolate and lyr.supports("DEFINITIONQUERY"):
                        lyr.definitionQuery = combined_clause
                        page_ext = mf.getLayerExtent(lyr, False, True)
                    else:
                        arcpy.management.SelectLayerByAttribute(lyr, "NEW_SELECTION", clause)
                        page_ext = mf.getLayerExtent(lyr, True, True)
                        arcpy.management.SelectLayerByAttribute(lyr, "CLEAR_SELECTION")

                    if not page_ext:
                        errors.append({"value": val_txt, "error": "Empty geometry extent"})
                        continue
                    dx = (page_ext.XMax - page_ext.XMin) * max(padding, 0.0)
                    dy = (page_ext.YMax - page_ext.YMin) * max(padding, 0.0)
                    if dx == 0.0 and dy == 0.0:
                        dx, dy = 500.0, 500.0
                    mf.camera.setExtent(arcpy.Extent(page_ext.XMin - dx, page_ext.YMin - dy, page_ext.XMax + dx, page_ext.YMax + dy))
                    if scale_req:
                        sc_s = str(scale_req).strip().lower()
                        if sc_s == "auto":
                            stds = [1000, 2500, 5000, 10000, 25000, 50000, 75000, 100000, 125000, 150000, 200000, 250000, 300000, 350000, 400000, 500000, 750000, 1000000, 2500000]
                            mf.camera.scale = next((s for s in stds if s >= mf.camera.scale), stds[-1])
                        else:
                            mf.camera.scale = float(sc_s)

                    pref_c = str(region_prefix).strip()
                    region_txt = val_txt if (not pref_c or val_txt.lower().startswith(pref_c.lower())) else f"{pref_c} {val_txt}"
                    if region_el is not None:
                        region_el.text = region_txt.upper()
                    if title_el is not None:
                        if title_prefix:
                            title_el.text = str(title_prefix).strip().upper() if region_el is not None else f"{str(title_prefix).strip()} - {region_txt}".upper()
                        elif region_el is None:
                            title_el.text = region_txt.upper()
                    if scale_el is not None and mf.camera.scale:
                        final_s = int(round(mf.camera.scale))
                        scale_el.text = "SKALA 1 : " + f"{final_s:,}".replace(",", ".")

                    if ext_name == "pdf":
                        lyt.exportToPDF(out_path, resolution=dpi)
                    elif ext_name == "jpg":
                        lyt.exportToJPEG(out_path, resolution=dpi)
                    else:
                        lyt.exportToPNG(out_path, resolution=dpi)

                    exported.append({
                        "value": val_txt,
                        "out": out_path,
                        "scale": int(round(mf.camera.scale)) if mf.camera.scale else 0,
                    })
                except Exception as page_exc:
                    errors.append({"value": val_txt, "error": str(page_exc)})
        finally:
            # every step is tried; one that fails is reported, as the map is left changed
            def _restore(what, fn):
                try:
                    fn()
                except Exception as exc:
                    errors.append({"value": None, "error": f"Could not restore {what}: {exc}"})

            _restore(f"the definition query of '{lyr.name}'",
                     lambda: lyr.supports("DEFINITIONQUERY") and setattr(lyr, "definitionQuery", orig_defq))
            _restore(f"the selection of '{lyr.name}'",
                     lambda: arcpy.management.SelectLayerByAttribute(lyr, "CLEAR_SELECTION"))
            _restore("the map frame extent", lambda: mf.camera.setExtent(orig_ext))
            for el, txt in orig_texts:
                _restore(f"the text of '{el.name}'", lambda el=el, txt=txt: setattr(el, "text", txt))

        return {
            "ok": len(errors) == 0,
            "engine": "ArcGIS Pro",
            "layer": lyr.name,
            "field": actual_field,
            "out_dir": out_dir,
            "format": ext_name,
            "dpi": dpi,
            "isolate": isolate,
            "total_values": len(values),
            "exported_count": len(exported),
            "skipped_count": len(skipped),
            "error_count": len(errors),
            "exported": exported,
            "skipped": skipped,
            "errors": errors,
        }

    if action == "save_mxd":
        out_path = req.get("out")
        if out_path:
            if os.path.splitext(out_path)[1].lower() != ".aprx":
                return {"ok": False, "error": "ArcGIS Pro saves a project copy as .aprx only, not '%s'." % out_path}
            aprx.saveACopy(out_path)
            if not os.path.isfile(out_path):
                return {"ok": False, "error": "ArcGIS Pro reported no error, but '%s' was not written." % out_path}
            return {"ok": True, "saved": out_path}
        aprx.save()
        return {"ok": True, "saved": aprx.filePath}

    if action == "list_tools":
        pat = (req.get("pattern") or "*").strip()
        if "*" not in pat and "?" not in pat:
            pat = f"*{pat}*"
        tools = sorted(arcpy.ListTools(pat))
        return {"ok": True, "count": len(tools), "tools": tools[:200]}

    if action == "tool_usage":
        tool = req.get("tool", "")
        # audit T5: arcpy.Usage answers an unknown tool with text, not an error
        if not tool or tool.lower() not in [t.lower() for t in arcpy.ListTools(tool)]:
            return {"ok": False, "error": f"Unknown ArcPy tool: {tool}"}
        return {"ok": True, "tool": tool, "usage": arcpy.Usage(tool)}

    if action == "run_gp":
        tool = (req.get("tool") or "").strip()
        args = req.get("args") or []
        if not tool or tool.startswith("_") or not tool[0].isalpha() or not all(c.isalnum() or c == "_" for c in tool):
            return {"ok": False, "error": f"Invalid ArcPy tool name: {tool}"}
        for ext in ("Spatial", "3D", "Network"):
            try:
                if arcpy.CheckExtension(ext) == "Available":
                    arcpy.CheckOutExtension(ext)
            except Exception:
                pass  # best effort: a tool that needs a missing licence fails with its own error
        fn = getattr(arcpy, tool, None) or getattr(arcpy.gp, tool, None)
        if fn is None or not callable(fn) or isinstance(fn, type):
            return {"ok": False, "error": f"Unknown ArcPy tool: {tool}"}
        resolved, call_args = {}, []
        try:
            for a in args:
                value, layer_name = _layer_arg(m, a)
                if layer_name:
                    resolved[layer_name] = value
                call_args.append(value)
        except ValueError as exc:
            return {"ok": False, "error": str(exc)}
        existed_before = {_norm_path(a) for a in call_args
                          if isinstance(a, str) and a.strip() and arcpy.Exists(a)}
        prev_ow = arcpy.env.overwriteOutput
        arcpy.env.overwriteOutput = bool(req.get("overwrite", False))
        try:
            res = fn(*call_args)
        finally:
            arcpy.env.overwriteOutput = prev_ow
        added, not_added = [], []
        if req.get("add_to_map", True):
            added, not_added = _add_new_outputs(m, res, existed_before)
        return {"ok": True, "tool": tool, "output": str(res), "layers_resolved": resolved,
                "added": added, "not_added": not_added}

    return {"ok": False, "error": f"Unsupported action in ArcGIS Pro Live Bridge: {action}"}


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
        pass  # no token file yet (or it just went away): it is created below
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
    except Exception as exc:
        print(f"[GeoKit Pro Bridge] WARNING: could not limit {path} to the current user ({exc}); "
              f"it keeps the folder's default access. Run `geokit doctor` to check it.")
        try:
            _icacls("/reset")
        except Exception as reset_exc:
            print(f"[GeoKit Pro Bridge] WARNING: could not reset the access of {path}: {reset_exc}")


def _verify_local_token(req_token):
    import hmac

    expected = _ensure_local_token()
    if not expected:
        return False
    if not isinstance(req_token, str):
        return False
    # Compare bytes: compare_digest raises TypeError on non-ASCII str.
    return hmac.compare_digest(req_token.encode("utf-8"), expected.encode("utf-8"))


def _client_worker(conn):
    max_bytes = 10 * 1024 * 1024
    try:
        conn.settimeout(30.0)
        buf = b""
        while True:
            chunk = conn.recv(65536)
            if not chunk:
                break
            buf += chunk
            if len(buf) > max_bytes:
                conn.sendall((json.dumps({"ok": False, "error": "Request exceeds 10 MB limit"}) + "\n").encode("utf-8"))
                return
            if b"\n" in buf:
                break
        line = buf.decode("utf-8", errors="replace").strip()
        if not line:
            return
        req = json.loads(line)
        if not _verify_local_token(req.get("token")):
            conn.sendall((json.dumps({"ok": False, "error": "Unauthorized: invalid or missing GeoKit local auth token"}) + "\n").encode("utf-8"))
            return
        try:
            resp = _handle_request(req)
        except Exception as exc:
            resp = {"ok": False, "error": str(exc) or type(exc).__name__, "trace": traceback.format_exc()}
        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
    finally:
        conn.close()


def _serve_loop(srv):
    while True:
        try:
            conn, _ = srv.accept()
            threading.Thread(target=_client_worker, args=(conn,), daemon=True).start()
        except Exception:
            break


def start_bridge(port=PORT):
    global _SERVER, _SERVER_THREAD, _APRX
    if _SERVER is not None:
        print(f"[GeoKit Pro Bridge] Already listening on {HOST}:{port}")
        return
    _APRX = arcpy.mp.ArcGISProject("CURRENT")  # must run on Pro's main thread
    _ensure_local_token()  # S3: token exists before the first client connects
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    _exclusive_addr(srv)
    srv.bind((HOST, port))
    srv.listen(8)
    _SERVER = srv
    _SERVER_THREAD = threading.Thread(target=_serve_loop, args=(srv,), daemon=True)
    _SERVER_THREAD.start()
    print(f"[GeoKit Pro Bridge] Listening on {HOST}:{port} - ready for `geokit live` & MCP!")


def stop_bridge():
    global _SERVER, _SERVER_THREAD
    srv = _SERVER
    _SERVER = None
    _SERVER_THREAD = None
    if srv is not None:
        try:
            srv.close()
        except Exception as exc:
            print(f"[GeoKit Pro Bridge] WARNING: the listening socket did not close cleanly: {exc}")
    print("[GeoKit Pro Bridge] Stopped.")


if __name__ == "__main__":
    start_bridge(PORT)
