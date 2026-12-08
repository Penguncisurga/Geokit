# --- model validate --benchmark (N1): this runner only counts cells; the scores are Rust's ---

BM_TN, BM_FN, BM_FP, BM_TP, BM_MASKED = 0, 1, 2, 3, 4
BM_OUTSIDE = 255


def _bm_codes(np, pred, bench, pred_thr, bench_thr, pred_nodata, bench_nodata, inside):
    """Agreement code per cell from float arrays (NaN = NoData): 0 TN, 1 FN, 2 FP, 3 TP,
    4 masked (NoData with the rule "masked"), 255 outside --aoi."""
    pred_known = ~np.isnan(pred)
    bench_known = ~np.isnan(bench)
    pred_wet = pred_known & (np.nan_to_num(pred, nan=-np.inf) > pred_thr)
    bench_wet = bench_known & (np.nan_to_num(bench, nan=-np.inf) > bench_thr)
    masked = np.zeros(pred.shape, dtype=bool)
    if pred_nodata == "masked":
        masked |= ~pred_known
    if bench_nodata == "masked":
        masked |= ~bench_known
    codes = (pred_wet.astype(np.uint8) * 2) + bench_wet.astype(np.uint8)
    codes[masked] = BM_MASKED
    codes[~inside] = BM_OUTSIDE
    return codes


def _bm_counts(np, codes):
    n = np.bincount(codes.ravel(), minlength=256)
    return {"tn": int(n[BM_TN]), "fn": int(n[BM_FN]), "fp": int(n[BM_FP]), "tp": int(n[BM_TP]),
            "masked": int(n[BM_MASKED]), "outside_aoi": int(n[BM_OUTSIDE])}


def _bm_window(gp, gb):
    """Common window of two grids with the same cell size and aligned origins."""
    cw, ch = gp["cw"], gp["ch"]
    if abs(gb["cw"] - cw) > 1e-6 * cw or abs(gb["ch"] - ch) > 1e-6 * ch:
        raise ValueError(
            f"Cell sizes differ ({cw} x {ch} m vs {gb['cw']} x {gb['ch']} m). "
            "Put the benchmark on the prediction grid first, e.g. with `geokit raster align`.")
    for off in ((gb["xmin"] - gp["xmin"]) / cw, (gb["ymax"] - gp["ymax"]) / ch):
        if abs(off - round(off)) > 1e-3:
            raise ValueError(
                "The grids are not aligned (origins are not a whole number of cells apart). "
                "Put the benchmark on the prediction grid first, e.g. with `geokit raster align`.")
    xmin = max(gp["xmin"], gb["xmin"])
    ymax = min(gp["ymax"], gb["ymax"])
    xmax = min(gp["xmin"] + gp["ncols"] * cw, gb["xmin"] + gb["ncols"] * cw)
    ymin = max(gp["ymax"] - gp["nrows"] * ch, gb["ymax"] - gb["nrows"] * ch)
    ncols, nrows = int(round((xmax - xmin) / cw)), int(round((ymax - ymin) / ch))
    if ncols <= 0 or nrows <= 0:
        raise ValueError("The prediction and the benchmark do not overlap.")
    return {"xmin": xmin, "ymin": ymin, "xmax": xmin + ncols * cw, "ymax": ymax,
            "ncols": ncols, "nrows": nrows, "cw": cw, "ch": ch}


def _bm_read(np, path, w):
    from arcpy.sa import Float, Raster
    return arcpy.RasterToNumPyArray(Float(Raster(path)), arcpy.Point(w["xmin"], w["ymin"]),
                                    w["ncols"], w["nrows"], nodata_to_value=np.nan)


def _bm_inside(np, p, w, work):
    if not p.get("aoi"):
        return np.ones((w["nrows"], w["ncols"]), dtype=bool)
    tif = os.path.join(work, "bm_aoi.tif")
    oid = arcpy.Describe(p["aoi"]).OIDFieldName
    ext = arcpy.Extent(w["xmin"], w["ymin"], w["xmax"], w["ymax"])
    with arcpy.EnvManager(snapRaster=p["input"], extent=ext, cellSize=p["input"]):
        arcpy.conversion.PolygonToRaster(p["aoi"], oid, tif, "CELL_CENTER", "", w["cw"])
    arr = arcpy.RasterToNumPyArray(tif, arcpy.Point(w["xmin"], w["ymin"]), w["ncols"], w["nrows"],
                                   nodata_to_value=-1)
    return arr >= 0


def _bm_compute(p, work):
    import numpy as np
    checkout_spatial_analyst()
    sr = _mv_sr(p["input"], "The prediction")
    _mv_same_sr(p["benchmark"], sr, "--benchmark")
    if p.get("aoi"):
        _mv_same_sr(p["aoi"], sr, "--aoi")
    w = _bm_window(_mv_grid(p["input"]), _mv_grid(p["benchmark"]))
    codes = _bm_codes(np, _bm_read(np, p["input"], w), _bm_read(np, p["benchmark"], w),
                      float(p["pred_threshold"]), float(p["bench_threshold"]),
                      p["pred_nodata"], p["bench_nodata"], _bm_inside(np, p, w, work))
    if p.get("agreement_out"):
        ras = arcpy.NumPyArrayToRaster(codes, arcpy.Point(w["xmin"], w["ymin"]), w["cw"], w["ch"],
                                       BM_OUTSIDE)
        ras.save(p["agreement_out"])
        arcpy.management.DefineProjection(p["agreement_out"], sr)
    epsg = getattr(sr, "factoryCode", 0) or 0
    res = _bm_counts(np, codes)
    res.update({"crs_label": f"{sr.name} (EPSG:{epsg})" if epsg else sr.name,
                "cell_w": w["cw"], "cell_h": w["ch"]})
    return res


def cmd_model_validate_benchmark(payload):
    """model validate --benchmark on ArcGIS Pro: wet/dry agreement cell counts."""
    import shutil
    import tempfile
    work = tempfile.mkdtemp(prefix="geokit_bm_")
    try:
        result = _bm_compute(payload, work)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    finally:
        # Scratch AOI raster only; ArcGIS may still hold a lock on it, which must not fail the run.
        shutil.rmtree(work, ignore_errors=True)
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(result, fh)
    print(f"OK Counted {result['tp'] + result['fp'] + result['fn'] + result['tn']} cells for model validate --benchmark")
    return 0


