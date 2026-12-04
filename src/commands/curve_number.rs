//! SCS/NRCS Curve Number runoff for `geokit hydro cn` (NEH-630 Ch.10, TR-55), the `klhk-tr55`
//! preset with the owner's wetland decisions (2026-12-04), and the user lookup table.

use anyhow::{bail, Result};

/// Initial abstraction ratio the TR-55 CN tables were developed with (NEH-630 Ch.10 eq. 10-10).
pub const IA_RATIO_TABLES: f64 = 0.2;

/// S (mm) from CN: S = 25400/CN - 254 (algebra of NEH-630 Ch.10 eq. 10-13).
pub fn retention_mm(cn: f64) -> f64 {
    25400.0 / cn - 254.0
}

/// Direct runoff Q (mm) for rainfall P (mm): Q = (P - Ia)^2 / (P - Ia + S) for P > Ia, else 0
/// (NEH-630 Ch.10 eq. 10-1), with Ia = ratio * S.
pub fn runoff_mm(p_mm: f64, cn: f64, ia_ratio: f64) -> f64 {
    let s = retention_mm(cn);
    let ia = ia_ratio * s;
    if p_mm <= ia {
        return 0.0;
    }
    (p_mm - ia).powi(2) / (p_mm - ia + s)
}

/// Antecedent runoff condition (NEH-630 Ch.10 Table 10-1): I dry, II average, III wet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::upper_case_acronyms)] // ARC I / II / III as named in NEH-630
pub enum Arc {
    I,
    II,
    III,
}

/// NEH-630 Ch.10 Table 10-1 (p. 10-6), rows [CN ARC II, ARC I, ARC III] as in the GeoKit catalog
/// `scs_cn_nrcs.toml [arc]`.
const ARC_TABLE: [[f64; 3]; 77] = [
    [100., 100., 100.],
    [99., 97., 100.],
    [98., 94., 99.],
    [97., 91., 99.],
    [96., 89., 99.],
    [95., 87., 98.],
    [94., 85., 98.],
    [93., 83., 98.],
    [92., 81., 97.],
    [91., 80., 97.],
    [90., 78., 96.],
    [89., 76., 96.],
    [88., 75., 95.],
    [87., 73., 95.],
    [86., 72., 94.],
    [85., 70., 94.],
    [84., 68., 93.],
    [83., 67., 93.],
    [82., 66., 92.],
    [81., 64., 92.],
    [80., 63., 91.],
    [79., 62., 91.],
    [78., 60., 90.],
    [77., 59., 89.],
    [76., 58., 89.],
    [75., 57., 88.],
    [74., 55., 88.],
    [73., 54., 87.],
    [72., 53., 86.],
    [71., 52., 86.],
    [70., 51., 85.],
    [69., 50., 84.],
    [68., 48., 84.],
    [67., 47., 83.],
    [66., 46., 82.],
    [65., 45., 82.],
    [64., 44., 81.],
    [63., 43., 80.],
    [62., 42., 79.],
    [61., 41., 78.],
    [60., 40., 78.],
    [59., 39., 77.],
    [58., 38., 76.],
    [57., 37., 75.],
    [56., 36., 75.],
    [55., 35., 74.],
    [54., 34., 73.],
    [53., 33., 72.],
    [52., 32., 71.],
    [51., 31., 70.],
    [50., 31., 70.],
    [49., 30., 69.],
    [48., 29., 68.],
    [47., 28., 67.],
    [46., 27., 66.],
    [45., 26., 65.],
    [44., 25., 64.],
    [43., 25., 63.],
    [42., 24., 62.],
    [41., 23., 61.],
    [40., 22., 60.],
    [39., 21., 59.],
    [38., 21., 58.],
    [37., 20., 57.],
    [36., 19., 56.],
    [35., 18., 55.],
    [34., 18., 54.],
    [33., 17., 53.],
    [32., 16., 52.],
    [31., 16., 51.],
    [30., 15., 50.],
    [25., 12., 43.],
    [20., 9., 37.],
    [15., 6., 30.],
    [10., 4., 22.],
    [5., 2., 13.],
    [0., 0., 0.],
];

/// CN (ARC II) converted to `arc`, interpolating linearly between the rows of Table 10-1.
pub fn convert_arc(cn_ii: f64, arc: Arc) -> f64 {
    let col = match arc {
        Arc::II => return cn_ii,
        Arc::I => 1,
        Arc::III => 2,
    };
    for w in ARC_TABLE.windows(2) {
        let (hi, lo) = (w[0], w[1]);
        if cn_ii <= hi[0] && cn_ii >= lo[0] {
            let t = (cn_ii - lo[0]) / (hi[0] - lo[0]);
            return lo[col] + t * (hi[col] - lo[col]);
        }
    }
    cn_ii
}

/// How to read dual hydrologic soil groups A/D, B/D, C/D (NEH-630 Ch.7: the first letter applies
/// when the soil is adequately drained, D when it is not).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualHsg {
    Drained,
    Undrained,
}

/// Column index 0..=3 of HSG A..D.
pub fn parse_hsg(raw: &str, dual: Option<DualHsg>) -> Result<usize> {
    let v = raw.trim().to_ascii_uppercase();
    let idx = |c: &str| match c {
        "A" => Some(0),
        "B" => Some(1),
        "C" => Some(2),
        "D" => Some(3),
        _ => None,
    };
    if let Some(i) = idx(&v) {
        return Ok(i);
    }
    if let Some((first, "D")) = v.split_once('/') {
        if let Some(i) = idx(first) {
            return match dual {
                Some(DualHsg::Drained) => Ok(i),
                Some(DualHsg::Undrained) => Ok(3),
                None => bail!(
                    "Dual hydrologic soil group '{raw}' found: pass --dual-hsg drained (use {first}) or undrained (use D) (NEH-630 Ch.7)."
                ),
            };
        }
    }
    bail!("Unknown hydrologic soil group '{raw}' (expected A, B, C, D, A/D, B/D or C/D).")
}

/// Class name key: lowercase letters and digits only, so "Tubuh Air" == "TUBUH_AIR".
pub fn class_key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// One class of the `klhk-tr55` preset.
#[derive(Debug, Clone, Copy)]
pub struct PresetClass {
    pub name: &'static str,
    /// CN (ARC II) for HSG A..D; None = no default (wetland classes the user must supply).
    pub cn: Option<[f64; 4]>,
    pub source: &'static str,
    /// Cloud: excluded from the composite (NoData).
    pub excluded: bool,
    /// Alternatives for the wetland sensitivity report: (draft TR-55 analogue, Krisnayanti et al. 2021).
    pub alternatives: Option<([f64; 4], [f64; 4])>,
}

pub const PRESET_KLHK_TR55: &str = "klhk-tr55";
pub const PRESET_NOTE: &str = "Preset klhk-tr55 is a GeoKit DRAFT ASSUMPTION, not an official KLHK/BSN standard: no Indonesian regulation maps the 23 KLHK land-cover classes to CN (GeoKit source research 2026-12-04; SNI 2415:2016 has no CN table). Values borrow TR-55 (1986) Table 2-2 rows; override any class with --lookup.";
pub const WETLAND_NOTE: &str = "Wetland classes (owner decision 2026-12-04): mangrove, swamp forest and swamp shrub have no default CN (sources disagree: TR-55 analogue 77-79 vs 100 on HSG D) and must be given with --lookup; sawah uses CN 85 (SNI 2415:2016 Table 8 p. 23, 'Pedesaan - daerah irigasi', one value for all HSG); tambak and rawa use 98 like water bodies.";

const TR55_WOODS_GOOD: &str = "TR-55 (1986) Table 2-2c Woods, Good (draft mapping)";
const TR55_WOODS_FAIR: &str = "TR-55 (1986) Table 2-2c Woods, Fair (draft mapping)";
const NO_DEFAULT: &str = "no default (owner decision 2026-12-04): give it with --lookup";
const DRAFT_WOODS_GOOD: [f64; 4] = [30., 55., 70., 77.];
const DRAFT_WOODS_FAIR: [f64; 4] = [36., 60., 73., 79.];
const DRAFT_BRUSH_FAIR: [f64; 4] = [35., 56., 70., 77.];
const KRIS_SATURATED: [f64; 4] = [100., 100., 100., 100.];
const KRIS_SAWAH: [f64; 4] = [59., 70., 78., 81.];
const WATER_98: [f64; 4] = [98., 98., 98., 98.];

const fn cls(name: &'static str, cn: [f64; 4], source: &'static str) -> PresetClass {
    PresetClass {
        name,
        cn: Some(cn),
        source,
        excluded: false,
        alternatives: None,
    }
}

const fn wet(name: &'static str, draft: [f64; 4], kris: [f64; 4]) -> PresetClass {
    PresetClass {
        name,
        cn: None,
        source: NO_DEFAULT,
        excluded: false,
        alternatives: Some((draft, kris)),
    }
}

/// The 23 KLHK land-cover classes (catalog `klhk_cn_mapping_dan_regulasi.toml [pemetaan_klhk_cn]`
/// plus `[keputusan_pemilik_lahan_basah]`). Alternatives come from the source research matrix.
pub const KLHK_TR55: [PresetClass; 23] = [
    cls("Hutan Lahan Kering Primer", DRAFT_WOODS_GOOD, TR55_WOODS_GOOD),
    cls("Hutan Lahan Kering Sekunder", DRAFT_WOODS_FAIR, TR55_WOODS_FAIR),
    wet("Hutan Mangrove Primer", DRAFT_WOODS_GOOD, KRIS_SATURATED),
    wet("Hutan Mangrove Sekunder", DRAFT_WOODS_FAIR, KRIS_SATURATED),
    wet("Hutan Rawa Primer", DRAFT_WOODS_GOOD, KRIS_SATURATED),
    wet("Hutan Rawa Sekunder", DRAFT_WOODS_FAIR, KRIS_SATURATED),
    cls("Hutan Tanaman", DRAFT_WOODS_FAIR, TR55_WOODS_FAIR),
    cls("Semak Belukar", DRAFT_BRUSH_FAIR, "TR-55 (1986) Table 2-2c Brush, Fair (draft mapping)"),
    wet("Belukar Rawa", DRAFT_BRUSH_FAIR, KRIS_SATURATED),
    cls("Savana / Padang Rumput", [49., 69., 79., 84.], "TR-55 (1986) Table 2-2c Pasture, Fair (draft mapping)"),
    cls("Perkebunan", [43., 65., 76., 82.], "TR-55 (1986) Table 2-2c Woods-grass, Fair (draft mapping)"),
    cls("Pertanian Lahan Kering", [67., 78., 85., 89.], "TR-55 (1986) Table 2-2b Row crops SR, Good (draft mapping)"),
    cls("Pertanian Lahan Kering Campur", [57., 73., 82., 86.], "TR-55 (1986) Table 2-2c Woods-grass, Poor (draft mapping)"),
    PresetClass {
        name: "Sawah",
        cn: Some([85., 85., 85., 85.]),
        source: "SNI 2415:2016 Table 8 p. 23 (Pedesaan - daerah irigasi, CN 85; owner decision 2026-12-04)",
        excluded: false,
        alternatives: Some(([63., 75., 83., 87.], KRIS_SAWAH)),
    },
    PresetClass {
        name: "Tambak",
        cn: Some(WATER_98),
        source: "Water surface convention, TR-55 (1986) Table 2-2a = 98 (owner decision 2026-12-04)",
        excluded: false,
        alternatives: Some((WATER_98, KRIS_SAWAH)),
    },
    cls("Permukiman", [77., 85., 90., 92.], "TR-55 (1986) Table 2-2a Residential 1/8 acre (draft mapping)"),
    cls("Tanah Terbuka", [77., 86., 91., 94.], "TR-55 (1986) Table 2-2a/b Newly graded / Fallow bare soil (draft mapping)"),
    cls("Pertambangan", [77., 86., 91., 94.], "TR-55 (1986) Table 2-2a Newly graded area (draft mapping)"),
    cls("Bandara / Pelabuhan", [89., 92., 94., 95.], "TR-55 (1986) Table 2-2a Commercial 85% impervious (draft mapping)"),
    cls("Transmigrasi", [61., 75., 83., 87.], "TR-55 (1986) Table 2-2a Residential 1/4 acre (draft mapping)"),
    PresetClass {
        name: "Rawa",
        cn: Some(WATER_98),
        source: "Flooded wetland convention CN 98, as water bodies (owner decision 2026-12-04)",
        excluded: false,
        alternatives: Some((WATER_98, KRIS_SATURATED)),
    },
    cls("Tubuh Air / Badan Air", WATER_98, "Water body convention, TR-55 (1986) Table 2-2a = 98"),
    PresetClass {
        name: "Awan",
        cn: None,
        source: "Cloud: not a land cover, excluded from the composite",
        excluded: true,
        alternatives: None,
    },
];

/// Preset class for a data value: the full name or one of its "/"-separated parts.
pub fn preset_class(value: &str) -> Option<&'static PresetClass> {
    let key = class_key(value);
    if key.is_empty() {
        return None;
    }
    KLHK_TR55
        .iter()
        .find(|c| class_key(c.name) == key || c.name.split('/').any(|part| class_key(part) == key))
}

/// One row of a user lookup table: CN (ARC II) for HSG A..D.
#[derive(Debug, Clone)]
pub struct LookupRow {
    pub class: String,
    pub cn: [f64; 4],
    pub source: String,
}

/// Parses a lookup CSV with header `class,a,b,c,d[,source]` (',' or ';', decimal comma with ';').
pub fn parse_lookup_csv(text: &str, default_source: &str) -> Result<Vec<LookupRow>> {
    use super::water_balance_csv::{parse_num, split_row};
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The lookup CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let header = split_row(header_line, delim);
    let find = |name: &str| header.iter().position(|h| h.eq_ignore_ascii_case(name));
    let mut idx = [0usize; 5];
    for (i, name) in ["class", "a", "b", "c", "d"].iter().enumerate() {
        idx[i] = find(name).ok_or_else(|| {
            anyhow::anyhow!(
                "Lookup CSV needs the columns class,a,b,c,d (optional source); found: {}.",
                header.join(", ")
            )
        })?;
    }
    let src_idx = find("source");
    let mut rows = Vec::new();
    for (n, line) in lines {
        let cells = split_row(line, delim);
        let cell = |i: usize| cells.get(i).map(String::as_str).unwrap_or("");
        let mut cn = [0.0; 4];
        for (k, col) in ["a", "b", "c", "d"].iter().enumerate() {
            let v = parse_num(cell(idx[k + 1]), delim == ';', n + 1, col)?;
            if !(v > 0.0 && v <= 100.0) {
                bail!(
                    "Lookup CSV line {}: CN {col} = {v} must be in (0, 100].",
                    n + 1
                );
            }
            cn[k] = v;
        }
        let class = cell(idx[0]).to_string();
        if class_key(&class).is_empty() {
            bail!("Lookup CSV line {}: empty class.", n + 1);
        }
        let source = src_idx
            .map(|i| cell(i).to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_source.to_string());
        rows.push(LookupRow { class, cn, source });
    }
    if rows.is_empty() {
        bail!("The lookup CSV has no rows.");
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn retention_and_runoff_follow_neh630_eq_10_1() {
        // S = 25400/CN - 254; Q = (P - 0.2S)^2 / (P + 0.8S).
        assert!(close(retention_mm(77.0), 75.8701, 1e-4));
        assert!(close(runoff_mm(100.0, 77.0, 0.2), 44.7767, 1e-3));
        assert!(close(runoff_mm(100.0, 85.0, 0.2), 61.0003, 1e-3));
        assert!(close(runoff_mm(100.0, 98.0, 0.2), 94.0376, 1e-3));
        // CN 100: S = 0, all rainfall runs off.
        assert!(close(runoff_mm(100.0, 100.0, 0.2), 100.0, 1e-9));
        // P <= Ia: no runoff.
        assert_eq!(runoff_mm(10.0, 60.0, 0.2), 0.0);
    }

    #[test]
    fn arc_conversion_reads_table_10_1_and_interpolates() {
        assert_eq!(convert_arc(85.0, Arc::II), 85.0);
        assert_eq!(convert_arc(85.0, Arc::I), 70.0);
        assert_eq!(convert_arc(85.0, Arc::III), 94.0);
        assert_eq!(convert_arc(30.0, Arc::I), 15.0);
        // 84.5 lies halfway between rows 84 (68/93) and 85 (70/94).
        assert!(close(convert_arc(84.5, Arc::I), 69.0, 1e-9));
        assert!(close(convert_arc(84.5, Arc::III), 93.5, 1e-9));
        // Between 30 and 25 (rows 15/50 and 12/43).
        assert!(close(convert_arc(27.5, Arc::III), 46.5, 1e-9));
    }

    #[test]
    fn hsg_parsing_and_dual_groups() {
        assert_eq!(parse_hsg(" c ", None).unwrap(), 2);
        assert!(parse_hsg("B/D", None).is_err());
        assert_eq!(parse_hsg("B/D", Some(DualHsg::Drained)).unwrap(), 1);
        assert_eq!(parse_hsg("b/d", Some(DualHsg::Undrained)).unwrap(), 3);
        assert!(parse_hsg("E", None).is_err());
    }

    #[test]
    fn preset_matches_names_and_parts_and_holds_the_wetland_decisions() {
        assert_eq!(
            preset_class("TUBUH_AIR").unwrap().name,
            "Tubuh Air / Badan Air"
        );
        assert_eq!(
            preset_class("badan air").unwrap().name,
            "Tubuh Air / Badan Air"
        );
        assert_eq!(
            preset_class("Savana").unwrap().name,
            "Savana / Padang Rumput"
        );
        assert!(preset_class("Hutan Kota").is_none());
        for name in [
            "Hutan Mangrove Primer",
            "Hutan Rawa Sekunder",
            "Belukar Rawa",
        ] {
            let c = preset_class(name).unwrap();
            assert!(c.cn.is_none(), "{name} must have no default");
            assert!(c.alternatives.is_some());
        }
        assert_eq!(preset_class("Sawah").unwrap().cn, Some([85.0; 4]));
        assert_eq!(preset_class("Tambak").unwrap().cn, Some([98.0; 4]));
        assert_eq!(preset_class("Rawa").unwrap().cn, Some([98.0; 4]));
        assert!(preset_class("Awan").unwrap().excluded);
    }

    #[test]
    fn lookup_csv_parses_both_separators_and_rejects_bad_rows() {
        let rows = parse_lookup_csv(
            "class,a,b,c,d,source\nHutan Mangrove Primer,100,100,100,100,Krisnayanti 2021\n",
            "user",
        )
        .unwrap();
        assert_eq!(rows[0].cn, [100.0; 4]);
        assert_eq!(rows[0].source, "Krisnayanti 2021");
        let rows = parse_lookup_csv("CLASS;A;B;C;D\nX;30,5;55;70;77\n", "user").unwrap();
        assert_eq!(rows[0].cn[0], 30.5);
        assert_eq!(rows[0].source, "user");
        assert!(parse_lookup_csv("class,a,b,c\nX,1,2,3\n", "u").is_err());
        assert!(parse_lookup_csv("class,a,b,c,d\nX,0,55,70,77\n", "u").is_err());
    }
}
