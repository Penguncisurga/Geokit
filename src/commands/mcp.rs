use anyhow::Result;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::process::Command;

/// Runs a standards-compliant Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio.
/// Every tool dispatches to the `geokit` executable itself so stdout is never polluted by
/// ArcPy or GDAL subprocess output.
pub fn run() -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                writeln!(out, "{err_resp}")?;
                out.flush()?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        // Notifications (no id) do not receive a JSON-RPC response
        if id.is_none() {
            continue;
        }
        let id = id.unwrap();

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {}, "prompts": {} },
                    "serverInfo": {
                        "name": "geokit",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),
            "prompts/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "prompts": prompt_definitions() }
            }),
            "prompts/get" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match get_prompt(name, &args) {
                    Some(res) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": res
                    }),
                    None => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": format!("Unknown prompt: {name}") }
                    }),
                }
            }
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let (text, is_error) = execute_tool(name, &args);
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": text }],
                        "isError": is_error
                    }
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        writeln!(out, "{response}")?;
        out.flush()?;
    }

    Ok(())
}

fn prompt_definitions() -> Value {
    json!([
        {
            "name": "peta_kerawanan",
            "description": "SOP pembuatan Peta Kerawanan / Kesesuaian Lahan (banjir, longsor, kekeringan, kesesuaian) dari folder bahan mentah menggunakan skoring & overlay berbobot.",
            "arguments": [
                { "name": "folder", "description": "Path folder bahan data vector/raster", "required": true },
                { "name": "tema", "description": "Tema peta, mis. Kerawanan Longsor / Kerawanan Banjir", "required": false }
            ]
        },
        {
            "name": "peta_persebaran",
            "description": "SOP pembuatan Peta Persebaran (titik lokasi dari CSV/shapefile atau choropleth poligon tematik) dari folder bahan mentah.",
            "arguments": [
                { "name": "folder", "description": "Path folder bahan data vector/CSV", "required": true },
                { "name": "tema", "description": "Tema peta persebaran, mis. Fasilitas Kesehatan / Stasiun Hujan", "required": false }
            ]
        },
        {
            "name": "analisis_das",
            "description": "SOP Analisis Hidrologi & Delineasi DAS (Watershed, jaringan sungai, slope/hillshade, dan zonal statistics) dari DEM.",
            "arguments": [
                { "name": "folder", "description": "Path folder yang berisi DEM dan batas wilayah", "required": true }
            ]
        }
    ])
}

fn get_prompt(name: &str, args: &Value) -> Option<Value> {
    let folder = str_arg(args, "folder").unwrap_or("<folder_bahan>");
    let tema = str_arg(args, "tema").unwrap_or("Kerawanan Bencana");
    let (desc, text) = match name {
        "peta_kerawanan" => (
            "SOP Peta Kerawanan / Kesesuaian Lahan",
            format!(
                "Kamu adalah analis GIS senior menggunakan `geokit` MCP.\n\
                 Target: buat peta **{tema}** dari folder `{folder}`.\n\n\
                 Ikuti SOP wajib ini secara berurutan:\n\
                 1. **Audit & Inventaris**: jalankan `geokit_audit` pada `{folder}` dan `geokit_gp` (`action=\"info\"`) untuk melihat semua layer, CRS/EPSG, dan nama field. JANGAN pernah menebak nama file atau nama field.\n\
                 2. **Intip Nilai Atribut & Statistik**: jalankan `geokit_gp` (`action=\"values\"`) pada tiap layer parameter (mis. lereng, tanah, curah hujan, tutupan lahan) untuk membaca unique values & min/max sebelum menyusun aturan skoring.\n\
                 3. **Standarisasi & Pre-processing**:\n\
                    - Samakan semua layer ke CRS proyeksi metrik (mis. UTM zona setempat) dengan `geokit_gp` (`action=\"project\"`).\n\
                    - Jika ada DEM, buat slope via `geokit_raster` (`action=\"terrain\"`) lalu konversi/reklasifikasi jika perlu.\n\
                    - Clip semua parameter ke batas studi (`action=\"clip\"`) dan perbaiki geometri (`action=\"repair\"`).\n\
                 4. **Skoring per Parameter**: gunakan `geokit_gp` (`action=\"classify\"`) untuk memberi skor (mis. 1–5) pada tiap layer parameter (`out_field=\"SKOR_...\"`).\n\
                 5. **Overlay Multi-Parameter**: gabungkan semua layer parameter dengan `geokit_gp` (`action=\"union\"`).\n\
                 6. **Hitung Total Skor Berbobot & Kelas Kerawanan**:\n\
                    - Gunakan `geokit_gp` (`action=\"calc-field\"`) untuk menghitung `TOTAL_SKOR` sesuai bobot literatur (jumlah bobot = 1.0).\n\
                    - Gunakan `geokit_gp` (`action=\"classify\"`) pada `TOTAL_SKOR` untuk membuat kolom `KELAS_RAWAN` (mis. Rendah / Sedang / Tinggi).\n\
                    - Hitung luas per kelas dengan `geokit_gp` (`action=\"dissolve\"`, `field=\"KELAS_RAWAN\"`) dan `action=\"calc-geom\"` (`unit=\"ha\"`).\n\
                 7. **Quality Assurance**: jalankan `geokit_qa` pada folder output untuk memastikan CRS seragam, geometri valid, dan tidak ada NULL.\n\
                 8. **Simbologi Proper & Tampilkan**: jika ArcMap sedang terbuka (`geokit_live` `action=\"ping\"`), tambahkan hasil ke layar (`action=\"add\"`), **WAJIB beri warna proper tanpa outline** dengan `geokit_live` (`action=\"style\"`, `field=\"KELAS_RWN\"`, `preset=\"hazard\"`, `transparency=30`), atur urutan layer (`action=\"order\"`), zoom, dan ekspor pratinjau PNG. Untuk proyek ArcGIS Pro `.aprx`, gunakan `geokit_map_links` (`action=\"style\"`) & `geokit_layout` (`action=\"update\"` lalu `export`). Ringkas tabel luas (Ha & %) untuk user."
            ),
        ),
        "peta_persebaran" => (
            "SOP Peta Persebaran",
            format!(
                "Kamu adalah analis GIS senior menggunakan `geokit` MCP.\n\
                 Target: buat peta persebaran **{tema}** dari folder `{folder}`.\n\n\
                 Ikuti SOP wajib ini:\n\
                 1. **Audit & Inventaris**: jalankan `geokit_audit` pada `{folder}` dan `geokit_gp` (`action=\"info\"`) untuk menemukan file CSV, shapefile, atau raster.\n\
                 2. **Konversi CSV ke Titik** (jika bahan berupa CSV koordinat): gunakan `geokit_gp` (`action=\"xy2shp\"`) dengan kolom X/Y yang benar dan `epsg=4326` (atau sesuai data).\n\
                 3. **Cek Nilai Atribut**: jalankan `geokit_gp` (`action=\"values\"`) untuk melihat kategori/distribusi atribut.\n\
                 4. **Samakan CRS & Integrasi Wilayah**: proyeksikan ke CRS seragam (`action=\"project\"`), lalu jika perlu gabungkan informasi kecamatan/desa ke titik menggunakan `action=\"spatial-join\"` (`match=\"within\"`).\n\
                 5. **QA & Ringkasan**: jalankan `geokit_qa` lalu `geokit_report` jika user butuh laporan inventaris.\n\
                 6. **Tampilkan di ArcMap** (jika terbuka): gunakan `geokit_live` (`add`, `labels`, `zoom`, `export`)."
            ),
        ),
        "analisis_das" => (
            "SOP Analisis Hidrologi & Delineasi DAS",
            format!(
                "Kamu adalah analis GIS hidrologi menggunakan `geokit` MCP.\n\
                 Target: analisis DAS dari folder `{folder}`.\n\n\
                 Ikuti SOP wajib ini:\n\
                 1. **Audit & Cek CRS DEM**: jalankan `geokit_audit` dan `geokit_gp` (`action=\"info\"`) + `action=\"values\"` pada DEM.\n\
                 2. **Proyeksikan DEM ke UTM**: jika DEM masih WGS84 derajat (EPSG:4326), wajib reproject ke UTM metrik setempat (`geokit_gp` `action=\"project\"`) agar perhitungan aliran & luas akurat.\n\
                 3. **Delineasi DAS & Sungai**: jalankan `geokit_hydro` (`action=\"delineate\"` jika ada titik outlet, atau `action=\"basin\"` untuk seluruh basin).\n\
                 4. **Turunan Topografi & Statistik**: buat slope/hillshade dengan `geokit_raster` (`action=\"terrain\"`), hitung luas DAS (`geokit_gp` `action=\"calc-geom\"` `unit=\"ha\"`), dan statistik elevasi per sub-DAS (`geokit_raster` `action=\"zonal-stats\"`).\n\
                 5. **QA & Visualisasi**: cek kualitas dengan `geokit_qa`, lalu tampilkan hasilnya ke ArcMap via `geokit_live` bila terbuka."
            ),
        ),
        _ => return None,
    };

    Some(json!({
        "description": desc,
        "messages": [
            {
                "role": "user",
                "content": {
                    "type": "text",
                    "text": text
                }
            }
        ]
    }))
}

fn tool_annotations(name: &str) -> Value {
    let (read_only, destructive, idempotent, open_world) = match name {
        "geokit_doctor" | "geokit_audit" => (true, false, true, false),
        "geokit_daemon"
        | "geokit_report"
        | "geokit_toolbox"
        | "geokit_qa"
        | "geokit_summary"
        | "geokit_model"
        | "geokit_agri"
        | "geokit_hazard"
        | "geokit_accuracy"
        | "geokit_survey" => (false, false, true, false),
        "geokit_hydro"
        | "geokit_coastal"
        | "geokit_insar"
        | "geokit_raster"
        | "geokit_topo"
        | "geokit_layout"
        | "geokit_gp"
        | "geokit_live"
        | "geokit_map_links"
        | "geokit_pipeline" => (false, false, false, false),
        "geokit_organize" | "geokit_sanitize" | "geokit_clean" => (false, true, false, false),
        "geokit_db" => (false, true, false, true),
        "geokit_fetch" | "geokit_webmap" => (false, false, true, true),
        other => panic!("missing MCP annotation classification for tool: {other}"),
    };
    serde_json::json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": open_world,
    })
}

fn tool_definitions() -> Value {
    let mut tools: Value = serde_json::from_str(
        r#"[
        {
            "name": "geokit_doctor",
            "description": "Check detected GIS backends (ArcGIS Pro, ArcMap 10.x, GDAL/QGIS) and environment health.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "geokit_audit",
            "description": "Audit a GIS workspace directory for datasets (.shp, .gdb, .tif, .aprx, .mxd), broken shapefiles, naming issues, and .lock clutter.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path to audit" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "geokit_organize",
            "description": "Organize scattered GIS files into structured folders while keeping shapefile & raster sidecar bundles intact.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory to organize" },
                    "output": { "type": "string", "description": "Optional target output root directory" },
                    "dry_run": { "type": "boolean", "description": "Preview without moving files" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "geokit_sanitize",
            "description": "Rename GIS datasets (and all shapefile/raster sidecars) to ArcGIS-safe snake_case.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory to sanitize" },
                    "dry_run": { "type": "boolean", "description": "Preview without renaming files" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "geokit_clean",
            "description": "Remove stale .lock and temporary files from a GIS workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory to clean" },
                    "include_xml": { "type": "boolean", "description": "Also delete .shp.xml and .aux.xml metadata files" },
                    "dry_run": { "type": "boolean", "description": "Preview files that would be removed" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "geokit_gp",
            "description": "Run batch geoprocessing, attribute inspection/scoring/classification/union/change detection, OR dynamically discover/run ANY installed ArcGIS Pro / ArcMap tool (values, classify, calc-field, union, change, info, project, clip, merge, pack, unpack, repair, buffer, dissolve, calc-geom, intersect, erase, spatial-join, xy2shp, convert, tools, tool-usage, run), or list/run the ModelBuilder models and script tools of a toolbox (model-info, model-run: toolbox path in `input`, tool name in `tool`, named `params`). Over MCP a toolbox must be listed in GEOKIT_MCP_TRUSTED_TOOLBOXES, because importing it can run Python.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["info", "values", "classify", "calc-field", "union", "change", "exposure", "select", "export-table", "flatten-2d", "define-crs", "split", "clean-fields", "explode", "centroid", "join", "multi-buffer", "thiessen", "near", "eliminate", "delete-duplicates", "project", "clip", "merge", "pack", "unpack", "repair", "buffer", "dissolve", "calc-geom", "intersect", "erase", "spatial-join", "xy2shp", "convert", "tools", "tool-usage", "run", "model-info", "model-run"]
                    },
                    "input": { "type": "string", "description": "Input file, folder, .gdb, hazard polygon (for exposure), or keyword pattern (for tools)" },
                    "inputs": { "type": "array", "items": { "type": "string" }, "description": "List of input polygon paths (for union)" },
                    "t1": { "type": "string", "description": "Earlier period (T1) vector layer path (for change)" },
                    "t2": { "type": "string", "description": "Later period (T2) vector layer path (for change)" },
                    "field_t1": { "type": "string", "description": "Class field name in T1 layer (for change)" },
                    "field_t2": { "type": "string", "description": "Optional class field name in T2 layer (for change; defaults to field_t1)" },
                    "assets": { "type": "string", "description": "Exposed assets layer path e.g. buildings/cropland/roads (for exposure)" },
                    "hazard_field": { "type": "string", "description": "Hazard class field name in hazard layer (for exposure)" },
                    "asset_field": { "type": "string", "description": "Optional asset category field name in assets layer (for exposure)" },
                    "value_field": { "type": "string", "description": "Optional numeric economic value field on assets layer (for exposure)" },
                    "unit_value": { "type": "number", "description": "Optional flat economic value per unit (feature/km/ha, for exposure)" },
                    "damage_ratios": { "type": "string", "description": "Optional damage ratio per hazard class e.g. 'Rendah=0.1,Sedang=0.4,Tinggi=0.8' (for exposure). Every class in the hazard layer must be listed; without it no loss is estimated, only the exposed value" },
                    "out": { "type": "string", "description": "Output file, folder, or .gdb (when required)" },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap", "gdal"], "description": "Backend engine" },
                    "epsg": { "type": "integer", "description": "Target EPSG code (for project or xy2shp)" },
                    "aoi": { "type": "string", "description": "AOI polygon path (for clip)" },
                    "dist": { "type": "string", "description": "Buffer distance e.g. '50 Meters' (for buffer)" },
                    "dissolve": { "type": "boolean", "description": "Dissolve overlapping buffers (for buffer)" },
                    "field": { "type": "string", "description": "Field name(s) (for values, classify source, calc-field target, dissolve, or calc-geom)" },
                    "out_field": { "type": "string", "description": "Target output field name (for classify)" },
                    "rules": { "type": "string", "description": "Semicolon-separated classification/scoring rules e.g. 'Hutan=1;Sawah=3' or '<=8:1;8-15:2;>15:3' (for classify)" },
                    "expr": { "type": "string", "description": "Safe Python math expression e.g. '0.4 * SKOR_A + 0.6 * SKOR_B' (for calc-field)" },
                    "field_type": { "type": "string", "enum": ["LONG", "DOUBLE", "TEXT"], "description": "Output field type (for classify or calc-field)" },
                    "default_value": { "type": "string", "description": "Fallback value for unmatched rows (for classify)" },
                    "limit": { "type": "integer", "description": "Max unique values per field (for values, default: 50)" },
                    "unit": { "type": "string", "description": "Unit: ha, m2, km2, km, m (for calc-geom)" },
                    "with": { "type": "string", "description": "Overlay layer path (for intersect)" },
                    "mask": { "type": "string", "description": "Mask/erase layer path (for erase)" },
                    "join": { "type": "string", "description": "Join layer path (for spatial-join)" },
                    "match": { "type": "string", "enum": ["intersect", "within", "contains", "closest"], "description": "Match option (for spatial-join)" },
                    "x_field": { "type": "string", "description": "X / Longitude column name (for xy2shp, default: lon)" },
                    "y_field": { "type": "string", "description": "Y / Latitude column name (for xy2shp, default: lat)" },
                    "to": { "type": "string", "enum": ["shp", "gpkg", "geojson", "kml", "fgb"], "description": "Target vector format (for convert)" },
                    "tool": { "type": "string", "description": "Exact ArcPy tool name e.g. Buffer_analysis or Slope_sa (for tool-usage or run), or the model/tool name in the toolbox (for model-info, model-run)" },
                    "args": { "type": "array", "items": { "type": "string" }, "description": "Positional arguments passed to ArcPy tool (for run)" },
                    "params": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Named model parameters, e.g. {\"Cell_Size\": \"30\"} (for model-run; names from model-info)" },
                    "where": { "type": "string", "description": "SQL WHERE clause (for select)" },
                    "keep": { "type": "string", "description": "Comma-separated field names to keep (for clean-fields)" },
                    "drop": { "type": "string", "description": "Comma-separated field names to drop (for clean-fields)" },
                    "inside": { "type": "boolean", "description": "Force centroid strictly inside polygon (for centroid)" },
                    "table": { "type": "string", "description": "CSV table path to join attributes from (for join)" },
                    "in_field": { "type": "string", "description": "Input vector key field name (for join)" },
                    "join_field": { "type": "string", "description": "CSV key column name (for join)" },
                    "dists": { "type": "string", "description": "Comma-separated multi-ring buffer distances e.g. '500,1000,2000' (for multi-buffer)" },
                    "dissolve_option": { "type": "string", "enum": ["ALL", "NONE"], "description": "Dissolve option for multi-buffer" },
                    "extent": { "type": "string", "description": "Optional boundary polygon path to bound Thiessen polygons (for thiessen)" },
                    "near": { "type": "string", "description": "Target near layer path (for near)" },
                    "search_radius": { "type": "string", "description": "Optional search radius e.g. '5000 Meters' (for near)" },
                    "min_area": { "type": "number", "description": "Minimum sliver polygon area threshold in m2 (for eliminate)" },
                    "tolerance": { "type": "string", "description": "Optional XY tolerance e.g. '0.01 Meters' (for delete-duplicates)" },
                    "json": { "type": "boolean", "description": "Return JSON output when supported (e.g. change, values, info)" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files (Safe Mode is default)" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "geokit_layout",
            "description": "List, update text/extent, or batch export layouts from ArcGIS Pro (.aprx) or ArcMap (.mxd) projects to PDF, PNG, or JPG.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "export", "update"] },
                    "input": { "type": "string", "description": "Path to .aprx, .mxd, or folder" },
                    "out": { "type": "string", "description": "Output directory (for export) or copy path (for update)" },
                    "format": { "type": "string", "enum": ["pdf", "png", "jpg"] },
                    "dpi": { "type": "integer", "description": "Export DPI (default: 300)" },
                    "filter": { "type": "string", "description": "Filter layout names (for .aprx)" },
                    "title": { "type": "string", "description": "Map title text (for update)" },
                    "subtitle": { "type": "string", "description": "Map subtitle text (for update)" },
                    "source": { "type": "string", "description": "Data source credit text (for update)" },
                    "zoom_layer": { "type": "string", "description": "Layer name to zoom map frame to (for update)" },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap"] }
                },
                "required": ["action", "input"]
            }
        },
        {
            "name": "geokit_map_links",
            "description": "Detect/fix broken links in .aprx/.mxd OR add layers and apply automatic publication-grade symbology (hazard/hazard5/blue/earth/category, no-outline, transparency) in ArcGIS Pro (.aprx).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["broken-links", "fix-links", "add-layer", "style"] },
                    "input": { "type": "string", "description": "Path to .aprx, .mxd, or folder" },
                    "find": { "type": "string", "description": "Old path prefix to find (for fix-links)" },
                    "replace": { "type": "string", "description": "New path prefix (for fix-links)" },
                    "layer": { "type": "string", "description": "Layer path (for add-layer) or layer name (for style)" },
                    "field": { "type": "string", "description": "Attribute field to symbolize (for style)" },
                    "preset": { "type": "string", "enum": ["hazard", "hazard5", "blue", "earth", "category"], "description": "Color ramp preset (for style)" },
                    "transparency": { "type": "integer", "description": "Transparency 0-100 (for style, default: 25)" },
                    "classes": { "type": "string", "description": "Optional comma-separated ordered class names (for style)" },
                    "min": { "type": "number", "description": "Minimum stretch value for continuous raster symbology (for style --mode stretch/raster)" },
                    "max": { "type": "number", "description": "Maximum stretch value for continuous raster symbology (for style --mode stretch/raster)" },
                    "midpoint": { "type": "number", "description": "Optional midpoint hinge for diverging continuous raster stretch (min < midpoint < max)" },
                    "out": { "type": "string", "description": "Optional output copy path" },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap"] }
                },
                "required": ["action", "input"]
            }
        },
        {
            "name": "geokit_raster",
            "description": "Run raster mosaic, terrain (slope/aspect/hillshade), zonal statistics, reclass (with optional smoothing), weighted-sum multi-raster overlay, point-to-raster interpolation (IDW/Spline/Kriging), satellite spectral index (NDVI/NDWI/NDBI/SAVI/NBR/MNDWI/EVI/BSI/NDRE/VARI/ExG/LST/NDTI/NSMI/NDCI, from band files or a multi-band sensor stack), multi-sensor RGB composite (composite: true-color/cir/urban/agriculture/land-water/geology/sar for Landsat 5/7/8/9, Sentinel-1/2, PlanetScope, SPOT), topographic contour lines (with BIG INDEX_KTR), raster grid alignment (align), raster value extraction to points (extract-points), DEM morphometry (TWI/TPI/Curvature), or scanned-map georeferencing with GCP RMSE report (georef), or criterion rasters on the grid of a reference raster for weighted overlays on ArcGIS Pro: Euclidean distance from features (distance, optional max_distance), quartic kernel density of points or lines (density: radius and kernel 'quartic' required, optional population_field and area_unit km2|ha), and a numeric polygon attribute by cell centre (rasterize: field) (distance/density/rasterize need input, reference and a .tif out; aoi optional).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["mosaic", "terrain", "zonal-stats", "reclass", "weighted-sum", "interpolate", "index", "composite", "contour", "align", "extract-points", "morphometry", "georef", "distance", "density", "rasterize"] },
                    "input": { "type": "string", "description": "Input raster, point layer (for interpolate), DEM (for contour/morphometry), scanned image (for georef), or folder" },
                    "inputs": { "type": "string", "description": "Comma-separated '<raster>:<weight>' pairs (for weighted-sum) OR comma-separated raster paths (for align)" },
                    "out": { "type": "string", "description": "Output file or directory" },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap", "gdal"] },
                    "zones": { "type": "string", "description": "Zone polygon path (for zonal-stats)" },
                    "zone_field": { "type": "string", "description": "Zone field name (for zonal-stats)" },
                    "coverage": { "type": "boolean", "description": "Add ZONE_CELLS and COVER_PCT, the share of each zone's cells holding a value (for zonal-stats, ArcGIS Pro)" },
                    "percentiles": { "type": "string", "description": "Comma-separated percentiles 0-100 added as PCT<n> columns, e.g. '5,50,95' (for zonal-stats, ArcGIS Pro)" },
                    "rules": { "type": "string", "description": "Reclassify remap string e.g. '<=8:1;8-15:2;>15:3' (for reclass)" },
                    "smooth": { "type": "boolean", "description": "Apply MajorityFilter smoothing (for reclass or weighted-sum)" },
                    "classes": { "type": "integer", "description": "Optional number of classes (for weighted-sum or index)" },
                    "polygon_out": { "type": "string", "description": "Optional classified polygon output path (for weighted-sum or index)" },
                    "field": { "type": "string", "description": "Value field to interpolate (for interpolate), output field name (for extract-points), or numeric polygon attribute (for rasterize)" },
                    "method": { "type": "string", "enum": ["idw", "spline", "kriging"], "description": "Interpolation method (for interpolate)" },
                    "cell_size": { "type": "number", "description": "Output cell size in map units (for interpolate)" },
                    "mask": { "type": "string", "description": "Optional polygon mask/AOI (for interpolate)" },
                    "index_type": { "type": "string", "enum": ["ndvi", "ndwi", "ndbi", "savi", "nbr", "mndwi", "evi", "bsi", "ndre", "vari", "exg", "lst", "ndti", "nsmi", "tss", "ndci", "chla"], "description": "Spectral index (for index). LST is Landsat C2 L2 ST_B10 -> deg C; tss/nsmi and chla/ndci are RELATIVE water-quality indices, not calibrated concentrations" },
                    "band_a": { "type": "string", "description": "Band A raster path e.g. NIR/Green/SWIR1 (for two-band index)" },
                    "band_b": { "type": "string", "description": "Band B raster path e.g. Red/NIR/SWIR2 (for two-band index)" },
                    "multiband": { "type": "string", "description": "Single multi-band sensor stack (for index with evi/bsi/vari/exg/lst/nsmi or any index without separate band files)" },
                    "sensor": { "type": "string", "enum": ["landsat5", "landsat7", "landsat8", "landsat9", "sentinel2", "planetscope", "spot", "sentinel1"], "description": "Sensor of the multi-band stack (for index with multiband, and composite)" },
                    "bands": { "type": "string", "description": "Optional per-role band number overrides e.g. 'red=3,nir=4' (1-based; for index with multiband, and composite)" },
                    "preset": { "type": "string", "enum": ["true-color", "cir", "urban", "agriculture", "land-water", "geology", "sar"], "description": "RGB composite preset (for composite)" },
                    "aoi": { "type": "string", "description": "Optional polygon AOI to clip the composite (for composite)" },
                    "interval": { "type": "number", "description": "Contour elevation interval e.g. 12.5 or 25 (for contour)" },
                    "base": { "type": "number", "description": "Base contour elevation (for contour)" },
                    "index_every": { "type": "integer", "description": "Index contour interval count (default 4 per BIG RBI, for contour)" },
                    "reference": { "type": "string", "description": "Reference raster path defining CRS, pixel size, snap grid, and extent (for align, distance, density, rasterize)" },
                    "max_distance": { "type": "number", "description": "Cells farther than this many metres are NoData (for distance)" },
                    "radius": { "type": "number", "description": "Kernel search radius in metres, required (for density)" },
                    "kernel": { "type": "string", "enum": ["quartic"], "description": "Kernel function, required; ArcGIS Pro offers quartic only (for density)" },
                    "population_field": { "type": "string", "description": "Numeric field counting each feature that many times (for density)" },
                    "area_unit": { "type": "string", "enum": ["km2", "ha"], "description": "Area unit of the density (default km2, for density)" },
                    "resampling": { "type": "string", "enum": ["BILINEAR", "NEAREST", "CUBIC"], "description": "Resampling method (for align)" },
                    "points": { "type": "string", "description": "Input point shapefile or .gdb feature class (for extract-points)" },
                    "raster": { "type": "string", "description": "Input raster file to sample (for extract-points)" },
                    "tpi_radius": { "type": "integer", "description": "Circular focal radius in cells for TPI (default: 3, for morphometry)" },
                    "gcp": { "type": "string", "description": "GCP file path (.points QGIS or CSV, for georef)" },
                    "epsg": { "type": "integer", "description": "Target EPSG code (for georef)" },
                    "order": { "type": "integer", "description": "Polynomial warp order 1-3 (for georef)" },
                    "report": { "type": "string", "description": "Optional RMSE report output path (.json or .md, for georef)" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files" }
                },
                "required": ["action", "out"]
            }
        },
        {
            "name": "geokit_hazard",
            "description": "Hazard maps from regulation presets on ArcGIS Pro. landslide: Permen PU No. 22/PRT/M/2007; the preset gives the weights of the 7 natural physical (fisik_alami, p. 25) and 7 human activity (aktivitas_manusia, p. 26) indicators and the class bounds Rendah 1.00-1.69 / Sedang 1.70-2.39 / Tinggi 2.40-3.00; the config gives grid, zone_type A|B|C and one [[indicator]] per indicator (aspect, name, raster or polygon+field, scores of 1, 2 or 3, score_source). Writes score and class rasters with area per class for each aspect and the combination ((physical + human) / 2) under out. physical_only assesses the natural physical aspect alone and the report marks it incomplete under the regulation (p. 36).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["landslide"] },
                    "config": { "type": "string", "description": "Landslide config .toml" },
                    "out": { "type": "string", "description": "Output folder" },
                    "physical_only": { "type": "boolean", "description": "Natural physical aspect only; marked incomplete under Permen PU 22/2007 p. 36" },
                    "zones": { "type": "string", "description": "Optional zone polygons (e.g. villages) for area per class per zone" },
                    "zone_field": { "type": "string", "description": "Field of zones naming each zone" },
                    "inventory": { "type": "string", "description": "Optional landslide inventory (points or polygons, same CRS): validates the combined class map (physical with physical_only), events expected in Tinggi; reports validate.md/.csv/.json in out" },
                    "inventory_use": { "type": "string", "enum": ["none", "fitted"], "description": "Required with inventory: 'none' = events not used to build the map (prediction-rate), 'fitted' = used (success-rate)" },
                    "inventory_where": { "type": "string", "description": "Optional SQL filter on the inventory" },
                    "inventory_mode": { "type": "string", "enum": ["area", "centroid"], "description": "Polygon inventory: event area per class (default) or one event per centroid" },
                    "id_field": { "type": "string", "description": "Optional event id field" },
                    "live": { "type": "boolean", "description": "Also add the combined (or physical) class and score rasters to the running ArcGIS Pro through the live bridge" },
                    "map": { "type": "string", "description": "With live: target ArcGIS Pro map (default: active map)" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files" }
                },
                "required": ["action", "config", "out"]
            }
        },
        {
            "name": "geokit_insar",
            "description": "InSAR post-processing on ArcGIS Pro. los-to-vertical: vertical = sign x scale x LOS / cos(incidence), positive up, on the LOS grid; los_positive (toward|away) is required because products differ; incidence from a degree raster, one angle (incidence_deg) or a HyP3 lv_theta raster (radians from horizontal); assumes vertical-only motion. validate-points: median of a window of cells around each reference point (GNSS, levelling, published rates) beside its reference value -> CSV, with bias, MAE, RMSE and Pearson r of raster - reference.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["los-to-vertical", "validate-points"] },
                    "input": { "type": "string", "description": "LOS raster (los-to-vertical) or raster to check (validate-points)" },
                    "out": { "type": "string", "description": "Output .tif (los-to-vertical) or .csv (validate-points)" },
                    "los_positive": { "type": "string", "enum": ["toward", "away"], "description": "los-to-vertical: input sign convention, toward = motion toward the satellite is positive (MintPy, HyP3 los_disp)" },
                    "incidence": { "type": "string", "description": "los-to-vertical: incidence angle raster in degrees" },
                    "incidence_deg": { "type": "number", "description": "los-to-vertical: one incidence angle in degrees for the scene" },
                    "lv_theta": { "type": "string", "description": "los-to-vertical: HyP3 lv_theta raster (radians from horizontal)" },
                    "scale": { "type": "number", "description": "los-to-vertical: multiply the result, e.g. 1000 for m to mm (default 1)" },
                    "points": { "type": "string", "description": "validate-points: reference points .shp or feature class" },
                    "ref_field": { "type": "string", "description": "validate-points: numeric field with the reference value in the raster's unit and sign" },
                    "id_field": { "type": "string", "description": "validate-points: optional point name field" },
                    "window": { "type": "integer", "description": "validate-points: odd window size in cells (default 3)" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files" }
                },
                "required": ["action", "input", "out"]
            }
        },
        {
            "name": "geokit_coastal",
            "description": "Coastal analysis, 100% native Rust (no ArcGIS). action shoreline: multi-date shoreline change after USGS DSAS - transects cast perpendicular to an onshore baseline, crossings with 2+ dated shorelines, and per-transect SCE, NSM, EPR (+uncertainty), LRR/LCI/LR2, WLR/WCI/WR2 with an Abrasi/Stabil/Akresi class. Inputs must be polylines in a projected CRS in metres (.shp with .prj, or .geojson with a UTM/TM-3 crs). Writes transects_stats.shp/.geojson, intersections.geojson and shoreline_summary.csv/.md to out.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["shoreline"] },
                    "baseline": { "type": "string", "description": "Onshore baseline polyline path (.shp/.geojson)" },
                    "shorelines": { "type": "string", "description": "Dated shorelines 'file:YYYY-MM-DD[:uncertainty_m],...' (or use shorelines_dir)" },
                    "shorelines_dir": { "type": "string", "description": "Folder of shoreline files whose lines carry a date attribute (date_field)" },
                    "date_field": { "type": "string", "description": "Date attribute for shorelines_dir (default DATE)" },
                    "unc_field": { "type": "string", "description": "Optional uncertainty attribute (m) for shorelines_dir" },
                    "spacing_m": { "type": "number", "description": "Transect spacing along the baseline (m)" },
                    "length_m": { "type": "number", "description": "Transect length (m)" },
                    "cast_side": { "type": "string", "enum": ["right", "left", "both"], "description": "Side of the baseline (vertex order) to cast to (default right)" },
                    "intersect_rule": { "type": "string", "enum": ["closest", "farthest"], "description": "Crossing to use when a shoreline crosses a transect twice (default closest)" },
                    "confidence": { "type": "number", "description": "Confidence level in percent (default 95)" },
                    "default_unc_m": { "type": "number", "description": "Uncertainty (m) for shorelines without one (default 10)" },
                    "out": { "type": "string", "description": "Output folder" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files" }
                },
                "required": ["action", "baseline", "spacing_m", "length_m", "out"]
            }
        },
        {
            "name": "geokit_hydro",
            "description": "Run automated DEM watershed (DAS) delineation, basin extraction, or coastal/rob bathtub flood inundation in which only water joined to the sea floods the land (flood-inundation) via ArcGIS Pro or ArcMap 10.x Spatial Analyst, or a native monthly catchment water balance and discharge (water-balance: F.J. Mock 1973 or Thornthwaite-Mather 1957, from a monthly CSV, no ArcGIS needed), or SCS Curve Number runoff (cn: NEH-630 Ch.10 / TR-55; native for land-cover polygons or a class table, ArcGIS Pro for a land-cover raster with hsg_layer, writing cn.tif and q_mm.tif to raster_out), or USLE soil loss (usle: Permenhut P.32/2009: A = R*K*LS*C*P, erosion class, erosion hazard TBE, sediment yield per sub-catchment with sdr; native per land unit, or per cell on ArcGIS Pro with dem or ls, writing usle_a_ton_ha_yr.tif, erosion_class.tif, tbe_class.tif and ls.tif to raster_out), or areal rainfall of a catchment from station records (rainfall: Thiessen weights from grid points, NWS II.6-CALB-MAP; optional NWS quadrant estimate of missing values, each one flagged; native), MUSLE sediment yield per storm event (musle: Williams 1975, SI form as in SWAT; native), or design rainfall by SNI 2415:2016 (design-storm: six distributions fitted with Chi-Square and K-S tests, the chosen one gives R24 per return period and Mononobe intensities; native), or a synthetic unit hydrograph for 1 mm by SNI 2415:2016 (unit-hydrograph: scs, nakayasu, snyder, itb1, itb2 with a volume check that fails by default; optional flood hydrograph from an effective-rain hyetograph; native), or open-channel capacity (channel: Manning/Strickler by KP-03 2013 and Permen PU 12/2014, single or compound section, mixed roughness, Froude class, freeboard, normal depth of a design discharge, rating curve with the non-monotonic check; native). delineate/basin need dem and out; flood-inundation needs dem, out and sea; water-balance needs input and method; cn needs input and rain_mm plus cn_field or lulc_field+hsg_field with preset and/or lookup; rainfall needs input (CSV: date column + one column per station ID), stations, id_field, catchment and cell; musle needs area_ha, k, k_unit, ls, c, p and input or q_mm+qp; design-storm needs input (CSV of annual maximum daily rainfall), distribution, alpha and return_periods; unit-hydrograph needs uh_method, area_km2, dt_h and the method flags (scs: scs_shape, tc_h; nakayasu: river_km, runoff_c, t03_alpha, tb_ratio; snyder: river_km, lc_km, ct, cp, snyder_n, tb_ratio; itb1/itb2: river_km, ct, cp, lag, tb_ratio, optional shape_alpha, shape_beta); channel needs channel_shape, slope, depth_m, the section (width_m or economic; side_slope) and the roughness (manning_n, strickler_k, or n_bed + n_bank); usle needs input, k_field, ls_field, c_field, p_field and one of r_field, r, or r_csv+r_method; raster usle needs dem+slope_length, dem+ls_method (moore-burch|desmet-govers, LS from flow accumulation) or ls, k, c, p and r or r_csv+r_method instead of input (k, c, p, solum, r, slope_length: a number, a raster, or polygons with the matching *_field) (out optional for the native actions; they are read-only without out and raster_out).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["delineate", "basin", "flood-inundation", "water-balance", "cn", "usle", "rainfall", "musle", "design-storm", "unit-hydrograph", "channel"] },
                    "dem": { "type": "string", "description": "Input DEM raster path (required for delineate, basin, flood-inundation)" },
                    "out": { "type": "string", "description": "Output directory (required for delineate, basin, flood-inundation). For water-balance and cn: optional .csv/.md/.json report or folder" },
                    "input": { "type": "string", "description": "Monthly CSV with MONTH or DATE, P_MM, PET_MM, RAIN_DAYS (Mock), optional DAYS_IN_MONTH (for water-balance). For cn: polygon .shp/.geojson in a projected metric CRS, .csv with an area column in hectares, or an integer land-cover raster .tif/.img (ArcGIS Pro, needs hsg_layer)" },
                    "hsg_layer": { "type": "string", "description": "Raster cn: soil groups as an integer raster or polygons (polygons need hsg_field)" },
                    "raster_out": { "type": "string", "description": "Raster cn: folder for cn.tif and q_mm.tif. Raster usle: folder for the USLE rasters" },
                    "distribution": { "type": "string", "enum": ["normal", "log-normal-2", "log-normal-3", "gumbel", "pearson-iii", "log-pearson-iii"], "description": "design-storm: distribution for the design rainfall, required (all six are fitted and tested)" },
                    "alpha": { "type": "number", "enum": [0.2, 0.1, 0.05, 0.01], "description": "design-storm: significance level of Chi-Square and K-S, required (SNI 2415 Tabel 1)" },
                    "return_periods": { "type": "string", "description": "design-storm: return periods in years, comma separated, e.g. 2,5,10,25,50,100 (required)" },
                    "durations_h": { "type": "string", "description": "design-storm: durations in hours for Mononobe intensities, comma separated (optional)" },
                    "col_year": { "type": "string", "description": "design-storm CSV: year column (default YEAR)" },
                    "col_value": { "type": "string", "description": "design-storm CSV: annual maximum daily rainfall column in mm (default RMAX_MM)" },
                    "uh_method": { "type": "string", "enum": ["scs", "nakayasu", "snyder", "itb1", "itb2"], "description": "unit-hydrograph: method, required" },
                    "dt_h": { "type": "number", "description": "unit-hydrograph: time step in hours, also the unit rain duration of scs, snyder and itb (required)" },
                    "scs_shape": { "type": "string", "enum": ["table13", "triangular"], "description": "unit-hydrograph scs: Tabel 13 curve or triangle (required for scs)" },
                    "tc_h": { "type": "number", "description": "unit-hydrograph scs: time of concentration in hours" },
                    "river_km": { "type": "number", "description": "unit-hydrograph nakayasu, snyder, itb: main river length L in km" },
                    "lc_km": { "type": "number", "description": "unit-hydrograph snyder: river length from centroid to outlet Lc in km" },
                    "ct": { "type": "number", "description": "unit-hydrograph snyder, itb: time coefficient Ct" },
                    "cp": { "type": "number", "description": "unit-hydrograph snyder, itb: peak coefficient Cp" },
                    "snyder_n": { "type": "number", "description": "unit-hydrograph snyder: exponent n of tp = Ct (L Lc)^n" },
                    "runoff_c": { "type": "number", "description": "unit-hydrograph nakayasu: runoff coefficient C (1 when the hyetograph holds effective rain)" },
                    "t03_alpha": { "type": "number", "description": "unit-hydrograph nakayasu: alpha of T0.3 = alpha Tg (user choice, not in SNI)" },
                    "lag": { "type": "string", "enum": ["snyder", "nakayasu"], "description": "unit-hydrograph itb1/itb2: lag formula (required)" },
                    "shape_alpha": { "type": "number", "description": "unit-hydrograph itb: shape alpha (default Tabel LB.1)" },
                    "shape_beta": { "type": "number", "description": "unit-hydrograph itb2: shape beta (default Tabel LB.1)" },
                    "tb_ratio": { "type": "number", "description": "unit-hydrograph nakayasu, snyder, itb: base time as a multiple of Tp (SNI B6: 10-20)" },
                    "normalize_volume": { "type": "boolean", "description": "unit-hydrograph: scale the ordinates to exactly 1 mm x A" },
                    "hyetograph": { "type": "string", "description": "unit-hydrograph: CSV of effective rain per step in mm (column P_EFF_MM or col_rain), adds the flood hydrograph" },
                    "baseflow_m3s": { "type": "number", "description": "unit-hydrograph with hyetograph: baseflow in m3/s (default 0)" },
                    "channel_shape": { "type": "string", "enum": ["rectangular", "trapezoid", "triangle"], "description": "channel: cross-section shape (required)" },
                    "slope": { "type": "number", "description": "channel: bed slope in m/m (required)" },
                    "depth_m": { "type": "number", "description": "channel: water depth in m for the capacity (required)" },
                    "width_m": { "type": "number", "description": "channel: bottom width in m (rectangular, trapezoid)" },
                    "economic": { "type": "boolean", "description": "channel rectangular: economic section B = 2 h instead of width_m" },
                    "side_slope": { "type": "number", "description": "channel: side slope m, 1 V : m H (trapezoid, triangle)" },
                    "manning_n": { "type": "number", "description": "channel: Manning n of the main channel" },
                    "strickler_k": { "type": "number", "description": "channel: Strickler k of the main channel (n = 1/k)" },
                    "n_bed": { "type": "number", "description": "channel: Manning n of the bed, with n_bank (KP-03 Pers. 4-3)" },
                    "n_bank": { "type": "number", "description": "channel: Manning n of the banks, with n_bed" },
                    "floodplain_width": { "type": "number", "description": "channel compound: total floodplain width of both sides in m (with bank_height, n_fp)" },
                    "bank_height": { "type": "number", "description": "channel compound: main channel depth up to the floodplain in m" },
                    "n_fp": { "type": "number", "description": "channel compound: Manning n of the floodplains" },
                    "design_q_m3s": { "type": "number", "description": "channel: design discharge in m3/s (capacity check, normal depth)" },
                    "lining": { "type": "string", "enum": ["earth", "lined"], "description": "channel: freeboard table, KP-03 Tabel 3-5 (earth) or 4-4 (lined)" },
                    "v_min": { "type": "number", "description": "channel: minimum velocity to check in m/s" },
                    "v_max": { "type": "number", "description": "channel: maximum velocity to check in m/s" },
                    "h_range": { "type": "string", "description": "channel: rating curve depths min:max:step in m" },
                    "strict": { "type": "boolean", "description": "channel: fail when the rating curve falls with depth" },
                    "q_mm": { "type": "number", "description": "musle, one event: runoff depth Q in mm over the catchment (e.g. from cn)" },
                    "qp": { "type": "number", "description": "musle, one event: peak discharge qp in m3/s of the same event" },
                    "area_ha": { "type": "number", "description": "musle: catchment area in ha" },
                    "k_unit": { "type": "string", "enum": ["us", "si"], "description": "musle: unit of k, required (us as in Williams' equation; si t ha h/(ha MJ mm) is divided by 0.1317)" },
                    "col_id": { "type": "string", "description": "musle events CSV: event column (default EVENT)" },
                    "col_q": { "type": "string", "description": "musle events CSV: Q column in mm (default Q_MM)" },
                    "col_qp": { "type": "string", "description": "musle events CSV: qp column in m3/s (default QP_M3S)" },
                    "rain_mm": { "type": "number", "description": "Design storm rainfall depth P in mm (required for cn)" },
                    "cn_field": { "type": "string", "description": "Attribute holding CN (ARC II) (for cn; instead of lulc_field+hsg_field)" },
                    "lulc_field": { "type": "string", "description": "Land-cover class attribute (for cn; for a raster, its attribute-table field with class names, default the pixel value)" },
                    "hsg_field": { "type": "string", "description": "Hydrologic soil group attribute A/B/C/D or A/D, B/D, C/D (for cn)" },
                    "preset": { "type": "string", "enum": ["klhk-tr55"], "description": "Built-in KLHK class-to-CN table, a GeoKit draft assumption (for cn). Mangrove and swamp forest/shrub have no default and need lookup" },
                    "lookup": { "type": "string", "description": "CSV class,a,b,c,d[,source] with CN per HSG; overrides the preset (for cn)" },
                    "dual_hsg": { "type": "string", "enum": ["drained", "undrained"], "description": "How to read dual soil groups; required when they occur (for cn)" },
                    "arc": { "type": "integer", "enum": [1, 2, 3], "description": "Antecedent runoff condition (default 2, for cn)" },
                    "ia_ratio": { "type": "number", "description": "Initial abstraction ratio Ia/S (default 0.2, for cn)" },
                    "area_field": { "type": "string", "description": "CSV input area column in hectares (default AREA_HA, for cn and usle)" },
                    "r_field": { "type": "string", "description": "Attribute with rainfall erosivity R (for usle; raster usle: numeric field of the r polygons)" },
                    "r": { "type": ["number", "string"], "description": "One R value for all units (for usle; raster usle: a number, a raster, or polygons with r_field)" },
                    "ls": { "type": ["number", "string"], "description": "Raster usle: ready LS raster; sets the grid. musle: catchment LS (number)" },
                    "slope_length": { "type": ["number", "string"], "description": "Raster usle with dem: slope length L in m as a number, a raster, or polygons with slope_length_field" },
                    "slope_length_field": { "type": "string", "description": "Raster usle: numeric field of the slope_length polygons" },
                    "ls_method": { "type": "string", "enum": ["p32", "moore-burch", "desmet-govers"], "description": "Raster usle with dem: LS by P.32/2009 with slope_length (default), or from D8 flow accumulation by Moore & Burch (1986) or Desmet & Govers (1996) (the other flow method is reported for comparison)" },
                    "ls_m": { "type": "number", "description": "Raster usle, ls_method moore-burch: exponent m (default 0.4)" },
                    "ls_n": { "type": "number", "description": "Raster usle, ls_method moore-burch: exponent n (default 1.3)" },
                    "rill_ratio": { "type": "string", "enum": ["low", "moderate", "high"], "description": "Raster usle, ls_method desmet-govers: rill to interrill ratio for McCool m (default moderate)" },
                    "max_slope_length": { "type": "number", "description": "Raster usle, flow ls_method: cap of the upstream flow length in m (e.g. 304.8, RUSLE2); default no cap" },
                    "no_fill": { "type": "boolean", "description": "Raster usle, flow ls_method: route the DEM without filling sinks (closed basins, lake catchments); default false" },
                    "k": { "type": ["number", "string"], "description": "Raster usle: K as a number, a raster, or polygons with k_field. musle: catchment K (number, unit in k_unit)" },
                    "c": { "type": ["number", "string"], "description": "Raster usle: C 0-1 as a number, a raster, or polygons with c_field. musle: catchment C (number)" },
                    "p": { "type": ["number", "string"], "description": "Raster usle: P 0-1 as a number, a raster, or polygons with p_field. musle: catchment P (number)" },
                    "solum": { "type": ["number", "string"], "description": "Raster usle: soil depth in cm as a number, a raster, or polygons with solum_field; gives TBE" },
                    "subbasins": { "type": "string", "description": "Raster usle: sub-catchment polygons, named by subbasin_field" },
                    "t": { "type": ["number", "string"], "description": "Raster usle: tolerated erosion T t/ha/yr (P.61/2014 Tabel 4) as a number, a raster, or polygons with t_field; gives the erosion index IE = A/T, classes Sangat rendah-Sangat tinggi" },
                    "t_field": { "type": "string", "description": "Raster usle: numeric field of the t polygons" },
                    "soil_depth": { "type": ["number", "string"], "description": "Raster usle: soil thickness cm as a number, a raster, or polygons with soil_depth_field; checks t against P.61/2014 Tabel 4" },
                    "soil_depth_field": { "type": "string", "description": "Raster usle: numeric field of the soil_depth polygons" },
                    "r_csv": { "type": "string", "description": "CSV of 12 long-term mean months MONTH, RAIN_CM (+ RAIN_DAYS, MAXP_CM for bols); R summed over the year (for usle, with r_method)" },
                    "r_method": { "type": "string", "enum": ["bols", "lenvain"], "description": "Monthly R formula for r_csv (for usle)" },
                    "k_field": { "type": "string", "description": "Soil erodibility K attribute (for usle)" },
                    "ls_field": { "type": "string", "description": "Slope length and steepness LS attribute (for usle)" },
                    "c_field": { "type": "string", "description": "Cover management C attribute 0-1 (for usle)" },
                    "p_field": { "type": "string", "description": "Conservation practice P attribute 0-1 (for usle)" },
                    "solum_field": { "type": "string", "description": "Soil depth attribute in cm; gives the erosion hazard class TBE (for usle)" },
                    "subbasin_field": { "type": "string", "description": "Sub-catchment attribute for sediment yield (for usle; default all units as one)" },
                    "id_field": { "type": "string", "description": "Unit id attribute for the report (for usle)" },
                    "sdr": { "type": "string", "enum": ["vanoni", "boyce", "usda"], "description": "Sediment delivery ratio formula; no sediment yield without it (for usle)" },
                    "bulk_density": { "type": "number", "description": "Soil bulk density g/cm3 for soil loss in mm/yr (default 1.2, for usle with sdr)" },
                    "method": { "type": "string", "enum": ["mock", "thornthwaite"], "description": "Water-balance method (for water-balance)" },
                    "stations": { "type": "string", "description": "Rain gauge points .shp/.geojson in the catchment's projected metric CRS (for rainfall)" },
                    "catchment": { "type": "string", "description": "Catchment polygon .shp/.geojson in a projected metric CRS (for rainfall)" },
                    "cell": { "type": "number", "description": "Grid spacing in m for the Thiessen grid-point weights; no default (for rainfall)" },
                    "fill": { "type": "string", "enum": ["nws-quadrant"], "description": "Estimate missing station values, each flagged in the report; without it a row with a missing station has no areal value (for rainfall)" },
                    "characteristic_field": { "type": "string", "description": "Station characteristic attribute; scales each estimate by N_target/N_i (for rainfall with fill)" },
                    "na": { "type": "string", "description": "Comma-separated cell values that mean missing, besides empty cells (for rainfall)" },
                    "col_date": { "type": "string", "description": "Date column of the CSV (default DATE, for rainfall)" },
                    "area_km2": { "type": "number", "description": "Catchment area in km2 (required for water-balance method mock and for unit-hydrograph)" },
                    "m_pct": { "type": "number", "description": "Mock exposed surface m in percent 0-100 (default 30; calibrate)" },
                    "smc": { "type": "number", "description": "Mock soil moisture capacity SMC in mm (default 200; calibrate)" },
                    "infiltration": { "type": "number", "description": "Mock infiltration coefficient i 0-1 (default 0.4; calibrate)" },
                    "recession": { "type": "number", "description": "Mock groundwater recession factor k 0-1 (default 0.6; calibrate)" },
                    "sm_init": { "type": "number", "description": "Mock initial soil moisture in mm (default = SMC)" },
                    "v_init": { "type": "number", "description": "Mock initial groundwater storage in mm (default 100)" },
                    "whc": { "type": "number", "description": "Thornthwaite water holding capacity WHC in mm (default 150)" },
                    "st_init": { "type": "number", "description": "Thornthwaite initial soil moisture storage in mm (default = WHC)" },
                    "col_month": { "type": "string", "description": "Month label column (default MONTH, falls back to DATE)" },
                    "col_rain": { "type": "string", "description": "Rainfall column (water-balance default P_MM; unit-hydrograph hyetograph default P_EFF_MM)" },
                    "col_pet": { "type": "string", "description": "PET column (default PET_MM)" },
                    "col_days": { "type": "string", "description": "Rain days column (default RAIN_DAYS)" },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap"] },
                    "threshold": { "type": "integer", "description": "Stream accumulation threshold (for delineate)" },
                    "pour_point": { "type": "string", "description": "Optional outlet point shapefile (for delineate)" },
                    "levels": { "type": "string", "description": "Comma-separated water-level scenarios in meters e.g. '0.5,1.0,1.5' (for flood-inundation)" },
                    "aoi": { "type": "string", "description": "Optional AOI polygon to mask inundation extent (for flood-inundation); raster usle: compute only inside these polygons" },
                    "sea": { "type": "string", "description": "Sea polygon, shoreline or water points (required for flood-inundation): only land joined to it (8 neighbours) floods" },
                    "polygons": { "type": "boolean", "description": "Export dissolved flood polygons with AREA_HA (default: true, for flood-inundation)" },
                    "table": { "type": "string", "description": "Optional summary report path (.md/.csv/.json, for flood-inundation)" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "geokit_live",
            "description": "Control an open ArcMap 10.1-10.8 OR ArcGIS Pro 2.x/3.x window in real time via the GeoKit Live-UI TCP bridge. Supports full ArcToolbox discovery (tools/tool-usage) and execution (run-gp with auto extension checkout), plus live cartography (add, add-manifest layer trees, group, remove, visible, zoom, select, clear-selection, layer-info, definition-query, symbology, style, rename, order, layout, labels, export, atlas batch map series per region/feature, save, install-addin, install-pro-bridge). ArcGIS Pro only: create-map (optional crs WKID), map-crs (set a map's coordinate system), create-layout (page + one map frame), activate a map/layout view, and `map` / `layout` to target a map or layout by name instead of the active one. ArcGIS Pro only: model-info / model-run list and run the ModelBuilder models and script tools of a toolbox (toolbox path in `path`, tool name in `tool`, named `params`; outputs are added to the map). Over MCP a toolbox must be listed in GEOKIT_MCP_TRUSTED_TOOLBOXES.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "ping",
                            "layers",
                            "layer-info",
                            "add",
                            "remove",
                            "visible",
                            "definition-query",
                            "symbology",
                            "style",
                            "rename",
                            "order",
                            "group",
                            "add-manifest",
                            "layout",
                            "labels",
                            "zoom",
                            "select",
                            "clear-selection",
                            "export",
                            "atlas",
                            "save",
                            "tools",
                            "tool-usage",
                            "run-gp",
                            "install-addin",
                            "install-pro-bridge",
                            "create-map",
                            "map-crs",
                            "create-layout",
                            "activate"
                        , "model-info", "model-run"]
                    },
                    "path": { "type": "string", "description": "Dataset path or folder (for add), the .json/.toml layer-tree manifest (for add-manifest), or the .atbx/.tbx/.pyt toolbox (for model-info, model-run)" },
                    "map": { "type": "string", "description": "ArcGIS Pro: exact map name to work on instead of the active map (any action; create-layout puts it in the new map frame)" },
                    "layout": { "type": "string", "description": "ArcGIS Pro: exact layout name for atlas, layout and export instead of the active layout" },
                    "activate": { "type": "boolean", "description": "Open the new map or layout view (for create-map, create-layout)" },
                    "crs": { "type": "integer", "description": "ArcGIS Pro: EPSG/Esri WKID of the map's coordinate system, e.g. 32748 for UTM 48S (for map-crs, required; for create-map, optional)" },
                    "orientation": { "type": "string", "enum": ["landscape", "portrait", "auto"], "description": "Page orientation for create-layout and the perkabig layout (default landscape; perkabig portrait and auto are ArcGIS Pro only; auto takes the orientation that shows the map at the larger scale)" },
                    "margin_mm": { "type": "number", "description": "Page margin around the map frame in mm (for create-layout, default 10)" },
                    "group": { "type": "string", "description": "Group layer path, nested with '/' e.g. '02 Turunan/Indeks Satelit' (for group; for add puts the new layer in it). Created if missing in ArcGIS Pro; ArcMap needs it to exist" },
                    "layers": { "type": "array", "items": { "type": "string" }, "description": "Exact TOC layer names to move into the group (for group)" },
                    "layer": { "type": "string", "description": "Layer name in ArcMap TOC" },
                    "show": { "type": "boolean", "description": "True/false toggle (for visible or labels)" },
                    "field": { "type": "string", "description": "Field name e.g. KELAS_RWN or NAMOBJ (for style or labels; omit for single-symbol or raster)" },
                    "mode": { "type": "string", "enum": ["auto", "unique", "graduated", "single", "stretch", "raster"], "description": "Renderer mode (for style; 'stretch' requires min and max)" },
                    "preset": { "type": "string", "description": "Palette or single-symbol preset (for style): hazard, hazard5, hazard-pastel, viridis, blue, earth, terrain, gray, category, klhk, stream, road, boundary, point, or colorbrewer-<scheme> (ColorBrewer 2.0, e.g. colorbrewer-ylorrd, colorbrewer-blues, colorbrewer-set2; graduated and unique modes)" },
                    "colors": { "type": "string", "description": "Custom comma-separated hex color stops e.g. '#2E7D32,#FFF176,#D32F2F' (for style)" },
                    "color": { "type": "string", "description": "Single hex color e.g. '#0288D1' (for single/stream/road/boundary/point)" },
                    "classes_count": { "type": "integer", "description": "Number of numeric classes for graduated mode (default: 5)" },
                    "break_method": { "type": "string", "enum": ["quantile", "equal", "jenks"], "description": "Break method for graduated mode (quantile, equal, or jenks Natural Breaks)" },
                    "outline_color": { "type": "string", "description": "Outline hex color e.g. '#37474F'" },
                    "outline_width": { "type": "number", "description": "Outline width in pt (0.0 = borderless)" },
                    "outline_style": { "type": "string", "enum": ["solid", "dash", "dot", "dashdot", "admin-kab", "admin-kec", "admin-desa"], "description": "True CartographicLineSymbol dash or BIG admin boundary pattern" },
                    "name": { "type": "string", "description": "New clean TOC/legend display name (for rename); name of the new map/layout (for create-map, create-layout) or of the map/layout to open (for activate)" },
                    "padding": { "type": "number", "description": "Zoom extent padding ratio e.g. 0.12 (for zoom)" },
                    "scale": { "type": "string", "description": "Target scale or 'auto' to snap to standard scale (for zoom); for the rbi layout 10000, 25000, 50000 or 250000 (SNI 6502), for klhk 25000, 50000, 100000 or 250000 (Perdirjen PKTL P.6/2017)" },
                    "halo": { "type": "boolean", "description": "White halo around labels (for labels, default: true)" },
                    "font_size": { "type": "number", "description": "Label font size in pt (for labels)" },
                    "template": { "type": "string", "enum": ["perkabig", "rbi", "klhk", "geologi", "esri", "figure"], "description": "Layout generator (for layout): perkabig (PerKaBIG No. 3/2016 7-section layout), rbi (SNI 6502 Lampiran D, needs scale), klhk (Perdirjen PKTL P.6/2017 Tabel 3, needs scale), geologi (SNI 13-4691-1998 Gambar 7, portrait, needs scale), esri (a template imported from the user's own ArcGIS Pro installation, named by esri_name) or figure (a journal figure sized by journal and col/width_mm); rbi, klhk, geologi, esri and figure are ArcGIS Pro only" },
                    "journal": { "type": "string", "enum": ["elsevier", "nature", "springer", "iop", "wiley", "mdpi", "tf", "forum-geografi", "ijg", "mgi", "jil", "jgsm"], "description": "figure: journal whose figure rules apply" },
                    "col": { "type": "string", "enum": ["single", "1.5", "double"], "description": "figure: column width from the journal catalog" },
                    "width_mm": { "type": "number", "description": "figure: page width in mm; required for journals the catalog gives no column width (tf, mdpi, forum-geografi, ijg, mgi, jil)" },
                    "height_mm": { "type": "number", "description": "figure: page height in mm (default: from the map shape; checked against the journal maximum)" },
                    "artwork": { "type": "string", "enum": ["halftone", "combination", "line"], "description": "figure with out: artwork type, picks the journal's minimum DPI; required with out" },
                    "font_pt": { "type": "number", "description": "figure: text size in pt (default: the journal minimum; required when the catalog gives none)" },
                    "panel": { "type": "string", "description": "figure: panel label in the journal's form, e.g. a (Nature) or (a) (IOP)" },
                    "legend": { "type": "boolean", "description": "figure: add a legend in the bottom right corner of the map" },
                    "unit_layer": { "type": "string", "description": "geologi: map layer of the geological units, listed under item 5 (Uraian satuan); the other layers go to item 6" },
                    "section_image": { "type": "string", "description": "geologi: the user's own cross-section picture (PNG/JPG) for item 9" },
                    "declination": { "type": "number", "description": "Magnetic declination in degrees, east positive, for the rbi north diagram; omitted means left to fill in by hand" },
                    "contour_interval": { "type": "number", "description": "Contour interval of the user's contour data in metres, printed in the rbi projection block" },
                    "letter_number": { "type": "string", "description": "klhk: letter number and date (maps attached to a letter)" },
                    "area_layer": { "type": "string", "description": "klhk: polygon layer of the map whose area is printed as Luas Areal (computed in UTM)" },
                    "basis": { "type": "string", "description": "klhk: legal basis of the map (Dasar pembuatan peta)" },
                    "signature": { "type": "string", "description": "klhk: signature block text (place and date, position, name)" },
                    "signature_parties": { "type": "boolean", "description": "klhk: add the row for signatures of the parties (Gambar 11, +15 cm)" },
                    "esri_name": { "type": "string", "description": "Esri template for template=esri: .pagx file name without extension, e.g. 'Title Bar A4 Landscape', 'Summary A4 Portrait', 'A3 Landscape'; an unknown name returns the list this ArcGIS Pro has" },
                    "paper": { "type": "string", "enum": ["sni", "a4", "a3", "a2", "a1", "a0"], "description": "Paper size for create-layout and the perkabig layout: a4 (default), a3, a2, a1 or a0 (perkabig a2 is ArcGIS Pro only); for rbi and klhk: sni (default, the size the standard sets) or an A size" },
                    "region": { "type": "string", "description": "Region / study area name (bold header line 3, e.g. 'KABUPATEN KENDAL')" },
                    "sheet_number": { "type": "string", "description": "Optional BIG sheet number in blue (e.g. 'Lembar: 33.24.01.2001')" },
                    "author": { "type": "string", "description": "Map author / publisher / institution name (PerKaBIG Section 5)" },
                    "edition": { "type": "string", "description": "Edition & year text (default: 'Edisi 1 - Tahun 2026')" },
                    "note": { "type": "string", "description": "Footer disclaimer/note text" },
                    "logo": { "type": "string", "description": "Optional PNG logo path for institution block (perkabig: 1.5 cm wide on A1, 3 cm on A0)" },
                    "logo_width_mm": { "type": "number", "description": "perkabig on A2, A3 or A4: logo width in mm, required there with logo" },
                    "inset_layer": { "type": "string", "description": "Optional context polygon shapefile (e.g. Province boundaries) to build an automatic DIAGRAM LOKASI inset map with red extent box" },
                    "inset_petunjuk": { "type": "string", "description": "Optional local context polygon shapefile (e.g. Regency/District boundaries) to build dual official PerKaBIG insets (PETUNJUK LETAK PETA + DIAGRAM LOKASI)" },
                    "grid": { "type": "boolean", "description": "Attach grid/graticule to MapFrame (for perkabig layout)" },
                    "grid_mode": { "type": "string", "enum": ["utm", "dms", "dual"], "description": "Grid mode: utm (black UTM), dms (blue WGS84), or dual (RBI Cetak UTM + blue DMS ticks)" },
                    "north_style": { "type": "string", "enum": ["big", "classic"], "description": "North arrow style: big (official Indonesian PerKaBIG 'U' vector arrow, default) or classic (compass rose)" },
                    "width": { "type": "number", "description": "Line width in pt for polylines" },
                    "size": { "type": "number", "description": "Marker size in pt for points" },
                    "marker": { "type": "string", "enum": ["circle", "square", "diamond", "cross", "x"], "description": "Marker shape for points" },
                    "hollow": { "type": "boolean", "description": "Hollow polygon fill (outline only)" },
                    "transparency": { "type": "integer", "description": "Transparency 0-100 (for style)" },
                    "blend": { "type": "string", "enum": ["normal", "multiply"], "description": "ArcGIS Pro layer blend mode (for style): multiply shows a hillshade below through a coloured raster" },
                    "classes": { "type": "string", "description": "Optional comma-separated ordered class names (for style)" },
                    "min": { "type": "number", "description": "Minimum stretch value for continuous raster symbology (for style --mode stretch/raster)" },
                    "max": { "type": "number", "description": "Maximum stretch value for continuous raster symbology (for style --mode stretch/raster)" },
                    "midpoint": { "type": "number", "description": "Optional midpoint hinge for diverging continuous raster stretch (min < midpoint < max)" },
                    "position": { "type": "string", "enum": ["top", "bottom"], "description": "Layer stack position (for order)" },
                    "view": { "type": "string", "enum": ["layout", "data"], "description": "View mode (for layout)" },
                    "title": { "type": "string", "description": "Layout title text (for layout)" },
                    "subtitle": { "type": "string", "description": "Layout subtitle text (for layout)" },
                    "source": { "type": "string", "description": "Layout source credit text (for layout)" },
                    "zoom_layer": { "type": "string", "description": "Layer name to zoom to (for layout)" },
                    "hide_legend": { "type": "string", "description": "Comma-separated layer names to remove from Layout Legend e.g. 'hillshade,Basemap'" },
                    "lyr": { "type": "string", "description": "Path to .lyr symbology file (for symbology)" },
                    "where": { "type": "string", "description": "SQL WHERE clause (for select or definition-query)" },
                    "out": { "type": "string", "description": "Output file path (for export or save; for layout with template=figure, the exported figure)" },
                    "out_dir": { "type": "string", "description": "Output directory for batch atlas exported maps (for atlas)" },
                    "format": { "type": "string", "enum": ["pdf", "png", "jpg"], "description": "Export format for atlas (default: pdf)" },
                    "dpi": { "type": "integer", "description": "Export DPI (default: 300 print-ready, for export or atlas; for template=figure the journal minimum, and lower is refused)" },
                    "title_prefix": { "type": "string", "description": "Optional map title prefix for atlas pages" },
                    "region_prefix": { "type": "string", "description": "Optional prefix prepended to each atlas page region label e.g. 'KECAMATAN '" },
                    "region_element": { "type": "string", "description": "Optional layout text element name for region label (defaults to PerKaBIG lbl_nama_wilayah)" },
                    "title_element": { "type": "string", "description": "Optional layout text element name for title (defaults to PerKaBIG lbl_judul)" },
                    "isolate": { "type": "boolean", "description": "Filter index layer via definition query per page so only active feature shows (for atlas)" },
                    "only": { "type": "string", "description": "Comma-separated subset of field values to export (for atlas)" },
                    "file_prefix": { "type": "string", "description": "Filename prefix for atlas exports e.g. 'peta_longsor_'" },
                    "limit": { "type": "integer", "description": "Maximum number of atlas pages to export" },
                    "overwrite": { "type": "boolean", "description": "Overwrite existing atlas output files (default: false Safe Mode)" },
                    "pattern": { "type": "string", "description": "Keyword/wildcard filter e.g. 'clip' or '*_sa' (for tools)" },
                    "tool": { "type": "string", "description": "Exact ArcPy tool name e.g. Buffer_analysis or Slope_sa (for tool-usage or run-gp), or the model/tool name in the toolbox (for model-info, model-run)" },
                    "args": { "type": "array", "items": { "type": "string" }, "description": "Positional tool arguments in order (for run-gp)" },
                    "params": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Named model parameters, e.g. {\"Cell_Size\": \"30\"} (for model-run; names from model-info)" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "geokit_toolbox",
            "description": "Generate a ModelBuilder-ready ArcGIS Pro / ArcMap Python Toolbox (.pyt) with GUI parameters (templates: das, batch-prep, blank).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Toolbox name e.g. GeoKit_DAS_Tools" },
                    "out": { "type": "string", "description": "Output .pyt file path" },
                    "template": { "type": "string", "enum": ["das", "batch-prep", "blank"] },
                    "force": { "type": "boolean" }
                },
                "required": ["name", "out"]
            }
        },
        {
            "name": "geokit_pipeline",
            "description": "Create (`init`), execute (`run`), export to an ArcGIS ModelBuilder Python Toolbox (`to-pyt`), or render a methodology flowchart (`graph`: Mermaid .md/.mmd, vector .svg, or interactive .html) from a declarative multi-step pipeline.toml workflow.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["init", "run", "to-pyt", "graph"] },
                    "file": { "type": "string", "description": "Path to pipeline.toml" },
                    "out": { "type": "string", "description": "Output path (.pyt for to-pyt, or .md/.mmd/.svg/.html for graph)" },
                    "name": { "type": "string", "description": "Optional custom Toolbox label (for to-pyt)" },
                    "direction": { "type": "string", "enum": ["TD", "LR"], "description": "Mermaid flowchart direction (for graph, default: TD)" },
                    "title": { "type": "string", "description": "Optional diagram title (for graph)" },
                    "dry_run": { "type": "boolean", "description": "Preview steps without executing (for run)" },
                    "resume": { "type": "boolean", "description": "Resume from last checkpoint state, skipping already-completed steps (for run)" },
                    "force": { "type": "boolean", "description": "Overwrite existing file (for init or to-pyt)" },
                    "overwrite": { "type": "boolean", "description": "Allow overwriting existing output file (for graph or to-pyt)" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "geokit_qa",
            "description": "Run Spatial Quality Assurance (QA) checks on a file, folder, or .gdb: CRS uniformity, invalid geometry (CheckGeometry), required NULL/empty fields, and optional polygon self-overlap detection. With profile (instead of input): audit one layout of an ArcGIS Pro project, read only, against PerKaBIG 3/2016 (perkabig) or a journal's figure rules (figure, with journal); each finding is FAIL, WARN, INFO or PASS with its source.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "File, folder, or .gdb path to inspect (not with profile)" },
                    "profile": { "type": "string", "enum": ["perkabig", "figure"], "description": "Audit a layout of project against a standard instead of checking input data (ArcGIS Pro, read only)" },
                    "project": { "type": "string", "description": "profile: ArcGIS Pro project (.aprx); never saved" },
                    "layout": { "type": "string", "description": "profile: layout name (required when the project has more than one)" },
                    "journal": { "type": "string", "enum": ["elsevier", "nature", "springer", "iop", "wiley", "mdpi", "tf", "forum-geografi", "ijg", "mgi", "jil", "jgsm"], "description": "profile figure: journal whose rules apply" },
                    "accuracy_json": { "type": "string", "description": "profile perkabig: `geokit accuracy` JSON report (with --scale) for the CE90 class and sentence" },
                    "out": { "type": "string", "description": "profile: write the audit to a .md or .json file, or a folder" },
                    "strict": { "type": "boolean", "description": "Fail when any check fails" },
                    "expected_epsg": { "type": "integer", "description": "Expected EPSG code for CRS uniformity check" },
                    "check_nulls": { "type": "string", "description": "Comma-separated required field names to check for NULL/empty values (e.g. 'DESA,KELAS')" },
                    "check_overlaps": { "type": "boolean", "description": "Check for self-overlapping polygons within each polygon layer" },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap"], "description": "Backend engine" }
                },
                "required": []
            }
        },
        {
            "name": "geokit_topo",
            "description": "Run BIG topology checks (`check`: overlaps, interior gaps, slivers, dangles, line crossings, duplicates, invalid geometry) or automated 1-command topology cleanup (`fix`: RepairGeometry + remove duplicates + eliminate slivers).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["check", "fix"] },
                    "input": { "type": "string", "description": "Input polygon/polyline shapefile or .gdb feature class" },
                    "out": { "type": "string", "description": "Output cleaned dataset path (required for fix)" },
                    "out_dir": { "type": "string", "description": "Optional directory to export error shapefiles topo_overlaps.shp / topo_gaps.shp / topo_dangles.shp (for check)" },
                    "min_sliver": { "type": "number", "description": "Minimum sliver polygon area threshold in m2 (default: 100.0)" },
                    "strict": { "type": "boolean", "description": "Exit non-zero if any topology error is found (for check)" },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap"] },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files" }
                },
                "required": ["action", "input"]
            }
        },
        {
            "name": "geokit_report",
            "description": "Generate a clean standalone Markdown (.md), HTML (.html), or JSON (.json) GIS workspace inventory report (works without ArcGIS).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path to report on" },
                    "out": { "type": "string", "description": "Output report file path (.md, .html, or .json)" }
                },
                "required": ["path", "out"]
            }
        },
        {
            "name": "geokit_fetch",
            "description": "Download free public spatial data with zero API keys: OpenStreetMap vectors (osm), 30m SRTM DEM (dem), cloud-filtered Sentinel-2 L2A COGs via Element84 STAC (sentinel), Landsat Collection 2 L2 COGs via Planetary Computer STAC + anonymous SAS (landsat), or 10m ESA WorldCover land cover tiles (worldcover). Supports --aoi, --bbox, --max-cloud, --search-only, and --clip-aoi.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["osm", "dem", "sentinel", "landsat", "worldcover"], "description": "Data source: osm, dem, sentinel, landsat, or worldcover" },
                    "aoi": { "type": "string", "description": "Optional AOI .shp or .geojson file path" },
                    "bbox": { "type": "string", "description": "Optional WGS84 bbox 'min_lon,min_lat,max_lon,max_lat'" },
                    "layers": { "type": "string", "description": "Comma-separated OSM layers: road,river,building,boundary,poi (for osm)" },
                    "start": { "type": "string", "description": "Optional start date YYYY-MM-DD (for sentinel/landsat)" },
                    "end": { "type": "string", "description": "Optional end date YYYY-MM-DD (for sentinel/landsat)" },
                    "max_cloud": { "type": "number", "description": "Maximum cloud cover percentage 0-100 (default: 10, for sentinel/landsat)" },
                    "bands": { "type": "string", "description": "Comma-separated bands e.g. 'blue,green,red,nir,swir16' or 'B02,B03,B04,B08' (for sentinel/landsat)" },
                    "platform": { "type": "string", "description": "Optional Landsat platforms e.g. 'landsat-8,landsat-9' (for landsat)" },
                    "limit": { "type": "integer", "description": "Number of clearest scenes to return/download (default: 1, for sentinel/landsat)" },
                    "search_only": { "type": "boolean", "description": "List matching STAC scenes without downloading rasters (for sentinel/landsat)" },
                    "allow_partial": { "type": "boolean", "description": "Allow incomplete scenes missing some requested bands (default: false; marks partial=true in manifest)" },
                    "year": { "type": "integer", "enum": [2020, 2021], "description": "ESA WorldCover map year: 2021 (default) or 2020 (for worldcover)" },
                    "max_tiles": { "type": "integer", "description": "Maximum tiles allowed per download (for dem/worldcover)" },
                    "clip_aoi": { "type": "boolean", "description": "Auto-mosaic, reproject to AOI UTM zone, and clip strictly to --aoi (uses fast /vsicurl/ COG windowing when GDAL is available)" },
                    "epsg": { "type": "integer", "description": "Optional target EPSG code override when clip_aoi is true (e.g. 32749)" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files (default: false Safe Mode)" },
                    "out": { "type": "string", "description": "Output directory path" }
                },
                "required": ["source", "out"]
            }
        },
        {
            "name": "geokit_webmap",
            "description": "Export one or more .shp/.geojson layers into a single self-contained multi-layer interactive Leaflet HTML webmap with layer switcher checkboxes, basemap switcher, class colors, opacity slider, popups, and area bar chart (zero ArcGIS needed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Single .shp or .geojson path (or use inputs array for multi-layer map)" },
                    "inputs": { "type": "array", "items": { "type": "string" }, "description": "Multiple .shp/.geojson layer paths to overlay with interactive checkbox layer switcher" },
                    "out": { "type": "string", "description": "Output standalone .html path" },
                    "field": { "type": "string", "description": "Optional attribute field to colorize & summarize (e.g. KELAS)" },
                    "preset": { "type": "string", "enum": ["hazard-pastel", "hazard", "viridis", "blue", "category"] },
                    "title": { "type": "string", "description": "Header card title" },
                    "basemap": { "type": "string", "enum": ["satellite", "osm", "light", "topo", "dark"] },
                    "simplify": { "type": "number", "description": "Simplification tolerance in degrees (default: 0.0001)" }
                },
                "required": ["out"]
            }
        },
        {
            "name": "geokit_summary",
            "description": "Compute ready-to-publish class count, total area (ha), and percentage (%) summary tables from any .shp or .geojson into Markdown, CSV, HTML, or JSON (100% native Rust, zero ArcGIS needed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Input .shp or .geojson path" },
                    "group_by": { "type": "string", "description": "Attribute field to group by (e.g. KELAS)" },
                    "area_field": { "type": "string", "description": "Optional numeric area field (auto-detects AREA_HA/LUAS_HA)" },
                    "out": { "type": "string", "description": "Optional export path (.md, .csv, .html, or .json)" }
                },
                "required": ["input", "group_by"]
            }
        },
        {
            "name": "geokit_daemon",
            "description": "Start, inspect, or stop the persistent warm ArcPy worker daemon (imports arcpy ONCE, making all subsequent geokit_gp / geokit_raster / geokit_hydro / geokit_qa calls 5x-15x faster!).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "status", "stop"] },
                    "engine": { "type": "string", "enum": ["auto", "arcgis", "arcmap"], "description": "Backend to warm up (for start)" },
                    "idle_minutes": { "type": "integer", "description": "Auto-shutdown idle minutes (default: 30, 0 = never)" },
                    "target": { "type": "string", "enum": ["all", "arcmap", "arcgis"], "description": "Which daemon to stop (for stop)" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "geokit_accuracy",
            "description": "Scientific map accuracy assessment (100% Native Rust, no ArcGIS required): generate Stratified Random validation samples (.shp/.kml/.geojson/.csv) OR compute Confusion Matrix + Kappa + F1, continuous RMSE/MAE/Bias/R2/BIG LE90/CE90 with the PerBIG 6/2018 accuracy class for a map scale, and ROC-AUC + Youden's J.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["sample", "matrix", "rmse", "roc"] },
                    "input": { "type": "string", "description": "Input polygon shapefile/GeoJSON (sample) or validation table (.csv, .shp, .dbf, .geojson)" },
                    "out": { "type": "string", "description": "Output directory/prefix (for sample) or optional report path (.md, .csv, .html, .json)" },
                    "field": { "type": "string", "description": "Class attribute field name (for sample)" },
                    "total": { "type": "integer", "description": "Total target sample points (for sample, default: 100)" },
                    "min_per_class": { "type": "integer", "description": "Minimum samples per stratum/class (for sample, default: 10)" },
                    "seed": { "type": "integer", "description": "Deterministic random seed (for sample, default: 42)" },
                    "pred": { "type": "string", "description": "Predicted class/numeric field (for matrix or rmse)" },
                    "ref_field": { "type": "string", "description": "Reference ground-truth class/numeric field (for matrix or rmse)" },
                    "pred_x": { "type": "string", "description": "Predicted X field for 2D horizontal CE90 (for rmse)" },
                    "pred_y": { "type": "string", "description": "Predicted Y field for 2D horizontal CE90 (for rmse)" },
                    "ref_x": { "type": "string", "description": "Reference X field for 2D horizontal CE90 (for rmse)" },
                    "ref_y": { "type": "string", "description": "Reference Y field for 2D horizontal CE90 (for rmse)" },
                    "scale": { "type": "integer", "description": "Map scale denominator for the PerBIG 6/2018 accuracy class (for rmse): 1000, 2500, 5000, 10000, 25000, 50000, 100000, 250000, 500000 or 1000000" },
                    "contour_interval": { "type": "number", "description": "Contour interval in metres for the vertical class (for rmse, default: the PerBIG 6/2018 Tabel 1 interval of scale)" },
                    "score": { "type": "string", "description": "Numeric hazard/probability score field (for roc)" },
                    "label": { "type": "string", "description": "Binary ground-truth label field (for roc)" },
                    "positive": { "type": "string", "description": "Positive class label value (for roc, default: '1')" }
                },
                "required": ["action", "input"]
            }
        },
        {
            "name": "geokit_survey",
            "description": "Drone & photogrammetry survey planning (100% Native Rust): split AOI into uniform drone flight blocks (.shp/.kml/.geojson/.csv + per-block DJI Pilot 2 KML) OR plan evenly distributed GCP/ICP ground control points.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["blocks", "gcp"] },
                    "aoi": { "type": "string", "description": "Input AOI polygon shapefile (.shp) or GeoJSON (.geojson)" },
                    "out": { "type": "string", "description": "Output directory or base path prefix" },
                    "block_size_m": { "type": "number", "description": "Square flight block size in meters (for blocks, default: 1000)" },
                    "block_ha": { "type": "number", "description": "Target block area in hectares (for blocks, alternative to block_size_m)" },
                    "cols": { "type": "integer", "description": "Explicit grid columns (for blocks, used with rows)" },
                    "rows": { "type": "integer", "description": "Explicit grid rows (for blocks, used with cols)" },
                    "overlap_m": { "type": "number", "description": "Overlap between adjacent flight blocks in meters (for blocks, default: 0)" },
                    "split_kml": { "type": "boolean", "description": "Write individual BLOK_01.kml files per block (for blocks)" },
                    "gcp_count": { "type": "integer", "description": "Number of GCP points to place (for gcp, default: 8)" },
                    "icp_count": { "type": "integer", "description": "Number of ICP check points to place (for gcp, default: 4)" },
                    "margin_m": { "type": "number", "description": "Inward margin from AOI boundary in meters (for gcp, default: 25)" }
                },
                "required": ["action", "aoi", "out"]
            }
        },
        {
            "name": "geokit_model",
            "description": "Spatial modeling & multi-criteria decision analysis (100% Native Rust): compute AHP (Analytical Hierarchy Process) eigenvector/geometric priority weights, principal eigenvalue lambda_max, CI, Saaty RI, and Consistency Ratio (CR < 0.10), with ready-to-run raster weighted-sum and gp calc-field snippets. validate: class map against an event inventory: ratio of effectiveness per class (= frequency ratio), cumulative prediction- or success-rate curve and its area (Chung & Fabbri 2003; Lee & Pradhan 2007). Polygon class map + event points run natively; a raster class map, polygon inventory, aoi, score or inventory_where needs ArcGIS Pro. overlay (ArcGIS Pro): weighted overlay from a TOML config; every weight and score table needs a source, weights must sum to 1 (tolerance 0.001, never rescaled), a value no table covers stops the run; writes score and class rasters and the report to the out folder. Read-only unless out is given.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["ahp", "validate", "overlay"] },
                    "config": { "type": "string", "description": "overlay: TOML config (grid raster, criteria with score tables, weights with sources or an AHP JSON, final classes)" },
                    "zones": { "type": "string", "description": "overlay: optional zone polygons (e.g. villages) for area per class per zone" },
                    "zone_field": { "type": "string", "description": "overlay: field naming each zone (with zones)" },
                    "live": { "type": "boolean", "description": "overlay: also add the class and score rasters to the running ArcGIS Pro through the live bridge" },
                    "map": { "type": "string", "description": "overlay with live: target ArcGIS Pro map (default: active map)" },
                    "input": { "type": "string", "description": "validate: class map: polygons .shp/.geojson, or an integer class raster (ArcGIS Pro), in a projected metric CRS" },
                    "class_field": { "type": "string", "description": "validate: field holding the class name (required for polygons; for a raster, a text field of its attribute table, otherwise the cell value is the class)" },
                    "class_order": { "type": "string", "description": "validate: comma-separated classes from lowest to highest, e.g. 'Rendah,Sedang,Tinggi'" },
                    "inventory": { "type": "string", "description": "validate, overlay: events: points or polygons .shp/.geojson in the same CRS as input" },
                    "inventory_where": { "type": "string", "description": "validate, overlay: optional SQL filter on the inventory, e.g. the source zone of landslide polygons (ArcGIS Pro)" },
                    "inventory_mode": { "type": "string", "enum": ["area", "centroid"], "description": "validate, overlay: polygon inventory: event area per class (default) or one event per centroid" },
                    "score": { "type": "string", "description": "validate: optional continuous score raster; adds a curve ranking every cell by score (ArcGIS Pro)" },
                    "aoi": { "type": "string", "description": "validate: optional study-area polygon; areas and events are counted inside it only (ArcGIS Pro)" },
                    "expect": { "type": "string", "enum": ["high", "low"], "description": "validate, overlay: which end of class_order should hold the events" },
                    "inventory_use": { "type": "string", "enum": ["none", "fitted"], "description": "validate, overlay: 'none' = events not used to build the map (prediction-rate), 'fitted' = events used (success-rate)" },
                    "id_field": { "type": "string", "description": "validate, overlay: optional event id field for the outside/overlap lists" },
                    "benchmark": { "type": "string", "description": "validate N1: benchmark raster (observed or modelled flood) on the same grid as input; switches to the wet/dry comparison (CSI, POD, FAR, bias) on ArcGIS Pro and needs pred_threshold, bench_threshold, pred_nodata, bench_nodata instead of class_order/inventory/expect/inventory_use" },
                    "pred_threshold": { "type": "number", "description": "validate with benchmark: a predicted cell is wet when its value is above this (e.g. 0 for depth)" },
                    "bench_threshold": { "type": "number", "description": "validate with benchmark: a benchmark cell is wet when its value is above this" },
                    "pred_nodata": { "type": "string", "enum": ["dry", "masked"], "description": "validate with benchmark: NoData of input means dry (flood-inundation depth rasters) or masked (left out)" },
                    "bench_nodata": { "type": "string", "enum": ["dry", "masked"], "description": "validate with benchmark: NoData of the benchmark means dry or masked" },
                    "agreement_out": { "type": "string", "description": "validate with benchmark: optional agreement raster .tif (0 TN, 1 FN, 2 FP, 3 TP, 4 masked)" },
                    "criteria": { "type": "string", "description": "Comma-separated criterion names e.g. 'Slope,Rainfall,Soil,LandCover'" },
                    "pairs": { "type": "string", "description": "Pairwise comparisons e.g. 'Slope:Rainfall=3,Slope:Soil=5,Rainfall:Soil=2' (supports fractions like 1/3)" },
                    "matrix": { "type": "string", "description": "Optional path to pairwise matrix .csv or .json file" },
                    "method": { "type": "string", "enum": ["eigenvector", "geometric"], "description": "Weighting algorithm (default: eigenvector)" },
                    "cr_max": { "type": "number", "description": "Maximum Consistency Ratio threshold (default: 0.10)" },
                    "rasters": { "type": "string", "description": "Optional comma-separated raster paths matching criteria order -> emits weighted-sum --inputs string" },
                    "fields": { "type": "string", "description": "Optional comma-separated attribute field names matching criteria order -> emits calc-field --expr" },
                    "out": { "type": "string", "description": "Optional report output path (.md, .json, or .csv)" },
                    "strict": { "type": "boolean", "description": "Return error if CR >= cr_max" },
                    "overwrite": { "type": "boolean", "description": "Overwrite existing output report file" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "geokit_db",
            "description": "Batch push/pull vector layers (.shp, .gpkg, .geojson) to/from PostgreSQL/PostGIS via GDAL ogr2ogr, or list spatial tables (tables). Credentials are always redacted from outputs and can be supplied via GEOKIT_PG_DSN env var.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["push", "pull", "tables"] },
                    "dsn": { "type": "string", "description": "Optional PostGIS DSN ('postgresql://...' or 'PG:...'); omit to use GEOKIT_PG_DSN env var" },
                    "input": { "type": "string", "description": "Input vector file or folder to upload (for push)" },
                    "schema": { "type": "string", "description": "PostgreSQL schema name (default: public)" },
                    "table": { "type": "string", "description": "Explicit target table name (for single-file push)" },
                    "tables": { "type": "string", "description": "Comma-separated PostGIS table names to export (for pull)" },
                    "all": { "type": "boolean", "description": "Pull all spatial tables in schema (for pull)" },
                    "out": { "type": "string", "description": "Output directory or file path (for pull)" },
                    "to": { "type": "string", "enum": ["gpkg", "shp", "geojson"], "description": "Export format (default: gpkg, for pull)" },
                    "srid": { "type": "integer", "description": "Optional target EPSG SRID (e.g. 4326 or 32749)" },
                    "geom_col": { "type": "string", "description": "Geometry column name in PostGIS (default: geom, for push)" },
                    "mode": { "type": "string", "enum": ["fail", "append", "overwrite"], "description": "Table collision mode (default: fail Safe Mode, for push)" },
                    "where": { "type": "string", "description": "Optional SQL WHERE filter (for pull)" },
                    "dry_run": { "type": "boolean", "description": "Preview planned PostGIS operations without connecting" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files/tables" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "geokit_agri",
            "description": "Good Agricultural Practices (GAP) & plantation agronomy (100% Native Rust): EUDR/TRACES NT spatial compliance audit with Indonesian PP 38/2011 riparian buffers & PP 57/2016 >=3m peat filters (`eudr-check`), effective planting area & tree/seedling population using PPKS/Puslitkoka/Puslit Karet/Ditjenbun standards or custom spacing (`population`), and Permentan 47/2006 agricultural slope conservation guidance (`slope-guide`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["eudr-check", "population", "slope-guide"] },
                    "input": { "type": "string", "description": "Input plantation plots (.shp/.geojson) or slope table/grid (.csv/.asc/.tif for slope-guide)" },
                    "out": { "type": "string", "description": "Optional output directory or report file (.geojson/.md/.csv/.json)" },
                    "id_field": { "type": "string", "description": "Plot/block ID column name" },
                    "producer_field": { "type": "string", "description": "ProducerName attribute column (for eudr-check)" },
                    "producer": { "type": "string", "description": "Fallback ProducerName string (for eudr-check)" },
                    "country": { "type": "string", "description": "ISO 3166-1 alpha-2 country code (default: ID, for eudr-check)" },
                    "commodity": { "type": "string", "description": "Commodity preset (sawit, sawit-mineral, sawit-gambut, kopi-arabika, kopi-arabika-tinggi, kopi-robusta, kopi-robusta-miring, kakao, karet, karet-lebar, custom) or label" },
                    "pattern": { "type": "string", "enum": ["triangle", "square"], "description": "Override planting pattern (for population)" },
                    "spacing_x": { "type": "number", "description": "Plant spacing X in meters (for population)" },
                    "spacing_y": { "type": "number", "description": "Row spacing Y in meters (for population)" },
                    "max_point_ha": { "type": "number", "description": "Max area (ha) allowed as Point (default: 4.0 per EU 2023/1115, for eudr-check)" },
                    "min_decimals": { "type": "integer", "description": "Minimum decimal digits required (default: 6 per TRACES NT, for eudr-check)" },
                    "max_file_mb": { "type": "number", "description": "Max GeoJSON size in MB (default: 25.0 per TRACES NT, for eudr-check)" },
                    "exclude": { "type": "array", "items": { "type": "string" }, "description": "Optional exclusion/protected overlay layer paths (.shp/.geojson)" },
                    "exclude_buffer_m": { "type": "number", "description": "Custom buffer distance in meters applied to exclude layers" },
                    "buffer_preset": { "type": "string", "enum": ["sungai-besar", "sungai-kecil", "danau", "mata-air"], "description": "Official PP 38/2011 & Permen PUPR 28/2015 buffer preset" },
                    "peat_depth_field": { "type": "string", "description": "Peat depth attribute field in exclude layers (filters >= peat_min_depth_m per PP 57/2016)" },
                    "peat_min_depth_m": { "type": "number", "description": "Minimum peat depth in meters (default: 3.0 per PP 57/2016 Pasal 9)" },
                    "unproductive_pct": { "type": "number", "description": "Unproductive internal infrastructure deduction % (for population, default: 0)" },
                    "reserve_pct": { "type": "number", "description": "Seedling reserve/sulaman % (for population, default: 0)" },
                    "skip_plot_overlaps": { "type": "boolean", "description": "Skip plot-to-plot overlap checks (for eudr-check)" },
                    "slope_field": { "type": "string", "description": "Slope column name (for slope-guide .shp/.geojson/.csv)" },
                    "area_field": { "type": "string", "description": "Area (ha) column name (for slope-guide .csv)" },
                    "units": { "type": "string", "enum": ["pct", "deg"], "description": "Input slope units: pct (default) or deg (for slope-guide)" },
                    "breaks": { "type": "string", "description": "Custom comma-separated slope thresholds in % (overrides Permentan 47/2006 default '8,15,25,40')" },
                    "strict": { "type": "boolean", "description": "Fail non-zero if any plot fails EUDR checks (for eudr-check)" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing existing output files" }
                },
                "required": ["action", "input"]
            }
        }
    ]"#,
    )
    .expect("valid embedded MCP tool definitions JSON");
    if let Some(arr) = tools.as_array_mut() {
        for tool in arr {
            if let Some(obj) = tool.as_object_mut() {
                let name = obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .expect("MCP tool definition missing string name")
                    .to_string();
                obj.insert("annotations".to_string(), tool_annotations(&name));
            }
        }
    }
    tools
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

fn bool_arg(args: &Value, key: &str) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn mcp_readonly_enabled() -> bool {
    std::env::var("GEOKIT_MCP_READONLY")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn is_readonly_mcp_call(name: &str, args: &Value) -> bool {
    let is_dry = bool_arg(args, "dry_run");
    match name {
        "geokit_doctor" | "geokit_audit" => true,
        "geokit_qa" => str_arg(args, "out").is_none(),
        // Only honor `dry_run: true` for tools that actually forward `--dry-run` (audit S4)
        "geokit_organize" | "geokit_sanitize" | "geokit_clean" => is_dry,
        "geokit_topo" => {
            matches!(str_arg(args, "action"), Some("check")) && str_arg(args, "out_dir").is_none()
        }
        "geokit_summary" | "geokit_survey" => str_arg(args, "out").is_none(),
        "geokit_gp" => matches!(
            str_arg(args, "action"),
            Some("info" | "values" | "tools" | "tool-usage" | "model-info")
        ),
        "geokit_layout" => matches!(str_arg(args, "action"), Some("list")),
        "geokit_map_links" => matches!(str_arg(args, "action"), Some("broken-links")),
        "geokit_live" => matches!(
            str_arg(args, "action"),
            Some("ping" | "layers" | "layer-info" | "tools" | "tool-usage" | "model-info")
        ),
        "geokit_daemon" => matches!(str_arg(args, "action"), Some("status")),
        "geokit_accuracy" => {
            !matches!(str_arg(args, "action"), Some("sample")) && str_arg(args, "out").is_none()
        }
        "geokit_fetch" => bool_arg(args, "search_only"),
        "geokit_model" => str_arg(args, "out").is_none(),
        "geokit_pipeline" => {
            (matches!(str_arg(args, "action"), Some("graph")) && str_arg(args, "out").is_none())
                || (matches!(str_arg(args, "action"), Some("run")) && is_dry)
        }
        "geokit_db" => {
            matches!(str_arg(args, "action"), Some("tables"))
                || (matches!(str_arg(args, "action"), Some("push" | "pull")) && is_dry)
        }
        "geokit_agri" => str_arg(args, "out").is_none(),
        "geokit_hydro" => {
            matches!(
                str_arg(args, "action"),
                Some(
                    "water-balance"
                        | "cn"
                        | "usle"
                        | "rainfall"
                        | "musle"
                        | "design-storm"
                        | "unit-hydrograph"
                        | "channel"
                        | "soil-k"
                )
            ) && str_arg(args, "out").is_none()
                && str_arg(args, "raster_out").is_none()
        }
        _ => false,
    }
}

/// usle arguments that are a number, a raster or a polygon layer.
const USLE_FACTOR_KEYS: [&str; 8] = [
    "r",
    "slope_length",
    "k",
    "c",
    "p",
    "solum",
    "t",
    "soil_depth",
];

fn validate_mcp_workspace_paths(tool_name: &str, args: &Value) -> Result<(), String> {
    if std::env::var("GEOKIT_WORKSPACE_ROOT")
        .map(|v| v.trim().is_empty())
        .unwrap_or(true)
    {
        return Ok(());
    }
    let path_keys = [
        "path",
        "input",
        "project",
        "accuracy_json",
        "baseline",
        "shorelines_dir",
        "t1",
        "t2",
        "out",
        "output",
        "aoi",
        "sea",
        "file",
        "dem",
        "mask",
        "with",
        "join",
        "zones",
        "band_a",
        "band_b",
        "out_poly",
        "polygon_out",
        "lyr",
        "lyr_file",
        "lyrx",
        "logo",
        "section_image",
        "inset_layer",
        "inset_petunjuk",
        "table",
        "extent",
        "near",
        "out_dir",
        "reference",
        "points",
        "raster",
        "gcp",
        "report",
        "multiband",
        "matrix",
        "assets",
        "pour_point",
        "lookup",
        "hyetograph",
        "benchmark",
        "agreement_out",
        "hsg_layer",
        "raster_out",
        "r_csv",
        "subbasins",
        "stations",
        "catchment",
        "inventory",
        "incidence",
        "lv_theta",
        "config",
    ];
    // model validate: "score" is a raster path here (elsewhere it is a field name).
    if tool_name == "geokit_model" {
        if let Some(p) = str_arg(args, "score") {
            crate::gis::validate_within_workspace_root(std::path::Path::new(p))
                .map_err(|e| e.to_string())?;
        }
    }
    // usle factors: a string that is not a number is a raster or polygon path.
    if tool_name == "geokit_hydro" {
        for k in USLE_FACTOR_KEYS.iter().copied().chain(["ls"]) {
            let Some(p) = str_arg(args, k) else { continue };
            if p.trim().replace(',', ".").parse::<f64>().is_ok() {
                continue;
            }
            crate::gis::validate_within_workspace_root(std::path::Path::new(p))
                .map_err(|e| e.to_string())?;
        }
    }
    for k in path_keys {
        // In geokit_db, `table` is a PostgreSQL SQL table name rather than a filesystem path.
        if k == "table" && tool_name == "geokit_db" {
            continue;
        }
        if let Some(p) = str_arg(args, k) {
            if let Err(e) = crate::gis::validate_within_workspace_root(std::path::Path::new(p)) {
                return Err(e.to_string());
            }
        }
    }
    // `layer` is a TOC layer name for geokit_live and `map style` (`Grup\Layer` is a group
    // path in the Contents pane, not a file: audit R2). Everywhere else it is a dataset path,
    // confined even without a separator (`jalan.shp` resolves to the cwd): `map add-layer`, and
    // `live add` / `add-manifest`, whose positional file arg the dispatch fills from `layer`.
    let action = str_arg(args, "action");
    let layer_is_toc_name = (tool_name == "geokit_live"
        && !matches!(action, Some("add" | "add-manifest")))
        || (tool_name == "geokit_map_links" && action == Some("style"));
    if let Some(lyr) = str_arg(args, "layer").filter(|_| !layer_is_toc_name) {
        if let Err(e) = crate::gis::validate_within_workspace_root(std::path::Path::new(lyr)) {
            return Err(e.to_string());
        }
    }
    // Validate comma-separated path strings (e.g. `rasters`, or `inputs` in weighted-sum "a.tif:0.5,b.tif:0.5")
    for csv_key in ["rasters", "inputs"] {
        if let Some(csv) = str_arg(args, csv_key) {
            for path_part in crate::gis::csv_path_tokens(csv) {
                if let Err(e) =
                    crate::gis::validate_within_workspace_root(std::path::Path::new(path_part))
                {
                    return Err(e.to_string());
                }
            }
        }
    }
    for arr_key in ["inputs", "exclude"] {
        if let Some(arr) = args.get(arr_key).and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(p) = item.as_str() {
                    if let Err(e) =
                        crate::gis::validate_within_workspace_root(std::path::Path::new(p))
                    {
                        return Err(e.to_string());
                    }
                }
            }
        }
    }
    // Validate path-like positional args passed to `gp run` / `live run-gp`
    if let Some(arr) = args.get("args").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                if crate::gis::is_path_like_arg(s) {
                    if let Err(e) =
                        crate::gis::validate_within_workspace_root(std::path::Path::new(s.trim()))
                    {
                        return Err(e.to_string());
                    }
                }
            }
        }
    }
    Ok(())
}

/// ArcPy tool requested through `geokit_gp {action:"run"}` or `geokit_live {action:"run-gp"}`.
fn requested_gp_tool<'a>(name: &str, args: &'a Value) -> Option<&'a str> {
    match (name, str_arg(args, "action")) {
        ("geokit_gp", Some("run")) | ("geokit_live", Some("run-gp")) => str_arg(args, "tool"),
        _ => None,
    }
}

/// Set by the MCP server on every geokit child it spawns, and inherited by grandchildren
/// (e.g. `pipeline run` steps), so `gp run` / `live run-gp` can enforce S5 themselves.
pub(crate) const MCP_CHILD_ENV: &str = "GEOKIT_MCP_CHILD";

pub(crate) fn running_under_mcp() -> bool {
    std::env::var(MCP_CHILD_ENV).is_ok_and(|v| v == "1")
}

/// Set to `1` by the operator on the MCP server to let agents replace outputs (audit S10).
pub(crate) const MCP_ALLOW_OVERWRITE_ENV: &str = "GEOKIT_MCP_ALLOW_OVERWRITE";

fn mcp_overwrite_refusal(under_mcp: bool, allowed: bool, what: &str) -> Option<String> {
    (under_mcp && !allowed).then(|| {
        format!(
            "{what} was requested through MCP; the operator must set \
             {MCP_ALLOW_OVERWRITE_ENV}=1 on the MCP server to allow it."
        )
    })
}

/// Audit S10: an agent may replace outputs or drop tables only when the operator allows it.
pub(crate) fn ensure_mcp_overwrite_allowed(what: &str) -> anyhow::Result<()> {
    let allowed = std::env::var(MCP_ALLOW_OVERWRITE_ENV).is_ok_and(|v| v == "1");
    match mcp_overwrite_refusal(running_under_mcp(), allowed, what) {
        Some(msg) => anyhow::bail!(msg),
        None => Ok(()),
    }
}

/// A plain ArcPy tool name (`Buffer_analysis`). Anything else is refused for agents:
/// the runners strip whitespace/control chars before `getattr`, so a padded name could
/// otherwise slip past the deny-list.
fn is_plain_gp_tool_name(tool: &str) -> bool {
    let mut chars = tool.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Audit S5: ArcPy tools that delete data, rewrite it, or run arbitrary Python/SQL.
/// Matches the base name before the toolbox suffix (`_management`), ignoring case.
fn is_dangerous_gp_tool(tool: &str) -> bool {
    let base = tool
        .split('_')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    [
        "delete",
        "remove",
        "truncate",
        "calculatefield",
        "calculatevalue",
    ]
    .iter()
    .any(|p| base.starts_with(p))
        || base == "importtoolbox"
        || (base.starts_with("execute") && base.contains("sql"))
}

/// `params` object of `model-run` as repeated `--param NAME=VALUE`.
fn push_model_params(args: &Value, cli_args: &mut Vec<String>) {
    if let Some(obj) = args.get("params").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            let val = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            cli_args.extend(["--param".into(), format!("{k}={val}")]);
        }
    }
}

/// Toolboxes the owner lets agents import, `;`-separated (paths contain `:` on Windows).
const MCP_TRUSTED_TOOLBOXES_ENV: &str = "GEOKIT_MCP_TRUSTED_TOOLBOXES";

/// S5 gate for `model-info` / `model-run` from an agent: importing a toolbox runs its
/// Python (.pyt, script tools, Calculate Value), so only toolboxes the owner listed in
/// GEOKIT_MCP_TRUSTED_TOOLBOXES are accepted, unless GEOKIT_MCP_ALLOW_RUN_GP=1.
pub(crate) fn check_toolbox_for_agent(toolbox: &std::path::Path) -> Result<(), String> {
    if mcp_allow_run_gp() {
        return Ok(());
    }
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).ok();
    let wanted = canon(toolbox);
    let trusted = std::env::var(MCP_TRUSTED_TOOLBOXES_ENV).unwrap_or_default();
    let listed = trusted
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|t| wanted.is_some() && canon(std::path::Path::new(t)) == wanted);
    if listed {
        return Ok(());
    }
    Err(format!(
        "Blocked toolbox {} over MCP: importing a toolbox can run arbitrary Python (.pyt,          script tools, Calculate Value), so agents may only use toolboxes the owner listed in          {MCP_TRUSTED_TOOLBOXES_ENV} (`;`-separated paths) in the MCP server environment.          Or run `geokit gp model-info` / `model-run` yourself in a terminal.",
        toolbox.display()
    ))
}

fn mcp_allow_run_gp() -> bool {
    std::env::var("GEOKIT_MCP_ALLOW_RUN_GP")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// S5 gate for an ArcPy tool requested by an agent: Err(refusal) if it must not run.
pub(crate) fn check_gp_tool_for_agent(tool: &str) -> Result<(), String> {
    if mcp_allow_run_gp() {
        return Ok(());
    }
    if !is_plain_gp_tool_name(tool) {
        return Err(format!(
            "Blocked ArcPy tool name {tool:?} over MCP: only plain tool names such as \
             Buffer_analysis are accepted from agents (audit S5). To allow it anyway, set \
             GEOKIT_MCP_ALLOW_RUN_GP=1 in the MCP server environment."
        ));
    }
    if is_dangerous_gp_tool(tool) {
        return Err(dangerous_gp_refusal(tool));
    }
    Ok(())
}

fn dangerous_gp_refusal(tool: &str) -> String {
    format!(
        "Blocked ArcPy tool '{tool}' over MCP: tools that delete or rewrite data or run \
         arbitrary Python/SQL (Delete*, Remove*, Truncate*, ImportToolbox, CalculateField, \
         CalculateValue, Execute*SQL) are off by default for agents (audit S5). Safer \
         alternative: geokit_gp action=\"calc-field\" (safe math expressions), or run \
         `geokit gp run {tool} ...` yourself in a terminal. To allow it over MCP, set \
         GEOKIT_MCP_ALLOW_RUN_GP=1 in the MCP server environment."
    )
}

fn append_mcp_audit_log(
    tool: &str,
    gp_tool: Option<&str>,
    read_only: bool,
    is_error: bool,
    duration_ms: u128,
) {
    let Some(home) = crate::engine::geokit_home_dir() else {
        return;
    };
    let log_dir = home.join("logs");
    if std::fs::create_dir_all(&log_dir).is_err() {
        return;
    }
    let log_path = log_dir.join("mcp_audit.jsonl");
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut entry = json!({
        "ts_unix": ts,
        "tool": tool,
        "read_only": read_only,
        "is_error": is_error,
        "duration_ms": duration_ms,
    });
    if let Some(t) = gp_tool {
        entry["gp_tool"] = json!(t);
    }
    if let Ok(mut fh) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = writeln!(fh, "{entry}");
    }
}

fn execute_tool(name: &str, args: &Value) -> (String, bool) {
    let started = std::time::Instant::now();
    let read_only = is_readonly_mcp_call(name, args);
    let gp_tool = requested_gp_tool(name, args);
    let audit = |is_error: bool| {
        append_mcp_audit_log(
            name,
            gp_tool,
            read_only,
            is_error,
            started.elapsed().as_millis(),
        )
    };
    if mcp_readonly_enabled() && !read_only {
        let msg =
            format!("Blocked mutating MCP tool '{name}' because GEOKIT_MCP_READONLY is enabled.");
        audit(true);
        return (msg, true);
    }
    if let Some(Err(msg)) = gp_tool.map(check_gp_tool_for_agent) {
        audit(true);
        return (msg, true);
    }
    if let Err(msg) = validate_mcp_workspace_paths(name, args) {
        audit(true);
        return (msg, true);
    }

    let (text, is_error) = execute_tool_inner(name, args);
    audit(is_error);
    (text, is_error)
}

/// Shared optional flags of `model overlay` and `hazard landslide`: zones, inventory validation
/// and `--live`.
fn push_overlay_extras(args: &Value, cli_args: &mut Vec<String>, own: &[&str]) {
    let keys = own.iter().copied().chain([
        "inventory",
        "inventory_use",
        "inventory_where",
        "inventory_mode",
        "id_field",
        "map",
    ]);
    for key in keys {
        if let Some(v) = str_arg(args, key) {
            cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
        }
    }
    if bool_arg(args, "live") {
        cli_args.push("--live".into());
    }
}

fn execute_tool_inner(name: &str, args: &Value) -> (String, bool) {
    let mut cli_args: Vec<String> = Vec::new();

    if let Some(eng) = str_arg(args, "engine") {
        cli_args.push("--engine".into());
        cli_args.push(eng.into());
    }
    if bool_arg(args, "overwrite") {
        cli_args.push("--overwrite".into());
    }

    match name {
        "geokit_doctor" => {
            cli_args.push("doctor".into());
            cli_args.push("--json".into());
        }
        "geokit_audit" => {
            let Some(path) = str_arg(args, "path") else {
                return ("Missing required argument: path".into(), true);
            };
            cli_args.extend(["audit".into(), path.into(), "--json".into()]);
        }
        "geokit_organize" => {
            let Some(path) = str_arg(args, "path") else {
                return ("Missing required argument: path".into(), true);
            };
            cli_args.extend(["organize".into(), path.into()]);
            if let Some(out) = str_arg(args, "output") {
                cli_args.extend(["--output".into(), out.into()]);
            }
            if bool_arg(args, "dry_run") {
                cli_args.push("--dry-run".into());
            }
        }
        "geokit_sanitize" => {
            let Some(path) = str_arg(args, "path") else {
                return ("Missing required argument: path".into(), true);
            };
            cli_args.extend(["sanitize".into(), path.into()]);
            if bool_arg(args, "dry_run") {
                cli_args.push("--dry-run".into());
            }
        }
        "geokit_clean" => {
            let Some(path) = str_arg(args, "path") else {
                return ("Missing required argument: path".into(), true);
            };
            cli_args.extend(["clean".into(), path.into()]);
            if bool_arg(args, "include_xml") {
                cli_args.push("--include-xml".into());
            }
            if bool_arg(args, "include_gdb_locks") {
                cli_args.push("--include-gdb-locks".into());
            }
            if bool_arg(args, "dry_run") {
                cli_args.push("--dry-run".into());
            }
        }
        "geokit_gp" => {
            let Some(action) = str_arg(args, "action") else {
                return ("Missing required argument: action".into(), true);
            };
            cli_args.extend(["gp".into(), action.into()]);
            if let Some(input) = str_arg(args, "input") {
                cli_args.push(input.into());
            }
            if let Some(t1) = str_arg(args, "t1") {
                cli_args.push(t1.into());
            }
            if let Some(t2) = str_arg(args, "t2") {
                cli_args.push(t2.into());
            }
            if let Some(inputs) = args.get("inputs").and_then(|v| v.as_array()) {
                for item in inputs {
                    if let Some(s) = item.as_str() {
                        cli_args.push(s.into());
                    }
                }
            }
            if let Some(tool) = str_arg(args, "tool") {
                cli_args.push(tool.into());
            }
            if let Some(arr) = args.get("args").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        cli_args.push(s.into());
                    }
                }
            }
            if let Some(out) = str_arg(args, "out") {
                cli_args.extend(["--out".into(), out.into()]);
            }
            if let Some(epsg) = args.get("epsg").and_then(|v| v.as_u64()) {
                cli_args.extend(["--epsg".into(), epsg.to_string()]);
            }
            if let Some(aoi) = str_arg(args, "aoi") {
                cli_args.extend(["--aoi".into(), aoi.into()]);
            }
            if let Some(dist) = str_arg(args, "dist") {
                cli_args.extend(["--dist".into(), dist.into()]);
            }
            if bool_arg(args, "dissolve") {
                cli_args.push("--dissolve".into());
            }
            if let Some(field) = str_arg(args, "field") {
                cli_args.extend(["--field".into(), field.into()]);
            }
            if let Some(unit) = str_arg(args, "unit") {
                cli_args.extend(["--unit".into(), unit.into()]);
            }
            if let Some(with) = str_arg(args, "with") {
                cli_args.extend(["--with".into(), with.into()]);
            }
            if let Some(mask) = str_arg(args, "mask") {
                cli_args.extend(["--mask".into(), mask.into()]);
            }
            if let Some(join) = str_arg(args, "join") {
                cli_args.extend(["--join".into(), join.into()]);
            }
            if let Some(m) = str_arg(args, "match") {
                cli_args.extend(["--match".into(), m.into()]);
            }
            if let Some(xf) = str_arg(args, "x_field") {
                cli_args.extend(["--x-field".into(), xf.into()]);
            }
            if let Some(yf) = str_arg(args, "y_field") {
                cli_args.extend(["--y-field".into(), yf.into()]);
            }
            if let Some(to_fmt) = str_arg(args, "to") {
                cli_args.extend(["--to".into(), to_fmt.into()]);
            }
            if let Some(of) = str_arg(args, "out_field") {
                cli_args.extend(["--out-field".into(), of.into()]);
            }
            if let Some(r) = str_arg(args, "rules") {
                cli_args.extend(["--rules".into(), r.into()]);
            }
            if let Some(e) = str_arg(args, "expr") {
                cli_args.extend(["--expr".into(), e.into()]);
            }
            if let Some(ft) = str_arg(args, "field_type") {
                cli_args.extend(["--field-type".into(), ft.into()]);
            }
            if let Some(dv) = str_arg(args, "default_value") {
                cli_args.extend(["--default".into(), dv.into()]);
            }
            if let Some(w) = str_arg(args, "where") {
                cli_args.extend(["--where".into(), w.into()]);
            }
            if let Some(k) = str_arg(args, "keep") {
                cli_args.extend(["--keep".into(), k.into()]);
            }
            if let Some(d) = str_arg(args, "drop") {
                cli_args.extend(["--drop".into(), d.into()]);
            }
            if bool_arg(args, "inside") {
                cli_args.push("--inside".into());
            }
            if let Some(tbl) = str_arg(args, "table") {
                cli_args.extend(["--table".into(), tbl.into()]);
            }
            if let Some(inf) = str_arg(args, "in_field") {
                cli_args.extend(["--in-field".into(), inf.into()]);
            }
            if let Some(jf) = str_arg(args, "join_field") {
                cli_args.extend(["--join-field".into(), jf.into()]);
            }
            if let Some(ds) = str_arg(args, "dists") {
                cli_args.extend(["--dists".into(), ds.into()]);
            }
            if let Some(dopt) = str_arg(args, "dissolve_option") {
                cli_args.extend(["--dissolve".into(), dopt.into()]);
            }
            if let Some(ext) = str_arg(args, "extent") {
                cli_args.extend(["--extent".into(), ext.into()]);
            }
            if let Some(nr) = str_arg(args, "near") {
                cli_args.extend(["--near".into(), nr.into()]);
            }
            if let Some(sr) = str_arg(args, "search_radius") {
                cli_args.extend(["--search-radius".into(), sr.into()]);
            }
            if let Some(ma) = args.get("min_area").and_then(|v| v.as_f64()) {
                cli_args.extend(["--min-area".into(), ma.to_string()]);
            }
            if let Some(tol) = str_arg(args, "tolerance") {
                cli_args.extend(["--tolerance".into(), tol.into()]);
            }
            if let Some(ft1) = str_arg(args, "field_t1") {
                cli_args.extend(["--field-t1".into(), ft1.into()]);
            }
            if let Some(ft2) = str_arg(args, "field_t2") {
                cli_args.extend(["--field-t2".into(), ft2.into()]);
            }
            if let Some(ass) = str_arg(args, "assets") {
                cli_args.extend(["--assets".into(), ass.into()]);
            }
            if let Some(hf) = str_arg(args, "hazard_field") {
                cli_args.extend(["--hazard-field".into(), hf.into()]);
            }
            if let Some(af) = str_arg(args, "asset_field") {
                cli_args.extend(["--asset-field".into(), af.into()]);
            }
            if let Some(vf) = str_arg(args, "value_field") {
                cli_args.extend(["--value-field".into(), vf.into()]);
            }
            if let Some(uv) = args.get("unit_value").and_then(|v| v.as_f64()) {
                cli_args.extend(["--unit-value".into(), uv.to_string()]);
            }
            if let Some(dr) = str_arg(args, "damage_ratios") {
                cli_args.extend(["--damage-ratios".into(), dr.into()]);
            }
            if let Some(lim) = args.get("limit").and_then(|v| v.as_u64()) {
                cli_args.extend(["--limit".into(), lim.to_string()]);
            }
            push_model_params(args, &mut cli_args);
            if action == "values" || bool_arg(args, "json") {
                cli_args.push("--json".into());
            }
        }
        "geokit_layout" => {
            let (Some(action), Some(input)) = (str_arg(args, "action"), str_arg(args, "input"))
            else {
                return ("Missing required arguments: action, input".into(), true);
            };
            cli_args.extend(["layout".into(), action.into(), input.into()]);
            if let Some(out) = str_arg(args, "out") {
                cli_args.extend(["--out".into(), out.into()]);
            }
            if let Some(fmt) = str_arg(args, "format") {
                cli_args.extend(["--format".into(), fmt.into()]);
            }
            if let Some(dpi) = args.get("dpi").and_then(|v| v.as_u64()) {
                cli_args.extend(["--dpi".into(), dpi.to_string()]);
            }
            if let Some(f) = str_arg(args, "filter") {
                cli_args.extend(["--filter".into(), f.into()]);
            }
            if let Some(t) = str_arg(args, "title") {
                cli_args.extend(["--title".into(), t.into()]);
            }
            if let Some(st) = str_arg(args, "subtitle") {
                cli_args.extend(["--subtitle".into(), st.into()]);
            }
            if let Some(s) = str_arg(args, "source") {
                cli_args.extend(["--source".into(), s.into()]);
            }
            if let Some(zl) = str_arg(args, "zoom_layer") {
                cli_args.extend(["--zoom-layer".into(), zl.into()]);
            }
        }
        "geokit_map_links" => {
            let (Some(action), Some(input)) = (str_arg(args, "action"), str_arg(args, "input"))
            else {
                return ("Missing required arguments: action, input".into(), true);
            };
            cli_args.extend(["map".into(), action.into(), input.into()]);
            if let Some(f) = str_arg(args, "find") {
                cli_args.extend(["--find".into(), f.into()]);
            }
            if let Some(r) = str_arg(args, "replace") {
                cli_args.extend(["--replace".into(), r.into()]);
            }
            if let Some(l) = str_arg(args, "layer") {
                cli_args.extend(["--layer".into(), l.into()]);
            }
            if let Some(fld) = str_arg(args, "field") {
                cli_args.extend(["--field".into(), fld.into()]);
            }
            if let Some(pr) = str_arg(args, "preset") {
                cli_args.extend(["--preset".into(), pr.into()]);
            }
            if let Some(tr) = args.get("transparency").and_then(|v| v.as_u64()) {
                cli_args.extend(["--transparency".into(), tr.to_string()]);
            }
            if let Some(cl) = str_arg(args, "classes") {
                cli_args.extend(["--classes".into(), cl.into()]);
            }
            if let Some(mn) = args.get("min").and_then(|v| v.as_f64()) {
                cli_args.extend(["--min".into(), mn.to_string()]);
            }
            if let Some(mx) = args.get("max").and_then(|v| v.as_f64()) {
                cli_args.extend(["--max".into(), mx.to_string()]);
            }
            if let Some(mp) = args.get("midpoint").and_then(|v| v.as_f64()) {
                cli_args.extend(["--midpoint".into(), mp.to_string()]);
            }
            if let Some(out) = str_arg(args, "out") {
                cli_args.extend(["--out".into(), out.into()]);
            }
        }
        "geokit_hazard" => {
            let (Some(action), Some(config), Some(out)) = (
                str_arg(args, "action"),
                str_arg(args, "config"),
                str_arg(args, "out"),
            ) else {
                return (
                    "Missing required arguments: action, config, out".into(),
                    true,
                );
            };
            cli_args.extend(["hazard".into(), action.into(), "--json".into()]);
            cli_args.extend(["--config".into(), config.into(), "--out".into(), out.into()]);
            if bool_arg(args, "physical_only") {
                cli_args.push("--physical-only".into());
            }
            push_overlay_extras(args, &mut cli_args, &["zones", "zone_field"]);
        }
        "geokit_insar" => {
            let (Some(action), Some(input), Some(out)) = (
                str_arg(args, "action"),
                str_arg(args, "input"),
                str_arg(args, "out"),
            ) else {
                return (
                    "Missing required arguments: action, input, out".into(),
                    true,
                );
            };
            cli_args.extend(["insar".into(), action.into(), input.into(), "--json".into()]);
            cli_args.extend(["--out".into(), out.into()]);
            for (key, flag) in [
                ("los_positive", "--los-positive"),
                ("incidence", "--incidence"),
                ("lv_theta", "--lv-theta"),
                ("points", "--points"),
                ("ref_field", "--ref-field"),
                ("id_field", "--id-field"),
            ] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([flag.into(), v.into()]);
                }
            }
            for (key, flag) in [("incidence_deg", "--incidence-deg"), ("scale", "--scale")] {
                if let Some(v) = args.get(key).and_then(|v| v.as_f64()) {
                    cli_args.extend([flag.into(), v.to_string()]);
                }
            }
            if let Some(w) = args.get("window").and_then(|v| v.as_u64()) {
                cli_args.extend(["--window".into(), w.to_string()]);
            }
        }
        "geokit_raster" => {
            let (Some(action), Some(out)) = (str_arg(args, "action"), str_arg(args, "out")) else {
                return ("Missing required arguments: action, out".into(), true);
            };
            cli_args.extend(["raster".into(), action.into()]);
            if action == "align" {
                if let Some(ins) = str_arg(args, "inputs") {
                    for part in ins.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        cli_args.push(part.into());
                    }
                } else if let Some(input) = str_arg(args, "input") {
                    cli_args.push(input.into());
                }
            } else if let Some(input) = str_arg(args, "input") {
                cli_args.push(input.into());
            }
            cli_args.extend(["--out".into(), out.into()]);
            if let Some(z) = str_arg(args, "zones") {
                cli_args.extend(["--zones".into(), z.into()]);
            }
            if let Some(zf) = str_arg(args, "zone_field") {
                cli_args.extend(["--zone-field".into(), zf.into()]);
            }
            if bool_arg(args, "coverage") {
                cli_args.push("--coverage".into());
            }
            if let Some(p) = str_arg(args, "percentiles") {
                cli_args.extend(["--percentiles".into(), p.into()]);
            }
            if let Some(r) = str_arg(args, "rules") {
                cli_args.extend(["--rules".into(), r.into()]);
            }
            if bool_arg(args, "smooth") {
                cli_args.push("--smooth".into());
            }
            if action != "align" {
                if let Some(ins) = str_arg(args, "inputs") {
                    cli_args.extend(["--inputs".into(), ins.into()]);
                }
            }
            if let Some(rf) = str_arg(args, "reference") {
                cli_args.extend(["--ref".into(), rf.into()]);
            }
            if let Some(rs) = str_arg(args, "resampling") {
                cli_args.extend(["--resampling".into(), rs.into()]);
            }
            if let Some(pts) = str_arg(args, "points") {
                cli_args.extend(["--points".into(), pts.into()]);
            }
            if let Some(ras) = str_arg(args, "raster") {
                cli_args.extend(["--raster".into(), ras.into()]);
            }
            if let Some(tr) = args.get("tpi_radius").and_then(|v| v.as_u64()) {
                cli_args.extend(["--tpi-radius".into(), tr.to_string()]);
            }
            if let Some(gcp) = str_arg(args, "gcp") {
                cli_args.extend(["--gcp".into(), gcp.into()]);
            }
            if let Some(epsg) = args.get("epsg").and_then(|v| v.as_u64()) {
                cli_args.extend(["--epsg".into(), epsg.to_string()]);
            }
            if let Some(ord) = args.get("order").and_then(|v| v.as_u64()) {
                cli_args.extend(["--order".into(), ord.to_string()]);
            }
            if let Some(rep) = str_arg(args, "report") {
                cli_args.extend(["--report".into(), rep.into()]);
            }
            if let Some(cls) = args.get("classes").and_then(|v| v.as_u64()) {
                cli_args.extend(["--classes".into(), cls.to_string()]);
            }
            if let Some(po) = str_arg(args, "polygon_out") {
                cli_args.extend(["--polygon-out".into(), po.into()]);
            }
            if let Some(fld) = str_arg(args, "field") {
                cli_args.extend(["--field".into(), fld.into()]);
            }
            if let Some(m) = str_arg(args, "method") {
                cli_args.extend(["--method".into(), m.into()]);
            }
            if let Some(cs) = args.get("cell_size").and_then(|v| v.as_f64()) {
                cli_args.extend(["--cell-size".into(), cs.to_string()]);
            }
            if let Some(msk) = str_arg(args, "mask") {
                cli_args.extend(["--mask".into(), msk.into()]);
            }
            if let Some(it) = str_arg(args, "index_type") {
                cli_args.extend(["--type".into(), it.into()]);
            }
            if let Some(ba) = str_arg(args, "band_a") {
                cli_args.extend(["--band-a".into(), ba.into()]);
            }
            if let Some(bb) = str_arg(args, "band_b") {
                cli_args.extend(["--band-b".into(), bb.into()]);
            }
            if action == "index" {
                if let Some(mb) = str_arg(args, "multiband") {
                    cli_args.extend(["--multiband".into(), mb.into()]);
                }
            }
            if let Some(sn) = str_arg(args, "sensor") {
                cli_args.extend(["--sensor".into(), sn.into()]);
            }
            if let Some(bd) = str_arg(args, "bands") {
                cli_args.extend(["--bands".into(), bd.into()]);
            }
            if let Some(pr) = str_arg(args, "preset") {
                cli_args.extend(["--preset".into(), pr.into()]);
            }
            if let Some(aoi) = str_arg(args, "aoi") {
                cli_args.extend(["--aoi".into(), aoi.into()]);
            }
            if let Some(iv) = args.get("interval").and_then(|v| v.as_f64()) {
                cli_args.extend(["--interval".into(), iv.to_string()]);
            }
            if let Some(bs) = args.get("base").and_then(|v| v.as_f64()) {
                cli_args.extend(["--base".into(), bs.to_string()]);
            }
            if let Some(ie) = args.get("index_every").and_then(|v| v.as_u64()) {
                cli_args.extend(["--index-every".into(), ie.to_string()]);
            }
            for key in ["kernel", "population_field", "area_unit"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            // `--flag=value`, so a negative number reaches the range check instead of clap.
            for key in ["max_distance", "radius"] {
                if let Some(v) = args.get(key).and_then(|v| v.as_f64()) {
                    cli_args.push(format!("--{}={v}", key.replace('_', "-")));
                }
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("water-balance") => {
            let (Some(input), Some(method)) = (str_arg(args, "input"), str_arg(args, "method"))
            else {
                return (
                    "Missing required arguments for water-balance: input, method".into(),
                    true,
                );
            };
            cli_args.extend([
                "hydro".into(),
                "water-balance".into(),
                input.into(),
                "--method".into(),
                method.into(),
                "--json".into(),
            ]);
            for key in [
                "area_km2",
                "m_pct",
                "smc",
                "infiltration",
                "recession",
                "sm_init",
                "v_init",
                "whc",
                "st_init",
            ] {
                if let Some(v) = args.get(key).and_then(|v| v.as_f64()) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.to_string()]);
                }
            }
            for key in ["col_month", "col_rain", "col_pet", "col_days"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            if let Some(out) = str_arg(args, "out") {
                cli_args.extend(["--out".into(), out.into()]);
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("design-storm") => {
            let (Some(input), Some(dist), Some(alpha), Some(periods)) = (
                str_arg(args, "input"),
                str_arg(args, "distribution"),
                args.get("alpha").and_then(|v| v.as_f64()),
                str_arg(args, "return_periods"),
            ) else {
                return (
                    "Missing required arguments for design-storm: input (annual maximum CSV), distribution, alpha, return_periods".into(),
                    true,
                );
            };
            cli_args.extend([
                "hydro".into(),
                "design-storm".into(),
                input.into(),
                "--dist".into(),
                dist.into(),
                "--alpha".into(),
                alpha.to_string(),
                "--return-periods".into(),
                periods.into(),
                "--json".into(),
            ]);
            for key in ["durations_h", "col_year", "col_value", "out"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("channel") => {
            let num = |k: &str| args.get(k).and_then(|v| v.as_f64());
            let (Some(shape), Some(slope), Some(depth)) =
                (str_arg(args, "channel_shape"), num("slope"), num("depth_m"))
            else {
                return (
                    "Missing required arguments for channel: channel_shape, slope, depth_m".into(),
                    true,
                );
            };
            cli_args.extend([
                "hydro".into(),
                "channel".into(),
                "--shape".into(),
                shape.into(),
                format!("--slope={slope}"),
                format!("--depth-m={depth}"),
                "--json".into(),
            ]);
            for key in [
                "width_m",
                "side_slope",
                "manning_n",
                "strickler_k",
                "n_bed",
                "n_bank",
                "floodplain_width",
                "bank_height",
                "n_fp",
                "design_q_m3s",
                "v_min",
                "v_max",
            ] {
                if let Some(v) = num(key) {
                    cli_args.push(format!("--{}={v}", key.replace('_', "-")));
                }
            }
            for key in ["lining", "h_range", "out"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            for key in ["economic", "strict"] {
                if args.get(key).and_then(|v| v.as_bool()) == Some(true) {
                    cli_args.push(format!("--{key}"));
                }
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("unit-hydrograph") => {
            let num = |k: &str| args.get(k).and_then(|v| v.as_f64());
            let (Some(method), Some(area), Some(dt)) =
                (str_arg(args, "uh_method"), num("area_km2"), num("dt_h"))
            else {
                return (
                    "Missing required arguments for unit-hydrograph: uh_method, area_km2, dt_h"
                        .into(),
                    true,
                );
            };
            cli_args.extend([
                "hydro".into(),
                "unit-hydrograph".into(),
                "--method".into(),
                method.into(),
                format!("--area-km2={area}"),
                format!("--dt-h={dt}"),
                "--json".into(),
            ]);
            for key in [
                "tc_h",
                "river_km",
                "lc_km",
                "ct",
                "cp",
                "snyder_n",
                "runoff_c",
                "t03_alpha",
                "shape_alpha",
                "shape_beta",
                "tb_ratio",
                "baseflow_m3s",
            ] {
                if let Some(v) = num(key) {
                    cli_args.push(format!("--{}={v}", key.replace('_', "-")));
                }
            }
            if let Some(v) = str_arg(args, "scs_shape") {
                cli_args.extend(["--shape".into(), v.into()]);
            }
            for key in ["lag", "hyetograph", "col_rain", "out"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            if args.get("normalize_volume").and_then(|v| v.as_bool()) == Some(true) {
                cli_args.push("--normalize-volume".into());
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("musle") => {
            let num = |k: &str| args.get(k).and_then(|v| v.as_f64());
            let (Some(area), Some(k), Some(k_unit), Some(ls), Some(c), Some(p)) = (
                num("area_ha"),
                num("k"),
                str_arg(args, "k_unit"),
                num("ls"),
                num("c"),
                num("p"),
            ) else {
                return (
                    "Missing required arguments for musle: area_ha, k, k_unit, ls, c, p (numbers), and input (events CSV) or q_mm + qp".into(),
                    true,
                );
            };
            cli_args.extend(["hydro".into(), "musle".into()]);
            if let Some(input) = str_arg(args, "input") {
                cli_args.push(input.into());
            }
            for key in ["q_mm", "qp"] {
                if let Some(v) = num(key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.to_string()]);
                }
            }
            for (key, v) in [("area-ha", area), ("k", k), ("ls", ls), ("c", c), ("p", p)] {
                cli_args.extend([format!("--{key}"), v.to_string()]);
            }
            cli_args.extend(["--k-unit".into(), k_unit.into(), "--json".into()]);
            for key in ["col_id", "col_q", "col_qp", "out"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("rainfall") => {
            let (Some(input), Some(stations), Some(id_field), Some(catchment), Some(cell)) = (
                str_arg(args, "input"),
                str_arg(args, "stations"),
                str_arg(args, "id_field"),
                str_arg(args, "catchment"),
                args.get("cell").and_then(|v| v.as_f64()),
            ) else {
                return (
                    "Missing required arguments for rainfall: input, stations, id_field, catchment, cell".into(),
                    true,
                );
            };
            cli_args.extend([
                "hydro".into(),
                "rainfall".into(),
                input.into(),
                "--stations".into(),
                stations.into(),
                "--id-field".into(),
                id_field.into(),
                "--catchment".into(),
                catchment.into(),
                "--cell".into(),
                cell.to_string(),
                "--json".into(),
            ]);
            for key in ["fill", "characteristic_field", "na", "col_date", "out"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("cn") => {
            let (Some(input), Some(rain)) = (
                str_arg(args, "input"),
                args.get("rain_mm").and_then(|v| v.as_f64()),
            ) else {
                return (
                    "Missing required arguments for cn: input, rain_mm".into(),
                    true,
                );
            };
            cli_args.extend([
                "hydro".into(),
                "cn".into(),
                input.into(),
                "--rain-mm".into(),
                rain.to_string(),
                "--json".into(),
            ]);
            for key in [
                "cn_field",
                "lulc_field",
                "hsg_field",
                "preset",
                "lookup",
                "dual_hsg",
                "area_field",
                "hsg_layer",
                "raster_out",
                "out",
            ] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            if let Some(arc) = args.get("arc").filter(|v| !v.is_null()) {
                let arc = arc.as_str().map_or_else(|| arc.to_string(), str::to_string);
                cli_args.extend(["--arc".into(), arc]);
            }
            if let Some(v) = args.get("ia_ratio").and_then(|v| v.as_f64()) {
                cli_args.extend(["--ia-ratio".into(), v.to_string()]);
            }
        }
        "geokit_hydro" if str_arg(args, "action") == Some("usle") => {
            let raster = str_arg(args, "dem").is_some() || str_arg(args, "ls").is_some();
            cli_args.extend(["hydro".into(), "usle".into()]);
            match str_arg(args, "input") {
                Some(input) => cli_args.push(input.into()),
                None if raster => {}
                None => {
                    return (
                        "Missing required argument for usle: input (or dem/ls for the raster mode)"
                            .into(),
                        true,
                    )
                }
            }
            cli_args.push("--json".into());
            for key in [
                "dem",
                "ls",
                "slope_length_field",
                "t_field",
                "soil_depth_field",
                "subbasins",
                "aoi",
                "raster_out",
                "r_field",
                "r_csv",
                "r_method",
                "ls_method",
                "rill_ratio",
                "k_field",
                "ls_field",
                "c_field",
                "p_field",
                "solum_field",
                "subbasin_field",
                "id_field",
                "sdr",
                "area_field",
                "out",
            ] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            // `--flag=value`, so a negative number reaches the range checks instead of clap.
            if bool_arg(args, "no_fill") {
                cli_args.push("--no-fill".into());
            }
            for key in ["bulk_density", "ls_m", "ls_n", "max_slope_length"] {
                if let Some(v) = args.get(key).and_then(|v| v.as_f64()) {
                    cli_args.push(format!("--{}={v}", key.replace('_', "-")));
                }
            }
            // A number, a raster or a polygon layer.
            for key in USLE_FACTOR_KEYS {
                let v = match args.get(key) {
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(t)) => t.clone(),
                    _ => continue,
                };
                cli_args.push(format!("--{}={v}", key.replace('_', "-")));
            }
        }
        "geokit_coastal" => {
            let (Some(action), Some(baseline), Some(out)) = (
                str_arg(args, "action"),
                str_arg(args, "baseline"),
                str_arg(args, "out"),
            ) else {
                return (
                    "Missing required arguments: action, baseline, out".into(),
                    true,
                );
            };
            cli_args.extend([
                "coastal".into(),
                action.into(),
                "--baseline".into(),
                baseline.into(),
                "--out".into(),
                out.into(),
                "--json".into(),
            ]);
            for key in ["spacing_m", "length_m", "confidence", "default_unc_m"] {
                if let Some(v) = args.get(key).and_then(|v| v.as_f64()) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.to_string()]);
                }
            }
            for key in [
                "shorelines",
                "shorelines_dir",
                "date_field",
                "unc_field",
                "cast_side",
                "intersect_rule",
            ] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
        }
        "geokit_hydro" => {
            let (Some(action), Some(dem), Some(out)) = (
                str_arg(args, "action"),
                str_arg(args, "dem"),
                str_arg(args, "out"),
            ) else {
                return ("Missing required arguments: action, dem, out".into(), true);
            };
            cli_args.extend([
                "hydro".into(),
                action.into(),
                dem.into(),
                "--out".into(),
                out.into(),
            ]);
            if let Some(th) = args.get("threshold").and_then(|v| v.as_u64()) {
                cli_args.extend(["--threshold".into(), th.to_string()]);
            }
            if let Some(pp) = str_arg(args, "pour_point") {
                cli_args.extend(["--pour-point".into(), pp.into()]);
            }
            if let Some(lv) = str_arg(args, "levels") {
                cli_args.extend(["--levels".into(), lv.into()]);
            }
            if let Some(aoi) = str_arg(args, "aoi") {
                cli_args.extend(["--aoi".into(), aoi.into()]);
            }
            if let Some(sea) = str_arg(args, "sea") {
                cli_args.extend(["--sea".into(), sea.into()]);
            }
            if let Some(p) = args.get("polygons").and_then(|v| v.as_bool()) {
                cli_args.extend(["--polygons".into(), p.to_string()]);
            }
            if let Some(tbl) = str_arg(args, "table") {
                cli_args.extend(["--table".into(), tbl.into()]);
            }
            if action == "flood-inundation" {
                cli_args.push("--json".into());
            }
        }
        "geokit_live" => {
            let Some(action) = str_arg(args, "action") else {
                return ("Missing required argument: action".into(), true);
            };
            cli_args.extend(["live".into(), action.into()]);
            for key in ["map", "layout"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{key}"), v.into()]);
                }
            }
            if bool_arg(args, "activate") {
                cli_args.push("--activate".into());
            }
            if let Some(crs) = args.get("crs").and_then(|v| v.as_u64()) {
                cli_args.extend(["--crs".into(), crs.to_string()]);
            }
            if let Some(o) = str_arg(args, "orientation") {
                cli_args.extend(["--orientation".into(), o.into()]);
            }
            if let Some(mm) = args.get("margin_mm").and_then(|v| v.as_f64()) {
                cli_args.extend(["--margin-mm".into(), mm.to_string()]);
            }
            if let Some(path) = str_arg(args, "path") {
                cli_args.push(path.into());
            }
            if let Some(group) = str_arg(args, "group") {
                if action == "group" {
                    cli_args.push(group.into());
                } else {
                    cli_args.extend(["--group".into(), group.into()]);
                }
            }
            if let Some(names) = args.get("layers").and_then(|v| v.as_array()) {
                for name in names.iter().filter_map(|v| v.as_str()) {
                    cli_args.extend(["--layer".into(), name.into()]);
                }
            }
            if let Some(layer) = str_arg(args, "layer") {
                cli_args.push(layer.into());
            }
            if let Some(pattern) = str_arg(args, "pattern") {
                cli_args.push(pattern.into());
            }
            if let Some(show) = args.get("show").and_then(|v| v.as_bool()) {
                cli_args.extend(["--show".into(), show.to_string()]);
            }
            if let Some(field) = str_arg(args, "field") {
                cli_args.extend(["--field".into(), field.into()]);
            }
            if let Some(m) = str_arg(args, "mode") {
                cli_args.extend(["--mode".into(), m.into()]);
            }
            if let Some(pr) = str_arg(args, "preset") {
                cli_args.extend(["--preset".into(), pr.into()]);
            }
            if let Some(cs) = str_arg(args, "colors") {
                cli_args.extend(["--colors".into(), cs.into()]);
            }
            if let Some(c) = str_arg(args, "color") {
                cli_args.extend(["--color".into(), c.into()]);
            }
            if let Some(cc) = args.get("classes_count").and_then(|v| v.as_u64()) {
                cli_args.extend(["--classes-count".into(), cc.to_string()]);
            }
            if let Some(bm) = str_arg(args, "break_method") {
                cli_args.extend(["--break-method".into(), bm.into()]);
            }
            if let Some(oc) = str_arg(args, "outline_color") {
                cli_args.extend(["--outline-color".into(), oc.into()]);
            }
            if let Some(ow) = args.get("outline_width").and_then(|v| v.as_f64()) {
                cli_args.extend(["--outline-width".into(), ow.to_string()]);
            }
            if let Some(os) = str_arg(args, "outline_style") {
                cli_args.extend(["--outline-style".into(), os.into()]);
            }
            if let Some(w) = args.get("width").and_then(|v| v.as_f64()) {
                cli_args.extend(["--width".into(), w.to_string()]);
            }
            if let Some(sz) = args.get("size").and_then(|v| v.as_f64()) {
                cli_args.extend(["--size".into(), sz.to_string()]);
            }
            if let Some(mk) = str_arg(args, "marker") {
                cli_args.extend(["--marker".into(), mk.into()]);
            }
            if bool_arg(args, "hollow") {
                cli_args.push("--hollow".into());
            }
            if let Some(tr) = args.get("transparency").and_then(|v| v.as_u64()) {
                cli_args.extend(["--transparency".into(), tr.to_string()]);
            }
            if let Some(bl) = str_arg(args, "blend") {
                cli_args.extend(["--blend".into(), bl.into()]);
            }
            if let Some(cl) = str_arg(args, "classes") {
                cli_args.extend(["--classes".into(), cl.into()]);
            }
            if let Some(mn) = args.get("min").and_then(|v| v.as_f64()) {
                cli_args.extend(["--min".into(), mn.to_string()]);
            }
            if let Some(mx) = args.get("max").and_then(|v| v.as_f64()) {
                cli_args.extend(["--max".into(), mx.to_string()]);
            }
            if let Some(mp) = args.get("midpoint").and_then(|v| v.as_f64()) {
                cli_args.extend(["--midpoint".into(), mp.to_string()]);
            }
            if let Some(pos) = str_arg(args, "position") {
                cli_args.extend(["--position".into(), pos.into()]);
            }
            if let Some(v) = str_arg(args, "view") {
                cli_args.extend(["--view".into(), v.into()]);
            }
            if let Some(t) = str_arg(args, "title") {
                cli_args.extend(["--title".into(), t.into()]);
            }
            if let Some(st) = str_arg(args, "subtitle") {
                cli_args.extend(["--subtitle".into(), st.into()]);
            }
            if let Some(s) = str_arg(args, "source") {
                cli_args.extend(["--source".into(), s.into()]);
            }
            if let Some(zl) = str_arg(args, "zoom_layer") {
                cli_args.extend(["--zoom-layer".into(), zl.into()]);
            }
            if let Some(hl) = str_arg(args, "hide_legend") {
                cli_args.extend(["--hide-legend".into(), hl.into()]);
            }
            if let Some(nm) = str_arg(args, "name") {
                cli_args.extend(["--name".into(), nm.into()]);
            }
            if let Some(pad) = args.get("padding").and_then(|v| v.as_f64()) {
                cli_args.extend(["--padding".into(), pad.to_string()]);
            }
            if let Some(sc) = str_arg(args, "scale") {
                cli_args.extend(["--scale".into(), sc.into()]);
            }
            if let Some(h) = args.get("halo").and_then(|v| v.as_bool()) {
                cli_args.extend(["--halo".into(), h.to_string()]);
            }
            if let Some(fs) = args.get("font_size").and_then(|v| v.as_f64()) {
                cli_args.extend(["--font-size".into(), fs.to_string()]);
            }
            if let Some(tpl) = str_arg(args, "template") {
                cli_args.extend(["--template".into(), tpl.into()]);
            }
            if let Some(en) = str_arg(args, "esri_name") {
                cli_args.extend(["--esri-name".into(), en.into()]);
            }
            for key in ["journal", "col", "artwork", "panel"] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{key}"), v.into()]);
                }
            }
            for key in ["width_mm", "height_mm", "font_pt"] {
                if let Some(v) = args.get(key).and_then(Value::as_f64) {
                    cli_args.push(format!("--{}={v}", key.replace('_', "-")));
                }
            }
            if bool_arg(args, "legend") {
                cli_args.push("--legend".into());
            }
            for key in ["declination", "contour_interval"] {
                if let Some(v) = args.get(key).and_then(|v| v.as_f64()) {
                    // `--flag=value`, so a negative declination is not read as a flag.
                    cli_args.push(format!("--{}={v}", key.replace('_', "-")));
                }
            }
            for key in [
                "letter_number",
                "area_layer",
                "basis",
                "signature",
                "unit_layer",
                "section_image",
            ] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            if bool_arg(args, "signature_parties") {
                cli_args.push("--signature-parties".into());
            }
            if let Some(pp) = str_arg(args, "paper") {
                cli_args.extend(["--paper".into(), pp.into()]);
            }
            if let Some(reg) = str_arg(args, "region") {
                cli_args.extend(["--region".into(), reg.into()]);
            }
            if let Some(sn) = str_arg(args, "sheet_number") {
                cli_args.extend(["--sheet-number".into(), sn.into()]);
            }
            if let Some(au) = str_arg(args, "author") {
                cli_args.extend(["--author".into(), au.into()]);
            }
            if let Some(ed) = str_arg(args, "edition") {
                cli_args.extend(["--edition".into(), ed.into()]);
            }
            if let Some(nt) = str_arg(args, "note") {
                cli_args.extend(["--note".into(), nt.into()]);
            }
            if let Some(w) = args.get("logo_width_mm").and_then(Value::as_f64) {
                cli_args.push(format!("--logo-width-mm={w}"));
            }
            if let Some(lg) = str_arg(args, "logo") {
                cli_args.extend(["--logo".into(), lg.into()]);
            }
            if let Some(il) = str_arg(args, "inset_layer") {
                cli_args.extend(["--inset-layer".into(), il.into()]);
            }
            if let Some(ip) = str_arg(args, "inset_petunjuk") {
                cli_args.extend(["--inset-petunjuk".into(), ip.into()]);
            }
            if let Some(gr) = args.get("grid").and_then(|v| v.as_bool()) {
                cli_args.extend(["--grid".into(), gr.to_string()]);
            }
            if let Some(gm) = str_arg(args, "grid_mode") {
                cli_args.extend(["--grid-mode".into(), gm.into()]);
            }
            if let Some(ns) = str_arg(args, "north_style") {
                cli_args.extend(["--north-style".into(), ns.into()]);
            }
            if let Some(lyr) = str_arg(args, "lyr") {
                cli_args.extend(["--lyr".into(), lyr.into()]);
            }
            if let Some(w) = str_arg(args, "where") {
                cli_args.extend(["--where".into(), w.into()]);
            }
            if let Some(out) = str_arg(args, "out") {
                cli_args.extend(["--out".into(), out.into()]);
            }
            if let Some(od) = str_arg(args, "out_dir") {
                cli_args.extend(["--out-dir".into(), od.into()]);
            }
            if let Some(fmt) = str_arg(args, "format") {
                cli_args.extend(["--format".into(), fmt.into()]);
            }
            if let Some(dpi) = args.get("dpi").and_then(|v| v.as_u64()) {
                cli_args.extend(["--dpi".into(), dpi.to_string()]);
            }
            if let Some(tp) = str_arg(args, "title_prefix") {
                cli_args.extend(["--title-prefix".into(), tp.into()]);
            }
            if let Some(rp) = str_arg(args, "region_prefix") {
                cli_args.extend(["--region-prefix".into(), rp.into()]);
            }
            if let Some(re) = str_arg(args, "region_element") {
                cli_args.extend(["--region-element".into(), re.into()]);
            }
            if let Some(te) = str_arg(args, "title_element") {
                cli_args.extend(["--title-element".into(), te.into()]);
            }
            if bool_arg(args, "isolate") {
                cli_args.push("--isolate".into());
            }
            if let Some(o) = str_arg(args, "only") {
                cli_args.extend(["--only".into(), o.into()]);
            }
            if let Some(fp) = str_arg(args, "file_prefix") {
                cli_args.extend(["--file-prefix".into(), fp.into()]);
            }
            if let Some(lim) = args.get("limit").and_then(|v| v.as_u64()) {
                cli_args.extend(["--limit".into(), lim.to_string()]);
            }
            if let Some(tool) = str_arg(args, "tool") {
                cli_args.push(tool.into());
            }
            if let Some(arr) = args.get("args").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        cli_args.push(s.into());
                    }
                }
            }
            push_model_params(args, &mut cli_args);
        }
        "geokit_toolbox" => {
            let (Some(tb_name), Some(out)) = (str_arg(args, "name"), str_arg(args, "out")) else {
                return ("Missing required arguments: name, out".into(), true);
            };
            cli_args.extend([
                "toolbox".into(),
                "create".into(),
                tb_name.into(),
                "--out".into(),
                out.into(),
            ]);
            if let Some(tpl) = str_arg(args, "template") {
                cli_args.extend(["--template".into(), tpl.into()]);
            }
            if bool_arg(args, "force") {
                cli_args.push("--force".into());
            }
        }
        "geokit_pipeline" => {
            let Some(action) = str_arg(args, "action") else {
                return ("Missing required argument: action".into(), true);
            };
            cli_args.extend(["pipeline".into(), action.into()]);
            match action {
                "init" => {
                    if let Some(f) = str_arg(args, "file") {
                        cli_args.extend(["--out".into(), f.into()]);
                    }
                    if bool_arg(args, "force") {
                        cli_args.push("--force".into());
                    }
                }
                "run" => {
                    let Some(f) = str_arg(args, "file") else {
                        return ("Missing required argument: file".into(), true);
                    };
                    cli_args.push(f.into());
                    if bool_arg(args, "dry_run") {
                        cli_args.push("--dry-run".into());
                    }
                    if bool_arg(args, "resume") {
                        cli_args.push("--resume".into());
                    }
                }
                "to-pyt" => {
                    let (Some(f), Some(out)) = (str_arg(args, "file"), str_arg(args, "out")) else {
                        return (
                            "Missing required arguments for to-pyt: file, out".into(),
                            true,
                        );
                    };
                    cli_args.extend([f.into(), "--out".into(), out.into()]);
                    if let Some(nm) = str_arg(args, "name") {
                        cli_args.extend(["--name".into(), nm.into()]);
                    }
                    if bool_arg(args, "force") {
                        cli_args.push("--force".into());
                    }
                }
                "graph" => {
                    let Some(f) = str_arg(args, "file") else {
                        return ("Missing required argument for graph: file".into(), true);
                    };
                    cli_args.push(f.into());
                    if let Some(out) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), out.into()]);
                    }
                    if let Some(dir) = str_arg(args, "direction") {
                        cli_args.extend(["--direction".into(), dir.into()]);
                    }
                    if let Some(t) = str_arg(args, "title") {
                        cli_args.extend(["--title".into(), t.into()]);
                    }
                }
                _ => return (format!("Unknown pipeline action: {action}"), true),
            }
        }
        "geokit_qa" if str_arg(args, "profile").is_some() => {
            cli_args.extend(["qa".into(), "--json".into()]);
            for key in [
                "profile",
                "project",
                "layout",
                "journal",
                "accuracy_json",
                "out",
            ] {
                if let Some(v) = str_arg(args, key) {
                    cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                }
            }
            if bool_arg(args, "strict") {
                cli_args.push("--strict".into());
            }
        }
        "geokit_qa" => {
            let Some(input) = str_arg(args, "input") else {
                return ("Missing required argument: input (or profile)".into(), true);
            };
            cli_args.extend(["qa".into(), input.into(), "--json".into()]);
            if let Some(epsg) = args.get("expected_epsg").and_then(|v| v.as_u64()) {
                cli_args.extend(["--expected-epsg".into(), epsg.to_string()]);
            }
            if let Some(cn) = str_arg(args, "check_nulls") {
                cli_args.extend(["--check-nulls".into(), cn.into()]);
            }
            if bool_arg(args, "check_overlaps") {
                cli_args.push("--check-overlaps".into());
            }
            if bool_arg(args, "strict") {
                cli_args.push("--strict".into());
            }
        }
        "geokit_topo" => {
            let (Some(action), Some(input)) = (str_arg(args, "action"), str_arg(args, "input"))
            else {
                return ("Missing required arguments: action, input".into(), true);
            };
            cli_args.extend(["topo".into(), action.into(), input.into()]);
            if action == "check" {
                cli_args.push("--json".into());
                if let Some(od) = str_arg(args, "out_dir") {
                    cli_args.extend(["--out-dir".into(), od.into()]);
                }
                if bool_arg(args, "strict") {
                    cli_args.push("--strict".into());
                }
            } else if let Some(out) = str_arg(args, "out") {
                cli_args.extend(["--out".into(), out.into()]);
            }
            if let Some(ms) = args.get("min_sliver").and_then(|v| v.as_f64()) {
                cli_args.extend(["--min-sliver".into(), ms.to_string()]);
            }
        }
        "geokit_report" => {
            let (Some(path), Some(out)) = (str_arg(args, "path"), str_arg(args, "out")) else {
                return ("Missing required arguments: path, out".into(), true);
            };
            cli_args.extend(["report".into(), path.into(), "--out".into(), out.into()]);
        }
        "geokit_fetch" => {
            let (Some(src), Some(out)) = (str_arg(args, "source"), str_arg(args, "out")) else {
                return ("Missing required arguments: source, out".into(), true);
            };
            cli_args.extend(["fetch".into(), src.into(), "--out".into(), out.into()]);
            if let Some(aoi) = str_arg(args, "aoi") {
                cli_args.extend(["--aoi".into(), aoi.into()]);
            }
            if let Some(bbox) = str_arg(args, "bbox") {
                cli_args.extend(["--bbox".into(), bbox.into()]);
            }
            if let Some(lyrs) = str_arg(args, "layers") {
                cli_args.extend(["--layers".into(), lyrs.into()]);
            }
            if let Some(st) = str_arg(args, "start") {
                cli_args.extend(["--start".into(), st.into()]);
            }
            if let Some(en) = str_arg(args, "end") {
                cli_args.extend(["--end".into(), en.into()]);
            }
            if let Some(mc) = args.get("max_cloud").and_then(|v| v.as_f64()) {
                cli_args.extend(["--max-cloud".into(), mc.to_string()]);
            }
            if let Some(b) = str_arg(args, "bands") {
                cli_args.extend(["--bands".into(), b.into()]);
            }
            if let Some(p) = str_arg(args, "platform") {
                cli_args.extend(["--platform".into(), p.into()]);
            }
            if let Some(lim) = args.get("limit").and_then(|v| v.as_u64()) {
                cli_args.extend(["--limit".into(), lim.to_string()]);
            }
            if bool_arg(args, "search_only") {
                cli_args.push("--search-only".into());
            }
            if bool_arg(args, "allow_partial") {
                cli_args.push("--allow-partial".into());
            }
            if let Some(yr) = args.get("year").and_then(|v| v.as_u64()) {
                cli_args.extend(["--year".into(), yr.to_string()]);
            }
            if let Some(mt) = args.get("max_tiles").and_then(|v| v.as_u64()) {
                cli_args.extend(["--max-tiles".into(), mt.to_string()]);
            }
            if bool_arg(args, "clip_aoi") {
                cli_args.push("--clip-aoi".into());
            }
            if let Some(epsg) = args.get("epsg").and_then(|v| v.as_u64()) {
                cli_args.extend(["--epsg".into(), epsg.to_string()]);
            }
            if matches!(src, "sentinel" | "landsat" | "worldcover") {
                cli_args.push("--json".into());
            }
        }
        "geokit_webmap" => {
            let Some(out) = str_arg(args, "out") else {
                return ("Missing required argument: out".into(), true);
            };
            cli_args.push("webmap".into());
            let mut pushed_any = false;
            if let Some(arr) = args.get("inputs").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        cli_args.push(s.into());
                        pushed_any = true;
                    }
                }
            }
            if let Some(input) = str_arg(args, "input") {
                cli_args.push(input.into());
                pushed_any = true;
            }
            if !pushed_any {
                return ("Missing required argument: input or inputs".into(), true);
            }
            cli_args.extend(["--out".into(), out.into()]);
            if let Some(f) = str_arg(args, "field") {
                cli_args.extend(["--field".into(), f.into()]);
            }
            if let Some(p) = str_arg(args, "preset") {
                cli_args.extend(["--preset".into(), p.into()]);
            }
            if let Some(t) = str_arg(args, "title") {
                cli_args.extend(["--title".into(), t.into()]);
            }
            if let Some(bm) = str_arg(args, "basemap") {
                cli_args.extend(["--basemap".into(), bm.into()]);
            }
            if let Some(sm) = args.get("simplify").and_then(|v| v.as_f64()) {
                cli_args.extend(["--simplify".into(), sm.to_string()]);
            }
        }
        "geokit_summary" => {
            let (Some(input), Some(gb)) = (str_arg(args, "input"), str_arg(args, "group_by"))
            else {
                return ("Missing required arguments: input, group_by".into(), true);
            };
            cli_args.extend([
                "gp".into(),
                "summary".into(),
                input.into(),
                "--group-by".into(),
                gb.into(),
                "--json".into(),
            ]);
            if let Some(af) = str_arg(args, "area_field") {
                cli_args.extend(["--area-field".into(), af.into()]);
            }
            if let Some(out) = str_arg(args, "out") {
                cli_args.extend(["--out".into(), out.into()]);
            }
        }
        "geokit_daemon" => {
            let Some(action) = str_arg(args, "action") else {
                return ("Missing required argument: action".into(), true);
            };
            cli_args.extend(["daemon".into(), action.into()]);
            match action {
                "start" => {
                    if let Some(m) = args.get("idle_minutes").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--idle-minutes".into(), m.to_string()]);
                    }
                    cli_args.push("--json".into());
                }
                "status" => cli_args.push("--json".into()),
                "stop" => {
                    if let Some(t) = str_arg(args, "target") {
                        cli_args.extend(["--target".into(), t.into()]);
                    }
                }
                _ => return (format!("Unknown daemon action: {action}"), true),
            }
        }
        "geokit_accuracy" => {
            let (Some(action), Some(input)) = (str_arg(args, "action"), str_arg(args, "input"))
            else {
                return ("Missing required arguments: action, input".into(), true);
            };
            cli_args.extend(["accuracy".into(), action.into(), input.into()]);
            match action {
                "sample" => {
                    let (Some(field), Some(out)) = (str_arg(args, "field"), str_arg(args, "out"))
                    else {
                        return (
                            "Missing required arguments for sample: field, out".into(),
                            true,
                        );
                    };
                    cli_args.extend(["--field".into(), field.into(), "--out".into(), out.into()]);
                    if let Some(n) = args.get("total").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--total".into(), n.to_string()]);
                    }
                    if let Some(m) = args.get("min_per_class").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--min-per-class".into(), m.to_string()]);
                    }
                    if let Some(s) = args.get("seed").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--seed".into(), s.to_string()]);
                    }
                }
                "matrix" => {
                    let (Some(pred), Some(rf)) =
                        (str_arg(args, "pred"), str_arg(args, "ref_field"))
                    else {
                        return (
                            "Missing required arguments for matrix: pred, ref_field".into(),
                            true,
                        );
                    };
                    cli_args.extend([
                        "--pred".into(),
                        pred.into(),
                        "--ref-field".into(),
                        rf.into(),
                        "--json".into(),
                    ]);
                    if let Some(out) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), out.into()]);
                    }
                }
                "rmse" => {
                    if let Some(pred) = str_arg(args, "pred") {
                        cli_args.extend(["--pred".into(), pred.into()]);
                    }
                    if let Some(rf) = str_arg(args, "ref_field") {
                        cli_args.extend(["--ref".into(), rf.into()]);
                    }
                    if let Some(px) = str_arg(args, "pred_x") {
                        cli_args.extend(["--pred-x".into(), px.into()]);
                    }
                    if let Some(py) = str_arg(args, "pred_y") {
                        cli_args.extend(["--pred-y".into(), py.into()]);
                    }
                    if let Some(rx) = str_arg(args, "ref_x") {
                        cli_args.extend(["--ref-x".into(), rx.into()]);
                    }
                    if let Some(ry) = str_arg(args, "ref_y") {
                        cli_args.extend(["--ref-y".into(), ry.into()]);
                    }
                    if let Some(sc) = args.get("scale").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--scale".into(), sc.to_string()]);
                    }
                    if let Some(ci) = args.get("contour_interval").and_then(|v| v.as_f64()) {
                        cli_args.push(format!("--contour-interval={ci}"));
                    }
                    if let Some(out) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), out.into()]);
                    }
                    cli_args.push("--json".into());
                }
                "roc" => {
                    let (Some(score), Some(label)) =
                        (str_arg(args, "score"), str_arg(args, "label"))
                    else {
                        return (
                            "Missing required arguments for roc: score, label".into(),
                            true,
                        );
                    };
                    cli_args.extend([
                        "--score".into(),
                        score.into(),
                        "--label".into(),
                        label.into(),
                        "--json".into(),
                    ]);
                    if let Some(pos) = str_arg(args, "positive") {
                        cli_args.extend(["--positive".into(), pos.into()]);
                    }
                    if let Some(out) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), out.into()]);
                    }
                }
                _ => return (format!("Unknown accuracy action: {action}"), true),
            }
        }
        "geokit_survey" => {
            let (Some(action), Some(aoi), Some(out)) = (
                str_arg(args, "action"),
                str_arg(args, "aoi"),
                str_arg(args, "out"),
            ) else {
                return ("Missing required arguments: action, aoi, out".into(), true);
            };
            cli_args.extend([
                "survey".into(),
                action.into(),
                aoi.into(),
                "--out".into(),
                out.into(),
                "--json".into(),
            ]);
            match action {
                "blocks" => {
                    if let Some(s) = args.get("block_size_m").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--block-size-m".into(), s.to_string()]);
                    }
                    if let Some(h) = args.get("block_ha").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--block-ha".into(), h.to_string()]);
                    }
                    if let Some(c) = args.get("cols").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--cols".into(), c.to_string()]);
                    }
                    if let Some(r) = args.get("rows").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--rows".into(), r.to_string()]);
                    }
                    if let Some(ov) = args.get("overlap_m").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--overlap-m".into(), ov.to_string()]);
                    }
                    if bool_arg(args, "split_kml") {
                        cli_args.push("--split-kml".into());
                    }
                }
                "gcp" => {
                    if let Some(g) = args.get("gcp_count").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--gcp-count".into(), g.to_string()]);
                    }
                    if let Some(i) = args.get("icp_count").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--icp-count".into(), i.to_string()]);
                    }
                    if let Some(m) = args.get("margin_m").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--margin-m".into(), m.to_string()]);
                    }
                }
                _ => return (format!("Unknown survey action: {action}"), true),
            }
        }
        "geokit_model" => {
            let Some(action) = str_arg(args, "action") else {
                return ("Missing required argument: action".into(), true);
            };
            cli_args.extend(["model".into(), action.into(), "--json".into()]);
            match action {
                "ahp" => {
                    if let Some(c) = str_arg(args, "criteria") {
                        cli_args.extend(["--criteria".into(), c.into()]);
                    }
                    if let Some(p) = str_arg(args, "pairs") {
                        cli_args.extend(["--pairs".into(), p.into()]);
                    }
                    if let Some(m) = str_arg(args, "matrix") {
                        cli_args.extend(["--matrix".into(), m.into()]);
                    }
                    if let Some(md) = str_arg(args, "method") {
                        cli_args.extend(["--method".into(), md.into()]);
                    }
                    if let Some(cm) = args.get("cr_max").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--cr-max".into(), cm.to_string()]);
                    }
                    if let Some(rs) = str_arg(args, "rasters") {
                        cli_args.extend(["--rasters".into(), rs.into()]);
                    }
                    if let Some(fs) = str_arg(args, "fields") {
                        cli_args.extend(["--fields".into(), fs.into()]);
                    }
                    if let Some(out) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), out.into()]);
                    }
                    if bool_arg(args, "strict") {
                        cli_args.push("--strict".into());
                    }
                }
                "validate" if str_arg(args, "benchmark").is_some() => {
                    let num = |k: &str| args.get(k).and_then(|v| v.as_f64());
                    let (Some(input), Some(bench), Some(pt), Some(bt), Some(pn), Some(bn)) = (
                        str_arg(args, "input"),
                        str_arg(args, "benchmark"),
                        num("pred_threshold"),
                        num("bench_threshold"),
                        str_arg(args, "pred_nodata"),
                        str_arg(args, "bench_nodata"),
                    ) else {
                        return (
                            "Missing required arguments for validate with benchmark: input, benchmark, pred_threshold, bench_threshold, pred_nodata, bench_nodata".into(),
                            true,
                        );
                    };
                    cli_args.extend([
                        input.into(),
                        "--benchmark".into(),
                        bench.into(),
                        format!("--pred-threshold={pt}"),
                        format!("--bench-threshold={bt}"),
                        "--pred-nodata".into(),
                        pn.into(),
                        "--bench-nodata".into(),
                        bn.into(),
                    ]);
                    for key in ["aoi", "agreement_out", "out"] {
                        if let Some(v) = str_arg(args, key) {
                            cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                        }
                    }
                }
                "validate" => {
                    let (Some(input), Some(order), Some(inventory)) = (
                        str_arg(args, "input"),
                        str_arg(args, "class_order"),
                        str_arg(args, "inventory"),
                    ) else {
                        return (
                            "Missing required arguments for validate: input, class_order, inventory, expect, inventory_use".into(),
                            true,
                        );
                    };
                    let (Some(expect), Some(used)) =
                        (str_arg(args, "expect"), str_arg(args, "inventory_use"))
                    else {
                        return (
                            "Missing required arguments for validate: expect, inventory_use".into(),
                            true,
                        );
                    };
                    cli_args.extend([
                        input.into(),
                        "--class-order".into(),
                        order.into(),
                        "--inventory".into(),
                        inventory.into(),
                        "--expect".into(),
                        expect.into(),
                        "--inventory-use".into(),
                        used.into(),
                    ]);
                    for key in [
                        "class_field",
                        "id_field",
                        "out",
                        "inventory_where",
                        "inventory_mode",
                        "aoi",
                        "score",
                    ] {
                        if let Some(v) = str_arg(args, key) {
                            cli_args.extend([format!("--{}", key.replace('_', "-")), v.into()]);
                        }
                    }
                }
                "overlay" => {
                    let (Some(config), Some(out)) = (str_arg(args, "config"), str_arg(args, "out"))
                    else {
                        return (
                            "Missing required arguments for overlay: config, out".into(),
                            true,
                        );
                    };
                    cli_args.extend(["--config".into(), config.into(), "--out".into(), out.into()]);
                    push_overlay_extras(args, &mut cli_args, &["zones", "zone_field", "expect"]);
                }
                _ => return (format!("Unknown model action: {action}"), true),
            }
        }
        "geokit_db" => {
            let Some(action) = str_arg(args, "action") else {
                return ("Missing required argument: action".into(), true);
            };
            cli_args.extend(["db".into(), action.into()]);
            match action {
                "push" => {
                    let Some(input) = str_arg(args, "input") else {
                        return ("Missing required argument for db push: input".into(), true);
                    };
                    cli_args.push(input.into());
                    if let Some(d) = str_arg(args, "dsn") {
                        cli_args.extend(["--dsn".into(), d.into()]);
                    }
                    if let Some(sc) = str_arg(args, "schema") {
                        cli_args.extend(["--schema".into(), sc.into()]);
                    }
                    if let Some(t) = str_arg(args, "table") {
                        cli_args.extend(["--table".into(), t.into()]);
                    }
                    if let Some(srid) = args.get("srid").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--srid".into(), srid.to_string()]);
                    }
                    if let Some(gc) = str_arg(args, "geom_col") {
                        cli_args.extend(["--geom-col".into(), gc.into()]);
                    }
                    if let Some(m) = str_arg(args, "mode") {
                        cli_args.extend(["--mode".into(), m.into()]);
                    }
                    if bool_arg(args, "dry_run") {
                        cli_args.push("--dry-run".into());
                    }
                    cli_args.push("--json".into());
                }
                "pull" => {
                    let Some(out) = str_arg(args, "out") else {
                        return ("Missing required argument for db pull: out".into(), true);
                    };
                    cli_args.extend(["--out".into(), out.into()]);
                    if let Some(d) = str_arg(args, "dsn") {
                        cli_args.extend(["--dsn".into(), d.into()]);
                    }
                    if let Some(t) = str_arg(args, "tables") {
                        cli_args.extend(["--tables".into(), t.into()]);
                    }
                    if bool_arg(args, "all") {
                        cli_args.push("--all".into());
                    }
                    if let Some(sc) = str_arg(args, "schema") {
                        cli_args.extend(["--schema".into(), sc.into()]);
                    }
                    if let Some(to) = str_arg(args, "to") {
                        cli_args.extend(["--to".into(), to.into()]);
                    }
                    if let Some(srid) = args.get("srid").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--srid".into(), srid.to_string()]);
                    }
                    if let Some(w) = str_arg(args, "where") {
                        cli_args.extend(["--where".into(), w.into()]);
                    }
                    if bool_arg(args, "dry_run") {
                        cli_args.push("--dry-run".into());
                    }
                    cli_args.push("--json".into());
                }
                "tables" => {
                    if let Some(d) = str_arg(args, "dsn") {
                        cli_args.extend(["--dsn".into(), d.into()]);
                    }
                    if let Some(sc) = str_arg(args, "schema") {
                        cli_args.extend(["--schema".into(), sc.into()]);
                    }
                    cli_args.push("--json".into());
                }
                _ => return (format!("Unknown db action: {action}"), true),
            }
        }
        "geokit_agri" => {
            let Some(action) = str_arg(args, "action") else {
                return ("Missing required argument: action".into(), true);
            };
            let Some(input) = str_arg(args, "input") else {
                return ("Missing required argument: input".into(), true);
            };
            cli_args.extend(["agri".into(), action.into(), input.into()]);
            match action {
                "eudr-check" => {
                    if let Some(o) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), o.into()]);
                    }
                    if let Some(f) = str_arg(args, "id_field") {
                        cli_args.extend(["--id-field".into(), f.into()]);
                    }
                    if let Some(f) = str_arg(args, "producer_field") {
                        cli_args.extend(["--producer-field".into(), f.into()]);
                    }
                    if let Some(p) = str_arg(args, "producer") {
                        cli_args.extend(["--producer".into(), p.into()]);
                    }
                    if let Some(c) = str_arg(args, "country") {
                        cli_args.extend(["--country".into(), c.into()]);
                    }
                    if let Some(c) = str_arg(args, "commodity") {
                        cli_args.extend(["--commodity".into(), c.into()]);
                    }
                    if let Some(v) = args.get("max_point_ha").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--max-point-ha".into(), v.to_string()]);
                    }
                    if let Some(v) = args.get("min_decimals").and_then(|v| v.as_u64()) {
                        cli_args.extend(["--min-decimals".into(), v.to_string()]);
                    }
                    if let Some(v) = args.get("max_file_mb").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--max-file-mb".into(), v.to_string()]);
                    }
                    if let Some(arr) = args.get("exclude").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(p) = item.as_str() {
                                cli_args.extend(["--exclude".into(), p.into()]);
                            }
                        }
                    }
                    if let Some(v) = args.get("exclude_buffer_m").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--exclude-buffer-m".into(), v.to_string()]);
                    }
                    if let Some(bp) = str_arg(args, "buffer_preset") {
                        cli_args.extend(["--buffer-preset".into(), bp.into()]);
                    }
                    if let Some(pf) = str_arg(args, "peat_depth_field") {
                        cli_args.extend(["--peat-depth-field".into(), pf.into()]);
                    }
                    if let Some(pm) = args.get("peat_min_depth_m").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--peat-min-depth-m".into(), pm.to_string()]);
                    }
                    if bool_arg(args, "skip_plot_overlaps") {
                        cli_args.push("--skip-plot-overlaps".into());
                    }
                    if bool_arg(args, "strict") {
                        cli_args.push("--strict".into());
                    }
                    cli_args.push("--json".into());
                }
                "population" => {
                    if let Some(c) = str_arg(args, "commodity") {
                        cli_args.extend(["--commodity".into(), c.into()]);
                    }
                    if let Some(p) = str_arg(args, "pattern") {
                        cli_args.extend(["--pattern".into(), p.into()]);
                    }
                    if let Some(v) = args.get("spacing_x").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--spacing-x".into(), v.to_string()]);
                    }
                    if let Some(v) = args.get("spacing_y").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--spacing-y".into(), v.to_string()]);
                    }
                    if let Some(f) = str_arg(args, "id_field") {
                        cli_args.extend(["--id-field".into(), f.into()]);
                    }
                    if let Some(arr) = args.get("exclude").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(p) = item.as_str() {
                                cli_args.extend(["--exclude".into(), p.into()]);
                            }
                        }
                    }
                    if let Some(v) = args.get("exclude_buffer_m").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--exclude-buffer-m".into(), v.to_string()]);
                    }
                    if let Some(bp) = str_arg(args, "buffer_preset") {
                        cli_args.extend(["--buffer-preset".into(), bp.into()]);
                    }
                    if let Some(pf) = str_arg(args, "peat_depth_field") {
                        cli_args.extend(["--peat-depth-field".into(), pf.into()]);
                    }
                    if let Some(pm) = args.get("peat_min_depth_m").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--peat-min-depth-m".into(), pm.to_string()]);
                    }
                    if let Some(v) = args.get("unproductive_pct").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--unproductive-pct".into(), v.to_string()]);
                    }
                    if let Some(v) = args.get("reserve_pct").and_then(|v| v.as_f64()) {
                        cli_args.extend(["--reserve-pct".into(), v.to_string()]);
                    }
                    if let Some(o) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), o.into()]);
                    }
                    cli_args.push("--json".into());
                }
                "slope-guide" => {
                    if let Some(sf) = str_arg(args, "slope_field") {
                        cli_args.extend(["--slope-field".into(), sf.into()]);
                    }
                    if let Some(af) = str_arg(args, "area_field") {
                        cli_args.extend(["--area-field".into(), af.into()]);
                    }
                    if let Some(u) = str_arg(args, "units") {
                        cli_args.extend(["--units".into(), u.into()]);
                    }
                    if let Some(b) = str_arg(args, "breaks") {
                        cli_args.extend(["--breaks".into(), b.into()]);
                    }
                    if let Some(o) = str_arg(args, "out") {
                        cli_args.extend(["--out".into(), o.into()]);
                    }
                    cli_args.push("--json".into());
                }
                _ => return (format!("Unknown agri action: {action}"), true),
            }
        }
        _ => return (format!("Unknown tool: {name}"), true),
    }

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return (format!("Failed to locate geokit executable: {e}"), true),
    };

    match Command::new(exe)
        .args(&cli_args)
        .env("NO_COLOR", "1")
        .env(MCP_CHILD_ENV, "1")
        // Audit S10: overwrite comes only from the tool's own argument, behind the gate.
        .env_remove("GEOKIT_OVERWRITE")
        .output()
    {
        Ok(output) => {
            const MAX_MCP_OUTPUT_BYTES: usize = 1024 * 1024;
            let stdout_str = String::from_utf8_lossy(&output.stdout);
            let stderr_str = String::from_utf8_lossy(&output.stderr);
            let mut combined = if stderr_str.trim().is_empty() {
                stdout_str.into_owned()
            } else if stdout_str.trim().is_empty() {
                stderr_str.into_owned()
            } else {
                format!("{stdout_str}\n--- stderr ---\n{stderr_str}")
            };
            if combined.len() > MAX_MCP_OUTPUT_BYTES {
                let mut cut = MAX_MCP_OUTPUT_BYTES;
                while !combined.is_char_boundary(cut) && cut > 0 {
                    cut -= 1;
                }
                combined.truncate(cut);
                combined.push_str("\n...[output truncated at 1 MB safety limit]");
            }
            (combined, !output.status.success())
        }
        Err(e) => (format!("Failed to run geokit: {e}"), true),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_dangerous_gp_tool, is_plain_gp_tool_name};

    #[test]
    fn test_gp_tool_name_must_be_plain_s5() {
        for t in ["Buffer_analysis", "Slope_sa", "delete"] {
            assert!(is_plain_gp_tool_name(t), "{t:?} is a plain name");
        }
        for t in [
            "",
            " Delete_management",
            "Delete_management ",
            "\u{1f}Delete_management",
            "management.Delete",
            "arcpy.Delete_management",
            "_Delete",
            "1Delete",
            "Dеlete", // Cyrillic 'е'
        ] {
            assert!(!is_plain_gp_tool_name(t), "{t:?} must be refused");
        }
    }

    #[test]
    fn test_mcp_overwrite_gate_s10() {
        use super::mcp_overwrite_refusal;
        let msg = mcp_overwrite_refusal(true, false, "--overwrite").expect("refused");
        assert!(msg.contains("GEOKIT_MCP_ALLOW_OVERWRITE=1"), "{msg}");
        assert!(mcp_overwrite_refusal(true, true, "--overwrite").is_none());
        assert!(mcp_overwrite_refusal(false, false, "--overwrite").is_none());
    }

    #[test]
    fn test_dangerous_gp_tool_deny_list_s5() {
        for t in [
            "Delete_management",
            "DeleteFeatures",
            "delete",
            "RemoveJoin_management",
            "TruncateTable",
            "ImportToolbox",
            "CalculateField_management",
            "CalculateValue_management",
            "ExecuteSQL",
        ] {
            assert!(is_dangerous_gp_tool(t), "{t} must be blocked");
        }
        for t in [
            "Buffer_analysis",
            "CalculateGeometryAttributes_management",
            "Dissolve",
            "Slope_sa",
            "Execute",
            "Select_analysis",
            "",
        ] {
            assert!(!is_dangerous_gp_tool(t), "{t} must not be blocked");
        }
    }

    #[test]
    fn test_all_mcp_tools_have_annotations() {
        use super::tool_definitions;
        let defs = tool_definitions();
        let tools = defs.as_array().expect("tool_definitions returns array");
        assert_eq!(tools.len(), 28, "expected 28 MCP tools");

        let mut seen = std::collections::HashSet::new();
        for tool in tools {
            let name = tool["name"].as_str().expect("tool name");
            assert!(seen.insert(name.to_string()), "duplicate tool {name}");
            let ann = tool["annotations"]
                .as_object()
                .unwrap_or_else(|| panic!("{name} missing annotations"));
            for key in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    ann.get(key).and_then(|v| v.as_bool()).is_some(),
                    "{name} annotation {key} must be bool"
                );
            }
        }

        // Verify key hint categories
        let by_name = |target: &str| -> &serde_json::Value {
            tools
                .iter()
                .find(|t| t["name"].as_str() == Some(target))
                .unwrap_or_else(|| panic!("missing tool {target}"))
        };
        assert_eq!(by_name("geokit_doctor")["annotations"]["readOnlyHint"], true);
        assert_eq!(by_name("geokit_audit")["annotations"]["readOnlyHint"], true);
        assert_eq!(by_name("geokit_clean")["annotations"]["destructiveHint"], true);
        assert_eq!(by_name("geokit_organize")["annotations"]["destructiveHint"], true);
        assert_eq!(by_name("geokit_sanitize")["annotations"]["destructiveHint"], true);
        assert_eq!(by_name("geokit_db")["annotations"]["destructiveHint"], true);
        assert_eq!(by_name("geokit_db")["annotations"]["openWorldHint"], true);
        assert_eq!(by_name("geokit_fetch")["annotations"]["openWorldHint"], true);
        assert_eq!(by_name("geokit_webmap")["annotations"]["openWorldHint"], true);
    }

    #[test]
    fn test_readonly_mcp_call_coverage_for_remaining_tools() {
        use super::is_readonly_mcp_call;
        use serde_json::json;

        // Pure read-only & conditional read-only tools
        assert!(is_readonly_mcp_call("geokit_audit", &json!({"path": "."})));
        assert!(is_readonly_mcp_call("geokit_qa", &json!({"input": "a.shp"})));
        assert!(!is_readonly_mcp_call("geokit_qa", &json!({"input": "a.shp", "out": "r.md"})));
        assert!(is_readonly_mcp_call("geokit_summary", &json!({"input": "a.shp"})));
        assert!(!is_readonly_mcp_call("geokit_summary", &json!({"input": "a.shp", "out": "s.md"})));
        assert!(is_readonly_mcp_call("geokit_survey", &json!({"action": "blocks", "aoi": "a.shp"})));
        assert!(!is_readonly_mcp_call("geokit_survey", &json!({"action": "blocks", "aoi": "a.shp", "out": "out_dir"})));
        assert!(is_readonly_mcp_call("geokit_accuracy", &json!({"action": "ce90", "input": "a.csv"})));
        assert!(!is_readonly_mcp_call("geokit_accuracy", &json!({"action": "sample", "input": "a.shp"})));
        assert!(is_readonly_mcp_call("geokit_topo", &json!({"action": "check", "input": "a.shp"})));
        assert!(!is_readonly_mcp_call("geokit_topo", &json!({"action": "repair", "input": "a.shp"})));
        assert!(is_readonly_mcp_call("geokit_daemon", &json!({"action": "status"})));
        assert!(!is_readonly_mcp_call("geokit_daemon", &json!({"action": "start"})));
        assert!(is_readonly_mcp_call("geokit_fetch", &json!({"action": "landsat", "search_only": true})));
        assert!(!is_readonly_mcp_call("geokit_fetch", &json!({"action": "landsat"})));
        assert!(is_readonly_mcp_call("geokit_organize", &json!({"path": ".", "dry_run": true})));
        assert!(!is_readonly_mcp_call("geokit_organize", &json!({"path": "."})));
        assert!(is_readonly_mcp_call("geokit_sanitize", &json!({"path": ".", "dry_run": true})));
        assert!(!is_readonly_mcp_call("geokit_sanitize", &json!({"path": "."})));
        assert!(is_readonly_mcp_call("geokit_hydro", &json!({"action": "soil-k", "sand": 40.0, "silt": 40.0, "clay": 20.0})));

        // Write/mutating tools always refused under GEOKIT_MCP_READONLY
        for write_tool in [
            "geokit_hazard",
            "geokit_insar",
            "geokit_layout",
            "geokit_toolbox",
            "geokit_webmap",
        ] {
            assert!(!is_readonly_mcp_call(write_tool, &json!({})), "{write_tool} must not be read-only");
        }
    }
}
