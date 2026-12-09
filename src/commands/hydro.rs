use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand, ValueEnum};
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::config::GeokitConfig;
use crate::engine::{
    abs_string, resolve_backend, run_arcmap_job, run_arcpy_job, EngineBackend, ResolvedBackend,
};

use super::water_balance::{Columns, MockParams, TmParams};
use super::water_balance_report::{self as wb_report, Method, WaterBalanceRun};

/// Water-balance method for `hydro water-balance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WaterBalanceMethod {
    /// F.J. Mock (1973): soil moisture + groundwater storage -> discharge (m3/s), Q80/Q90
    Mock,
    /// Thornthwaite-Mather (1957): APWL soil-moisture bookkeeping -> surplus and deficit
    Thornthwaite,
}

// GeoKit starting values for uncalibrated runs (spec v3.0 §1; catalog `water_balance_mock_tm.toml`).
const DEFAULT_M_PCT: f64 = 30.0;
const DEFAULT_SMC_MM: f64 = 200.0;
const DEFAULT_INFILTRATION: f64 = 0.4;
const DEFAULT_RECESSION: f64 = 0.6;
const DEFAULT_V_INIT_MM: f64 = 100.0;
const DEFAULT_WHC_MM: f64 = 150.0;

#[derive(Debug, Subcommand)]
pub enum HydroCommand {
    /// End-to-end watershed (DAS) delineation from DEM: Fill -> FlowDir -> FlowAcc -> Streams -> Watershed
    Delineate {
        /// Input DEM raster (recommended in projected CRS such as UTM)
        dem: PathBuf,
        /// Output directory for intermediate rasters and final stream/watershed shapefiles
        #[arg(short, long)]
        out: PathBuf,
        /// Flow accumulation cell threshold for stream extraction (default: 1000)
        #[arg(long, default_value_t = 1000)]
        threshold: u64,
        /// Optional outlet / pour point shapefile or feature class to delineate watershed polygon
        #[arg(long)]
        pour_point: Option<PathBuf>,
        /// Snap distance for pour point in map units (default: 100.0)
        #[arg(long, default_value_t = 100.0)]
        snap_dist: f64,
    },
    /// Delineate all drainage basins across a DEM into a polygon shapefile (no pour point required)
    Basin {
        /// Input DEM raster
        dem: PathBuf,
        /// Output directory for filled DEM, flow direction, and basins.shp
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Coastal / rob flood inundation (bathtub) from a DEM across water levels; only water joined to --sea floods the land
    FloodInundation {
        /// Input DEM raster (elevation in meters; projected CRS recommended)
        dem: PathBuf,
        /// Sea polygon, shoreline or water points (.shp/.gpkg/.gdb); land below the level floods only where it is joined to these (8 neighbours)
        #[arg(long)]
        sea: PathBuf,
        /// Comma-separated water-level scenarios in meters (e.g. "0.5,1.0,1.5,2.0")
        #[arg(long, default_value = "0.5,1.0,1.5")]
        levels: String,
        /// Output directory for depth rasters (depth_<L>m.tif), polygons (flood_<L>m.shp), & summary table
        #[arg(short, long)]
        out: PathBuf,
        /// Optional AOI polygon to clip/mask inundation extent
        #[arg(long)]
        aoi: Option<PathBuf>,
        /// Also export dissolved flood polygon shapefiles with AREA_HA (default: true)
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        polygons: bool,
        /// Optional summary report output (.md, .csv, or .json; defaults to <out>/inundation_summary.md)
        #[arg(long)]
        table: Option<PathBuf>,
        /// Print machine-readable JSON summary to stdout
        #[arg(long)]
        json: bool,
    },
    /// Monthly catchment water balance and river discharge from a CSV (F.J. Mock or Thornthwaite-Mather), no ArcGIS needed
    WaterBalance {
        /// Monthly CSV (',' or ';' separated; UTF-8 BOM ok) with MONTH or DATE, P_MM, PET_MM, RAIN_DAYS (Mock) and optional DAYS_IN_MONTH
        input: PathBuf,
        /// Method: mock (discharge, Q80/Q90) or thornthwaite (surplus/deficit only)
        #[arg(long, value_enum)]
        method: WaterBalanceMethod,
        /// Catchment area in km2 (required for mock)
        #[arg(long)]
        area_km2: Option<f64>,
        /// Mock: exposed surface m in percent, 0-100 (default 30)
        #[arg(long)]
        m_pct: Option<f64>,
        /// Mock: soil moisture capacity SMC in mm (default 200)
        #[arg(long)]
        smc: Option<f64>,
        /// Mock: infiltration coefficient i, 0-1 (default 0.4)
        #[arg(long)]
        infiltration: Option<f64>,
        /// Mock: groundwater recession factor k, 0-1 (default 0.6)
        #[arg(long)]
        recession: Option<f64>,
        /// Mock: initial soil moisture in mm (default = SMC)
        #[arg(long)]
        sm_init: Option<f64>,
        /// Mock: initial groundwater storage in mm (default 100)
        #[arg(long)]
        v_init: Option<f64>,
        /// Thornthwaite: water holding capacity WHC in mm (default 150)
        #[arg(long)]
        whc: Option<f64>,
        /// Thornthwaite: initial soil moisture storage in mm (default = WHC)
        #[arg(long)]
        st_init: Option<f64>,
        /// Month label column (falls back to DATE)
        #[arg(long, default_value = "MONTH")]
        col_month: String,
        /// Monthly rainfall column (mm)
        #[arg(long, default_value = "P_MM")]
        col_rain: String,
        /// Monthly potential evapotranspiration column (mm)
        #[arg(long, default_value = "PET_MM")]
        col_pet: String,
        /// Rain days column (required for mock)
        #[arg(long, default_value = "RAIN_DAYS")]
        col_days: String,
        /// Report output: .csv, .md or .json file, or a folder (writes water_balance.csv/.md/.json)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print the full result as JSON to stdout
        #[arg(long)]
        json: bool,
    },
    /// SCS Curve Number runoff (NEH-630 Ch.10 / TR-55) from land-cover polygons or a class table (native), or a land-cover raster (ArcGIS Pro)
    Cn {
        /// Land units: polygon .shp / .geojson in a projected metric CRS (area from geometry), a .csv with an area column in hectares, or an integer land-cover raster .tif/.img (needs --hsg-layer, ArcGIS Pro)
        input: PathBuf,
        /// Design storm rainfall depth P in mm
        #[arg(long)]
        rain_mm: f64,
        /// Attribute that already holds CN (ARC II); otherwise use --lulc-field + --hsg-field
        #[arg(long, conflicts_with_all = ["lulc_field", "hsg_field", "preset", "lookup"])]
        cn_field: Option<String>,
        /// Land-cover class attribute (KLHK class names for --preset klhk-tr55); for a raster, the attribute-table field with the class name (default: the pixel value, matched through --lookup)
        #[arg(long)]
        lulc_field: Option<String>,
        /// Hydrologic soil group attribute (A, B, C, D, A/D, B/D, C/D); for --hsg-layer, its field (required for polygons)
        #[arg(long)]
        hsg_field: Option<String>,
        /// Raster mode: soil groups as an integer raster or polygons, rasterized onto the land-cover grid
        #[arg(long)]
        hsg_layer: Option<PathBuf>,
        /// Raster mode: folder for cn.tif (CN at the chosen ARC) and q_mm.tif (runoff depth)
        #[arg(long)]
        raster_out: Option<PathBuf>,
        /// Built-in class-to-CN table (klhk-tr55: GeoKit draft assumption, see report notes)
        #[arg(long)]
        preset: Option<String>,
        /// CSV class,a,b,c,d[,source] with CN (ARC II) per HSG; overrides the preset
        #[arg(long)]
        lookup: Option<PathBuf>,
        /// How to read dual groups A/D, B/D, C/D (required when they occur)
        #[arg(long, value_enum)]
        dual_hsg: Option<CnDualHsg>,
        /// Antecedent runoff condition: 1 (dry), 2 (average, tables), 3 (wet)
        #[arg(long, default_value = "2", value_parser = ["1", "2", "3"])]
        arc: String,
        /// Initial abstraction ratio Ia/S (TR-55 tables assume 0.2)
        #[arg(long, default_value_t = 0.2)]
        ia_ratio: f64,
        /// CSV input only: area column in hectares
        #[arg(long, default_value = "AREA_HA")]
        area_field: String,
        /// Report output: .csv, .md or .json file, or a folder (writes curve_number.csv/.md/.json)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print the full result as JSON to stdout
        #[arg(long)]
        json: bool,
    },
    /// USLE soil loss, erosion hazard (TBE) and sediment yield (Permenhut P.32/2009): per land unit natively, or per cell on ArcGIS Pro with --dem or --ls
    Usle(Box<UsleArgs>),
    /// Areal rainfall of a catchment from station records: Thiessen weights from grid points (NWS), optional flagged NWS quadrant estimate of missing values (native)
    Rainfall(Box<super::rainfall_report::RainfallArgs>),
    /// MUSLE sediment yield per storm event (Williams 1975, SI form as in SWAT): from runoff depth Q, peak discharge qp and catchment K, LS, C, P (native)
    Musle(Box<super::musle::MusleArgs>),
    /// Soil erodibility K from texture by the standard or the RUSLE2 modified nomograph (RUSLE2 Science Doc. Eqs. 4.1-4.11), per soil sample of a CSV or soil polygon of a shapefile; adds K_US and K_SI (native)
    SoilK(Box<super::soil_k::SoilKArgs>),
    /// Design rainfall from annual maximum daily rainfall by SNI 2415:2016: six distributions fitted, Chi-Square and K-S tested, the chosen one gives R24 per return period and Mononobe intensities (native)
    DesignStorm(Box<super::design_storm_cli::DesignStormArgs>),
    /// Synthetic unit hydrograph for 1 mm by SNI 2415:2016 (SCS, Nakayasu, Snyder-Alexeyev, ITB-1, ITB-2) with a volume check that fails by default, and the flood hydrograph of an effective-rain hyetograph (native)
    UnitHydrograph(Box<super::unit_hydrograph_cli::UnitHydrographArgs>),
    /// Open-channel capacity by Manning/Strickler (KP-03 2013, Permen PU 12/2014): single or compound section, mixed roughness, Froude class, freeboard, normal depth of a design discharge and a rating curve with the non-monotonic check (native)
    Channel(Box<super::channel_cli::ChannelArgs>),
}

/// Flags of `hydro usle` (boxed in `HydroCommand`: the largest variant by far).
#[derive(Debug, Args)]
pub struct UsleArgs {
    /// Land units: polygon .shp / .geojson in a projected metric CRS (area from geometry), or a .csv with an area column in hectares. Leave out for the raster mode
    #[arg(required_unless_present_any = ["dem", "ls"], conflicts_with_all = ["dem", "ls"])]
    input: Option<PathBuf>,
    /// Raster mode (ArcGIS Pro): DEM in a projected metric CRS; LS from its slope and --slope-length (P.32/2009 p. 45-46), or from its flow accumulation with --ls-method. Sets the grid
    #[arg(long, conflicts_with = "ls")]
    dem: Option<PathBuf>,
    /// LS from --dem: p32 (default, needs --slope-length), moore-burch or desmet-govers (D8 flow accumulation; the other flow method is reported for comparison)
    #[arg(long, value_enum)]
    ls_method: Option<super::usle_ls_dem::LsMethod>,
    /// Moore & Burch exponent m (default 0.4)
    #[arg(long)]
    ls_m: Option<f64>,
    /// Moore & Burch exponent n (default 1.3)
    #[arg(long)]
    ls_n: Option<f64>,
    /// Desmet & Govers: rill to interrill ratio for McCool m (beta x0.5 / x1 / x2; default moderate)
    #[arg(long, value_enum)]
    rill_ratio: Option<super::usle_ls_dem::RillRatio>,
    /// Flow methods: cap the upstream flow length in metres (e.g. 304.8, the RUSLE2 maximum); default no cap
    #[arg(long)]
    max_slope_length: Option<f64>,
    /// Flow methods: route the DEM as given, without filling sinks (closed basins, lake catchments)
    #[arg(long)]
    no_fill: bool,
    /// Raster mode (ArcGIS Pro): ready LS raster; sets the grid
    #[arg(long)]
    ls: Option<PathBuf>,
    /// Slope length L in metres for --dem: a number, a raster, or polygons with --slope-length-field
    #[arg(long, requires = "dem")]
    slope_length: Option<String>,
    /// Numeric field of the --slope-length polygons
    #[arg(long, requires = "slope_length")]
    slope_length_field: Option<String>,
    /// Vector mode: attribute with rainfall erosivity R per unit. Raster mode: numeric field of the --r polygons
    #[arg(long, conflicts_with = "r_csv")]
    r_field: Option<String>,
    /// Vector mode: one R value for all units. Raster mode: a number, a raster, or polygons with --r-field
    #[arg(long, conflicts_with = "r_csv")]
    r: Option<String>,
    /// CSV of 12 long-term mean months (MONTH, RAIN_CM; Bols also RAIN_DAYS, MAXP_CM): R summed over the year
    #[arg(long, requires = "r_method")]
    r_csv: Option<PathBuf>,
    /// Monthly R formula for --r-csv: bols (Java/Madura; rain, days, max daily rain) or lenvain (rain only)
    #[arg(long, value_enum, requires = "r_csv")]
    r_method: Option<super::usle::RMethod>,
    /// Raster mode: soil erodibility K as a number, a raster, or polygons with --k-field
    #[arg(long)]
    k: Option<String>,
    /// Raster mode: cover management C (0-1) as a number, a raster, or polygons with --c-field
    #[arg(long)]
    c: Option<String>,
    /// Raster mode: conservation practice P (0-1) as a number, a raster, or polygons with --p-field
    #[arg(long)]
    p: Option<String>,
    /// Raster mode: soil depth (solum, cm) as a number, a raster, or polygons with --solum-field; gives TBE
    #[arg(long)]
    solum: Option<String>,
    /// Raster mode: tolerated erosion T in t/ha/yr (P.61/2014 Tabel 4) as a number, a raster, or polygons with --t-field; gives the erosion index IE = A / T
    #[arg(long)]
    t: Option<String>,
    /// Numeric field of the --t polygons
    #[arg(long, requires = "t")]
    t_field: Option<String>,
    /// Raster mode: soil thickness in cm as a number, a raster, or polygons with --soil-depth-field; checks --t against P.61/2014 Tabel 4
    #[arg(long, requires = "t")]
    soil_depth: Option<String>,
    /// Numeric field of the --soil-depth polygons
    #[arg(long, requires = "soil_depth")]
    soil_depth_field: Option<String>,
    /// Vector mode: soil erodibility K attribute. Raster mode: numeric field of the --k polygons
    #[arg(long)]
    k_field: Option<String>,
    /// Vector mode: slope length and steepness LS attribute
    #[arg(long)]
    ls_field: Option<String>,
    /// Vector mode: cover management C attribute (0-1). Raster mode: numeric field of the --c polygons
    #[arg(long)]
    c_field: Option<String>,
    /// Vector mode: conservation practice P attribute (0-1). Raster mode: numeric field of the --p polygons
    #[arg(long)]
    p_field: Option<String>,
    /// Vector mode: soil depth (solum) attribute in cm, gives TBE. Raster mode: numeric field of the --solum polygons
    #[arg(long)]
    solum_field: Option<String>,
    /// Vector mode: sub-catchment attribute. Raster mode: name field of the --subbasins polygons. Sediment yield per sub-catchment (default: all as one)
    #[arg(long)]
    subbasin_field: Option<String>,
    /// Raster mode: sub-catchment polygons (with --subbasin-field)
    #[arg(long, requires = "subbasin_field")]
    subbasins: Option<PathBuf>,
    /// Raster mode: compute only inside these polygons (e.g. the catchment boundary)
    #[arg(long)]
    aoi: Option<PathBuf>,
    /// Raster mode: folder for usle_a_ton_ha_yr.tif, erosion_class.tif, tbe_class.tif (with --solum) and ls.tif (with --dem)
    #[arg(long)]
    raster_out: Option<PathBuf>,
    /// Unit id attribute for the report (default: row number)
    #[arg(long)]
    id_field: Option<String>,
    /// Sediment delivery ratio formula; no sediment yield without it
    #[arg(long, value_enum)]
    sdr: Option<super::usle::SdrMethod>,
    /// Soil bulk density in g/cm3, for soil loss in mm/yr (with --sdr)
    #[arg(long, default_value_t = 1.2)]
    bulk_density: f64,
    /// CSV input only: area column in hectares
    #[arg(long, default_value = "AREA_HA")]
    area_field: String,
    /// Report output: .csv, .md or .json file, or a folder (writes usle.csv/.md/.json)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CnDualHsg {
    /// Drained: use the first letter (A/D -> A)
    Drained,
    /// Undrained: use D
    Undrained,
}

#[derive(Debug, Serialize)]
struct HydroPayload {
    action: String,
    dem: String,
    out: String,
    threshold: Option<u64>,
    pour_point: Option<String>,
    snap_dist: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<Vec<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aoi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sea: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    polygons: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    json: Option<bool>,
}

pub fn parse_flood_levels(raw: &str) -> Result<Vec<f64>> {
    let mut out = Vec::new();
    for tok in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let v = tok.parse::<f64>().map_err(|_| {
            anyhow::anyhow!(
                "Invalid water level '{tok}' in --levels (expected meters, e.g. 0.5,1.0,1.5)."
            )
        })?;
        if !v.is_finite() {
            bail!("Non-finite water level '{tok}' in --levels.");
        }
        out.push(v);
    }
    if out.is_empty() {
        bail!("--levels must contain at least one numeric water level (e.g. '0.5,1.0,1.5').");
    }
    if out.len() > 50 {
        bail!(
            "--levels cannot exceed 50 scenarios in a single run (received {}).",
            out.len()
        );
    }
    Ok(out)
}

pub fn run(
    cmd: HydroCommand,
    override_propy: Option<&Path>,
    cfg: &GeokitConfig,
    backend: EngineBackend,
) -> Result<()> {
    let cmd = match cmd {
        HydroCommand::WaterBalance { .. } => return run_water_balance(cmd),
        HydroCommand::Cn { .. } => return run_cn(cmd, override_propy, cfg, backend),
        HydroCommand::Usle(args) => return run_usle(*args, override_propy, cfg, backend),
        HydroCommand::Rainfall(args) => return super::rainfall_report::run(*args),
        HydroCommand::Musle(args) => return super::musle::run(*args),
        HydroCommand::SoilK(args) => return super::soil_k::run(*args),
        HydroCommand::DesignStorm(args) => return super::design_storm_cli::run(*args),
        HydroCommand::UnitHydrograph(args) => return super::unit_hydrograph_cli::run(*args),
        HydroCommand::Channel(args) => return super::channel_cli::run(*args),
        other => other,
    };
    let resolved = resolve_backend(backend, override_propy, cfg.arcgis.arcmap_python.as_deref());

    let payload = match cmd {
        HydroCommand::WaterBalance { .. }
        | HydroCommand::Cn { .. }
        | HydroCommand::Usle(_)
        | HydroCommand::Rainfall(_)
        | HydroCommand::Musle(_)
        | HydroCommand::SoilK(_)
        | HydroCommand::DesignStorm(_)
        | HydroCommand::UnitHydrograph(_)
        | HydroCommand::Channel(_) => {
            unreachable!("handled above")
        }
        HydroCommand::Delineate {
            dem,
            out,
            threshold,
            pour_point,
            snap_dist,
        } => {
            if !dem.is_file() {
                bail!("Input DEM file does not exist: {}", dem.display());
            }
            if let Some(ref pp) = pour_point {
                if !pp.exists() {
                    bail!("Pour point file does not exist: {}", pp.display());
                }
            }
            HydroPayload {
                action: "hydro_delineate".into(),
                dem: abs_string(&dem),
                out: abs_string(&out),
                threshold: Some(threshold),
                pour_point: pour_point.as_deref().map(abs_string),
                snap_dist: Some(snap_dist),
                levels: None,
                aoi: None,
                sea: None,
                polygons: None,
                table: None,
                json: None,
            }
        }
        HydroCommand::Basin { dem, out } => {
            if !dem.is_file() {
                bail!("Input DEM file does not exist: {}", dem.display());
            }
            HydroPayload {
                action: "hydro_basin".into(),
                dem: abs_string(&dem),
                out: abs_string(&out),
                threshold: None,
                pour_point: None,
                snap_dist: None,
                levels: None,
                aoi: None,
                sea: None,
                polygons: None,
                table: None,
                json: None,
            }
        }
        HydroCommand::FloodInundation {
            dem,
            sea,
            levels,
            out,
            aoi,
            polygons,
            table,
            json,
        } => {
            if !dem.is_file() {
                bail!("Input DEM file does not exist: {}", dem.display());
            }
            if let Some(ref a) = aoi {
                if !a.exists() {
                    bail!("AOI file does not exist: {}", a.display());
                }
            }
            if !sea.exists() {
                bail!("Sea file does not exist: {}", sea.display());
            }
            let parsed_levels = parse_flood_levels(&levels)?;
            HydroPayload {
                action: "hydro_flood_inundation".into(),
                dem: abs_string(&dem),
                out: abs_string(&out),
                threshold: None,
                pour_point: None,
                snap_dist: None,
                levels: Some(parsed_levels),
                aoi: aoi.as_deref().map(abs_string),
                sea: Some(abs_string(&sea)),
                polygons: Some(polygons),
                table: table.as_deref().map(abs_string),
                json: Some(json),
            }
        }
    };

    if resolved == ResolvedBackend::Arcmap {
        run_arcmap_job(cfg.arcgis.arcmap_python.as_deref(), &payload)
    } else {
        run_arcpy_job(override_propy, &payload)
    }
}

/// Fills unset parameters with GeoKit's starting values and records which were defaulted.
fn run_water_balance(cmd: HydroCommand) -> Result<()> {
    let HydroCommand::WaterBalance {
        input,
        method,
        area_km2,
        m_pct,
        smc,
        infiltration,
        recession,
        sm_init,
        v_init,
        whc,
        st_init,
        col_month,
        col_rain,
        col_pet,
        col_days,
        out,
        json,
    } = cmd
    else {
        unreachable!("run_water_balance only takes HydroCommand::WaterBalance");
    };
    let mut defaulted = Vec::new();
    let mut pick = |v: Option<f64>, dflt: f64, name: &'static str| {
        v.unwrap_or_else(|| {
            defaulted.push(name);
            dflt
        })
    };
    let method = match method {
        WaterBalanceMethod::Mock => Method::Mock,
        WaterBalanceMethod::Thornthwaite => Method::Thornthwaite,
    };
    let (mock, tm) = if method == Method::Mock {
        let smc = pick(smc, DEFAULT_SMC_MM, "SMC (200 mm)");
        let mock = MockParams {
            m_pct: pick(m_pct, DEFAULT_M_PCT, "m (30%)"),
            smc,
            infiltration: pick(infiltration, DEFAULT_INFILTRATION, "i (0.4)"),
            recession: pick(recession, DEFAULT_RECESSION, "k (0.6)"),
            sm_init: pick(sm_init, smc, "SM_init (= SMC)"),
            v_init: pick(v_init, DEFAULT_V_INIT_MM, "V_init (100 mm)"),
        };
        (
            mock,
            TmParams {
                whc: DEFAULT_WHC_MM,
                st_init: DEFAULT_WHC_MM,
            },
        )
    } else {
        let whc = pick(whc, DEFAULT_WHC_MM, "WHC (150 mm)");
        let tm = TmParams {
            whc,
            st_init: pick(st_init, whc, "ST_init (= WHC)"),
        };
        let mock = MockParams {
            m_pct: DEFAULT_M_PCT,
            smc: DEFAULT_SMC_MM,
            infiltration: DEFAULT_INFILTRATION,
            recession: DEFAULT_RECESSION,
            sm_init: DEFAULT_SMC_MM,
            v_init: DEFAULT_V_INIT_MM,
        };
        (mock, tm)
    };
    wb_report::run(&WaterBalanceRun {
        input,
        method,
        area_km2,
        mock,
        tm,
        defaulted,
        cols: Columns {
            month: col_month,
            rain: col_rain,
            pet: col_pet,
            days: col_days,
        },
        out,
        json,
        overwrite: crate::engine::overwrite_enabled(),
    })
}

fn run_cn(
    cmd: HydroCommand,
    override_propy: Option<&Path>,
    cfg: &GeokitConfig,
    backend: EngineBackend,
) -> Result<()> {
    use super::curve_number::Arc;
    use super::curve_number_raster::{self as cn_raster, CnRasterRun};
    use super::curve_number_report::{self as cn_report, CnRun, CnSource};
    let HydroCommand::Cn {
        input,
        rain_mm,
        cn_field,
        lulc_field,
        hsg_field,
        hsg_layer,
        raster_out,
        preset,
        lookup,
        dual_hsg,
        arc,
        ia_ratio,
        area_field,
        out,
        json,
    } = cmd
    else {
        unreachable!("run_cn only takes HydroCommand::Cn");
    };
    let arc = match arc.as_str() {
        "1" => Arc::I,
        "3" => Arc::III,
        _ => Arc::II,
    };
    let raster = cn_raster::is_raster(&input);
    if !raster && (hsg_layer.is_some() || raster_out.is_some()) {
        bail!("--hsg-layer and --raster-out are for a land-cover raster input (.tif/.img).");
    }
    let source = match (&cn_field, raster) {
        (Some(field), false) => CnSource::Field(field.clone()),
        (Some(_), true) => bail!("--cn-field is for vector or table input; a raster needs --hsg-layer with --preset and/or --lookup."),
        (None, false) => match (&lulc_field, &hsg_field) {
            (Some(l), Some(h)) => cn_classes(l, h, &preset, &lookup, dual_hsg)?,
            _ => bail!("Give --cn-field, or --lulc-field with --hsg-field."),
        },
        // Internal keys are set by the raster mode; the user's field names go to the runner.
        (None, true) => cn_classes("CLASS", "HSG", &preset, &lookup, dual_hsg)?,
    };
    let base = CnRun {
        input,
        rain_mm,
        arc,
        ia_ratio,
        source,
        lookup_path: lookup,
        area_field,
        out,
        json,
        overwrite: crate::engine::overwrite_enabled(),
    };
    if !raster {
        return cn_report::run(&base);
    }
    let Some(hsg_layer) = hsg_layer else {
        bail!("A land-cover raster needs --hsg-layer (soil-group raster or polygons).");
    };
    let resolved = resolve_backend(backend, override_propy, cfg.arcgis.arcmap_python.as_deref());
    if resolved != ResolvedBackend::Arcgis {
        bail!("The raster mode of `hydro cn` runs on ArcGIS Pro (Spatial Analyst) for now; ArcMap 10.x and GDAL are not supported yet. Use polygons for the native mode.");
    }
    cn_raster::run(&CnRasterRun {
        base,
        hsg_layer,
        raster_out,
        lulc_field,
        hsg_field,
        override_propy: override_propy.map(Path::to_path_buf),
    })
}

fn run_usle(
    args: UsleArgs,
    override_propy: Option<&Path>,
    cfg: &GeokitConfig,
    backend: EngineBackend,
) -> Result<()> {
    use super::usle_raster::{self as usle_raster, RasterArgs};
    use super::usle_report::{self as usle_report, RSource, UsleRun};
    let UsleArgs {
        input,
        dem,
        ls,
        slope_length,
        slope_length_field,
        ls_method,
        ls_m,
        ls_n,
        rill_ratio,
        max_slope_length,
        no_fill,
        r_field,
        r,
        r_csv,
        r_method,
        k,
        c,
        p,
        solum,
        t,
        t_field,
        soil_depth,
        soil_depth_field,
        k_field,
        ls_field,
        c_field,
        p_field,
        solum_field,
        subbasin_field,
        subbasins,
        aoi,
        raster_out,
        id_field,
        sdr,
        bulk_density,
        area_field,
        out,
        json,
    } = args;
    let overwrite = crate::engine::overwrite_enabled();
    let Some(input) = input else {
        if id_field.is_some() {
            bail!("--id-field is for land units; the raster mode reports per cell.");
        }
        let resolved =
            resolve_backend(backend, override_propy, cfg.arcgis.arcmap_python.as_deref());
        if resolved != ResolvedBackend::Arcgis {
            bail!("The raster mode of `hydro usle` runs on ArcGIS Pro (Spatial Analyst); ArcMap 10.x and GDAL are not supported. Give land-unit polygons or a table for the native mode.");
        }
        let run = usle_raster::from_args(RasterArgs {
            dem,
            ls,
            slope_length,
            slope_length_field,
            ls_method,
            flow: super::usle_ls_dem::FlowArgs {
                ls_m,
                ls_n,
                rill: rill_ratio,
                max_length: max_slope_length,
                no_fill,
            },
            r,
            r_field,
            r_csv: r_csv.zip(r_method),
            k: (k, k_field),
            c: (c, c_field),
            p: (p, p_field),
            solum: (solum, solum_field),
            t: (t, t_field),
            soil_depth: (soil_depth, soil_depth_field),
            ls_field,
            subbasins: subbasins.zip(subbasin_field),
            aoi,
            sdr,
            bulk_density,
            raster_out,
            out,
            json,
            overwrite,
            override_propy: override_propy.map(Path::to_path_buf),
        })?;
        return usle_raster::run(&run);
    };
    if [&k, &c, &p, &solum, &t, &soil_depth]
        .iter()
        .any(|v| v.is_some())
        || subbasins.is_some()
        || aoi.is_some()
        || raster_out.is_some()
    {
        bail!("--k, --c, --p, --solum, --t, --soil-depth, --subbasins, --aoi and --raster-out are for the raster mode (--dem or --ls); for land units give the *-field attributes.");
    }
    let need = |v: Option<String>, flag: &str| {
        v.with_context(|| format!("Land units need --{flag} (the attribute name)."))
    };
    let r = match (r_field, r, r_csv, r_method) {
        (Some(f), None, None, _) => RSource::Field(f),
        (None, Some(v), None, _) => RSource::Value(
            v.trim()
                .parse()
                .with_context(|| format!("--r '{v}' must be a number for land units; use --r-field for an attribute."))?,
        ),
        (None, None, Some(path), Some(method)) => RSource::Csv { path, method },
        _ => bail!("Give R as one of --r-field <attr>, --r <value>, or --r-csv <csv> --r-method bols|lenvain."),
    };
    usle_report::run(&UsleRun {
        input,
        r,
        k_field: need(k_field, "k-field")?,
        ls_field: need(ls_field, "ls-field")?,
        c_field: need(c_field, "c-field")?,
        p_field: need(p_field, "p-field")?,
        solum_field,
        subbasin_field,
        id_field,
        sdr,
        bulk_density,
        area_field,
        out,
        json,
        overwrite,
    })
}

/// Class-based CN settings: preset and/or lookup, dual soil groups.
fn cn_classes(
    lulc_field: &str,
    hsg_field: &str,
    preset: &Option<String>,
    lookup: &Option<PathBuf>,
    dual_hsg: Option<CnDualHsg>,
) -> Result<super::curve_number_report::CnSource> {
    use super::curve_number::DualHsg;
    use super::curve_number_report as cn_report;
    if let Some(p) = preset {
        cn_report::check_preset(p)?;
    }
    if preset.is_none() && lookup.is_none() {
        bail!("Land-cover classes need --preset klhk-tr55 and/or --lookup <csv>.");
    }
    Ok(cn_report::CnSource::Classes {
        lulc_field: lulc_field.into(),
        hsg_field: hsg_field.into(),
        preset: preset.is_some(),
        lookup: match lookup {
            Some(p) => cn_report::load_lookup(p)?,
            None => Vec::new(),
        },
        dual: dual_hsg.map(|d| match d {
            CnDualHsg::Drained => DualHsg::Drained,
            CnDualHsg::Undrained => DualHsg::Undrained,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_flood_levels_validation() {
        assert_eq!(
            parse_flood_levels("0.5, 1.0, 1.5").unwrap(),
            vec![0.5, 1.0, 1.5]
        );
        assert!(parse_flood_levels("").is_err());
        assert!(parse_flood_levels("0.5,abc").is_err());
    }
}
