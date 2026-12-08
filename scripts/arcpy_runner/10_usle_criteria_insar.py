def _props_float(raster, prop):
    return float(str(arcpy.management.GetRasterProperties(raster, prop).getOutput(0)).replace(",", "."))


def _usle_factor(name, spec, work, cell_w):
    """One USLE factor on the grid (the caller sets snap, extent, cell size and CRS): a float
    constant, or a Raster saved in `work` (rasters by nearest-neighbour, polygons by cell centre)."""
    from arcpy.sa import Float, Raster

    if "value" in spec:
        return float(spec["value"])
    out = os.path.join(work, f"f_{name.lower()}.tif")
    if "raster" in spec:
        Float(Raster(spec["raster"])).save(out)
        return Raster(out)
    poly, field = spec["polygons"], spec["field"]
    fields = {f.name.lower(): f for f in arcpy.ListFields(poly)}
    f = fields.get(str(field).lower())
    if f is None:
        raise ValueError(f"Field '{field}' not found in {poly}.")
    if f.type not in ("Double", "Single", "Integer", "SmallInteger", "BigInteger"):
        raise ValueError(f"Field '{field}' of {poly} must be numeric for {name} (got {f.type}).")
    tmp = os.path.join(work, f"p_{name.lower()}.tif")
    arcpy.conversion.PolygonToRaster(poly, f.name, tmp, "CELL_CENTER", "", cell_w)
    Float(Raster(tmp)).save(out)
    return Raster(out)


def _usle_ls(grid, spec, work, cell_w):
    """LS of P.32/2009 p. 45-46 from the DEM slope (percent) and slope length L (m):
    s <= threshold: sqrt(L)(a + b s + c s^2); above it Gregory (constants from GeoKit)."""
    from arcpy.sa import ATan, Con, Cos, Sin, Slope, SquareRoot

    length = _usle_factor("L", spec["slope_length"], work, cell_w)
    s = Slope(grid, "PERCENT_RISE")
    a, b, c = (float(x) for x in spec["ws"])
    g = spec["gregory"]
    sd = ATan(s / 100.0)
    ws = SquareRoot(length) * (a + b * s + c * s * s)
    greg = ((length / float(g["l0"])) ** float(g["m"])) * float(g["c"]) * (Cos(sd) ** float(g["ec"])) * (
        float(g["h"]) * (Sin(sd) ** float(g["e1"])) + Sin(sd) ** float(g["e2"])
    )
    out = os.path.join(work, "ls.tif")
    Con(s <= float(spec["threshold_pct"]), ws, greg).save(out)
    return out, length


def _ls_flow_arrays(np, acc, slope_deg, aspect, d, spec):
    """LS from flow accumulation per cell (float64 arrays, NaN = NoData), GeoKit constants:
    Moore & Burch (1986) and Desmet & Govers (1996) with McCool S (1987) and m (1989).
    Returns (moore_burch, desmet_govers, flat) where flat marks cells without aspect (x = 1)."""
    u, us = float(spec["unit_length_m"]), float(spec["unit_sin"])
    lmax = spec.get("max_length_m")
    rad = np.radians(slope_deg)
    sin_b = np.sin(rad)
    a_s = acc * d
    a_in = acc * d * d
    if lmax is not None:
        a_s = np.minimum(a_s, float(lmax))
        a_in = np.minimum(a_in, float(lmax) * d)
    mb = (a_s / u) ** float(spec["mb_m"]) * (sin_b / us) ** float(spec["mb_n"])
    ba, bb, bc = (float(x) for x in spec["beta"])
    beta = float(spec["rill_factor"]) * (sin_b / us) / (ba * sin_b ** bb + bc)
    m = beta / (1.0 + beta)
    flat = aspect < 0
    arad = np.radians(np.where(flat, 0.0, aspect))
    x = np.where(flat, 1.0, np.abs(np.sin(arad)) + np.abs(np.cos(arad)))
    length = ((a_in + d * d) ** (m + 1.0) - a_in ** (m + 1.0)) / (x ** m * d ** (m + 2.0) * u ** m)
    lo, hi = spec["s_low"], spec["s_high"]
    s = np.where(np.tan(rad) * 100.0 < float(spec["s_break_pct"]),
                 float(lo[0]) * sin_b + float(lo[1]), float(hi[0]) * sin_b + float(hi[1]))
    return mb, length * s, flat & ~np.isnan(slope_deg)


def _usle_ls_flow(grid, spec, work, cell_w, cell_h):
    """LS of both flow methods from the DEM (Fill unless spec["fill"] is false, D8 Flow Direction,
    Flow Accumulation, Slope and Aspect of that surface). Returns (LS of the primary method,
    {method: path}, flat path, path of the rise by Fill or None)."""
    import numpy as np
    from arcpy.sa import Aspect, Fill, Float, FlowAccumulation, FlowDirection, Raster, Slope

    if abs(cell_w - cell_h) > 1e-6 * cell_w:
        raise ValueError(f"LS from flow accumulation needs square cells (got {cell_w} x {cell_h}).")
    filled = Fill(Float(grid)) if spec.get("fill", True) else Float(grid)
    filled.save(os.path.join(work, "dem_fill.tif"))
    rise_path = None
    if spec.get("fill", True):
        rise_path = os.path.join(work, "fill_rise.tif")
        (filled - Float(grid)).save(rise_path)
    acc_path = os.path.join(work, "flow_acc.tif")
    FlowAccumulation(FlowDirection(filled, "NORMAL", None, "D8"), None, "FLOAT", "D8").save(acc_path)
    slope_path, aspect_path = os.path.join(work, "slope_deg.tif"), os.path.join(work, "aspect.tif")
    Slope(filled, "DEGREE").save(slope_path)
    Aspect(filled).save(aspect_path)
    ref = Raster(acc_path)
    arrays = [arcpy.RasterToNumPyArray(p, nodata_to_value=np.nan).astype(np.float64)
              for p in (acc_path, slope_path, aspect_path)]
    if len({a.shape for a in arrays}) != 1:
        raise ValueError("Flow accumulation, slope and aspect grids differ in size.")
    acc, slope, aspect = arrays
    with np.errstate(invalid="ignore", divide="ignore"):
        mb, dg, flat = _ls_flow_arrays(np, acc, slope, aspect, cell_w, spec)
    corner = arcpy.Point(ref.extent.XMin, ref.extent.YMin)
    nodata = -9999.0
    paths = {}
    invalid = np.isnan(acc) | np.isnan(slope)
    for name, arr in (("moore_burch", mb), ("desmet_govers", dg)):
        out = os.path.join(work, f"ls_{name}.tif")
        arcpy.NumPyArrayToRaster(np.where(invalid | np.isnan(arr), nodata, arr), corner, cell_w, cell_h, nodata).save(out)
        arcpy.management.DefineProjection(out, ref.spatialReference)
        paths[name] = out
    flat_path = os.path.join(work, "ls_flat.tif")
    flat_int = np.where(invalid, -1, flat.astype(np.int32)).astype(np.int32)
    arcpy.NumPyArrayToRaster(flat_int, corner, cell_w, cell_h, -1).save(flat_path)
    arcpy.management.DefineProjection(flat_path, ref.spatialReference)
    return paths[spec["primary"]], paths, flat_path, rise_path


def _usle_class(a, breaks):
    """Erosion class 1 + (number of lower bounds that A reaches); NoData where A is NoData."""
    from arcpy.sa import Con, Int

    cls = Con(a >= float(breaks[0]), 2, 1)
    for b in breaks[1:]:
        cls = cls + Con(a >= float(b), 1, 0)
    return Int(cls)


def _solum_row_const(v, payload):
    for op, bound, r in payload["solum_rules"]:
        if (v > float(bound)) if op == ">" else (v >= float(bound)):
            return int(r)
    return int(payload["solum_default_row"])


def _usle_tbe(cls, solum, payload, out):
    """TBE code index 1..5 per cell from the solum row (GeoKit rules) and the erosion class."""
    from arcpy.sa import Con, Int, Reclassify, RemapValue

    if isinstance(solum, float):
        row = _solum_row_const(solum, payload)
    else:
        # First matching rule wins: nest from the last rule outwards.
        row = int(payload["solum_default_row"])
        for op, bound, r in reversed(payload["solum_rules"]):
            hit = solum > float(bound) if op == ">" else solum >= float(bound)
            row = Con(hit, int(r), row)
    key = Int(row * 5 + cls - 1)
    remap = [[ri * 5 + ci, int(code)] for ri, codes in enumerate(payload["tbe_matrix"]) for ci, code in enumerate(codes)]
    Reclassify(key, "Value", RemapValue(remap), "NODATA").save(out)


def _value_counts(raster):
    arcpy.management.BuildRasterAttributeTable(raster, "Overwrite")
    with arcpy.da.SearchCursor(raster, ["Value", "Count"]) as cur:
        return {str(int(v)): int(c) for v, c in cur}


def _zonal_rows(zones, a_path, table):
    from arcpy.sa import ZonalStatisticsAsTable

    ZonalStatisticsAsTable(zones, "Value", a_path, table, "DATA", "ALL")
    with arcpy.da.SearchCursor(table, ["Value", "COUNT", "SUM", "MAX"]) as cur:
        return [(int(v), int(n), float(s), float(m)) for v, n, s, m in cur]


def _t_mismatch(table, t, depth, work):
    """Cells whose T lies outside the P.61/2014 Tabel 4 range for their soil thickness."""
    from arcpy.sa import Con

    bad = Con(t >= 0, 0, 0)
    for row in table:
        in_bin = None
        if row["depth_lo"] is not None:
            lo = float(row["depth_lo"])
            in_bin = depth >= lo if row["depth_lo_incl"] else depth > lo
        if row["depth_hi"] is not None:
            hi_v = float(row["depth_hi"])
            hi = depth <= hi_v if row["depth_hi_incl"] else depth < hi_v
            in_bin = hi if in_bin is None else in_bin & hi
        outside = t <= float(row["t_lo"])
        if row["t_hi"] is not None:
            outside = outside | (t > float(row["t_hi"]))
        bad = bad + Con(in_bin & outside, 1, 0)
    path = os.path.join(work, "t_mismatch.tif")
    bad.save(path)
    return _value_counts(path).get("1", 0)


def _usle_ie(spec, t, depth, work, work_out):
    """Erosion index IE = A / T per cell and its class (P.61/2014 Tabel 5, upper bounds
    inclusive), the sum of T over the cells with A, and the Tabel 4 check with soil depth."""
    from arcpy.sa import Con, Int, IsNull, Raster

    has_a = IsNull(Raster(work_out["a"])) == 0
    t_path = os.path.join(work, "t_on_a.tif")
    Con(has_a, t).save(t_path)
    t_r = Raster(t_path)
    (Raster(work_out["a"]) / t_r).save(work_out["ie"])
    ie = Raster(work_out["ie"])
    cls = Con(ie > float(spec["breaks"][0]), 2, 1)
    for b in spec["breaks"][1:]:
        cls = cls + Con(ie > float(b), 1, 0)
    Int(cls).save(work_out["ie_class"])
    rows = _zonal_rows(work_out["class"], t_path, os.path.join(work, "t_stats.dbf"))
    out = {
        "ie_class_cells": _value_counts(work_out["ie_class"]),
        "t_sum": sum(s for _, _, s, _ in rows),
        "t_path": t_path,
        "t_mismatch_cells": None,
    }
    if depth is not None:
        out["t_mismatch_cells"] = _t_mismatch(spec["t_table"], t_r, Con(has_a, depth), work)
    return out


def _usle_subbasins(spec, a_path, work, cell_w, t_path=None):
    poly, field = spec["polygons"], spec["field"]
    if str(field).lower() not in {f.name.lower() for f in arcpy.ListFields(poly)}:
        raise ValueError(f"Field '{field}' not found in {poly}.")
    zones = os.path.join(work, "subbasins.tif")
    arcpy.conversion.PolygonToRaster(poly, field, zones, "CELL_CENTER", "", cell_w)
    names = _raster_text_map(zones, field)
    rows = _zonal_rows(zones, a_path, os.path.join(work, "sub_stats.dbf"))
    t_by = {}
    if t_path:
        t_by = {v: s for v, _, s, _ in _zonal_rows(zones, t_path, os.path.join(work, "sub_t.dbf"))}
    return [
        {"name": (names or {}).get(v) or str(v), "cells": n, "a_sum": s, "t_sum": t_by.get(v)}
        for v, n, s, _ in rows
    ]


def _usle_aoi(aoi, work, cell_w):
    """AOI polygons on the grid (the caller sets the environment): raster with data inside."""
    if not aoi:
        return None
    d = arcpy.Describe(aoi)
    if getattr(d, "shapeType", "") != "Polygon":
        raise ValueError(f"--aoi {aoi} must be a polygon layer.")
    out = os.path.join(work, "aoi.tif")
    arcpy.conversion.PolygonToRaster(aoi, d.OIDFieldName, out, "CELL_CENTER", "", cell_w)
    return out


def _inside(mask, r):
    """`r` inside the AOI (NoData outside), or `r` itself without an AOI."""
    from arcpy.sa import Con, IsNull, Raster

    return r if mask is None else Con(IsNull(Raster(mask)) == 0, r)


def cmd_hydro_usle_compute(payload):
    """hydro usle raster mode, step 1: A = R x K x LS x C x P per cell on the DEM/LS grid, erosion
    class and TBE in the work folder, and the counts and sums GeoKit needs for the report."""
    grid_spec = payload["grid"]
    grid = grid_spec.get("dem") or grid_spec.get("ls")
    work = payload["work_dir"]
    checkout_spatial_analyst()
    from arcpy.sa import Float, IsNull, Raster

    desc = arcpy.Describe(grid)
    sr = desc.spatialReference
    if sr is None or sr.type != "Projected" or abs(float(sr.metersPerUnit) - 1.0) > 1e-6:
        print(
            f"Grid raster {grid} must be in a projected CRS in metres "
            f"(got {getattr(sr, 'name', 'unknown')}). Reproject it first.",
            file=sys.stderr,
        )
        return 1
    cell_w, cell_h = float(desc.meanCellWidth), float(desc.meanCellHeight)
    work_out = {k: os.path.join(work, f"{k}.tif") for k in ("a", "class", "tbe", "ie", "ie_class")}
    ranges = {}
    try:
        with arcpy.EnvManager(snapRaster=grid, extent=grid, cellSize=grid, outputCoordinateSystem=sr):
            mask = _usle_aoi(payload.get("aoi"), work, cell_w)
            facs = {}
            for name in ("R", "K", "C", "P", "SOLUM", "T", "SOIL_DEPTH"):
                spec = payload["factors"].get(name)
                if spec is not None:
                    facs[name] = _usle_factor(name, spec, work, cell_w)
            ls_compare, flat_cells, fill_raised, fill_max = None, None, None, None
            if payload.get("ls_flow"):
                ls_path, ls_paths, flat_path, rise_path = _usle_ls_flow(
                    grid, payload["ls_flow"], work, cell_w, cell_h
                )
                if rise_path is not None:
                    from arcpy.sa import Con

                    raised = os.path.join(work, "fill_raised.tif")
                    _inside(mask, Con(Raster(rise_path) > 0, 1, 0)).save(raised)
                    fill_raised = _value_counts(raised).get("1", 0)
                    rise_aoi = _inside(mask, Raster(rise_path))
                    rise_aoi.save(os.path.join(work, "fill_rise_aoi.tif"))
                    arcpy.management.CalculateStatistics(rise_aoi)
                    fill_max = _props_float(rise_aoi, "MAXIMUM")
                ls_compare = {}
                for name, path in ls_paths.items():
                    r = _inside(mask, Raster(path))
                    r.save(os.path.join(work, f"cmp_{name}.tif"))
                    arcpy.management.CalculateStatistics(r)
                    ls_compare[name] = [_props_float(r, k) for k in ("MINIMUM", "MEAN", "MAXIMUM")]
                flat_aoi = os.path.join(work, "flat_aoi.tif")
                _inside(mask, Raster(flat_path)).save(flat_aoi)
                flat_cells = _value_counts(flat_aoi).get("1", 0)
                if mask is not None:
                    _inside(mask, Raster(ls_path)).save(os.path.join(work, "ls_aoi.tif"))
                    ls_path = os.path.join(work, "ls_aoi.tif")
                work_out["ls"] = ls_path
                ls = Raster(ls_path)
            elif "dem" in grid_spec:
                ls_path, length = _usle_ls(grid, payload["ls_p32"], work, cell_w)
                if mask is not None:
                    _inside(mask, Raster(ls_path)).save(os.path.join(work, "ls_aoi.tif"))
                    ls_path = os.path.join(work, "ls_aoi.tif")
                work_out["ls"] = ls_path
                if not isinstance(length, float):
                    facs["L"] = length
                ls = Raster(ls_path)
            else:
                # A copy, so statistics are never written next to the user's raster.
                ls_copy = os.path.join(work, "ls_in.tif")
                Float(Raster(grid)).save(ls_copy)
                ls = Raster(ls_copy)
                facs["LS"] = ls
            for name, f in facs.items():
                if not isinstance(f, float):
                    # Ranges inside the AOI only: values outside it are never used.
                    if mask is not None:
                        f = _inside(mask, f)
                        f.save(os.path.join(work, f"range_{name.lower()}.tif"))
                    arcpy.management.CalculateStatistics(f)
                    ranges[name] = [_props_float(f, "MINIMUM"), _props_float(f, "MAXIMUM")]
            a = _inside(mask, facs["R"] * facs["K"] * ls * facs["C"] * facs["P"])
            a.save(work_out["a"])
            cls = _usle_class(Raster(work_out["a"]), payload["class_breaks"])
            cls.save(work_out["class"])
            if "SOLUM" in facs:
                _usle_tbe(Raster(work_out["class"]), facs["SOLUM"], payload, work_out["tbe"])
            else:
                del work_out["tbe"]
            ie_stats = {}
            if payload.get("ie"):
                ie_stats = _usle_ie(payload["ie"], facs["T"], facs.get("SOIL_DEPTH"), work, work_out)
            else:
                del work_out["ie"], work_out["ie_class"]
            null_path = os.path.join(work, "grid_null.tif")
            _inside(mask, IsNull(grid)).save(null_path)
            grid_cells = _value_counts(null_path).get("0", 0)
            rows = _zonal_rows(work_out["class"], work_out["a"], os.path.join(work, "class_stats.dbf"))
            subs = None
            if payload.get("subbasins"):
                subs = _usle_subbasins(
                    payload["subbasins"], work_out["a"], work, cell_w, ie_stats.get("t_path")
                )
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    epsg = getattr(sr, "factoryCode", 0) or 0
    result = {
        "crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
        "cell_w": cell_w,
        "cell_h": cell_h,
        "grid_cells": grid_cells,
        "a_cells": sum(n for _, n, _, _ in rows),
        "a_sum": sum(s for _, _, s, _ in rows),
        "a_max": max((m for _, _, _, m in rows), default=0.0),
        "class_cells": {str(v): n for v, n, _, _ in rows},
        "tbe_cells": _value_counts(work_out["tbe"]) if "tbe" in work_out else None,
        "factor_range": ranges,
        "subbasins": subs,
        "ie_class_cells": ie_stats.get("ie_class_cells"),
        "t_sum": ie_stats.get("t_sum"),
        "t_mismatch_cells": ie_stats.get("t_mismatch_cells"),
        "ls_compare": ls_compare,
        "flat_cells": flat_cells,
        "fill_raised_cells": fill_raised,
        "fill_max_rise_m": fill_max,
        "dem_integer": bool(getattr(desc, "isInteger", False)) if payload.get("ls_flow") else None,
        "work": work_out,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK USLE on {result['a_cells']} cells")
    return 0


def _criteria_grid(ref):
    """Spatial reference and cell size of a criterion's reference raster (projected, metres)."""
    desc = arcpy.Describe(ref)
    sr = desc.spatialReference
    if sr is None or sr.type != "Projected" or abs(float(sr.metersPerUnit) - 1.0) > 1e-6:
        raise ValueError(
            f"Reference raster {ref} must be in a projected CRS in metres "
            f"(got {getattr(sr, 'name', 'unknown')}). Reproject it first."
        )
    return sr, float(desc.meanCellWidth), float(desc.meanCellHeight)


def _numeric_field(layer, field, what):
    fields = {f.name.lower(): f for f in arcpy.ListFields(layer)}
    f = fields.get(str(field).lower())
    if f is None:
        raise ValueError(f"Field '{field}' not found in {layer}.")
    if f.type not in ("Double", "Single", "Integer", "SmallInteger", "BigInteger"):
        raise ValueError(f"Field '{field}' of {layer} must be numeric for {what} (got {f.type}).")
    return f.name


def _criteria_raster(tool, src, spec, work, cell_w):
    """The criterion raster of `tool` on the current environment grid."""
    from arcpy.sa import EucDistance, KernelDensity, Raster

    shape = getattr(arcpy.Describe(src), "shapeType", "")
    if tool == "distance":
        if shape not in ("Point", "Multipoint", "Polyline", "Polygon"):
            raise ValueError(f"{src} must be a point, line or polygon layer (got {shape or 'no geometry'}).")
        dist = spec.get("max_distance")
        return EucDistance(src, float(dist) if dist is not None else "#", cell_w, "#", "PLANAR")
    if tool == "density":
        if shape not in ("Point", "Multipoint", "Polyline"):
            raise ValueError(f"{src} must be a point or line layer for kernel density (got {shape or 'no geometry'}).")
        pop = spec.get("population_field")
        pop = _numeric_field(src, pop, "the population field") if pop else "NONE"
        return KernelDensity(src, pop, cell_w, float(spec["radius"]), spec["area_unit"], "DENSITIES", "PLANAR")
    if shape != "Polygon":
        raise ValueError(f"{src} must be a polygon layer to rasterize (got {shape or 'no geometry'}).")
    field = _numeric_field(src, spec["field"], "rasterize")
    tmp = os.path.join(work, "rasterized.tif")
    arcpy.conversion.PolygonToRaster(src, field, tmp, "CELL_CENTER", "", cell_w)
    return Raster(tmp)


def _criteria_cmd(tool, payload):
    """raster distance | density | rasterize on the grid of the reference raster, AOI-masked,
    written as an LZW GeoTIFF; statistics go to result_json."""
    checkout_spatial_analyst()
    from arcpy.sa import IsNull, Raster

    ref, out, work = payload["reference"], payload["out"], payload["work_dir"]
    try:
        sr, cell_w, cell_h = _criteria_grid(ref)
        with arcpy.EnvManager(snapRaster=ref, extent=ref, cellSize=ref, outputCoordinateSystem=sr):
            mask = _usle_aoi(payload.get("aoi"), work, cell_w)
            r = _inside(mask, _criteria_raster(tool, payload["input"], payload["spec"], work, cell_w))
            tmp = os.path.join(work, "criterion.tif")
            r.save(tmp)
            null_path = os.path.join(work, "null.tif")
            IsNull(Raster(tmp)).save(null_path)
            cells = _value_counts(null_path).get("0", 0)
            if cells == 0:
                raise ValueError(f"No cell of {ref} got a value: check that the layers overlap it.")
            arcpy.management.CalculateStatistics(tmp)
            stats = {k: _props_float(tmp, prop) for k, prop in (("min", "MINIMUM"), ("mean", "MEAN"), ("max", "MAXIMUM"))}
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    parent = os.path.dirname(out)
    if parent:
        os.makedirs(parent, exist_ok=True)
    if _is_overwrite(payload) and arcpy.Exists(out):
        arcpy.management.Delete(out)
    with arcpy.EnvManager(compression="LZW"):
        arcpy.management.CopyRaster(tmp, out)
    epsg = getattr(sr, "factoryCode", 0) or 0
    result = {
        "crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
        "cell_w": cell_w,
        "cell_h": cell_h,
        "cells": cells,
        **stats,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Raster -> {out}")
    return 0


def cmd_raster_distance(payload):
    return _criteria_cmd("distance", payload)


def cmd_raster_density(payload):
    return _criteria_cmd("density", payload)


def cmd_raster_rasterize(payload):
    return _criteria_cmd("rasterize", payload)


def _same_crs(a, b):
    sa_, sb = arcpy.Describe(a).spatialReference, arcpy.Describe(b).spatialReference
    if sa_.factoryCode and sb.factoryCode:
        return sa_.factoryCode == sb.factoryCode
    return sa_.name == sb.name


def _incidence_cos(spec, los):
    """cos(incidence) as a Raster or a float, and the incidence range in degrees.
    spec: {"deg": f} | {"raster": path} (degrees) | {"lv_theta": path} (HyP3, radians from horizontal)."""
    from arcpy.sa import Cos, Raster, Sin

    if "deg" in spec:
        deg = float(spec["deg"])
        return math.cos(math.radians(deg)), deg, deg
    path = spec.get("raster") or spec.get("lv_theta")
    if not _same_crs(path, los):
        raise ValueError(f"{path} must be in the same CRS as {los}.")
    arcpy.management.CalculateStatistics(path)
    lo, hi = _props_float(path, "MINIMUM"), _props_float(path, "MAXIMUM")
    if "raster" in spec:
        if not (0.0 < lo and hi < 90.0):
            raise ValueError(f"Incidence raster {path} must hold degrees between 0 and 90 (got {lo} to {hi}).")
        return Cos(Raster(path) * (math.pi / 180.0)), lo, hi
    if not (0.0 < lo and hi < math.pi / 2):
        raise ValueError(
            f"lv_theta raster {path} must hold radians between 0 and pi/2 (got {lo} to {hi}); "
            "is it in degrees?"
        )
    # HyP3 lv_theta is the look-vector elevation from the horizontal: incidence = 90 deg - lv_theta.
    return Sin(Raster(path)), 90.0 - math.degrees(hi), 90.0 - math.degrees(lo)


def cmd_insar_los_to_vertical(payload):
    """Vertical displacement or velocity = sign x scale x LOS / cos(incidence), on the LOS grid,
    positive up. Assumes the motion is vertical only."""
    checkout_spatial_analyst()
    from arcpy.sa import Float, IsNull, Raster

    los, out, work = payload["input"], payload["out"], payload["work_dir"]
    factor = float(payload["sign"]) * float(payload["scale"])
    try:
        with arcpy.EnvManager(snapRaster=los, extent=los, cellSize=los,
                              outputCoordinateSystem=arcpy.Describe(los).spatialReference):
            cos_inc, inc_lo, inc_hi = _incidence_cos(payload["incidence"], los)
            vert = Float(Raster(los)) * factor / cos_inc
            tmp = os.path.join(work, "vertical.tif")
            vert.save(tmp)
            null_path = os.path.join(work, "null.tif")
            IsNull(Raster(tmp)).save(null_path)
            cells = _value_counts(null_path).get("0", 0)
            if cells == 0:
                raise ValueError(f"No cell of {los} got a value: check that the incidence covers it.")
            arcpy.management.CalculateStatistics(tmp)
            stats = {k: _props_float(tmp, p) for k, p in (("min", "MINIMUM"), ("mean", "MEAN"), ("max", "MAXIMUM"))}
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    parent = os.path.dirname(out)
    if parent:
        os.makedirs(parent, exist_ok=True)
    if _is_overwrite(payload) and arcpy.Exists(out):
        arcpy.management.Delete(out)
    with arcpy.EnvManager(compression="LZW"):
        arcpy.management.CopyRaster(tmp, out)
    desc = arcpy.Describe(los)
    result = {"cells": cells, "cell_w": float(desc.meanCellWidth), "cell_h": float(desc.meanCellHeight),
              "incidence_min_deg": inc_lo, "incidence_max_deg": inc_hi, **stats}
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Vertical -> {out}")
    return 0


def _window_stats(values, nodata):
    """Median and count of the valid cells of a window (plain lists: NaN and nodata are invalid)."""
    valid = [float(v) for v in values if v == v and (nodata is None or v != nodata)]
    if not valid:
        return None, 0
    return statistics.median(valid), len(valid)


def _window_bounds(row, col, half, rows, cols):
    """Clipped [r0, r1) x [c0, c1) window around (row, col); None when the centre is off the raster."""
    if not (0 <= row < rows and 0 <= col < cols):
        return None
    return max(row - half, 0), min(row + half + 1, rows), max(col - half, 0), min(col + half + 1, cols)


def cmd_insar_validate_points(payload):
    """Median of a window x window block of the raster around each point, beside the point's
    reference value; result_json gets one row per point (metrics are computed by GeoKit)."""
    raster, points = payload["input"], payload["points"]
    ref_field, id_field, window = payload["ref_field"], payload.get("id_field"), int(payload["window"])
    desc = arcpy.Describe(raster)
    sr = desc.spatialReference
    ext, cw, ch = desc.extent, float(desc.meanCellWidth), float(desc.meanCellHeight)
    rows, cols = int(desc.height), int(desc.width)
    is_float = str(arcpy.Raster(raster).pixelType).startswith("F")
    nodata = None if is_float else getattr(arcpy.Raster(raster), "noDataValue", None)
    try:
        fields = ["SHAPE@", _numeric_field(points, ref_field, "the reference value")]
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    if id_field:
        fields.append(id_field)
    half, out_rows = window // 2, []
    with arcpy.da.SearchCursor(points, fields) as cur:
        for i, rec in enumerate(cur, start=1):
            shape, ref = rec[0], rec[1]
            if shape is None:
                continue
            pt = shape.projectAs(sr).firstPoint
            row, col = int((ext.YMax - pt.Y) // ch), int((pt.X - ext.XMin) // cw)
            bounds = _window_bounds(row, col, half, rows, cols)
            value, n = None, 0
            if bounds:
                r0, r1, c0, c1 = bounds
                corner = arcpy.Point(ext.XMin + c0 * cw, ext.YMax - r1 * ch)
                kw = {"nodata_to_value": float("nan")} if is_float else {}
                block = arcpy.RasterToNumPyArray(raster, corner, c1 - c0, r1 - r0, **kw).tolist()
                value, n = _window_stats([v for line in block for v in line], nodata)
            out_rows.append({"id": str(rec[2]) if id_field else str(i), "x": pt.X, "y": pt.Y,
                             "reference": None if ref is None else float(ref), "raster": value,
                             "valid_cells": n})
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump({"crs_label": sr.name, "window_cells": window * window, "rows": out_rows}, fh)
    print(f"OK {len(out_rows)} points sampled")
    return 0


def cmd_hydro_usle_write(payload):
    """hydro usle raster mode, step 2: copy the checked work rasters to their targets (LZW)."""
    pairs = payload["rasters"]
    inputs = payload.get("inputs") or []
    overwrite = _is_overwrite(payload)
    for _, out, *_ in pairs:
        err = _check_safe_output(out, inputs, overwrite)
        if err:
            print(err, file=sys.stderr)
            return 1
    with arcpy.EnvManager(compression="LZW"):
        for src, out, *rest in pairs:
            parent = os.path.dirname(out)
            if parent:
                os.makedirs(parent, exist_ok=True)
            if overwrite and arcpy.Exists(out):
                arcpy.management.Delete(out)
            arcpy.management.CopyRaster(src, out)
            labels = rest[0] if rest else None
            if labels:
                _write_class_labels(out, labels)
            print(f"OK Raster -> {out}")
    return 0


def _write_class_labels(raster, labels):
    """Legend text per pixel value in the attribute table (KELAS), so a unique-value legend
    shows the class names instead of 1..5."""
    # CopyRaster carries the work raster's table; rebuilding it on the copy fails (ERROR 000049).
    if "value" not in {f.name.lower() for f in arcpy.ListFields(raster)}:
        arcpy.management.BuildRasterAttributeTable(raster)
    arcpy.management.AddField(raster, "KELAS", "TEXT", field_length=40)
    names = {int(v): str(t) for v, t in labels}
    with arcpy.da.UpdateCursor(raster, ["Value", "KELAS"]) as cur:
        for row in cur:
            row[1] = names.get(int(row[0]), str(row[0]))
            cur.updateRow(row)


