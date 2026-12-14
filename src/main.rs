mod commands;
mod config;
mod engine;
mod gis;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use commands::accuracy::AccuracyCommand;
use commands::agri::AgriCommand;
use commands::coastal::CoastalCommand;
use commands::daemon::DaemonCommand;
use commands::db::DbCommand;
use commands::fetch::FetchCommand;
use commands::gp::GpCommand;
use commands::hazard::HazardCommand;
use commands::hydro::HydroCommand;
use commands::insar::InsarCommand;
use commands::layout::LayoutCommand;
use commands::live::LiveCommand;
use commands::map::MapCommand;
use commands::model::ModelCommand;
use commands::pipeline::PipelineCommand;
use commands::raster::RasterCommand;
use commands::stats::StatsCommand;
use commands::survey::SurveyCommand;
use commands::toolbox::ToolboxCommand;
use commands::topo::TopoCommand;
use engine::EngineBackend;

#[derive(Debug, Parser)]
#[command(
    name = "geokit",
    version,
    about = "Fast GIS CLI toolkit for spatial data hygiene and batch ArcGIS Pro / GDAL geoprocessing",
    long_about = None
)]
struct Cli {
    /// Custom path to ArcGIS Pro propy.bat (overrides auto-detection, geokit.toml, and GEOKIT_PROPY)
    #[arg(long, global = true, env = "GEOKIT_PROPY")]
    propy: Option<PathBuf>,

    /// Geoprocessing engine backend: auto (ArcGIS Pro if present, else GDAL), arcgis, arcmap, or gdal
    #[arg(long, global = true, env = "GEOKIT_ENGINE")]
    engine: Option<EngineBackend>,

    /// Allow overwriting existing output files (disabled by default for data safety)
    #[arg(long, global = true, env = "GEOKIT_OVERWRITE")]
    overwrite: bool,

    /// Print verbose backend and diagnostic information to stderr
    #[arg(short, long, global = true, env = "GEOKIT_VERBOSE")]
    verbose: bool,

    /// Suppress non-essential status messages
    #[arg(short, long, global = true, env = "GEOKIT_QUIET")]
    quiet: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Check environment health and detected ArcGIS installations
    Doctor {
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Create a starter geokit.toml project configuration file
    Init {
        /// Target directory (defaults to current directory)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Overwrite existing geokit.toml
        #[arg(long)]
        force: bool,
    },
    /// Audit a GIS workspace for datasets, broken shapefiles, naming issues, and clutter
    Audit {
        /// Directory to scan (defaults to current directory)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Organize scattered GIS files into structured folders (keeps shapefile & raster bundles intact)
    Organize {
        /// Directory to organize
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Target output root directory (defaults to organizing in-place)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Preview changes without moving any files
        #[arg(long)]
        dry_run: bool,
    },
    /// Sanitize GIS filenames to ArcGIS-safe snake_case (renames entire shapefile & raster bundles safely)
    Sanitize {
        /// Directory to sanitize
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Preview changes without renaming any files
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove stale .lock and temporary files from a GIS workspace
    Clean {
        /// Directory to clean
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Also remove .shp.xml and .aux.xml metadata sidecars
        #[arg(long)]
        include_xml: bool,
        /// Also remove .lock files inside File Geodatabases (.gdb) — close ArcGIS/QGIS first!
        #[arg(long)]
        include_gdb_locks: bool,
        /// Preview files that would be deleted
        #[arg(long)]
        dry_run: bool,
    },
    /// Batch geoprocessing powered by ArcGIS Pro (single-startup arcpy session)
    Gp {
        #[command(subcommand)]
        command: GpCommand,
    },
    /// Inspect and batch export ArcGIS Pro (.aprx) map layouts
    Layout {
        #[command(subcommand)]
        command: LayoutCommand,
    },
    /// Inspect and repair broken data sources in ArcGIS Pro (.aprx) projects
    Map {
        #[command(subcommand)]
        command: MapCommand,
    },
    /// Batch raster processing (mosaic, terrain slope/aspect/hillshade, zonal statistics)
    Raster {
        #[command(subcommand)]
        command: RasterCommand,
    },
    /// Hazard maps from regulation presets on ArcGIS Pro (landslide: Permen PU 22/2007)
    Hazard {
        #[command(subcommand)]
        command: HazardCommand,
    },
    /// Spatial autocorrelation & hotspot analysis on ArcGIS Pro (Moran's I, Getis-Ord Gi*, Local Moran's I)
    Stats {
        #[command(subcommand)]
        command: StatsCommand,
    },
    /// InSAR post-processing on ArcGIS Pro: LOS to vertical, validation against reference points
    Insar {
        #[command(subcommand)]
        command: InsarCommand,
    },
    /// Automated hydrology & watershed (DAS) delineation pipelines from DEM (ArcGIS Spatial Analyst)
    Hydro {
        #[command(subcommand)]
        command: HydroCommand,
    },
    /// Coastal analysis: multi-date shoreline change rates after USGS DSAS (100% native Rust, projected CRS in metres)
    Coastal {
        #[command(subcommand)]
        command: CoastalCommand,
    },
    /// Generate ModelBuilder-ready ArcGIS Python Toolboxes (.pyt)
    Toolbox {
        #[command(subcommand)]
        command: ToolboxCommand,
    },
    /// Create and execute declarative multi-step GIS pipelines (pipeline.toml)
    Pipeline {
        #[command(subcommand)]
        command: PipelineCommand,
    },
    /// Scientific accuracy assessment: stratified random sampling, Confusion Matrix (OA/Kappa/F1), RMSE/LE90/CE90, & ROC-AUC (no ArcGIS needed)
    Accuracy {
        #[command(subcommand)]
        command: AccuracyCommand,
    },
    /// Spatial modeling & multi-criteria decision analysis (AHP pairwise weighting with Saaty CR < 0.10 validation, no ArcGIS needed)
    Model {
        #[command(subcommand)]
        command: ModelCommand,
    },
    /// Check for and install the latest GeoKit GitHub Release with automatic SHA-256 verification
    Update {
        /// Check if a newer release is available without modifying the binary
        #[arg(long)]
        check: bool,
        /// Install a specific release tag (e.g. v2.13.0) instead of latest
        #[arg(long)]
        version: Option<String>,
        /// Reinstall even if already on the latest version
        #[arg(long)]
        force: bool,
        /// Print machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// Run Spatial Quality Assurance checks (CRS uniformity, invalid geometry, NULL fields, polygon overlaps), or with --profile audit a map layout against a standard
    Qa {
        /// File, folder, or .gdb to inspect (not with --profile)
        #[arg(required_unless_present = "profile")]
        input: Option<PathBuf>,
        /// Audit a layout of --project against a standard: perkabig (PerKaBIG 3/2016 Peta Desa) or figure (journal figure, with --journal). ArcGIS Pro; read only
        #[arg(long, conflicts_with_all = ["input", "expected_epsg", "check_nulls", "check_overlaps"])]
        profile: Option<String>,
        /// --profile: the ArcGIS Pro project (.aprx); it is opened read only and never saved
        #[arg(long)]
        project: Option<PathBuf>,
        /// --profile: layout name (required when the project has more than one)
        #[arg(long)]
        layout: Option<String>,
        /// --profile figure: journal whose rules apply (as in live layout --template figure)
        #[arg(long)]
        journal: Option<String>,
        /// --profile perkabig: `geokit accuracy` JSON report (with --scale) to check the CE90 class and the CE90 sentence
        #[arg(long)]
        accuracy_json: Option<PathBuf>,
        /// --profile: write the audit to a .md or .json file, or a folder (both)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Expected EPSG code (defaults to geokit.toml defaults.epsg if set)
        #[arg(long)]
        expected_epsg: Option<u32>,
        /// Comma-separated required field names to check for NULL/empty values (e.g. "DESA,KELAS")
        #[arg(long)]
        check_nulls: Option<String>,
        /// Check for overlapping polygons within each polygon layer
        #[arg(long)]
        check_overlaps: bool,
        /// Return non-zero exit code when any QA issue or mixed CRS is detected (for CI/pipelines)
        #[arg(long)]
        strict: bool,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Run BIG topology checks & automated fixes (overlaps, interior gaps, slivers, dangles, duplicates)
    Topo {
        #[command(subcommand)]
        command: TopoCommand,
    },
    /// Generate a clean Markdown (.md), HTML (.html), or JSON workspace inventory report (no ArcGIS needed)
    Report {
        /// Directory to report on (defaults to current directory)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Output report path (.md, .html, or .json)
        #[arg(short, long, default_value = "geokit_report.html")]
        out: PathBuf,
    },
    /// Download free public spatial data (OpenStreetMap roads/rivers/buildings & 30m SRTM DEM) for any AOI (no ArcGIS needed)
    Fetch {
        #[command(subcommand)]
        command: FetchCommand,
    },
    /// Batch push/pull vector layers between local GIS files (.shp/.gpkg/.geojson) and PostgreSQL/PostGIS via GDAL
    Db {
        #[command(subcommand)]
        command: DbCommand,
    },
    /// Export one or more .shp/.geojson layers into a single self-contained multi-layer interactive Leaflet HTML webmap (no ArcGIS needed)
    Webmap {
        /// One or more input shapefile (.shp) or GeoJSON (.geojson) layers
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Output standalone .html file path
        #[arg(short, long, default_value = "geokit_webmap.html")]
        out: PathBuf,
        /// Attribute field to colorize & summarize in legend (e.g. KELAS, TUTUPAN)
        #[arg(long)]
        field: Option<String>,
        /// Color palette preset: hazard-pastel, hazard, viridis, blue, category, or klhk (23-class Indonesian Land Cover)
        #[arg(long, default_value = "hazard-pastel")]
        preset: String,
        /// Map title displayed in the header card
        #[arg(long)]
        title: Option<String>,
        /// Default basemap: satellite, osm, light, topo, or dark
        #[arg(long, default_value = "satellite")]
        basemap: String,
        /// Optional coordinate simplification tolerance in degrees (e.g. 0.0002 to keep huge shapefiles lightweight)
        #[arg(long, default_value_t = 0.0001)]
        simplify: f64,
    },
    /// Control a currently open ArcMap 10.x window live (add/remove/zoom/select/export/run-gp)
    Live {
        /// ArcGIS Pro: work on this map (exact name) instead of the active one
        #[arg(long, global = true, env = "GEOKIT_LIVE_MAP")]
        map: Option<String>,
        /// ArcGIS Pro: layout (exact name) for atlas, layout and export, instead of guessing
        #[arg(long, global = true, env = "GEOKIT_LIVE_LAYOUT")]
        layout: Option<String>,
        #[command(subcommand)]
        command: Box<LiveCommand>,
    },
    /// Manage a persistent warm ArcPy worker daemon (skips 8s `import arcpy` startup for 5x-15x faster commands!)
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    /// Run geokit as a Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio
    Mcp,
    /// Drone survey flight blocks (DJI Pilot 2 KML) and GCP/ICP ground control planning (100% Native Rust)
    Survey {
        #[command(subcommand)]
        command: SurveyCommand,
    },
    /// Good Agricultural Practices (GAP): EUDR/TRACES compliance audit, Indonesian riparian/peat exclusions, plantation population, & Permentan 47/2006 slope guidance (100% Native Rust)
    Agri {
        #[command(subcommand)]
        command: AgriCommand,
    },
}

fn resolve_engine(cli_engine: Option<EngineBackend>, cfg_engine: Option<&str>) -> EngineBackend {
    if let Some(e) = cli_engine {
        return e;
    }
    match cfg_engine.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("arcgis") => EngineBackend::Arcgis,
        Some("arcmap") => EngineBackend::Arcmap,
        Some("gdal") => EngineBackend::Gdal,
        _ => EngineBackend::Auto,
    }
}

/// Runs the CLI on a dedicated thread with a large stack. The default 1 MB main-thread stack on
/// Windows (MSVC) is not enough for clap's deeply nested derive parser in unoptimized builds.
fn main() -> Result<()> {
    let handle = std::thread::Builder::new()
        .name("geokit-main".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(real_main)?;
    match handle.join() {
        Ok(result) => result,
        Err(_) => anyhow::bail!("geokit main thread panicked"),
    }
}

fn real_main() -> Result<()> {
    let cli = Cli::parse();
    if cli.overwrite {
        commands::mcp::ensure_mcp_overwrite_allowed("--overwrite")?;
    }
    engine::set_overwrite(cli.overwrite);
    engine::set_verbose(cli.verbose);
    engine::set_quiet(cli.quiet);
    let cwd = std::env::current_dir()?;
    let (cfg, cfg_path) = config::load_config(&cwd)?;
    let effective_propy = cli.propy.as_deref().or(cfg.arcgis.propy.as_deref());
    let effective_engine = resolve_engine(cli.engine, cfg.defaults.engine.as_deref());

    match cli.command {
        Commands::Doctor { json } => {
            commands::doctor::run(effective_propy, cfg_path.as_deref(), json)
        }
        Commands::Init { path, force } => commands::init::run(&path, force),
        Commands::Audit { path, json } => commands::audit::run(&path, json),
        Commands::Organize {
            path,
            output,
            dry_run,
        } => {
            let (dir_cfg, _) = config::load_config(&path)?;
            commands::organize::run(&path, output.as_deref(), dry_run, &dir_cfg.folders)
        }
        Commands::Sanitize { path, dry_run } => commands::sanitize::run(&path, dry_run),
        Commands::Clean {
            path,
            include_xml,
            include_gdb_locks,
            dry_run,
        } => commands::clean::run(&path, include_xml, include_gdb_locks, dry_run),
        Commands::Gp { command } => {
            commands::gp::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Layout { command } => {
            commands::layout::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Map { command } => {
            commands::map::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Raster { command } => {
            commands::raster::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Hazard { command } => commands::hazard::run(command, effective_propy),
        Commands::Stats { command } => commands::stats::run(command, effective_propy),
        Commands::Insar { command } => {
            commands::insar::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Hydro { command } => {
            commands::hydro::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Coastal { command } => commands::coastal::run(command),
        Commands::Toolbox { command } => commands::toolbox::run(command),
        Commands::Pipeline { command } => {
            commands::pipeline::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Accuracy { command } => commands::accuracy::run(command),
        Commands::Model { command } => commands::model::run(command, effective_propy),
        Commands::Update {
            check,
            version,
            force,
            json,
        } => commands::update::run(check, version.as_deref(), force, json),
        Commands::Survey { command } => commands::survey::run(command),
        Commands::Agri { command } => commands::agri::run(command),
        Commands::Qa {
            profile: Some(profile),
            project,
            layout,
            journal,
            accuracy_json,
            out,
            strict,
            json,
            ..
        } => commands::qa_standard::run(
            commands::qa_standard::StandardOptions {
                profile,
                project,
                layout,
                journal,
                accuracy_json,
                out,
                strict,
                json,
            },
            effective_propy,
        ),
        Commands::Qa {
            input,
            expected_epsg,
            check_nulls,
            check_overlaps,
            strict,
            json,
            project,
            layout,
            journal,
            accuracy_json,
            out,
            ..
        } => {
            if project.is_some()
                || layout.is_some()
                || journal.is_some()
                || accuracy_json.is_some()
                || out.is_some()
            {
                anyhow::bail!(
                    "--project, --layout, --journal, --accuracy-json and --out are for --profile."
                );
            }
            let Some(input) = input else {
                anyhow::bail!("geokit qa needs an INPUT path, or --profile.");
            };
            commands::qa::run(
                &input,
                commands::qa::QaOptions {
                    expected_epsg,
                    check_nulls,
                    check_overlaps,
                    strict,
                    json,
                },
                effective_propy,
                &cfg,
                effective_engine,
            )
        }
        Commands::Topo { command } => {
            commands::topo::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Report { path, out } => commands::report::run(&path, &out),
        Commands::Fetch { command } => commands::fetch::run(command),
        Commands::Db { command } => commands::db::run(command),
        Commands::Webmap {
            inputs,
            out,
            field,
            preset,
            title,
            basemap,
            simplify,
        } => commands::webmap::run(
            &inputs,
            &out,
            field.as_deref(),
            &preset,
            title.as_deref(),
            &basemap,
            simplify,
        ),
        Commands::Live {
            map,
            layout,
            command,
        } => commands::live::run(*command, map, layout),
        Commands::Daemon { command } => {
            commands::daemon::run(command, effective_propy, &cfg, effective_engine)
        }
        Commands::Mcp => commands::mcp::run(),
    }
}
