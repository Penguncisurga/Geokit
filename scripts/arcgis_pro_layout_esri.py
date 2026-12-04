# -*- coding: utf-8 -*-
"""Layouts from the templates that ship with the user's own ArcGIS Pro (*.pagx).

GeoKit never copies or bundles these files (Esri Master Agreement, Attachment B: no redistribution
of Esri components); it imports them from the user's installation with
ArcGISProject.importDocument and points the template's map frame at the user's map.

Loaded by geokit_pro_bridge.py from its own folder (installed as geokit_pro_layout_esri.py).
"""
import os

LAYOUT_PREFIX = "GeoKit Esri"
# Relative to the Pro install folder (arcpy.GetInstallInfo()["InstallDir"]).
TEMPLATE_FOLDERS = (
    os.path.join("Resources", "LayoutTemplates", "en-US"),
    os.path.join("Resources", "ArcToolBox", "Templates", "ExportWebMapTemplates"),
)
# The frame each template draws the main map in: layout templates and web-map templates.
MAIN_FRAME_NAMES = ("Map Frame", "WEBMAP_MAP_FRAME")
# Request field -> the template text elements it fills (names as Esri ships them).
TEXT_TARGETS = (
    ("title", ("Map Title", "Title")),
    ("author", ("Author",)),
    ("source", ("Credits",)),
)
PAD_FRACTION = 0.08  # same margin around the zoom extent as the PerKaBIG generator


def template_folders(install_dir):
    return [os.path.join(install_dir, f) for f in TEMPLATE_FOLDERS]


def available_templates(folders, listdir=os.listdir, isdir=os.path.isdir):
    """{stem: path} of every *.pagx in the given folders; the first folder wins a name clash."""
    found = {}
    for folder in folders:
        if not isdir(folder):
            continue
        for f in sorted(listdir(folder)):
            stem, ext = os.path.splitext(f)
            if ext.lower() == ".pagx" and stem not in found:
                found[stem] = os.path.join(folder, f)
    return found


def find_template(found, name):
    """Path of template `name` (case-insensitive, with or without .pagx), else ValueError listing
    what this Pro installation has."""
    want = (name or "").strip()
    if want.lower().endswith(".pagx"):
        want = want[:-5]
    for stem, path in found.items():
        if stem.lower() == want.lower():
            return stem, path
    have = ", ".join(sorted(found)) or "(none: is ArcGIS Pro installed?)"
    raise ValueError("Unknown Esri template %r. This ArcGIS Pro has: %s" % (name, have))


def layout_name(stem, map_name):
    return "%s - %s - %s" % (LAYOUT_PREFIX, stem, map_name)


def text_updates(opts, element_names):
    """[(element name, text)] for the request fields that have a matching element, and the
    request fields that have none in this template."""
    updates, skipped = [], []
    for key, targets in TEXT_TARGETS:
        val = opts.get(key)
        if val is None:
            continue
        hits = [n for n in element_names if n in targets]
        if hits:
            updates.extend((n, str(val)) for n in hits)
        else:
            skipped.append(key)
    return updates, skipped


def padded(xmin, ymin, xmax, ymax, frac=PAD_FRACTION):
    dx, dy = (xmax - xmin) * frac, (ymax - ymin) * frac
    return xmin - dx, ymin - dy, xmax + dx, ymax + dy


def _drop_old(aprx, name):
    """The layout from an earlier run and the overview maps it imported (named after it)."""
    for old in aprx.listLayouts():
        if old.name == name:
            aprx.deleteItem(old)
    for m in aprx.listMaps():
        if m.name.startswith(name + " - "):
            aprx.deleteItem(m)


def _main_frame(lyt):
    frames = lyt.listElements("MAPFRAME_ELEMENT")
    for want in MAIN_FRAME_NAMES:
        for f in frames:
            if f.name == want:
                return f, [x for x in frames if x is not f]
    raise RuntimeError("Template has no map frame named %s." % " or ".join(MAIN_FRAME_NAMES))


def union_extent(extents):
    """(xmin, ymin, xmax, ymax) around all the given extents, or None."""
    if not extents:
        return None
    return (min(e[0] for e in extents), min(e[1] for e in extents),
            max(e[2] for e in extents), max(e[3] for e in extents))


def _zoom(arcpy, mf, main_map, opts):
    """The zoom layer, else the map's view extent, else its visible data layers. Basemaps are left
    out, as in the PerKaBIG generator: a world basemap would zoom the frame out to the globe."""
    lyr = opts.get("zoom_layer_obj")
    if lyr is not None:
        e = mf.getLayerExtent(lyr, False, True)
        mf.camera.setExtent(arcpy.Extent(*padded(e.XMin, e.YMin, e.XMax, e.YMax)))
        return
    if opts.get("view_extent"):
        mf.camera.setExtent(arcpy.Extent(*opts["view_extent"]))
        return
    boxes = []
    for x in main_map.listLayers():
        if x.isGroupLayer or x.isBasemapLayer or not x.visible:
            continue
        e = mf.getLayerExtent(x, False, True)
        if e is not None:
            boxes.append((e.XMin, e.YMin, e.XMax, e.YMax))
    ext = union_extent(boxes)
    if ext is None:
        raise RuntimeError("Map %s has no visible data layer to zoom to: pass --zoom-layer." % main_map.name)
    mf.camera.setExtent(arcpy.Extent(*padded(*ext)))


def _follow_overview(arcpy, ov, mf, ratio):
    """Centre an overview frame on the main frame's extent, keeping the template's own scale
    ratio between the two frames."""
    e = mf.camera.getExtent()
    sr = mf.map.spatialReference
    poly = arcpy.Polygon(arcpy.Array([arcpy.Point(e.XMin, e.YMin), arcpy.Point(e.XMin, e.YMax),
                                      arcpy.Point(e.XMax, e.YMax), arcpy.Point(e.XMax, e.YMin)]), sr)
    ov_sr = ov.map.spatialReference
    if ov_sr is not None and sr is not None and ov_sr.factoryCode != sr.factoryCode:
        poly = poly.projectAs(ov_sr)
    ov.camera.setExtent(poly.extent)
    ov.camera.scale = mf.camera.scale * ratio


def _point_frames(arcpy, aprx, lyt, main_map, name, opts):
    """Main frame -> the user's map; template maps no frame uses any more are removed; overview
    frames keep their basemap and follow the main extent. Returns the overview map names."""
    mf, others = _main_frame(lyt)
    tpl_main = mf.map
    tpl_scale = mf.camera.scale if tpl_main is not None else None
    ratios = {f.name: (f.camera.scale / tpl_scale) if tpl_scale else None
              for f in others if f.map is not None}
    mf.map = main_map
    _zoom(arcpy, mf, main_map, opts)
    if tpl_main is not None and all(f.map is None or f.map.name != tpl_main.name for f in others):
        aprx.deleteItem(tpl_main)
    overviews = []
    for f in others:
        if f.map is None:
            continue
        f.map.name = "%s - %s" % (name, f.name)
        if ratios.get(f.name):
            _follow_overview(arcpy, f, mf, ratios[f.name])
        overviews.append(f.map.name)
    return overviews


def build_esri_layout(arcpy, aprx, main_map, opts):
    """Import the named template from this Pro installation and point it at `main_map`."""
    found = available_templates(template_folders(arcpy.GetInstallInfo()["InstallDir"]))
    stem, path = find_template(found, opts.get("esri_name"))
    name = layout_name(stem, main_map.name)
    _drop_old(aprx, name)
    lyt = aprx.importDocument(path)
    lyt.name = name
    overviews = _point_frames(arcpy, aprx, lyt, main_map, name, opts)
    texts = {e.name: e for e in lyt.listElements("TEXT_ELEMENT")}
    updates, skipped = text_updates(opts, list(texts))
    for el_name, val in updates:
        texts[el_name].text = val
    warnings = []
    if skipped:
        warnings.append("Template %s has no element for: %s." % (stem, ", ".join(skipped)))
    if overviews:
        warnings.append("Overview frame(s) keep the template's online basemap (%s): it draws "
                        "only with an internet connection." % ", ".join(overviews))
    return {"ok": True, "engine": "ArcGIS Pro", "template": stem, "layout": name,
            "map": main_map.name, "source_file": path,
            "page": "%g x %g %s" % (lyt.pageWidth, lyt.pageHeight, lyt.pageUnits),
            "scale": round(_main_frame(lyt)[0].camera.scale),
            "updated_elements": [n for n, _ in updates], "warnings": warnings}
