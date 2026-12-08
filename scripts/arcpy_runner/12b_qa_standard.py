# --- qa --profile (PR-K3): this runner only reads a layout and measures it; the rules are Rust's ---

QS_COLOR_MODELS = {"CIMRGBColor": ("RGB", 3), "CIMCMYKColor": ("CMYK", 4), "CIMHSVColor": ("HSV", 3),
                   "CIMHSLColor": ("HSL", 3), "CIMGrayColor": ("Gray", 1), "CIMLABColor": ("Lab", 3),
                   "CIMXYZColor": ("XYZ", 3), "CIMSpotColor": ("Spot", 1)}
QS_PATTERN_FILLS = ("CIMHatchFill", "CIMPictureFill")
QS_MM_PER_UNIT = {"MILLIMETER": 1.0, "CENTIMETER": 10.0, "INCH": 25.4, "POINT": 25.4 / 72.0}
QS_MM2_PER_M2 = 1.0e6


def _qs_walk(obj, grid=False):
    """Every dict of a CIM JSON tree, with whether it sits under a map frame's `grids`."""
    if isinstance(obj, dict):
        yield obj, grid
        for k, v in obj.items():
            yield from _qs_walk(v, grid or k == "grids")
    elif isinstance(obj, list):
        for v in obj:
            yield from _qs_walk(v, grid)


def _qs_color(c):
    """{"model", "values", "alpha"} of a CIM colour dict, or None. Alpha is the extra last value."""
    if not isinstance(c, dict) or c.get("type") not in QS_COLOR_MODELS:
        return None
    model, n = QS_COLOR_MODELS[c["type"]]
    vals = [float(v) for v in (c.get("values") or [])]
    alpha = vals[n] if len(vals) > n else 100.0
    return {"model": model, "values": vals[:n], "alpha": alpha}


def _qs_color_models(doc):
    """How many colours of each model the layout document holds."""
    out = {}
    for d, _ in _qs_walk(doc):
        c = _qs_color(d)
        if c:
            out[c["model"]] = out.get(c["model"], 0) + 1
    return out


def _qs_fill(symbol):
    """Colour of the first enabled solid fill of a polygon symbol (text and background symbols)."""
    for layer in (symbol or {}).get("symbolLayers") or []:
        if layer.get("type") == "CIMSolidFill" and layer.get("enable", True):
            return _qs_color(layer.get("color"))
    return None


def _qs_strokes(obj, where, factor):
    """Drawn solid strokes under `obj` (not inside text symbols), width in printed pt."""
    out = []

    def visit(o, grid, in_text):
        if isinstance(o, dict):
            if o.get("type") == "CIMTextSymbol":
                in_text = True
            if o.get("type") == "CIMSolidStroke" and not in_text and o.get("enable", True):
                col = _qs_color(o.get("color"))
                if col is None or col["alpha"] > 0:
                    out.append({"where": where, "width_pt": float(o.get("width", 0.0)) * factor, "grid": grid})
            for k, v in o.items():
                visit(v, grid or k == "grids", in_text)
        elif isinstance(o, list):
            for v in o:
                visit(v, grid, in_text)

    visit(obj, False, False)
    return out


def _qs_text(sym_ref, where, role, factor, **extra):
    """One text entry from a CIMSymbolReference holding a CIMTextSymbol, or None."""
    sym = (sym_ref or {}).get("symbol") or {}
    if sym.get("type") != "CIMTextSymbol":
        return None
    entry = {"where": where, "role": role, "size_pt": float(sym.get("height", 0.0)) * factor,
             "font": sym.get("fontFamilyName"), "color": _qs_fill(sym.get("symbol")), "element": None,
             "text": None, "background": None, "anchor_mm": None}
    entry.update(extra)
    return entry


def _qs_legend_texts(el, name):
    out = []
    bg = _qs_fill(((el.get("graphicFrame") or {}).get("backgroundSymbol") or {}).get("symbol"))
    if el.get("showTitle"):
        out.append(_qs_text(el.get("titleSymbol"), "legend %s title" % name, "legend", 1.0, background=bg))
    for item in el.get("items") or []:
        if not item.get("isVisible", True):
            continue
        label = "legend %s item %s" % (name, item.get("name"))
        for flag, key in (("showHeading", "headingSymbol"), ("showLabels", "labelSymbol"),
                          ("showLayerName", "layerNameSymbol")):
            if item.get(flag):
                out.append(_qs_text(item.get(key), label, "legend", 1.0, background=bg))
    return [t for t in out if t]


def _qs_grid_texts(el, name):
    out = []
    for grid in el.get("grids") or []:
        if not grid.get("isVisible", True):
            continue
        for d, _ in _qs_walk(grid):
            if d.get("type") == "CIMSimpleGridLabelTemplate":
                out.append(_qs_text(d.get("symbol"), "grid labels of %s" % name, "grid", 1.0))
    return [t for t in out if t]


def _qs_grid_kinds(el):
    return sorted({g.get("type") for g in el.get("grids") or [] if g.get("isVisible", True)})


def _qs_ring_bbox(frame, mm):
    pts = [p for ring in (frame or {}).get("rings") or [] for p in ring]
    if not pts:
        return None
    return [min(p[0] for p in pts) * mm, min(p[1] for p in pts) * mm,
            max(p[0] for p in pts) * mm, max(p[1] for p in pts) * mm]


def _qs_elements(elements, mm, out=None, parent_visible=True):
    """Flatten layout elements (group elements included) to dicts with name, type and bbox."""
    out = [] if out is None else out
    for el in elements or []:
        visible = parent_visible and el.get("visible", True)
        graphic = el.get("graphic") or {}
        kind = graphic.get("type") or el.get("type")
        out.append({"name": el.get("name"), "type": el.get("type"), "kind": kind, "visible": visible,
                    "bbox_mm": _qs_ring_bbox(el.get("frame"), mm), "cim": el})
        if el.get("elements"):
            _qs_elements(el["elements"], mm, out, visible)
    return out


def _qs_layout_texts(elements, positions):
    """Text sizes of the layout's own elements: text graphics, legends, scale bars, grids."""
    texts = []
    for e in elements:
        if not e["visible"]:
            continue
        el, name = e["cim"], e["name"]
        graphic = el.get("graphic") or {}
        if "Text" in (graphic.get("type") or ""):
            texts.append(_qs_text(graphic.get("symbol"), "text element %s" % name, "element", 1.0, element=name,
                                  text=graphic.get("text") or "", anchor_mm=positions.get(name)))
        elif el.get("type") == "CIMLegend":
            texts.extend(_qs_legend_texts(el, name))
        elif "ScaleBar" in (el.get("type") or "") or "ScaleLine" in (el.get("type") or ""):
            for key in ("labelSymbol", "unitLabelSymbol"):
                texts.append(_qs_text(el.get(key), "scale bar %s" % name, "scalebar", 1.0,
                                      anchor_mm=positions.get(name)))
        elif el.get("type") == "CIMMapFrame":
            texts.extend(_qs_grid_texts(el, name))
    return [t for t in texts if t]


def _qs_map_layers(map_def, layer_defs):
    """Layers of a map in drawing order with their effective visibility (a group hides its members)."""
    out = []

    def visit(uris, visible):
        for uri in uris or []:
            lyr = layer_defs.get(uri)
            if lyr is None:
                continue
            vis = visible and lyr.get("visibility", True)
            if lyr.get("type") == "CIMGroupLayer":
                visit(lyr.get("layers"), vis)
                continue
            ltype = lyr.get("layerType") or ""
            kind = ("basemap" if ltype.startswith("Basemap") else "feature" if lyr.get("type") == "CIMFeatureLayer"
                    else "raster" if "Raster" in lyr.get("type", "") or "Image" in lyr.get("type", "") else "other")
            out.append({"name": lyr.get("name"), "uri": uri, "kind": kind, "visible": vis, "cim": lyr})

    visit(map_def.get("layers"), True)
    return out


def _qs_layer_facts(layers, factor):
    """Label text, strokes and pattern fills of the visible layers of the main map."""
    texts, strokes, facts = [], [], []
    for lyr in layers:
        if not lyr["visible"]:
            continue
        cim = lyr["cim"]
        pattern = any(d.get("type") in QS_PATTERN_FILLS and d.get("enable", True)
                      for d, _ in _qs_walk(cim.get("renderer")))
        facts.append({"name": lyr["name"], "uri": lyr["uri"], "kind": lyr["kind"], "visible": True,
                      "pattern_fill": pattern})
        strokes.extend(_qs_strokes(cim.get("renderer"), "layer %s" % lyr["name"], factor))
        if cim.get("labelVisibility"):
            for lc in cim.get("labelClasses") or []:
                if lc.get("visibility", True):
                    texts.append(_qs_text(lc.get("textSymbol"), "labels of layer %s" % lyr["name"], "label",
                                          factor))
    return [t for t in texts if t], strokes, facts


def _qs_main_frame(frames):
    vis = [f for f in frames if f["visible"] and f["bbox_mm"]]
    if not vis:
        raise ValueError("The layout has no visible map frame.")
    return max(vis, key=lambda f: (f["bbox_mm"][2] - f["bbox_mm"][0]) * (f["bbox_mm"][3] - f["bbox_mm"][1]))


def _qs_polygons(arcpy, mf, layers, thresholds_mm2):
    """Per visible polygon layer of the main map: features and how many print smaller than each
    threshold (mm2) at the frame scale. Read through the data source, so a selection is ignored."""
    by_uri = {l.getDefinition("V3").uRI: l for l in mf.map.listLayers() if not l.isGroupLayer}
    sr = mf.map.spatialReference
    method = "PLANAR" if sr.type == "Projected" else "GEODESIC"
    scale = mf.camera.scale
    e = mf.camera.getExtent()
    view = arcpy.Polygon(arcpy.Array([arcpy.Point(e.XMin, e.YMin), arcpy.Point(e.XMin, e.YMax),
                                      arcpy.Point(e.XMax, e.YMax), arcpy.Point(e.XMax, e.YMin)]), sr)
    out = []
    for lyr in layers:
        obj = by_uri.get(lyr["uri"])
        if not lyr["visible"] or lyr["kind"] != "feature" or obj is None:
            continue
        if arcpy.Describe(obj).shapeType != "Polygon":
            continue
        entry = {"layer": lyr["name"], "features": 0, "below": [0] * len(thresholds_mm2), "min_mm2": None}
        try:
            cur = arcpy.da.SearchCursor(obj.dataSource, ["SHAPE@"], obj.definitionQuery or None, sr,
                                        spatial_filter=view)
        except (RuntimeError, OSError) as exc:
            entry["skipped"] = "cannot read %s: %s" % (obj.dataSource, exc)
            out.append(entry)
            continue
        with cur:
            for (shape,) in cur:
                if shape is None:
                    continue
                mm2 = shape.getArea(method, "SQUAREMETERS") / (scale * scale) * QS_MM2_PER_M2
                entry["features"] += 1
                entry["min_mm2"] = mm2 if entry["min_mm2"] is None else min(entry["min_mm2"], mm2)
                for i, t in enumerate(thresholds_mm2):
                    entry["below"][i] += mm2 < t
        out.append(entry)
    return out


def _qs_crs(sr):
    gcs = getattr(sr, "GCS", None)
    return {"name": sr.name, "type": sr.type, "wkid": sr.factoryCode,
            "linear_unit": getattr(sr, "linearUnitName", "") or "",
            "gcs": getattr(gcs, "name", "") or "", "datum": getattr(gcs, "datumName", "") or ""}


def _qs_pick_layout(aprx, name):
    layouts = aprx.listLayouts()
    names = [l.name for l in layouts]
    if name:
        hit = [l for l in layouts if l.name == name]
        if not hit:
            raise ValueError("No layout named '%s'. Layouts in the project: %s" % (name, ", ".join(names) or "none"))
        return hit[0]
    if len(layouts) != 1:
        raise ValueError("The project has %d layouts; name one with --layout: %s" % (len(layouts), ", ".join(names)))
    return layouts[0]


def _qs_facts(arcpy, payload, work):
    aprx = arcpy.mp.ArcGISProject(payload["project"])
    lyt = _qs_pick_layout(aprx, payload.get("layout"))
    mm = QS_MM_PER_UNIT.get(lyt.pageUnits)
    if mm is None:
        raise ValueError("Unsupported page units %s." % lyt.pageUnits)
    pagx = os.path.join(work, "layout.pagx")
    lyt.exportToPAGX(pagx)
    with open(pagx, encoding="utf-8-sig") as fh:
        doc = json.load(fh)
    ldef = doc["layoutDefinition"]
    elements = _qs_elements(ldef.get("elements"), mm)
    positions = {e.name: [e.elementPositionX * mm, e.elementPositionY * mm] for e in lyt.listElements()}
    layer_defs = {l.get("uRI"): l for l in doc.get("layerDefinitions") or []}
    maps = {m.get("name"): m for m in doc.get("mapDefinitions") or []}
    frames = []
    for e in elements:
        if e["type"] == "CIMMapFrame":
            cam = ((e["cim"].get("view") or {}).get("camera") or {})
            frames.append({"name": e["name"], "visible": e["visible"], "bbox_mm": e["bbox_mm"],
                           "scale": cam.get("scale"), "grids": _qs_grid_kinds(e["cim"])})
    main = _qs_main_frame(frames)
    mf = lyt.listElements("MAPFRAME_ELEMENT", main["name"])[0]
    map_def = maps.get(mf.map.name) or {}
    ref = float(map_def.get("referenceScale") or 0.0)
    factor = ref / mf.camera.scale if ref > 0 else 1.0
    layers = _qs_map_layers(map_def, layer_defs)
    l_texts, l_strokes, l_facts = _qs_layer_facts(layers, factor)
    strokes = list(l_strokes)
    for e in elements:
        if e["visible"] and e["type"] != "CIMMapFrame":
            strokes.extend(_qs_strokes(e["cim"], "element %s" % e["name"], 1.0))
        elif e["visible"]:
            strokes.extend(_qs_strokes({k: v for k, v in e["cim"].items() if k in ("graphicFrame", "grids")},
                                       "map frame %s" % e["name"], 1.0))
    legend_items = [{"legend": e["name"], "name": i.get("name"), "layer": i.get("layer"),
                     "visible": i.get("isVisible", True)}
                    for e in elements if e["type"] == "CIMLegend" and e["visible"] for i in e["cim"].get("items") or []]
    return {
        "layout": lyt.name, "page_mm": [lyt.pageWidth * mm, lyt.pageHeight * mm],
        "color_model": {"layout": ldef.get("colorModel"), "map": map_def.get("colorModel")},
        "colors": _qs_color_models(doc),
        "frames": frames, "main_frame": main["name"], "reference_scale": ref or None,
        "crs": _qs_crs(mf.map.spatialReference),
        "elements": [{k: v for k, v in e.items() if k != "cim"} for e in elements],
        "texts": _qs_layout_texts(elements, positions) + l_texts,
        "strokes": strokes, "legend_items": legend_items,
        "layers": l_facts + [{"name": l["name"], "uri": l["uri"], "kind": l["kind"], "visible": False,
                              "pattern_fill": False} for l in layers if not l["visible"]],
        "polygons": _qs_polygons(arcpy, mf, layers, payload["thresholds_mm2"]),
    }


def cmd_qa_standard(payload):
    """qa --profile on ArcGIS Pro: facts of one layout, read only (the project is never saved)."""
    import shutil
    import tempfile
    work = tempfile.mkdtemp(prefix="geokit_qa_")
    try:
        facts = _qs_facts(arcpy, payload, work)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    finally:
        shutil.rmtree(work, ignore_errors=True)  # only the scratch .pagx lives here
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(facts, fh)
    print("OK Read layout '%s' for qa --profile" % facts["layout"])
    return 0
