//! Open-channel hydraulics for `hydro channel`: Manning/Strickler uniform flow in a
//! rectangular, trapezoidal or triangular section (KP-03 2013 §3.2.1), mixed roughness by
//! KP-03 Pers. (4-3), a compound section with flat floodplains split into sub-sections
//! (Permen PU 12/2014 hlm. 64), Froude number (KP-03 Pers. 4-2) and freeboard (KP-03 Tabel
//! 3-5 and 4-4). The command part is in `channel_cli.rs`.

/// Gravity in m/s2 (KP-03 Pers. 4-2 writes g ~ 9.8).
pub const G: f64 = 9.81;
/// KP-03 §4.3.1: stable subcritical below, standing waves between, supercritical above.
pub const FR_SUBCRITICAL: f64 = 0.55;
pub const FR_SUPERCRITICAL: f64 = 1.40;

/// KP-03 Tabel 3-5 and 4-4: (upper bound of Q in m3/s, F earth bank, F1 lining) in m.
pub const FREEBOARD: [(f64, f64, f64); 6] = [
    (0.5, 0.40, 0.20),
    (1.5, 0.50, 0.20),
    (5.0, 0.60, 0.25),
    (10.0, 0.75, 0.30),
    (15.0, 0.85, 0.40),
    (f64::INFINITY, 1.00, 0.50),
];

/// Freeboard (F bank, F1 lining) for a design discharge; a value on a class boundary takes
/// the higher class (the larger freeboard).
pub fn freeboard(q: f64) -> (f64, f64) {
    let row = FREEBOARD
        .iter()
        .find(|r| q < r.0)
        .unwrap_or(&FREEBOARD[FREEBOARD.len() - 1]);
    (row.1, row.2)
}

/// Main channel: bottom width b, side slope m (1 V : m H), bed and bank roughness.
#[derive(Debug, Clone, Copy)]
pub struct Section {
    pub b: f64,
    pub m: f64,
    pub n_bed: f64,
    pub n_bank: f64,
    pub slope: f64,
    pub floodplain: Option<Floodplain>,
}

/// Flat floodplains at bank height, total width (both sides), with vertical outer walls.
#[derive(Debug, Clone, Copy)]
pub struct Floodplain {
    pub bank_height: f64,
    pub width: f64,
    pub n: f64,
}

/// Flow at one depth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flow {
    pub h: f64,
    pub area: f64,
    pub perimeter: f64,
    pub top_width: f64,
    pub radius: f64,
    pub n: f64,
    pub v: f64,
    pub q: f64,
    pub fr: f64,
}

/// Equivalent Manning n of a perimeter made of parts (KP-03 Pers. 4-3 written for n,
/// Permen PU 12/2014 hlm. 64): n = (sum P_i n_i^1.5 / P)^(2/3).
pub fn n_mixed(parts: &[(f64, f64)]) -> f64 {
    let p: f64 = parts.iter().map(|x| x.0).sum();
    let s: f64 = parts.iter().map(|x| x.0 * x.1.powf(1.5)).sum();
    if p <= 0.0 {
        return parts.last().map_or(f64::NAN, |x| x.1);
    }
    (s / p).powf(2.0 / 3.0)
}

fn manning(n: f64, area: f64, perimeter: f64, slope: f64) -> f64 {
    if area <= 0.0 || perimeter <= 0.0 {
        return 0.0;
    }
    area / n * (area / perimeter).powf(2.0 / 3.0) * slope.sqrt()
}

/// Area, perimeter split (bed, banks), top width of the main channel to depth h.
fn trapezoid(b: f64, m: f64, h: f64) -> (f64, f64, f64, f64) {
    let bank = 2.0 * h * (1.0 + m * m).sqrt();
    ((b + m * h) * h, b, bank, b + 2.0 * m * h)
}

impl Section {
    /// Uniform flow at depth h; above bank height the floodplains are separate sub-sections
    /// split by vertical lines that are not wetted perimeter.
    pub fn flow(&self, h: f64) -> Flow {
        let hb = self.floodplain.map_or(f64::INFINITY, |f| f.bank_height);
        let hm = h.min(hb);
        let (mut area, p_bed, p_bank, mut top) = trapezoid(self.b, self.m, hm);
        let n_main = n_mixed(&[(p_bed, self.n_bed), (p_bank, self.n_bank)]);
        let mut perimeter = p_bed + p_bank;
        if h > hb {
            area += top * (h - hb);
        }
        let mut q = manning(n_main, area, perimeter, self.slope);
        let mut n_parts = vec![(perimeter, n_main)];
        if let Some(fp) = self.floodplain.filter(|_| h > hb) {
            let d = h - hb;
            let (a_fp, p_fp) = (fp.width * d, fp.width + 2.0 * d);
            q += manning(fp.n, a_fp, p_fp, self.slope);
            area += a_fp;
            perimeter += p_fp;
            top += fp.width;
            n_parts.push((p_fp, fp.n));
        }
        let v = if area > 0.0 { q / area } else { 0.0 };
        let fr = if top > 0.0 && area > 0.0 {
            v / (G * area / top).sqrt()
        } else {
            0.0
        };
        Flow {
            h,
            area,
            perimeter,
            top_width: top,
            radius: if perimeter > 0.0 {
                area / perimeter
            } else {
                0.0
            },
            n: n_mixed(&n_parts),
            v,
            q,
            fr,
        }
    }

    /// Depth that carries q (bisection; Q(h) rises with h for these sections).
    pub fn normal_depth(&self, q: f64) -> Option<f64> {
        let mut hi = 1.0;
        while self.flow(hi).q < q {
            hi *= 2.0;
            if hi > 1e4 {
                return None;
            }
        }
        let mut lo = 0.0;
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            if self.flow(mid).q < q {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(0.5 * (lo + hi))
    }
}

/// Froude class of KP-03 §4.3.1.
pub fn froude_class(fr: f64) -> &'static str {
    if fr < FR_SUBCRITICAL {
        "subcritical-stable"
    } else if fr <= FR_SUPERCRITICAL {
        "standing-waves"
    } else {
        "supercritical"
    }
}

#[cfg(test)]
#[path = "channel_tests.rs"]
mod tests;
