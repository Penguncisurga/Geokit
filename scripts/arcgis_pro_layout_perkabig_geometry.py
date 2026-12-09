# -*- coding: utf-8 -*-
"""Page geometry, scales, texts and logo/orientation rules of the PerKaBIG layout for ArcGIS Pro.

Plain Python (no arcpy), so it can be tested on its own. Installed next to the Pro bridge as
geokit_pro_layout_perkabig_geometry.py and loaded by geokit_pro_layout.py, which re-exports
every name below.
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
# PerKaBIG 3/2016 Lampiran D Tabel D-1 text sizes (pt) as (A1, A0), by GeoKit element name; the
# same numbers `geokit qa --profile perkabig` checks (src/commands/qa_profiles.rs, D1_SIZES and
# D1_SCALEBAR). The title is a range (14-18 / 32-36): GeoKit takes the top of it.
D1_TEXT_PT = {
    "lbl_judul": (18.0, 36.0),
    "skala_angka": (13.0, 26.0),
    "skala_batang": (7.0, 14.0),
    "lbl_nomor_lembar": (13.0, 26.0),
    "lbl_nama_wilayah": (25.0, 50.0),
    "arah_utara_u": (10.0, 18.0),
    "lbl_edisi": (8.0, 16.0),
    "lbl_proyeksi": (7.0, 14.0),
    "lbl_proyeksi_nilai": (7.0, 14.0),
    "lbl_instansi_hdr": (6.0, 12.0),
    "lbl_instansi": (6.0, 12.0),
    "lbl_hak_cipta": (6.0, 9.0),
    "lbl_sumber_hdr": (9.0, 18.0),
    "lbl_sumber_riwayat": (9.0, 18.0),
    "lbl_sumber_peta_dasar": (9.0, 18.0),
    "lbl_catatan": (9.0, 18.0),
}
INSET_DIAGRAM = "GeoKit - Diagram Lokasi"
INSET_PETUNJUK = "GeoKit - Petunjuk Letak Peta"


def credits_text(layout_name):
    """SUMBER DATA line with Pro's service layer credits for `layout_name` (layout dynamic text).

    With this element on the layout Pro stops drawing the credits inside the map frame.
    """
    name = (str(layout_name).replace("&", "&amp;").replace('"', "&quot;")
            .replace("<", "&lt;").replace(">", "&gt;"))
    return 'Peta dasar: <dyn type="layout" name="%s" property="serviceLayerCredits"/>' % name


CREDITS_WRAP_SLACK = 1.1  # word wrap leaves part of each line empty
CREDITS_MIN_FACTOR = 0.6
CREDITS_FACTOR_STEP = 0.05


def credits_lines_fit(width, line_h, max_w, room):
    """True when a one-line text `width` long, wrapped into `max_w`, fits `room` high."""
    lines = 1.0 if width <= max_w else -(-width * CREDITS_WRAP_SLACK // max_w)
    return lines * line_h <= room


def credits_font_factor(width, line_h, max_w, room):
    """Largest font factor (1.0 down to 0.6) at which the wrapped credits fit the box.

    `width` and `line_h` are the one-line size at full font; both scale with the factor.
    """
    f = 1.0
    while f > CREDITS_MIN_FACTOR + 1e-9 and not credits_lines_fit(width * f, line_h * f, max_w, room):
        f = round(f - CREDITS_FACTOR_STEP, 2)
    return max(f, CREDITS_MIN_FACTOR)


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


def text_pt(name, a4_pt, paper):
    """Printed size (pt) of the text element `name`, whose A4 size is `a4_pt`.

    A1 and A0 take the Tabel D-1 size. A4, A3 and A2 are GeoKit adaptations: the A4 size times the
    paper factor, but no larger than the A1 size (owner decision D1, 2026-12-09). A text that
    Tabel D-1 does not list (subtitle, legend, inset titles) keeps the paper factor on every paper."""
    key = (paper or "a4").lower()
    factor = PAPER_SPECS[key][2]
    d1 = D1_TEXT_PT.get(name)
    if d1 is None:
        return a4_pt * factor
    if key == "a1":
        return d1[0]
    if key == "a0":
        return d1[1]
    return min(a4_pt * factor, d1[0])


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


def scale_snap_warning(fitted):
    """Warning when the scale that fits the map lies outside STD_SCALES, so snap_scale changes the view; else None."""
    if fitted < STD_SCALES[0]:
        return ("The map fits the frame at 1:%d, larger than the largest standard scale 1:%d: it is shown at "
                "1:%d and fills only part of the frame." % (round(fitted), STD_SCALES[0], STD_SCALES[0]))
    if fitted > STD_SCALES[-1]:
        return ("The map needs 1:%d to fit the frame, smaller than the smallest standard scale 1:%d: it is "
                "shown at 1:%d and cropped." % (round(fitted), STD_SCALES[-1], STD_SCALES[-1]))
    return None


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


DIGIT_WIDTH_EM = 0.556  # Arial digits are 556/1000 em wide
LABEL_AIR_CHARS = 0.5  # free space wanted between two neighbouring labels
PT_TO_CM = 2.54 / 72.0


def scalebar_midpoint_crowded(bar_cm, division, label_pt):
    """True when the first-midpoint label (division/2) would touch the division label next to it.

    The two labels stand a quarter of the 2-division bar apart; each takes half its width on that
    side, plus half a character of air. Large papers scale the label text faster than the bar grows
    (A0 at 1:2.500: "125" ran into "250")."""
    if not bar_cm or not label_pt:
        return False
    char_cm = DIGIT_WIDTH_EM * label_pt * PT_TO_CM
    chars = len("%g" % (division / 2.0)) + len("%g" % division)
    return bar_cm / 4.0 < (chars / 2.0 + LABEL_AIR_CHARS) * char_cm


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


def fit_ratio(ext, frame_w, frame_h):
    """Map units per page cm once `ext` is fitted to the frame: the smaller, the larger the scale."""
    xmin, ymin, xmax, ymax = ext
    return max((xmax - xmin) / frame_w, (ymax - ymin) / frame_h)


def pick_orientation(ext, paper, grid_mode):
    """`--orientation auto`: the orientation whose map face shows `ext` at the larger scale; a tie
    keeps landscape, the PerKaBIG 3/2016 orientation. Returns (orientation, {orientation: ratio})."""
    ratios = {}
    for o in ("landscape", "portrait"):
        x1, y1, x2, y2 = page_geometry(paper, grid_mode, o)["map"]
        ratios[o] = fit_ratio(ext, x2 - x1, y2 - y1)
    return ("portrait" if ratios["portrait"] < ratios["landscape"] else "landscape"), ratios


def png_size(path):
    """(width, height) in pixels from a PNG header."""
    import struct
    with open(path, "rb") as fh:
        head = fh.read(24)
    if head[:8] != b"\x89PNG\r\n\x1a\n" or head[12:16] != b"IHDR":
        raise ValueError("--logo must be a PNG file: %s" % path)
    w, h = struct.unpack(">II", head[16:24])
    if not w or not h:
        raise ValueError("--logo has no pixels: %s" % path)
    return w, h


def logo_box(g, low, width_cm, px_size):
    """Logo (x1, y1, x2, y2) at the left of the institution band, `width_cm` wide (PerKaBIG 3/2016
    Tabel D-1 no. 11: 1.5 cm on A1, 3 cm on A0; elsewhere --logo-width-mm), height from the PNG.
    Raises when it is taller than the band or wider than half of the information column."""
    s, pad = g["s"], g["pad"]
    col = g["x_info"][1] - g["x_info"][0]
    top, bot = low["org"][1] - 0.10 * s, low["edition_sep"] + 0.10 * s
    h = width_cm * px_size[1] / float(px_size[0])
    if h > top - bot:
        raise ValueError("The logo would be %.2f cm tall at %.2f cm wide; the institution band has "
                         "%.2f cm. Use a wider PNG or a smaller --logo-width-mm." % (h, width_cm, top - bot))
    if width_cm > col / 2.0:
        raise ValueError("A %.2f cm wide logo takes more than half of the %.2f cm information column."
                         % (width_cm, col))
    x1, mid = g["x_info"][0] + pad, (top + bot) / 2.0
    return x1, mid - h / 2.0, x1 + width_cm, mid + h / 2.0


def scale_props(obj, names, factor):
    """Multiply the set numeric attributes `names` of a CIM object by the paper factor: the Pro
    styles size legends and scale bars for A4, so larger paper needs them grown to match."""
    for n in names:
        v = getattr(obj, n, None)
        if isinstance(v, (int, float)) and not isinstance(v, bool):
            setattr(obj, n, v * factor)
