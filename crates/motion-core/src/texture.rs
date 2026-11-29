//! Texture fills: marks that fill a shape the way a pen would (stone
//! courses and cracks, wood grain, thatch, fur, hair, woven cloth, foliage,
//! hatching, stipple, and contour lines that follow the outline inward).
//!
//! Marks are generated in the shape's own units from a seed, so they move
//! with the shape and stay put under camera moves; the renderer inks them at
//! the pen's width. Every mark is clipped to the outline (with an inset), so
//! a texture never spills over an edge.

use crate::document::{Texture, TextureKind};
use crate::path::Poly;

type Pt = (f64, f64);

/// Strokes (polylines) and dots (centre, radius) in layer units.
#[derive(Default, Debug)]
pub struct Marks {
    pub strokes: Vec<Vec<Pt>>,
    pub dots: Vec<(Pt, f64)>,
}

struct Rng(u64);

impl Rng {
    fn new(seed: u32, salt: u64) -> Self {
        Rng((seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt.wrapping_mul(0xBF58_476D_1CE4_E5B9) ^ 0x94D0_49BB_1331_11EB)
    }
    fn next(&mut self) -> f64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
}

/// The filled region: closed outlines (non-zero winding) and their box.
/// Edges are kept in horizontal bands so a point's winding looks only at
/// the edges crossing its band (outlines here have hundreds of points and
/// a texture asks millions of times).
struct Region<'a> {
    polys: Vec<&'a [Pt]>,
    bbox: [f64; 4],
    inset: f64,
    /// `cover` < 1: (centre, unit vector toward the shadow, depth along it / 2, cover, seed, break-up cell).
    shade: Option<(Pt, Pt, f64, f64, u32, f64)>,
    /// Per band: the edges (a, b) whose y-range meets it.
    bands: Vec<Vec<(Pt, Pt)>>,
    band_h: f64,
}

impl<'a> Region<'a> {
    fn new(subpaths: &'a [Poly], inset: f64) -> Self {
        let polys: Vec<&[Pt]> = subpaths.iter().map(|(p, _)| p.as_slice()).filter(|p| p.len() >= 3).collect();
        let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let mut edges = 0;
        for p in &polys {
            edges += p.len();
            for &(x, y) in p.iter() {
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        let n = ((edges as f64).sqrt() * 2.0).clamp(1.0, 512.0) as usize;
        let band_h = ((b[3] - b[1]) / n as f64).max(1e-6);
        let mut bands = vec![Vec::new(); if b[0].is_finite() { n } else { 0 }];
        for p in &polys {
            let m = p.len();
            for i in 0..m {
                let (a, c) = (p[i], p[(i + 1) % m]);
                if a.1 == c.1 {
                    continue;
                }
                let (lo, hi) = (a.1.min(c.1), a.1.max(c.1));
                let (k0, k1) = (((lo - b[1]) / band_h).floor().max(0.0) as usize, (((hi - b[1]) / band_h).floor() as usize).min(n - 1));
                for band in bands.iter_mut().take(k1 + 1).skip(k0) {
                    band.push((a, c));
                }
            }
        }
        Region { polys, bbox: b, inset, shade: None, bands, band_h }
    }
    fn winding(&self, (x, y): Pt) -> i32 {
        if y < self.bbox[1] || y > self.bbox[3] || x > self.bbox[2] || self.bands.is_empty() {
            return 0;
        }
        let k = (((y - self.bbox[1]) / self.band_h).floor() as usize).min(self.bands.len() - 1);
        let mut w = 0;
        for &(a, b) in &self.bands[k] {
            if (a.1 <= y) != (b.1 <= y) {
                let cx = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                if cx > x {
                    w += if b.1 > a.1 { 1 } else { -1 };
                }
            }
        }
        w
    }
    /// Inside, and at least `inset` from the edge (checked at four points).
    fn holds(&self, p: Pt) -> bool {
        if let Some((c, dir, reach, cover, seed, cell)) = self.shade {
            // In shadow when a step of `cover` × the shape's depth away from
            // the light leaves the shape: a crescent hugging the far side
            // of any outline. The step wanders along the edge and breaks
            // up in scattered cells, so the edge of the shading is a hand's.
            let (rx, ry) = (p.0 - c.0, p.1 - c.1);
            let across = (rx * -dir.1 + ry * dir.0) / reach;
            let wander = 0.08 * crate::path::noise1(across * 3.0, seed, 0) + 0.04 * crate::path::noise1(across * 11.0, seed.wrapping_add(17), 0);
            let h = crate::noise::hash3((p.0 / cell).floor() as i32, (p.1 / cell).floor() as i32, 7, seed) as f64;
            let k = (cover * (1.0 + wander) + (h - 0.5) * 0.25).max(0.0) * 2.0 * reach;
            if self.winding((p.0 + dir.0 * k, p.1 + dir.1 * k)) != 0 {
                return false;
            }
        }
        let d = self.inset;
        self.winding(p) != 0 && (d <= 0.0 || [(d, 0.0), (-d, 0.0), (0.0, d), (0.0, -d)].iter().all(|o| self.winding((p.0 + o.0, p.1 + o.1)) != 0))
    }
    /// The parts of a polyline inside the region (sampled every `step`).
    fn clip(&self, line: &[Pt], step: f64, out: &mut Vec<Vec<Pt>>) {
        // A short mark inside at its ends and middle is kept whole.
        let len: f64 = line.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum();
        if len <= step * 8.0 && line.len() >= 2 && self.holds(line[0]) && self.holds(line[line.len() - 1]) && self.holds(line[line.len() / 2]) {
            out.push(line.to_vec());
            return;
        }
        let mut run: Vec<Pt> = Vec::new();
        for w in line.windows(2) {
            let l = ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt();
            let n = ((l / step).ceil() as usize).clamp(1, 512);
            for k in 0..n {
                let t = k as f64 / n as f64;
                let p = (w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t);
                if self.holds(p) {
                    run.push(p);
                } else if run.len() >= 2 {
                    out.push(std::mem::take(&mut run));
                } else {
                    run.clear();
                }
            }
        }
        if let Some(&last) = line.last() {
            if self.holds(last) {
                run.push(last);
            }
        }
        if run.len() >= 2 {
            out.push(run);
        }
    }
}

fn rot((x, y): Pt, (s, c): (f64, f64)) -> Pt {
    (x * c - y * s, x * s + y * c)
}

/// The marks of one texture over `subpaths` (closed outlines, layer units).
pub fn marks(subpaths: &[Poly], tex: &Texture) -> Marks {
    let s = tex.scale.max(1.0) / tex.density.max(0.05);
    let mut region = Region::new(subpaths, tex.inset.max(0.0));
    let mut out = Marks::default();
    if region.polys.is_empty() || !region.bbox[0].is_finite() || tex.cover <= 0.0 {
        return out;
    }
    let [x0, y0, x1, y1] = region.bbox;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let reach = ((x1 - x0).hypot(y1 - y0) / 2.0).max(1.0);
    if tex.cover < 1.0 {
        // Toward the shadow: away from where the light comes from.
        let l = tex.light.to_radians();
        let dir = (-l.sin(), l.cos());
        // Reach along that direction only (the box's half-extent on it).
        let along = ((x1 - x0) / 2.0 * dir.0.abs() + (y1 - y0) / 2.0 * dir.1.abs()).max(1.0);
        region.shade = Some(((cx, cy), dir, along, tex.cover, tex.seed, s * 0.7));
    }
    let ang = tex.angle.to_radians();
    let sc = ang.sin_cos();
    // A lattice turned by `angle` around the shape's centre, covering it.
    let lattice = |du: f64, dv: f64, f: &mut dyn FnMut(i64, i64, Pt)| {
        let (nu, nv) = ((reach / du).ceil() as i64 + 1, (reach / dv).ceil() as i64 + 1);
        for j in -nv..=nv {
            for i in -nu..=nu {
                let p = rot((i as f64 * du, j as f64 * dv), sc);
                f(i, j, (cx + p.0, cy + p.1));
            }
        }
    };
    let step = s * 0.2;
    let seed = tex.seed;
    let mut strokes: Vec<Vec<Pt>> = Vec::new();
    match tex.kind {
        TextureKind::Hatch => {
            let gap = s * 0.5;
            let n = (reach / gap).ceil() as i64;
            let mut rng = Rng::new(seed, 1);
            for j in -n..=n {
                // Broken lines: dashes of 2–5 spacings with small gaps.
                let mut u = -reach + rng.range(0.0, s);
                while u < reach {
                    let len = rng.range(2.0, 5.0) * gap;
                    let a = rot((u, j as f64 * gap), sc);
                    let b = rot((u + len, j as f64 * gap + rng.range(-0.15, 0.15) * gap), sc);
                    strokes.push(vec![(cx + a.0, cy + a.1), (cx + b.0, cy + b.1)]);
                    u += len + rng.range(0.4, 1.2) * gap;
                }
            }
        }
        TextureKind::Stipple => {
            let mut rng = Rng::new(seed, 2);
            lattice(s * 0.6, s * 0.6, &mut |_, _, p| {
                if rng.next() < 0.55 {
                    let q = (p.0 + rng.range(-0.3, 0.3) * s, p.1 + rng.range(-0.3, 0.3) * s);
                    if region.holds(q) {
                        out.dots.push((q, rng.range(0.6, 1.2)));
                    }
                }
            });
        }
        TextureKind::Stone => {
            // Courses of blocks: broken bed lines, staggered joints, cracks
            // in a few blocks, speckle.
            let course = s * 1.2;
            let mut rng = Rng::new(seed, 3);
            let n = (reach / course).ceil() as i64 + 1;
            for j in -n..=n {
                let v = j as f64 * course + rng.range(-0.08, 0.08) * course;
                let mut u = -reach - rng.range(0.0, 2.0) * s;
                while u < reach {
                    let len = rng.range(2.0, 3.6) * s;
                    // bed line under the block, in one or two pieces
                    if rng.next() > 0.12 {
                        let wob = rng.range(-0.08, 0.08) * course;
                        let a = rot((u + rng.range(0.05, 0.2) * s, v + wob), sc);
                        let b = rot((u + len - rng.range(0.05, 0.2) * s, v - wob), sc);
                        strokes.push(vec![(cx + a.0, cy + a.1), (cx + b.0, cy + b.1)]);
                    }
                    // joint at the block's end
                    if rng.next() > 0.1 {
                        let a = rot((u + len, v + 0.1 * course), sc);
                        let b = rot((u + len + rng.range(-0.1, 0.1) * s, v + 0.9 * course), sc);
                        strokes.push(vec![(cx + a.0, cy + a.1), (cx + b.0, cy + b.1)]);
                    }
                    // a crack in some blocks
                    if rng.next() < 0.18 {
                        let mut p = (u + rng.range(0.3, 0.7) * len, v + rng.range(0.2, 0.5) * course);
                        let mut crack = vec![p];
                        let mut a = rng.range(30.0, 150.0f64).to_radians();
                        for _ in 0..4 {
                            a += rng.range(-0.6, 0.6);
                            p = (p.0 + a.cos() * course * 0.25, p.1 + a.sin() * course * 0.25);
                            crack.push(p);
                        }
                        strokes.push(crack.into_iter().map(|q| { let r = rot(q, sc); (cx + r.0, cy + r.1) }).collect());
                    }
                    // speckle
                    for _ in 0..2 {
                        if rng.next() < 0.7 {
                            let q = rot((u + rng.range(0.1, 0.9) * len, v + rng.range(0.15, 0.85) * course), sc);
                            let q = (cx + q.0, cy + q.1);
                            if region.holds(q) {
                                out.dots.push((q, rng.range(0.5, 1.0)));
                            }
                        }
                    }
                    u += len;
                }
            }
        }
        TextureKind::Wood => {
            // Planks along `angle`: seams, long grain strokes, knots.
            let plank = s * 1.6;
            let mut rng = Rng::new(seed, 4);
            let n = (reach / plank).ceil() as i64 + 1;
            for j in -n..=n {
                let v0 = j as f64 * plank;
                let a = rot((-reach, v0), sc);
                let b = rot((reach, v0 + rng.range(-0.05, 0.05) * plank), sc);
                strokes.push(vec![(cx + a.0, cy + a.1), (cx + b.0, cy + b.1)]);
                for g in 0..3 {
                    let v = v0 + plank * (0.25 + 0.25 * g as f64) + rng.range(-0.06, 0.06) * plank;
                    let mut u = -reach + rng.range(0.0, 3.0) * s;
                    while u < reach {
                        let len = rng.range(1.5, 4.0) * s;
                        let pts: Vec<Pt> = (0..6)
                            .map(|k| {
                                let t = k as f64 / 5.0;
                                let p = rot((u + len * t, v + (t * 6.0 + j as f64).sin() * 0.06 * plank), sc);
                                (cx + p.0, cy + p.1)
                            })
                            .collect();
                        strokes.push(pts);
                        u += len + rng.range(0.6, 2.0) * s;
                    }
                }
                if rng.next() < 0.5 {
                    let k = rot((rng.range(-0.8, 0.8) * reach, v0 + 0.5 * plank), sc);
                    let (kx, ky, r) = (cx + k.0, cy + k.1, plank * 0.18);
                    strokes.push((0..=10).map(|i| { let a = std::f64::consts::TAU * i as f64 / 10.0; let p = rot((a.cos() * r * 1.6, a.sin() * r), sc); (kx + p.0, ky + p.1) }).collect());
                }
            }
        }
        TextureKind::Thatch | TextureKind::Fur => {
            // Rows of short slanted strokes, each row offset; fur bends.
            let row = s * 0.5;
            let mut rng = Rng::new(seed, 5);
            let fur = tex.kind == TextureKind::Fur;
            lattice(s * 0.55, row, &mut |i, j, p| {
                let a = (75.0 + if fur { rng.range(-25.0, 25.0) } else { rng.range(-8.0, 8.0) }).to_radians();
                let l = s * if fur { rng.range(0.5, 0.9) } else { rng.range(0.7, 1.0) };
                let o = if j % 2 == 0 { 0.0 } else { 0.5 * s * 0.55 };
                let base = rot((o, 0.0), sc);
                let p = (p.0 + base.0 + (i % 3) as f64 * 0.0, p.1 + base.1);
                let d = rot((a.cos() * l, -a.sin() * l), sc);
                let mid = (p.0 + d.0 * 0.5 + if fur { rng.range(-0.15, 0.15) * s } else { 0.0 }, p.1 + d.1 * 0.5);
                strokes.push(vec![p, mid, (p.0 + d.0, p.1 + d.1)]);
            });
        }
        TextureKind::Hair => {
            // Long wavy strands along `angle`.
            let mut rng = Rng::new(seed, 6);
            lattice(s * 4.0, s * 0.4, &mut |_, _, p| {
                let len = s * rng.range(3.0, 6.0);
                let ph = rng.range(0.0, std::f64::consts::TAU);
                let pts: Vec<Pt> = (0..9)
                    .map(|k| {
                        let t = k as f64 / 8.0;
                        let q = rot((len * t, (t * 5.0 + ph).sin() * s * 0.25), sc);
                        (p.0 + q.0, p.1 + q.1)
                    })
                    .collect();
                strokes.push(pts);
            });
        }
        TextureKind::Cloth => {
            // Basket weave: short strokes alternating across and along.
            let cell = s * 0.6;
            let mut rng = Rng::new(seed, 7);
            lattice(cell, cell, &mut |i, j, p| {
                let along = (i + j) % 2 == 0;
                for k in 0..2 {
                    let o = (k as f64 - 0.5) * cell * 0.4;
                    let (a, b) = if along { (rot((-cell * 0.35, o), sc), rot((cell * 0.35, o + rng.range(-0.05, 0.05) * cell), sc)) } else { (rot((o, -cell * 0.35), sc), rot((o, cell * 0.35), sc)) };
                    strokes.push(vec![(p.0 + a.0, p.1 + a.1), (p.0 + b.0, p.1 + b.1)]);
                }
            });
        }
        TextureKind::Foliage => {
            // Scallops: little cupped arcs, clustered.
            let mut rng = Rng::new(seed, 8);
            lattice(s * 0.9, s * 0.75, &mut |_, _, p| {
                if rng.next() < 0.8 {
                    let r = s * rng.range(0.25, 0.45);
                    let q = (p.0 + rng.range(-0.3, 0.3) * s, p.1 + rng.range(-0.3, 0.3) * s);
                    let a0 = rng.range(-0.4, 0.4) + ang;
                    strokes.push((0..7).map(|k| { let a = a0 + std::f64::consts::PI * k as f64 / 6.0; (q.0 + a.cos() * r, q.1 + a.sin() * r) }).collect());
                }
            });
        }
        TextureKind::Contour => {
            // Lines that follow the outline inward: the edge offset toward
            // the inside by k spacings, broken into pieces, so the form
            // reads as wrapping round.
            let gap = s * 0.5;
            let mut rng = Rng::new(seed, 9);
            for poly in &region.polys {
                // Evenly spaced points, closed, so the pieces have length.
                let mut ring: Vec<Pt> = poly.to_vec();
                ring.push(poly[0]);
                let (mut dense, _) = crate::path::densify(&ring, gap * 0.5);
                dense.pop();
                let poly = &dense;
                let n = poly.len();
                if n < 3 {
                    continue;
                }
                let area: f64 = (0..n).map(|i| { let (a, b) = (poly[i], poly[(i + 1) % n]); a.0 * b.1 - b.0 * a.1 }).sum::<f64>() / 2.0;
                let inward = if area > 0.0 { 1.0 } else { -1.0 };
                for k in 1..=tex.lines.max(1) {
                    let d = gap * k as f64;
                    let line: Vec<Pt> = (0..=n)
                        .map(|i| {
                            let (a, p, b) = (poly[(i + n - 1) % n], poly[i % n], poly[(i + 1) % n]);
                            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                            let l = dx.hypot(dy).max(1e-9);
                            // left normal (y down) scaled toward the inside
                            (p.0 - dy / l * d * inward, p.1 + dx / l * d * inward)
                        })
                        .collect();
                    // Broken: keep pieces of the ring.
                    let mut piece = Vec::new();
                    let mut keep = rng.next() < 0.7;
                    let mut left = rng.range(6.0, 20.0) as usize;
                    for p in line {
                        if keep {
                            piece.push(p);
                        }
                        left = left.saturating_sub(1);
                        if left == 0 {
                            if piece.len() >= 2 {
                                strokes.push(std::mem::take(&mut piece));
                            }
                            piece.clear();
                            keep = rng.next() < 0.65;
                            left = rng.range(6.0, 20.0) as usize;
                        }
                    }
                    if piece.len() >= 2 {
                        strokes.push(piece);
                    }
                }
            }
        }
    }
    for line in &strokes {
        region.clip(line, step.max(0.5), &mut out.strokes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Texture, TextureKind};

    fn square(r: f64) -> Vec<Poly> {
        vec![(vec![(-r, -r), (r, -r), (r, r), (-r, r)], true)]
    }

    #[test]
    fn every_kind_fills_its_shape_and_stays_inside() {
        for kind in [TextureKind::Hatch, TextureKind::Stipple, TextureKind::Stone, TextureKind::Wood, TextureKind::Thatch, TextureKind::Fur, TextureKind::Hair, TextureKind::Cloth, TextureKind::Foliage, TextureKind::Contour] {
            let tex: Texture = serde_json::from_value(serde_json::json!({"kind": kind, "scale": 12, "inset": 2})).unwrap();
            let m = marks(&square(100.0), &tex);
            assert!(m.strokes.len() + m.dots.len() > 10, "{kind:?} drew {} marks", m.strokes.len() + m.dots.len());
            for s in &m.strokes {
                for p in s {
                    assert!(p.0.abs() <= 98.5 && p.1.abs() <= 98.5, "{kind:?} mark at {p:?} outside the inset square");
                }
            }
            // Cover: marks only on the side away from the light.
            let shade: Texture = serde_json::from_value(serde_json::json!({"kind": kind, "scale": 12, "inset": 2, "cover": 0.4, "light": 0})).unwrap();
            let half = marks(&square(100.0), &shade);
            let pts = half.strokes.iter().flatten().copied().chain(half.dots.iter().map(|d| d.0));
            assert!(pts.clone().count() > 0, "{kind:?} drew nothing at cover 0.4");
            assert!(pts.clone().all(|p| p.1 > -40.0), "{kind:?} marked the lit top");
            // Seeded: the same texture draws the same marks.
            let again = marks(&square(100.0), &tex);
            assert_eq!(m.strokes, again.strokes);
        }
    }
}
