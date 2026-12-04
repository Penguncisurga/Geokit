//! USLE soil loss (Permenhut P.32/2009 Bab V), erosion hazard (TBE) and sediment delivery
//! (Vanoni 1975, Boyce 1975, USDA-SCS 1972): the formulas behind `geokit hydro usle`.
//! Values are the GeoKit catalog `usle_permenhut.toml` and `sdr_dan_sedimen.toml`.

use anyhow::{bail, Result};

use super::water_balance_csv::{month_from_label, parse_num, split_row};

/// A = R * K * LS * C * P, ton/ha/year (P.32/2009 p. 37).
pub fn soil_loss(r: f64, k: f64, ls: f64, c: f64, p: f64) -> f64 {
    r * k * ls * c * p
}

/// Bols: Rm = 6.119 * Rain^1.21 * Days^0.47 * MaxP^0.53 (rain and MaxP in cm; P.32/2009 p. 38).
pub fn r_bols_month(rain_cm: f64, days: f64, max_p_cm: f64) -> f64 {
    6.119 * rain_cm.powf(1.21) * days.powf(0.47) * max_p_cm.powf(0.53)
}

/// Lenvain: Rm = 2.21 * Rain^1.36 (rain in cm; P.32/2009 p. 39).
pub fn r_lenvain_month(rain_cm: f64) -> f64 {
    2.21 * rain_cm.powf(1.36)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum RMethod {
    Bols,
    Lenvain,
}

impl RMethod {
    pub fn label(self) -> &'static str {
        match self {
            RMethod::Bols => "bols",
            RMethod::Lenvain => "lenvain",
        }
    }
}

/// One month of the long-term mean rainfall table.
#[derive(Debug, Clone, PartialEq)]
pub struct RainMonth {
    pub month: usize,
    pub rain_cm: f64,
    pub days: Option<f64>,
    pub max_p_cm: Option<f64>,
}

pub const R_CSV_COLUMNS: &str = "MONTH, RAIN_CM (mean monthly rainfall, cm), RAIN_DAYS (mean rain days) and MAXP_CM (mean maximum daily rainfall of the month, cm; RAIN_DAYS and MAXP_CM for bols only)";

/// Twelve months of long-term means, one row per calendar month.
pub fn parse_rain_csv(text: &str, method: RMethod) -> Result<Vec<RainMonth>> {
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, header_line)) = lines.next() else {
        bail!("The rainfall CSV is empty.");
    };
    let delim = if header_line.contains(';') { ';' } else { ',' };
    let header = split_row(header_line, delim);
    let col = |name: &str| header.iter().position(|h| h.eq_ignore_ascii_case(name));
    let need = |name: &str| {
        col(name).ok_or_else(|| {
            anyhow::anyhow!(
                "Rainfall CSV lacks column {name}. Columns: {R_CSV_COLUMNS}. Found: {}.",
                header.join(", ")
            )
        })
    };
    let (m_idx, rain_idx) = (need("MONTH")?, need("RAIN_CM")?);
    let (days_idx, maxp_idx) = match method {
        RMethod::Bols => (Some(need("RAIN_DAYS")?), Some(need("MAXP_CM")?)),
        RMethod::Lenvain => (None, None),
    };
    let mut rows: Vec<RainMonth> = Vec::new();
    for (n, line) in lines {
        let cells = split_row(line, delim);
        let cell = |i: usize| cells.get(i).map(String::as_str).unwrap_or("");
        let label = cell(m_idx);
        let Some(month) = month_from_label(label) else {
            bail!("Rainfall CSV line {}: '{label}' is not a calendar month (use 1-12, Jan or 2020-01).", n + 1);
        };
        if rows.iter().any(|r| r.month == month) {
            bail!("Rainfall CSV line {}: month {month} appears twice; give one row of long-term means per month.", n + 1);
        }
        let num = |i: usize, name: &str| -> Result<f64> {
            let v = parse_num(cell(i), delim == ';', n + 1, name)?;
            if !(v.is_finite() && v >= 0.0) {
                bail!("Rainfall CSV line {}: {name} {v} must be >= 0.", n + 1);
            }
            Ok(v)
        };
        rows.push(RainMonth {
            month,
            rain_cm: num(rain_idx, "RAIN_CM")?,
            days: days_idx.map(|i| num(i, "RAIN_DAYS")).transpose()?,
            max_p_cm: maxp_idx.map(|i| num(i, "MAXP_CM")).transpose()?,
        });
    }
    if rows.len() != 12 {
        bail!(
            "The rainfall CSV needs 12 rows, one per calendar month (found {}).",
            rows.len()
        );
    }
    rows.sort_by_key(|r| r.month);
    Ok(rows)
}

/// Annual R = sum of the twelve monthly Rm.
pub fn annual_r(months: &[RainMonth], method: RMethod) -> f64 {
    months
        .iter()
        .map(|m| match method {
            RMethod::Bols => {
                r_bols_month(m.rain_cm, m.days.unwrap_or(0.0), m.max_p_cm.unwrap_or(0.0))
            }
            RMethod::Lenvain => r_lenvain_month(m.rain_cm),
        })
        .sum()
}

/// Erosion class I..V (1..=5) of P.32/2009 Tabel 17: <15, 15-60, 60-180, 180-480, >480 t/ha/yr.
/// Owner decision 2026-12-04: lower bounds inclusive (15 -> II, 60 -> III, 180 -> IV, 480 -> V).
pub fn erosion_class(a: f64) -> usize {
    match a {
        a if a < 15.0 => 1,
        a if a < 60.0 => 2,
        a if a < 180.0 => 3,
        a if a < 480.0 => 4,
        _ => 5,
    }
}

pub const EROSION_CLASS_NAMES: [&str; 5] = ["I", "II", "III", "IV", "V"];

/// Solum depth row of Tabel 17: 0 = Dalam >90, 1 = Sedang 60-90, 2 = Dangkal 30-60,
/// 3 = Sangat dangkal <30 cm. Owner decision 2026-12-04: lower bounds inclusive and ">90"
/// strict, so 90 and 60 -> Sedang, 30 -> Dangkal.
pub fn solum_row(cm: f64) -> usize {
    match cm {
        c if c > 90.0 => 0,
        c if c >= 60.0 => 1,
        c if c >= 30.0 => 2,
        _ => 3,
    }
}

pub const SOLUM_NAMES: [&str; 4] = [
    "Dalam >90",
    "Sedang 60-90",
    "Dangkal 30-60",
    "Sangat dangkal <30",
];

/// TBE codes, rows = solum (Dalam..Sangat dangkal), columns = erosion class I..V (Tabel 17).
const TBE_MATRIX: [[&str; 5]; 4] = [
    ["SR-0", "R-I", "S-II", "B-III", "SB-IV"],
    ["R-I", "S-II", "B-III", "SB-IV", "SB-IV"],
    ["S-II", "B-III", "SB-IV", "SB-IV", "SB-IV"],
    ["B-III", "SB-IV", "SB-IV", "SB-IV", "SB-IV"],
];

/// All TBE codes from lightest to heaviest.
pub const TBE_CODES: [&str; 5] = ["SR-0", "R-I", "S-II", "B-III", "SB-IV"];
/// TBE names, in `TBE_CODES` order (P.32/2009 p. 53, Keterangan of Tabel 17).
pub const TBE_NAMES: [&str; 5] = ["Sangat Ringan", "Ringan", "Sedang", "Berat", "Sangat Berat"];

pub fn tbe(solum_cm: f64, a: f64) -> &'static str {
    TBE_MATRIX[solum_row(solum_cm)][erosion_class(a) - 1]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SdrMethod {
    Vanoni,
    Boyce,
    Usda,
}

impl SdrMethod {
    pub fn label(self) -> &'static str {
        match self {
            SdrMethod::Vanoni => "vanoni",
            SdrMethod::Boyce => "boyce",
            SdrMethod::Usda => "usda",
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            SdrMethod::Vanoni => "Vanoni (1975) ASCE Manual No. 54: SDR = 0.4724 A^-0.125",
            SdrMethod::Boyce => "Boyce (1975) USDA-ARS-S-40: SDR = 0.375 A^-0.2382",
            SdrMethod::Usda => "USDA-SCS (1972) NEH Sec. 3 Ch. 6: SDR = 0.5656 A^-0.11",
        }
    }
}

/// Sediment delivery ratio for a catchment of `area_km2`, clamped to [0, 1].
pub fn sdr(method: SdrMethod, area_km2: f64) -> f64 {
    let v = match method {
        SdrMethod::Vanoni => 0.4724 * area_km2.powf(-0.125),
        SdrMethod::Boyce => 0.375 * area_km2.powf(-0.2382),
        SdrMethod::Usda => 0.5656 * area_km2.powf(-0.11),
    };
    v.clamp(0.0, 1.0)
}

/// Soil lost as a layer: mm/year = SY (t/ha/yr) / (10 * bulk density g/cm3).
pub fn thickness_mm(sy_t_ha: f64, bulk_density: f64) -> f64 {
    sy_t_ha / (10.0 * bulk_density)
}

/// Slope (%) up to which P.32/2009 p. 45 uses the Wischmeier & Smith form; above it, Gregory.
/// The text gives "< 22%" and "> 22%"; owner decision 2026-12-04: 22% itself -> W&S.
pub const LS_THRESHOLD_PCT: f64 = 22.0;
/// LS = sqrt(L) * (a + b s + c s^2), s in percent (P.32/2009 p. 45, read as W&S 1978: errata E1).
pub const LS_WS: [f64; 3] = [0.0138, 0.00965, 0.00138];
/// Gregory (P.32/2009 p. 45-46): LS = (L / L0)^m * C * cos(sd)^ec * (h sin(sd)^e1 + sin(sd)^e2),
/// with L0 = 22.1 m (errata E2: printed 2,21).
pub struct Gregory {
    pub l0: f64,
    pub m: f64,
    pub c: f64,
    pub ec: f64,
    pub h: f64,
    pub e1: f64,
    pub e2: f64,
}
pub const LS_GREGORY: Gregory = Gregory {
    l0: 22.1,
    m: 0.5,
    c: 34.7046,
    ec: 1.503,
    h: 0.5,
    e1: 1.249,
    e2: 2.249,
};

/// LS of P.32/2009 from slope length `l_m` (m) and slope `s_pct` (%). The ArcGIS Pro runner
/// computes LS per cell from the same constants; this is the golden reference for them.
#[cfg(test)]
pub fn ls_p32(l_m: f64, s_pct: f64) -> f64 {
    if s_pct <= LS_THRESHOLD_PCT {
        let [a, b, c] = LS_WS;
        l_m.sqrt() * (a + b * s_pct + c * s_pct * s_pct)
    } else {
        let g = &LS_GREGORY;
        let sd = (s_pct / 100.0).atan();
        (l_m / g.l0).powf(g.m)
            * g.c
            * sd.cos().powf(g.ec)
            * (g.h * sd.sin().powf(g.e1) + sd.sin().powf(g.e2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: got {a}, want {b}");
    }

    #[test]
    fn ls_p32_switches_to_gregory_above_22_pct() {
        // W&S by hand: sqrt(100) * (0.0138 + 0.0965 + 0.138) = 2.483.
        close(ls_p32(100.0, 10.0), 2.483, 1e-9, "W&S");
        // 22% itself stays W&S (owner decision): sqrt(22.1) * 0.89422.
        close(ls_p32(22.1, 22.0), 4.202845, 1e-6, "22% -> W&S");
        // Just above: Gregory at L = L0, so (L/L0)^m = 1.
        close(ls_p32(22.1, 22.0001), 3.507944, 1e-6, "Gregory");
        close(ls_p32(50.0, 40.0), 11.807761, 1e-6, "Gregory 40%");
        assert_eq!(ls_p32(0.0, 10.0), 0.0);
    }

    #[test]
    fn sdr_matches_catalog_golden_vectors() {
        // sdr_dan_sedimen.toml [golden_test]: [A_km2, vanoni, boyce, usda], tolerance 1e-4.
        let cases = [
            (1.0, 0.4724, 0.3750, 0.5656),
            (10.0, 0.3543, 0.2167, 0.4390),
            (50.0, 0.2897, 0.1477, 0.3678),
            (100.0, 0.2657, 0.1252, 0.3408),
            (500.0, 0.2172, 0.0853, 0.2855),
        ];
        for (a, v, b, u) in cases {
            close(sdr(SdrMethod::Vanoni, a), v, 1e-4, "vanoni");
            close(sdr(SdrMethod::Boyce, a), b, 1e-4, "boyce");
            close(sdr(SdrMethod::Usda, a), u, 1e-4, "usda");
        }
        // Tiny catchments would exceed 1: clamped.
        assert_eq!(sdr(SdrMethod::Usda, 1e-6), 1.0);
    }

    #[test]
    fn erosion_and_solum_classes_use_owner_boundaries() {
        for (a, class) in [
            (0.0, 1),
            (14.999, 1),
            (15.0, 2),
            (59.9, 2),
            (60.0, 3),
            (180.0, 4),
            (479.9, 4),
            (480.0, 5),
            (5000.0, 5),
        ] {
            assert_eq!(erosion_class(a), class, "A = {a}");
        }
        for (cm, row) in [
            (120.0, 0),
            (90.1, 0),
            (90.0, 1),
            (60.0, 1),
            (59.9, 2),
            (30.0, 2),
            (29.9, 3),
            (0.0, 3),
        ] {
            assert_eq!(solum_row(cm), row, "solum {cm}");
        }
    }

    #[test]
    fn tbe_matrix_follows_tabel_17() {
        assert_eq!(tbe(100.0, 10.0), "SR-0");
        assert_eq!(tbe(100.0, 500.0), "SB-IV");
        assert_eq!(tbe(75.0, 10.0), "R-I");
        assert_eq!(tbe(75.0, 100.0), "B-III");
        assert_eq!(tbe(45.0, 10.0), "S-II");
        assert_eq!(tbe(45.0, 30.0), "B-III");
        assert_eq!(tbe(20.0, 10.0), "B-III");
        assert_eq!(tbe(20.0, 20.0), "SB-IV");
        // Every row ends in SB-IV and no cell is lighter than the one to its left.
        for row in TBE_MATRIX {
            assert_eq!(row[4], "SB-IV");
            let rank = |c: &str| TBE_CODES.iter().position(|x| *x == c).unwrap();
            assert!(row.windows(2).all(|w| rank(w[0]) <= rank(w[1])));
        }
    }

    #[test]
    fn usle_r_and_thickness_formulas() {
        close(soil_loss(1500.0, 0.2, 1.4, 0.5, 0.4), 84.0, 1e-9, "A");
        // Lenvain: 2.21 * 10^1.36 (10 cm in a month)
        close(
            r_lenvain_month(10.0),
            2.21 * 10f64.powf(1.36),
            1e-9,
            "lenvain",
        );
        close(
            r_bols_month(20.0, 15.0, 5.0),
            6.119 * 20f64.powf(1.21) * 15f64.powf(0.47) * 5f64.powf(0.53),
            1e-9,
            "bols",
        );
        // 12 t/ha at BD 1.2 g/cm3 = 1 mm (sdr_dan_sedimen.toml)
        close(thickness_mm(12.0, 1.2), 1.0, 1e-12, "mm");
    }

    #[test]
    fn rain_csv_needs_twelve_months_and_bols_columns() {
        let mut lv = String::from("MONTH;RAIN_CM\n");
        for m in 1..=12 {
            lv.push_str(&format!("{m};{},5\n", 10 + m));
        }
        let rows = parse_rain_csv(&lv, RMethod::Lenvain).unwrap();
        assert_eq!(rows.len(), 12);
        close(rows[0].rain_cm, 11.5, 1e-12, "decimal comma");
        let want: f64 = (1..=12).map(|m| r_lenvain_month(10.5 + m as f64)).sum();
        close(annual_r(&rows, RMethod::Lenvain), want, 1e-9, "annual R");

        let err = parse_rain_csv(&lv, RMethod::Bols).unwrap_err().to_string();
        assert!(err.contains("RAIN_DAYS"), "{err}");
        let short = "MONTH,RAIN_CM\nJan,10\nFeb,12\n";
        let err = parse_rain_csv(short, RMethod::Lenvain)
            .unwrap_err()
            .to_string();
        assert!(err.contains("12 rows"), "{err}");
        let dup = "MONTH,RAIN_CM\nJan,10\n1,12\n";
        let err = parse_rain_csv(dup, RMethod::Lenvain)
            .unwrap_err()
            .to_string();
        assert!(err.contains("twice"), "{err}");
    }
}
