HANDLERS = {
    "info": cmd_info,
    "project": cmd_project,
    "clip": cmd_clip,
    "merge": cmd_merge,
    "pack": cmd_pack,
    "unpack": cmd_unpack,
    "repair": cmd_repair,
    "buffer": cmd_buffer,
    "dissolve": cmd_dissolve,
    "calc_geom": cmd_calc_geom,
    "intersect": cmd_intersect,
    "erase": cmd_erase,
    "spatial_join": cmd_spatial_join,
    "gp_tools": cmd_gp_tools,
    "gp_tool_usage": cmd_gp_tool_usage,
    "gp_run": cmd_gp_run,
    "gp_model_info": cmd_gp_model_info,
    "gp_model_run": cmd_gp_model_run,
    "xy2shp": cmd_xy2shp,
    "convert": cmd_convert,
    "values": cmd_values,
    "classify": cmd_classify,
    "calc_field": cmd_calc_field,
    "union": cmd_union,
    "select": cmd_select,
    "export_table": cmd_export_table,
    "flatten_2d": cmd_flatten_2d,
    "define_crs": cmd_define_crs,
    "split": cmd_split,
    "clean_fields": cmd_clean_fields,
    "explode": cmd_explode,
    "centroid": cmd_centroid,
    "join": cmd_join,
    "multi_buffer": cmd_multi_buffer,
    "thiessen": cmd_thiessen,
    "near": cmd_near,
    "eliminate": cmd_eliminate,
    "delete_duplicates": cmd_delete_duplicates,
    "change": cmd_change,
    "exposure": cmd_exposure,
    "topo_check": cmd_topo_check,
    "topo_fix": cmd_topo_fix,
    "qa_check": cmd_qa_check,
    "layout_list": cmd_layout_list,
    "layout_export": cmd_layout_export,
    "layout_map_series": cmd_layout_map_series,
    "layout_update": cmd_layout_update,
    "map_broken_links": cmd_map_broken_links,
    "map_fix_links": cmd_map_fix_links,
    "map_add_layer": cmd_map_add_layer,
    "map_style": cmd_map_style,
    "raster_mosaic": cmd_raster_mosaic,
    "raster_terrain": cmd_raster_terrain,
    "raster_zonal_stats": cmd_raster_zonal_stats,
    "raster_reclass": cmd_raster_reclass,
    "raster_weighted_sum": cmd_raster_weighted_sum,
    "raster_interpolate": cmd_raster_interpolate,
    "raster_index": cmd_raster_index,
    "raster_composite": cmd_raster_composite,
    "raster_contour": cmd_raster_contour,
    "raster_distance": cmd_raster_distance,
    "raster_density": cmd_raster_density,
    "raster_rasterize": cmd_raster_rasterize,
    "insar_los_to_vertical": cmd_insar_los_to_vertical,
    "insar_validate_points": cmd_insar_validate_points,
    "raster_align": cmd_raster_align,
    "raster_extract_points": cmd_raster_extract_points,
    "raster_morphometry": cmd_raster_morphometry,
    "raster_georef": cmd_raster_georef,
    "hydro_delineate": cmd_hydro_delineate,
    "hydro_basin": cmd_hydro_basin,
    "hydro_flood_inundation": cmd_hydro_flood_inundation,
    "hydro_cn_tabulate": cmd_hydro_cn_tabulate,
    "hydro_cn_write": cmd_hydro_cn_write,
    "model_validate_tabulate": cmd_model_validate_tabulate,
    "model_validate_benchmark": cmd_model_validate_benchmark,
    "qa_standard": cmd_qa_standard,
    "stats_moran": cmd_stats_moran,
    "stats_hotspot": cmd_stats_hotspot,
    "stats_cluster": cmd_stats_cluster,
    "model_overlay_compute": cmd_model_overlay_compute,
    "hydro_usle_compute": cmd_hydro_usle_compute,
    "hydro_usle_write": cmd_hydro_usle_write,
}


PROVENANCE_ACTIONS = {
    "classify",
    "calc_field",
    "union",
    "change",
    "exposure",
    "hydro_flood_inundation",
    "topo_fix",
    "raster_reclass",
    "raster_weighted_sum",
    "raster_interpolate",
    "raster_index",
    "raster_composite",
    "raster_contour",
    "raster_distance",
    "raster_density",
    "raster_rasterize",
    "insar_los_to_vertical",
    "raster_align",
    "raster_morphometry",
    "raster_georef",
    "hydro_delineate",
    "hydro_basin",
}


def _write_provenance(action, payload, engine_name, elapsed_sec):
    if action not in PROVENANCE_ACTIONS:
        return
    if os.environ.get("GEOKIT_NO_PROVENANCE") in ("1", "true", "TRUE"):
        return
    import datetime

    target = payload.get("out") or payload.get("input")
    if not target:
        return
    try:
        if os.path.isdir(target):
            sidecar = os.path.join(target, "geokit_provenance.json")
        else:
            sidecar = target + ".geokit.json"
        parent = os.path.dirname(sidecar)
        if parent and not os.path.isdir(parent):
            return
        safe_params = {
            k: v
            for k, v in payload.items()
            if k not in ("token", "gcps") and v is not None
        }
        record = {
            "geokit_provenance_version": 1,
            "action": action,
            "engine": engine_name,
            "timestamp_utc": datetime.datetime.utcnow().strftime("%Y-%m-%dT%H:%M:%SZ"),
            "duration_sec": round(float(elapsed_sec), 3),
            "output": target,
            "parameters": safe_params,
        }
        with open(sidecar, "w", encoding="utf-8") as fh:
            json.dump(record, fh, indent=2)
    except Exception:
        pass


class GeoJSONStagingError(Exception):
    """A GeoJSON input that cannot be staged safely; the message is shown to the user as is."""


# GeoJSON geometry type -> JSONToFeatures geometry_type. JSONToFeatures defaults to POLYGON and
# silently drops every other type, so a point/line GeoJSON became an empty class (audit P0-4).
_GEOJSON_GEOMETRY_TYPES = {
    "Point": "POINT",
    "MultiPoint": "MULTIPOINT",
    "LineString": "POLYLINE",
    "MultiLineString": "POLYLINE",
    "Polygon": "POLYGON",
    "MultiPolygon": "POLYGON",
}


def _geojson_geometry_type(path):
    """Return (JSONToFeatures geometry_type, number of features with a geometry) for a GeoJSON file."""
    name = os.path.basename(path)
    try:
        with open(path, encoding="utf-8-sig") as f:
            data = json.load(f)
    except (OSError, ValueError) as exc:
        raise GeoJSONStagingError(f"Cannot read GeoJSON '{name}': {exc}") from exc
    kind = data.get("type") if isinstance(data, dict) else None
    if kind == "FeatureCollection":
        features = data.get("features") or []
    elif kind == "Feature":
        features = [data]
    else:
        raise GeoJSONStagingError(
            f"GeoJSON '{name}' must be a FeatureCollection or a Feature (found type: {kind!r})."
        )
    found = {}
    count = 0
    for feat in features:
        geom = feat.get("geometry") if isinstance(feat, dict) else None
        if not geom:
            continue
        gtype = geom.get("type")
        if gtype not in _GEOJSON_GEOMETRY_TYPES:
            raise GeoJSONStagingError(
                f"GeoJSON '{name}' has unsupported geometry type {gtype!r}; "
                "use Point, LineString, Polygon or their Multi* forms."
            )
        found.setdefault(_GEOJSON_GEOMETRY_TYPES[gtype], set()).add(gtype)
        count += 1
    if len(found) > 1:
        seen = ", ".join(sorted(t for types in found.values() for t in types))
        raise GeoJSONStagingError(
            f"GeoJSON '{name}' mixes geometry types ({seen}); ArcGIS needs one type per layer. "
            "Split it by geometry type, or run with --engine gdal."
        )
    return (next(iter(found)) if found else "POLYGON"), count


def _stage_geojson_payload(payload):
    """Converts any .geojson input/AOI/overlay paths in payload to temp .shp via JSONToFeatures
    so ArcGIS GP tools never fail with ERROR 000732 on GeoJSON files.

    Raises GeoJSONStagingError (after removing anything already staged) when a file cannot be
    staged without losing features."""
    import shutil
    import tempfile

    keys = ("input", "aoi", "overlay", "mask", "extent", "near", "zones", "points", "hsg", "inventory")
    staged_dir = None
    updated = dict(payload)

    def _cleanup():
        if staged_dir and os.path.isdir(staged_dir):
            shutil.rmtree(staged_dir, ignore_errors=True)

    try:
        for k in keys:
            val = updated.get(k)
            if isinstance(val, str) and val.lower().endswith(".geojson") and os.path.isfile(val):
                geometry_type, expected = _geojson_geometry_type(val)
                if staged_dir is None:
                    staged_dir = tempfile.mkdtemp(prefix="gk_gj_")
                stem = re.sub(r"[^A-Za-z0-9_]", "_", os.path.splitext(os.path.basename(val))[0])[:24] or "layer"
                dst_shp = os.path.join(staged_dir, f"{k}_{stem}.shp")
                arcpy.conversion.JSONToFeatures(val, dst_shp, geometry_type)
                staged = int(arcpy.management.GetCount(dst_shp)[0])
                if staged != expected:
                    raise GeoJSONStagingError(
                        f"GeoJSON '{os.path.basename(val)}' staged {staged} of {expected} features "
                        f"as {geometry_type}; refusing to continue with incomplete data."
                    )
                updated[k] = dst_shp
    except Exception:
        _cleanup()
        raise

    return updated, _cleanup


def _run_payload_captured(payload):
    import io
    import time
    import traceback

    action = payload.get("action")
    handler = HANDLERS.get(action)
    if not handler:
        return 2, "", f"Unknown geokit gp action: {action}\n"

    old_out, old_err = sys.stdout, sys.stderr
    buf_out, buf_err = io.StringIO(), io.StringIO()
    sys.stdout, sys.stderr = buf_out, buf_err
    code = 0
    started = time.time()
    prev_comp = getattr(arcpy.env, "compression", None)
    cleanup_gj = lambda: None
    try:
        _BATCH_USED_TARGETS.clear()
        arcpy.env.overwriteOutput = _is_overwrite(payload)
        try:
            arcpy.env.compression = "LZW"
        except Exception:
            pass
        out_p = payload.get("out")
        if out_p and action not in ("layout_export", "raster_reclass", "raster_weighted_sum", "raster_interpolate", "raster_index"):
            in_list = _collect_payload_inputs(payload)
            chk_err = _check_safe_output(out_p, in_list, arcpy.env.overwriteOutput)
            if chk_err and not os.path.isdir(out_p):
                return 1, "", chk_err + "\n"
        eff_payload, cleanup_gj = _stage_geojson_payload(payload)
        code = int(handler(eff_payload) or 0)
        if code == 0:
            _write_provenance(action, payload, "arcgis", time.time() - started)
    except SystemExit as se:
        code = int(se.code) if isinstance(se.code, int) else 1
    except GeoJSONStagingError as exc:
        code = 1
        buf_err.write(f"ERROR: {exc}\n")
    except Exception:
        code = 1
        traceback.print_exc(file=buf_err)
    finally:
        cleanup_gj()
        sys.stdout, sys.stderr = old_out, old_err
        try:
            arcpy.env.workspace = None
            arcpy.env.overwriteOutput = False
            if prev_comp is not None:
                arcpy.env.compression = prev_comp
        except Exception:
            pass
    return code, buf_out.getvalue(), buf_err.getvalue()


def _exclusive_addr(srv):
    """Audit S8: no other process may bind this listener's port.

    SO_REUSEADDR on Windows let a second process bind the same port and receive
    the clients' requests; SO_EXCLUSIVEADDRUSE refuses that. Call before bind().
    """
    import socket
    if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
        srv.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)


def _ensure_local_token():
    """Return the local auth token, creating ~/.geokit/token if it is missing (audit S3).

    GEOKIT_AUTH_TOKEN wins. Otherwise the server creates the token itself from the OS
    CSPRNG (O_EXCL, so a token written by the CLI or another server is never replaced)
    and restricts it to the current user. Returns "" if no token can be obtained.
    """
    import binascii
    import errno
    import time

    env_tok = os.environ.get("GEOKIT_AUTH_TOKEN", "").strip()
    if env_tok:
        return env_tok
    home = os.environ.get("USERPROFILE") or os.path.expanduser("~")
    tok_dir = os.path.join(home, ".geokit")
    tok_path = os.path.join(tok_dir, "token")
    try:
        # A 0-byte file left by a writer that died between create and write would
        # lock everyone out; once it is clearly stale, remove it and start over.
        if os.path.getsize(tok_path) == 0 and time.time() - os.path.getmtime(tok_path) > 10:
            os.remove(tok_path)
    except OSError:
        pass
    if not os.path.isfile(tok_path):
        try:
            if not os.path.isdir(tok_dir):
                os.makedirs(tok_dir)
            fd = os.open(tok_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        except OSError as exc:
            if exc.errno != errno.EEXIST:
                return ""
        else:
            try:
                os.write(fd, (binascii.hexlify(os.urandom(32)).decode("ascii") + "\n").encode("ascii"))
            finally:
                os.close(fd)
            _restrict_to_current_user(tok_path)
    try:
        with open(tok_path, "r") as fh:
            return fh.read().strip()
    except (IOError, OSError):
        return ""


def _restrict_to_current_user(path):
    """Windows: grant the current user, then drop inherited ACEs (POSIX uses mode 0600).

    The grant runs first and inheritance is only removed if it succeeded, so a failed
    grant can never leave the owner without access; if the file still ends up
    unreadable, its default ACL is restored.
    """
    if os.name != "nt":
        return
    import subprocess

    user = os.environ.get("USERNAME", "")
    if not user:
        return
    domain = os.environ.get("USERDOMAIN", "")
    principal = (domain + "\\" + user) if domain else user
    icacls = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "icacls.exe")

    def _icacls(*args):
        with open(os.devnull, "w") as devnull:
            return subprocess.call(
                [icacls, path] + list(args),
                stdout=devnull,
                stderr=devnull,
                creationflags=0x08000000,  # CREATE_NO_WINDOW: no console flash inside ArcMap/Pro
            )

    try:
        if _icacls("/grant:r", principal + ":F") == 0:
            _icacls("/inheritance:r")
        with open(path, "r") as fh:
            fh.read()
    except Exception:
        try:
            _icacls("/reset")
        except Exception:
            pass


def _verify_local_token(req_token) -> bool:
    import hmac

    expected = _ensure_local_token()
    if not expected:
        return False
    if not isinstance(req_token, str):
        return False
    # Compare bytes: compare_digest raises TypeError on non-ASCII str.
    return hmac.compare_digest(req_token.encode("utf-8"), expected.encode("utf-8"))


def _serve_daemon(port: int, idle_minutes: int = 30):
    import socket
    import time

    _ensure_local_token()  # S3: token exists before the first client connects
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    _exclusive_addr(srv)
    srv.bind(("127.0.0.1", int(port)))
    srv.listen(8)
    srv.settimeout(1.0)

    started = time.time()
    last_req = started
    served = 0
    idle_sec = float(idle_minutes) * 60.0 if idle_minutes and idle_minutes > 0 else 0.0

    try:
        while True:
            if idle_sec > 0.0 and (time.time() - last_req) >= idle_sec:
                break
            try:
                conn, _ = srv.accept()
            except socket.timeout:
                continue
            last_req = time.time()
            try:
                conn.settimeout(30.0)
                max_bytes = 10 * 1024 * 1024
                chunks = []
                total_len = 0
                too_large = False
                while True:
                    data = conn.recv(65536)
                    if not data:
                        break
                    total_len += len(data)
                    if total_len > max_bytes:
                        too_large = True
                        break
                    chunks.append(data)
                    if b"\n" in data:
                        break
                if too_large:
                    err_resp = {"ok": False, "code": 1, "stdout": "", "stderr": "Request payload exceeds 10 MB limit\n"}
                    conn.sendall((json.dumps(err_resp) + "\n").encode("utf-8"))
                    continue
                raw = b"".join(chunks).decode("utf-8", errors="replace").strip()
                if not raw:
                    continue
                payload = json.loads(raw)
                if not _verify_local_token(payload.get("token")):
                    err_resp = {"ok": False, "code": 401, "stdout": "", "stderr": "Unauthorized: invalid or missing GeoKit local auth token\n"}
                    conn.sendall((json.dumps(err_resp) + "\n").encode("utf-8"))
                    continue
                action = payload.get("action")
                if action == "__ping__":
                    resp = {
                        "ok": True,
                        "code": 0,
                        "engine": "arcgis",
                        "pid": os.getpid(),
                        "port": int(port),
                        "requests": served,
                        "uptime_sec": round(time.time() - started, 1),
                    }
                    conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    continue
                if action == "__shutdown__":
                    conn.sendall((json.dumps({"ok": True, "code": 0, "stopped": True}) + "\n").encode("utf-8"))
                    break
                if action == "__batch__":
                    steps = payload.get("steps") or []
                    all_out = []
                    all_err = []
                    final_code = 0
                    for step in steps:
                        c, o, e = _run_payload_captured(step)
                        served += 1
                        if o:
                            all_out.append(o)
                        if e:
                            all_err.append(e)
                        if c != 0:
                            final_code = c
                            break
                    resp = {
                        "ok": final_code == 0,
                        "code": final_code,
                        "stdout": "".join(all_out),
                        "stderr": "".join(all_err),
                    }
                    conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    continue

                code, out_s, err_s = _run_payload_captured(payload)
                served += 1
                resp = {
                    "ok": code == 0,
                    "code": code,
                    "stdout": out_s,
                    "stderr": err_s,
                }
                conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
            except Exception as exc:
                try:
                    err_resp = {"ok": False, "code": 1, "stdout": "", "stderr": f"{exc}\n"}
                    conn.sendall((json.dumps(err_resp) + "\n").encode("utf-8"))
                except Exception:
                    pass
            finally:
                try:
                    conn.close()
                except Exception:
                    pass
    finally:
        try:
            srv.close()
        except Exception:
            pass


def main():
    if len(sys.argv) >= 3 and sys.argv[1] == "--serve":
        port = int(sys.argv[2])
        idle_min = 30
        if len(sys.argv) >= 5 and sys.argv[3] == "--idle-minutes":
            idle_min = int(sys.argv[4])
        _serve_daemon(port, idle_minutes=idle_min)
        sys.exit(0)
    if len(sys.argv) < 2:
        sys.stderr.write("Usage: arcpy_runner.py <payload.json> | --serve <port>\n")
        sys.exit(2)
    with open(sys.argv[1], "r", encoding="utf-8") as fh:
        payload = json.load(fh)
    action = payload.get("action")
    handler = HANDLERS.get(action)
    if not handler:
        sys.stderr.write(f"Unknown geokit gp action: {action}\n")
        sys.exit(2)
    import time

    _BATCH_USED_TARGETS.clear()
    arcpy.env.overwriteOutput = _is_overwrite(payload)
    try:
        arcpy.env.compression = "LZW"
    except Exception:
        pass
    out_p = payload.get("out")
    if out_p and action not in ("layout_export", "raster_reclass", "raster_weighted_sum", "raster_interpolate", "raster_index"):
        in_list = _collect_payload_inputs(payload)
        chk_err = _check_safe_output(out_p, in_list, arcpy.env.overwriteOutput)
        if chk_err and not os.path.isdir(out_p):
            sys.stderr.write(chk_err + "\n")
            sys.exit(1)
    t0 = time.time()
    try:
        eff_payload, cleanup_gj = _stage_geojson_payload(payload)
    except GeoJSONStagingError as exc:
        sys.stderr.write(f"ERROR: {exc}\n")
        sys.exit(1)
    try:
        code = handler(eff_payload)
    finally:
        cleanup_gj()
    if int(code or 0) == 0:
        _write_provenance(action, payload, "arcgis", time.time() - t0)
    sys.exit(code)


if __name__ == "__main__":
    main()
