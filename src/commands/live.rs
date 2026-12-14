use anyhow::{bail, Context, Result};
use clap::Subcommand;
use colored::Colorize;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use walkdir::WalkDir;

use crate::engine::abs_string;

const ARCMAP_ADDIN_BYTES: &[u8] = include_bytes!("../../addin/arcmap/geokit-arcmap.esriaddin");
const PRO_BRIDGE_SCRIPT: &str = include_str!("../../scripts/arcgis_pro_live_bridge.py");
const PRO_LAYOUT_SCRIPT: &str = include_str!("../../scripts/arcgis_pro_layout_perkabig.py");
const PRO_PERKABIG_GEOMETRY_SCRIPT: &str =
    include_str!("../../scripts/arcgis_pro_layout_perkabig_geometry.py");
const PRO_ESRI_LAYOUT_SCRIPT: &str = include_str!("../../scripts/arcgis_pro_layout_esri.py");
const PRO_SNI_LAYOUT_SCRIPT: &str = include_str!("../../scripts/arcgis_pro_layout_sni.py");
const PRO_SNI_SPECS_SCRIPT: &str = include_str!("../../scripts/arcgis_pro_layout_sni_specs.py");
const PRO_GEOLOGI_LAYOUT_SCRIPT: &str = include_str!("../../scripts/arcgis_pro_layout_geologi.py");
const PRO_FIGURE_LAYOUT_SCRIPT: &str = include_str!("../../scripts/arcgis_pro_layout_figure.py");
/// Scales the standards set: SNI 6502 parts 1-4 and Perdirjen PKTL P.6/2017 (Tabel 3, p. 11).
const RBI_SCALES: [u32; 4] = [10_000, 25_000, 50_000, 250_000];
const KLHK_SCALES: [u32; 4] = [25_000, 50_000, 100_000, 250_000];
/// SNI 13-4691-1998 butir 1.4(2) and 2.7: the large-scale systematic geological maps.
const GEOLOGI_SCALES: [u32; 4] = [25_000, 50_000, 100_000, 250_000];
/// Source of `Install/geokit_addin.py` inside the embedded .esriaddin
/// (tests/python_runner_checks.py keeps the two identical).
const ARCMAP_ADDIN_SOURCE: &str = include_str!("../../addin/arcmap/Install/geokit_addin.py");

#[derive(Debug, Subcommand)]
pub enum LiveCommand {
    /// Install the GeoKit Live-UI Python Add-In (.esriaddin) into ArcMap 10.1-10.8 automatically
    InstallAddin {
        /// ArcMap version (e.g. 10.5, 10.7, 10.8; defaults to auto-detecting all installed Desktop10.x)
        #[arg(long)]
        version: Option<String>,
    },
    /// Extract the ArcGIS Pro 2.x/3.x Live-UI TCP Bridge script & 1-click .pyt Toolbox (works with `geokit live`!)
    InstallProBridge {
        /// Optional target directory (defaults to %USERPROFILE%\.geokit\pro)
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Ping the live ArcMap 10.x window to check connection and active map state
    Ping {
        /// Live bridge TCP port (default: 9877)
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// List all layers currently loaded in the open ArcMap window
    Layers {
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Inspect fields, CRS, feature count, and sample rows of a layer currently in ArcMap
    LayerInfo {
        /// Layer name in ArcMap Table of Contents
        layer: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Add a shapefile, raster, .lyr, .gdb feature class, or an entire folder of layers live onto ArcMap
    Add {
        /// Dataset path or folder containing .shp/.tif/.lyr files (missing .shp extension is auto-resolved)
        path: PathBuf,
        /// Put the layer(s) in this group layer, created if missing; nest with `/`
        /// (e.g. "02 Turunan/Indeks Satelit"). ArcMap needs the group to exist already.
        #[arg(long)]
        group: Option<String>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Load a whole layer tree (groups, order, names, visibility, styles) from a .json/.toml manifest
    AddManifest {
        /// Manifest file; items are listed top to bottom as in the Contents pane, and relative
        /// paths start from the manifest's folder (or its `base_dir`)
        manifest: PathBuf,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Create a group layer (nest with `/`) and optionally move existing layers into it
    Group {
        /// Group path, e.g. "05 Hasil" or "02 Turunan/Indeks Satelit"
        group: String,
        /// Layer to move into the group (exact TOC name; repeat for several)
        #[arg(long = "layer")]
        layers: Vec<String>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Remove a layer by name from the open ArcMap map
    Remove {
        /// Layer name in ArcMap Table of Contents
        layer: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Toggle layer visibility (on/off) live in the open ArcMap map
    Visible {
        /// Layer name in ArcMap Table of Contents
        layer: String,
        /// Show (true) or hide (false)
        #[arg(long, action = clap::ArgAction::Set)]
        show: bool,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Set or clear a SQL definition query on a layer live in ArcMap
    DefinitionQuery {
        /// Layer name in ArcMap Table of Contents
        layer: String,
        /// SQL WHERE filter (pass empty string "" to clear)
        #[arg(long = "where")]
        where_clause: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Apply a .lyr symbology file live onto a layer in ArcMap
    Symbology {
        /// Target layer name in ArcMap Table of Contents
        layer: String,
        /// Path to source .lyr style file
        #[arg(long = "lyr")]
        lyr_file: PathBuf,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Rename a layer in the ArcMap Table of Contents (cleans up names shown in the Layout Legend!)
    Rename {
        /// Current layer name in ArcMap TOC
        layer: String,
        /// Clean display name (e.g. "Tingkat Kerawanan Banjir" or "Jaringan Sungai")
        #[arg(long)]
        name: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Toggle map labels (with optional white halo & readable font size) live on a layer in ArcMap
    Labels {
        /// Layer name in ArcMap Table of Contents
        layer: String,
        /// Show (true) or hide (false) labels
        #[arg(long, action = clap::ArgAction::Set)]
        show: bool,
        /// Optional attribute field name to label (e.g. NAMOBJ)
        #[arg(long)]
        field: Option<String>,
        /// Add a crisp white halo mask around labels for legibility over dark fills (default: true)
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        halo: bool,
        /// Label font size in points (default: 8.5)
        #[arg(long, default_value_t = 8.5)]
        font_size: f64,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Zoom the live ArcMap map view to a layer (with smart breathing-room padding & optional standard scale snap)
    Zoom {
        /// Layer name to zoom to (omit for full extent)
        layer: Option<String>,
        /// Fractional margin around extent (default: 0.12 = 12% breathing room so polygons never clip frame edges)
        #[arg(long, default_value_t = 0.12)]
        padding: f64,
        /// Optional scale denominator or "auto" to snap up to the next standard scale (1:5k, 10k, 25k, 50k, 75k, 100k, ... 1:1M)
        #[arg(long)]
        scale: Option<String>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// ArcGIS Pro: create an empty map in the open project
    CreateMap {
        /// Name of the new map (must not exist yet)
        #[arg(long)]
        name: String,
        /// Open the new map's view and make it active
        #[arg(long)]
        activate: bool,
        /// Coordinate system of the new map as an EPSG/Esri WKID, e.g. 32748 (UTM 48S); without it Pro uses its basemap's Web Mercator
        #[arg(long)]
        crs: Option<u32>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// ArcGIS Pro: set the coordinate system of --map (or the active map); layers are projected on the fly
    MapCrs {
        /// EPSG/Esri WKID, e.g. 32748 for WGS 84 / UTM zone 48S
        #[arg(long)]
        crs: u32,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// ArcGIS Pro: create a layout page with one map frame showing --map (or the active map), zoomed to its layers
    CreateLayout {
        /// Name of the new layout (must not exist yet)
        #[arg(long)]
        name: String,
        /// Paper size (ISO 216)
        #[arg(long, default_value = "a4", value_parser = ["a4", "a3", "a2", "a1", "a0"])]
        paper: String,
        #[arg(long, default_value = "landscape", value_parser = ["landscape", "portrait"])]
        orientation: String,
        /// Page margin around the map frame in millimetres
        #[arg(long, default_value_t = 10.0)]
        margin_mm: f64,
        /// Open the new layout's view and make it active
        #[arg(long)]
        activate: bool,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// ArcGIS Pro: open a map or layout view by name and make it active
    Activate {
        /// Exact name of a map or layout
        #[arg(long)]
        name: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// ArcGIS Pro: list the models / script tools of a toolbox (.atbx, .tbx, .pyt) and their parameters
    ModelInfo {
        /// Toolbox file (.atbx, .tbx or .pyt)
        toolbox: PathBuf,
        /// Only this tool (name as listed, e.g. Model1)
        tool: Option<String>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// ArcGIS Pro: run a ModelBuilder model or script tool in the open project and add its outputs to the map
    ModelRun {
        /// Toolbox file (.atbx, .tbx or .pyt)
        toolbox: PathBuf,
        /// Tool name as listed by `geokit live model-info` (e.g. Model1)
        tool: String,
        /// Parameter as NAME=VALUE, repeatable (names from `geokit live model-info`)
        #[arg(long = "param", value_name = "NAME=VALUE")]
        params: Vec<String>,
        /// Do not add the outputs to the map
        #[arg(long)]
        no_add: bool,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Select features live in ArcMap using an SQL WHERE clause (e.g. "KELAS = 'Hutan'")
    Select {
        /// Layer name in ArcMap
        layer: String,
        /// SQL WHERE expression
        #[arg(long = "where")]
        where_clause: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Clear feature selection live in ArcMap
    ClearSelection {
        /// Optional layer name (omit to clear all layers)
        layer: Option<String>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Export the currently open ArcMap view/layout directly to PNG, JPG, or PDF
    Export {
        /// Output image or PDF path
        #[arg(short, long)]
        out: PathBuf,
        /// Resolution in DPI (default: 300 — print-ready cartographic standard)
        #[arg(long, default_value_t = 300)]
        dpi: u32,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Save the currently open ArcMap document (or save a copy to --out)
    Save {
        /// Optional path to save a copy: .aprx on ArcGIS Pro, .mxd on ArcMap. An existing file needs --overwrite
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Search available ArcToolbox tools inside live ArcMap (e.g. `geokit live tools clip`)
    Tools {
        /// Wildcard/keyword filter (e.g. "buffer", "*_sa", "clip")
        #[arg(default_value = "*")]
        pattern: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Show exact parameter usage syntax for any ArcToolbox tool (e.g. Buffer_analysis, Fill_sa)
    ToolUsage {
        /// Exact ArcPy tool name
        tool: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Full ArcObjects COM cartography styling live in ArcMap (unlimited N classes, custom RGB, lines, points, boundaries, rasters!)
    Style {
        /// Target layer name in ArcMap Table of Contents
        layer: String,
        /// Attribute field to symbolize (omit for single-symbol lines/points/boundaries or rasters)
        #[arg(long)]
        field: Option<String>,
        /// Renderer mode: auto, unique (N categories), graduated (numeric breaks), single, stretch, or raster
        #[arg(long, default_value = "auto")]
        mode: String,
        /// Color preset: hazard, hazard5, hazard-pastel, viridis, blue, earth, terrain, gray, category, klhk (23-class Indonesian Land Cover), stream, road, boundary, point, or colorbrewer-<scheme> (ColorBrewer 2.0, e.g. colorbrewer-ylorrd, colorbrewer-blues, colorbrewer-set2: the palette made for the layer's class count; graduated and unique modes)
        #[arg(long, default_value = "hazard")]
        preset: String,
        /// Custom comma-separated hex color stops (e.g. "#2E7D32,#81C784,#FFF176,#FFA726,#D32F2F")
        #[arg(long)]
        colors: Option<String>,
        /// Single hex color (for single/stream/road/point/boundary mode, e.g. "#0288D1")
        #[arg(long)]
        color: Option<String>,
        /// Number of classes for graduated numeric breaks (default: 5)
        #[arg(long, default_value_t = 5)]
        classes_count: usize,
        /// Break method for graduated mode: quantile, equal, or jenks (Natural Breaks)
        #[arg(long, default_value = "quantile")]
        break_method: String,
        /// Outline color in hex (e.g. "#37474F" or "#FFFFFF")
        #[arg(long)]
        outline_color: Option<String>,
        /// Outline width in points (default: 0.0 = clean borderless fill)
        #[arg(long, default_value_t = 0.0)]
        outline_width: f64,
        /// Line/outline dash style: solid, dash, dot, dashdot, admin-kab, admin-kec, admin-desa (default: solid)
        #[arg(long, default_value = "solid")]
        outline_style: String,
        /// Line width in points for polyline layers (default: 1.4)
        #[arg(long, default_value_t = 1.4)]
        width: f64,
        /// Marker size in points for point layers (default: 7.0)
        #[arg(long, default_value_t = 7.0)]
        size: f64,
        /// Marker shape for point layers: circle, square, diamond, cross, x (default: circle)
        #[arg(long, default_value = "circle")]
        marker: String,
        /// Hollow polygon fill (transparent inside, outline only — great for admin boundaries)
        #[arg(long)]
        hollow: bool,
        /// Layer transparency percentage 0-100 (e.g. 30 to blend over hillshade/basemap)
        #[arg(long)]
        transparency: Option<u8>,
        /// ArcGIS Pro: layer blend mode. multiply darkens by the layers below, so a coloured raster
        /// over a hillshade keeps its legend colours on flat ground and shows relief on slopes;
        /// normal resets it
        #[arg(long, value_parser = ["normal", "multiply"])]
        blend: Option<String>,
        /// Optional comma-separated ordered class names (e.g. "Sangat Rendah,Rendah,Sedang,Tinggi,Sangat Tinggi")
        #[arg(long)]
        classes: Option<String>,
        /// Minimum stretch value for continuous raster symbology (`--mode stretch` / `--mode raster`)
        #[arg(long, allow_hyphen_values = true)]
        min: Option<f64>,
        /// Maximum stretch value for continuous raster symbology (`--mode stretch` / `--mode raster`)
        #[arg(long, allow_hyphen_values = true)]
        max: Option<f64>,
        /// Midpoint hinge value for diverging continuous raster stretch (must satisfy min < midpoint < max)
        #[arg(long, allow_hyphen_values = true)]
        midpoint: Option<f64>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Move a layer to the top or bottom of the ArcMap Table of Contents
    Order {
        /// Layer name in ArcMap Table of Contents
        layer: String,
        /// Target stack position: top or bottom
        #[arg(long, default_value = "top")]
        position: String,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Build a layout (PerKaBIG No. 3/2016; on ArcGIS Pro also RBI after SNI 6502, KLHK after Perdirjen PKTL P.6/2017, or an Esri template from your Pro install) or update layout view/text live
    Layout(Box<LayoutArgs>),
    /// Run ANY ArcToolbox tool inside the live ArcMap window (auto-checks out Spatial/3D/Network extensions)
    RunGp {
        /// ArcPy tool name (e.g. Buffer_analysis, Clip_analysis, Slope_sa, Dissolve_management)
        tool: String,
        /// Tool arguments in order; on ArcGIS Pro an argument that is exactly a layer's name is replaced by its data source
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
    /// Batch-export an Atlas / Map Series (one map per unique feature value, e.g. per Kecamatan or Desa)
    Atlas {
        /// Index polygon/feature layer name in Table of Contents (e.g. "Batas_Kecamatan")
        layer: String,
        /// Attribute field defining each atlas page (e.g. KECAMATAN, NAMOBJ, WADMKC, BLOK_ID)
        #[arg(long)]
        field: String,
        /// Output directory for exported atlas maps (one file per unique value)
        #[arg(short, long)]
        out_dir: PathBuf,
        /// Export format: pdf, png, or jpg (default: pdf)
        #[arg(long, default_value = "pdf", value_parser = ["pdf", "png", "jpg"])]
        format: String,
        /// Export resolution in DPI (default: 300 — print-ready PerKaBIG standard)
        #[arg(long, default_value_t = 300)]
        dpi: u32,
        /// Fractional padding margin around each page extent (default: 0.12 = 12% breathing room)
        #[arg(long, default_value_t = 0.12)]
        padding: f64,
        /// Optional scale denominator or "auto" to snap each page to standard cartographic scales
        #[arg(long)]
        scale: Option<String>,
        /// Optional title prefix (e.g. "PETA KERAWANAN LONGSOR")
        #[arg(long)]
        title_prefix: Option<String>,
        /// Optional prefix prepended to each page value in the region label (e.g. "KECAMATAN ")
        #[arg(long)]
        region_prefix: Option<String>,
        /// Layout text element name for the page/region label (auto-detects PerKaBIG lbl_nama_wilayah if omitted)
        #[arg(long)]
        region_element: Option<String>,
        /// Layout text element name for the map title (auto-detects lbl_judul if omitted)
        #[arg(long)]
        title_element: Option<String>,
        /// Filter index layer via definition query on each page so only the active feature is visible
        #[arg(long)]
        isolate: bool,
        /// Optional comma-separated subset of field values to export (e.g. "Area A,Area B")
        #[arg(long)]
        only: Option<String>,
        /// Optional filename prefix (e.g. "peta_kerawanan_" -> "peta_kerawanan_Area_A.pdf")
        #[arg(long)]
        file_prefix: Option<String>,
        /// Optional maximum number of pages to export (useful for previewing first N pages)
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
        port: u16,
    },
}

/// Flags of `live layout` (boxed in `LiveCommand`: the largest variant by far).
#[derive(Debug, clap::Args)]
pub struct LayoutArgs {
    /// View mode: layout or data
    #[arg(long)]
    view: Option<String>,
    /// Built-in layout generator: "perkabig" (strict PerKaBIG No. 3 Tahun 2016 7-section layout), "rbi" (SNI 6502 peta rupa bumi, Lampiran D; needs --scale), "klhk" (Perdirjen PKTL P.6/2017 peta LHK, Tabel 3; needs --scale), "geologi" (SNI 13-4691-1998 large-scale geological map, Gambar 7, portrait; needs --scale) "esri" (a template from your own ArcGIS Pro installation, see --esri-name) or "figure" (a journal figure: page as wide as the journal column, map, grid, scale bar and north arrow; see --journal). rbi, klhk, geologi, esri and figure are ArcGIS Pro only
    #[arg(long)]
    template: Option<String>,
    /// Esri template for --template esri: a .pagx file name without extension from your ArcGIS Pro installation (e.g. "Title Bar A4 Landscape", "Summary A4 Portrait", "A3 Landscape"); an unknown name lists the available ones. ArcGIS Pro only
    #[arg(long)]
    esri_name: Option<String>,
    /// Paper size. perkabig: a4 (default, 29.7x21.0 cm), a3, a2 (ArcGIS Pro only), a1 or a0; PerKaBIG 3/2016 itself sets A0 and A1 landscape only. rbi, klhk and geologi: sni (default: the size the standard sets, e.g. 82.5x52.5 cm for RBI 1:25.000, 80x60 cm for KLHK 1:50.000, 65x100 cm portrait for geologi) or an A size (portrait for geologi)
    #[arg(long, value_parser = ["sni", "a4", "a3", "a2", "a1", "a0"])]
    paper: Option<String>,
    /// Page orientation for perkabig template; portrait (ArcGIS Pro only, not in PerKaBIG 3/2016) puts the information panel below the map in three columns; auto (ArcGIS Pro only) takes the one that shows the map area at the larger scale (a tie keeps landscape)
    #[arg(long, default_value = "landscape", value_parser = ["landscape", "portrait", "auto"])]
    orientation: String,
    /// Map type title text (e.g. "PETA KERAWANAN BENCANA")
    #[arg(long)]
    title: Option<String>,
    /// Region / study area name (bold header line 3, e.g. "KABUPATEN KENDAL")
    #[arg(long)]
    region: Option<String>,
    /// Optional BIG sheet number in blue (e.g. "Lembar: 33.24.01.2001")
    #[arg(long)]
    sheet_number: Option<String>,
    /// Subtitle text (shown in BIG blue when sheet_number is omitted)
    #[arg(long)]
    subtitle: Option<String>,
    /// Data source & map history text
    #[arg(long)]
    source: Option<String>,
    /// Map author / publisher / institution name (PerKaBIG Section 5)
    #[arg(long)]
    author: Option<String>,
    /// Map edition & year text (default: "Edisi 1 - Tahun 2026")
    #[arg(long)]
    edition: Option<String>,
    /// Optional footer note / disclaimer (defaults to official PerKaBIG disclaimer)
    #[arg(long)]
    note: Option<String>,
    /// Optional PNG logo for the institution block (perkabig on ArcGIS Pro and ArcMap: 1.5 cm wide on A1 and 3 cm on A0 by PerKaBIG 3/2016 Tabel D-1; on Pro also the klhk template)
    #[arg(long)]
    logo: Option<PathBuf>,
    /// perkabig on A2, A3 or A4: logo width in mm (required with --logo there: PerKaBIG sets it for A1 and A0 only)
    #[arg(long, requires = "logo")]
    logo_width_mm: Option<f64>,
    /// Optional context polygon shapefile (e.g. Province boundaries) to build an automatic DIAGRAM LOKASI inset map with red extent box!
    #[arg(long)]
    inset_layer: Option<PathBuf>,
    /// Optional local context polygon shapefile (e.g. Regency/District boundaries) to add the left PETUNJUK LETAK PETA inset box (PerKaBIG Lampiran D dual insets!)
    #[arg(long)]
    inset_petunjuk: Option<PathBuf>,
    /// Optional layer name to zoom the map frame extent to
    #[arg(long)]
    zoom_layer: Option<String>,
    /// Comma-separated layer names to remove from the Layout Legend (e.g. "hillshade,Basemap")
    #[arg(long)]
    hide_legend: Option<String>,
    /// Add grid/graticule on the MapFrame (default: true for perkabig template)
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    grid: bool,
    /// Grid mode for perkabig layout: utm (default black UTM), dms (blue WGS84 DMS), or dual (RBI Cetak UTM + blue DMS ticks!)
    #[arg(long, default_value = "utm")]
    grid_mode: String,
    /// North arrow style for perkabig layout: big (default Indonesian 'U' Gambar D.5 vector arrow) or classic (compass rose)
    #[arg(long, default_value = "big")]
    north_style: String,
    /// Map scale denominator for rbi (10000, 25000, 50000, 250000: SNI 6502), klhk (25000, 50000, 100000, 250000: Perdirjen PKTL P.6/2017) and geologi (25000, 50000, 100000, 250000: SNI 13-4691-1998)
    #[arg(long)]
    scale: Option<u32>,
    /// Magnetic declination in degrees, east positive, for the rbi and geologi north diagram (US/UG/UM); without it the declination is left to fill in by hand
    #[arg(long, allow_hyphen_values = true)]
    declination: Option<f64>,
    /// Contour interval of your contour data in metres, for the rbi projection block (left out when not given; a value other than the SNI interval is warned about)
    #[arg(long)]
    contour_interval: Option<f64>,
    /// Letter number and date for klhk (item 2, maps attached to a letter)
    #[arg(long)]
    letter_number: Option<String>,
    /// Polygon layer of the map whose area klhk prints as "Luas Areal" (computed in UTM, ha with the Perdirjen's decimals)
    #[arg(long)]
    area_layer: Option<String>,
    /// Legal basis of the map for klhk ("Dasar pembuatan peta", item 12); the base map source for geologi (item 10)
    #[arg(long)]
    basis: Option<String>,
    /// Signature block text for klhk item 15 (place and date, position, name); without it the box is left to fill in by hand
    #[arg(long)]
    signature: Option<String>,
    /// Add the klhk row for signatures of the parties under map and panel (Gambar 11, +15 cm)
    #[arg(long)]
    signature_parties: bool,
    /// Layer of the map with the geological units, listed under geologi item 5 (Uraian satuan); every other layer goes to item 6 (Simbol)
    #[arg(long)]
    unit_layer: Option<String>,
    /// Your own cross-section picture (PNG/JPG) for geologi item 9; without it the box is left to fill in by hand
    #[arg(long)]
    section_image: Option<PathBuf>,
    /// figure: journal whose rules apply: elsevier, nature, springer, iop, wiley, mdpi, tf, forum-geografi, ijg, mgi, jil, jgsm
    #[arg(long)]
    journal: Option<String>,
    /// figure: column width from the journal catalog: single, 1.5 or double
    #[arg(long)]
    col: Option<String>,
    /// figure: page width in mm (required for journals the catalog gives no column width)
    #[arg(long)]
    width_mm: Option<f64>,
    /// figure: page height in mm (default: from the shape of the map at the figure width; checked against the journal's maximum)
    #[arg(long)]
    height_mm: Option<f64>,
    /// figure with --out: halftone, combination (a map on a basemap or raster with text) or line; picks the journal's minimum DPI
    #[arg(long)]
    artwork: Option<String>,
    /// figure with --out: export DPI (default: the journal's minimum for --artwork; lower is refused)
    #[arg(long)]
    dpi: Option<u32>,
    /// figure: text size in pt (default: the journal's minimum; required when the catalog gives none)
    #[arg(long)]
    font_pt: Option<f64>,
    /// figure: panel label in the top left corner, in the journal's form (e.g. a for Nature, (a) for IOP)
    #[arg(long)]
    panel: Option<String>,
    /// figure: add a legend in the bottom right corner of the map
    #[arg(long)]
    legend: bool,
    /// figure: export the figure (.tif, .jpg, .png, .pdf or .eps, as the journal accepts)
    #[arg(long)]
    out: Option<PathBuf>,
    #[arg(long, env = "GEOKIT_LIVE_PORT", default_value_t = 9877)]
    port: u16,
}

/// `--map` / `--layout` of this run; sent with every bridge request except `ping`.
static TARGET: std::sync::Mutex<(Option<String>, Option<String>)> =
    std::sync::Mutex::new((None, None));
/// Whether the running bridge was checked to honour the target (once per process).
static TARGET_CHECKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn target() -> (Option<String>, Option<String>) {
    TARGET.lock().map(|t| t.clone()).unwrap_or_default()
}

/// A bridge that ignores `map`/`layout` (ArcMap add-in, older Pro bridge) would act on the active
/// map instead: refuse before sending anything.
pub(crate) fn check_target_support(
    ping: &Value,
    map: Option<&str>,
    layout: Option<&str>,
) -> Result<()> {
    if ping.get("supports_map_target").and_then(Value::as_bool) != Some(true) {
        bail!(
            "This live bridge does not support --map/--layout ({}). They need the ArcGIS Pro bridge of this GeoKit: run `geokit live install-pro-bridge` and restart it in ArcGIS Pro.",
            ping.get("app").and_then(Value::as_str).unwrap_or("unknown app")
        );
    }
    let names = |key: &str| -> Vec<String> {
        ping.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    for (want, key, what) in [(map, "maps", "Map"), (layout, "layouts", "Layout")] {
        if let Some(w) = want {
            let all = names(key);
            if !all.iter().any(|n| n == w) {
                bail!(
                    "{what} '{w}' not found in the open project. {what}s: {}",
                    all.join(", ")
                );
            }
        }
    }
    Ok(())
}

/// A2 and portrait PerKaBIG layouts exist in the ArcGIS Pro generator only (owner decision
/// 2026-12-04); the ArcMap add-in would draw them as A4 landscape.
fn perkabig_needs_pro(paper: &str, orientation: &str) -> bool {
    paper == "a2" || orientation != "landscape"
}

fn check_perkabig_engine(ping: &Value, paper: &str, orientation: &str) -> Result<()> {
    let app = ping
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("unknown app");
    if app != "ArcGIS Pro" {
        bail!(
            "PerKaBIG {paper} {orientation} is ArcGIS Pro only; the running bridge is {app}, whose generator makes A4/A3/A1/A0 landscape."
        );
    }
    Ok(())
}

/// The esri, rbi and klhk generators exist in the ArcGIS Pro bridge only.
fn check_pro_engine(ping: &Value, template: &str) -> Result<()> {
    let app = ping
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("unknown app");
    if app != "ArcGIS Pro" {
        bail!("--template {template} is ArcGIS Pro only; the running bridge is {app}.");
    }
    Ok(())
}

/// rbi, klhk and geologi need one of the scales their standard sets; rbi and klhk are landscape
/// only, geologi is always portrait (Gambar 7), so it ignores --orientation.
fn check_sni_request(template: &str, scale: Option<u32>, orientation: &str) -> Result<()> {
    let (allowed, source): (&[u32], &str) = match template {
        "rbi" => (&RBI_SCALES, "SNI 6502"),
        "geologi" => (&GEOLOGI_SCALES, "SNI 13-4691-1998"),
        _ => (&KLHK_SCALES, "Perdirjen PKTL P.6/2017"),
    };
    let list = allowed
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    match scale {
        Some(s) if allowed.contains(&s) => {}
        Some(s) => bail!("--template {template} takes --scale {list} ({source}); got {s}."),
        None => bail!("--template {template} needs --scale: {list} ({source})."),
    }
    if template != "geologi" && orientation != "landscape" {
        bail!("--template {template} is landscape only.");
    }
    Ok(())
}

/// A bridge older than the rbi/klhk generator treats them as a plain text update.
fn check_sni_result(res: &Value, template: &str) -> Result<()> {
    if res.get("ok").and_then(Value::as_bool) == Some(true)
        && res.get("template").and_then(Value::as_str) != Some(template)
    {
        bail!(
            "The bridge did not build the {template} layout: it is older than this GeoKit. Run `geokit live install-pro-bridge`, restart the bridge in ArcGIS Pro and rerun."
        );
    }
    Ok(())
}

/// A bridge older than the Esri importer treats `--template esri` as a plain text update.
/// `live style --blend` sets a CIM layer property: ArcGIS Pro only.
fn check_blend_engine(ping: &Value) -> Result<()> {
    let app = ping
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("unknown app");
    if app != "ArcGIS Pro" {
        bail!("--blend is ArcGIS Pro only; the running bridge is {app}.");
    }
    Ok(())
}

/// An older Pro bridge styles the layer but ignores --blend.
fn check_blend_result(res: &Value) -> Result<()> {
    if res.get("ok").and_then(Value::as_bool) == Some(true) && res.get("blend").is_none() {
        bail!(
            "The bridge styled the layer but did not set --blend: it is older than this GeoKit. Run `geokit live install-pro-bridge`, restart the bridge in ArcGIS Pro and rerun."
        );
    }
    Ok(())
}

fn check_esri_result(res: &Value) -> Result<()> {
    if res.get("ok").and_then(Value::as_bool) == Some(true) && res.get("template").is_none() {
        bail!(
            "The bridge did not import the Esri template: it is older than this GeoKit. Run `geokit live install-pro-bridge`, restart the bridge in ArcGIS Pro and rerun."
        );
    }
    Ok(())
}

/// The Pro bridge loads geokit_pro_layout.py from disk: an older copy ignores A2 and portrait.
fn check_perkabig_result(res: &Value, paper: &str, orientation: &str) -> Result<()> {
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Ok(());
    }
    let got = res.get("paper").and_then(Value::as_str).unwrap_or("");
    if orientation == "auto" && res.get("orientation_auto").is_none_or(Value::is_null) {
        bail!(
            "The bridge did not pick the orientation: its geokit_pro_layout.py is older than this GeoKit. Run `geokit live install-pro-bridge` and rerun."
        );
    }
    let orientation = res
        .get("orientation")
        .and_then(Value::as_str)
        .filter(|_| orientation == "auto")
        .unwrap_or(orientation);
    let want = format!("{} {}", paper.to_uppercase(), {
        let mut c = orientation.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    });
    if !got.starts_with(&want) {
        bail!(
            "Asked for a PerKaBIG {want} layout but the bridge made '{got}': its geokit_pro_layout.py is older than this GeoKit. Run `geokit live install-pro-bridge` and rerun."
        );
    }
    Ok(())
}

/// Adds the PerKaBIG adaptation note (paper or orientation outside A0/A1 landscape) to the
/// layout result's warnings; the layout itself is kept.
fn add_perkabig_note(res: &mut Value, paper: &str) {
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let orientation = res
        .get("orientation")
        .and_then(Value::as_str)
        .unwrap_or("landscape")
        .to_string();
    let Some(note) = super::live_carto::perkabig_adaptation_note(paper, &orientation) else {
        return;
    };
    let Some(obj) = res.as_object_mut() else {
        return;
    };
    let warnings = obj.entry("warnings").or_insert_with(|| json!([]));
    if let Some(list) = warnings.as_array_mut() {
        list.push(json!(note));
    }
}

pub(crate) fn send_live_request(port: u16, payload: &Value) -> Result<Value> {
    let (map, layout) = target();
    let action = payload.get("action").and_then(Value::as_str);
    if (map.is_none() && layout.is_none()) || action == Some("ping") {
        return send_live_request_with_timeout(port, payload, None);
    }
    if !TARGET_CHECKED.load(std::sync::atomic::Ordering::Relaxed) {
        let ping = send_live_request_with_timeout(port, &json!({ "action": "ping" }), None)?;
        check_target_support(&ping, map.as_deref(), layout.as_deref())?;
        TARGET_CHECKED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let mut req = payload.clone();
    if let Some(obj) = req.as_object_mut() {
        if let Some(m) = map {
            obj.entry("map").or_insert_with(|| json!(m));
        }
        if let Some(l) = layout {
            obj.entry("layout").or_insert_with(|| json!(l));
        }
    }
    send_live_request_with_timeout(port, &req, None)
}

/// Pings the live bridge with a short timeout (for `doctor`); None if it does not answer.
pub(crate) fn ping_live_bridge(port: u16, timeout_secs: u64) -> Option<Value> {
    send_live_request_with_timeout(port, &json!({ "action": "ping" }), Some(timeout_secs)).ok()
}

/// FNV-1a 64-bit of a script with CRLF read as LF; the ArcMap add-in and the Pro bridge
/// report the same of their own file as `bridge_fingerprint` in `ping`.
pub(crate) fn code_fingerprint(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            continue;
        }
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The running ArcMap add-in / Pro bridge compared with the copy in this binary.
pub(crate) struct BridgeStatus {
    /// geokit version it reports (None before 2.19, which did not report it).
    pub version: Option<String>,
    pub version_differs: bool,
    /// Same version, but its code differs (a build from another branch, or an edited copy).
    /// False for bridges that do not report a fingerprint.
    pub code_differs: bool,
}

impl BridgeStatus {
    pub fn mismatch(&self) -> bool {
        self.version_differs || self.code_differs
    }

    pub fn warning(&self) -> String {
        let fix =
            "Run 'geokit live install-addin' (or 'install-pro-bridge') and RESTART ArcMap/Pro \
                   (in Pro: run 'Start GeoKit Live Bridge' again).";
        if self.version_differs {
            format!(
                "[WARN] Running ArcMap/Pro bridge version ({}) differs from geokit binary ({}). {fix}",
                self.version.as_deref().unwrap_or("unknown, older than 2.19"),
                env!("CARGO_PKG_VERSION")
            )
        } else {
            format!(
                "[WARN] Running ArcMap/Pro bridge reports version {} but its code differs from the \
                 copy in this geokit binary (installed from another build or edited). {fix}",
                env!("CARGO_PKG_VERSION")
            )
        }
    }
}

pub(crate) fn bridge_status(ping: &Value) -> BridgeStatus {
    let version = ping
        .get("bridge_version")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let version_differs = version.as_deref() != Some(env!("CARGO_PKG_VERSION"));
    let expected = match ping.get("app").and_then(|v| v.as_str()) {
        Some("ArcGIS Pro") => Some(code_fingerprint(PRO_BRIDGE_SCRIPT)),
        Some("ArcMap") => Some(code_fingerprint(ARCMAP_ADDIN_SOURCE)),
        _ => None,
    };
    let running = ping.get("bridge_fingerprint").and_then(|v| v.as_str());
    let code_differs =
        !version_differs && matches!((running, expected.as_deref()), (Some(r), Some(e)) if r != e);
    BridgeStatus {
        version,
        version_differs,
        code_differs,
    }
}

fn send_live_request_with_timeout(
    port: u16,
    payload: &Value,
    timeout_override: Option<u64>,
) -> Result<Value> {
    let addr = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect(&addr).with_context(|| {
        format!(
            "Could not connect to GeoKit ArcMap Live Bridge at {addr}.\n\
             Make sure:\n\
             1. Close ArcMap, run `geokit live install-addin`, then open ArcMap 10.x.\n\
             2. ArcMap 10.x is currently open."
        )
    })?;
    let default_timeout = match payload.get("action").and_then(|v| v.as_str()) {
        Some("ping" | "list_layers" | "layer_info") => 30,
        Some("atlas_export") => 1800,
        _ => 300,
    };
    let timeout_secs = timeout_override.unwrap_or_else(|| {
        std::env::var("GEOKIT_LIVE_TIMEOUT_SEC")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(default_timeout)
    });
    stream.set_read_timeout(Some(Duration::from_secs(timeout_secs)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let mut req_val = payload.clone();
    if let (Some(obj), Some(tok)) = (
        req_val.as_object_mut(),
        crate::engine::get_or_create_local_token(),
    ) {
        obj.entry("token").or_insert_with(|| json!(tok));
    }
    let msg = format!("{}\n", serde_json::to_string(&req_val)?);
    stream.write_all(msg.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if let Err(e) = reader.read_line(&mut line) {
        if matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            bail!(
                "Timed out waiting for ArcMap/ArcGIS Pro Live Bridge on 127.0.0.1:{port}.\n\
                 Hint: Check if a modal dialog or pop-up window is open inside ArcMap/ArcGIS Pro, close it, and retry."
            );
        }
        return Err(e.into());
    }
    if line.trim().is_empty() {
        bail!("Empty response from GeoKit ArcMap Live Bridge.");
    }
    let resp: Value = serde_json::from_str(&line)?;
    if resp.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        let err = resp
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("Unknown live bridge error");
        bail!("Live Bridge error (ArcMap add-in / Pro bridge): {err}");
    }
    Ok(resp)
}

/// Auto-detects installed ArcMap 10.1–10.8 versions from both Program Files and %APPDATA%\ESRI
/// (works even when ArcMap is installed on a custom drive like D:\).
fn detect_arcmap_versions() -> Vec<String> {
    let mut found = Vec::new();

    if let Ok(appdata) = std::env::var("APPDATA") {
        let esri_dir = PathBuf::from(appdata).join("ESRI");
        if let Ok(entries) = std::fs::read_dir(&esri_dir) {
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                if let Some(name) = entry.file_name().to_str() {
                    if let Some(ver) = name.strip_prefix("Desktop") {
                        if ver.starts_with("10.") && !found.iter().any(|v| v == ver) {
                            found.push(ver.to_string());
                        }
                    }
                }
            }
        }
    }

    for ver in [
        "10.8", "10.7", "10.6", "10.5", "10.4", "10.3", "10.2", "10.1",
    ] {
        let p = Path::new(r"C:\Program Files (x86)\ArcGIS").join(format!("Desktop{ver}"));
        if p.is_dir() && !found.iter().any(|v| v == ver) {
            found.push(ver.to_string());
        }
    }

    found.sort();
    found.reverse();
    found
}

fn upsert_addin_folder_xml(existing: Option<&str>, dir_str: &str) -> String {
    let entry = format!(r#"<AddinFolder Path="{dir_str}"/>"#);
    let needle = dir_str.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    if let Some(existing) = existing {
        // Case-insensitive deduplication so Windows mixed/upper-case paths are never registered twice (audit L5)
        let lower = existing.to_ascii_lowercase();
        let needle_a = format!(r#"path="{needle}""#);
        let needle_b = format!(r#"path="{needle}\""#);
        let needle_c = format!(r#"path="{needle}/""#);
        if lower.contains(&needle_a) || lower.contains(&needle_b) || lower.contains(&needle_c) {
            return existing.to_string();
        }
        if existing.contains("<ARCMAP/>") {
            return existing.replace("<ARCMAP/>", &format!("<ARCMAP>{entry}</ARCMAP>"));
        }
        if existing.contains("</ARCMAP>") {
            return existing.replace("</ARCMAP>", &format!("{entry}</ARCMAP>"));
        }
    }
    format!(
        "<?xml version=\"1.0\"?>\n<ESRI.ArcGIS.AddInFolders ver=\"1\"><ARCMAP>{entry}</ARCMAP></ESRI.ArcGIS.AddInFolders>\n"
    )
}

fn register_addin_folder_xml(ver: &str, dir_str: &str) -> Result<PathBuf> {
    let appdata = std::env::var("APPDATA")
        .context("APPDATA environment variable not found (Windows required for ArcMap).")?;
    let esri_dir = PathBuf::from(appdata)
        .join("ESRI")
        .join(format!("Desktop{ver}"));
    std::fs::create_dir_all(&esri_dir)?;
    let xml_path = esri_dir.join("AddInFoldersList.xml");

    let existing = if xml_path.is_file() {
        Some(std::fs::read_to_string(&xml_path)?)
    } else {
        None
    };
    let updated = upsert_addin_folder_xml(existing.as_deref(), dir_str);

    std::fs::write(&xml_path, updated)
        .with_context(|| format!("Failed to update {}", xml_path.display()))?;
    Ok(xml_path)
}

fn install_addin(version: Option<&str>) -> Result<()> {
    let user_profile = std::env::var("USERPROFILE")
        .context("USERPROFILE environment variable not found (Windows required for ArcMap).")?;

    let versions: Vec<String> = match version {
        Some(v) => vec![v.trim_start_matches("Desktop").to_string()],
        None => {
            let detected = detect_arcmap_versions();
            if detected.is_empty() {
                bail!(
                    "No ArcGIS Desktop 10.x installation detected.\n\
                     Pass `--version 10.7` (or 10.5, 10.6, 10.8) explicitly."
                );
            }
            detected
        }
    };

    let addin_dir = PathBuf::from(&user_profile).join(".geokit").join("addins");
    std::fs::create_dir_all(&addin_dir)
        .with_context(|| format!("Failed to create {}", addin_dir.display()))?;
    let dst = addin_dir.join("geokit-arcmap.esriaddin");
    std::fs::write(&dst, ARCMAP_ADDIN_BYTES)
        .with_context(|| format!("Failed to write {}", dst.display()))?;
    println!(
        "{} Extracted GeoKit Live Add-In -> {}",
        "[OK]".green().bold(),
        dst.display()
    );

    let dir_str = addin_dir.display().to_string();
    for ver in &versions {
        let xml_path = register_addin_folder_xml(ver, &dir_str)?;
        println!(
            "{} Registered Add-In folder in {}",
            "[OK]".green().bold(),
            xml_path.display()
        );
    }

    println!(
        "\n{} Make sure ArcMap is CLOSED before running `install-addin` (ArcMap rewrites AddInFoldersList.xml on exit).",
        "Note:".yellow().bold()
    );
    println!("Next step: Open ArcMap 10.x — GeoKit Live Bridge will auto-start! Test with `geokit live ping`.");
    Ok(())
}

fn install_pro_bridge(out: Option<&Path>) -> Result<()> {
    let target_dir = match out {
        Some(dir) => dir.to_path_buf(),
        None => {
            let home = std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .context("Cannot determine home directory; pass `--out <dir>` explicitly.")?;
            PathBuf::from(home).join(".geokit").join("pro")
        }
    };
    std::fs::create_dir_all(&target_dir)
        .with_context(|| format!("Failed to create {}", target_dir.display()))?;

    let script_path = target_dir.join("geokit_pro_bridge.py");
    std::fs::write(&script_path, PRO_BRIDGE_SCRIPT)
        .with_context(|| format!("Failed to write {}", script_path.display()))?;

    // The bridge loads the PerKaBIG layout generator from its own folder.
    let layout_path = target_dir.join("geokit_pro_layout.py");
    std::fs::write(&layout_path, PRO_LAYOUT_SCRIPT)
        .with_context(|| format!("Failed to write {}", layout_path.display()))?;
    for (file, src) in [
        (
            "geokit_pro_layout_perkabig_geometry.py",
            PRO_PERKABIG_GEOMETRY_SCRIPT,
        ),
        ("geokit_pro_layout_esri.py", PRO_ESRI_LAYOUT_SCRIPT),
        ("geokit_pro_layout_sni.py", PRO_SNI_LAYOUT_SCRIPT),
        ("geokit_pro_layout_sni_specs.py", PRO_SNI_SPECS_SCRIPT),
        ("geokit_pro_layout_geologi.py", PRO_GEOLOGI_LAYOUT_SCRIPT),
        ("geokit_pro_layout_figure.py", PRO_FIGURE_LAYOUT_SCRIPT),
    ] {
        let path = target_dir.join(file);
        std::fs::write(&path, src)
            .with_context(|| format!("Failed to write {}", path.display()))?;
    }

    let pyt_path = target_dir.join("GeoKit_Live_Bridge.pyt");
    let pyt_content = r#"# -*- coding: utf-8 -*-
import importlib
import os
import sys
import arcpy


def _load_bridge(fresh=False):
    """The bridge module; with fresh=True, the file now on disk (after `geokit live
    install-pro-bridge`). The running server belongs to the loaded code, so it is
    stopped before the reload to free its port."""
    folder = os.path.dirname(os.path.abspath(__file__))
    if folder not in sys.path:
        sys.path.insert(0, folder)
    loaded = sys.modules.get("geokit_pro_bridge")
    if loaded is None:
        import geokit_pro_bridge
        return geokit_pro_bridge
    if fresh:
        loaded.stop_bridge()
        importlib.invalidate_caches()
        return importlib.reload(loaded)
    return loaded


class Toolbox(object):
    def __init__(self):
        self.label = "GeoKit Live Bridge (ArcGIS Pro)"
        self.alias = "geokit_live_bridge"
        self.tools = [StartGeoKitBridge, RestartGeoKitBridge, StopGeoKitBridge]


class StartGeoKitBridge(object):
    def __init__(self):
        self.label = "Start GeoKit Live Bridge"
        self.description = "Start the GeoKit Live-UI TCP bridge inside ArcGIS Pro so `geokit live` and AI MCP agents can control the open map in real time."
        self.canRunInBackground = False

    def getParameterInfo(self):
        p_port = arcpy.Parameter(
            displayName="TCP Port",
            name="port",
            datatype="GPLong",
            parameterType="Optional",
            direction="Input",
        )
        p_port.value = 9877
        return [p_port]

    def execute(self, parameters, messages):
        port = int(parameters[0].value or 9877)
        bridge = _load_bridge(fresh=True)
        bridge.start_bridge(port=port)
        messages.addMessage(f"[geokit] ArcGIS Pro Live-UI Bridge listening on 127.0.0.1:{port}")
        messages.addMessage("Test from terminal/AI: geokit live ping")


class RestartGeoKitBridge(StartGeoKitBridge):
    def __init__(self):
        super().__init__()
        self.label = "Restart GeoKit Live Bridge"
        self.description = "Stop the running bridge, reload its code from disk (after `geokit live install-pro-bridge`) and start it again."


class StopGeoKitBridge(object):
    def __init__(self):
        self.label = "Stop GeoKit Live Bridge"
        self.description = "Stop the running GeoKit Live-UI TCP bridge inside ArcGIS Pro."
        self.canRunInBackground = False

    def getParameterInfo(self):
        return []

    def execute(self, parameters, messages):
        bridge = _load_bridge()
        bridge.stop_bridge()
        messages.addMessage("[geokit] ArcGIS Pro Live-UI Bridge stopped.")
"#;
    std::fs::write(&pyt_path, pyt_content)
        .with_context(|| format!("Failed to write {}", pyt_path.display()))?;

    println!(
        "{} Extracted ArcGIS Pro Live Bridge -> {}",
        "[OK]".green().bold(),
        script_path.display()
    );
    println!(
        "{} Generated 1-click ArcGIS Pro Toolbox -> {}",
        "[OK]".green().bold(),
        pyt_path.display()
    );
    println!(
        "\n{} How to start inside ArcGIS Pro 2.x / 3.x:",
        "Next step:".cyan().bold()
    );
    println!(
        "  Option 1 (1-click Toolbox): In ArcGIS Pro Catalog -> Toolboxes -> Add Toolbox -> select `{}` -> run `Start GeoKit Live Bridge`.",
        pyt_path.display()
    );
    println!(
        "  Option 2 (Python Window):   Run:\n    import sys; sys.path.insert(0, r\"{}\"); import geokit_pro_bridge; geokit_pro_bridge.start_bridge()",
        target_dir.display()
    );
    println!("  Then verify from terminal or AI agent: `geokit live ping`");
    Ok(())
}

const LIVE_ADD_EXTS: &[&str] = &["shp", "lyr", "tif", "tiff", "img", "ecw", "jp2"];

/// Fixes common Windows Explorer copy-paste prefixes like
/// `"Lokal Disk (D:)\Users\..."` or `"Local Disk (D:)\Users\..."` -> `"D:\Users\..."`.
fn normalize_explorer_path(raw: &Path) -> PathBuf {
    if raw.exists() {
        return raw.to_path_buf();
    }
    let s = raw.to_string_lossy();
    let trimmed = s.trim();
    if let Some(open) = trimmed.find('(') {
        let rest = &trimmed[open + 1..];
        let bytes = rest.as_bytes();
        if bytes.len() >= 4
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b')'
            && (bytes[3] == b'\\' || bytes[3] == b'/')
        {
            let before = &trimmed[..open];
            if !before.contains('\\') && !before.contains('/') {
                let drive = (bytes[0] as char).to_ascii_uppercase();
                let tail = &rest[3..];
                return PathBuf::from(format!("{drive}:{tail}"));
            }
        }
    }
    PathBuf::from(trimmed)
}

fn is_gdb_dir(path: &Path) -> bool {
    path.is_dir()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("gdb"))
            .unwrap_or(false)
}

/// Returns true if `path` refers to a feature class/raster inside an existing `.gdb` folder
/// (e.g. `D:\data\project.gdb\batas_desa`, which does not exist as a standalone OS file).
fn is_gdb_member_path(path: &Path) -> bool {
    for anc in path.ancestors().skip(1) {
        if is_gdb_dir(anc) {
            return true;
        }
    }
    false
}

fn is_gpkg_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("gpkg"))
            .unwrap_or(false)
}

/// Returns true if `path` refers to a layer inside an existing `.gpkg` GeoPackage file
/// (e.g. `D:\data\project.gpkg\batas_desa` or `D:\data\project.gpkg/main.batas_desa`).
fn is_gpkg_member_path(path: &Path) -> bool {
    for anc in path.ancestors().skip(1) {
        if is_gpkg_file(anc) {
            return true;
        }
    }
    false
}

/// Validates continuous raster stretch bounds so callers fail early with explicit messages
/// instead of letting invalid or partial bounds reach the GIS bridge.
fn validate_raster_stretch_args(
    mode: &str,
    min: Option<f64>,
    max: Option<f64>,
    midpoint: Option<f64>,
) -> Result<()> {
    for (name, val) in [("--min", min), ("--max", max), ("--midpoint", midpoint)] {
        if let Some(v) = val {
            if !v.is_finite() {
                bail!("{name} must be a finite number.");
            }
        }
    }
    let (lo, hi) = match (min, max) {
        (Some(lo), Some(hi)) => {
            if lo >= hi {
                bail!("--min ({lo}) must be strictly less than --max ({hi}).");
            }
            (lo, hi)
        }
        (Some(_), None) | (None, Some(_)) => {
            bail!("Both --min and --max are required together (min < max).");
        }
        (None, None) => {
            if midpoint.is_some() {
                bail!("--midpoint requires both --min and --max.");
            }
            if mode.eq_ignore_ascii_case("stretch") {
                bail!("--mode stretch requires both --min and --max (GeoKit will not guess stretch bounds).");
            }
            return Ok(());
        }
    };
    if let Some(mid) = midpoint {
        if !(lo < mid && mid < hi) {
            bail!("--midpoint ({mid}) must satisfy --min ({lo}) < midpoint < --max ({hi}).");
        }
    }
    Ok(())
}

fn is_live_addable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| LIVE_ADD_EXTS.iter().any(|x| ext.eq_ignore_ascii_case(x)))
        .unwrap_or(false)
}

/// Resolves user input for `geokit live add`:
/// - Normalizes Windows Explorer drive label prefixes (`Lokal Disk (D:)\...` -> `D:\...`)
/// - Supports `.gdb\feature_class` virtual paths
/// - Auto-completes missing `.shp`/`.tif`/`.lyr` extensions when omitted
/// - Scans directories recursively for addable GIS layers (`.shp`, `.tif`, `.lyr`, etc.)
///
/// With `GEOKIT_WORKSPACE_ROOT` set, the path and every layer found are confined to the root,
/// whoever passed them (CLI, an MCP child, or a manifest item).
pub(crate) fn resolve_live_add_targets(raw: &Path) -> Result<Vec<PathBuf>> {
    crate::gis::validate_within_workspace_root(&normalize_explorer_path(raw))?;
    let targets = resolve_live_add_targets_unchecked(raw)?;
    for t in &targets {
        crate::gis::validate_within_workspace_root(t)?;
    }
    Ok(targets)
}

fn resolve_live_add_targets_unchecked(raw: &Path) -> Result<Vec<PathBuf>> {
    let path = normalize_explorer_path(raw);
    if path != raw {
        eprintln!(
            "{} Normalized Windows Explorer drive path -> {}",
            "Note:".cyan().bold(),
            path.display()
        );
    }

    if is_gdb_member_path(&path) || is_gpkg_member_path(&path) {
        return Ok(vec![path]);
    }

    if !path.exists() {
        for ext in LIVE_ADD_EXTS {
            let mut candidate = OsString::from(path.as_os_str());
            candidate.push(".");
            candidate.push(ext);
            let cand_path = PathBuf::from(candidate);
            if cand_path.is_file() {
                eprintln!(
                    "{} Auto-resolved missing '.{ext}' extension -> {}",
                    "Note:".cyan().bold(),
                    cand_path.display()
                );
                return Ok(vec![cand_path]);
            }
        }
        bail!(
            "Path does not exist: {}\n\
             Tips:\n\
             - Use a real drive letter (e.g. D:\\... instead of 'Lokal Disk (D:)\\...').\n\
             - Include the file extension (.shp, .tif, .lyr), or pass a folder containing shapefiles/rasters.",
            path.display()
        );
    }

    if is_gdb_dir(&path) {
        bail!(
            "'{}' is a File Geodatabase (.gdb) container, not a single layer.\n\
             Run `geokit gp info \"{}\"` to list layers inside, then add one with:\n\
             geokit live add \"{}\\<layer_name>\"",
            path.display(),
            path.display(),
            path.display()
        );
    }

    if path.is_dir() {
        let mut found: Vec<PathBuf> = Vec::new();
        for entry in WalkDir::new(&path)
            .into_iter()
            .filter_entry(|e| !is_gdb_dir(e.path()))
            .flatten()
        {
            if is_live_addable_file(entry.path()) {
                found.push(entry.into_path());
            }
        }
        found.sort();
        if found.is_empty() {
            bail!(
                "Folder '{}' contains no supported GIS layers (.shp, .tif, .lyr, .img).\n\
                 Pass a direct dataset file path (e.g. path\\layer.shp) or a .gdb feature class (path\\data.gdb\\layer).",
                path.display()
            );
        }
        eprintln!(
            "{} Found {} GIS layer(s) in folder '{}', adding to ArcMap...",
            "Note:".cyan().bold(),
            found.len(),
            path.display()
        );
        return Ok(found);
    }

    Ok(vec![path])
}

/// Map and layout that later live requests of this process target (None = the active one).
pub(crate) fn set_target(map: Option<String>, layout: Option<String>) {
    let clean = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Ok(mut t) = TARGET.lock() {
        *t = (clean(map), clean(layout));
    }
}

pub fn run(cmd: LiveCommand, map: Option<String>, layout: Option<String>) -> Result<()> {
    set_target(map, layout);
    // S5: also enforced here so a `pipeline run` step started by MCP cannot bypass it.
    if crate::commands::mcp::running_under_mcp() {
        match &cmd {
            LiveCommand::RunGp { tool, .. } => {
                crate::commands::mcp::check_gp_tool_for_agent(tool).map_err(anyhow::Error::msg)?
            }
            LiveCommand::ModelInfo { toolbox, .. } | LiveCommand::ModelRun { toolbox, .. } => {
                crate::commands::mcp::check_toolbox_for_agent(toolbox)
                    .map_err(anyhow::Error::msg)?
            }
            _ => {}
        }
    }
    let resp = match cmd {
        LiveCommand::InstallAddin { version } => return install_addin(version.as_deref()),
        LiveCommand::InstallProBridge { out } => return install_pro_bridge(out.as_deref()),
        LiveCommand::Ping { port } => {
            let mut resp = send_live_request(port, &json!({ "action": "ping" }))?;
            let status = bridge_status(&resp);
            if status.mismatch() {
                eprintln!("{}", status.warning().yellow());
            }
            if let Some(obj) = resp.as_object_mut() {
                obj.insert("bridge_version".into(), json!(status.version));
                obj.insert("bridge_version_mismatch".into(), json!(status.mismatch()));
                obj.insert("bridge_code_differs".into(), json!(status.code_differs));
            }
            resp
        }
        LiveCommand::Layers { port } => {
            send_live_request(port, &json!({ "action": "list_layers" }))?
        }
        LiveCommand::LayerInfo { layer, port } => {
            send_live_request(port, &json!({ "action": "layer_info", "layer": layer }))?
        }
        LiveCommand::Add { path, group, port } => {
            let targets = resolve_live_add_targets(&path)?;
            let add_req = |t: &Path| {
                let mut req = json!({ "action": "add_layer", "path": abs_string(t) });
                if let Some(g) = group.as_deref().filter(|g| !g.trim().is_empty()) {
                    req["group"] = json!(g);
                }
                req
            };
            if targets.len() == 1 {
                send_live_request(port, &add_req(&targets[0]))?
            } else {
                let mut added = Vec::new();
                let mut errors = Vec::new();
                for t in &targets {
                    match send_live_request(port, &add_req(t)) {
                        Ok(r) => added.push(r),
                        Err(e) => errors.push(json!({
                            "path": abs_string(t),
                            "error": e.to_string(),
                        })),
                    }
                }
                if added.is_empty() {
                    bail!(
                        "Failed to add any layers from '{}': {}",
                        path.display(),
                        serde_json::to_string_pretty(&errors)?
                    );
                }
                json!({
                    "ok": errors.is_empty(),
                    "added_count": added.len(),
                    "error_count": errors.len(),
                    "added": added,
                    "errors": errors,
                })
            }
        }
        LiveCommand::AddManifest { manifest, port } => {
            crate::commands::live_manifest::run(&manifest, port)?
        }
        LiveCommand::Group {
            group,
            layers,
            port,
        } => {
            if group.trim().is_empty() {
                bail!("Group name must not be empty.");
            }
            send_live_request(
                port,
                &json!({ "action": "group_layers", "group": group, "layers": layers }),
            )?
        }
        LiveCommand::Remove { layer, port } => {
            send_live_request(port, &json!({ "action": "remove_layer", "layer": layer }))?
        }
        LiveCommand::Visible { layer, show, port } => send_live_request(
            port,
            &json!({ "action": "set_visibility", "layer": layer, "visible": show }),
        )?,
        LiveCommand::DefinitionQuery {
            layer,
            where_clause,
            port,
        } => send_live_request(
            port,
            &json!({ "action": "set_definition_query", "layer": layer, "where": where_clause }),
        )?,
        LiveCommand::Symbology {
            layer,
            lyr_file,
            port,
        } => {
            if !lyr_file.exists() {
                bail!("Symbology .lyr file does not exist: {}", lyr_file.display());
            }
            send_live_request(
                port,
                &json!({
                    "action": "apply_symbology",
                    "layer": layer,
                    "lyr_file": abs_string(&lyr_file)
                }),
            )?
        }
        LiveCommand::Rename { layer, name, port } => send_live_request(
            port,
            &json!({ "action": "rename_layer", "layer": layer, "new_name": name }),
        )?,
        LiveCommand::Labels {
            layer,
            show,
            field,
            halo,
            font_size,
            port,
        } => send_live_request(
            port,
            &json!({
                "action": "set_labels",
                "layer": layer,
                "show": show,
                "field": field,
                "halo": halo,
                "font_size": font_size,
            }),
        )?,
        LiveCommand::Zoom {
            layer,
            padding,
            scale,
            port,
        } => {
            let target = layer.unwrap_or_else(|| "__full__".to_string());
            send_live_request(
                port,
                &json!({
                    "action": "zoom_to_layer",
                    "layer": target,
                    "padding": padding,
                    "scale": scale,
                }),
            )?
        }
        LiveCommand::Select {
            layer,
            where_clause,
            port,
        } => send_live_request(
            port,
            &json!({ "action": "select", "layer": layer, "where": where_clause }),
        )?,
        LiveCommand::ClearSelection { layer, port } => send_live_request(
            port,
            &json!({ "action": "clear_selection", "layer": layer }),
        )?,
        LiveCommand::CreateMap {
            name,
            activate,
            crs,
            port,
        } => send_live_request(
            port,
            &json!({ "action": "create_map", "name": name, "activate": activate, "crs": crs }),
        )?,
        LiveCommand::MapCrs { crs, port } => {
            send_live_request(port, &json!({ "action": "set_map_crs", "crs": crs }))?
        }
        LiveCommand::CreateLayout {
            name,
            paper,
            orientation,
            margin_mm,
            activate,
            port,
        } => {
            if !(margin_mm.is_finite() && margin_mm >= 0.0) {
                bail!("--margin-mm must be >= 0.");
            }
            send_live_request(
                port,
                &json!({
                    "action": "create_layout",
                    "name": name,
                    "paper": paper,
                    "orientation": orientation,
                    "margin_mm": margin_mm,
                    "activate": activate,
                }),
            )?
        }
        LiveCommand::ModelInfo {
            toolbox,
            tool,
            port,
        } => {
            crate::commands::gp::check_model_toolbox(&toolbox)?;
            send_live_request(
                port,
                &json!({ "action": "model_info", "toolbox": abs_string(&toolbox), "tool": tool }),
            )?
        }
        LiveCommand::ModelRun {
            toolbox,
            tool,
            params,
            no_add,
            port,
        } => {
            crate::commands::gp::check_model_toolbox(&toolbox)?;
            crate::commands::gp::check_model_params(&tool, &params)?;
            // ArcGIS Pro resolves relative paths against its own folder, not this shell's.
            let params: Vec<String> = params
                .iter()
                .map(|p| match p.split_once('=') {
                    Some((k, v)) if crate::gis::is_explicit_path_arg(v) => {
                        format!("{}={}", k.trim(), abs_string(Path::new(v.trim())))
                    }
                    _ => p.clone(),
                })
                .collect();
            send_live_request(
                port,
                &json!({
                    "action": "model_run",
                    "toolbox": abs_string(&toolbox),
                    "tool": tool,
                    "params": params,
                    "add_to_map": !no_add,
                    "overwrite": crate::engine::overwrite_enabled(),
                }),
            )?
        }
        LiveCommand::Activate { name, port } => {
            send_live_request(port, &json!({ "action": "activate_view", "name": name }))?
        }
        LiveCommand::Export { out, dpi, port } => send_live_request(
            port,
            &json!({ "action": "export_view", "out": abs_string(&out), "dpi": dpi }),
        )?,
        LiveCommand::Save { out, port } => {
            // Safe Mode (audit T6): a copy never replaces an existing file without --overwrite.
            if let Some(o) = out.as_deref() {
                crate::gis::check_safe_output_path(o, &[], crate::engine::overwrite_enabled())?;
            }
            send_live_request(
                port,
                &json!({ "action": "save_mxd", "out": out.as_deref().map(abs_string) }),
            )?
        }
        LiveCommand::Tools { pattern, port } => {
            send_live_request(port, &json!({ "action": "list_tools", "pattern": pattern }))?
        }
        LiveCommand::ToolUsage { tool, port } => {
            send_live_request(port, &json!({ "action": "tool_usage", "tool": tool }))?
        }
        LiveCommand::Style {
            layer,
            field,
            mode,
            preset,
            colors,
            color,
            classes_count,
            break_method,
            outline_color,
            outline_width,
            outline_style,
            width,
            size,
            marker,
            hollow,
            transparency,
            blend,
            classes,
            min,
            max,
            midpoint,
            port,
        } => {
            validate_raster_stretch_args(&mode, min, max, midpoint)?;
            if blend.is_some() {
                let ping =
                    send_live_request_with_timeout(port, &json!({ "action": "ping" }), None)?;
                check_blend_engine(&ping)?;
            }
            super::live_carto::check_style_colors(
                colors.as_deref(),
                color.as_deref(),
                outline_color.as_deref(),
            )?;
            let brewer = super::live_carto::colorbrewer_colors(
                &preset,
                &mode,
                colors.as_deref(),
                classes_count,
            )?;
            let colors = brewer.unwrap_or_else(|| json!(colors));
            let res = send_live_request(
                port,
                &json!({
                    "action": "style_layer",
                    "layer": layer,
                    "field": field,
                    "mode": mode,
                    "preset": preset,
                    "colors": colors,
                    "color": color,
                    "classes_count": classes_count,
                    "break_method": break_method,
                    "outline_color": outline_color,
                    "outline_width": outline_width,
                    "outline_style": outline_style,
                    "width": width,
                    "size": size,
                    "marker": marker,
                    "hollow": hollow,
                    "transparency": transparency.map(|t| t.min(100)),
                    "blend": blend,
                    "classes": classes,
                    "min": min,
                    "max": max,
                    "midpoint": midpoint,
                }),
            )?;
            if blend.is_some() {
                check_blend_result(&res)?;
            }
            res
        }
        LiveCommand::Order {
            layer,
            position,
            port,
        } => send_live_request(
            port,
            &json!({ "action": "order_layer", "layer": layer, "position": position }),
        )?,
        LiveCommand::Layout(args) => {
            let LayoutArgs {
                view,
                template,
                esri_name,
                paper,
                orientation,
                title,
                region,
                sheet_number,
                subtitle,
                source,
                author,
                edition,
                note,
                logo,
                logo_width_mm,
                inset_layer,
                inset_petunjuk,
                zoom_layer,
                hide_legend,
                grid,
                grid_mode,
                north_style,
                scale,
                declination,
                contour_interval,
                letter_number,
                area_layer,
                basis,
                signature,
                signature_parties,
                unit_layer,
                section_image,
                journal,
                col,
                width_mm,
                height_mm,
                artwork,
                dpi,
                font_pt,
                panel,
                legend,
                out,
                port,
            } = *args;
            let fig_flags = super::live_figure::FigureFlags {
                journal: journal.as_deref(),
                col: col.as_deref(),
                width_mm,
                height_mm,
                artwork: artwork.as_deref(),
                dpi,
                font_pt,
                panel: panel.as_deref(),
                legend,
                out: out.as_deref(),
            };
            let tpl = template.as_deref().map(str::to_lowercase);
            let perkabig = tpl.as_deref() == Some("perkabig");
            let esri = tpl.as_deref() == Some("esri");
            let sni = matches!(tpl.as_deref(), Some("rbi" | "klhk" | "geologi"));
            let figure = tpl.as_deref() == Some("figure");
            if !figure && fig_flags.any() {
                bail!("--journal, --col, --width-mm, --height-mm, --artwork, --dpi, --font-pt, --panel, --legend and --out are for --template figure.");
            }
            let fig_req = if figure {
                Some(super::live_figure::figure_request(
                    &fig_flags,
                    if grid { &grid_mode } else { "none" },
                    logo.is_some(),
                )?)
            } else {
                None
            };
            if esri && esri_name.as_deref().is_none_or(|n| n.trim().is_empty()) {
                bail!("--template esri needs --esri-name, e.g. --esri-name \"Title Bar A4 Landscape\".");
            }
            if perkabig && paper.as_deref() == Some("sni") {
                bail!("--paper sni is for --template rbi, klhk and geologi; PerKaBIG takes a4, a3, a2, a1 or a0.");
            }
            if sni {
                check_sni_request(tpl.as_deref().unwrap_or_default(), scale, &orientation)?;
            }
            let pk_paper = paper.clone().unwrap_or_else(|| "a4".to_string());
            let logo_width_cm = if perkabig {
                super::live_carto::perkabig_logo_width_cm(
                    logo.as_deref(),
                    logo_width_mm,
                    &pk_paper,
                )?
            } else if logo_width_mm.is_some() {
                bail!("--logo-width-mm is for --template perkabig.");
            } else {
                None
            };
            if !perkabig && orientation == "auto" {
                bail!("--orientation auto is for --template perkabig.");
            }
            if (perkabig && perkabig_needs_pro(&pk_paper, &orientation)) || esri || sni || figure {
                let ping =
                    send_live_request_with_timeout(port, &json!({ "action": "ping" }), None)?;
                if perkabig {
                    check_perkabig_engine(&ping, &pk_paper, &orientation)?;
                } else {
                    check_pro_engine(&ping, tpl.as_deref().unwrap_or_default())?;
                }
            }
            let mut request = json!({
                "action": "layout_update",
                "view": view,
                "template": template,
                "esri_name": esri_name,
                "paper": if perkabig { Some(pk_paper.clone()) } else { paper },
                "orientation": orientation,
                "title": title,
                "region": region,
                "sheet_number": sheet_number,
                "subtitle": subtitle,
                "source": source,
                "author": author,
                "edition": edition,
                "note": note,
                "logo": logo.as_deref().map(abs_string),
                "logo_width_cm": logo_width_cm,
                "inset_layer": inset_layer.as_deref().map(abs_string),
                "inset_petunjuk": inset_petunjuk.as_deref().map(abs_string),
                "zoom_layer": zoom_layer,
                "hide_legend": hide_legend,
                "grid": grid,
                "grid_mode": grid_mode,
                "north_style": north_style,
                "scale": scale,
                "declination": declination,
                "contour_interval": contour_interval,
                "letter_number": letter_number,
                "area_layer": area_layer,
                "basis": basis,
                "signature": signature,
                "signature_parties": signature_parties,
                "unit_layer": unit_layer,
                "section_image": section_image.as_deref().map(abs_string),
            });
            if let (Some(Value::Object(f)), Some(obj)) = (fig_req, request.as_object_mut()) {
                obj.extend(f);
            }
            let res = send_live_request(port, &request)?;
            let mut res = res;
            if perkabig {
                check_perkabig_result(&res, &pk_paper, &orientation)?;
                add_perkabig_note(&mut res, &pk_paper);
            }
            if esri {
                check_esri_result(&res)?;
            }
            if sni || figure {
                check_sni_result(&res, tpl.as_deref().unwrap_or_default())?;
            }
            res
        }
        LiveCommand::RunGp { tool, args, port } => {
            // Same confinement as `gp run` gets in the engine's enrich_payload: the MCP gate only
            // sees its `args` array, while `layer`/`pattern` also land here positionally.
            for a in args.iter().filter(|a| crate::gis::is_path_like_arg(a)) {
                crate::gis::validate_within_workspace_root(Path::new(a.trim()))?;
            }
            send_live_request(
                port,
                &json!({ "action": "run_gp", "tool": tool, "args": args, "add_to_map": true }),
            )?
        }
        LiveCommand::Atlas {
            layer,
            field,
            out_dir,
            format,
            dpi,
            padding,
            scale,
            title_prefix,
            region_prefix,
            region_element,
            title_element,
            isolate,
            only,
            file_prefix,
            limit,
            port,
        } => {
            if field.trim().is_empty() {
                bail!("--field cannot be empty.");
            }
            if dpi == 0 {
                bail!("--dpi must be greater than 0.");
            }
            send_live_request(
                port,
                &json!({
                    "action": "atlas_export",
                    "layer": layer,
                    "field": field,
                    "out_dir": abs_string(&out_dir),
                    "format": format,
                    "dpi": dpi,
                    "padding": padding,
                    "scale": scale,
                    "title_prefix": title_prefix,
                    "region_prefix": region_prefix,
                    "region_element": region_element,
                    "title_element": title_element,
                    "isolate": isolate,
                    "only": only,
                    "file_prefix": file_prefix,
                    "limit": limit,
                    "overwrite": crate::engine::overwrite_enabled(),
                }),
            )?
        }
    };

    println!("{}", serde_json::to_string_pretty(&resp)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn code_fingerprint_is_fnv1a_64_with_crlf_as_lf() {
        // Same vectors as check_bridge_fingerprint in tests/python_runner_checks.py.
        assert_eq!(code_fingerprint("a"), "af63dc4c8601ec8c");
        assert_eq!(code_fingerprint("a\r\nb\n"), "78ed6781f136a14e");
        assert_eq!(code_fingerprint("a\r\nb\n"), code_fingerprint("a\nb\n"));
        assert_eq!(code_fingerprint(""), "cbf29ce484222325");
    }

    #[test]
    fn style_blend_needs_the_pro_bridge_and_a_current_one() {
        assert!(check_blend_engine(&json!({ "app": "ArcGIS Pro" })).is_ok());
        let e = check_blend_engine(&json!({ "app": "ArcMap" }))
            .unwrap_err()
            .to_string();
        assert!(e.contains("--blend") && e.contains("ArcMap"), "{e}");
        // An older bridge styles the layer but ignores the blend mode.
        let old = json!({ "ok": true, "engine": "ArcGIS Pro CIM", "layer": "x" });
        let e = check_blend_result(&old).unwrap_err().to_string();
        assert!(e.contains("install-pro-bridge"), "{e}");
        assert!(check_blend_result(&json!({ "ok": true, "blend": "multiply" })).is_ok());
        assert!(check_blend_result(&json!({ "ok": false, "error": "x" })).is_ok());
    }

    #[test]
    fn esri_templates_need_the_pro_bridge_and_a_current_importer() {
        assert!(check_pro_engine(&json!({ "app": "ArcGIS Pro" }), "esri").is_ok());
        let e = check_pro_engine(&json!({ "app": "ArcMap" }), "esri")
            .unwrap_err()
            .to_string();
        assert!(e.contains("ArcMap") && e.contains("--template esri"), "{e}");
        // An older bridge answers ok without importing anything.
        let old = json!({ "ok": true, "engine": "ArcGIS Pro", "updated_elements": [] });
        let e = check_esri_result(&old).unwrap_err().to_string();
        assert!(e.contains("install-pro-bridge"), "{e}");
        let new = json!({ "ok": true, "template": "Title Bar A4 Landscape" });
        assert!(check_esri_result(&new).is_ok());
        assert!(check_esri_result(&json!({ "ok": false, "error": "x" })).is_ok());
    }

    #[test]
    fn rbi_and_klhk_take_only_the_scales_their_standard_sets() {
        assert!(check_sni_request("rbi", Some(25_000), "landscape").is_ok());
        assert!(check_sni_request("rbi", Some(10_000), "landscape").is_ok());
        let e = check_sni_request("rbi", Some(100_000), "landscape")
            .unwrap_err()
            .to_string();
        assert!(e.contains("SNI 6502") && e.contains("250000"), "{e}");
        assert!(check_sni_request("klhk", Some(100_000), "landscape").is_ok());
        let e = check_sni_request("klhk", Some(10_000), "landscape")
            .unwrap_err()
            .to_string();
        assert!(e.contains("P.6/2017"), "{e}");
        let e = check_sni_request("klhk", None, "landscape")
            .unwrap_err()
            .to_string();
        assert!(e.contains("needs --scale"), "{e}");
        assert!(check_sni_request("rbi", Some(25_000), "portrait").is_err());
        assert!(check_sni_request("geologi", Some(100_000), "landscape").is_ok());
        let e = check_sni_request("geologi", Some(10_000), "landscape")
            .unwrap_err()
            .to_string();
        assert!(e.contains("SNI 13-4691-1998"), "{e}");
        // An older bridge answers ok without building it.
        let old = json!({ "ok": true, "engine": "ArcGIS Pro", "updated_elements": [] });
        let e = check_sni_result(&old, "rbi").unwrap_err().to_string();
        assert!(e.contains("install-pro-bridge"), "{e}");
        assert!(check_sni_result(&json!({ "ok": true, "template": "klhk" }), "klhk").is_ok());
        assert!(check_sni_result(&json!({ "ok": false }), "rbi").is_ok());
    }

    #[test]
    fn a2_and_portrait_perkabig_need_the_pro_generator() {
        let pro = json!({ "app": "ArcGIS Pro" });
        let arcmap = json!({ "app": "ArcMap" });
        assert!(!perkabig_needs_pro("a4", "landscape"));
        assert!(perkabig_needs_pro("a2", "landscape") && perkabig_needs_pro("a0", "portrait"));
        assert!(check_perkabig_engine(&pro, "a2", "portrait").is_ok());
        let e = check_perkabig_engine(&arcmap, "a4", "portrait")
            .unwrap_err()
            .to_string();
        assert!(e.contains("ArcGIS Pro only") && e.contains("ArcMap"), "{e}");
        // An outdated geokit_pro_layout.py ignores the orientation and A2: say so.
        let old = json!({ "ok": true, "paper": "A4 Landscape (29.7 x 21.0 cm)" });
        let e = check_perkabig_result(&old, "a4", "portrait")
            .unwrap_err()
            .to_string();
        assert!(e.contains("install-pro-bridge"), "{e}");
        let new = json!({ "ok": true, "paper": "A2 Portrait (42.0 x 59.4 cm)" });
        assert!(check_perkabig_result(&new, "a2", "portrait").is_ok());
        // Errors from the bridge pass through untouched.
        assert!(check_perkabig_result(&json!({ "ok": false }), "a2", "portrait").is_ok());
    }

    #[test]
    fn map_and_layout_targets_need_a_bridge_that_honours_them() {
        let pro = json!({
            "app": "ArcGIS Pro",
            "supports_map_target": true,
            "maps": ["Map", "Map3"],
            "layouts": ["Peta Geologi"],
        });
        assert!(check_target_support(&pro, Some("Map3"), None).is_ok());
        assert!(check_target_support(&pro, Some("Map3"), Some("Peta Geologi")).is_ok());
        // Exact names only: no case folding, no wildcard.
        let e = check_target_support(&pro, Some("map3"), None)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("Map 'map3' not found") && e.contains("Map, Map3"),
            "{e}"
        );
        let e = check_target_support(&pro, None, Some("Layout"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("Layout 'Layout' not found"), "{e}");
        // The ArcMap add-in and older Pro bridges ignore `map`: refuse instead of editing the
        // active map.
        let arcmap = json!({ "app": "ArcMap", "maps": ["Layers"] });
        let e = check_target_support(&arcmap, Some("Layers"), None)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("does not support --map") && e.contains("ArcMap"),
            "{e}"
        );
    }

    #[test]
    fn test_normalize_explorer_drive_prefix() {
        let p = normalize_explorer_path(Path::new(r"Lokal Disk (D:)\Users\acer\PETA\batas.shp"));
        assert_eq!(p, PathBuf::from(r"D:\Users\acer\PETA\batas.shp"));

        let p2 = normalize_explorer_path(Path::new(r"Local Disk (e:)\Data\dem.tif"));
        assert_eq!(p2, PathBuf::from(r"E:\Data\dem.tif"));
    }

    #[test]
    fn test_resolve_live_add_missing_extension_and_folder_and_gdb() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        // 1. Missing .shp extension auto-resolution
        let shp = root.join("adm_jateng.shp");
        fs::write(&shp, b"shp").unwrap();
        let no_ext = root.join("adm_jateng");
        let resolved = resolve_live_add_targets(&no_ext).unwrap();
        assert_eq!(resolved, vec![shp.clone()]);

        // 2. Folder auto-discovery
        let sub = root.join("peta_dasar");
        fs::create_dir(&sub).unwrap();
        let sub_shp = sub.join("jalan.shp");
        let sub_tif = sub.join("dem.tif");
        fs::write(&sub_shp, b"shp").unwrap();
        fs::write(&sub_tif, b"tif").unwrap();
        let folder_res = resolve_live_add_targets(&sub).unwrap();
        assert_eq!(folder_res.len(), 2);
        assert!(folder_res.contains(&sub_shp));
        assert!(folder_res.contains(&sub_tif));

        // 3. .gdb container rejected with helpful message, while .gdb\layer passes through
        let gdb = root.join("proyek.gdb");
        fs::create_dir(&gdb).unwrap();
        assert!(resolve_live_add_targets(&gdb).is_err());
        let fc = gdb.join("batas_desa");
        let fc_res = resolve_live_add_targets(&fc).unwrap();
        assert_eq!(fc_res, vec![fc]);

        // 4. .gpkg file and .gpkg\layer / .gpkg/main.layer pass through for bridge inspection (T12)
        let gpkg = root.join("data.gpkg");
        fs::write(&gpkg, b"SQLite format 3\0").unwrap();
        assert_eq!(resolve_live_add_targets(&gpkg).unwrap(), vec![gpkg.clone()]);
        let gpkg_sub = gpkg.join("main.batas_desa");
        assert_eq!(resolve_live_add_targets(&gpkg_sub).unwrap(), vec![gpkg_sub]);
        let gpkg_slash = PathBuf::from(format!("{}/jalan", gpkg.display()));
        assert_eq!(
            resolve_live_add_targets(&gpkg_slash).unwrap(),
            vec![gpkg_slash]
        );
        let missing_gpkg = root.join("missing.gpkg").join("layer");
        assert!(resolve_live_add_targets(&missing_gpkg).is_err());
    }

    #[test]
    fn test_validate_raster_stretch_args_t14() {
        assert!(
            validate_raster_stretch_args("stretch", Some(-130.0), Some(10.0), Some(0.0)).is_ok()
        );
        assert!(validate_raster_stretch_args("stretch", Some(0.0), Some(100.0), None).is_ok());
        // ArcMap raster mode without min/max remains allowed at CLI validation
        assert!(validate_raster_stretch_args("raster", None, None, None).is_ok());
        // Pro stretch mode requires both min and max
        assert!(validate_raster_stretch_args("stretch", None, None, None).is_err());
        assert!(validate_raster_stretch_args("stretch", Some(0.0), None, None).is_err());
        assert!(validate_raster_stretch_args("stretch", None, Some(10.0), None).is_err());
        // Strict ordering: min < midpoint < max
        assert!(validate_raster_stretch_args("stretch", Some(10.0), Some(10.0), None).is_err());
        assert!(validate_raster_stretch_args("stretch", Some(20.0), Some(10.0), None).is_err());
        assert!(
            validate_raster_stretch_args("stretch", Some(-130.0), Some(10.0), Some(10.0)).is_err()
        );
        assert!(
            validate_raster_stretch_args("stretch", Some(-130.0), Some(10.0), Some(-130.0))
                .is_err()
        );
        assert!(validate_raster_stretch_args("stretch", None, None, Some(0.0)).is_err());
        assert!(validate_raster_stretch_args("stretch", Some(f64::NAN), Some(10.0), None).is_err());
    }

    #[test]
    fn test_upsert_addin_folder_xml_deduplicates_case_insensitively_l5() {
        let existing = "<?xml version=\"1.0\"?>\n<ESRI.ArcGIS.AddInFolders ver=\"1\"><ARCMAP><AddinFolder Path=\"C:\\USERS\\ALICE\\DOCUMENTS\\ARCGIS\\ADDINS\\DESKTOP10.7\"/></ARCMAP></ESRI.ArcGIS.AddInFolders>\n";
        let mixed = r"C:\Users\Alice\Documents\ArcGIS\AddIns\Desktop10.7";
        let out = upsert_addin_folder_xml(Some(existing), mixed);
        assert_eq!(
            out.matches("<AddinFolder").count(),
            1,
            "L5: same folder with different case must not be registered twice: {out}"
        );
    }
}
