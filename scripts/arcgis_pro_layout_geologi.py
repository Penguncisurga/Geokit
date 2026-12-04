# -*- coding: utf-8 -*-
"""Geological map layout (SNI 13-4691-1998, large scale) for ArcGIS Pro.

Installed next to the Pro bridge as geokit_pro_layout_geologi.py. Uses the RBI/KLHK helpers of
geokit_pro_layout_sni.py and the numbers and page geometry of geokit_pro_layout_sni_specs.py.
Gambar 7 (p. 23) gives the 14 items; those GeoKit cannot compute are labelled boxes to fill in by
hand (owner decision 2026-12-04). Colours and symbols of the geology itself (Gambar 2-4) belong to
the layers' symbology, not to the layout.
"""
import datetime
import importlib.util
import os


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


# Installed name first, then the repository name (for the checks).
sni = _sibling(("geokit_pro_layout_sni.py", "arcgis_pro_layout_sni.py"))
base, specs = sni.base, sni.specs

LAYOUT_PREFIX = "GeoKit Geologi"
INSET = "GeoKit Geologi - Peta Indeks Lokasi"
STANDARD = "SNI 13-4691-1998"
# Butir 2.3: Indonesian with the English translation in italics. "CORRELATION MAP UNITS" is the
# SNI's own wording (Gambar 7, p. 24); the other English titles are GeoKit's translations.
TITLES = {4: ("KORELASI SATUAN PETA", "CORRELATION MAP UNITS"),
          5: ("URAIAN SATUAN", "DESCRIPTION OF MAP UNITS"),
          6: ("SIMBOL", "SYMBOLS"),
          7: ("INDEKS PEMETAAN GEOLOGI", "INDEX OF GEOLOGICAL MAPPING"),
          8: ("PETA INDEKS LOKASI LEMBAR", "LOCATION INDEX MAP"),
          9: ("PENAMPANG GEOLOGI", "GEOLOGICAL CROSS SECTION"),
          10: ("SUMBER PETA DASAR", "BASE MAP SOURCE"),
          11: ("DEKLINASI MAGNET", "MAGNETIC DECLINATION"),
          12: ("INDEKS INDERAAN JAUH", "REMOTE SENSING INDEX"),
          14: ("DAFTAR ISTILAH / KERJA SAMA", "GLOSSARY / COOPERATION")}
MANUAL = "(diisi manual)"


# --------------------------------------------------------------------------- boxes

def _italic(el):
    x, y = el.elementPositionX, el.elementPositionY
    d = el.getDefinition("V3")
    d.graphic.symbol.symbol.fontStyleName = "Italic"
    el.setDefinition(d)
    el.elementPositionX, el.elementPositionY = x, y
    return el


def _header(page, box, key, name):
    """The item's box with its Indonesian title (bold) over the English one (italic). Returns
    the y under the titles, where the content starts."""
    x1, y1, x2, y2 = box
    s, pad = page.s, 0.12 * page.s
    w, room = x2 - x1 - 2 * pad, (y2 - y1) * 0.2
    page.box(x1, y1, x2, y2, 0.5, "kotak_" + name)
    idn, en = TITLES[key]
    t = sni._fit(page.wrapped(x1 + pad, y2 - pad, idn, 6.4, "jdl_" + name, w, bold=True), w, room)
    e = _italic(page.wrapped(x1 + pad, y2 - pad - t.elementHeight, en, 5.8, "en_" + name, w))
    sni._fit(e, w, room)
    return y2 - pad - t.elementHeight - e.elementHeight - 0.08 * s


def _text_item(page, box, key, name, body):
    x1, y1, x2, _ = box
    pad = 0.12 * page.s
    top = _header(page, box, key, name)
    el = page.wrapped(x1 + pad, top, body or MANUAL, 5.9, "isi_" + name, x2 - x1 - 2 * pad)
    sni._fit(el, x2 - x1 - 2 * pad, top - y1 - pad)


def _content_box(page, box, top):
    x1, y1, x2, _ = box
    pad = 0.12 * page.s
    return (x1 + pad, y1 + pad, x2 - pad, top)


# --------------------------------------------------------------------------- map face

def _graticule(arcpy, seconds, s, keep, name):
    """One graticule keeping only its "Line" or its "Label" entries: the SNI grid lines and the
    GeoKit label interval are separate grids. Latitudes are labelled on the west edge only: the
    legend column is close to the east edge."""
    black, grey = base._rgb(0, 0, 0), base._rgb(110, 120, 130)
    lines = base._grid_lines(seconds / 3600.0, sni.DMS_TEMPLATE, black, 5.4 * s, 0.0,
                             base._line_sym(grey, 0.2 * s), 0.3 * s)
    for x in lines:
        if x["elementType"] == "Label" and x["gridLineOrientation"] == "EastWest":
            x["toTick"] = {"type": "CIMExteriorTick", "length": 0, "isVisible": False}
    g = base._cim(arcpy, {"type": "CIMGraticule", "name": name, "isVisible": True,
                          "gridLines": [x for x in lines if x["elementType"] == keep],
                          "useMapClipShape": True, "maxInteriorAngle": 150, "edgeMinimumLength": 25,
                          "neatlineSymbol": base._line_sym(black, 0.0)})
    g.geographicCoordinateSystem = {"wkid": 4326, "latestWkid": 4326}
    return g


def _check_crs(sr, warnings):
    if not base.is_utm(sr.name):
        warnings.append("SNI 13-4691-1998 butir 2.6(1): large-scale geological maps use UTM; the map "
                        "CRS is %s." % sr.name)


# --------------------------------------------------------------------------- items

def _publisher(page, box, opts, warnings):
    """Item 2: the publishing institution, its logo on the left when given."""
    x1, y1, x2, y2 = box
    pad = 0.12 * page.s
    page.box(x1, y1, x2, y2, 0.5, "kotak_instansi")
    tx = x1
    if opts.get("logo"):
        side = y2 - y1
        sni._logo(page, (x1, y1, x1 + side, y2), opts["logo"], warnings)
        tx = x1 + side
    name = (opts.get("author") or "(instansi penerbit)").upper()
    el = page.text((tx + x2) / 2.0, (y1 + y2) / 2.0, base.wrap_text(name, 24), 6.4, "lbl_instansi",
                   bold=True, h="Center", v="Center")
    sni._fit(el, x2 - tx - 2 * pad, y2 - y1 - 2 * pad)


def _sheet_name(page, box, opts):
    """Item 3: name of the sheet or area."""
    x1, y1, x2, y2 = box
    pad = 0.12 * page.s
    page.box(x1, y1, x2, y2, 0.7, "kotak_judul")
    lines = [(opts.get("title") or "PETA GEOLOGI").upper()]
    if opts.get("region"):
        lines.append(opts["region"].upper())
    if opts.get("sheet_number"):
        lines.append("LEMBAR %s" % opts["sheet_number"])
    t = page.text((x1 + x2) / 2.0, y2 - pad, "\n".join(lines), 8.0, "lbl_judul", bold=True, h="Center")
    sni._fit(t, x2 - x1 - 2 * pad, (y2 - y1) * 0.62)
    if not opts.get("title"):  # 2.3: the English line only for GeoKit's own default title
        e = _italic(page.text((x1 + x2) / 2.0, y1 + pad, "GEOLOGICAL MAP", 6.0, "en_judul", h="Center",
                              v="Bottom"))
        sni._fit(e, x2 - x1 - 2 * pad, (y2 - y1) * 0.25)


def _legend_item(page, mf, box, key, name, keep, hide, warnings):
    """A legend under the item's titles. keep: the only layer to show; else every layer but
    `hide`. Returns the hidden names, or None when there is nothing to show."""
    names = [lyr.name for lyr in mf.map.listLayers()]
    if keep:
        hide = [n for n in names if n.lower() != keep.lower()]
    top = _header(page, box, key, name)
    x1, y1, x2, y2 = _content_box(page, box, top)
    hidden = base._legend(page, mf, x1, y1, x2, y2, hide)
    for leg in page.lyt.listElements("LEGEND_ELEMENT", "keterangan"):
        leg.name = "legenda_" + name
        leg.showTitle = False
        d = leg.getDefinition("V3")
        d.minFontSize = sni.LEGEND_MIN_FONT_PT * page.s
        leg.setDefinition(d)
        leg.fittingStrategy = "AdjustFontSize"
        if getattr(leg, "isOverflowing", False):  # Pro 3.2+; older versions cannot tell
            warnings.append("Legend of item %d does not fit its box: some classes are not shown." % key)
    return hidden


def _units_and_symbols(page, mf, it, opts, warnings):
    """Items 5 (the unit layer's classes) and 6 (every other layer)."""
    unit = opts.get("unit_layer")
    hide = [n.strip() for n in (opts.get("hide_legend") or []) if n.strip()]
    if unit:
        if not any(lyr.name.lower() == unit.lower() for lyr in mf.map.listLayers()):
            raise RuntimeError("Unit layer not found among the map's layers: %s" % unit)
        _legend_item(page, mf, it[5], 5, "uraian_satuan", unit, [], warnings)
        hide = hide + [unit]
    else:
        _text_item(page, it[5], 5, "uraian_satuan", None)
        warnings.append("No --unit-layer: item 5 (Uraian satuan) is left to fill in by hand and every "
                        "layer is listed under item 6.")
    hidden = _legend_item(page, mf, it[6], 6, "simbol", None, hide, warnings)
    return [n for n in hidden if not unit or n.lower() != unit.lower()]  # the unit layer moved, not hidden


def _location_index(arcpy, page, box, mf, ext, sr, opts, warnings):
    """Item 8: an inset of the context polygons with the sheet's extent, else a box to fill in."""
    path = opts.get("inset_layer")
    if not path:
        _text_item(page, box, 8, "indeks_lokasi", None)
        return None
    top = _header(page, box, 8, "indeks_lokasi")
    try:
        base._inset(page, mf, ext, sr, (INSET, " ", _content_box(page, box, top), path, None))
    except Exception as exc:  # a failing inset must not lose the layout
        warnings.append("%s: %s" % (TITLES[8][0], exc))
        return None
    base._add_extent_indicators(arcpy, page.lyt, [INSET])
    return INSET


def _cross_section(page, box, opts, warnings):
    """Item 9: the user's own cross-section picture fitted into the box, else a box to fill in.
    2.6(4): large-scale geological maps come with a cross section."""
    path = opts.get("section_image")
    top = _header(page, box, 9, "penampang")
    if not path:
        x1, _, x2, _ = box
        pad = 0.12 * page.s
        page.text(x1 + pad, top, MANUAL, 5.9, "isi_penampang")
        warnings.append("SNI 13-4691-1998 butir 2.6(4): a large-scale geological map comes with a cross "
                        "section; pass your own as --section-image.")
        return
    sni._logo(page, _content_box(page, box, top), path, warnings)


def _declination_item(arcpy, page, box, ext, sr, opts):
    """Item 11: the US/UG/UM diagram over its figures."""
    x1, y1, x2, _ = box
    pad = 0.12 * page.s
    top = _header(page, box, 11, "deklinasi")
    gamma, delta = sni._convergence(arcpy, sr, ext), sni._declination(opts)
    lines = ["UG: " + ("tidak dihitung" if gamma is None else specs.dms_text(gamma)),
             "UM: " + (MANUAL if delta is None else specs.dms_text(delta))]
    el = page.text(x1 + pad, y1 + pad, "\n".join(lines), 4.8, "isi_deklinasi", v="Bottom")
    sni._fit(el, x2 - x1 - 2 * pad, (top - y1) * 0.3)
    sni._north_diagram(page, (x1 + pad, y1 + pad + el.elementHeight + 0.1 * page.s, x2 - pad, top),
                       gamma, delta)
    return gamma


def _sheet_credits(page, mf, box, opts, scale):
    """Item 13: sheet name, compiler and year, with the scale under them (GeoKit: the 14 items
    have no place of their own for the scale; owner decision 2026-12-04)."""
    x1, y1, x2, y2 = box
    pad, mid = 0.12 * page.s, (y1 + y2) / 2.0
    page.box(x1, y1, x2, y2, 0.5, "kotak_penyusun")
    name = (opts.get("title") or "PETA GEOLOGI").upper()
    if opts.get("region"):
        name += " " + opts["region"].upper()
    year = opts.get("edition") or str(datetime.date.today().year)
    body = "%s\nDisusun oleh / Compiled by: %s\nTahun terbit / Published: %s" % (
        name, opts.get("author") or MANUAL, year)
    el = page.wrapped(x1 + pad, y2 - pad, body, 5.9, "isi_penyusun", x2 - x1 - 2 * pad)
    sni._fit(el, x2 - x1 - 2 * pad, y2 - mid - pad)
    sni._scale_box(page, mf, scale, (x1, y1, x2, mid))


# --------------------------------------------------------------------------- build

def _new_layout(aprx, main_map, page_wh):
    lyt = base._new_layout(aprx, "%s - %s" % (LAYOUT_PREFIX, main_map.name), *page_wh)
    for m in aprx.listMaps():  # the inset map of an earlier run goes with it
        if m.name == INSET:
            aprx.deleteItem(m)
    return lyt


def _items(arcpy, page, g, mf, ext, ctx):
    it, opts, warnings, sr = g["items"], ctx["opts"], ctx["warnings"], ctx["sr"]
    _publisher(page, it[2], opts, warnings)
    _sheet_name(page, it[3], opts)
    _text_item(page, it[4], 4, "korelasi", None)
    hidden = _units_and_symbols(page, mf, it, opts, warnings)
    _text_item(page, it[7], 7, "indeks_pemetaan", None)
    made = _location_index(arcpy, page, it[8], mf, ext, sr, opts, warnings)
    _cross_section(page, it[9], opts, warnings)
    _text_item(page, it[10], 10, "sumber_peta_dasar", opts.get("basis") or opts.get("source"))
    gamma = _declination_item(arcpy, page, it[11], ext, sr, opts)
    _text_item(page, it[12], 12, "indeks_inderaan_jauh", None)
    _sheet_credits(page, mf, it[13], opts, ctx["scale"])
    _text_item(page, it[14], 14, "istilah", opts.get("note"))
    return [made] if made else [], hidden, gamma


def build_geologi_layout(arcpy, aprx, main_map, opts):
    """SNI 13-4691-1998 large-scale geological map (Gambar 7), portrait, at the given scale."""
    scale = sni._opts_scale(opts)
    spec = specs.geologi_spec(scale)
    g = specs.geologi_geometry(opts.get("paper"))
    sr, _datum, warnings = sni._common(arcpy, main_map, opts)
    _check_crs(sr, warnings)
    lyt = _new_layout(aprx, main_map, g["page"])
    page = base._Page(arcpy, aprx, lyt, g["s"])
    page.box(*g["frame"], 0.7, "bingkai_lembar")
    mf, ext, warn = sni._frame(arcpy, lyt, main_map, g["face"], scale, opts)
    if warn:
        warnings.append(warn)
    sni._set_grids(arcpy, lyt, [_graticule(arcpy, spec["grid_s"], g["s"], "Line", "Rangka jala"),
                                _graticule(arcpy, spec["label_s"], g["s"], "Label", "Label gratikul")])
    ctx = {"opts": opts, "scale": scale, "sr": sr, "warnings": warnings}
    made, hidden, gamma = _items(arcpy, page, g, mf, ext, ctx)
    lyt.openView()
    return {"ok": True, "template": "geologi", "engine": "ArcGIS Pro", "layout": lyt.name,
            "standard": STANDARD, "paper": sni._paper_label(opts.get("paper"), g["page"], "SNI"),
            "scale": scale, "systematic_sheet": spec["sheet"], "grid_interval": specs.interval_text(
                spec["grid_s"]), "crs": sr.name, "grid_convergence_deg": gamma, "inset_maps": made,
            "hidden_legend_items": hidden, "warnings": warnings}
