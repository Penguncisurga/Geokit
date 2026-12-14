

def _stats_preflight(in_fc, field, requires_projected):
    desc = arcpy.Describe(in_fc)
    sr = getattr(desc, "spatialReference", None)
    if requires_projected:
        if sr is None or getattr(sr, "type", "") != "Projected":
            raise RuntimeError(
                "Distance/IDW weights require a projected CRS (meters), got: {}".format(
                    getattr(sr, "name", "Unknown")
                )
            )
    fields = {f.name: f for f in arcpy.ListFields(in_fc)}
    if field not in fields:
        raise RuntimeError("Field '{}' not found in {}".format(field, in_fc))
    if fields[field].type not in ("SmallInteger", "Integer", "Single", "Double"):
        raise RuntimeError(
            "Field '{}' must be numeric, got {}".format(field, fields[field].type)
        )

    oid_field = desc.OIDFieldName
    null_oids = []
    vals = []
    with arcpy.da.SearchCursor(in_fc, [oid_field, field]) as cur:
        for oid, val in cur:
            if val is None or (isinstance(val, float) and math.isnan(val)):
                null_oids.append(str(oid))
            else:
                vals.append(float(val))
    if null_oids:
        raise RuntimeError(
            "Field '{}' contains null/NaN values at OIDs: {}".format(
                field, ", ".join(null_oids[:20])
            )
        )
    if len(vals) < 4:
        raise RuntimeError(
            "Need at least 4 features for spatial autocorrelation, got {}".format(len(vals))
        )
    mean_v = sum(vals) / float(len(vals))
    if sum((v - mean_v) ** 2 for v in vals) <= 0.0:
        raise RuntimeError(
            "All values in field '{}' are identical (zero variance).".format(field)
        )
    warnings = []
    if len(vals) < 30:
        warnings.append(
            "Feature count n={} is below Esri's recommended minimum of 30.".format(len(vals))
        )
    return oid_field, len(vals), warnings


def _stats_hotspot_kelas(gi_bin):
    return {
        3: "Hot spot 99%",
        2: "Hot spot 95%",
        1: "Hot spot 90%",
        -1: "Cold spot 90%",
        -2: "Cold spot 95%",
        -3: "Cold spot 99%",
    }.get(int(gi_bin or 0), "Tidak signifikan")


def _stats_cluster_kelas(co_type):
    return {
        "HH": "Klaster Tinggi-Tinggi",
        "LL": "Klaster Rendah-Rendah",
        "HL": "Pencilan Tinggi-Rendah",
        "LH": "Pencilan Rendah-Tinggi",
    }.get((co_type or "").strip().upper(), "Tidak signifikan")


def _stats_check_zero_neighbors(in_fc, oid_field, payload):
    concept = payload["conceptualization"]
    if concept == "K_NEAREST_NEIGHBORS":
        return
    swm_path = os.path.join(tempfile.gettempdir(), "geokit_swm_{}.swm".format(os.getpid()))
    if os.path.exists(swm_path):
        os.remove(swm_path)
    dist = payload.get("distance_band") or "#"
    arcpy.stats.GenerateSpatialWeightsMatrix(
        Input_Feature_Class=in_fc,
        Unique_ID_Field=oid_field,
        Output_Spatial_Weights_Matrix_File=swm_path,
        Conceptualization_of_Spatial_Relationships=concept,
        Distance_Method="EUCLIDEAN",
        Distance_Band_or_Threshold_Distance=dist,
        Row_Standardization=payload.get("standardize", "ROW"),
    )
    # Read SWM neighbor counts via arcpy.da or binary header fallback
    import struct
    zero_oids = []
    if os.path.exists(swm_path):
        with open(swm_path, "rb") as fh:
            header = fh.readline().decode("utf-8", errors="ignore").strip()
            # SWM v2 binary: <oid_field>;<crs>;... followed by num_features (int32)
            _ = header
            raw_n = fh.read(4)
            if len(raw_n) == 4:
                n_feat = struct.unpack("<i", raw_n)[0]
                for _ in range(n_feat):
                    rec = fh.read(8)
                    if len(rec) < 8:
                        break
                    oid, n_nbrs = struct.unpack("<ii", rec)
                    if n_nbrs == 0:
                        zero_oids.append(str(oid))
                    fh.read(n_nbrs * 4 + n_nbrs * 8 + 8)
        os.remove(swm_path)
    if zero_oids:
        raise RuntimeError(
            "Features with 0 neighbors found at OIDs: {}. Try knn:<k> or a larger distance band.".format(
                ", ".join(zero_oids[:20])
            )
        )


def cmd_stats_moran(payload):
    in_fc = payload["input"]
    field = payload["field"]
    oid_field, n_feat, warnings = _stats_preflight(
        in_fc, field, payload.get("requires_projected", False)
    )
    _stats_check_zero_neighbors(in_fc, oid_field, payload)
    res = arcpy.stats.SpatialAutocorrelation(
        Input_Feature_Class=in_fc,
        Input_Field=field,
        Generate_Report="NO_REPORT",
        Conceptualization_of_Spatial_Relationships=payload["conceptualization"],
        Distance_Method="EUCLIDEAN_DISTANCE",
        Standardization=payload.get("standardize", "ROW"),
        Distance_Band_or_Threshold_Distance=payload.get("distance_band") or "#",
        Number_of_Neighbors=payload.get("knn") or "#",
    )
    moran_i = float(res.getOutput(0))
    z_score = float(res.getOutput(1))
    p_value = float(res.getOutput(2))
    expected_i = -1.0 / float(n_feat - 1)
    variance = ((moran_i - expected_i) / z_score) ** 2 if abs(z_score) > 1e-12 else 0.0
    out_obj = {
        "input": in_fc,
        "field": field,
        "weights": payload["weights"],
        "conceptualization": payload["conceptualization"],
        "standardize": payload.get("standardize", "ROW"),
        "n": n_feat,
        "moran_i": moran_i,
        "expected_i": expected_i,
        "variance": variance,
        "z_score": z_score,
        "p_value": p_value,
        "warnings": warnings,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(out_obj, fh, indent=2)
    return out_obj


def cmd_stats_hotspot(payload):
    in_fc = payload["input"]
    field = payload["field"]
    out_fc = payload["out"]
    oid_field, n_feat, warnings = _stats_preflight(
        in_fc, field, payload.get("requires_projected", False)
    )
    _stats_check_zero_neighbors(in_fc, oid_field, payload)
    fdr = "APPLY_FDR" if payload.get("fdr") else "NO_FDR"
    with _overwrite(payload.get("overwrite")):
        arcpy.stats.HotSpots(
            Input_Feature_Class=in_fc,
            Input_Field=field,
            Output_Feature_Class=out_fc,
            Conceptualization_of_Spatial_Relationships=payload["conceptualization"],
            Distance_Method="EUCLIDEAN_DISTANCE",
            Standardization=payload.get("standardize", "ROW"),
            Distance_Band_or_Threshold_Distance=payload.get("distance_band") or "#",
            Apply_False_Discovery_Rate__FDR__Correction=fdr,
            Number_of_Neighbors=payload.get("knn") or "#",
        )
    arcpy.management.AddField(out_fc, "KELAS", "TEXT", field_length=40)
    rows = []
    counts = {}
    out_oid = arcpy.Describe(out_fc).OIDFieldName
    with arcpy.da.UpdateCursor(
        out_fc, [out_oid, field, "GiZScore", "GiPValue", "Gi_Bin", "KELAS"]
    ) as cur:
        for row in cur:
            kelas = _stats_hotspot_kelas(row[4])
            row[5] = kelas
            cur.updateRow(row)
            counts[kelas] = counts.get(kelas, 0) + 1
            rows.append({
                "id": row[0],
                "value": row[1],
                "z_score": row[2],
                "p_value": row[3],
                "gi_bin": row[4],
                "kelas": kelas,
            })
    out_obj = {
        "input": in_fc,
        "out": out_fc,
        "field": field,
        "weights": payload["weights"],
        "conceptualization": payload["conceptualization"],
        "standardize": payload.get("standardize", "ROW"),
        "fdr": bool(payload.get("fdr")),
        "n": n_feat,
        "class_counts": counts,
        "rows": rows,
        "warnings": warnings,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(out_obj, fh, indent=2)
    return out_obj


def cmd_stats_cluster(payload):
    in_fc = payload["input"]
    field = payload["field"]
    out_fc = payload["out"]
    oid_field, n_feat, warnings = _stats_preflight(
        in_fc, field, payload.get("requires_projected", False)
    )
    _stats_check_zero_neighbors(in_fc, oid_field, payload)
    fdr = "APPLY_FDR" if payload.get("fdr") else "NO_FDR"
    perms = int(payload.get("permutations", 499))
    seed = int(payload.get("seed", 0))
    prev_rng = arcpy.env.randomGenerator
    arcpy.env.randomGenerator = arcpy.RandomGenerator(seed, "ACM599")
    try:
        with _overwrite(payload.get("overwrite")):
            arcpy.stats.ClustersOutliers(
                Input_Feature_Class=in_fc,
                Input_Field=field,
                Output_Feature_Class=out_fc,
                Conceptualization_of_Spatial_Relationships=payload["conceptualization"],
                Distance_Method="EUCLIDEAN_DISTANCE",
                Standardization=payload.get("standardize", "ROW"),
                Distance_Band_or_Threshold_Distance=payload.get("distance_band") or "#",
                Apply_False_Discovery_Rate__FDR__Correction=fdr,
                Number_of_Permutations=perms,
                Number_of_Neighbors=payload.get("knn") or "#",
            )
    finally:
        arcpy.env.randomGenerator = prev_rng

    arcpy.management.AddField(out_fc, "KELAS", "TEXT", field_length=40)
    rows = []
    counts = {}
    out_oid = arcpy.Describe(out_fc).OIDFieldName
    with arcpy.da.UpdateCursor(
        out_fc, [out_oid, field, "LMiIndex", "LMiZScore", "LMiPValue", "COType", "KELAS"]
    ) as cur:
        for row in cur:
            kelas = _stats_cluster_kelas(row[5])
            row[6] = kelas
            cur.updateRow(row)
            counts[kelas] = counts.get(kelas, 0) + 1
            rows.append({
                "id": row[0],
                "value": row[1],
                "lmi_index": row[2],
                "z_score": row[3],
                "p_value": row[4],
                "co_type": row[5],
                "kelas": kelas,
            })
    out_obj = {
        "input": in_fc,
        "out": out_fc,
        "field": field,
        "weights": payload["weights"],
        "conceptualization": payload["conceptualization"],
        "standardize": payload.get("standardize", "ROW"),
        "fdr": bool(payload.get("fdr")),
        "permutations": perms,
        "seed": seed,
        "n": n_feat,
        "class_counts": counts,
        "rows": rows,
        "warnings": warnings,
    }
    with open(payload["result_json"], "w", encoding="utf-8") as fh:
        json.dump(out_obj, fh, indent=2)
    return out_obj
