//! Flags of `geokit model validate`: either a class map against an event inventory
//! (`model_validate`) or, with `--benchmark`, a wet/dry map against a benchmark raster
//! (`model_validate_benchmark`, N1).

use anyhow::{Context, Result};
use clap::Args;
use std::path::{Path, PathBuf};

use super::model_validate::{Expect, InventoryMode, InventoryUse, ValidateArgs};
use super::model_validate_benchmark::{BenchmarkArgs, NodataRule};

/// Flags of `model validate`.
#[derive(Debug, Args)]
pub struct ValidateCli {
    /// Class map: polygon .shp / .geojson, or an integer class raster (ArcGIS Pro), in a projected metric CRS. With --benchmark: the predicted raster (e.g. depth_<L>m.tif)
    input: PathBuf,
    /// Attribute holding the class name (required for polygons; for a raster, a text field of its attribute table, otherwise the cell value is the class)
    #[arg(long, conflicts_with = "benchmark")]
    class_field: Option<String>,
    /// All class names, comma-separated, from lightest to heaviest (required: names differ between sources)
    #[arg(
        long,
        value_delimiter = ',',
        required_unless_present = "benchmark",
        conflicts_with = "benchmark"
    )]
    class_order: Vec<String>,
    /// Events: point or polygon .shp / .geojson in the same CRS (polygons need ArcGIS Pro)
    #[arg(
        long,
        required_unless_present = "benchmark",
        conflicts_with = "benchmark"
    )]
    inventory: Option<PathBuf>,
    /// SQL filter on the inventory, e.g. the source zone of landslide polygons (ArcGIS Pro)
    #[arg(long, conflicts_with = "benchmark")]
    inventory_where: Option<String>,
    /// Polygon inventory: count the event area in each class (default) or one event at each centroid
    #[arg(long, value_enum, conflicts_with = "benchmark")]
    inventory_mode: Option<InventoryMode>,
    /// Study area polygon: areas and events (or cells with --benchmark) are counted inside it only (ArcGIS Pro)
    #[arg(long)]
    aoi: Option<PathBuf>,
    /// Continuous score raster (e.g. susceptibility index): adds a curve ranking every cell by score (ArcGIS Pro)
    #[arg(long, conflicts_with = "benchmark")]
    score: Option<PathBuf>,
    /// Where events are expected to gather: high (heaviest classes) or low (lightest)
    #[arg(
        long,
        value_enum,
        required_unless_present = "benchmark",
        conflicts_with = "benchmark"
    )]
    expect: Option<Expect>,
    /// Were these events used to build the map? none -> prediction rate, fitted -> success rate
    #[arg(
        long,
        value_enum,
        required_unless_present = "benchmark",
        conflicts_with = "benchmark"
    )]
    inventory_use: Option<InventoryUse>,
    /// Event attribute used to name events in the report (default: feature number)
    #[arg(long, conflicts_with = "benchmark")]
    id_field: Option<String>,
    /// N1: benchmark raster (observed or modelled flood) on the same grid; switches to the wet/dry comparison (CSI, POD, FAR) on ArcGIS Pro
    #[arg(long, requires_all = ["pred_threshold", "bench_threshold", "pred_nodata", "bench_nodata"])]
    benchmark: Option<PathBuf>,
    /// --benchmark: a predicted cell is wet when its value is above this (e.g. 0 for depth in m)
    #[arg(long, requires = "benchmark", allow_negative_numbers = true)]
    pred_threshold: Option<f64>,
    /// --benchmark: a benchmark cell is wet when its value is above this
    #[arg(long, requires = "benchmark", allow_negative_numbers = true)]
    bench_threshold: Option<f64>,
    /// --benchmark: what a NoData cell of the prediction means: dry (flood-inundation writes NoData on dry land) or masked (unknown, left out)
    #[arg(long, value_enum, requires = "benchmark")]
    pred_nodata: Option<NodataRule>,
    /// --benchmark: what a NoData cell of the benchmark means: dry or masked
    #[arg(long, value_enum, requires = "benchmark")]
    bench_nodata: Option<NodataRule>,
    /// --benchmark: agreement raster (.tif): 0 TN, 1 FN, 2 FP, 3 TP, 4 masked
    #[arg(long, requires = "benchmark")]
    agreement_out: Option<PathBuf>,
    /// Report output: .csv, .md or .json file, or a folder (writes validate.csv/.md/.json)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Print the full result as JSON to stdout
    #[arg(long)]
    json: bool,
}

fn need<T>(v: Option<T>, flag: &str) -> Result<T> {
    v.with_context(|| format!("model validate needs {flag}."))
}

impl ValidateCli {
    fn into_inventory(self) -> Result<ValidateArgs> {
        Ok(ValidateArgs {
            input: self.input,
            class_field: self.class_field,
            class_order: self.class_order,
            inventory: need(self.inventory, "--inventory")?,
            inventory_where: self.inventory_where,
            inventory_mode: self.inventory_mode,
            aoi: self.aoi,
            score: self.score,
            expect: need(self.expect, "--expect")?,
            inventory_use: need(self.inventory_use, "--inventory-use")?,
            id_field: self.id_field,
            out: self.out,
            json: self.json,
        })
    }

    fn into_benchmark(self, benchmark: PathBuf) -> Result<BenchmarkArgs> {
        Ok(BenchmarkArgs {
            input: self.input,
            benchmark,
            pred_threshold: need(self.pred_threshold, "--pred-threshold")?,
            bench_threshold: need(self.bench_threshold, "--bench-threshold")?,
            pred_nodata: need(self.pred_nodata, "--pred-nodata")?,
            bench_nodata: need(self.bench_nodata, "--bench-nodata")?,
            aoi: self.aoi,
            agreement_out: self.agreement_out,
            out: self.out,
            json: self.json,
        })
    }
}

pub fn run(cli: ValidateCli, propy: Option<&Path>) -> Result<()> {
    match cli.benchmark.clone() {
        Some(b) => super::model_validate_benchmark::run(cli.into_benchmark(b)?, propy),
        None => super::model_validate::run(cli.into_inventory()?, propy),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        a: ValidateCli,
    }

    fn parse(s: &str) -> std::result::Result<ValidateCli, clap::Error> {
        Cli::try_parse_from(std::iter::once("x").chain(s.split_whitespace())).map(|c| c.a)
    }

    #[test]
    fn inventory_mode_still_needs_its_flags() {
        assert!(parse("map.shp --class-order a,b --inventory ev.shp --expect high").is_err());
        let a = parse(
            "map.shp --class-order a,b --inventory ev.shp --expect high --inventory-use none",
        )
        .unwrap();
        assert!(a.into_inventory().is_ok());
    }

    #[test]
    fn benchmark_mode_needs_thresholds_and_nodata_rules() {
        assert!(parse("d.tif --benchmark b.tif --pred-threshold 0 --bench-threshold 0").is_err());
        assert!(parse(
            "d.tif --benchmark b.tif --pred-threshold 0 --bench-threshold 0 --pred-nodata dry --bench-nodata masked --class-order a,b"
        )
        .is_err());
        let a = parse(
            "d.tif --benchmark b.tif --pred-threshold -0.5 --bench-threshold 0.5 --pred-nodata dry --bench-nodata masked",
        )
        .unwrap();
        let b = a.into_benchmark(PathBuf::from("b.tif")).unwrap();
        assert_eq!(b.pred_threshold, -0.5);
        assert_eq!(b.bench_nodata, NodataRule::Masked);
    }
}
