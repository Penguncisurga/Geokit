# -*- coding: utf-8 -*-
"""Journal figure layout for ArcGIS Pro (`geokit live layout --template figure`, PR-K2).

Installed next to the Pro bridge as geokit_pro_layout_figure.py. GeoKit (Rust) reads the journal
catalog and sends the figure width, text sizes, font, line width, DPI and export format; this
file builds a layout of exactly that width with the map frame, a coordinate grid, a scale bar, a
north arrow and, when asked, a legend and a panel label, then exports it when `out` is given.

The first part is plain Python (geometry and grid steps) so it can be tested without arcpy.
"""

import importlib.util
import os

PT_MM = 25.4 / 72.0
# GeoKit style (not a journal number): gaps around grid labels and inside the frame, in mm.
TICK_MM, LABEL_GAP_MM, INNER_MM = 1.0, 0.6, 2.0
# At most this many grid intervals across the wider side of the frame (GeoKit style).
MAX_GRID_STEPS = 4
# The two scale bar divisions cover about this share of the frame width (GeoKit style).
SCALE_BAR_SHARE = 0.3
DMS_STEPS_S = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 18000, 36000]
LAYOUT_PREFIX = "GeoKit Figure"
FRAME = "Peta Utama"
EXPORTS = {"png": "exportToPNG", "jpg": "exportToJPEG", "jpeg": "exportToJPEG", "tif": "exportToTIFF",
           "tiff": "exportToTIFF", "pdf": "exportToPDF", "eps": "exportToEPS"}


LINE_MARGIN_MM = 0.5
# Metres per degree at the equator: only picks km or m for the scale bar of a geographic map.
M_PER_DEG = 111320.0


def label_band_mm(font_pt, grid):
    """Room outside the frame for the grid ticks and labels on each side."""
    if not grid:
        return LINE_MARGIN_MM
    return TICK_MM + LABEL_GAP_MM + font_pt * PT_MM * 1.2


def figure_geometry(width_mm, height_mm, ext, font_pt, grid):
    """Page (w, h) and frame (x1, y1, x2, y2) in mm. Without height_mm the height follows the
    shape of `ext` (xmin, ymin, xmax, ymax) at the figure width."""
    band = label_band_mm(font_pt, grid)
    fw = width_mm - 2.0 * band
    if fw <= 0:
        raise ValueError("A %.1f mm wide figure leaves no room for the map." % width_mm)
    if height_mm is None:
        ew, eh = ext[2] - ext[0], ext[3] - ext[1]
        if ew <= 0 or eh <= 0:
            raise ValueError("The map extent is empty.")
        fh = fw * eh / ew
        height_mm = fh + 2.0 * band
    else:
        fh = height_mm - 2.0 * band
        if fh <= 0:
            raise ValueError("A %.1f mm tall figure leaves no room for the map." % height_mm)
    return {"page": (width_mm, height_mm), "frame": (band, band, band + fw, band + fh), "band": band}


def nice_step(span, steps):
    """Smallest step of `steps` giving at most MAX_GRID_STEPS intervals over `span`."""
    for s in steps:
        if span / s <= MAX_GRID_STEPS:
            return s
    return steps[-1]


def metric_steps(span_m):
    """1-2-5 steps in metres up to the span."""
    out, base = [], 1.0
    while base <= max(span_m, 1.0) * 10:
        out += [base, 2 * base, 5 * base]
        base *= 10
    return out


def scale_division(ground_m):
    """(use km, division): the largest 1-2-5 division (in m or km) whose two divisions fit in
    SCALE_BAR_SHARE of the frame's ground width."""
    target = ground_m * SCALE_BAR_SHARE / 2.0
    div = metric_steps(target)[0]
    for step in metric_steps(target):
        if step <= target:
            div = step
    use_km = div >= 1000.0
    return use_km, (div / 1000.0 if use_km else div)


def check_height(height_mm, max_height_mm):
    if max_height_mm and height_mm > max_height_mm + 1e-6:
        raise ValueError("The figure would be %.1f mm tall; the journal allows %.1f mm. Give a smaller "
                         "--height-mm, a narrower --col, or crop the map." % (height_mm, max_height_mm))


# --------------------------------------------------------------------------- arcpy part

def _sibling(names):
    here = os.path.dirname(os.path.abspath(__file__))
    for n in names:
        path = os.path.join(here, n)
        if os.path.exists(path):
            spec = importlib.util.spec_from_file_location(os.path.splitext(n)[0], path)
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
            return mod
    raise RuntimeError("%s is missing next to the bridge: run `geokit live install-pro-bridge` again."
                       % names[0])


def _base():
    return _sibling(("geokit_pro_layout.py", "arcgis_pro_layout_perkabig.py"))


def _grids(arcpy, base, opts, mf, sr, line_pt, font_pt):
    """The grid of `grid_mode` sized for the figure: DMS graticule and/or projected grid."""
    mode = opts["grid_mode"]
    ext = mf.camera.getExtent()
    grids = []
    black, gray = base._rgb(0, 0, 0), base._rgb(150, 150, 150)
    # Tick length and label offset are in page units (mm here); the offset counts from the frame
    # line, so the label clears the tick first.
    off_mm = TICK_MM + LABEL_GAP_MM
    if mode in ("dms", "dual"):
        g = ext.projectAs(arcpy.SpatialReference(4326))
        span_s = max(g.XMax - g.XMin, g.YMax - g.YMin) * 3600.0
        step = nice_step(span_s, DMS_STEPS_S) / 3600.0
        tpl = ('<dyn type="grid" units="dms" decimalPlaces="0" showDirections="True" '
               'showZeroMinutes="False" showZeroSeconds="False"/>')
        lines = base._grid_lines(step, tpl, black, font_pt, TICK_MM, base._line_sym(gray, line_pt), off_mm)
        _fonts(lines, opts["font_family"])
        gr = base._cim(arcpy, {"type": "CIMGraticule", "name": "Graticule", "isVisible": True,
                               "gridLines": lines, "useMapClipShape": True, "maxInteriorAngle": 150,
                               "edgeMinimumLength": 25, "neatlineSymbol": base._line_sym(black, 0.0)})
        gr.geographicCoordinateSystem = {"wkid": 4326, "latestWkid": 4326}
        grids.append(gr)
    if mode in ("utm", "dual"):
        if getattr(sr, "type", "") != "Projected":
            raise ValueError("--grid-mode %s needs a projected map; use --grid-mode dms." % mode)
        span = max(ext.XMax - ext.XMin, ext.YMax - ext.YMin) * sr.metersPerUnit
        step = nice_step(span, metric_steps(span)) / sr.metersPerUnit
        tpl = '<dyn type="grid" decimalPlaces="0" showDirections="False" separator="False" />'
        lines = base._grid_lines(step, tpl, black, font_pt, TICK_MM, base._line_sym(gray, line_pt), off_mm)
        if mode == "dual":
            lines = [gl for gl in lines if gl["elementType"] == "Line"]
        _fonts(lines, opts["font_family"])
        gr = base._cim(arcpy, {"type": "CIMMeasuredGrid", "name": "Grid", "isVisible": True,
                               "gridLines": lines, "isAutoScaled": False, "useMapClipShape": True,
                               "maxInteriorAngle": 150, "edgeMinimumLength": 25,
                               "neatlineSymbol": base._line_sym(black, 0.0)})
        gr.projectedCoordinateSystem = {"wkid": sr.factoryCode, "latestWkid": sr.factoryCode}
        grids.append(gr)
    return grids


def _fonts(grid_lines, family):
    for gl in grid_lines:
        for end in ("fromTick", "toTick"):
            ep = gl.get(end, {}).get("gridEndpoint")
            if ep:
                ep["gridLabelTemplate"]["symbol"]["symbol"]["fontFamilyName"] = family


def _set_text(ref, family, size, bold=False):
    if ref is None or ref.symbol is None:
        return
    ref.symbol.fontFamilyName = family
    ref.symbol.fontStyleName = "Bold" if bold else "Regular"
    ref.symbol.height = size


def _scale_bar(arcpy, aprx, lyt, mf, sr, frame, opts):
    x1, y1, x2, _ = frame
    style = aprx.listStyleItems("ArcGIS 2D", "SCALE_BAR", "Alternating Scale Bar 1 Metric")[0]
    sb = lyt.createMapSurroundElement(arcpy.Point(x1 + INNER_MM, y1 + INNER_MM), "SCALE_BAR", mf, style,
                                      "skala_batang")
    ext = mf.camera.getExtent()
    ground_m = (ext.XMax - ext.XMin) * (sr.metersPerUnit if getattr(sr, "type", "") == "Projected" else M_PER_DEG)
    d = sb.getDefinition("V3")
    use_km, div = scale_division(ground_m)
    d.units = {"uwkid": 9036 if use_km else 9001}
    d.unitLabel = "km" if use_km else "m"
    d.fittingStrategy = "AdjustFrame"
    d.division, d.divisions, d.subdivisions, d.divisionsBeforeZero = div, 2, 0, 0
    d.labelFrequency = arcpy.cim.CIMEnum.ScaleBarFrequency.Divisions
    for ref in (d.labelSymbol, d.unitLabelSymbol):
        _set_text(ref, opts["font_family"], opts["font_pt"])
    sb.setDefinition(d)
    sb.elementPositionX, sb.elementPositionY = x1 + INNER_MM, y1 + INNER_MM
    return sb


def _north_arrow(arcpy, aprx, lyt, mf, frame, opts):
    _, _, x2, y2 = frame
    style = aprx.listStyleItems("ArcGIS 2D", "NORTH_ARROW", "ArcGIS North 1")[0]
    na = lyt.createMapSurroundElement(arcpy.Point(x2 - INNER_MM, y2 - INNER_MM), "NORTH_ARROW", mf, style,
                                      "arah_utara")
    na.elementHeight = opts["font_pt"] * PT_MM * 3.0
    na.elementPositionX = x2 - INNER_MM - na.elementWidth
    na.elementPositionY = y2 - INNER_MM - na.elementHeight
    return na


def _legend(arcpy, base, aprx, lyt, mf, frame, opts):
    _, y1, x2, _ = frame
    style = aprx.listStyleItems("ArcGIS 2D", "LEGEND", "Legend 1")[0]
    leg = lyt.createMapSurroundElement(arcpy.Point(x2 - INNER_MM, y1 + INNER_MM), "LEGEND", mf, style,
                                       "legenda")
    leg.title = ""
    d = leg.getDefinition("V3")
    d.showTitle = False
    kinds = {lyr.name: base._renderer_type(lyr) for lyr in mf.map.listLayers()}
    for item in d.items:
        # A single-symbol layer shows one row with its name, not the name twice.
        item.showLayerName, item.showLabels = base.legend_item_style(kinds.get(item.name, ""))
        item.showHeading = item.showGroupLayerName = False
        _set_text(item.layerNameSymbol, opts["font_family"], opts["font_pt"], True)
        _set_text(item.labelSymbol, opts["font_family"], opts["font_pt"])
    d.graphicFrame.backgroundSymbol = base._cim(arcpy, {"type": "CIMSymbolReference", "symbol": {
        "type": "CIMPolygonSymbol", "symbolLayers": [
            {"type": "CIMSolidFill", "enable": True, "color": base._rgb(255, 255, 255)}]}})
    leg.setDefinition(d)
    leg.setAnchor("BOTTOM_RIGHT_CORNER")
    leg.elementPositionX, leg.elementPositionY = x2 - INNER_MM, y1 + INNER_MM
    return leg


def _panel(arcpy, aprx, lyt, frame, opts):
    x1, _, _, y2 = frame
    el = aprx.createTextElement(lyt, arcpy.Point(x1 + INNER_MM, y2 - INNER_MM), "POINT", opts["panel"],
                                opts["panel_pt"], name="label_panel")
    d = el.getDefinition("V3")
    _set_text(d.graphic.symbol, opts["font_family"], opts["panel_pt"], True)
    el.setDefinition(d)
    el.setAnchor("TOP_LEFT_CORNER")
    el.elementPositionX, el.elementPositionY = x1 + INNER_MM, y2 - INNER_MM
    return el


def _export(lyt, out, dpi):
    ext = os.path.splitext(out)[1].lower().lstrip(".")
    if ext not in EXPORTS:
        raise ValueError("Unknown figure format .%s" % ext)
    parent = os.path.dirname(out)
    if parent:
        os.makedirs(parent, exist_ok=True)
    getattr(lyt, EXPORTS[ext])(out, resolution=int(dpi))
    return os.path.getsize(out)


def build_figure_layout(arcpy, aprx, main_map, opts):
    """Build (and export) the figure; `opts` holds the request values (see the bridge)."""
    base = _base()
    sr = main_map.spatialReference
    font_pt, line_pt = float(opts["font_pt"]), float(opts["line_pt"])
    grid = opts.get("grid_mode", "dms") != "none"
    probe = base._new_layout(aprx, "%s - probe" % LAYOUT_PREFIX, 10.0, 10.0)
    try:
        pmf = probe.createMapFrame(arcpy.Extent(0.0, 0.0, 10.0, 10.0), main_map, "probe")
        ext = base._main_extent(arcpy, pmf, main_map, opts)
    finally:
        aprx.deleteItem(probe)
    if ext is None:
        raise ValueError("The map has no visible layer to show.")
    hmm = float(opts["height_mm"]) if opts.get("height_mm") else None
    geo = figure_geometry(float(opts["width_mm"]), hmm, ext, font_pt, grid)
    check_height(geo["page"][1], opts.get("max_height_mm"))
    name = "%s - %s" % (LAYOUT_PREFIX, main_map.name)
    for old in aprx.listLayouts(name):
        if old.name == name:
            aprx.deleteItem(old)
    lyt = aprx.createLayout(geo["page"][0], geo["page"][1], "MILLIMETER", name)
    fx1, fy1, fx2, fy2 = geo["frame"]
    mf = lyt.createMapFrame(arcpy.Extent(fx1, fy1, fx2, fy2), main_map, FRAME)
    mf.camera.setExtent(arcpy.Extent(*base.fit_extent_to_frame(ext, fx2 - fx1, fy2 - fy1)))
    d = lyt.getDefinition("V3")
    for el in d.elements:
        if el.name == FRAME:
            el.graphicFrame.borderSymbol = base._cim(arcpy, base._line_sym(base._rgb(0, 0, 0), line_pt))
            if grid:
                el.grids = _grids(arcpy, base, opts, mf, sr, line_pt, font_pt)
    lyt.setDefinition(d)
    _scale_bar(arcpy, aprx, lyt, mf, sr, geo["frame"], opts)
    _north_arrow(arcpy, aprx, lyt, mf, geo["frame"], opts)
    if opts.get("legend"):
        _legend(arcpy, base, aprx, lyt, mf, geo["frame"], opts)
    if opts.get("panel"):
        _panel(arcpy, aprx, lyt, geo["frame"], opts)
    res = {"ok": True, "template": "figure", "engine": "ArcGIS Pro", "layout": lyt.name,
           "journal": opts.get("journal"), "width_mm": round(geo["page"][0], 2),
           "height_mm": round(geo["page"][1], 2), "font_pt": font_pt, "line_pt": line_pt,
           "scale": int(round(mf.camera.scale)), "warnings": []}
    if opts.get("out"):
        size = _export(lyt, opts["out"], opts["dpi"])
        res.update({"exported": opts["out"], "dpi": int(opts["dpi"]), "bytes": size})
        max_mb = opts.get("max_mb")
        if max_mb and size > max_mb * 1024 * 1024:
            res["warnings"].append("The file is %.1f MB; the journal accepts up to %.1f MB."
                                   % (size / 1048576.0, max_mb))
    lyt.openView()
    return res
