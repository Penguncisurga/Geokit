//! Areal rainfall from station records (`geokit hydro rainfall`): Thiessen weights from the
//! grid points nearest to each station, and the NWS quadrant estimate for missing values.
//! Source: NWSRFS User Manual II.6-CALB-MAP (NWS, 2005), pp. -2 to -5.

use anyhow::{bail, Result};

use crate::gis::shp_projected::Pt;

pub const METHOD_SOURCE: &str = "U.S. National Weather Service (2005). NWSRFS User Manual II.6-CALB-MAP: Calibration System Mean Areal Precipitation (MAP) Computational Procedure, pp. II.6-CALB-MAP-2 to -5 (quadrant estimate of missing data; Thiessen weights from the grid points closest to each station)";
pub const FILL_NOTE: &str = "WMO-No. 168 Vol. I (2008, upd. 2020) §9.7.2: filling missing data should be done \"with great caution and restraint\", be traceable, and \"All estimated data should be suitably flagged\". Filled values are listed one by one; the input file is not changed.";

/// Refuses grids that would take too long to walk (points inside the bounding box).
pub const MAX_GRID_POINTS: f64 = 25_000_000.0;

/// A rain gauge: ID, position (projected metres) and optional station characteristic.
#[derive(Debug, Clone)]
pub struct Station {
    pub id: String,
    pub pt: Pt,
    pub characteristic: Option<f64>,
}

/// NWS quadrants, numbered counter-clockwise from the southwest: I SW, II SE, III NE, IV NW.
/// A station on a quadrant line goes to the nearest quadrant clockwise (NWS p. -2):
/// due north to NE, due east to SE, due south to SW, due west to NW.
pub fn quadrant(dx: f64, dy: f64) -> Option<usize> {
    if dx >= 0.0 && dy > 0.0 {
        Some(3)
    } else if dx > 0.0 && dy <= 0.0 {
        Some(2)
    } else if dx <= 0.0 && dy < 0.0 {
        Some(1)
    } else if dx < 0.0 && dy >= 0.0 {
        Some(4)
    } else {
        None // same position
    }
}

/// One reference station of a quadrant estimate.
#[derive(Debug, Clone, PartialEq)]
pub struct QuadRef {
    pub id: String,
    pub quadrant: usize,
    pub distance_m: f64,
    pub value_mm: f64,
}

/// NWS quadrant estimate at `target`: the closest station with data in each quadrant, weight
/// 1/d^2, P = sum(P_i w_i) / sum(w_i). With characteristics, P_i is scaled by N_target / N_i.
/// `known` holds (station, value) pairs that have data at this time step.
/// Returns None when no quadrant has a station with data.
pub fn quadrant_estimate(
    target: &Station,
    known: &[(&Station, f64)],
    use_characteristic: bool,
) -> Result<Option<(f64, Vec<QuadRef>)>> {
    let mut best: [Option<(f64, &Station, f64)>; 4] = [None; 4];
    for (s, p) in known {
        let (dx, dy) = (s.pt[0] - target.pt[0], s.pt[1] - target.pt[1]);
        let Some(q) = quadrant(dx, dy) else {
            bail!(
                "Stations '{}' and '{}' are at the same position.",
                target.id,
                s.id
            );
        };
        let d2 = dx * dx + dy * dy;
        let slot = &mut best[q - 1];
        if slot.is_none_or(|(bd2, _, _)| d2 < bd2) {
            *slot = Some((d2, s, *p));
        }
    }
    let (mut sum_pw, mut sum_w, mut refs) = (0.0, 0.0, Vec::new());
    for (i, slot) in best.iter().enumerate() {
        let Some((d2, s, p)) = slot else { continue };
        let scale = if use_characteristic {
            match (target.characteristic, s.characteristic) {
                (Some(na), Some(ni)) if ni > 0.0 => na / ni,
                _ => bail!(
                    "Station characteristic missing or not > 0 for '{}' or '{}'.",
                    target.id,
                    s.id
                ),
            }
        } else {
            1.0
        };
        let w = 1.0 / d2;
        sum_pw += p * scale * w;
        sum_w += w;
        refs.push(QuadRef {
            id: s.id.clone(),
            quadrant: i + 1,
            distance_m: d2.sqrt(),
            value_mm: *p,
        });
    }
    if refs.is_empty() {
        return Ok(None);
    }
    Ok(Some((sum_pw / sum_w, refs)))
}

/// Even-odd test over all rings of one polygon feature (holes drop out).
pub(crate) fn inside_rings(x: f64, y: f64, rings: &[Vec<Pt>]) -> bool {
    let mut inside = false;
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        let mut j = n - 1;
        for i in 0..n {
            let (a, b) = (ring[i], ring[j]);
            if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
                inside = !inside;
            }
            j = i;
        }
    }
    inside
}

/// Grid points inside the area and how many are nearest to each station.
#[derive(Debug, Clone, PartialEq)]
pub struct GridWeights {
    pub cell_m: f64,
    pub points: usize,
    pub counts: Vec<usize>,
}

impl GridWeights {
    pub fn weights(&self) -> Vec<f64> {
        self.counts
            .iter()
            .map(|&c| c as f64 / self.points as f64)
            .collect()
    }
}

/// Thiessen weights by the NWS grid-point count: grid points at cell centres over the area's
/// bounding box; each point inside the area goes to its nearest station (the first listed on a
/// tie); weight = count / total.
pub fn thiessen_grid_weights(
    stations: &[Station],
    area: &[Vec<Vec<Pt>>],
    cell_m: f64,
) -> Result<GridWeights> {
    if !(cell_m.is_finite() && cell_m > 0.0) {
        bail!("--cell must be a grid spacing > 0 m (got {cell_m}).");
    }
    if stations.is_empty() {
        bail!("No stations to weight.");
    }
    let all = area.iter().flatten().flatten();
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in all {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    if x0 > x1 {
        bail!("The area has no polygon coordinates.");
    }
    let (nx, ny) = (((x1 - x0) / cell_m).ceil(), ((y1 - y0) / cell_m).ceil());
    if nx * ny > MAX_GRID_POINTS {
        bail!(
            "--cell {cell_m} m gives about {:.0} grid points over the area's extent (limit {MAX_GRID_POINTS:.0}). Use a larger cell.",
            nx * ny
        );
    }
    let mut counts = vec![0usize; stations.len()];
    let mut points = 0usize;
    for iy in 0..ny as usize {
        let y = y0 + (iy as f64 + 0.5) * cell_m;
        for ix in 0..nx as usize {
            let x = x0 + (ix as f64 + 0.5) * cell_m;
            if !area.iter().any(|rings| inside_rings(x, y, rings)) {
                continue;
            }
            points += 1;
            counts[nearest(stations, x, y)] += 1;
        }
    }
    if points == 0 {
        bail!("No grid point at --cell {cell_m} m falls inside the area. Use a smaller cell.");
    }
    Ok(GridWeights {
        cell_m,
        points,
        counts,
    })
}

fn nearest(stations: &[Station], x: f64, y: f64) -> usize {
    let mut best = (0usize, f64::MAX);
    for (i, s) in stations.iter().enumerate() {
        let d2 = (s.pt[0] - x).powi(2) + (s.pt[1] - y).powi(2);
        if d2 < best.1 {
            best = (i, d2);
        }
    }
    best.0
}

/// Weighted areal mean sum(w_i P_i) when every station with weight > 0 has a value.
pub fn areal_mean(weights: &[f64], values: &[Option<f64>]) -> Option<f64> {
    weights
        .iter()
        .zip(values)
        .filter(|(w, _)| **w > 0.0)
        .map(|(w, v)| v.map(|v| w * v))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(id: &str, x: f64, y: f64, n: Option<f64>) -> Station {
        Station {
            id: id.into(),
            pt: [x, y],
            characteristic: n,
        }
    }

    /// NWS Table 1 (p. -11): A at (75, 50); G, D, H, J are the closest per quadrant.
    fn nws_table_1() -> (Station, Vec<(Station, f64)>) {
        let a = st("A", 75.0, 50.0, Some(4.2));
        let known = vec![
            (st("G", 92.0, 59.0, Some(3.4)), 2.61),
            (st("D", 67.0, 62.0, Some(2.9)), 1.78),
            (st("H", 63.0, 43.0, Some(3.0)), 0.56),
            (st("J", 94.0, 33.0, Some(2.0)), 2.19),
        ];
        (a, known)
    }

    #[test]
    fn nws_quadrant_golden_table_1_and_2() {
        let (a, known) = nws_table_1();
        let refs: Vec<(&Station, f64)> = known.iter().map(|(s, p)| (s, *p)).collect();
        let (p, used) = quadrant_estimate(&a, &refs, false).unwrap().unwrap();
        assert!((p - 1.538).abs() < 1e-3, "{p}");
        assert_eq!(used.len(), 4);
        let (pc, _) = quadrant_estimate(&a, &refs, true).unwrap().unwrap();
        assert!(
            (pc - 2.27).abs() < 1e-2 && (pc - 2.265975).abs() < 1e-4,
            "{pc}"
        );
    }

    #[test]
    fn quadrant_keeps_the_closest_and_skips_empty_quadrants() {
        let a = st("A", 0.0, 0.0, None);
        let near = st("N", 1.0, 1.0, None);
        let far = st("F", 5.0, 5.0, None);
        let (p, used) = quadrant_estimate(&a, &[(&far, 9.0), (&near, 3.0)], false)
            .unwrap()
            .unwrap();
        assert_eq!(p, 3.0);
        assert_eq!(used.len(), 1);
        assert_eq!(used[0].id, "N");
        assert!(quadrant_estimate(&a, &[], false).unwrap().is_none());
        let same = st("S", 0.0, 0.0, None);
        assert!(quadrant_estimate(&a, &[(&same, 1.0)], false).is_err());
    }

    #[test]
    fn quadrant_lines_go_clockwise() {
        assert_eq!(quadrant(0.0, 1.0), Some(3)); // north -> NE
        assert_eq!(quadrant(1.0, 0.0), Some(2)); // east -> SE
        assert_eq!(quadrant(0.0, -1.0), Some(1)); // south -> SW
        assert_eq!(quadrant(-1.0, 0.0), Some(4)); // west -> NW
        assert_eq!(quadrant(-1.0, -1.0), Some(1));
        assert_eq!(quadrant(0.0, 0.0), None);
    }

    #[test]
    fn nws_thiessen_golden_table_5() {
        // Grid-point counts (Table 5, p. -13) and station amounts (p. -4): mean 3.03.
        let counts = [2usize, 0, 16, 3, 10, 9, 7, 0];
        let p = [1.0, 0.2, 4.6, 1.0, 3.2, 1.9, 2.1, 1.0];
        let gw = GridWeights {
            cell_m: 1.0,
            points: 47,
            counts: counts.to_vec(),
        };
        let vals: Vec<Option<f64>> = p.iter().map(|v| Some(*v)).collect();
        let m = areal_mean(&gw.weights(), &vals).unwrap();
        assert!((m - 3.029787).abs() < 1e-5, "{m}");
        // A station with weight 0 may be missing without affecting the mean.
        let mut gap = vals.clone();
        gap[1] = None;
        assert_eq!(areal_mean(&gw.weights(), &gap), Some(m));
        gap[2] = None;
        assert_eq!(areal_mean(&gw.weights(), &gap), None);
    }

    #[test]
    fn grid_weights_split_a_square_by_hand() {
        // 10 x 10 m square, stations left and right of x = 5: 50 points each at 1 m cells.
        let sq = vec![vec![vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [0.0, 0.0],
        ]]];
        let s = [st("W", 2.0, 5.0, None), st("E", 8.0, 5.0, None)];
        let gw = thiessen_grid_weights(&s, &sq, 1.0).unwrap();
        assert_eq!(gw.points, 100);
        assert_eq!(gw.counts, vec![50, 50]);
        // A station outside the area still gets the points nearest to it.
        let s3 = [st("W", 2.0, 5.0, None), st("Out", 12.0, 5.0, None)];
        let gw3 = thiessen_grid_weights(&s3, &sq, 1.0).unwrap();
        assert_eq!(gw3.counts, vec![70, 30]);
        // A hole removes its points.
        let mut holed = sq.clone();
        holed[0].push(vec![
            [0.0, 0.0],
            [0.0, 5.0],
            [5.0, 5.0],
            [5.0, 0.0],
            [0.0, 0.0],
        ]);
        assert_eq!(thiessen_grid_weights(&s, &holed, 1.0).unwrap().points, 75);
        assert!(thiessen_grid_weights(&s, &sq, 0.0).is_err());
        assert!(thiessen_grid_weights(&s, &sq, 1e-4).is_err());
    }
}
