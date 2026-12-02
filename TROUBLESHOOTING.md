# GeoKit Troubleshooting Guide

Quick solutions for the most common setup, ArcGIS, GDAL, MCP, and Windows issues.

---

## 1. Environment & Detection (`geokit doctor`)

Always start diagnostics with:
```powershell
geokit doctor
```
It reports your `geokit` version, detected ArcGIS Pro `propy.bat`, ArcMap 10.x Python (64-bit preferred), GDAL (`ogr2ogr`/`gdaldem`), ArcMap Add-In, ArcGIS Pro Bridge, Hot-Worker Daemons, and local auth token status.

### ArcGIS Pro or ArcMap not detected
- Pass `--propy "C:\Path\to\propy.bat"` (or set `GEOKIT_PROPY` env var / `geokit.toml`).
- For ArcMap 10.x, set `arcmap_python = "C:\\Python27\\ArcGISx6410.8\\python.exe"` in `geokit.toml` and pass `--engine arcmap`.
- For non-ArcGIS machines (or Linux/macOS), install QGIS / GDAL and pass `--engine gdal` (or keep default `--engine auto`).

---

## 2. Live-UI Bridge (`geokit live`, Port `9877`)

### `Could not connect to GeoKit ArcMap Live Bridge at 127.0.0.1:9877`
1. **ArcMap 10.x**: Close ArcMap completely, run `geokit live install-addin`, then re-open ArcMap. Verify the GeoKit toolbar is enabled under **Customize → Add-In Manager**.
2. **ArcGIS Pro 2.x/3.x**: Run `geokit live install-pro-bridge`, open ArcGIS Pro, open the generated `GeoKit_Live_Bridge.pyt` toolbox, and run **Start GeoKit Live Bridge**.
3. Check that no modal dialog box (e.g. Layer Properties / Save As) is blocking the ArcMap UI thread.
4. Test the connection with `geokit live ping`.

### `Unauthorized` / Token mismatch on port `9877`, `9878`, or `9879`
- GeoKit secures local TCP bridges/daemons using a per-user 64-hex token stored at `%USERPROFILE%\.geokit\token` (override via `GEOKIT_AUTH_TOKEN`).
- If you restarted after changing user accounts or cleared `%USERPROFILE%\.geokit`, restart ArcMap/Pro or run `geokit daemon stop && geokit daemon start`.

---

## 3. Data Safety & Overwrite Errors

### `Output already exists: '...'. Pass --overwrite to replace it.`
- **Safe Mode** (`overwrite = false`) is enabled by default across CLI, GDAL, ArcPy, and MCP to prevent accidental data loss.
- Pass `--overwrite` (CLI) or `"overwrite": true` (MCP), or write into a clean subfolder.
- Writing directly onto any input/AOI/DEM/mask path is **always blocked** even with `--overwrite`.

### `Output file appears locked (.lock)`
- Close ArcMap, ArcGIS Pro, or QGIS holding the shapefile/raster, or run `geokit clean <folder>` to remove stale `.lock` files.
- `.gdb/*.lock` files are protected by default; only pass `--include-gdb-locks` after closing all GIS desktop apps.

---

## 4. Windows File Encodings, Paths & Shp Quirks

### `Invalid TOML` / `expected value at line 1 column 1`
- As of `v2.17.1`, GeoKit automatically strips UTF-8 BOM (`\u{FEFF}`) written by Windows Notepad, PowerShell 5.1, and Excel UTF-8 CSV exports across `geokit.toml`, `pipeline.toml`, `.geojson`, `.json`, `.csv`, and `.asc`.
- Update to the latest release with `geokit update`.

### `Unsupported projected CRS` in Native Rust commands (`webmap`, `survey`, `agri`)
- Native Rust vector readers support **WGS84 (`EPSG:4326`)**, **UTM (`EPSG:326xx`/`327xx`)**, **Indonesian DGN95 TM-3° BPN (`EPSG:23830–23845`)**, and **Web Mercator (`EPSG:3857`)**.
- For other projected CRS, reproject first: `geokit gp project input.shp --epsg 4326 --out input_wgs84.shp`.

### Shapefile mixed-geometry export error (`Attempt to write non-polygon (POINT) geometry to POLYGON type shapefile`)
- ESRI Shapefiles (`.shp`) only allow a single geometry type per file. For mixed EUDR datasets (Polygons `> 4 ha` + Points `<= 4 ha`), use GeoJSON (`eudr_ready.geojson`) or convert to GeoPackage (`.gpkg`).

---

## 5. Network, STAC, & Self-Update (`geokit update` / `geokit fetch`)

### GitHub API `403` rate limit on `geokit update`
- `v2.14.1+` automatically falls back to GitHub's zero-rate-limit `/releases/latest` redirect. You can also set `GITHUB_TOKEN` (or `GH_TOKEN`) for authenticated API calls.

### Corporate Proxy / Self-Signed SSL Certificate (`SEC_E_UNTRUSTED_ROOT`)
- Ensure your system certificate store trusts your corporate proxy CA, or run `geokit update` / `git push` outside the intercepted proxy environment.
- GeoKit's local loopback HTTP traffic automatically uses `--noproxy 127.0.0.1,localhost`.

---

## 6. PostGIS (`geokit db`)

- Avoid passing passwords in shell history: set `GEOKIT_PG_DSN="postgresql://user:pass@host:5432/dbname"` in your environment instead of `--dsn`.
- GeoKit automatically redacts passwords from stdout, stderr, `--dry-run`, and JSON outputs.
- Verify GDAL PostgreSQL driver support with `ogrinfo --formats | findstr PostgreSQL`.
