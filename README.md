# geokit

[![CI](https://github.com/Penguncisurga/Geokit/actions/workflows/ci.yml/badge.svg)](https://github.com/Penguncisurga/Geokit/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Penguncisurga/Geokit)](https://github.com/Penguncisurga/Geokit/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![M8ven Score](https://m8ven.ai/badge/mcp/penguncisurga-geokit-nxg6u9?v=bc1361fa486393ce0cbcd69f61b98bd9)](https://m8ven.ai/mcp/penguncisurga-geokit-nxg6u9?s=readme)

> **Standards-compliant GIS automation for Indonesia: executable PerKaBIG / SNI / KP-03 rules, map compliance audits, and AI-driven control of the ArcGIS Pro or ArcMap you already use. A single Rust CLI with a built-in MCP server.**

[Baca dalam Bahasa Indonesia (README.id.md)](README.id.md) · [AI Agent Playbook (AGENT_GUIDE.md)](AGENT_GUIDE.md) · [Compatibility](COMPATIBILITY.md) · [Troubleshooting](TROUBLESHOOTING.md) · [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md)

---

## What sets `geokit` apart

`geokit` is not another GIS application, and not only an ArcPy bridge for AI agents. It works on top of ArcGIS Pro / ArcMap (or GDAL) and does three things those tools leave to you:

1. **Regulations as code.** Indonesian standards are implemented as tested rules, and each formula, table and threshold names its source: SNI 2415:2016 design rainfall and unit hydrographs, KP-03 2013 channel capacity, SNI 6738:2015 dependable flow, Permenhut P.32/2009 USLE, Permen PU 22/2007 landslide weights, and PerKaBIG 3/2016 / SNI 6502 map layouts.
2. **Map compliance audits.** `geokit qa --profile perkabig|figure` reads a finished layout and reports each requirement as FAIL, WARN, INFO or PASS with the clause it comes from. It checks the map, not only makes it.
3. **Fail-closed by design.** Commands refuse to guess. Missing coefficients, unstated assumptions and results that break a conservation check (for example a unit hydrograph whose volume is off by more than 0.5%) stop the run with a reason, instead of producing a plausible but wrong map.

| | General GIS apps (QGIS, RustGIS, ...) | ArcPy MCP bridges | `geokit` |
|---|---|---|---|
| Runs on your existing ArcGIS Pro / ArcMap session | no | yes | yes, plus ArcMap 10.x and GDAL |
| Indonesian standards (SNI, PerKaBIG, KP-03) as executable rules | no | no | yes, with sources |
| Audits a layout against a standard | no | no | yes (`qa --profile`) |
| Refuses unstated assumptions | no | no | yes |

---

## Why `geokit`?

GIS projects quickly accumulate messy folders, broken shapefiles, illegal filenames, stale `.lock` files, and repetitive geoprocessing tasks (reprojecting, clipping, repairing geometry, packing/unpacking `.gdb`, calculating areas/lengths).

`geokit` solves both sides in a **single lightweight binary**:

1. **Spatial Data Hygiene (100% Native Rust — works without ArcGIS)**
   - Runs in milliseconds with zero runtime dependencies.
   - Treats **shapefile bundles** (`.shp`, `.shx`, `.dbf`, `.prj`, `.cpg`, `.shp.xml`, etc.), **raster sidecars** (`.tfw`, `.ovr`, `.aux.xml`, etc.), and **File Geodatabases (`.gdb`)** as atomic units so nothing breaks when moving or renaming.
2. **Batch Geoprocessing (ArcGIS Pro / `arcpy`)**
   - Auto-detects `propy.bat` on Windows (or override via `--propy` / `GEOKIT_PROPY`).
   - **Single-startup optimization**: imports `arcpy` **once** per batch instead of once per file, saving minutes on large folders.
   - Embeds its Python helper directly inside the executable — users only need **one `.exe` file**.

---

## Installation

### Option 1: Install with Your AI Assistant *(Easiest for Beginners!)*
Just copy-paste this prompt into **Claude Code, Antigravity, Cursor, Codex, or Gemini CLI**:

```text
Install geokit from https://github.com/Penguncisurga/Geokit for me:
1. Run the one-line installer (`install.ps1` on Windows or `install.sh` on Linux/macOS) to download the latest binary and add it to PATH.
2. Run `geokit doctor` to verify my ArcGIS Pro, ArcMap 10.x, or QGIS/GDAL setup.
3. If ArcMap 10.x is installed, make sure ArcMap is closed and run `geokit live install-addin`.
4. Register `geokit mcp` in my MCP config so you can control my GIS tools directly.
```

### Option 2: One-Line Installer *(No Rust Required)*

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/Penguncisurga/Geokit/main/install.ps1 | iex
```

**Linux / macOS (Apple Silicon):**
```bash
curl -fsSL https://raw.githubusercontent.com/Penguncisurga/Geokit/main/install.sh | sh
```

### Option 3: Download Prebuilt Binary Manually
Download the latest binary (`geokit-windows-x86_64.exe`, `geokit-linux-x86_64`, or `geokit-macos-arm64`) and verify against `SHA256SUMS.txt` from [GitHub Releases](https://github.com/Penguncisurga/Geokit/releases), rename to `geokit.exe` (or `geokit`), and place it on your `PATH`.

### Option 4: Build from Source
Requires [Rust](https://rustup.rs/):

```bash
git clone https://github.com/Penguncisurga/Geokit.git
cd Geokit
cargo build --release --locked
```

The compiled binary will be at `target/release/geokit.exe`.

---

## Quick Start

Check your environment first:

```bash
geokit doctor
```

---

## Commands

### 1. Spatial Data Hygiene *(No ArcGIS required)*

| Command | Description |
| :--- | :--- |
| `geokit audit <dir> [--json]` | Scan a GIS workspace, summarize datasets, flag missing `.prj`/`.dbf`/`.shx`, non-standard filenames, and `.lock` clutter. |
| `geokit organize <dir> [--output <dir>] [--dry-run]` | Organize scattered datasets into `01_Vector`, `02_Raster`, `03_Geodatabase`, `04_Projects`, `05_Tabular` while keeping bundles intact. |
| `geokit sanitize <dir> [--dry-run]` | Rename datasets (and all sidecars) to ArcGIS/GDB-safe `snake_case` (removes spaces/symbols, prefixes leading digits with `l_`). |
| `geokit clean <dir> [--include-xml] [--dry-run]` | Remove stale `.lock`, `.tmp`, and `.bak` files (optionally `.shp.xml` / `.aux.xml`). |
| `geokit report <dir> --out <report.html\|.md\|.json>` | Generate a clean standalone HTML, Markdown, or JSON workspace inventory report (no ArcGIS required). |

**Examples:**

```bash
# Inspect a messy project folder
geokit audit ./project_das

# Preview renaming and folder organization safely
geokit sanitize ./project_das --dry-run
geokit organize ./project_das --dry-run

# Apply changes
geokit sanitize ./project_das
geokit organize ./project_das

# Clean leftover ArcGIS lock files
geokit clean ./project_das
```

---

### 2. Batch Geoprocessing *(ArcGIS Pro `arcpy`)*

| Command | Description |
| :--- | :--- |
| `geokit gp info <path> [--json]` | Inspect layers, CRS/EPSG, geometry type, feature count, and fields in a file, folder, or `.gdb`. |
| `geokit gp project <input> --epsg <code> --out <out>` | Batch reproject vector & raster datasets (e.g., `--epsg 32748` for UTM 48S). |
| `geokit gp clip <input> --aoi <poly> --out <out>` | Batch clip vector & raster datasets against an AOI polygon. |
| `geokit gp merge <input_dir> --out <out>` | Merge compatible shapefiles/feature classes into one dataset. |
| `geokit gp pack <input_dir> --out <target.gdb>` | Pack all shapefiles (and optionally `--include-rasters`) into a `.gdb`. |
| `geokit gp unpack <input.gdb> --out <dir>` | Export all feature classes from a `.gdb` into shapefiles. |
| `geokit gp repair <input>` | Batch run `RepairGeometry` (`DELETE_NULL`) on a file, folder, or `.gdb`. |
| `geokit gp buffer <input> --dist "50 Meters" --out <out> [--dissolve]` | Batch buffer vector datasets. |
| `geokit gp dissolve <input> --field <field> --out <out>` | Batch dissolve features by one or more comma-separated fields. |
| `geokit gp calc-geom <input> [--unit ha\|m2\|km2\|km\|m]` | Batch calculate geodesic area (polygons) or length (lines) into a field (`AREA_HA`, `LEN_KM`, etc.). |
| `geokit gp intersect <input> --with <overlay> --out <out>` | Batch intersect vector datasets with an overlay layer. |
| `geokit gp erase <input> --mask <erase> --out <out>` | Batch erase features overlapping a mask layer. |
| `geokit gp spatial-join <input> --join <layer> --out <out> [--match intersect\|within\|contains\|closest]` | Batch spatial join attributes from another layer. |
| `geokit gp xy2shp <table.csv> --x-field lon --y-field lat --epsg 4326 --out <points.shp>` | Convert a CSV with X/Y (Lon/Lat) coordinates into `.shp`, `.gpkg`, or `.gdb` points (ArcGIS Pro, ArcMap, or GDAL). |
| `geokit gp convert <input> --to shp\|gpkg\|geojson\|kml\|fgb --out <out>` | Batch convert vector datasets between SHP, GeoPackage, GeoJSON, KML, and FlatGeobuf. |
| `geokit qa <input> [--expected-epsg 32748] [--check-nulls DESA,KELAS] [--check-overlaps]` | Spatial Quality Assurance check: CRS uniformity, invalid geometry, required NULL/empty fields, and polygon overlaps. |
| `geokit qa --profile perkabig\|figure --project peta.aprx [--layout NAME] [--journal elsevier] [--accuracy-json acc.json] [--out audit.md] [--strict]` | Audit one layout of an ArcGIS Pro project (read only) against PerKaBIG 3/2016 Peta Desa or a journal's figure rules: scale and paper, CRS, text and line sizes, polygons too small to print (FGDC), RGB/CMYK, required map elements, legend vs layers, CE90 class. Each finding is FAIL, WARN, INFO or PASS with its source. |
| `geokit gp values <input> [--field <name>] [--json]` | Inspect unique attribute values/counts and numeric or raster statistics (`min`, `max`, `mean`, `std`). |
| `geokit gp classify <input> --field <src> --out-field <dst> --rules "<rules>"` | Score or classify categories (`"Hutan=1;Sawah=3"`) or numeric ranges (`"<=8:1;8-15:2;>15:3"`). |
| `geokit gp calc-field <input> --field <dst> --expr "<formula>"` | Calculate weighted overlay totals or math expressions safely across fields (`"0.4 * A + 0.6 * B"`). |
| `geokit gp union <layer1> <layer2> [...] --out <out>` | Union multiple polygon layers (or all layers in a folder/`.gdb`) for multi-parameter overlay analysis. |
| `geokit gp summary <layer.shp\|.geojson> --group-by KELAS [--out rekap.md\|.csv\|.html]` | Compute instant class count, total area (ha), and percentage (%) tables ready for Word/Excel reports (**100% native Rust, zero ArcGIS needed**). |

> **GDAL / QGIS Backend:** Pass `--engine gdal` (or leave default `--engine auto` on machines without ArcGIS Pro) to run `info`, `project`, `clip`, `merge`, `pack` (`.gpkg`), and `unpack` using `ogr2ogr` / `gdalwarp` — automatically detected from `PATH` or QGIS on Windows!

**Examples:**

```bash
# Inspect all layers inside a File Geodatabase
geokit gp info ./03_Geodatabase/das_citarum.gdb

# Repair geometry across an entire folder before overlay
geokit gp repair ./01_Vector

# Batch reproject all shapefiles & rasters to UTM Zone 48S
geokit gp project ./01_Vector --epsg 32748 --out ./01_Vector_UTM48S

# Batch clip against study boundary
geokit gp clip ./01_Vector_UTM48S --aoi ./batas_studi.shp --out ./clipped.gdb

# Calculate geodesic area (hectares) for all polygons in a geodatabase
geokit gp calc-geom ./clipped.gdb --unit ha

# Unpack a geodatabase back to shapefiles for delivery
geokit gp unpack ./clipped.gdb --out ./delivery_shp
```

---

### 3. Project Layouts & Broken Links *(ArcGIS Pro `.aprx`)*

| Command | Description |
| :--- | :--- |
| `geokit layout list <path> [--json]` | List all layouts and page sizes in one `.aprx` or a folder of `.aprx` projects. |
| `geokit layout export <path> --out <dir> [--format pdf\|png\|jpg] [--dpi 300] [--filter <text>]` | Batch export layouts from one or many `.aprx` projects in a single `arcpy` session. |
| `geokit map broken-links <path> [--json]` | Detect layers with broken data sources (red exclamation mark) across `.aprx` projects. |
| `geokit map fix-links <aprx> --find <old> --replace <new> [--out <copy.aprx>]` | Batch repair broken workspace paths in an `.aprx` project. |

**Examples:**

```bash
# Export all layouts in a project folder to 300 DPI PDFs
geokit layout export ./04_Projects --out ./exports --format pdf --dpi 300

# Check for broken data sources before submitting maps
geokit map broken-links ./04_Projects

# Fix broken paths after moving a project drive
geokit map fix-links ./04_Projects/peta_das.aprx --find "D:\OldData" --replace "E:\NewData" --out ./04_Projects/peta_das_fixed.aprx
```

---

### 4. Raster & Hydrology / Watershed (DAS) Toolkit

| Command | Description |
| :--- | :--- |
| `geokit raster mosaic <dir> --out <merged.tif>` | Mosaic multiple DEM/raster tiles (e.g. DEMNAS/SRTM) into one GeoTIFF (ArcGIS Pro or `--engine gdal`). |
| `geokit raster terrain <dem.tif> --out <dir> [--all \| --slope --aspect --hillshade]` | Generate slope, aspect, and hillshade derivatives from a DEM (ArcGIS Pro Spatial Analyst or `--engine gdal`). |
| `geokit raster zonal-stats <raster.tif> --zones <poly> --zone-field <field> --out <stats.csv>` | Compute zonal statistics per polygon/sub-watershed to CSV/DBF. |
| `geokit raster reclass <in.tif> --rules "0-8:1;8-15:2;>15:3" --out <cls.tif> [--smooth]` | Reclassify continuous rasters into discrete classes with optional majority-filter smoothing (Spatial Analyst). |
| `geokit raster weighted-sum --inputs "r1.tif:0.4,r2.tif:0.6" --out <out.tif> [--classes 5 --polygon-out <poly.shp> --smooth]` | Multi-parameter raster weighted overlay with optional auto-reclass (1..N) and clean dissolved polygon export (`KELAS`, `AREA_HA`). |
| `geokit raster interpolate <pts.shp> --field <col> --out <surface.tif> [--method idw\|spline\|kriging] [--mask <aoi>]` | Spatial surface interpolation from point data (e.g. rainfall stations, boreholes) using IDW, Spline, or Ordinary Kriging. |
| `geokit raster index --type ndvi\|ndwi\|ndbi\|savi\|nbr --band-a <b1> --band-b <b2> --out <idx.tif>` | Calculate satellite spectral indices (NDVI, NDWI, NDBI, SAVI, NBR) with optional N-class polygon export. |
| `geokit raster distance <roads.shp> --ref <dem.tif> -o <jarak.tif> [--max-distance <m>] [--aoi <das.shp>]` | Euclidean distance in metres from points, lines or polygons, on the grid (cell size, extent, snap, CRS) of `--ref`, ready for a weighted overlay (ArcGIS Pro). |
| `geokit raster density <shops.shp> --radius <m> --kernel quartic --ref <dem.tif> -o <density.tif> [--population-field <f>] [--area-unit km2\|ha]` | Kernel density of points or lines on the `--ref` grid; radius and kernel have no default (ArcGIS Pro offers the quartic kernel only). |
| `geokit raster rasterize <villages.shp> --field <numeric> --ref <dem.tif> -o <value.tif>` | A numeric polygon attribute (e.g. BPS figures per village) on the `--ref` grid by cell centre (ArcGIS Pro). |
| `geokit raster zonal-stats <raster.tif> --zones <poly> --zone-field <field> --out <stats.csv> --coverage --percentiles 5,50,95` | Adds the share of each zone's cells that hold a value (`COVER_PCT`) and percentile columns (ArcGIS Pro). |
| `geokit insar los-to-vertical <los.tif> --los-positive toward\|away (--incidence <deg.tif> \| --incidence-deg <deg> \| --lv-theta <rad.tif>) [--scale 1000] -o <vertical.tif>` | InSAR line-of-sight to vertical (positive up), assuming vertical-only motion (ArcGIS Pro). |
| `geokit insar validate-points <velocity.tif> --points <gnss.shp> --ref-field <field> [--window 3] -o <val.csv>` | Window median of the raster at each reference point beside its value; bias, MAE, RMSE, r (ArcGIS Pro). |
| `geokit raster contour <dem.tif> --interval 25 --out <kontur.shp> [--index-every 4]` | Generate topographic contours from DEM with automatic BIG RBI index-contour flag (`INDEX_KTR`). |
| `geokit fetch osm --aoi <poly.shp> --layers road,river,building --out <dir>` | Download OpenStreetMap vectors for any AOI (auto UTM→WGS84) into clean GeoJSON (**100% native Rust, zero ArcGIS needed**). |
| `geokit fetch dem --aoi <poly.shp> --out <dir> [--clip-aoi]` | Download free 30m SRTM elevation tiles (`.hgt`) covering any AOI (**100% native Rust, zero API key**); add `--clip-aoi` to auto-mosaic, reproject to AOI UTM, and clip into `dem_aoi_clipped.tif` in one step. |
| `geokit webmap <layer1.shp> [layer2.shp ...] --field KELAS --out <map.html>` | Export one or many UTM/WGS84 shapefiles/GeoJSONs into a single self-contained multi-layer interactive Leaflet HTML webmap with checkbox layer switcher, satellite basemap, popups, opacity slider & area chart (**100% native Rust**). |
| `geokit hydro delineate <dem.tif> --out <dir> [--threshold 1000] [--pour-point <outlet.shp>]` | Automated DAS pipeline: `Fill` → `FlowDirection` → `FlowAccumulation` → `Streams (.shp)` → `Watershed (.shp)`. |
| `geokit hydro basin <dem.tif> --out <dir>` | Automatically delineate all drainage basins from a DEM into a polygon shapefile. |
| `geokit hydro water-balance <monthly.csv> --method mock\|thornthwaite [--area-km2 <km2>] [--out <dir\|.csv\|.md\|.json>]` | Monthly catchment water balance from rainfall/PET: F.J. Mock (1973) discharge with Q80/Q90 (SNI 6738:2015: whole record and per calendar month), or Thornthwaite–Mather (1957) surplus/deficit (**100% native Rust, zero ArcGIS needed**). |
| `geokit hydro design-storm <annual_max.csv> --dist <normal\|log-normal-2\|log-normal-3\|gumbel\|pearson-iii\|log-pearson-iii> --alpha <0.2\|0.1\|0.05\|0.01> --return-periods 2,5,10,25,50,100 [--durations-h 0.5,1,3,24] [--out <dir\|.csv\|.md\|.json>]` | Design rainfall by SNI 2415:2016: all six distributions fitted and tested (Chi-Square, Kolmogorov-Smirnov), the chosen one gives R24 per return period, plus the K_n outlier test and Mononobe intensities (**100% native Rust, zero ArcGIS needed**). |
| `geokit hydro unit-hydrograph --method <scs\|nakayasu\|snyder\|itb1\|itb2> --area-km2 <A> --dt-h <dt> [method flags] [--tb-ratio <10-20>] [--normalize-volume] [--hyetograph <p_eff.csv> --baseflow-m3s <Q>] [--out <dir\|.csv\|.md\|.json>]` | Synthetic unit hydrograph for 1 mm by SNI 2415:2016 (SCS Tabel 13 or triangle, Nakayasu, Snyder-Alexeyev, ITB-1, ITB-2), every coefficient given by the user; the volume is checked against 1 mm x A and the command fails beyond 0.5% (shapes that conserve volume, or `--normalize-volume`) or 5% (raw empirical formulas). A hyetograph of effective rain adds the flood hydrograph by convolution (**100% native Rust, zero ArcGIS needed**). |
| `geokit hydro channel --shape <rectangular\|trapezoid\|triangle> --slope <S> --depth-m <h> [--width-m <b> \| --economic] [--side-slope <m>] (--manning-n <n> \| --strickler-k <k> \| --n-bed <n> --n-bank <n>) [--floodplain-width <B> --bank-height <hb> --n-fp <n>] [--design-q-m3s <Q>] [--lining earth\|lined] [--v-min <v>] [--v-max <v>] [--h-range <min:max:step>] [--strict] [--out <dir\|.csv\|.md\|.json>]` | Open-channel capacity by Manning/Strickler (KP-03 2013, Permen PU 12/2014): single or compound section (floodplains as sub-sections), mixed bed and bank roughness (KP-03 Pers. 4-3), Froude class (KP-03 §4.3.1), freeboard (KP-03 Tabel 3-5 and 4-4), normal depth of a design discharge, and a rating curve that warns (or fails with `--strict`) when Q falls with depth (**100% native Rust, zero ArcGIS needed**). |
| `geokit hydro musle [events.csv] [--q-mm <mm> --qp <m3/s>] --area-ha <ha> --k <K> --k-unit us\|si --ls <LS> --c <C> --p <P> [--out <dir\|.csv\|.md\|.json>]` | Sediment yield per storm event by MUSLE (Williams 1975, SI form as in SWAT) from runoff depth Q and peak discharge qp (**100% native Rust, zero ArcGIS needed**). |
| `geokit hydro rainfall <stations.csv> --stations <gauges.shp\|.geojson> --id-field <ID> --catchment <das.shp\|.geojson> --cell <m> [--fill nws-quadrant] [--na <codes>] [--out <dir\|.csv\|.md\|.json>]` | Catchment areal rainfall from station records: Thiessen weights by the NWS grid-point count, optional NWS quadrant estimate of missing values, each one flagged (**100% native Rust, zero ArcGIS needed**). |
| `geokit hydro cn <landcover.shp\|.geojson\|.csv> --rain-mm <P> (--cn-field CN \| --lulc-field PL --hsg-field HSG --preset klhk-tr55 [--lookup <cn.csv>]) [--dual-hsg drained\|undrained] [--arc 1\|2\|3] [--out <dir\|.csv\|.md\|.json>]` | SCS Curve Number direct runoff (NEH-630 Ch.10 / TR-55): per class × soil group CN, area-weighted composite CN, runoff depth Q and volume (**100% native Rust, zero ArcGIS needed**). The `klhk-tr55` preset is a documented draft assumption; mangrove and swamp forest/shrub need your own CN via `--lookup`, and the report shows how Q moves across CN sources for wetland, paddy and pond classes. A land-cover raster (`.tif`/`.img`) with `--hsg-layer <soil raster\|polygons> --hsg-field HSG --raster-out <dir>` runs on ArcGIS Pro (Spatial Analyst) and also writes `cn.tif` and `q_mm.tif`. |
| `geokit hydro usle <units.shp\|.geojson\|.csv> (--r-field R \| --r <value> \| --r-csv <monthly.csv> --r-method bols\|lenvain) --k-field K --ls-field LS --c-field C --p-field P [--solum-field SOLUM] [--sdr vanoni\|boyce\|usda --subbasin-field DAS] [--out <dir\|.csv\|.md\|.json>]` | USLE soil loss A = R·K·LS·C·P per land unit (Permenhut P.32/2009, revoked but still widely cited), erosion class I-V, erosion hazard TBE with soil depth, and sediment yield per sub-catchment with a chosen SDR formula (**100% native Rust, zero ArcGIS needed**). |
| `geokit --engine arcgis hydro usle (--dem <dem.tif> --slope-length <m\|raster\|polygons> \| --dem <dem.tif> --ls-method moore-burch\|desmet-govers [--max-slope-length <m>] \| --ls <ls.tif>) --r <value\|raster\|polygons> --k ... --c ... --p ... [--solum ...] [--aoi <das.shp>] [--t <T\|raster\|polygons> [--soil-depth <cm>]] [--subbasins <das.shp> --subbasin-field DAS --sdr usda] [--raster-out <dir>] [--out <dir>]` | USLE raster mode on **ArcGIS Pro + Spatial Analyst**: A per cell on the DEM or LS grid; each factor is a number, a raster or polygons with `--<factor>-field`. With `--dem`, LS per P.32/2009 p. 45-46 from slope and a user-given slope length (W&S up to 22%, Gregory above), or with `--ls-method` from D8 flow accumulation by Moore & Burch (1986) or Desmet & Govers (1996), the other method reported for comparison. Writes A, erosion class, TBE and LS rasters only after the factors pass the checks. |
| `geokit coastal shoreline --baseline <base.shp> --shorelines "g2000.shp:2000-07-15:5,g2020.shp:2020-08-01:3" --spacing-m 50 --length-m 1000 --out <dir>` | DSAS-style shoreline change on projected (UTM / TM-3) data: transects cast from a baseline, SCE/NSM/EPR (+EPRunc, ECI), LRR (LSE, LCI, R²) and WLR per transect, classed `Akresi` / `Stabil` / `Abrasi`. Writes `transects_stats.shp` + `.geojson`, `intersections.geojson` and a CSV/Markdown summary (**100% native Rust**). Use `--shorelines-dir <dir> --date-field DATE [--unc-field UNC]` for one file per date. |

**Examples:**

```bash
# Generate slope, aspect, and hillshade using GDAL (no Spatial Analyst license needed)
geokit --engine gdal raster terrain ./02_Raster/dem_das.tif --out ./terrain --all

# Multi-parameter hazard modeling: reclassify rasters -> weighted overlay -> dissolved 5-class polygon
geokit raster reclass ./slope.tif --rules "0-8:1;8-15:2;15-25:3;25-45:4;>45:5" --out ./slope_cls.tif --smooth
geokit raster weighted-sum --inputs "elev_cls.tif:0.5,slope_cls.tif:0.5" --out ./hazard.tif --classes 5 --smooth --polygon-out ./hazard_5cls.shp

# Interpolate rainfall station points into a continuous surface clipped to AOI
geokit raster interpolate ./stasiun_hujan.shp --field CURAH_MM --method idw --mask ./batas_kab.shp --out ./hujan_idw.tif

# Run automated watershed (DAS) delineation with an outlet point
geokit hydro delineate ./02_Raster/dem_utm.tif --out ./das_output --threshold 500 --pour-point ./outlet.shp

# Compute elevation statistics per sub-watershed
geokit raster zonal-stats ./02_Raster/dem_utm.tif --zones ./sub_das.shp --zone-field SUB_DAS --out ./elev_stats.csv
```

---

### 5. Project Configuration (`geokit.toml`)

Generate a starter configuration file in your project root:

```bash
geokit init
```

Customize folder names for `organize`, default EPSG for `gp project`, default DPI/format for `layout export`, or a custom `propy.bat` path:

```toml
[defaults]
epsg = 32748
dpi = 300
layout_format = "pdf"

[folders]
vector = "01_Vector"
raster = "02_Raster"
geodatabase = "03_Geodatabase"
projects = "04_Projects"
tabular = "05_Tabular"
```

---

### 6. Built-in MCP Server (`geokit mcp`) & ArcMap 10.x Support

`geokit` ships with a built-in **Model Context Protocol (MCP)** JSON-RPC 2.0 server over `stdio` exposing **26 GIS tools** (including `geokit_daemon`, `geokit_topo`, `geokit_accuracy`, `geokit_survey`, `geokit_model`, `geokit_db`, and `geokit_agri`) and **3 built-in GIS SOP Playbook Prompts** (`peta_kerawanan`, `peta_persebaran`, `analisis_das` — see [AGENT_GUIDE.md](AGENT_GUIDE.md)), allowing AI assistants (Antigravity, Claude Desktop, Cursor, VS Code) to run end-to-end GIS workflows natively. Supports read-only mode (`GEOKIT_MCP_READONLY=1`) and workspace confinement (`GEOKIT_WORKSPACE_ROOT`). ArcPy tools that delete or rewrite data or run arbitrary Python/SQL (`Delete*`, `Remove*`, `Truncate*`, `ImportToolbox`, `CalculateField`, `CalculateValue`, `Execute*SQL`) are blocked for `gp run` / `live run-gp` over MCP unless `GEOKIT_MCP_ALLOW_RUN_GP=1`; the CLI is unaffected. Replacing outputs over MCP (`overwrite`, or `geokit_db` push with `mode: overwrite`) needs `GEOKIT_MCP_ALLOW_OVERWRITE=1` on the MCP server.

Add to your MCP client configuration:

```json
{
  "mcpServers": {
    "geokit": {
      "command": "geokit",
      "args": ["mcp"]
    }
  }
}
```

**ArcMap 10.x (`.mxd` / Python 2.7) Full Support:**
- On ArcMap-only machines (without ArcGIS Pro), `--engine auto` automatically selects **ArcMap 10.x** (`ArcGIS Pro → ArcMap 10.x → GDAL`) for **all** `gp`, `raster`, `hydro`, `layout`, and `map` commands!
- Passing an `.mxd` file (or folder of `.mxd` files) to `geokit layout` or `geokit map` automatically routes to ArcMap (`arcpy.mapping`).
- Pass `--engine arcmap` (or set `engine = "arcmap"` in `geokit.toml`) to force ArcMap 10.x Python 2.7 even when ArcGIS Pro is also installed.

---

### 7. Live-UI Control for ArcMap 10.1–10.8 & ArcGIS Pro 2.x/3.x (`geokit live` & MCP `geokit_live`)

Control an **open ArcMap 10.1 – 10.8.2 OR ArcGIS Pro 2.x / 3.x window in real time** (just like QGIS MCP) — including **all 800+ ArcToolbox tools** — over a unified local TCP bridge (`127.0.0.1:9877`)!

**Setup for ArcMap 10.x (auto-start Python Add-In):**
1. **Close ArcMap**, then run once:
   ```bash
   geokit live install-addin
   ```
2. **Open ArcMap 10.x** — GeoKit Live Bridge auto-starts automatically on port `9877`.

**Setup for ArcGIS Pro 2.x / 3.x (1-click `.pyt` Toolbox + CIM styling):**
1. Extract the bridge script and 1-click Toolbox:
   ```bash
   geokit live install-pro-bridge
   ```
2. In ArcGIS Pro Catalog -> Toolboxes -> Add Toolbox -> open `%USERPROFILE%\.geokit\pro\GeoKit_Live_Bridge.pyt` and run **`Start GeoKit Live Bridge`** (or run the printed 1-liner in ArcGIS Pro's Python Window).

**Connect to Any AI Agent (Claude Desktop, Antigravity, Cursor, Claude Code, Codex):**
```json
{
  "mcpServers": {
    "geokit": {
      "command": "geokit",
      "args": ["mcp"]
    }
  }
}
```
*(For Claude Code CLI: `claude mcp add geokit -- geokit mcp`)*

**CLI Live Control Examples:**

```bash
# Check live connection & inspect loaded layers + fields/sample rows
geokit live ping
geokit live layers
geokit live layer-info batas_desa

# Add, rename, zoom (with padding + standard scale snap), filter, style, label with white halo, build PerKaBIG A4 layout, export & save live
geokit live add ./01_Vector/batas_desa.shp
geokit live rename batas_desa --name "Batas Administrasi Desa"
geokit live zoom "Batas Administrasi Desa" --padding 0.12 --scale auto
geokit live definition-query "Batas Administrasi Desa" --where "KECAMATAN = 'Boja'"
geokit live symbology "Batas Administrasi Desa" --lyr ./styles/batas_desa.lyr
# Full ArcObjects COM cartography (unlimited N classes, BIG admin dashes, white label halos, rasters!)
geokit live style kerawanan_banjir --field KELAS_RWN --preset hazard-pastel --transparency 30
geokit live style overlay_skor --field TOTAL_SKOR --mode graduated --classes-count 5 --preset viridis
geokit live style sungai --preset stream --width 1.4
geokit live style batas_kab --preset boundary --outline-style admin-kab --outline-width 1.6
geokit live style dem_kendal --mode raster --preset terrain
geokit live style dem_kendal --mode raster --preset terrain --blend multiply   # ArcGIS Pro: show a hillshade underneath without washing out colours
geokit live style kepadatan --field KELAS --mode graduated --classes-count 6 --preset colorbrewer-ylorrd   # ColorBrewer 2.0: the palette made for 6 classes
geokit live order sungai --position top
geokit live labels "Batas Administrasi Desa" --show true --field NAMOBJ --halo true --font-size 8.5
# Full 7-section PerKaBIG No. 3/2016 Pro layout (A4/A3/A1/A0, A2 and --orientation portrait on Pro, dual official insets, Indonesian 'U' North Arrow, RBI dual-grid blue ticks!)
geokit live layout --template perkabig --paper a4 --title "PETA KERAWANAN BENCANA" --region "WILAYAH STUDI" --author "Laboratorium SIG" --inset-petunjuk ./batas_kabupaten.shp --inset-layer ./batas_provinsi.shp --grid-mode dual --north-style big --source "1. DEM SRTM 30m & Pengolahan GeoKit" --zoom-layer batas_studi --hide-legend "hillshade,Basemap" --grid true
geokit live select "Batas Administrasi Desa" --where "KELAS = 'Hutan'"
geokit live export --out ./peta_perkabig.png --dpi 300
# A1 with the institution logo (1.5 cm wide on A1, 3 cm on A0; A2-A4 need --logo-width-mm) and the orientation that shows the area at the larger scale (Pro)
geokit live layout --template perkabig --paper a1 --orientation auto --logo ./logo.png --title "PETA DESA" --zoom-layer batas_desa
# A layout template from your own ArcGIS Pro install (not bundled with GeoKit; an unknown name lists the available ones)
geokit live layout --template esri --esri-name "Title Bar A4 Landscape" --map Map3 --title "PETA LOKASI" --zoom-layer batas_studi
# A journal figure: Elsevier single column (90 mm), 7 pt text, DMS grid, legend, panel "a", TIFF at the journal minimum DPI (Pro)
geokit live layout --template figure --journal elsevier --col single --grid-mode dms --legend --panel a --artwork combination --out ./fig1.tif --zoom-layer batas_studi
# RBI sheet (SNI 6502, 1:10.000-1:250.000) and KLHK map (Perdirjen PKTL P.6/2017) on the official paper size
geokit live layout --template rbi --scale 25000 --map Map3 --zoom-layer batas_studi
geokit live layout --template klhk --scale 50000 --map Map3 --title "PETA AREAL KERJA" --area-layer batas_studi --signature-parties
# Geological map (SNI 13-4691-1998, portrait 65x100 cm) with your unit layer and cross-section picture
geokit live layout --template geologi --scale 50000 --map Map3 --region "DAERAH STUDI" --unit-layer satuan_batuan --section-image ./penampang.png
geokit live atlas Batas_Kecamatan --field WADMKC --out-dir ./atlas_out --format pdf --dpi 300 --scale auto --region-prefix "KECAMATAN"
geokit live save --out ./peta_kerja.mxd

# ArcGIS Pro: target a map or layout by exact name instead of the active view
geokit live --map Map3 layers
geokit live create-layout --name "Atlas Desa" --paper a3 --orientation landscape --margin-mm 12 --activate   # page + one map frame of the active (or --map) map
geokit live --layout "Atlas Desa" atlas Batas_Desa --field NAMOBJ --out-dir ./atlas_desa --format pdf
geokit live create-map --name "Analisis Banjir" --activate
geokit live activate --name "Map3"

# Discover & run ANY tool in ArcToolbox (auto-checks out Spatial/3D/Network extensions!)
geokit live tools slope
geokit live tool-usage Slope_sa
geokit live run-gp Buffer_analysis ./sungai.shp ./sungai_buf.shp "100 Meters"
```

---

### 8. Future-Proof ArcGIS Pro Tools, ModelBuilder `.pyt` Generator & Pipelines

- **Always up-to-date with new ArcGIS Pro releases:**
  ```bash
  # Discover & run ANY tool installed in your ArcGIS Pro / ArcMap version
  geokit gp tools slope
  geokit gp tool-usage Slope_sa
  geokit gp run Buffer_analysis ./sungai.shp ./sungai_buf.shp "100 Meters"
  ```
- **ModelBuilder-ready Python Toolbox (`.pyt`) generator:**
  ```bash
  # Generate a GUI .pyt toolbox ready to drag into ArcGIS Pro ModelBuilder
  geokit toolbox create GeoKit_DAS --out ./GeoKit_DAS.pyt --template das
  geokit toolbox create Batch_Prep --out ./Batch_Prep.pyt --template batch-prep
  ```
- **Run your own ModelBuilder models and script tools (`.atbx`, `.tbx`, `.pyt`) with named parameters:**
  ```bash
  # List the models of a toolbox and their parameters (name, type, required, default, choices)
  geokit gp model-info ./Analisis.atbx
  # Run one; unknown, repeated or missing required parameters are refused before it starts
  geokit gp model-run ./Analisis.atbx KesesuaianLahan --param lereng=./slope.tif --param out_raster=./hasil/kesesuaian.tif
  # ArcGIS Pro live: run it in the open project and add the outputs to Map3
  geokit live --map Map3 model-run ./Analisis.atbx KesesuaianLahan --param lereng=./slope.tif --param out_raster=./hasil/kesesuaian.tif
  ```
  Importing a toolbox runs its Python, so over MCP agents may only use the toolboxes listed in `GEOKIT_MCP_TRUSTED_TOOLBOXES` (`;`-separated paths).
- **Declarative Pipelines & ModelBuilder+ (`pipeline.toml` → `.pyt` & Flowchart):**
  ```bash
  geokit pipeline init --out pipeline.toml
  geokit pipeline run pipeline.toml --dry-run
  geokit pipeline run pipeline.toml --resume
  geokit pipeline to-pyt pipeline.toml --out ./Workflow.pyt
  geokit pipeline graph pipeline.toml --out ./methodology.html
  ```
- **Zero-API-Key Satellite Imagery, Remote Sensing, AHP, Accuracy & Drone Planning:**
  ```bash
  # Free cloud-filtered Sentinel-2 L2A, Landsat C2 L2 (with thermal LST), & ESA WorldCover 10m
  geokit fetch sentinel --aoi ./aoi.shp --max-cloud 10 --bands B02,B03,B04,B08,B11 --clip-aoi --out ./s2
  geokit fetch landsat --aoi ./aoi.shp --max-cloud 10 --bands red,nir,lst --clip-aoi --out ./landsat
  geokit fetch worldcover --aoi ./aoi.shp --year 2021 --clip-aoi --out ./worldcover

  # Multi-sensor RGB composites & 15 spectral indices (NDVI..NBR, MNDWI, EVI, BSI, LST °C, NDTI/TSS/Chl-a)
  geokit raster composite ./s2_stack.tif --sensor sentinel2 --preset true-color --out ./rgb.tif
  geokit raster index --multiband ./l8_stack.tif --sensor landsat8 --type lst --out ./lst_c.tif

  # Native Rust AHP weighting (Saaty CR < 0.10), Scientific Accuracy, GAP/EUDR, Change Detection & Drone Survey
  geokit model ahp --criteria "Slope,Rainfall,Soil" --pairs "Slope:Rainfall=2,Slope:Soil=4,Rainfall:Soil=2" --strict
  geokit model validate ./bahaya.shp --class-field KELAS --class-order Low,Medium,High --inventory ./landslides.shp --expect high --inventory-use none --out ./validation
  geokit model validate ./hazard_class.tif --class-order 1,2,3 --inventory ./landslide_polygons.shp --inventory-where "ZONE = 'source'" --aoi ./aoi.shp --score ./susceptibility.tif --expect high --inventory-use none --out ./validation   # ArcGIS Pro
  geokit model validate ./flood/depth_1m.tif --benchmark ./observed_flood.tif --pred-threshold 0 --bench-threshold 0 --pred-nodata dry --bench-nodata masked --agreement-out ./agree.tif --out ./validation   # ArcGIS Pro: CSI, POD, FAR, bias of a flood map (N1)
  geokit hazard landslide --config ./longsor.toml --out ./longsor [--physical-only]   # ArcGIS Pro: Permen PU 22/2007 preset weights & classes, your score tables (1/2/3)
  geokit hazard landslide --config ./longsor.toml --out ./longsor --inventory ./events.shp --inventory-use none --live   # + validation against events, result added to the open Pro map
  geokit model overlay --config ./landslide_overlay.toml --out ./overlay --zones ./villages.shp --zone-field NAME   # ArcGIS Pro: weighted overlay, every weight & score sourced
  geokit model overlay --config ./landslide_overlay.toml --out ./overlay --inventory ./events.shp --inventory-use fitted --expect high --live   # + validation & live map
  geokit agri eudr-check ./kebun.shp --exclude ./gambut.shp --peat-depth-field DEPTH_M --out ./eudr_out --strict
  geokit agri population ./kebun.shp --commodity sawit --exclude ./sungai.shp --buffer-preset sungai-besar --reserve-pct 10 --out ./populasi.md
  geokit agri slope-guide ./lereng.shp --slope-field LERENG_PCT --out ./konservasi_lereng.md
  geokit accuracy matrix ./validasi.csv --pred PRED --ref-field REF --out ./confusion.md
  geokit accuracy rmse ./icp.csv --pred Z_PETA --ref Z_GPS --pred-x X_PETA --pred-y Y_PETA --ref-x X_GPS --ref-y Y_GPS --scale 25000 --out ./ketelitian.md
  geokit gp change ./lc_2018.shp ./lc_2024.shp --field-t1 KELAS --field-t2 KELAS --out ./change.shp --table ./transisi.md
  geokit survey blocks ./aoi.shp --block-ha 50 --split-kml --out ./drone_blocks
  geokit update --check
  ```
- **Advanced `.aprx` automation:**
  ```bash
  # Export all pages of an ArcGIS Pro Spatial Map Series
  geokit layout map-series ./peta_desa.aprx --out ./exports/desa_all.pdf --dpi 300

  # Add a layer and apply a .lyrx symbology file into an .aprx
  geokit map add-layer ./proyek.aprx --layer ./batas_desa.shp --lyrx ./style_desa.lyrx
  ```

---

### 9. Topology, PostGIS & Warm ArcPy Daemon

| Command | Description |
| :--- | :--- |
| `geokit topo check <layer> [--out-dir <dir>] [--min-sliver 100] [--strict] [--json]` | BIG topology checks: overlaps, interior gaps, slivers (m²), dangles, duplicates, invalid geometry. `--out-dir` exports error layers; `--strict` exits non-zero on any error. *(ArcGIS Pro or ArcMap 10.x)* |
| `geokit topo fix <layer> --out <clean> [--min-sliver 100]` | Clean common topology errors (`RepairGeometry` + remove duplicates + eliminate slivers) into a new dataset. *(ArcGIS Pro or ArcMap 10.x)* |
| `geokit db tables --dsn <dsn> [--schema public] [--json]` | List spatial tables in a PostgreSQL/PostGIS database (read-only). *(GDAL)* |
| `geokit db push <file\|folder> --dsn <dsn> [--schema public] [--table <name>] [--srid <epsg>] [--mode fail\|append\|overwrite] [--dry-run]` | Batch-upload `.shp`/`.gpkg`/`.geojson`/`.kml`/`.gpx` layers into PostGIS via `ogr2ogr` (GIST index, UTF-8). Default `--mode fail` refuses to touch an existing table. *(GDAL)* |
| `geokit db pull --dsn <dsn> (--tables a,b \| --all) --out <dir\|file> [--to gpkg\|shp\|geojson] [--srid <epsg>] [--where "<sql>"] [--dry-run]` | Batch-download PostGIS tables into GeoPackage (default), Shapefile, or GeoJSON. *(GDAL)* |
| `geokit daemon start [--idle-minutes 30]` | Start a warm ArcPy worker that imports `arcpy` once, so later `gp`/`raster`/`hydro`/`qa` commands skip the ~8 s startup (5×–15× faster). `0` = stay running until stopped. |
| `geokit daemon status` / `geokit daemon stop [--target all\|arcmap\|arcgis]` | Check or stop the ArcMap / ArcGIS Pro warm worker(s). |

> **PostGIS credentials:** prefer setting `GEOKIT_PG_DSN` in your environment over typing `--dsn` with a password, so it stays out of shell history. `--dry-run` previews planned uploads/exports without connecting and redacts credentials.

**Examples:**

```bash
# Check topology before cartography; export error layers for review
geokit topo check ./output/kerawanan.shp --out-dir ./output/topo_errors --strict
geokit topo fix ./output/kerawanan.shp --min-sliver 100 --out ./output/kerawanan_clean.shp

# PostGIS round-trip (DSN read from GEOKIT_PG_DSN)
geokit db tables
geokit db push ./01_Vector --schema studi --srid 32749 --dry-run
geokit db push ./01_Vector --schema studi --srid 32749
geokit db pull --schema studi --all --out ./from_postgis --to gpkg

# Warm worker for a long ArcPy session
geokit daemon start --idle-minutes 60
geokit daemon status
geokit daemon stop
```

---

## Roadmap

- [x] `geokit layout list` & `geokit layout export` — Batch export `.aprx` & `.mxd` layouts to PDF/PNG/JPG
- [x] `geokit map broken-links` & `geokit map fix-links` — Detect and repair broken data sources in `.aprx` & `.mxd`
- [x] `geokit init` & `geokit.toml` — Custom folder templates, default EPSG, and layout defaults per project
- [x] Optional GDAL / QGIS CLI backend (`--engine auto|arcgis|arcmap|gdal`) for cross-platform & non-ArcGIS environments
- [x] Batch overlay geoprocessing (`intersect`, `erase`, `spatial-join`)
- [x] Raster & Hydrology/DAS toolkit (`raster mosaic/terrain/zonal-stats`, `hydro delineate/basin`)
- [x] Built-in MCP Server (`geokit mcp`) + ArcMap 10.x (`.mxd` / Python 2.7) backend

---

## License

This project is licensed under the [MIT License](LICENSE).
