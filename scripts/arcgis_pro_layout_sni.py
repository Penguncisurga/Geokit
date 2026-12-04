# -*- coding: utf-8 -*-
"""RBI (SNI 6502) and KLHK (Perdirjen PKTL P.6/2017) layouts for ArcGIS Pro.

Installed next to the Pro bridge as geokit_pro_layout_sni.py. Builds on the PerKaBIG generator
(geokit_pro_layout.py: page element factory, insets, legend, scale bar, north arrow) and on
geokit_pro_layout_sni_specs.py (numbers and page geometry). Items GeoKit cannot compute are drawn
as labelled boxes to fill in by hand (owner decision 2026-12-04).
"""
import datetime
import importlib.util
import math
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


# Installed names first, then the repository names (for the checks).
base = _sibling(("geokit_pro_layout.py", "arcgis_pro_layout_perkabig.py"))
specs = _sibling(("geokit_pro_layout_sni_specs.py", "arcgis_pro_layout_sni_specs.py"))

LAYOUT_PREFIX = {"rbi": "GeoKit RBI", "klhk": "GeoKit KLHK"}
INSETS = {"rbi": ("GeoKit RBI - Petunjuk Letak Peta", "GeoKit RBI - Diagram Lokasi"),
          "klhk": ("GeoKit KLHK - Peta Situasi",)}
DMS_TEMPLATE = ('<dyn type="grid" units="dms" decimalPlaces="0" showDirections="True" '
                'showZeroMinutes="False" showZeroSeconds="False"/>')
METRE_TEMPLATE = '<dyn type="grid" decimalPlaces="0" showDirections="False" separator="False" />'
BLUE = (0, 112, 192)
MIN_DIAGRAM_ANGLE = 12.0  # GeoKit: the US/UG/UM diagram is schematic; real angles are in the text


# --------------------------------------------------------------------------- text and boxes

def _fit(el, max_w, max_h):
    """Shrink a text element until it fits (max_w, max_h), keeping its anchor point."""
    x, y = el.elementPositionX, el.elementPositionY
    f = min(1.0, max_w / el.elementWidth if el.elementWidth else 1.0,
            max_h / el.elementHeight if el.elementHeight else 1.0)
    if f < 1.0:
        el.textSize = el.textSize * f
        el.elementPositionX, el.elementPositionY = x, y
    return el


def _titled_text(page, box, title, body, name, size=6.4):
    """A box with a bold title on its first line and wrapped body text under it."""
    x1, y1, x2, y2 = box
    s, pad = page.s, 0.12 * page.s
    page.box(x1, y1, x2, y2, 0.5, "kotak_" + name)
    t = _fit(page.wrapped(x1 + pad, y2 - pad, title, size, "jdl_" + name, x2 - x1 - 2 * pad, bold=True),
             x2 - x1 - 2 * pad, (y2 - y1) * 0.45)
    if body:
        top = y2 - pad - t.elementHeight - 0.06 * s
        el = page.wrapped(x1 + pad, top, body, size * 0.92, "isi_" + name, x2 - x1 - 2 * pad)
        _fit(el, x2 - x1 - 2 * pad, top - y1 - pad)
    return box


def _placeholder(page, box, title, name):
    """An item GeoKit cannot compute: its box, its title and a note to fill it in."""
    return _titled_text(page, box, title, "(diisi manual)", name)


def _rows(page, box, rows, name, size=6.4):
    """Two text columns (labels and ': values') so the colons line up, fitted into the box."""
    x1, y1, x2, y2 = box
    pad, mid = 0.12 * page.s, (y1 + y2) / 2.0
    page.box(x1, y1, x2, y2, 0.5, "kotak_" + name)
    keys = page.text(x1 + pad, mid, "\n".join(k for k, _ in rows), size, "lbl_" + name, v="Center")
    vals = page.text(x1 + pad + keys.elementWidth + 0.1 * page.s, mid,
                     "\n".join(": " + v for _, v in rows), size, "nilai_" + name, v="Center")
    room_w, room_h = x2 - x1 - 2 * pad, y2 - y1 - 2 * pad
    f = min(1.0, room_w / (keys.elementWidth + vals.elementWidth + 0.1 * page.s),
            room_h / max(keys.elementHeight, 1e-9))
    if f < 1.0:
        for el in (keys, vals):
            el.textSize = el.textSize * f
        keys.elementPositionX, keys.elementPositionY = x1 + pad, mid
        vals.elementPositionX = x1 + pad + keys.elementWidth + 0.1 * page.s * f
        vals.elementPositionY = mid


# --------------------------------------------------------------------------- map frame and grids

def _frame(arcpy, lyt, main_map, box, scale, opts):
    """Main frame at the fixed scale, centred on the zoom layer / view / data. Returns the frame,
    its extent and a warning when the data does not fit."""
    mf = lyt.createMapFrame(arcpy.Extent(*box), main_map, base.MAIN_FRAME)
    want = base._main_extent(arcpy, mf, main_map, opts)
    if want:
        mf.camera.setExtent(arcpy.Extent(*want))
    mf.camera.scale = scale
    cur = mf.camera.getExtent()
    warn = None
    if want and (want[2] - want[0] > cur.width * 1.001 or want[3] - want[1] > cur.height * 1.001):
        warn = ("The data is larger than the map face at 1:%d: only its centre is shown. Use "
                "--zoom-layer on a smaller area or a bigger --paper." % scale)
    return mf, (cur.XMin, cur.YMin, cur.XMax, cur.YMax), warn


def _set_grids(arcpy, lyt, grids):
    d = lyt.getDefinition("V3")
    for el in d.elements:
        if el.name == base.MAIN_FRAME:
            el.grids = grids
    lyt.setDefinition(d)


def _rbi_grids(arcpy, spec, sr, s, warnings):
    """SNI 6502 butir 4.3-4.4: black UTM ticks on the edge with numbers at a wider interval, and a
    full blue graticule."""
    black, blue = base._rgb(0, 0, 0), base._rgb(*BLUE)
    grids = []
    if getattr(sr, "type", "") == "Projected":
        ticks = base._grid_lines(spec["tick_m"], METRE_TEMPLATE, black, 5.6 * s, 0.22 * s,
                                 base._line_sym(black, 0.0), 0.32 * s)
        labels = base._grid_lines(spec["label_m"], METRE_TEMPLATE, black, 5.6 * s, 0.22 * s,
                                  base._line_sym(black, 0.0), 0.32 * s)
        lines = [x for x in ticks if x["elementType"] == "Tick"] + \
            [x for x in labels if x["elementType"] == "Label"]
        utm = base._cim(arcpy, {"type": "CIMMeasuredGrid", "name": "Tick UTM", "isVisible": True,
                                "gridLines": lines, "isAutoScaled": False, "useMapClipShape": True,
                                "maxInteriorAngle": 150, "edgeMinimumLength": 25,
                                "neatlineSymbol": base._line_sym(black, 0.6)})
        utm.projectedCoordinateSystem = {"wkid": sr.factoryCode, "latestWkid": sr.factoryCode}
        grids.append(utm)
        if not base.is_utm(sr.name):
            warnings.append("SNI 6502 uses UTM; the map CRS is %s, so the edge ticks show its own "
                            "projected metres." % sr.name)
    else:
        warnings.append("Map is not in a projected CRS: no UTM ticks, only the graticule.")
    grids.append(_graticule(arcpy, spec["graticule_s"], blue, base._line_sym(blue, 0.25 * s), s, 0.10))
    return grids


def _graticule(arcpy, seconds, color, line_sym, s, label_offset, east_labels=True):
    lines = base._grid_lines(seconds / 3600.0, DMS_TEMPLATE, color, 5.4 * s, 0.0, line_sym,
                             label_offset * s)
    if not east_labels:  # KLHK: the panel is only 1 cm from the east edge (Tabel 3)
        for x in lines:
            if x["elementType"] == "Label" and x["gridLineOrientation"] == "EastWest":
                x["toTick"] = {"type": "CIMExteriorTick", "length": 0, "isVisible": False}
    g = base._cim(arcpy, {"type": "CIMGraticule", "name": "Gratikul", "isVisible": True,
                          "gridLines": [x for x in lines if x["elementType"] != "Tick"],
                          "useMapClipShape": True, "maxInteriorAngle": 150, "edgeMinimumLength": 25,
                          "neatlineSymbol": base._line_sym(base._rgb(0, 0, 0), 0.0)})
    g.geographicCoordinateSystem = {"wkid": 4326, "latestWkid": 4326}
    return g


# --------------------------------------------------------------------------- shared items

def _centre_lonlat(arcpy, sr, ext):
    pt = arcpy.PointGeometry(arcpy.Point((ext[0] + ext[2]) / 2.0, (ext[1] + ext[3]) / 2.0), sr)
    if getattr(sr, "type", "") == "Projected":
        pt = pt.projectAs(arcpy.SpatialReference(4326))
    c = pt.firstPoint
    return c.X, c.Y


def _convergence(arcpy, sr, ext):
    """Grid convergence at the map centre in degrees, or None when GeoKit cannot state it."""
    proj = (getattr(sr, "projectionName", "") or "").lower()
    if getattr(sr, "type", "") != "Projected":
        return None
    if "mercator" in proj and "transverse" not in proj:
        return 0.0  # Mercator: grid north is true north everywhere
    if "transverse_mercator" not in proj and "transverse mercator" not in proj:
        return None
    lon, lat = _centre_lonlat(arcpy, sr, ext)
    return specs.grid_convergence_deg(lon, lat, sr.centralMeridian)


def _north_diagram(page, box, gamma, delta):
    """Schematic US/UG/UM lines (angles exaggerated to MIN_DIAGRAM_ANGLE when smaller)."""
    x1, y1, x2, y2 = box
    s = page.s
    page.box(x1, y1, x2, y2, 0.5, "kotak_diagram_utara")
    cx, by, top = (x1 + x2) / 2.0, y1 + 0.25 * s, y2 - 0.55 * s
    length = top - by
    rays = [("US", 0.0)]
    if gamma is not None:
        rays.append(("UG", math.copysign(max(abs(gamma), MIN_DIAGRAM_ANGLE), gamma or 1.0)))
    if delta is not None:
        rays.append(("UM", math.copysign(max(abs(delta), 2.5 * MIN_DIAGRAM_ANGLE), delta or 1.0)))
    for label, ang in rays:
        dx, dy = length * math.sin(math.radians(ang)), length * math.cos(math.radians(ang))
        page.line(cx, by, cx + dx, by + dy, 0.6, "garis_" + label.lower())
        page.text(cx + dx, by + dy + 0.05 * s, label, 4.4, "lbl_" + label.lower(), bold=True, h="Center",
                  v="Bottom")


def _north_text(gamma, delta):
    lines = ["US: Utara Sebenarnya", "UG: Utara Grid", "UM: Utara Magnetis",
             "Konvergensi grid (tengah peta): " + ("tidak dihitung" if gamma is None else specs.dms_text(gamma)),
             "Deklinasi magnetis: " + ("(diisi manual)" if delta is None else specs.dms_text(delta)),
             "Diagram tidak berskala"]
    return "\n".join(lines)


def _inset_or_box(arcpy, page, box, name, title, path, mult, mf, ext, sr, warnings):
    """An inset map from a polygon file in `box` (title inside the box top), else a placeholder.
    Returns the inset name when made."""
    if not path:
        _placeholder(page, box, title, name.split(" - ")[-1].lower().replace(" ", "_"))
        return None
    x1, y1, x2, y2 = box
    page.box(x1, y1, x2, y2, 0.5, "kotak_" + name.split(" - ")[-1].lower().replace(" ", "_"))
    inner = (x1 + 0.12 * page.s, y1 + 0.12 * page.s, x2 - 0.12 * page.s, y2 - 0.55 * page.s)
    try:
        base._inset(page, mf, ext, sr, (name, title, inner, path, mult))
        return name
    except Exception as exc:  # one failing inset must not lose the rest of the layout
        warnings.append("%s: %s" % (title, exc))
        return None


LEGEND_MIN_FONT_PT = 3.0  # GeoKit: before s; lets a long class list shrink instead of being cut


def _legend(page, mf, box, hide, warnings):
    """One column that shrinks its font to fit the box (two columns cut long class labels short);
    a list that still does not fit is reported, not silently dropped."""
    x1, y1, x2, y2 = box
    pad = 0.12 * page.s
    hidden = base._legend(page, mf, x1 + pad, y1 + pad, x2 - pad, y2 - pad, hide)
    for leg in page.lyt.listElements("LEGEND_ELEMENT", "keterangan"):
        leg.showTitle = False
        d = leg.getDefinition("V3")
        d.minFontSize = LEGEND_MIN_FONT_PT * page.s
        leg.setDefinition(d)
        leg.fittingStrategy = "AdjustFontSize"
        if getattr(leg, "isOverflowing", False):  # Pro 3.2+; older versions cannot tell
            warnings.append("Legend does not fit its box: some classes are not shown. Hide layers "
                            "with --hide-legend or use a bigger --paper.")
    page.box(x1, y1, x2, y2, 0.5, "kotak_keterangan")
    return hidden


def _scale_box(page, mf, scale, box):
    x1, y1, x2, y2 = box
    page.box(x1, y1, x2, y2, 0.5, "kotak_skala")
    pad = 0.15 * page.s
    bar = base._scale_bar(page, mf, scale, x1 + pad, x2 - pad, y1 + pad, y2 - pad)
    # Stack the numeric scale over the bar, centred in the box: base spaces them for a taller box.
    d = bar.getDefinition("V3")
    d.labelFrequency = page.arcpy.cim.CIMEnum.ScaleBarFrequency.Divisions  # GeoKit: no crowding
    bar.setDefinition(d)
    txt = page.lyt.listElements("TEXT_ELEMENT", "skala_angka")[0]
    gap, cx = 0.2 * page.s, (x1 + x2) / 2.0
    top = (y1 + y2 + txt.elementHeight + gap + bar.elementHeight) / 2.0
    for el, y in ((txt, top), (bar, top - txt.elementHeight - gap)):
        el.setAnchor("TOP_MID_POINT")
        el.elementPositionX, el.elementPositionY = cx, y


def _area_ha(arcpy, main_map, layer_name):
    """Total area (ha) of a polygon layer of the map, computed in WGS 84 / UTM of its centre
    (Perdirjen PKTL P.6/2017 p. 24: areas in the UTM system). Honours a selection."""
    lyr = next((x for x in main_map.listLayers() if x.name.lower() == layer_name.lower()), None)
    if lyr is None or not lyr.isFeatureLayer:
        raise RuntimeError("Area layer not found among the map's feature layers: %s" % layer_name)
    geoms = [row[0] for row in arcpy.da.SearchCursor(lyr, ["SHAPE@"]) if row[0] is not None]
    if not geoms:
        raise RuntimeError("Area layer %s has no features." % layer_name)
    c = geoms[0].extent
    cen = arcpy.PointGeometry(arcpy.Point((c.XMin + c.XMax) / 2, (c.YMin + c.YMax) / 2),
                              geoms[0].spatialReference).projectAs(arcpy.SpatialReference(4326))
    wkid = specs.utm_wkid(cen.firstPoint.X, cen.firstPoint.Y)
    utm = arcpy.SpatialReference(wkid)
    total = sum(g.projectAs(utm).area for g in geoms) / 10000.0
    return total, wkid


def _common(arcpy, main_map, opts):
    sr = main_map.spatialReference
    datum = getattr(getattr(sr, "GCS", None), "datumName", "")
    return sr, datum, []


def _paper_label(paper, page, official):
    """"SNI (82.5 x 52.5 cm)" / "Perdirjen P.6/2017 (80.0 x 60.0 cm)" / "A3 (42.0 x 29.7 cm)"."""
    key = (paper or "sni").lower()
    return "%s (%.1f x %.1f cm)" % (official if key == "sni" else key.upper(), page[0], page[1])


def _opts_scale(opts):
    try:
        return int(opts.get("scale") or 0)
    except (TypeError, ValueError):
        raise ValueError("--scale must be a whole number, e.g. 25000; got %r." % opts.get("scale"))


def _check_orientation(opts):
    if (opts.get("orientation") or "landscape").lower() != "landscape":
        raise ValueError("The RBI and KLHK layouts are landscape only (SNI 6502 Lampiran D, "
                         "Perdirjen PKTL P.6/2017 Gambar 10).")


def _new_layout(arcpy, aprx, kind, main_map, page_wh):
    lyt = base._new_layout(aprx, "%s - %s" % (LAYOUT_PREFIX[kind], main_map.name), *page_wh)
    for name in INSETS[kind]:  # the inset maps of an earlier run go with it
        for m in aprx.listMaps():
            if m.name == name:
                aprx.deleteItem(m)
    return lyt


def _declination(opts):
    v = opts.get("declination")
    return None if v is None or v == "" else float(v)


# --------------------------------------------------------------------------- RBI

def _rbi_title(page, box, opts, spec, scale):
    x1, y1, x2, y2 = box
    s = page.s
    page.box(x1, y1, x2, y2, 0.7, "kotak_judul")
    cx, w = (x1 + x2) / 2.0, x2 - x1 - 0.3 * s
    lines = [(opts.get("title") or "PETA RUPA BUMI").upper(), "SKALA 1 : {:,}".format(scale).replace(",", ".")]
    if opts.get("sheet_number"):
        lines.append("LEMBAR %s" % opts["sheet_number"])
    lines.append(opts.get("edition") or "EDISI 1 - %d" % datetime.date.today().year)
    t = page.text(cx, y2 - 0.15 * s, "\n".join(lines), 9.0, "lbl_judul", bold=True, h="Center")
    _fit(t, w, (y2 - y1) * 0.72)
    note = "Tata letak: " + spec["sni"] + (" | " + specs.RBI_BORROWED_LAYOUT if scale == 10000 else "")
    _fit(page.text(cx, y1 + 0.1 * s, note, 4.6, "lbl_standar", h="Center", v="Bottom"), w, (y2 - y1) * 0.2)


def _rbi_projection_rows(sr, datum, opts, spec, warnings):
    rows = base.projection_text(sr.name, datum, "dual" if getattr(sr, "type", "") == "Projected" else "dms")
    ci = opts.get("contour_interval")
    if ci not in (None, ""):
        ci = float(ci)
        rows += [("Satuan Tinggi", "Meter"), ("Selang Kontur", specs.contour_text(ci))]
        if abs(ci - spec["contour_m"]) > 1e-9:
            warnings.append("Contour interval %s differs from the %s interval of %s."
                            % (specs.contour_text(ci), spec["sni"], specs.contour_text(spec["contour_m"])))
    return rows


def _rbi_items(arcpy, page, g, mf, ext, ctx):
    it, opts, warnings = g["items"], ctx["opts"], ctx["warnings"]
    _rbi_title(page, it[1], opts, ctx["spec"], ctx["scale"])
    made = [n for n in (
        _inset_or_box(arcpy, page, it["2"], INSETS["rbi"][0], "PETUNJUK LETAK PETA", opts.get("inset_petunjuk"),
                      3.0, mf, ext, ctx["sr"], warnings),
        _inset_or_box(arcpy, page, it["3"], INSETS["rbi"][1], "DIAGRAM LOKASI", opts.get("inset_layer"), None,
                      mf, ext, ctx["sr"], warnings)) if n]
    if made:
        base._add_extent_indicators(arcpy, page.lyt, made)
    _rows(page, it[4], ctx["rows"], "proyeksi")
    _titled_text(page, it[5], "KETERANGAN", None, "simbol")
    hidden = _legend(page, mf, it[6], opts.get("hide_legend") or [], warnings)
    _placeholder(page, it[7], "KETERANGAN IBUKOTA DAN KOTA", "ibukota")
    _titled_text(page, it[8], "KETERANGAN RIWAYAT", opts.get("source") or "(diisi manual)", "riwayat")
    _placeholder(page, it[9], "PETUNJUK PEMBACAAN KOORDINAT GEOGRAFI", "baca_geografi")
    _placeholder(page, it[10], "PETUNJUK PEMBACAAN KOORDINAT UTM", "baca_utm")
    _placeholder(page, it[11], "GAMBAR PEMBAGIAN DAERAH ADMINISTRASI", "gambar_admin")
    _placeholder(page, it[12], "KETERANGAN PEMBAGIAN DAERAH ADMINISTRASI", "ket_admin")
    _scale_box(page, mf, ctx["scale"], it[13])
    _placeholder(page, it[14], "SINGKATAN DAN KESAMAAN ARTI", "singkatan")
    gamma, delta = _convergence(arcpy, ctx["sr"], ext), _declination(opts)
    _titled_text(page, it[15], "ARAH UTARA", _north_text(gamma, delta), "ket_utara")
    _north_diagram(page, it[16], gamma, delta)
    if opts.get("sheet_number"):
        x1, y1, x2, _ = it[16]
        page.text((x1 + x2) / 2.0, y1 - 0.08 * page.s, "Lembar %s" % opts["sheet_number"], 5.2, "lbl_lembar",
                  h="Center")
    return made, hidden, gamma


def build_rbi_layout(arcpy, aprx, main_map, opts):
    """SNI 6502 (1:10.000 to 1:250.000) layout after Lampiran D, at the fixed SNI scale."""
    _check_orientation(opts)
    scale = _opts_scale(opts)
    spec = specs.rbi_spec(scale)
    page_wh = specs.page_size(opts.get("paper"), spec["page"])
    g = specs.rbi_geometry(page_wh)
    sr, datum, warnings = _common(arcpy, main_map, opts)
    lyt = _new_layout(arcpy, aprx, "rbi", main_map, page_wh)
    page = base._Page(arcpy, aprx, lyt, g["s"])
    mf, ext, warn = _frame(arcpy, lyt, main_map, g["face"], scale, opts)
    if warn:
        warnings.append(warn)
    _set_grids(arcpy, lyt, _rbi_grids(arcpy, spec, sr, g["s"], warnings))
    ctx = {"opts": opts, "spec": spec, "scale": scale, "sr": sr, "warnings": warnings,
           "rows": _rbi_projection_rows(sr, datum, opts, spec, warnings)}
    made, hidden, gamma = _rbi_items(arcpy, page, g, mf, ext, ctx)
    if scale == 10000:
        warnings.append("SNI 19-6502.1-2000 sets a 10' graticule, wider than its 2'30\" sheet; "
                        "it is drawn as written.")
    lyt.openView()
    return {"ok": True, "template": "rbi", "engine": "ArcGIS Pro", "layout": lyt.name,
            "standard": spec["sni"], "paper": _paper_label(opts.get("paper"), page_wh, "SNI"),
            "scale": scale, "crs": sr.name, "grid_convergence_deg": gamma, "inset_maps": made,
            "hidden_legend_items": hidden, "warnings": warnings}


# --------------------------------------------------------------------------- KLHK

def _logo(page, box, path, warnings):
    """Item 4: the picture fitted into its box, aspect ratio kept, centred (Pro places a picture at
    its own pixel size otherwise)."""
    x1, y1, x2, y2 = box
    pad = 0.1 * page.s
    try:
        pic = page.aprx.createPictureElement(page.lyt, page.arcpy.Point(x1 + pad, y1 + pad), path, "logo")
        w, h = pic.elementWidth, pic.elementHeight
        f = min((x2 - x1 - 2 * pad) / w, (y2 - y1 - 2 * pad) / h)
        pic.elementWidth, pic.elementHeight = w * f, h * f
        pic.setAnchor("BOTTOM_LEFT_CORNER")  # Pro anchors a new picture at its top-left corner
        pic.elementPositionX = (x1 + x2 - w * f) / 2.0
        pic.elementPositionY = (y1 + y2 - h * f) / 2.0
    except Exception as exc:  # a bad picture must not lose the layout
        warnings.append("Logo: %s" % exc)


def _klhk_header(page, it, opts, warnings):
    s = page.s
    if opts.get("letter_number") or opts.get("sheet_number"):
        x1, y1, x2, y2 = it["2|3"]
        mid = (x1 + x2) / 2.0
        page.box(x1, y1, mid, y2, 0.5, "kotak_nomor_surat")
        page.box(mid, y1, x2, y2, 0.5, "kotak_nomor_lembar")
        for (a, b), key, name in (((x1, mid), "letter_number", "nomor_surat"),
                                  ((mid, x2), "sheet_number", "nomor_lembar")):
            if opts.get(key):
                _fit(page.text((a + b) / 2.0, (y1 + y2) / 2.0, opts[key], 6.0, "lbl_" + name, h="Center",
                               v="Center"), b - a - 0.2 * s, y2 - y1 - 0.1 * s)
    if opts.get("logo"):
        _logo(page, it[4], opts["logo"], warnings)
    x1, y1, x2, y2 = it[5]
    page.box(x1, y1, x2, y2, 0.7, "kotak_judul")
    title = (opts.get("title") or "PETA").upper()
    if opts.get("region"):
        title += "\n" + opts["region"].upper()
    t = page.text((x1 + x2) / 2.0, (y1 + y2) / 2.0, base.wrap_text(title, 28), 10.0, "lbl_judul", bold=True,
                  h="Center", v="Center")
    _fit(t, x2 - x1 - 0.3 * s, y2 - y1 - 0.2 * s)


def _klhk_items(arcpy, page, g, mf, ext, ctx):
    it, opts, warnings = g["items"], ctx["opts"], ctx["warnings"]
    _klhk_header(page, it, opts, warnings)
    if ctx.get("area_text"):
        _rows(page, it[7], [("Luas Areal", ctx["area_text"])], "luas")
    _scale_box(page, mf, ctx["scale"], it[8])
    x1, y1, x2, y2 = it[9]
    page.box(x1, y1, x2, y2, 0.5, "kotak_arah_utara")
    base._north_arrow_big(page, (x1 + x2) / 2.0, y1 + 0.1 * page.s, y2 - 0.1 * page.s)
    _rows(page, it[10], ctx["rows"], "proyeksi")
    hidden = _legend(page, mf, it[11], opts.get("hide_legend") or [], warnings)
    body = "Dasar: %s\nSumber data: %s" % (opts.get("basis") or "(diisi manual)",
                                            opts.get("source") or "(diisi manual)")
    _titled_text(page, it[12], "DASAR DAN SUMBER PETA", body, "dasar_sumber")
    _titled_text(page, it[13], "CATATAN", opts.get("note") or "(diisi manual)", "catatan")
    made = [n for n in (_inset_or_box(arcpy, page, it[14], INSETS["klhk"][0], "PETA SITUASI",
                                      opts.get("inset_layer"), None, mf, ext, ctx["sr"], warnings),) if n]
    if made:
        base._add_extent_indicators(arcpy, page.lyt, made)
    if opts.get("signature"):
        _titled_text(page, it[15], "TANDA TANGAN / LEGALITAS", opts["signature"], "tanda_tangan")
    else:
        _placeholder(page, it[15], "TANDA TANGAN / LEGALITAS", "tanda_tangan")
    x1, y1, x2, y2 = it[16]
    page.box(x1, y1, x2, y2, 0.7, "kotak_instansi")
    org = "%s\n%s" % ((opts.get("author") or "(nama instansi penerbit)").upper(),
                      opts.get("edition") or datetime.date.today().year)
    _fit(page.text((x1 + x2) / 2.0, (y1 + y2) / 2.0, org, 7.0, "lbl_instansi", bold=True, h="Center",
                   v="Center"), x2 - x1 - 0.3 * page.s, y2 - y1 - 0.1 * page.s)
    if g["signature_row"]:
        _placeholder(page, g["signature_row"], "TANDA TANGAN PARA PIHAK", "tanda_tangan_para_pihak")
    return made, hidden


def build_klhk_layout(arcpy, aprx, main_map, opts):
    """Perdirjen PKTL P.6/2017 layout (Tabel 3, Gambar 10/11)."""
    _check_orientation(opts)
    scale = _opts_scale(opts)
    spec = specs.klhk_spec(scale)
    g = specs.klhk_geometry(spec, opts.get("paper"), bool(opts.get("signature_parties")))
    sr, datum, warnings = _common(arcpy, main_map, opts)
    map_scale = scale if g["factor"] == 1.0 else specs.snap_scale(scale / g["factor"])
    if map_scale != scale:
        warnings.append("Paper %s scales the 1:%d format by %.2f: the map is at 1:%d."
                        % (opts.get("paper"), scale, g["factor"], map_scale))
    lyt = _new_layout(arcpy, aprx, "klhk", main_map, g["page"])
    page = base._Page(arcpy, aprx, lyt, g["s"])
    mf, ext, warn = _frame(arcpy, lyt, main_map, g["face"], map_scale, opts)
    if warn:
        warnings.append(warn)
    grey = base._rgb(110, 120, 130)
    _set_grids(arcpy, lyt, [_graticule(arcpy, spec["graticule_s"], base._rgb(0, 0, 0),
                                       base._line_sym(grey, 0.22 * g["s"]), g["s"], 0.3,
                                       east_labels=False)])
    ctx = {"opts": opts, "scale": map_scale, "sr": sr, "warnings": warnings,
           "rows": base.projection_text(sr.name, datum, "dms") + [("Interval Grid", specs.interval_text(
               spec["graticule_s"]))]}
    if opts.get("area_layer"):
        ha, wkid = _area_ha(arcpy, main_map, opts["area_layer"])
        ctx["area_text"] = specs.area_text(ha)
        ctx["area"] = {"ha": ha, "crs_wkid": wkid}
    made, hidden = _klhk_items(arcpy, page, g, mf, ext, ctx)
    lyt.openView()
    return {"ok": True, "template": "klhk", "engine": "ArcGIS Pro", "layout": lyt.name,
            "standard": "Perdirjen PKTL P.6/PKTL/SETDIT/KUM.1/11/2017",
            "paper": _paper_label(opts.get("paper"), g["page"], "Perdirjen P.6/2017"),
            "scale": map_scale, "crs": sr.name, "area": ctx.get("area"), "inset_maps": made,
            "hidden_legend_items": hidden, "warnings": warnings}
