# -*- coding: utf-8 -*-
"""Specifications and page geometry for the RBI (SNI 6502), KLHK (Perdirjen PKTL
P.6/PKTL/SETDIT/KUM.1/11/2017) and geological map (SNI 13-4691-1998) layouts. Plain Python, testable without arcpy.

Installed next to the Pro bridge as geokit_pro_layout_sni_specs.py. Every number below comes
from the document named next to it (see Docs/GEOKIT_RISET_SNI_RBI_GEOLOGI_HASIL.md); values that
are GeoKit's own choices are marked "GeoKit".
"""
import math

A_PAPERS = {"a4": (29.7, 21.0), "a3": (42.0, 29.7), "a2": (59.4, 42.0), "a1": (84.1, 59.4),
            "a0": (118.9, 84.1)}
FONT_REF_WIDTH_CM = 29.7  # GeoKit: fonts are sized for A4 landscape and grow with the page width

# SNI 6502.2/.3/.4:2010 butir 4.3, 4.4, 5.2 and 4.2; SNI 19-6502.1-2000 butir 5.6, 6.2, 6.3, 9.4.
# page = trimmed map size (cm, landscape); tick/label = UTM ticks on the edge and their numbers (m);
# graticule = blue graticule interval (seconds of arc); contour = the SNI contour interval (m).
RBI_SPECS = {
    10000: {"sni": "SNI 19-6502.1-2000", "page": (59.5, 54.5), "tick_m": 200, "label_m": 1000,
            "graticule_s": 600, "contour_m": 5.0},
    25000: {"sni": "SNI 6502.2:2010", "page": (82.5, 52.5), "tick_m": 1000, "label_m": 5000,
            "graticule_s": 30, "contour_m": 12.5},
    50000: {"sni": "SNI 6502.3:2010", "page": (82.5, 52.5), "tick_m": 1000, "label_m": 5000,
            "graticule_s": 60, "contour_m": 25.0},
    250000: {"sni": "SNI 6502.4:2010", "page": (82.5, 52.5), "tick_m": 10000, "label_m": 50000,
             "graticule_s": 600, "contour_m": 100.0},
}
# SNI 19-6502.1-2000 has no layout figure in the scan the owner has (Lampiran D-F missing): its
# sheets use the 16-item layout of the 2010 parts (owner decision 2026-12-04).
RBI_BORROWED_LAYOUT = "Tata letak mengikuti Lampiran D SNI 6502.2-6502.4:2010"

# Lampiran D (SNI 6502.2:2010 p. 38), measured off the figure as fractions of the drawing's
# bounding box (x from the left, y from the top). The figure has no dimensions.
RBI_FACE = (0.0, 0.0, 0.825, 0.804)
RBI_COLUMN = {1: (0.856, 0.004, 1.0, 0.148), "2": (0.856, 0.214, 0.927, 0.313),
              "3": (0.929, 0.214, 1.0, 0.313), 4: (0.856, 0.342, 1.0, 0.388),
              5: (0.856, 0.400, 1.0, 0.431), 6: (0.856, 0.437, 1.0, 0.670),
              7: (0.856, 0.676, 1.0, 0.701), 8: (0.856, 0.703, 1.0, 0.773),
              9: (0.856, 0.779, 1.0, 0.882), 10: (0.856, 0.893, 1.0, 1.0)}
RBI_BOTTOM = {16: (0.0, 0.887, 0.050, 1.0), 15: (0.050, 0.887, 0.100, 1.0),
              14: (0.131, 0.887, 0.189, 1.0), 13: (0.266, 0.887, 0.580, 1.0),
              12: (0.670, 0.887, 0.740, 1.0), 11: (0.749, 0.887, 0.819, 1.0)}
RBI_MARGIN_CM = 1.2  # GeoKit: room for the tick numbers around the drawing

# Perdirjen PKTL P.6/2017 Tabel 3 (p. 12): paper, map face ("isi peta"), panel ("informasi tepi")
# and the gap between the two frames, in cm. Scales 1:25.000 and 1:100.000 use the 1:50.000 format
# (p. 11: "skala sama dengan atau lebih besar 1 : 100.000 menggunakan frame indeks RBI 50.000").
KLHK_FORMATS = {
    "50k": {"page": (80.0, 60.0), "face": (55.60, 55.60), "panel_w": 16.50, "gap": 1.0},
    "250k": {"page": (90.0, 51.0), "face": (66.65, 44.49), "panel_w": 16.50, "gap": 1.0},
}
# p. 11: graticule interval per scale (seconds of arc).
KLHK_SCALES = {25000: ("50k", 150), 50000: ("50k", 300), 100000: ("50k", 600), 250000: ("250k", 1200)}
KLHK_SIGNATURE_ROW_CM = 15.0  # p. 12; drawn as a row under map and panel, as Gambar 11 shows
# Gambar 10 (p. 31), panel items top to bottom as fractions of the panel height (GeoKit: the
# figure has no dimensions). Item 6 (coordinates) is on the map frame.
KLHK_PANEL = [("2|3", 0.000, 0.050), (4, 0.050, 0.105), (5, 0.105, 0.175), (7, 0.175, 0.205),
              (8, 0.205, 0.300), (9, 0.300, 0.345), (10, 0.345, 0.400), (11, 0.400, 0.620),
              (12, 0.620, 0.690), (13, 0.690, 0.740), (14, 0.740, 0.870), (15, 0.870, 0.950),
              (16, 0.950, 1.000)]
# SNI 13-4691-1998. Butir 1.4(2): 1:250.000 and larger are "skala besar"; 2.5.2(1): those print on
# 100 cm x 65 cm; 2.6(1): UTM; 2.7: the "rangka jala" (grid) per scale, in seconds of arc.
# label_s is GeoKit's: one label every few grid lines (about 7.4 cm apart), since a label on every
# line would overlap. Gambar 7 (p. 23) is portrait, so the page is 65 wide (owner decision
# 2026-12-04).
GEOLOGI_SPECS = {
    25000: {"grid_s": 15, "label_s": 60, "sheet": "7'30\" x 7'30\""},
    50000: {"grid_s": 30, "label_s": 120, "sheet": "15' x 15'"},
    100000: {"grid_s": 60, "label_s": 240, "sheet": "30' x 30'"},
    250000: {"grid_s": 60, "label_s": 600, "sheet": "1°30' x 1°"},
}
GEOLOGI_PAGE = (65.0, 100.0)
GEOLOGI_MARGIN_CM = 1.0  # GeoKit
# Gambar 7 measured as fractions of its frame without the 1-14 key strip (x from the left, y from
# the top); stretched over the page (owner decision 2026-12-04; 2.4(1) allows cartographic
# deviations). The figure has no dimensions.
GEOLOGI_FACE = (0.019, 0.100, 0.802, 0.799)
GEOLOGI_ITEMS = {2: (0.016, 0.029, 0.143, 0.085), 3: (0.645, 0.029, 0.799, 0.085),
                 4: (0.824, 0.108, 0.984, 0.289), 5: (0.824, 0.310, 0.984, 0.598),
                 6: (0.824, 0.613, 0.984, 0.799), 10: (0.029, 0.814, 0.133, 0.886),
                 9: (0.160, 0.814, 0.627, 0.886), 8: (0.655, 0.814, 0.805, 0.886),
                 7: (0.833, 0.814, 0.982, 0.886), 14: (0.035, 0.918, 0.187, 0.984),
                 13: (0.256, 0.918, 0.574, 0.984), 12: (0.658, 0.918, 0.805, 0.984),
                 11: (0.869, 0.918, 0.951, 0.984)}
STD_SCALES = [10000, 25000, 50000, 75000, 100000, 125000, 150000, 200000, 250000, 300000,
              400000, 500000, 750000, 1000000]


def rbi_spec(scale):
    if scale not in RBI_SPECS:
        raise ValueError("RBI scale must be one of %s (SNI 6502); got %r."
                         % (", ".join("1:%d" % k for k in sorted(RBI_SPECS)), scale))
    return RBI_SPECS[scale]


def klhk_spec(scale):
    if scale not in KLHK_SCALES:
        raise ValueError("KLHK scale must be one of %s (Perdirjen PKTL P.6/2017); got %r."
                         % (", ".join("1:%d" % k for k in sorted(KLHK_SCALES)), scale))
    fmt, grat_s = KLHK_SCALES[scale]
    return dict(KLHK_FORMATS[fmt], graticule_s=grat_s, format=fmt)


def geologi_spec(scale):
    if scale not in GEOLOGI_SPECS:
        raise ValueError("Geological map scale must be one of %s (SNI 13-4691-1998, large scale); got %r."
                         % (", ".join("1:%d" % k for k in sorted(GEOLOGI_SPECS)), scale))
    return GEOLOGI_SPECS[scale]


def geologi_geometry(paper):
    """Page boxes of Gambar 7 over a portrait page: 65 x 100 cm, or an A size turned upright."""
    w, h = page_size(paper, (GEOLOGI_PAGE[1], GEOLOGI_PAGE[0]))
    pw, ph = min(w, h), max(w, h)
    m = GEOLOGI_MARGIN_CM * pw / GEOLOGI_PAGE[0]
    x0, y_top, fw, fh = m, ph - m, pw - 2 * m, ph - 2 * m
    g = {"page": (pw, ph), "s": font_factor(pw), "frame": (m, m, pw - m, ph - m),
         "face": _place(GEOLOGI_FACE, x0, y_top, fw, fh), "items": {}}
    for k, frac in GEOLOGI_ITEMS.items():
        g["items"][k] = _place(frac, x0, y_top, fw, fh)
    return g


def page_size(paper, official):
    """(width, height) cm: the official size for "sni" (default), else an ISO A size, landscape."""
    key = (paper or "sni").lower()
    if key == "sni":
        return official
    if key not in A_PAPERS:
        raise ValueError("Unknown paper %r: use sni, a4, a3, a2, a1 or a0." % paper)
    return A_PAPERS[key]


def font_factor(page_w):
    return page_w / FONT_REF_WIDTH_CM


def _place(frac, x0, y_top, w, h):
    """A box given as fractions (x1, y1 from top, x2, y2 from top) -> page cm (x1, y1, x2, y2)."""
    fx1, fy1, fx2, fy2 = frac
    return (x0 + fx1 * w, y_top - fy2 * h, x0 + fx2 * w, y_top - fy1 * h)


def rbi_geometry(page):
    """Page boxes (cm, origin bottom-left) of the Lampiran D layout stretched over the page."""
    pw, ph = page
    m = RBI_MARGIN_CM * pw / 82.5
    x0, y_top, w, h = m, ph - m, pw - 2 * m, ph - 2 * m
    g = {"page": page, "s": font_factor(pw), "face": _place(RBI_FACE, x0, y_top, w, h), "items": {}}
    for k, frac in list(RBI_COLUMN.items()) + list(RBI_BOTTOM.items()):
        g["items"][k] = _place(frac, x0, y_top, w, h)
    return g


def klhk_geometry(spec, paper, signature_row):
    """Page boxes for Tabel 3: map face left, panel right, 1 cm apart, centred on the page
    (GeoKit: the margins are not given). Another paper scales the whole format down or up
    ("disesuaikan secara proporsional", p. 12); returns the factor used."""
    off_w, off_h = spec["page"]
    if signature_row:
        off_h += KLHK_SIGNATURE_ROW_CM
    if (paper or "sni").lower() == "sni":
        page, f = (off_w, off_h), 1.0
    else:
        pw, ph = page_size(paper, None)
        f = min(pw / off_w, ph / off_h)
        page = (pw, ph)
    fw, fh = spec["face"][0] * f, spec["face"][1] * f
    pnl, gap = spec["panel_w"] * f, spec["gap"] * f
    content_w = fw + gap + pnl
    content_h = fh + (KLHK_SIGNATURE_ROW_CM * f if signature_row else 0.0)
    x0 = (page[0] - content_w) / 2.0
    y0 = (page[1] - content_h) / 2.0
    top = y0 + content_h
    g = {"page": page, "factor": f, "s": font_factor(page[0]),
         "face": (x0, top - fh, x0 + fw, top),
         "panel": (x0 + fw + gap, top - fh, x0 + content_w, top),
         "signature_row": (x0, y0, x0 + content_w, top - fh - gap) if signature_row else None}
    px1, py1, px2, py2 = g["panel"]
    ph_ = py2 - py1
    g["items"] = {k: (px1, py2 - b * ph_, px2, py2 - a * ph_) for k, a, b in KLHK_PANEL}
    return g


def snap_scale(scale):
    return next((s for s in STD_SCALES if s >= scale), STD_SCALES[-1])


def area_text(ha):
    """Perdirjen PKTL P.6/2017 p. 24: >= 500 ha without decimals, 50 to < 500 ha with 2 and
    < 50 ha with 3, in hectares; Indonesian separators."""
    places = 0 if ha >= 500 else (2 if ha >= 50 else 3)
    txt = "{:,.{p}f}".format(ha, p=places)
    return txt.replace(",", "#").replace(".", ",").replace("#", ".") + " ha"


def grid_convergence_deg(lon, lat, central_meridian):
    """Angle from true north to grid north at (lon, lat) for a Transverse Mercator grid, positive
    when grid north lies east of true north: gamma = atan(tan(lon - lon0) * sin(lat)) (Snyder 1987,
    spherical form)."""
    return math.degrees(math.atan(math.tan(math.radians(lon - central_meridian))
                                  * math.sin(math.radians(lat))))


def dms_text(deg, pos="T", neg="B"):
    """0°03'12" T / B (Timur/Barat); seconds rounded."""
    side = pos if deg >= 0 else neg
    total = int(round(abs(deg) * 3600))
    return "%d°%02d'%02d\" %s" % (total // 3600, (total % 3600) // 60, total % 60, side)


def interval_text(seconds):
    if seconds < 60:
        return '%d"' % seconds
    if seconds % 60 == 0:
        return "%d'" % (seconds // 60)
    return "%d'%02d\"" % (seconds // 60, seconds % 60)


def contour_text(metres):
    txt = ("%g" % metres).replace(".", ",")
    return txt + " m"


def utm_wkid(lon, lat):
    """WGS 84 / UTM zone of a point: 326zz north, 327zz south."""
    zone = min(60, max(1, int((lon + 180.0) // 6.0) + 1))
    return (32600 if lat >= 0 else 32700) + zone
