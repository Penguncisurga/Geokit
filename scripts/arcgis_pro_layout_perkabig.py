# -*- coding: utf-8 -*-
"""PerKaBIG No. 3 Tahun 2016 layout for ArcGIS Pro (arcpy.mp + CIM).

Installed next to the Pro bridge as `geokit_pro_layout.py` and called by its
`layout_update` action with `template: "perkabig"`. It mirrors the ArcMap add-in
generator (`addin/arcmap/Install/layout_perkabig.py`): the same page geometry, the
7-section information panel, UTM / DMS / dual grids and two insets.

The first half is plain Python (page geometry, intervals, texts) so it can be tested
without arcpy; the second half builds the layout in the current project.
"""

# (width, height) in cm as landscape, and the size factor against A4. PerKaBIG 3/2016 sets A0 and
# A1 landscape only; A4, A3, A2 and portrait are GeoKit additions (owner decisions 2026-12-04).
PAPER_SPECS = {
    "a4": (29.7, 21.0, 1.000),
    "a3": (42.0, 29.7, 1.414),
    "a2": (59.4, 42.0, 2.000),
    "a1": (84.1, 59.4, 2.828),
    "a0": (118.9, 84.1, 4.000),
}
# 1:2.500, 1:5.000 and 1:10.000 are the PerKaBIG 3/2016 scales (Lampiran I Tabel 1-2); the rest
# are GeoKit's own steps for maps outside the regulation.
STD_SCALES = [2500, 5000, 10000, 25000, 50000, 75000, 100000, 125000, 150000, 200000, 250000,
              300000, 350000, 400000, 500000, 750000, 1000000]
LAYOUT_PREFIX = "GeoKit PerKaBIG"
INSET_DIAGRAM = "GeoKit - Diagram Lokasi"
INSET_PETUNJUK = "GeoKit - Petunjuk Letak Peta"
MAIN_FRAME = "Peta Utama"
DEFAULT_NOTE = "CATATAN: Batas wilayah administrasi pada peta ini bukan referensi resmi penegasan batas."


# --------------------------------------------------------------------------- pure helpers

def wrap_text(text, max_chars=26):
    """Greedy word wrap; existing line breaks are kept."""
    out = []
    for para in str(text or "").split("\n"):
        cur = ""
        for w in para.split():
            if not cur:
                cur = w
            elif len(cur) + 1 + len(w) <= max_chars:
                cur = cur + " " + w
            else:
                out.append(cur)
                cur = w
        out.append(cur)
    return "\n".join(out).strip("\n")


def nice_grid_interval(scale):
    """UTM grid interval (m) for a map scale, as in the ArcMap generator."""
    for limit, step in ((3500, 250.0), (7500, 500.0), (15000, 1000.0), (35000, 2000.0),
                        (75000, 5000.0), (150000, 10000.0), (350000, 20000.0)):
        if scale <= limit:
            return step
    return 50000.0


def nice_dms_interval(scale):
    """Graticule interval (degrees) for a map scale, as in the ArcMap generator."""
    if not scale or scale <= 0:
        return 10.0 / 60.0
    for limit, step in ((3500, 5.0 / 3600.0), (7500, 10.0 / 3600.0), (15000, 20.0 / 3600.0),
                        (35000, 1.0 / 60.0), (75000, 2.0 / 60.0), (150000, 5.0 / 60.0),
                        (400000, 10.0 / 60.0)):
        if scale <= limit:
            return step
    return 30.0 / 60.0


def snap_scale(scale):
    """Next standard scale at or above `scale`."""
    return next((s for s in STD_SCALES if s >= scale), STD_SCALES[-1])


def select_scalebar_division(scale, slot_cm):
    """(use_metres, division, bar_cm): a round division whose 2-division bar fills ~54% of the slot."""
    if not scale or scale <= 0:
        return False, 5.0, min(slot_cm * 0.65, 3.0)
    use_m = scale <= 35000
    cands = [10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0] if use_m else \
        [0.5, 1.0, 2.0, 2.5, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0]
    unit_cm = 100.0 if use_m else 100000.0
    best = None
    for d in cands:
        bar_cm = (2.0 * d * unit_cm) / scale
        if bar_cm > slot_cm * 0.78:
            continue
        score = abs(bar_cm - slot_cm * 0.54)
        if best is None or score < best[0]:
            best = (score, d, bar_cm)
    if best is None:
        d = cands[0]
        return use_m, d, min(slot_cm * 0.72, (2.0 * d * unit_cm) / scale)
    return use_m, best[1], best[2]


def scalebar_label_frequency(slot_cm, s):
    """Labels only on the divisions when the scale bar slot is narrower than the landscape panel's
    (the portrait info column): the midpoint label would run into its neighbours. None keeps the
    style's own frequency."""
    return "Divisions" if slot_cm < 5.0 * s else None


def scale_text(scale):
    return "SKALA 1 : %s" % "{:,}".format(int(round(scale))).replace(",", ".") if scale else "SKALA 1 : -"


def is_utm(sr_name):
    up = (sr_name or "").replace("_", " ").upper()
    return "UTM" in up and "ZONE" in up


def projection_text(sr_name, datum_name, grid_mode):
    """Section 4 rows (label, value) from the map's spatial reference. A metric grid on a CRS
    that is not UTM is labelled "Grid Proyeksi", not UTM (owner decision 2026-12-04)."""
    name = (sr_name or "").replace("_", " ").strip()
    if is_utm(sr_name):
        proj = "UTM Zona " + name.upper().split("ZONE")[-1].strip()
    else:
        proj = name or "-"
    datum = (datum_name or "").replace("D_", "", 1).replace("_", " ").strip() or "-"
    metric = "Grid UTM" if is_utm(sr_name) else "Grid Proyeksi"
    grid = {"dual": metric + " & Gratikul Geografi", "dms": "Gratikul Geografi (DMS)",
            "none": "-"}.get(grid_mode, metric + " (Meter)")
    return [("Proyeksi", proj), ("Sistem Grid", grid), ("Datum Horizontal", datum)]


def paper_label(paper, orientation):
    pw, ph, _ = PAPER_SPECS[paper]
    if orientation == "portrait":
        pw, ph = ph, pw
    return "%s %s (%.1f x %.1f cm)" % (paper.upper(), orientation.capitalize(), pw, ph)


def page_geometry(paper, grid_mode, orientation="landscape"):
    """Page, frames and panel sections in cm (origin bottom-left).

    Landscape is the ArcMap generator's geometry: the panel on the right, its sections stacked.
    Portrait (no PerKaBIG rule; owner decision 2026-12-04): the map face on top at full width and
    the panel below in three columns: x_info (header, north and scale, projection, publisher),
    x_legend (KETERANGAN) and x_side (insets, source, note)."""
    key = (paper or "a4").lower()
    if key not in PAPER_SPECS:
        raise ValueError("Unknown paper %r: use a4, a3, a2, a1 or a0." % paper)
    pw, ph, s = PAPER_SPECS[key]
    portrait = (orientation or "landscape").lower() == "portrait"
    if portrait:
        pw, ph = ph, pw
    m_out, m_in, gap_p = 0.50 * s, 0.72 * s, 0.30 * s
    if portrait:
        px, py, pw_p, ph_p = m_in, m_in, pw - 2.0 * m_in, 8.20 * s
        nx, ny, nw, nh = m_in, py + ph_p + gap_p, pw - 2.0 * m_in, ph - 2.0 * m_in - ph_p - gap_p
    else:
        pw_p = 8.00 * s
        px, py, ph_p = pw - m_in - pw_p, m_in, ph - 2.0 * m_in
        nx, ny, nw, nh = m_in, m_in, px - gap_p - m_in, ph - 2.0 * m_in
    m_grid = ((1.35 if grid_mode == "dual" else 1.08) if grid_mode != "none" else 0.0) * s
    g = {"page": (pw, ph), "s": s, "pad": 0.25 * s, "portrait": portrait,
         "outer": (m_out, m_out, pw - m_out, ph - m_out),
         "neat": (nx, ny, nx + nw, ny + nh),
         "map": (nx + m_grid, ny + m_grid, nx + nw - m_grid, ny + nh - m_grid),
         "panel": (px, py, px + pw_p, py + ph_p)}
    top = py + ph_p
    g["header"] = (top - 2.45 * s, top)
    g["north_scale"] = (g["header"][0] - 1.95 * s, g["header"][0])
    if portrait:
        col = pw_p / 3.0
        g["x_info"], g["x_legend"], g["x_side"] = (px, px + col), (px + col, px + 2.0 * col), \
            (px + 2.0 * col, px + pw_p)
        g["insets"] = (py + 2.65 * s, top)
    else:
        g["x_info"] = g["x_legend"] = g["x_side"] = (px, px + pw_p)
        g["insets"] = (g["north_scale"][0] - 2.85 * s, g["north_scale"][0])
    return g


def lower_sections(g, has_insets):
    """Projection, institution and footer bands; they start below the insets (or the scale)."""
    s = g["s"]
    # Portrait keeps the insets in their own column, so the info column never moves down.
    top = g["insets"][0] if has_insets and not g["portrait"] else g["north_scale"][0]
    proj = (top - 1.48 * s, top)
    org = (proj[0] - 1.90 * s, proj[0])
    py = g["panel"][1]
    foot = (py, py + 2.65 * s)
    if g["portrait"] and not has_insets:
        foot = (py, g["panel"][3])  # source and note fill the side column from its top
    legend = (py + 0.16 * s, g["panel"][3] - 0.18 * s) if g["portrait"] else \
        (foot[1] + 0.16 * s, org[0] - 0.18 * s)
    return {"projection": proj, "org": org, "edition_sep": org[0] + 0.44 * s,
            "footer": foot, "note_sep": py + 1.02 * s, "legend": legend}


def inset_boxes(g, has_petunjuk, has_diagram):
    """[(frame name, title, (x1, y1, x2, y2))] for the inset band."""
    s, pad = g["s"], g["pad"]
    px1, px2 = g["x_side"]
    bot, top = g["insets"]
    y1, y2 = bot + 0.14 * s, top - 0.46 * s
    if has_petunjuk and has_diagram:
        half = (px2 - px1 - 2.0 * pad - 0.22 * s) / 2.0
        xl = px1 + pad
        return [(INSET_PETUNJUK, "PETUNJUK LETAK PETA", (xl, y1, xl + half, y2)),
                (INSET_DIAGRAM, "DIAGRAM LOKASI", (xl + half + 0.22 * s, y1, px2 - pad, y2))]
    if has_petunjuk or has_diagram:
        name, title = (INSET_PETUNJUK, "PETUNJUK LETAK PETA") if has_petunjuk else \
            (INSET_DIAGRAM, "DIAGRAM LOKASI")
        return [(name, title, (px1 + pad + 0.15 * s, y1, px2 - pad - 0.15 * s, top - 0.48 * s))]
    return []


def padded_extent(xmin, ymin, xmax, ymax, frac=0.08):
    dx, dy = (xmax - xmin) * frac, (ymax - ymin) * frac
    return xmin - dx, ymin - dy, xmax + dx, ymax + dy


def fit_extent_to_frame(ext, frame_w, frame_h):
    """Grow the extent around its center to the frame's aspect ratio (nothing gets cut)."""
    xmin, ymin, xmax, ymax = ext
    w, h = xmax - xmin, ymax - ymin
    cx, cy = (xmin + xmax) / 2.0, (ymin + ymax) / 2.0
    aspect = frame_w / frame_h
    if w / h < aspect:
        w = h * aspect
    else:
        h = w / aspect
    return cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0


def frame_scale(ext_w_m, frame_w_cm):
    return ext_w_m / (frame_w_cm / 100.0)


def scale_props(obj, names, factor):
    """Multiply the set numeric attributes `names` of a CIM object by the paper factor: the Pro
    styles size legends and scale bars for A4, so larger paper needs them grown to match."""
    for n in names:
        v = getattr(obj, n, None)
        if isinstance(v, (int, float)) and not isinstance(v, bool):
            setattr(obj, n, v * factor)


# --------------------------------------------------------------------------- CIM helpers

def _cim(arcpy, d):
    """Plain dicts tagged with "type": "CIMxxx" -> CIM objects (recursively)."""
    if isinstance(d, list):
        return [_cim(arcpy, v) for v in d]
    if not isinstance(d, dict) or "type" not in d:
        return d
    obj = arcpy.cim.CreateCIMObjectFromClassName(d["type"], "V3")
    for k, v in d.items():
        if k != "type":
            setattr(obj, k, _cim(arcpy, v))
    return obj


def _rgb(r, g, b):
    return {"type": "CIMRGBColor", "values": [r, g, b, 100]}


def _line_sym(color, width, dash=None):
    layers = [{"type": "CIMSolidStroke", "enable": True, "capStyle": "Butt", "joinStyle": "Miter",
               "lineStyle3D": "Strip", "miterLimit": 10, "width": width, "color": color}]
    if dash:
        layers[0]["effects"] = [{"type": "CIMGeometricEffectDashes", "dashTemplate": dash,
                                 "lineDashEnding": "NoConstraint"}]
    return {"type": "CIMSymbolReference", "symbol": {"type": "CIMLineSymbol", "symbolLayers": layers}}


def _text_sym(height, color, angle=0):
    return {"type": "CIMSymbolReference", "symbol": {
        "type": "CIMTextSymbol", "angle": angle, "fontFamilyName": "Arial", "fontStyleName": "Regular",
        "height": height, "horizontalAlignment": "Center", "verticalAlignment": "Bottom",
        "symbol": {"type": "CIMPolygonSymbol", "symbolLayers": [
            {"type": "CIMSolidFill", "enable": True, "color": color}]}}}


def _grid_lines(interval, label_tpl, color, label_pt, tick_cm, line_sym, label_offset_cm):
    """Grid lines, ticks and labels on all four sides for one grid."""
    pat = {"type": "CIMGridPattern", "interval": interval, "stop": 1}
    # Without explicit end ticks Pro gives grid lines a visible 1 cm black exterior tick.
    no_tick = {"type": "CIMExteriorTick", "length": 0, "isVisible": False}
    # Tick and label entries also draw their grid line, in black, unless given an empty symbol.
    hidden_line = _line_sym(color, 0.0)
    out = []
    for o in ("EastWest", "NorthSouth"):
        out.append({"type": "CIMGridLine", "name": "Gridlines", "elementType": "Line",
                    "gridLineOrientation": o, "pattern": pat, "symbol": line_sym,
                    "fromTick": no_tick, "toTick": no_tick})
    for o in ("EastWest", "NorthSouth"):
        tick = {"type": "CIMExteriorTick", "length": tick_cm, "isVisible": True,
                "symbol": _line_sym(color, 0.5)}
        out.append({"type": "CIMGridLine", "name": "Ticks", "elementType": "Tick", "symbol": hidden_line,
                    "gridLineOrientation": o, "pattern": pat, "fromTick": tick, "toTick": tick})
    for o, angle in (("EastWest", 90), ("NorthSouth", 0)):
        end = {"type": "CIMExteriorTick", "length": tick_cm, "isVisible": False, "gridEndpoint": {
            "type": "CIMGridEndpoint", "offset": label_offset_cm, "position": 2, "lineSelection": 7,
            "gridLabelTemplate": {"type": "CIMSimpleGridLabelTemplate", "dynamicStringTemplate": label_tpl,
                                  "symbol": _text_sym(label_pt, color, angle)}}}
        out.append({"type": "CIMGridLine", "name": "Labels", "elementType": "Label", "symbol": hidden_line,
                    "gridLineOrientation": o, "pattern": pat, "fromTick": end, "toTick": end})
    return out


def _measured_grid(arcpy, interval_m, wkid, s):
    tpl = '<dyn type="grid" decimalPlaces="0" showDirections="False" separator="False" />'
    lines = _grid_lines(interval_m, tpl, _rgb(0, 0, 0), 7.0 * s, 0.15 * s,
                        _line_sym(_rgb(140, 150, 160), 0.28 * s), 0.21 * s)
    g = _cim(arcpy, {"type": "CIMMeasuredGrid", "name": "Grid UTM", "isVisible": True, "gridLines": lines,
                     "isAutoScaled": False, "useMapClipShape": True, "maxInteriorAngle": 150,
                     "edgeMinimumLength": 25, "neatlineSymbol": _line_sym(_rgb(0, 0, 0), 0.5)})
    # The CIM JSON encoder writes plain dicts as they are: the spatial reference by WKID.
    g.projectedCoordinateSystem = {"wkid": wkid, "latestWkid": wkid}
    return g


def _graticule(arcpy, interval_deg, s, dual):
    tpl = ('<dyn type="grid" units="dms" decimalPlaces="0" showDirections="True" '
           'showZeroMinutes="False" showZeroSeconds="False"/>')
    blue = _rgb(0, 112, 192)
    line = _line_sym(blue, 0.0) if dual else _line_sym(blue, 0.22 * s, dash=[4, 3])
    lines = _grid_lines(interval_deg, tpl, blue, 6.4 * s, 0.20 * s, line, (0.62 if dual else 0.26) * s)
    if dual:
        lines = [gl for gl in lines if gl["elementType"] != "Line"]
    g = _cim(arcpy, {"type": "CIMGraticule", "name": "Gratikul Geografi", "isVisible": True,
                     "gridLines": lines, "useMapClipShape": True, "maxInteriorAngle": 150,
                     "edgeMinimumLength": 25, "neatlineSymbol": _line_sym(_rgb(0, 0, 0), 0.0)})
    g.geographicCoordinateSystem = {"wkid": 4326, "latestWkid": 4326}
    return g


# --------------------------------------------------------------------------- layout elements

_ANCHORS = {
    ("Top", "Left"): "TOP_LEFT_CORNER", ("Top", "Center"): "TOP_MID_POINT",
    ("Top", "Right"): "TOP_RIGHT_CORNER", ("Center", "Left"): "LEFT_MID_POINT",
    ("Center", "Center"): "CENTER_POINT", ("Center", "Right"): "RIGHT_MID_POINT",
    ("Bottom", "Left"): "BOTTOM_LEFT_CORNER", ("Bottom", "Center"): "BOTTOM_MID_POINT",
    ("Bottom", "Right"): "BOTTOM_RIGHT_CORNER",
}


class _Page(object):
    """Element factory for one layout; every element gets a name so a rerun can find it."""

    def __init__(self, arcpy, aprx, layout, s):
        self.arcpy, self.aprx, self.lyt, self.s = arcpy, aprx, layout, s

    def text(self, x, y, txt, size, name, bold=False, h="Left", v="Top", color=(0, 0, 0)):
        el = self.aprx.createTextElement(self.lyt, self.arcpy.Point(x, y), "POINT", txt, size * self.s,
                                         name=name)
        d = el.getDefinition("V3")
        sym = d.graphic.symbol.symbol
        sym.fontFamilyName = "Arial"
        sym.fontStyleName = "Bold" if bold else "Regular"
        sym.horizontalAlignment, sym.verticalAlignment = h, v
        sym.height = size * self.s
        sym.symbol.symbolLayers[0].color.values = [color[0], color[1], color[2], 100]
        el.setDefinition(d)
        # A point text is placed by its element anchor (bottom-left by default): anchor it
        # where its alignment says, then put that anchor on (x, y).
        el.setAnchor(_ANCHORS[(v, h)])
        el.elementPositionX, el.elementPositionY = x, y
        return el

    def wrapped(self, x, y, txt, size, name, max_w, bold=False):
        """Top-left text word-wrapped to the longest lines that still fit max_w (page units)."""
        chars = 120
        el = self.text(x, y, wrap_text(txt, chars), size, name, bold)
        while el.elementWidth > max_w and chars > 12:
            chars -= 4
            el.text = wrap_text(txt, chars)
        el.elementPositionX, el.elementPositionY = x, y
        return el

    def fit_width(self, el, max_w):
        """Shrink a text element's font until it fits max_w (page units), keeping its anchor point."""
        if el.elementWidth <= max_w:
            return el
        x, y = el.elementPositionX, el.elementPositionY
        el.textSize = el.textSize * max_w / el.elementWidth
        el.elementPositionX, el.elementPositionY = x, y
        return el

    def _style_graphic(self, el, fill, outline, width):
        d = el.getDefinition("V3")
        for layer in d.graphic.symbol.symbol.symbolLayers:
            kind = type(layer).__name__
            if kind == "CIMSolidStroke":
                layer.color.values = list(outline) + [100]
                layer.width = width
            elif kind == "CIMSolidFill":
                layer.color.values = (list(fill) + [100]) if fill else [0, 0, 0, 0]
        el.setDefinition(d)
        return el

    def line(self, x1, y1, x2, y2, width, name):
        arr = self.arcpy.Array([self.arcpy.Point(x1, y1), self.arcpy.Point(x2, y2)])
        el = self.aprx.createGraphicElement(self.lyt, self.arcpy.Polyline(arr), name=name)
        return self._style_graphic(el, None, (0, 0, 0), width * self.s)

    def box(self, x1, y1, x2, y2, width, name):
        pts = [(x1, y1), (x1, y2), (x2, y2), (x2, y1), (x1, y1)]
        return self.polygon(pts, None, (0, 0, 0), width, name)

    def polygon(self, pts, fill, outline, width, name):
        arr = self.arcpy.Array([self.arcpy.Point(x, y) for x, y in pts])
        el = self.aprx.createGraphicElement(self.lyt, self.arcpy.Polygon(arr), name=name)
        return self._style_graphic(el, fill, outline, width * self.s)


def _north_arrow_big(page, cx, y_bot, y_top):
    """PerKaBIG Gambar D.5: bold "U" over a split black/white needle."""
    s = page.s
    page.text(cx, y_top - 0.02 * s, "U", 9.0, "arah_utara_u", bold=True, h="Center")
    tip, base = y_top - 0.36 * s, y_bot + 0.06 * s
    notch = base + (tip - base) * 0.28
    half = min(0.32 * s, (y_top - y_bot) * 0.24)
    page.polygon([(cx, tip), (cx - half, base), (cx, notch), (cx, tip)], (0, 0, 0), (0, 0, 0), 0.7,
                 "arah_utara_kiri")
    page.polygon([(cx, tip), (cx, notch), (cx + half, base), (cx, tip)], (255, 255, 255), (0, 0, 0), 0.7,
                 "arah_utara_kanan")


def _scale_bar(page, mf, scale, x1, x2, y_bot, y_top):
    arcpy, s = page.arcpy, page.s
    use_m, div, _bar = select_scalebar_division(scale, x2 - x1)
    style = page.aprx.listStyleItems("ArcGIS 2D", "SCALE_BAR", "Alternating Scale Bar 1 Metric")[0]
    sb = page.lyt.createMapSurroundElement(arcpy.Point(x1, y_bot + 0.24 * s), "SCALE_BAR", mf, style,
                                           "skala_batang")
    d = sb.getDefinition("V3")
    d.units = {"uwkid": 9001 if use_m else 9036}
    d.unitLabel = "m" if use_m else "km"
    d.division, d.divisions, d.subdivisions, d.divisionsBeforeZero = div, 2, 2, 0
    d.fittingStrategy = "AdjustFrame"
    scale_props(d, ("barHeight", "divisionMarkHeight", "subdivisionMarkHeight", "midpointMarkHeight",
                    "labelGap", "unitLabelGap"), s)
    for ref in (d.labelSymbol, d.unitLabelSymbol):
        if ref is not None and ref.symbol is not None:
            scale_props(ref.symbol, ("height",), s)
    freq = scalebar_label_frequency(x2 - x1, s)
    if freq:
        d.labelFrequency = getattr(arcpy.cim.CIMEnum.ScaleBarFrequency, freq)
    sb.setDefinition(d)
    sb.elementPositionX = (x1 + x2) / 2.0 - sb.elementWidth / 2.0
    page.text((x1 + x2) / 2.0, y_top - 0.24 * s, scale_text(scale), 9.6, "skala_angka", bold=True,
              h="Center")
    return sb


CATEGORY_RENDERERS = ("UniqueValueRenderer", "GraduatedColorsRenderer", "GraduatedSymbolsRenderer")


def legend_item_style(renderer_type):
    """(show layer name, show labels) for a legend item: categorized layers get their name as a
    heading over the class labels; single-symbol layers show one row, the layer name."""
    if renderer_type in CATEGORY_RENDERERS or renderer_type == "raster":
        return True, True
    return False, True


def _renderer_type(lyr):
    if getattr(lyr, "isRasterLayer", False):
        return "raster"
    try:
        sym = lyr.symbology
        return sym.renderer.type if hasattr(sym, "renderer") else ""
    except Exception:
        return ""


def _set_text_symbol(ref, height, bold):
    sym = ref.symbol
    sym.height = height
    sym.fontFamilyName = "Arial"
    sym.fontStyleName = "Bold" if bold else "Regular"


def _style_legend(page, leg):
    """KETERANGAN typography as in the ArcMap generator. A single-symbol layer's one row shows
    its class label, so that label is set to the layer's display name."""
    s = page.s
    kinds = {}
    for lyr in leg.mapFrame.map.listLayers():
        kind = _renderer_type(lyr)
        kinds[lyr.name] = kind
        if kind == "SimpleRenderer":
            sym = lyr.symbology
            if sym.renderer.label != lyr.name:
                sym.renderer.label = lyr.name
                lyr.symbology = sym
    d = leg.getDefinition("V3")
    scale_props(d, ("labelWidth", "descriptionWidth", "defaultPatchWidth", "defaultPatchHeight",
                    "classGap", "groupGap", "groupLayerNameGap", "headingGap", "horizontalItemGap",
                    "itemGap", "layerNameGap", "patchGap", "textGap", "titleGap", "minFontSize"), s)
    _set_text_symbol(d.titleSymbol, 8.6 * s, True)
    d.titleSymbol.symbol.horizontalAlignment = "Left"
    for item in d.items:
        show_name, show_labels = legend_item_style(kinds.get(item.name, ""))
        item.showLayerName, item.showLabels, item.showHeading = show_name, show_labels, False
        item.showGroupLayerName = False
        scale_props(item, ("patchWidth", "patchHeight", "classIndent", "headingIndent", "layerNameIndent"), s)
        _set_text_symbol(item.layerNameSymbol, 7.4 * s, True)
        _set_text_symbol(item.labelSymbol, 7.0 * s, False)
    leg.setDefinition(d)


def _legend(page, mf, x1, y1, x2, y2, hide_names):
    arcpy = page.arcpy
    style = page.aprx.listStyleItems("ArcGIS 2D", "LEGEND", "Legend 1")[0]
    leg = page.lyt.createMapSurroundElement(arcpy.Point(x1, y2), "LEGEND", mf, style, "keterangan")
    leg.title = "KETERANGAN"
    hidden = []
    wanted = {n.strip().lower() for n in hide_names if n.strip()}
    for item in list(leg.items):
        if item.name.lower() in wanted:
            leg.removeItem(item)
            hidden.append(item.name)
    leg.syncNewLayer = False
    _style_legend(page, leg)
    leg.fittingStrategy = "AdjustColumnsAndFont"
    leg.setAnchor("TOP_LEFT_CORNER")
    leg.elementPositionX, leg.elementPositionY = x1, y2
    leg.elementWidth, leg.elementHeight = x2 - x1, y2 - y1
    return hidden


def _replace_map(aprx, name):
    for old in aprx.listMaps(name):
        if old.name == name:
            aprx.deleteItem(old)
    return aprx.createMap(name)


def _inset(page, main_mf, main_ext, sr, spec):
    """One inset: its own map with the context layer, a frame and a red extent indicator."""
    arcpy, aprx = page.arcpy, page.aprx
    name, title, (x1, y1, x2, y2), path, mult = spec
    m = _replace_map(aprx, name)
    for lyr in m.listLayers():  # createMap adds a basemap
        m.removeLayer(lyr)
    m.spatialReference = sr
    lyr = m.addDataFromPath(path)
    sym = lyr.symbology
    if hasattr(sym, "renderer"):
        sym.updateRenderer("SimpleRenderer")
        sym.renderer.symbol.color = {"RGB": [243, 244, 246, 100]}
        sym.renderer.symbol.outlineColor = {"RGB": [100, 116, 139, 100]}
        sym.renderer.symbol.outlineWidth = 0.55
        lyr.symbology = sym
    mf = page.lyt.createMapFrame(arcpy.Extent(x1, y1, x2, y2), m, name)
    if mult is None:
        mf.camera.setExtent(mf.getLayerExtent(lyr))
    else:
        cx, cy = (main_ext[0] + main_ext[2]) / 2.0, (main_ext[1] + main_ext[3]) / 2.0
        # In map units: metres or degrees, so no fixed minimum size.
        w, h = main_ext[2] - main_ext[0], main_ext[3] - main_ext[1]
        mf.camera.setExtent(arcpy.Extent(cx - w * mult, cy - h * mult, cx + w * mult, cy + h * mult))
    page.text((x1 + x2) / 2.0, y2 + 0.35 * page.s, title, 6.3, "lbl_" + name.split(" - ")[-1].lower()
              .replace(" ", "_"), bold=True, h="Center")
    return mf


def _add_extent_indicators(arcpy, layout, inset_names):
    d = layout.getDefinition("V3")
    for el in d.elements:
        if el.name in inset_names:
            ei = _cim(arcpy, {"type": "CIMExtentIndicator", "name": "Lokasi Peta", "isVisible": True,
                              "sourceMapFrame": MAIN_FRAME, "symbol": {
                                  "type": "CIMSymbolReference", "symbol": {
                                      "type": "CIMPolygonSymbol", "symbolLayers": [
                                          {"type": "CIMSolidStroke", "enable": True, "width": 1.6,
                                           "color": _rgb(220, 38, 38)}]}}})
            el.extentIndicators = [ei]
    layout.setDefinition(d)


def _set_grids(arcpy, layout, grids):
    d = layout.getDefinition("V3")
    for el in d.elements:
        if el.name == MAIN_FRAME:
            el.grids = grids
    layout.setDefinition(d)


# --------------------------------------------------------------------------- sections

def _header(page, g, title, subtitle, region):
    s = page.s
    px1, px2 = g["x_info"]
    cx = (px1 + px2) / 2.0
    bot, top = g["header"]
    mid = (top + bot) / 2.0
    max_w = (px2 - px1) - 0.4 * s
    if region and subtitle:
        page.fit_width(page.text(cx, top - 0.18 * s, wrap_text(title.upper(), 26), 11.0, "lbl_judul", True,
                                 "Center", "Top"), max_w)
        page.text(cx, mid - 0.08 * s, wrap_text(subtitle, 48), 7.2, "lbl_subjudul", True, "Center", "Center")
        page.fit_width(page.text(cx, bot + 0.18 * s, region.upper(), 12.6, "lbl_nama_wilayah", True,
                                 "Center", "Bottom"), max_w)
    elif region:
        page.fit_width(page.text(cx, top - 0.34 * s, wrap_text(title.upper(), 24), 11.8, "lbl_judul", True,
                                 "Center", "Top"), max_w)
        page.fit_width(page.text(cx, bot + 0.34 * s, region.upper(), 13.2, "lbl_nama_wilayah", True,
                                 "Center", "Bottom"), max_w)
    elif subtitle:
        page.fit_width(page.text(cx, top - 0.32 * s, wrap_text(title.upper(), 24), 12.2, "lbl_judul", True,
                                 "Center", "Top"), max_w)
        page.text(cx, bot + 0.28 * s, wrap_text(subtitle, 46), 7.6, "lbl_subjudul", True, "Center", "Bottom")
    else:
        page.fit_width(page.text(cx, mid, wrap_text(title.upper(), 22), 12.8, "lbl_judul", True, "Center",
                                 "Center"), max_w)
    page.line(px1, bot, px2, bot, 0.7, "garis_header")


def _north_and_scale(page, g, mf, scale, north_style):
    s, pad = page.s, g["pad"]
    px1, px2 = g["x_info"]
    bot, top = g["north_scale"]
    ix = px1 + pad
    if north_style == "classic":
        style = page.aprx.listStyleItems("ArcGIS 2D", "NORTH_ARROW", "ArcGIS North 1")[0]
        na = page.lyt.createMapSurroundElement(page.arcpy.Point(ix + 0.7 * s, bot + 0.16 * s), "NORTH_ARROW",
                                               mf, style, "arah_utara")
        na.elementHeight = top - bot - 0.32 * s
    else:
        _north_arrow_big(page, ix + 0.68 * s, bot + 0.16 * s, top - 0.16 * s)
    _scale_bar(page, mf, scale, ix + 1.50 * s, px2 - pad, bot, top)
    page.line(px1, bot, px2, bot, 0.7, "garis_skala")


def _lower_texts(page, g, low, opts):
    s, pad = page.s, g["pad"]
    px1, px2 = g["x_info"]
    ix, cx = px1 + pad, (px1 + px2) / 2.0
    p_bot, p_top = low["projection"]
    # Two columns, so the colons line up in a proportional font.
    rows, p_mid = opts["projection"], (p_bot + p_top) / 2.0
    keys = page.text(ix, p_mid, "\n".join(k for k, _ in rows), 7.2, "lbl_proyeksi", v="Center")
    gap = 0.12 * s
    vals = page.text(ix + keys.elementWidth + gap, p_mid, "\n".join(": " + v for _, v in rows), 7.2,
                     "lbl_proyeksi_nilai", v="Center")
    room = px2 - pad - ix
    if keys.elementWidth + gap + vals.elementWidth > room:
        # Shrink both columns by one factor, so their lines stay level.
        f = (room - gap) / (keys.elementWidth + vals.elementWidth)
        for el in (keys, vals):
            el.textSize = el.textSize * f
        keys.elementPositionX, keys.elementPositionY = ix, p_mid
        vals.elementPositionX, vals.elementPositionY = ix + keys.elementWidth + gap, p_mid
    page.line(px1, p_bot, px2, p_bot, 0.7, "garis_proyeksi")
    o_bot, o_top = low["org"]
    page.text(ix, o_top - 0.18 * s, "DIBUAT DAN DITERBITKAN OLEH:", 6.8, "lbl_instansi_hdr", True)
    max_w = px2 - px1 - 2.0 * pad
    page.wrapped(ix, o_top - 0.56 * s, opts["author"], 6.8, "lbl_instansi", max_w)
    page.line(px1, low["edition_sep"], px2, low["edition_sep"], 0.55, "garis_edisi")
    page.text(cx, (o_bot + low["edition_sep"]) / 2.0, "%s  |  Hak cipta dilindungi UU" % opts["edition"], 5.9,
              "lbl_hak_cipta", h="Center", v="Center")
    page.line(px1, o_bot, px2, o_bot, 0.7, "garis_instansi")
    px1, px2 = g["x_side"]
    ix, max_w = px1 + pad, px2 - px1 - 2.0 * pad
    f_top = low["footer"][1]
    page.line(px1, f_top, px2, f_top, 0.7, "garis_legenda")
    page.text(ix, f_top - 0.14 * s, "SUMBER DATA DAN RIWAYAT PETA:", 6.5, "lbl_sumber_hdr", True)
    page.wrapped(ix, f_top - 0.48 * s, opts["source"], 6.1, "lbl_sumber_riwayat", max_w)
    page.line(px1, low["note_sep"], px2, low["note_sep"], 0.55, "garis_catatan")
    page.wrapped(ix, low["note_sep"] - 0.12 * s, opts["note"], 5.4, "lbl_catatan", max_w)


def _main_extent(arcpy, mf, main_map, opts):
    """Extent for the main frame: the zoom layer, else the given view extent, else all layers."""
    lyr = opts.get("zoom_layer_obj")
    if lyr is not None:
        e = mf.getLayerExtent(lyr, False, True)
        return padded_extent(e.XMin, e.YMin, e.XMax, e.YMax)
    if opts.get("view_extent"):
        return opts["view_extent"]
    exts = [mf.getLayerExtent(x, False, True) for x in main_map.listLayers()
            if not x.isGroupLayer and not x.isBasemapLayer and x.visible]
    if not exts:
        return None
    return padded_extent(min(e.XMin for e in exts), min(e.YMin for e in exts),
                         max(e.XMax for e in exts), max(e.YMax for e in exts))


def _new_layout(aprx, name, pw, ph):
    for old in aprx.listLayouts(name):
        if old.name == name:
            aprx.deleteItem(old)
    return aprx.createLayout(pw, ph, "CENTIMETER", name)


def _main_frame(arcpy, lyt, main_map, g, grid_mode, opts):
    """Main map frame at a snapped standard scale, with its grid(s). Returns (frame, extent, scale)."""
    mx1, my1, mx2, my2 = g["map"]
    mf = lyt.createMapFrame(arcpy.Extent(mx1, my1, mx2, my2), main_map, MAIN_FRAME)
    ext = _main_extent(arcpy, mf, main_map, opts)
    if ext:
        ext = fit_extent_to_frame(ext, mx2 - mx1, my2 - my1)
        mf.camera.setExtent(arcpy.Extent(*ext))
    mf.camera.scale = snap_scale(mf.camera.scale)
    cur = mf.camera.getExtent()
    scale = mf.camera.scale
    grids = []
    if grid_mode in ("utm", "dual"):
        grids.append(_measured_grid(arcpy, nice_grid_interval(scale), main_map.spatialReference.factoryCode, g["s"]))
    if grid_mode in ("dms", "dual"):
        grids.append(_graticule(arcpy, nice_dms_interval(scale), g["s"], grid_mode == "dual"))
    if grids:
        _set_grids(arcpy, lyt, grids)
    return mf, (cur.XMin, cur.YMin, cur.XMax, cur.YMax), scale


def _insets(arcpy, page, g, mf, ext, sr, opts, warnings):
    """Both inset boxes, each optional; returns (names made, whether any was requested)."""
    specs = []
    for name, title, box in inset_boxes(g, bool(opts.get("inset_petunjuk")), bool(opts.get("inset_layer"))):
        path, mult = (opts["inset_petunjuk"], 3.0) if name == INSET_PETUNJUK else (opts["inset_layer"], None)
        specs.append((name, title, box, path, mult))
    made = []
    for spec in specs:
        try:
            _inset(page, mf, ext, sr, spec)
            made.append(spec[0])
        except Exception as exc:  # one failing inset must not lose the rest of the layout
            warnings.append("%s: %s" % (spec[1], exc))
    if made:
        _add_extent_indicators(arcpy, page.lyt, made)
        page.line(g["x_side"][0], g["insets"][0], g["x_side"][1], g["insets"][0], 0.7, "garis_inset")
    return made, bool(specs)


def build_perkabig_layout(arcpy, aprx, main_map, opts):
    """Build the layout; `opts` holds the request values (see the bridge's layout_update)."""
    paper = (opts.get("paper") or "a4").lower()
    grid_mode = (opts.get("grid_mode") or "utm").lower() if opts.get("grid", True) else "none"
    north_style = (opts.get("north_style") or "big").lower()
    orientation = (opts.get("orientation") or "landscape").lower()
    if orientation not in ("landscape", "portrait"):
        raise ValueError("Unknown orientation %r: use landscape or portrait." % orientation)
    sr = main_map.spatialReference
    warnings = []
    if grid_mode in ("utm", "dual") and getattr(sr, "type", "") != "Projected":
        warnings.append("Map is not in a projected CRS: UTM grid replaced by a DMS graticule.")
        grid_mode = "dms"
    if grid_mode in ("utm", "dual") and not is_utm(sr.name):
        warnings.append("PerKaBIG 3/2016 uses UTM; the map CRS is %s, so the grid shows its projected "
                        "metres and is labelled 'Grid Proyeksi', not UTM." % sr.name)
    if opts.get("logo"):
        warnings.append("--logo is not supported by the ArcGIS Pro generator yet; the logo was left out.")
    g = page_geometry(paper, grid_mode, orientation)
    lyt = _new_layout(aprx, "%s - %s" % (LAYOUT_PREFIX, main_map.name), *g["page"])
    page = _Page(arcpy, aprx, lyt, g["s"])
    mf, ext, scale = _main_frame(arcpy, lyt, main_map, g, grid_mode, opts)

    page.box(*g["outer"], width=1.4, name="bingkai_luar")
    page.box(*g["neat"], width=0.7, name="bingkai_muka_peta")
    page.box(*g["panel"], width=1.0, name="bingkai_panel_informasi")
    if g["portrait"]:
        for i, x in enumerate((g["x_info"][1], g["x_legend"][1])):
            page.line(x, g["panel"][1], x, g["panel"][3], 0.7, "garis_kolom_%d" % (i + 1))
    _header(page, g, opts.get("title") or "PETA TEMATIK WILAYAH", opts.get("sheet_number") or
            opts.get("subtitle") or "", opts.get("region") or "")
    _north_and_scale(page, g, mf, scale, north_style)
    made, any_inset = _insets(arcpy, page, g, mf, ext, sr, opts, warnings)

    low = lower_sections(g, any_inset)
    _lower_texts(page, g, low, {
        "projection": projection_text(sr.name, getattr(getattr(sr, "GCS", None), "datumName", ""), grid_mode),
        "author": opts.get("author") or "Laboratorium SIG / Penyusun",
        "edition": opts.get("edition") or "Edisi 1 - Tahun 2026",
        "source": opts.get("source") or "1. Pengolahan Data Spasial GeoKit.",
        "note": opts.get("note") or DEFAULT_NOTE,
    })
    px1, px2 = g["x_legend"]
    hidden = _legend(page, mf, px1 + g["pad"], low["legend"][0], px2 - g["pad"], low["legend"][1],
                     opts.get("hide_legend") or [])
    lyt.openView()
    return {"ok": True, "template": "perkabig", "engine": "ArcGIS Pro", "layout": lyt.name,
            "paper": paper_label(paper, orientation), "orientation": orientation, "scale": int(round(scale)),
            "crs": sr.name, "grid": grid_mode != "none", "grid_mode": grid_mode, "north_style": north_style,
            "inset": INSET_DIAGRAM in made, "inset_petunjuk": INSET_PETUNJUK in made,
            "inset_maps": made, "hidden_legend_items": hidden, "warnings": warnings}
