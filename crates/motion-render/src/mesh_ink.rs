//! Ink lines over meshes (`MeshLayer::outline`): the silhouette, open edges
//! and sharp creases of each mesh, found on its triangles as they face the
//! camera this frame, hidden where a nearer mesh of the same layer list
//! covers them (a depth buffer drawn on the CPU), and chained into long
//! polylines so the pen's taper and pressure run along a whole contour
//! rather than restarting at every triangle edge.

use lahza_motion_core::compile::MeshState;
use lahza_motion_core::mesh::{Mesh, TWO_SIDED};
use lahza_motion_core::space::Proj;
use std::collections::HashMap;

type Pt = (f64, f64);

/// Nearer than this (camera space) is behind the lens.
const NEAR: f64 = 1.0;

/// One mesh in canvas space: per vertex (x, y, 1 / camera z), per triangle
/// its vertices, outward face normal (camera space) and whether it faces
/// the camera.
pub(crate) struct Placed {
    verts: Vec<[f64; 3]>,
    tris: Vec<[u32; 3]>,
    front: Vec<bool>,
    normal: Vec<[f64; 3]>,
    two_sided: Vec<bool>,
    /// Welded vertex of each vertex (same object-space position).
    weld: Vec<u32>,
}

pub(crate) fn place(mesh: &Mesh, m: &MeshState, root: Proj) -> Placed {
    let mv = m.camera.view.then(m.world);
    let (focal, (cx, cy)) = (m.camera.focal, m.camera.centre);
    let cam: Vec<[f64; 3]> = mesh
        .positions
        .iter()
        .map(|p| {
            let q = mv.apply(p[0] as f64, p[1] as f64, p[2] as f64);
            [q[0], q[1], q[2]]
        })
        .collect();
    let verts = cam
        .iter()
        .map(|q| {
            if q[2] < NEAR {
                return [f64::NAN; 3];
            }
            let (x, y) = root.apply(focal * q[0] / q[2] + cx, focal * q[1] / q[2] + cy);
            [x, y, 1.0 / q[2]]
        })
        .collect();
    let mut keys: HashMap<[i64; 3], u32> = HashMap::new();
    let weld = mesh
        .positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let k = p.map(|c| (c as f64 * 256.0).round() as i64);
            *keys.entry(k).or_insert(i as u32)
        })
        .collect();
    let mut front = Vec::with_capacity(mesh.tris.len());
    let mut normal = Vec::with_capacity(mesh.tris.len());
    let mut two_sided = Vec::with_capacity(mesh.tris.len());
    for (t, &tag) in mesh.tris.iter().zip(&mesh.tags) {
        let v = t.map(|i| cam[i as usize]);
        let (e1, e2) = (sub(v[1], v[0]), sub(v[2], v[0]));
        let mut g = cross(e1, e2);
        // Outward: the side the vertex normals point to.
        let nv = t.iter().fold([0.0; 3], |a, &i| {
            let n = mesh.normals.get(i as usize).copied().unwrap_or([0.0; 3]);
            add(a, [n[0] as f64, n[1] as f64, n[2] as f64])
        });
        let nv = mv_normal(&mv, nv);
        if dot(g, nv) < 0.0 {
            g = [-g[0], -g[1], -g[2]];
        }
        let l = dot(g, g).sqrt().max(1e-12);
        let g = [g[0] / l, g[1] / l, g[2] / l];
        front.push(dot(g, v[0]) < 0.0);
        normal.push(g);
        two_sided.push(tag & TWO_SIDED != 0);
    }
    Placed { verts, tris: mesh.tris.clone(), front, normal, two_sided, weld }
}

fn mv_normal(mv: &lahza_motion_core::space::Mat4, n: [f64; 3]) -> [f64; 3] {
    match mv.normal_matrix() {
        Some(nm) => [0, 1, 2].map(|r| nm[r][0] * n[0] + nm[r][1] * n[1] + nm[r][2] * n[2]),
        None => n,
    }
}

/// Nearest surface (largest 1 / z) per canvas px.
pub(crate) struct Depth {
    w: usize,
    h: usize,
    inv_z: Vec<f32>,
}

impl Depth {
    pub(crate) fn new(w: u32, h: u32) -> Self {
        Depth { w: w as usize, h: h as usize, inv_z: vec![0.0; w as usize * h as usize] }
    }

    /// Draws a mesh's camera-facing triangles (both sides of two-sided ones).
    pub(crate) fn draw(&mut self, p: &Placed) {
        for (k, t) in p.tris.iter().enumerate() {
            if !p.front[k] && !p.two_sided[k] {
                continue;
            }
            let v = t.map(|i| p.verts[i as usize]);
            if v.iter().any(|q| !q[0].is_finite()) {
                continue;
            }
            self.triangle(v);
        }
    }

    fn triangle(&mut self, v: [[f64; 3]; 3]) {
        let area = (v[1][0] - v[0][0]) * (v[2][1] - v[0][1]) - (v[2][0] - v[0][0]) * (v[1][1] - v[0][1]);
        if area.abs() < 1e-9 {
            return;
        }
        let x0 = v.iter().map(|q| q[0]).fold(f64::INFINITY, f64::min).floor().max(0.0) as usize;
        let x1 = (v.iter().map(|q| q[0]).fold(f64::NEG_INFINITY, f64::max).ceil() as usize).min(self.w);
        let y0 = v.iter().map(|q| q[1]).fold(f64::INFINITY, f64::min).floor().max(0.0) as usize;
        let y1 = (v.iter().map(|q| q[1]).fold(f64::NEG_INFINITY, f64::max).ceil() as usize).min(self.h);
        for y in y0..y1 {
            let py = y as f64 + 0.5;
            for x in x0..x1 {
                let px = x as f64 + 0.5;
                let w0 = ((v[1][0] - px) * (v[2][1] - py) - (v[2][0] - px) * (v[1][1] - py)) / area;
                let w1 = ((v[2][0] - px) * (v[0][1] - py) - (v[0][0] - px) * (v[2][1] - py)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let iz = (w0 * v[0][2] + w1 * v[1][2] + w2 * v[2][2]) as f32;
                let c = &mut self.inv_z[y * self.w + x];
                if iz > *c {
                    *c = iz;
                }
            }
        }
    }

    /// Whether a point at 1 / z `iz` is not behind the nearest surface
    /// around it (the 3 × 3 px around, so a line on its own surface's edge
    /// is not hidden by the surface it bounds).
    fn shows(&self, (x, y): Pt, iz: f64) -> bool {
        let (cx, cy) = (x.floor() as i64, y.floor() as i64);
        let mut nearest = f32::MAX;
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (qx, qy) = (cx + dx, cy + dy);
                if qx < 0 || qy < 0 || qx >= self.w as i64 || qy >= self.h as i64 {
                    nearest = nearest.min(0.0);
                    continue;
                }
                nearest = nearest.min(self.inv_z[qy as usize * self.w + qx as usize]);
            }
        }
        // 1 / z within 1.5% counts as the same surface.
        iz as f32 >= nearest * 0.985
    }
}

/// A mesh's ink lines in canvas px: (outer: silhouette and open edges,
/// inner: creases), each visible run chained into polylines.
pub(crate) fn lines(p: &Placed, depth: &Depth, crease_deg: f64) -> (Vec<Vec<Pt>>, Vec<Vec<Pt>>) {
    // Edges by welded endpoints → the triangles sharing them.
    let mut edges: HashMap<(u32, u32), (usize, [u32; 2], Vec<usize>)> = HashMap::new();
    for (k, t) in p.tris.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            let (wa, wb) = (p.weld[a as usize], p.weld[b as usize]);
            if wa == wb {
                continue;
            }
            let key = (wa.min(wb), wa.max(wb));
            let n = edges.len();
            edges.entry(key).or_insert((n, [a, b], Vec::new())).2.push(k);
        }
    }
    let cos_crease = if crease_deg > 0.0 { crease_deg.to_radians().cos() } else { -2.0 };
    let (mut outer, mut inner) = (Vec::new(), Vec::new());
    let mut ordered: Vec<_> = edges.into_values().collect();
    ordered.sort_by_key(|e| e.0);
    for (_, [a, b], tris) in ordered {
        let shows = |k: usize| p.front[k] || p.two_sided[k];
        let kind = match tris.as_slice() {
            [k] => shows(*k).then_some(true),
            [k, j, ..] => {
                if p.front[*k] != p.front[*j] && !(p.two_sided[*k] && p.two_sided[*j]) {
                    Some(true)
                } else if shows(*k) && shows(*j) && dot(p.normal[*k], p.normal[*j]) < cos_crease {
                    Some(false)
                } else {
                    None
                }
            }
            [] => None,
        };
        let Some(is_outer) = kind else { continue };
        let (va, vb) = (p.verts[a as usize], p.verts[b as usize]);
        if !va[0].is_finite() || !vb[0].is_finite() {
            continue;
        }
        // Visible runs along the edge, sampled every px or so.
        let len = (vb[0] - va[0]).hypot(vb[1] - va[1]);
        let n = (len.ceil() as usize).clamp(1, 4096);
        let mut run: Vec<Pt> = Vec::new();
        let out = if is_outer { &mut outer } else { &mut inner };
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let q = (va[0] + (vb[0] - va[0]) * t, va[1] + (vb[1] - va[1]) * t);
            // 1 / z is linear in screen space.
            let iz = va[2] + (vb[2] - va[2]) * t;
            if depth.shows(q, iz) {
                run.push(q);
            } else if run.len() >= 2 {
                out.push(simplify(std::mem::take(&mut run)));
            } else {
                run.clear();
            }
        }
        if run.len() >= 2 {
            out.push(simplify(run));
        }
    }
    (chain(outer), chain(inner))
}

/// A sampled straight run: its two ends.
fn simplify(run: Vec<Pt>) -> Vec<Pt> {
    vec![run[0], run[run.len() - 1]]
}

/// Joins pieces that meet end to end into long polylines (at a fork, the
/// straightest way on); a chain that comes back to its start is closed.
fn chain(pieces: Vec<Vec<Pt>>) -> Vec<Vec<Pt>> {
    let key = |p: Pt| ((p.0 * 2.0).round() as i64, (p.1 * 2.0).round() as i64);
    let mut at: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, s) in pieces.iter().enumerate() {
        at.entry(key(s[0])).or_default().push(i);
        at.entry(key(s[s.len() - 1])).or_default().push(i);
    }
    let mut used = vec![false; pieces.len()];
    let mut out = Vec::new();
    // Start at ends (a key with one piece) first, then whatever is left (loops).
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    order.sort_by_key(|&i| {
        let s = &pieces[i];
        let deg = |p: Pt| at.get(&key(p)).map_or(0, |v| v.len());
        (deg(s[0]) == 2 && deg(s[s.len() - 1]) == 2) as u8
    });
    for start in order {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut line = pieces[start].clone();
        // Grow forward, then backward.
        for _ in 0..2 {
            loop {
                let end = line[line.len() - 1];
                let prev = line[line.len() - 2];
                let dir = norm2((end.0 - prev.0, end.1 - prev.1));
                let mut best: Option<(usize, bool, f64)> = None;
                for &j in at.get(&key(end)).map(|v| v.as_slice()).unwrap_or(&[]) {
                    if used[j] {
                        continue;
                    }
                    let s = &pieces[j];
                    let forward = key(s[0]) == key(end);
                    let next = if forward { s[1] } else { s[s.len() - 2] };
                    let d = norm2((next.0 - end.0, next.1 - end.1));
                    let straight = dir.0 * d.0 + dir.1 * d.1;
                    if best.is_none_or(|b| straight > b.2) {
                        best = Some((j, forward, straight));
                    }
                }
                // A turn sharper than ~100° ends the line (a corner the pen lifts at).
                let Some((j, forward, straight)) = best.filter(|b| b.2 > -0.17) else { break };
                let _ = straight;
                used[j] = true;
                let s = &pieces[j];
                if forward {
                    line.extend_from_slice(&s[1..]);
                } else {
                    line.extend(s[..s.len() - 1].iter().rev());
                }
            }
            line.reverse();
        }
        let length: f64 = line.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum();
        if length >= 2.0 {
            if key(line[0]) == key(line[line.len() - 1]) {
                let first = line[0];
                *line.last_mut().unwrap() = first;
            }
            out.push(line);
        }
    }
    out
}

fn norm2(v: Pt) -> Pt {
    let l = v.0.hypot(v.1).max(1e-12);
    (v.0 / l, v.1 / l)
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
