//! Transect geometry for `geokit coastal shoreline`: transects cast perpendicular to a baseline
//! and their analytic 2D intersections with shorelines (projected coordinates, metres).

pub type Pt = [f64; 2];

/// Which side of the baseline (relative to its vertex order) transects are cast to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastSide {
    Right,
    Left,
    Both,
}

/// Which crossing to keep when a shoreline crosses a transect more than once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntersectRule {
    Closest,
    Farthest,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transect {
    /// 1-based transect id.
    pub id: usize,
    /// 0-based index of the baseline part the transect starts on.
    pub part: usize,
    /// Distance along that baseline part (m).
    pub chainage_m: f64,
    pub origin: Pt,
    /// Unit vector of positive distance: the cast side (right side for `Both`).
    pub dir: Pt,
    pub length_m: f64,
    pub side: CastSide,
}

impl Transect {
    /// Start and end of the transect line.
    pub fn endpoints(&self) -> (Pt, Pt) {
        let far = add(self.origin, scale(self.dir, self.length_m));
        match self.side {
            CastSide::Both => (add(self.origin, scale(self.dir, -self.length_m)), far),
            _ => (self.origin, far),
        }
    }

    /// Signed distance from the baseline at parameter `t` (0..1) along `endpoints()`.
    fn distance_at(&self, t: f64) -> f64 {
        match self.side {
            CastSide::Both => -self.length_m + t * 2.0 * self.length_m,
            _ => t * self.length_m,
        }
    }
}

fn add(a: Pt, b: Pt) -> Pt {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: Pt, b: Pt) -> Pt {
    [a[0] - b[0], a[1] - b[1]]
}

fn scale(a: Pt, k: f64) -> Pt {
    [a[0] * k, a[1] * k]
}

fn cross(a: Pt, b: Pt) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Casts transects every `spacing_m` along each baseline part, starting at its first vertex.
/// The direction follows the baseline segment under the transect; at a vertex the next
/// segment is used. Right normal = (dy, -dx) / L, left normal = (-dy, dx) / L.
pub fn generate_transects(
    baseline: &[Vec<Pt>],
    spacing_m: f64,
    length_m: f64,
    side: CastSide,
) -> Vec<Transect> {
    let mut out = Vec::new();
    for (part_idx, part) in baseline.iter().enumerate() {
        let segs: Vec<(Pt, Pt, f64)> = part
            .windows(2)
            .map(|w| (w[0], w[1], (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])))
            .filter(|s| s.2 > 0.0)
            .collect();
        let total: f64 = segs.iter().map(|s| s.2).sum();
        if segs.is_empty() {
            continue;
        }
        let mut s = 0.0;
        while s <= total + 1e-9 {
            let (origin, d) = point_and_direction(&segs, s.min(total));
            let normal = match side {
                CastSide::Left => [-d[1], d[0]],
                CastSide::Right | CastSide::Both => [d[1], -d[0]],
            };
            out.push(Transect {
                id: out.len() + 1,
                part: part_idx,
                chainage_m: s.min(total),
                origin,
                dir: normal,
                length_m,
                side,
            });
            s += spacing_m;
        }
    }
    out
}

/// Point at distance `s` along the segments, and the unit direction of the segment there.
fn point_and_direction(segs: &[(Pt, Pt, f64)], s: f64) -> (Pt, Pt) {
    let mut start = 0.0;
    for (i, &(a, b, len)) in segs.iter().enumerate() {
        let is_last = i + 1 == segs.len();
        if s < start + len || is_last {
            let k = ((s - start) / len).clamp(0.0, 1.0);
            let dir = scale(sub(b, a), 1.0 / len);
            return (add(a, scale(sub(b, a), k)), dir);
        }
        start += len;
    }
    unreachable!("segs is not empty")
}

/// Every crossing of a transect with the shoreline parts: (signed distance, point).
pub fn crossings(t: &Transect, shoreline: &[Vec<Pt>]) -> Vec<(f64, Pt)> {
    let (p, end) = t.endpoints();
    let r = sub(end, p);
    let mut out = Vec::new();
    for part in shoreline {
        for w in part.windows(2) {
            let q = w[0];
            let s = sub(w[1], q);
            let denom = cross(r, s);
            if denom.abs() < 1e-12 {
                continue; // parallel or collinear: no single crossing
            }
            let qp = sub(q, p);
            let tt = cross(qp, s) / denom;
            let uu = cross(qp, r) / denom;
            let tol = 1e-12;
            if (-tol..=1.0 + tol).contains(&tt) && (-tol..=1.0 + tol).contains(&uu) {
                let tt = tt.clamp(0.0, 1.0);
                out.push((t.distance_at(tt), add(p, scale(r, tt))));
            }
        }
    }
    out
}

/// The crossing kept by `rule`: nearest to or farthest from the baseline.
pub fn pick(crossings: &[(f64, Pt)], rule: IntersectRule) -> Option<(f64, Pt)> {
    let key = |c: &&(f64, Pt)| c.0.abs();
    let cmp = |a: &&(f64, Pt), b: &&(f64, Pt)| {
        key(a)
            .partial_cmp(&key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    };
    match rule {
        IntersectRule::Closest => crossings.iter().min_by(cmp).copied(),
        IntersectRule::Farthest => crossings.iter().max_by(cmp).copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, what: &str) {
        assert!((a - b).abs() < 1e-9, "{what}: got {a}, want {b}");
    }

    fn straight() -> Vec<Vec<Pt>> {
        vec![vec![[0.0, 0.0], [1000.0, 0.0]]]
    }

    #[test]
    fn straight_baseline_spacing_and_right_normal() {
        let t = generate_transects(&straight(), 250.0, 500.0, CastSide::Right);
        assert_eq!(t.len(), 5, "0, 250, 500, 750, 1000");
        for (i, tr) in t.iter().enumerate() {
            assert_eq!(tr.id, i + 1);
            close(tr.origin[0], 250.0 * i as f64, "origin x");
            close(tr.origin[1], 0.0, "origin y");
            assert_eq!(
                tr.dir,
                [0.0, -1.0],
                "right of an eastward baseline is south"
            );
        }
        let left = generate_transects(&straight(), 250.0, 500.0, CastSide::Left);
        assert_eq!(left[0].dir, [-0.0, 1.0]);
    }

    #[test]
    fn crossing_distances_by_side() {
        let shore = vec![vec![[-10.0, -120.0], [1010.0, -120.0]]];
        let right = generate_transects(&straight(), 500.0, 500.0, CastSide::Right);
        for tr in &right {
            let c = crossings(tr, &shore);
            assert_eq!(c.len(), 1);
            close(c[0].0, 120.0, "distance");
            close(c[0].1[1], -120.0, "point y");
        }
        // Cast to the other side: the shoreline is not reached.
        let left = generate_transects(&straight(), 500.0, 500.0, CastSide::Left);
        assert!(crossings(&left[0], &shore).is_empty());
        // Both sides: positive toward the right side, negative toward the left.
        let both = generate_transects(&straight(), 500.0, 500.0, CastSide::Both);
        close(crossings(&both[0], &shore)[0].0, 120.0, "both, right side");
        let north = vec![vec![[-10.0, 80.0], [1010.0, 80.0]]];
        close(crossings(&both[0], &north)[0].0, -80.0, "both, left side");
        // Beyond the transect length: no crossing.
        let far = vec![vec![[-10.0, -600.0], [1010.0, -600.0]]];
        assert!(crossings(&right[0], &far).is_empty());
    }

    #[test]
    fn closest_and_farthest_rule() {
        // A shoreline folding back across the transect at x = 500: crossings at 100 and 300 m.
        let shore = vec![vec![
            [400.0, -100.0],
            [600.0, -100.0],
            [600.0, -300.0],
            [400.0, -300.0],
        ]];
        let t = &generate_transects(&straight(), 500.0, 500.0, CastSide::Right)[1];
        assert_eq!(t.origin, [500.0, 0.0]);
        let c = crossings(t, &shore);
        assert_eq!(c.len(), 2);
        close(
            pick(&c, IntersectRule::Closest).unwrap().0,
            100.0,
            "closest",
        );
        close(
            pick(&c, IntersectRule::Farthest).unwrap().0,
            300.0,
            "farthest",
        );
        assert!(pick(&[], IntersectRule::Closest).is_none());
    }

    #[test]
    fn bent_baseline_follows_each_segment() {
        let base = vec![vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0]]];
        let t = generate_transects(&base, 50.0, 10.0, CastSide::Right);
        assert_eq!(t.len(), 5, "chainage 0, 50, 100, 150, 200");
        assert_eq!(t[1].dir, [0.0, -1.0]);
        // At the corner (chainage 100) the next segment (northward) is used: right is east.
        assert_eq!(t[2].origin, [100.0, 0.0]);
        assert_eq!(t[2].dir, [1.0, -0.0]);
        assert_eq!(t[4].origin, [100.0, 100.0]);
        assert_eq!(t[4].chainage_m, 200.0);
        // Duplicate and zero-length vertices are ignored; a one-point part gives nothing.
        let dup = vec![vec![[0.0, 0.0], [0.0, 0.0], [10.0, 0.0]], vec![[5.0, 5.0]]];
        assert_eq!(generate_transects(&dup, 5.0, 1.0, CastSide::Right).len(), 3);
    }
}
