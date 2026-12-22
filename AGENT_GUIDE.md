# GeoKit AI Agent Playbook (`AGENT_GUIDE.md` — `v3.3.0`)

> Standard Operating Procedures (SOP) for AI assistants (Claude, Antigravity, Cursor, Codex, Gemini) controlling ArcGIS Pro, ArcMap 10.x, and GDAL via **`geokit`** CLI or **`geokit mcp`** (**26 MCP tools** + 3 built-in SOP prompts).

## Golden Rules (Read First!)

1. **Never guess file paths, extensions, or attribute field names.**
   - Start with `geokit audit <folder>` and `geokit gp info <folder>` to discover exact datasets and CRS.
   - Inspect categories and numeric/raster ranges with `geokit gp values <dataset>` before writing scoring rules or SQL queries.
2. **Safe Mode is default (`overwrite = false`).**
   - GeoKit refuses to overwrite existing outputs unless `--overwrite` (or `GEOKIT_OVERWRITE=1`) is explicitly passed, and **always blocks** writing onto any input dataset. Over MCP, `overwrite` works only when the operator set `GEOKIT_MCP_ALLOW_OVERWRITE=1`.
   - Always write outputs into a clean subfolder (e.g. `<folder>\output_geokit\`).
3. **Always unify CRS before overlay, topology, or hydrology.**
   - Area/length, buffer, topology, raster morphometry, and watershed analyses require a projected metric CRS (e.g. UTM `EPSG:32748`–`32750` or DGN95 TM-3°), **never** geographic WGS84 degrees (`EPSG:4326`).
4. **Use the Hot-Worker Daemon for multi-step ArcPy workflows.**
   - Run `geokit daemon start` once (or use `geokit pipeline run pipeline.toml [--resume]`) so `import arcpy` executes once instead of per command (5×–15× faster).
5. **Verify topology & QA before cartography.**
   - Run `geokit topo check <layer> --strict` (or `geokit topo fix`) and `geokit qa <output_dir> --strict`.
6. **Print-ready cartography defaults to 300 DPI.**
   - Always export final PerKaBIG maps at `>= 300 DPI` (`geokit live export --out map.png --dpi 300`).

---

## SOP 1: Peta Kerawanan / Kesesuaian Lahan (Vector Overlay OR Raster Weighted-Sum)

```bash
# 1. Discover datasets, CRS, fields, and values
geokit audit ./bahan
geokit gp info ./bahan
geokit gp values ./bahan

# 2. Clean 3D Z/M (RBI BIG), unify CRS to UTM, clip, and fix topology
geokit gp flatten-2d ./bahan --out ./work/00_2d
geokit gp project ./work/00_2d --epsg 32749 --out ./work/01_utm
geokit gp clip ./work/01_utm --aoi ./work/01_utm/batas_studi.shp --out ./work/02_clipped
geokit gp repair ./work/02_clipped

# 3. Compute scientific AHP weights (validates Saaty CR < 0.10) & overlay (Vector path)
geokit model ahp --criteria "Slope,LandCover" --pairs "Slope:LandCover=1" --fields "SKOR_LR,SKOR_PL" --strict --out ./output/ahp_report.md
geokit gp classify ./work/02_clipped/tutupan_lahan.shp --field KELAS_PL --out-field SKOR_PL --rules "Hutan=1;Sawah=3;Permukiman=5"
geokit gp union ./work/02_clipped/tutupan_lahan.shp ./work/02_clipped/lereng.shp --out ./work/03_union.shp
geokit gp clean-fields ./work/03_union.shp
geokit gp calc-field ./work/03_union.shp --field TOTAL_SKOR --expr "0.5 * SKOR_LR + 0.5 * SKOR_PL"
geokit gp classify ./work/03_union.shp --field TOTAL_SKOR --out-field KELAS_RWN --rules "<2.3:Rendah;2.3-3.6:Sedang;>3.6:Tinggi"
geokit gp dissolve ./work/03_union.shp --field KELAS_RWN --out ./output/kerawanan.shp
geokit topo fix ./output/kerawanan.shp --min-sliver 100 --out ./output/kerawanan_clean.shp
geokit gp calc-geom ./output/kerawanan_clean.shp --unit ha

# 4. QA, Scientific Accuracy Assessment, summary table, & standalone Leaflet webmap (zero ArcGIS needed!)
geokit qa ./output/kerawanan_clean.shp --expected-epsg 32749 --check-nulls KELAS_RWN --strict
geokit accuracy sample ./output/kerawanan_clean.shp --field KELAS_RWN --total 100 --min-per-class 10 --out ./output/validasi_titik
geokit accuracy roc ./work/validasi_lapangan.csv --score TOTAL_SKOR --label KEJADIAN --positive 1 --out ./output/roc_report.md
geokit gp summary ./output/kerawanan_clean.shp --group-by KELAS_RWN --out ./output/rekap_luas.md
geokit webmap ./output/kerawanan_clean.shp ./work/02_clipped/batas_studi.shp --field KELAS_RWN --preset hazard-pastel --out ./output/peta_interaktif.html
```

**Change Detection (T1 vs T2):**
```bash
geokit gp change ./work/tuplah_2018.shp ./work/tuplah_2024.shp --field-t1 KELAS_18 --field-t2 KELAS_24 --out ./output/perubahan.shp --table ./output/matriks_perubahan.md
```

**Drone Survey Flight Blocks & GCP/ICP Planning:**
```bash
geokit survey blocks ./work/aoi_wgs84.shp --block-ha 50 --overlap-m 50 --split-kml --out ./output/drone_blocks
geokit survey gcp ./work/aoi_wgs84.shp --gcp-count 8 --icp-count 4 --margin-m 25 --out ./output/gcp_plan
```

**Raster Weighted-Sum path:** align all input rasters first with `geokit raster align <r1.tif> <r2.tif> --ref <dem_utm.tif> --out ./work/aligned`, then run `geokit raster reclass` and `geokit raster weighted-sum --inputs "r1.tif:0.4,r2.tif:0.6" --classes 5 --smooth --polygon-out ./output/zona.shp --out ./output/skor.tif`.

---

## SOP 2: Data Lapangan, CSV/DMS, GPX & Peta Persebaran

```bash
# 1. Convert CSV (supports decimal OR DMS like 7°00'12"S / 110°24'30"BT) or GPX GPS tracks
geokit gp xy2shp ./bahan/stasiun.csv --x-field lon --y-field lat --epsg 4326 --out ./work/stasiun_wgs84.shp
geokit gp convert ./bahan/survey_gps.gpx --to shp --out ./work/survey_gps.shp

# 2. Join tabular BPS/survey CSV onto administrative polygons, or Thiessen / Multi-Buffer / Near
geokit gp join ./work/batas_desa.shp --table ./bahan/data_bps.csv --in-field KODE_DESA --join-field KODE --out ./output/desa_bps.shp
geokit gp thiessen ./work/stasiun_utm.shp --extent ./work/batas_utm.shp --out ./output/thiessen_hujan.shp
geokit gp multi-buffer ./work/faskes_utm.shp --dists "500,1000,2000" --unit Meters --out ./output/jangkauan.shp
geokit gp near ./work/permukiman_utm.shp --near ./work/sungai_utm.shp
geokit raster extract-points --points ./work/stasiun_utm.shp --raster ./work/dem_utm.tif --field ELEV_M --out ./output/stasiun_elev.shp
```

---

## SOP 3: Hidrologi DAS, DEM Morphometry & Peta Scan Georeferencing

```bash
# 1. Fetch free 30m SRTM DEM, OSM vectors, Sentinel-2/Landsat COGs, & ESA WorldCover 10m for any AOI (zero API keys!)
geokit fetch dem --aoi ./work/batas_wgs84.shp --clip-aoi --epsg 32749 --out ./work/dem
geokit fetch osm --aoi ./work/batas_wgs84.shp --layers road,river,boundary --out ./work/osm
geokit fetch sentinel --aoi ./work/batas_wgs84.shp --start 2024-01-01 --max-cloud 10 --bands B02,B03,B04,B08,B11 --clip-aoi --out ./work/s2
geokit fetch landsat --aoi ./work/batas_wgs84.shp --start 2024-01-01 --max-cloud 10 --bands blue,green,red,nir,swir16,lst --clip-aoi --out ./work/landsat
geokit fetch worldcover --aoi ./work/batas_wgs84.shp --year 2021 --clip-aoi --out ./work/worldcover

# 2. Watershed delineation, terrain, morphometry (TWI/TPI/Curvature), & BIG contours
geokit hydro delineate ./work/dem/dem_aoi_clipped.tif --out ./output/das --threshold 1000
# SCS-CN runoff for a 100 mm design storm (land cover x soil group polygons in UTM).
# klhk-tr55 is a draft assumption: mangrove/swamp classes need --lookup; report every CN source used.
geokit hydro cn ./work/lahan_tanah_utm.shp --rain-mm 100 --lulc-field PL --hsg-field HSG --preset klhk-tr55 --lookup ./work/cn_lahan_basah.csv --dual-hsg undrained --out ./output/cn
# Raster mode (ArcGIS Pro): integer land-cover raster x soil groups -> cn.tif, q_mm.tif + the same report.
geokit hydro cn ./work/tutupan_utm.tif --rain-mm 100 --lulc-field PL --hsg-layer ./work/tanah_utm.shp --hsg-field HSG --preset klhk-tr55 --lookup ./work/cn_lahan_basah.csv --dual-hsg undrained --raster-out ./output/cn_raster --out ./output/cn_raster
geokit raster terrain ./work/dem/dem_aoi_clipped.tif --out ./output/terrain --all
geokit raster morphometry ./work/dem/dem_aoi_clipped.tif --out ./output/morph --all
geokit raster contour ./work/dem/dem_aoi_clipped.tif --interval 25 --index-every 4 --out ./output/kontur.shp

# 3. Georeference scanned map from QGIS .points / CSV with RMSE report
geokit raster georef ./bahan/peta_scan.tif --gcp ./bahan/peta_scan.points --epsg 32749 --order 1 --report ./output/rmse.md --out ./output/peta_georef.tif
```

---

## SOP 4: Cartography & PerKaBIG No. 3/2016 Print Layout (ArcMap 10.x / ArcGIS Pro Live-UI)

```bash
geokit live ping
geokit live add ./output/kerawanan_clean.shp
geokit live style kerawanan_clean --field KELAS_RWN --preset hazard-pastel --transparency 20
# Official 23-class Indonesian Land Cover or Fisher-Jenks Natural Breaks:
# geokit live style tuplah --field TUTUPAN --preset klhk
# geokit live style skor --field TOTAL_SKOR --mode graduated --break-method jenks --classes-count 5 --preset viridis
# ArcGIS Pro only — keep legend colours over a hillshade (use --blend normal to reset):
# geokit live style skor_raster --mode raster --preset terrain --blend multiply
geokit live layout --template perkabig --paper a4 --grid-mode dual --north-style big \
  --title "PETA KERAWANAN LONGSOR" --region "WILAYAH STUDI" \
  --inset-layer ./work/provinsi.shp --hide-legend "hillshade"
geokit live export --out ./output/peta_cetak_300dpi.png --dpi 300

# Batch Atlas / Map Series (auto-zoom, auto-update region & scale per Kecamatan/Desa, 300 DPI):
geokit live atlas Batas_Kecamatan --field WADMKC --out-dir ./output/atlas_kecamatan \
  --format pdf --dpi 300 --scale auto --region-prefix "KECAMATAN" --file-prefix "peta_longsor_"
```

---

## SOP 5: PostGIS Exchange (`geokit db`, GDAL)

```bash
# Credentials: read from GEOKIT_PG_DSN; never echo a DSN containing a password back to the user.
# 1. Inspect what is already in the database (read-only)
geokit db tables --schema studi --json

# 2. Always preview first, then upload. Default --mode fail refuses existing tables;
#    use --mode append/overwrite only when the user explicitly asks.
#    --overwrite never drops a table; over MCP, mode overwrite needs GEOKIT_MCP_ALLOW_OVERWRITE=1.
geokit db push ./output --schema studi --srid 32749 --dry-run
geokit db push ./output --schema studi --srid 32749

# 3. Pull tables back for delivery (GeoPackage by default)
geokit db pull --schema studi --tables kerawanan_clean,batas_desa --out ./delivery --to gpkg
```

> **Reproducibility & ModelBuilder+:** Analytical commands automatically emit `<out>.geokit.json` provenance sidecars, GeoTIFFs use lossless **LZW** compression by default, multi-step `pipeline.toml` runs verify step hashes on `--resume`, and `geokit pipeline to-pyt` / `geokit pipeline graph` export any workflow directly to an ArcGIS ModelBuilder `.pyt` toolbox or Mermaid/SVG/HTML methodology flowchart.
