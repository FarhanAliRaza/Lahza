// Motion engine rasteriser. Mirrors raster.rs function for function so the
// CPU fallback draws the same picture. Colours are premultiplied floats.
// One 16×16 workgroup shades one tile from its binned primitive list.

struct Prim {
    kind: vec4<u32>,
    inv_x: vec4<f32>,
    inv_y: vec4<f32>,
    inv_w: vec4<f32>,
    geom: vec4<f32>,
    geom2: vec4<f32>,
    fill: vec4<f32>,
    stroke: vec4<f32>,
    paint: vec4<f32>,
    paint2: vec4<f32>,
}

struct Pass {
    // width, height, tiles_x, range_base
    size: vec4<u32>,
    // target offset (texels), mode (0 replace, 1 accumulate, 2 replace weighted)
    dest: vec4<u32>,
    background: vec4<f32>,
    // x: accumulation weight
    weight: vec4<f32>,
}

struct BlurPass {
    // width, height, offset, horizontal
    size: vec4<u32>,
    // sigma, radius, 1/norm
    sigma: vec4<f32>,
}

struct ResolvePass {
    size: vec4<u32>,
}

var<uniform> u_pass: Pass;
var<storage, read> b_prims: array<Prim>;
var<storage, read> b_ranges: array<u32>;
var<storage, read> b_indices: array<u32>;
var<storage, read> b_stops: array<vec4<f32>>;
var<storage, read> b_atlas: array<u32>;
var<storage, read> b_images: array<u32>;
var<storage, read> b_groups: array<vec4<f32>>;
var<storage, read> b_segs: array<vec4<f32>>;
var<storage, read> b_footage: array<u32>;
var<storage, read> b_ops: array<vec4<f32>>;
var<storage, read> b_mesh: array<vec4<f32>>;
// The GPU's mesh pool (pool.rs): generated meshes in object space, kept
// across frames; mesh instances point into it.
var<storage, read> b_pool: array<vec4<f32>>;
var<storage, read> b_bins: array<u32>;
var<storage, read_write> b_target: array<vec4<f32>>;

var<uniform> u_blur: BlurPass;
var<storage, read> b_blur_src: array<vec4<f32>>;
var<storage, read_write> b_blur_dst: array<vec4<f32>>;

var<uniform> u_resolve: ResolvePass;
var<storage, read> b_accum: array<vec4<f32>>;
var<storage, read_write> b_output: array<u32>;

const ATLAS_SIZE: u32 = 2048u;
const SPREAD: f32 = 12.0;
const PI: f32 = 3.14159265358979;

fn clamp01(v: f32) -> f32 { return clamp(v, 0.0, 1.0); }

fn sd_ellipse(p: vec2<f32>, r_in: vec2<f32>) -> f32 {
    if abs(r_in.x - r_in.y) < 1e-4 { return length(p) - r_in.x; }
    let r = max(r_in, vec2<f32>(1e-4));
    let k0 = length(p / r);
    let k1 = length(p / (r * r));
    if k1 < 1e-9 { return -min(r.x, r.y); }
    return k0 * (k0 - 1.0) / k1;
}

fn sd_rect(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn sd_capsule(p: vec2<f32>, b: vec2<f32>) -> f32 {
    let r = min(b.x, b.y);
    if b.x >= b.y {
        return length(vec2<f32>(max(abs(p.x) - (b.x - r), 0.0), p.y)) - r;
    }
    return length(vec2<f32>(p.x, max(abs(p.y) - (b.y - r), 0.0))) - r;
}

fn sd_arc(p: vec2<f32>, g: vec4<f32>, full: bool) -> f32 {
    let rc = g.x;
    let ht = g.y;
    if full { return abs(length(p) - rc) - ht; }
    let s = sin(g.z);
    let c = cos(g.z);
    let x = p.x * c + p.y * s;
    let y = p.y * c - p.x * s;
    let q = vec2<f32>(abs(x), -y);
    let sc = vec2<f32>(sin(g.w), cos(g.w));
    var d: f32;
    if sc.y * q.x > sc.x * q.y {
        d = length(q - sc * rc);
    } else {
        d = abs(length(q) - rc);
    }
    return d - ht;
}

fn sd_line(p: vec2<f32>, g: vec4<f32>) -> f32 {
    let dx = max(max(g.x - p.x, p.x - g.y), 0.0);
    return length(vec2<f32>(dx, p.y)) - g.z;
}

fn sd_star(p: vec2<f32>, g: vec4<f32>) -> f32 {
    let n = max(g.z, 3.0);
    let round = g.w;
    let r = max(g.x - round, 1e-4);
    let k = g.y;
    let an = PI / n;
    let theta = atan2(p.x, -p.y);
    var b = theta + an;
    b = b - 2.0 * an * floor(b / (2.0 * an));
    b = abs(b - an);
    let l = length(p);
    let q = vec2<f32>(l * cos(b), l * sin(b));
    let a = vec2<f32>(r, 0.0);
    let bb = vec2<f32>(k * r * cos(an), k * r * sin(an));
    let e = bb - a;
    let w = q - a;
    let t = clamp01(dot(w, e) / max(dot(e, e), 1e-9));
    let dist = length(w - e * t);
    let cross = e.x * w.y - e.y * w.x;
    var sd = dist;
    if cross > 0.0 { sd = -dist; }
    return sd - round;
}

fn sd_path(prim: Prim, l: vec2<f32>) -> f32 {
    var first = bitcast<u32>(prim.geom2.x);
    let count = bitcast<u32>(prim.geom2.y);
    let open = prim.geom2.z > 0.5;
    var best = 3.0e38;
    var winding = 0;
    if prim.geom2.w > 0.5 {
        // A tile of a split path: its row's winding from the segments
        // wholly to its right (see list.rs split_path).
        let h = b_segs[first];
        let r = u32(clamp(round((l.y - h.x) / h.y), 0.0, 15.0));
        winding = i32(b_segs[first + 1u + r / 4u][r % 4u]);
        first += 5u;
    }
    for (var i = 0u; i < count; i++) {
        let s = b_segs[first + i];
        let e = s.zw - s.xy;
        let w = l - s.xy;
        let t = clamp01(dot(w, e) / max(dot(e, e), 1e-12));
        let q = w - e * t;
        best = min(best, dot(q, q));
        if !open && ((s.y <= l.y) != (s.w <= l.y)) {
            let x = s.x + (l.y - s.y) / (s.w - s.y) * e.x;
            if x > l.x {
                if s.w > s.y { winding += 1; } else { winding -= 1; }
            }
        }
    }
    let d = sqrt(best);
    if winding != 0 { return -d; }
    return d;
}

fn luma(c: vec4<f32>) -> f32 {
    return 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
}

fn shape_distance(prim: Prim, l: vec2<f32>) -> f32 {
    let g = prim.geom;
    switch prim.kind.y {
        case 6u: { return sd_path(prim, l); }
        case 0u: { return sd_ellipse(l, g.xy); }
        case 1u: { return sd_rect(l, g.xy, g.z); }
        case 2u: { return sd_capsule(l, g.xy); }
        case 3u: { return sd_arc(l, g, prim.geom2.x > 0.5); }
        case 4u: { return sd_line(l, g); }
        default: { return sd_star(l, g); }
    }
}

fn along(prim: Prim, l: vec2<f32>) -> f32 {
    let first = bitcast<u32>(prim.paint2.x);
    let count = bitcast<u32>(prim.paint2.y);
    var best = 3.0e38;
    var u = 0.0;
    for (var i = 0u; i < count; i++) {
        let s = b_segs[first + i];
        let e = s.zw - s.xy;
        let w = l - s.xy;
        let t = clamp01(dot(w, e) / max(dot(e, e), 1e-12));
        let q = w - e * t;
        let d = dot(q, q);
        if d < best {
            best = d;
            let m = b_segs[first + count + i];
            u = m.x + (m.y - m.x) * t;
        }
    }
    return u;
}

fn field_lx(p: vec2<f32>, pt: vec4<f32>) -> f32 {
    let d = p - pt.xy;
    return log2(1.0 + dot(d, d) * pt.z);
}

fn field(prim: Prim, l: vec2<f32>) -> vec4<f32> {
    let warp = prim.paint2.x;
    let power = prim.paint2.z;
    var p = l;
    if warp != 0.0 {
        let s = max(prim.paint2.y, 1e-3);
        let q = l / s;
        p = l + warp * vec2<f32>(value_noise(q.x, q.y, 7u), value_noise(q.x + 31.7, q.y + 17.3, 13u));
    }
    let base = u32(prim.paint.z) * 2u;
    let count = u32(prim.paint.w);
    var lo = 0.0;
    var acc = vec4<f32>(0.0);
    var sum = 0.0;
    for (var i = 0u; i < count; i++) {
        let x = field_lx(p, b_stops[base + i * 2u]);
        if i == 0u {
            lo = x;
        } else if x < lo {
            let k = exp2(-power * (lo - x));
            acc *= k;
            sum *= k;
            lo = x;
        }
        let w = exp2(-power * (x - lo));
        acc += b_stops[base + i * 2u + 1u] * w;
        sum += w;
    }
    return acc / max(sum, 1e-30);
}

fn gradient(prim: Prim, l: vec2<f32>) -> vec4<f32> {
    let kind = u32(prim.paint.y);
    if kind == 5u { return field(prim, l); }
    let origin = prim.paint2.xy;
    let d = prim.paint2.zw - origin;
    let dd = max(dot(d, d), 1e-9);
    var t: f32;
    if kind == 4u {
        t = along(prim, l);
    } else if kind == 3u {
        t = length((l - origin) / max(prim.paint2.zw, vec2<f32>(1e-6)));
    } else if kind == 1u {
        t = dot(l - origin, d) / dd;
    } else {
        t = length(l - origin) / sqrt(dd);
    }
    let base = u32(prim.paint.z) * 2u;
    let count = u32(prim.paint.w);
    let o0 = b_stops[base].x;
    if t <= o0 || count == 1u { return b_stops[base + 1u]; }
    for (var i = 0u; i + 1u < count; i++) {
        let oa = b_stops[base + i * 2u].x;
        let ob = b_stops[base + i * 2u + 2u].x;
        if t <= ob {
            return mix(b_stops[base + i * 2u + 1u], b_stops[base + i * 2u + 3u], clamp01((t - oa) / max(ob - oa, 1e-6)));
        }
    }
    return b_stops[base + (count - 1u) * 2u + 1u];
}

fn atlas_texel(x: i32, y: i32) -> f32 {
    let i = u32(y) * ATLAS_SIZE + u32(x);
    return f32((b_atlas[i >> 2u] >> ((i & 3u) * 8u)) & 255u) / 255.0;
}

fn sample_atlas(l: vec2<f32>, r: vec4<f32>) -> f32 {
    let s = l - vec2<f32>(0.5);
    let x0 = floor(s.x);
    let y0 = floor(s.y);
    let fx = s.x - x0;
    let fy = s.y - y0;
    let lo = vec2<i32>(i32(r.x), i32(r.y));
    let hi = vec2<i32>(i32(r.z) - 1, i32(r.w) - 1);
    let ax = clamp(i32(x0), lo.x, hi.x);
    let bx = clamp(i32(x0 + 1.0), lo.x, hi.x);
    let ay = clamp(i32(y0), lo.y, hi.y);
    let by = clamp(i32(y0 + 1.0), lo.y, hi.y);
    let a = atlas_texel(ax, ay);
    let b = atlas_texel(bx, ay);
    let c = atlas_texel(ax, by);
    let d = atlas_texel(bx, by);
    let top = a + (b - a) * fx;
    let bottom = c + (d - c) * fx;
    return top + (bottom - top) * fy;
}

fn edge_light(prim: Prim, l: vec2<f32>, d: f32, c: vec4<f32>) -> vec4<f32> {
    let r = prim.geom;
    let gx = sample_atlas(l + vec2<f32>(1.0, 0.0), r) - sample_atlas(l - vec2<f32>(1.0, 0.0), r);
    let gy = sample_atlas(l + vec2<f32>(0.0, 1.0), r) - sample_atlas(l - vec2<f32>(0.0, 1.0), r);
    let n = sqrt(gx * gx + gy * gy);
    if n <= 1e-6 { return c; }
    let facing = clamp01(-(gx * prim.geom2.z + gy * prim.geom2.w) / n);
    let rim = facing * clamp01(1.0 + d / prim.paint.w);
    let e = prim.stroke;
    return e * rim + c * (1.0 - e.w * rim);
}

fn wipe(prim: Prim, l: vec2<f32>) -> f32 {
    let q = prim.paint2;
    var r: f32;
    if prim.kind.y == 3u {
        r = length(l - q.xy) * q.z;
    } else {
        r = q.x * l.x + q.y * l.y + q.z;
        if prim.kind.y == 2u { r = abs(r); }
    }
    let m = clamp01(q.w - r);
    return clamp01(prim.geom2.x + (prim.geom2.y - prim.geom2.x) * m);
}

fn unpack(v: u32) -> vec4<f32> {
    return vec4<f32>(vec4<u32>(v, v >> 8u, v >> 16u, v >> 24u) & vec4<u32>(255u)) / 255.0;
}

fn image_texel(source: u32, offset: u32, w: i32, h: i32, x: i32, y: i32) -> vec4<f32> {
    let i = u32(i32(offset) + clamp(y, 0, h - 1) * w + clamp(x, 0, w - 1));
    if source == 1u { return b_groups[i]; }
    if source == 2u { return unpack(b_footage[i]); }
    return unpack(b_images[i]);
}

fn sample_image(prim: Prim, l: vec2<f32>) -> vec4<f32> {
    let source = prim.kind.y;
    var offset = bitcast<u32>(prim.geom2.x);
    var w = i32(prim.geom.x);
    var h = i32(prim.geom.y);
    let levels = i32(prim.geom.z);
    let aa = prim.inv_x.w;
    let lod = clamp(i32(floor(log2(max(aa, 1.0)))), 0, levels - 1);
    for (var i = 0; i < lod; i++) {
        offset += u32(w * h);
        w = max(w / 2, 1);
        h = max(h / 2, 1);
    }
    let k = f32(1u << u32(lod));
    let s = l / k - vec2<f32>(0.5);
    let fx0 = floor(s.x);
    let fy0 = floor(s.y);
    let fx = s.x - fx0;
    let fy = s.y - fy0;
    let x0 = i32(fx0);
    let y0 = i32(fy0);
    let a = image_texel(source, offset, w, h, x0, y0);
    let b = image_texel(source, offset, w, h, x0 + 1, y0);
    let c = image_texel(source, offset, w, h, x0, y0 + 1);
    let d = image_texel(source, offset, w, h, x0 + 1, y0 + 1);
    return mix(mix(a, b, fx), mix(c, d, fx), fy);
}

fn shade(prim_in: Prim, p: vec2<f32>) -> vec4<f32> {
    var prim = prim_in;
    let w = prim.inv_w.x * p.x + prim.inv_w.y * p.y + prim.inv_w.z;
    if w <= 0.0 { return vec4<f32>(0.0); }
    let l = vec2<f32>(
        (prim.inv_x.x * p.x + prim.inv_x.y * p.y + prim.inv_x.z) / w,
        (prim.inv_y.x * p.x + prim.inv_y.y * p.y + prim.inv_y.z) / w,
    );
    if prim.inv_w.x != 0.0 || prim.inv_w.y != 0.0 {
        prim.inv_x.w = max(sqrt(abs(prim.inv_w.w) / (w * w * w)), 1e-9);
    }
    let aa = prim.inv_x.w;
    let opacity = prim.inv_y.w;
    var out = vec4<f32>(0.0);
    if prim.kind.x == 0u {
        let d = shape_distance(prim, l);
        if (prim.kind.w & 1u) != 0u {
            let cov = clamp01(0.5 - d / aa);
            if cov > 0.0 {
                var c = prim.fill;
                if prim.paint.y > 0.5 { c = gradient(prim, l); }
                out = c * cov;
            }
        }
        if (prim.kind.w & 2u) != 0u {
            let cov = clamp01(0.5 - (abs(d) - prim.paint.x * 0.5) / aa);
            if cov > 0.0 {
                var sc = prim.stroke;
                if u32(prim.paint.y) == 4u { sc = gradient(prim, l); }
                let s = sc * cov;
                out = s + out * (1.0 - s.w);
            }
        }
    } else if prim.kind.x == 1u {
        let r = prim.geom;
        if l.x < r.x || l.y < r.y || l.x > r.z || l.y > r.w { return out; }
        let v = sample_atlas(l, r);
        let d = (0.5 - v) * 2.0 * SPREAD - prim.paint.x;
        if (prim.kind.w & 2u) != 0u {
            let mid = (prim.paint.y + prim.paint.z) * 0.5;
            let half = (prim.paint.z - prim.paint.y) * 0.5;
            out = prim.fill * clamp01(0.5 - (abs(d - mid) - half) / aa);
        } else {
            var c = prim.fill;
            if (prim.kind.w & 16u) != 0u { c = edge_light(prim, l, d, c); }
            out = c * clamp01(0.5 - d / aa);
        }
        if prim.kind.y != 0u { out = out * wipe(prim, l); }
    } else {
        let w = prim.geom.x;
        let h = prim.geom.y;
        let edge = max(max(-l.x, l.x - w), max(-l.y, l.y - h));
        let cov = clamp01(0.5 - edge / max(aa, 1e-6));
        if cov <= 0.0 { return out; }
        var c: vec4<f32>;
        if bitcast<u32>(prim.paint.w) > 0u { c = sample_post(prim, l); } else { c = sample_image(prim, l); }
        if prim.kind.x == 3u {
            var matte = prim;
            matte.geom2.x = prim.geom2.y;
            let m = sample_image(matte, l);
            var k: f32;
            switch u32(prim.geom2.z) {
                case 0u: { k = m.w; }
                case 1u: { k = 1.0 - m.w; }
                case 2u: { k = luma(m); }
                default: { k = 1.0 - luma(m); }
            }
            c = c * clamp01(k);
        } else if (prim.kind.w & 4u) != 0u {
            c = prim.fill * c.w;
        } else if (prim.kind.w & 8u) != 0u {
            c = c * prim.fill;
        }
        out = c * cov;
    }
    return out * opacity;
}

fn lum3(c: vec3<f32>) -> f32 { return 0.3 * c.x + 0.59 * c.y + 0.11 * c.z; }

fn clip_color(c_in: vec3<f32>) -> vec3<f32> {
    var c = c_in;
    let l = lum3(c);
    let n = min(min(c.x, c.y), c.z);
    let x = max(max(c.x, c.y), c.z);
    if n < 0.0 { c = vec3<f32>(l) + (c - vec3<f32>(l)) * l / max(l - n, 1e-6); }
    if x > 1.0 { c = vec3<f32>(l) + (c - vec3<f32>(l)) * (1.0 - l) / max(x - l, 1e-6); }
    return c;
}

fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    return clip_color(c + vec3<f32>(l - lum3(c)));
}

fn sat3(c: vec3<f32>) -> f32 { return max(max(c.x, c.y), c.z) - min(min(c.x, c.y), c.z); }

fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let mx = max(max(c.x, c.y), c.z);
    let mn = min(min(c.x, c.y), c.z);
    if mx > mn { return (c - vec3<f32>(mn)) * s / (mx - mn); }
    return vec3<f32>(0.0);
}

fn soft_light_d(b: f32) -> f32 {
    if b <= 0.25 { return ((16.0 * b - 12.0) * b + 4.0) * b; }
    return sqrt(b);
}

fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 { return b * 2.0 * s; }
    let t = 2.0 * s - 1.0;
    return b + t - b * t;
}

fn blend_channel(b: f32, s: f32, mode: u32) -> f32 {
    switch mode {
        case 2u: { return b * s; }
        case 3u: { return b + s - b * s; }
        case 4u: { return hard_light(s, b); }
        case 5u: { return min(b, s); }
        case 6u: { return max(b, s); }
        case 7u: {
            if b <= 0.0 { return 0.0; }
            if s >= 1.0 { return 1.0; }
            return min(b / (1.0 - s), 1.0);
        }
        case 8u: {
            if b >= 1.0 { return 1.0; }
            if s <= 0.0 { return 0.0; }
            return 1.0 - min((1.0 - b) / s, 1.0);
        }
        case 9u: { return hard_light(b, s); }
        case 10u: {
            if s <= 0.5 { return b - (1.0 - 2.0 * s) * b * (1.0 - b); }
            return b + (2.0 * s - 1.0) * (soft_light_d(b) - b);
        }
        case 11u: { return abs(b - s); }
        case 12u: { return b + s - 2.0 * b * s; }
        case 13u: { return max(b - s, 0.0); }
        case 14u: {
            if s <= 0.0 { return 1.0; }
            return min(b / s, 1.0);
        }
        default: { return s; }
    }
}

fn blend(d: vec4<f32>, s: vec4<f32>, mode: u32) -> vec4<f32> {
    if mode == 0u { return s + d * (1.0 - s.w); }
    if mode == 1u { return min(s + d, vec4<f32>(1.0)); }
    let sa = s.w;
    let da = d.w;
    var cs = vec3<f32>(0.0);
    var cb = vec3<f32>(0.0);
    if sa > 0.0 { cs = clamp(s.xyz / sa, vec3<f32>(0.0), vec3<f32>(1.0)); }
    if da > 0.0 { cb = clamp(d.xyz / da, vec3<f32>(0.0), vec3<f32>(1.0)); }
    var m: vec3<f32>;
    switch mode {
        case 15u: { m = set_lum(set_sat(cs, sat3(cb)), lum3(cb)); }
        case 16u: { m = set_lum(set_sat(cb, sat3(cs)), lum3(cb)); }
        case 17u: { m = set_lum(cs, lum3(cb)); }
        case 18u: { m = set_lum(cb, lum3(cs)); }
        default: { m = vec3<f32>(blend_channel(cb.x, cs.x, mode), blend_channel(cb.y, cs.y, mode), blend_channel(cb.z, cs.z, mode)); }
    }
    let rgb = s.xyz * (1.0 - da) + d.xyz * (1.0 - sa) + sa * da * m;
    return vec4<f32>(rgb, sa + da - sa * da);
}

// ------------------------------------------------------------ post program

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    var h = u32(x) * 374761393u + u32(y) * 668265263u + seed * 1442695041u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    return f32(h >> 8u) / 16777216.0;
}

fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let ix = floor(x);
    let iy = floor(y);
    let fx = x - ix;
    let fy = y - iy;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash(i32(ix), i32(iy), seed);
    let b = hash(i32(ix) + 1, i32(iy), seed);
    let c = hash(i32(ix), i32(iy) + 1, seed);
    let d = hash(i32(ix) + 1, i32(iy) + 1, seed);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    return (top + (bottom - top) * sy) * 2.0 - 1.0;
}

fn luma3(c: vec3<f32>) -> f32 { return 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z; }

fn apply_color(i: u32, c: vec3<f32>, l: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
    let h = b_ops[i];
    let op = h.x;
    if op == 1.0 { return c * exp2(h.z); }
    if op == 2.0 { return (c - vec3<f32>(0.5)) * (1.0 + h.w) + vec3<f32>(0.5 + h.z); }
    if op == 3.0 {
        let e = b_ops[i + 1u];
        let x = clamp((c - vec3<f32>(h.z)) / max(h.w - h.z, 1e-5), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec3<f32>(e.y) + pow(x, vec3<f32>(1.0 / max(e.x, 1e-3))) * (e.z - e.y);
    }
    if op == 4.0 {
        let s = sin(radians(h.z));
        let k = cos(radians(h.z));
        let r = vec3<f32>(
            dot(vec3<f32>(0.213 + k * 0.787 - s * 0.213, 0.715 - k * 0.715 - s * 0.715, 0.072 - k * 0.072 + s * 0.928), c),
            dot(vec3<f32>(0.213 - k * 0.213 + s * 0.143, 0.715 + k * 0.285 + s * 0.140, 0.072 - k * 0.072 - s * 0.283), c),
            dot(vec3<f32>(0.213 - k * 0.213 - s * 0.787, 0.715 - k * 0.715 + s * 0.715, 0.072 + k * 0.928 + s * 0.072), c));
        let y = luma3(r);
        let r2 = vec3<f32>(y) + (r - vec3<f32>(y)) * (1.0 + h.w);
        let light = b_ops[i + 1u].x;
        if light >= 0.0 { return r2 + (vec3<f32>(1.0) - r2) * light; }
        return r2 * (1.0 + light);
    }
    if op == 5.0 {
        let y = clamp(luma3(c), 0.0, 1.0);
        let g = mix(b_ops[i + 1u].xyz, b_ops[i + 2u].xyz, y);
        return mix(c, g, h.z);
    }
    if op == 6.0 {
        let n = u32(h.w);
        let y = clamp(luma3(c), 0.0, 1.0);
        var g = b_ops[i + 2u].xyz;
        if y > b_ops[i + 1u].x {
            g = b_ops[i + 2u * n].xyz;
            for (var k = 0u; k + 1u < n; k++) {
                let oa = b_ops[i + 1u + k * 2u].x;
                let ob = b_ops[i + 3u + k * 2u].x;
                if y <= ob {
                    g = mix(b_ops[i + 2u + k * 2u].xyz, b_ops[i + 4u + k * 2u].xyz, clamp((y - oa) / max(ob - oa, 1e-6), 0.0, 1.0));
                    break;
                }
            }
        }
        return mix(c, g, h.z);
    }
    if op == 7.0 { return mix(c, vec3<f32>(1.0) - c, h.z); }
    if op == 10.0 {
        // Bloom's threshold: only what is brighter than h.z, ramping up.
        let y = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        return c * clamp((y - h.z) / max(1.0 - h.z, 1e-3), 0.0, 1.0);
    }
    if op == 9.0 { return mix(c, b_ops[i + 1u].xyz, h.z); }
    if op == 8.0 {
        let n = u32(h.w);
        if n < 2u { return c; }
        let k = f32(n - 1u);
        let p = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * k;
        let i0 = min(vec3<u32>(floor(p)), vec3<u32>(n - 2u));
        let f = p - vec3<f32>(i0);
        var out = vec3<f32>(0.0);
        for (var dr = 0u; dr < 2u; dr++) {
            for (var dg = 0u; dg < 2u; dg++) {
                for (var db = 0u; db < 2u; db++) {
                    let w = select(1.0 - f.x, f.x, dr == 1u) * select(1.0 - f.y, f.y, dg == 1u) * select(1.0 - f.z, f.z, db == 1u);
                    let e = b_ops[i + 1u + (i0.x + dr) + (i0.y + dg) * n + (i0.z + db) * n * n];
                    out += e.xyz * w;
                }
            }
        }
        return mix(c, out, h.z);
    }
    if op == 30.0 {
        let q = l / max(size, vec2<f32>(1e-6)) * 2.0 - vec2<f32>(1.0);
        let r = length(q) / 1.41421356;
        let inner = 1.0 - h.w;
        let t = clamp((r - inner) / max(1.0 - inner, 1e-4), 0.0, 1.0);
        let v = t * t * (3.0 - 2.0 * t) * h.z;
        return c * (1.0 - v);
    }
    if op == 32.0 {
        let e = b_ops[i + 1u];
        let sz = max(h.w, 1e-3);
        let q = l / sz + vec2<f32>(e.x, e.x * 0.7);
        let seed = u32(e.y);
        let n = 0.65 * value_noise(q.x, q.y, seed) + 0.35 * value_noise(q.x * 2.03 + 5.2, q.y * 2.03 + 1.3, seed ^ 0x51ed270bu);
        return c * (1.0 + n * h.z);
    }
    if op == 31.0 {
        let sz = max(h.w, 1e-3);
        let n = hash(i32(floor(l.x / sz)), i32(floor(l.y / sz)), u32(b_ops[i + 1u].x)) - 0.5;
        return c + vec3<f32>(n * h.z);
    }
    return c;
}

fn tap(prim: Prim, p: vec2<f32>, blur: vec2<f32>, has_blur: bool) -> vec4<f32> {
    if !has_blur { return sample_image(prim, p); }
    // A tap every ~3 texels (9..64), as raster.rs blur_taps.
    let n = clamp(i32(ceil(length(blur) / 3.0)), 9, 64);
    var acc = vec4<f32>(0.0);
    for (var k = 0; k < n; k++) {
        let t = f32(k) / f32(n - 1) - 0.5;
        acc += sample_image(prim, p + blur * t) / f32(n);
    }
    return acc;
}

// Mirrors raster.rs SOFT_TAPS: centre, half-reach ring, reach ring at 22.5°.
const SOFT_X = array<f32, 17>(0.0, 0.5, 0.353553, 0.0, -0.353553, -0.5, -0.353553, 0.0, 0.353553, 0.92388, 0.382683, -0.382683, -0.92388, -0.92388, -0.382683, 0.382683, 0.92388);
const SOFT_Y = array<f32, 17>(0.0, 0.0, 0.353553, 0.5, 0.353553, 0.0, -0.353553, -0.5, -0.353553, 0.382683, 0.92388, 0.92388, 0.382683, -0.382683, -0.92388, -0.92388, -0.382683);
const SOFT_W = array<f32, 17>(0.25, 0.0625, 0.0625, 0.0625, 0.0625, 0.0625, 0.0625, 0.0625, 0.0625, 0.03125, 0.03125, 0.03125, 0.03125, 0.03125, 0.03125, 0.03125, 0.03125);

fn soft_blur(prim: Prim, p: vec2<f32>, sigma: f32) -> vec4<f32> {
    let reach = 1.8 * sigma;
    var acc = vec4<f32>(0.0);
    for (var k = 0; k < 17; k++) {
        acc += sample_image(prim, p + vec2<f32>(SOFT_X[k], SOFT_Y[k]) * reach) * SOFT_W[k];
    }
    return acc;
}

// A pre-blurred copy of a group's picture (raster.rs `from_copy`).
fn sample_copy(prim: Prim, c: vec4<f32>, p: vec2<f32>) -> vec4<f32> {
    var q = prim;
    q.kind.y = 1u;
    q.geom = vec4<f32>(c.y, c.z, 1.0, 0.0);
    q.geom2.x = c.x;
    return sample_image(q, p * c.w);
}

fn sample_post(prim: Prim, l: vec2<f32>) -> vec4<f32> {
    let start = bitcast<u32>(prim.paint.z);
    let end = start + bitcast<u32>(prim.paint.w);
    let size = prim.geom.xy;
    var uv = l;
    var blur = vec2<f32>(0.0);
    var has_blur = false;
    var split = vec2<f32>(0.0);
    var has_split = false;
    var sharpen = vec2<f32>(0.0);
    var chroma = vec3<f32>(0.0);
    var has_chroma = false;
    // Pre-blurred copies (offset bits, width, height, texel scale).
    var sharpen_copy = vec4<f32>(0.0);
    var has_sharpen_copy = false;
    var chroma_copy = vec4<f32>(0.0);
    var has_chroma_copy = false;
    var rim_dir = vec2<f32>(0.0);
    var rim_col = vec4<f32>(0.0);
    var has_rim = false;
    var i = start;
    while i < end {
        let h = b_ops[i];
        if h.x == 20.0 {
            let e = b_ops[i + 1u];
            let scale = max(h.w, 1e-3);
            let px = uv.x / scale + e.x;
            let py = uv.y / scale + e.x * 0.7;
            let seed = u32(e.y);
            uv = uv + h.z * vec2<f32>(value_noise(px, py, seed), value_noise(px, py, seed ^ 0x9e3779b9u));
        } else if h.x == 21.0 {
            blur = h.zw;
            has_blur = true;
        } else if h.x == 22.0 {
            split = h.zw;
            has_split = true;
        } else if h.x == 23.0 {
            sharpen = h.zw;
            if u32(h.y) >= 2u {
                sharpen_copy = b_ops[i + 1u];
                has_sharpen_copy = true;
            }
        } else if h.x == 24.0 {
            chroma = vec3<f32>(h.z, b_ops[i + 1u].xy);
            has_chroma = true;
            if u32(h.y) >= 3u {
                chroma_copy = b_ops[i + 2u];
                has_chroma_copy = true;
            }
        } else if h.x == 25.0 {
            rim_dir = h.zw;
            rim_col = b_ops[i + 1u];
            has_rim = true;
        }
        i += u32(h.y);
    }
    var c = tap(prim, uv, blur, has_blur);
    if has_split {
        let r = tap(prim, uv + split, blur, has_blur);
        let b = tap(prim, uv - split, blur, has_blur);
        c = vec4<f32>(r.x, c.y, b.z, max(max(c.w, r.w), b.w));
    }
    if sharpen.x > 0.0 {
        var b = vec4<f32>(0.0);
        if has_sharpen_copy {
            b = sample_copy(prim, sharpen_copy, uv);
        } else {
            b = soft_blur(prim, uv, sharpen.x);
        }
        c = max(c + sharpen.y * (c - b), vec4<f32>(0.0));
        c.w = min(c.w, 1.0);
    }
    if has_chroma {
        var b = vec4<f32>(0.0);
        if has_chroma_copy {
            b = sample_copy(prim, chroma_copy, uv + chroma.yz);
        } else {
            b = soft_blur(prim, uv + chroma.yz, max(chroma.x, 1e-3));
        }
        if c.w > 0.0 && b.w > 0.0 {
            let cs = c.xyz / c.w;
            let bs = b.xyz / b.w;
            let y = luma3(cs);
            c = vec4<f32>((vec3<f32>(y) + bs - vec3<f32>(luma3(bs))) * c.w, c.w);
        }
    }
    if has_rim {
        // Inside the shape where the way toward the light leaves it.
        let half = sample_image(prim, uv + rim_dir * 0.5).w;
        let full = sample_image(prim, uv + rim_dir).w;
        let m = c.w * (1.0 - 0.5 * (half + full)) * rim_col.w;
        c = vec4<f32>(c.xyz + (rim_col.xyz * c.w - c.xyz) * m, c.w);
    }
    let a = c.w;
    if a <= 0.0 { return c; }
    var rgb = c.xyz / a;
    i = start;
    while i < end {
        let h = b_ops[i];
        if h.x < 20.0 || h.x >= 30.0 {
            rgb = apply_color(i, rgb, l, size);
        }
        i += u32(h.y);
    }
    rgb = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(rgb * a, a);
}

// ------------------------------------------------------------------ meshes
// Mirrors mesh3d.rs: nearest triangle at 8 samples, each distinct winner
// shaded once at the centroid of its samples (GGX, clear coat, fresnel,
// procedural environment, linear light encoded to sRGB).

const SAMPLE_X = array<f32, 8>(1.0, -1.0, 5.0, -3.0, -5.0, -7.0, 3.0, 7.0);
const SAMPLE_Y = array<f32, 8>(-3.0, 3.0, 1.0, -5.0, 5.0, -1.0, 7.0, -7.0);
const NO_TRI: u32 = 0xffffffffu;

// Environment image (envmap.rs): where world direction d falls on it.
fn env_uv(lb: u32, d: vec3<f32>) -> vec2<f32> {
    let phi = atan2(d.x, d.z) + b_mesh[lb + 4u].w;
    return vec2<f32>(fract(0.5 + phi / (2.0 * PI)), acos(clamp(-d.y, -1.0, 1.0)) / PI);
}

// Bilinear texel of a w × h equirect level at `at` (u wraps).
fn env_tex(at: u32, w: u32, h: u32, uv: vec2<f32>) -> vec3<f32> {
    let x = uv.x * f32(w) - 0.5;
    let y = clamp(uv.y * f32(h) - 0.5, 0.0, f32(h - 1u));
    let xf = floor(x);
    let fx = x - xf;
    let y0 = u32(floor(y));
    let y1 = min(y0 + 1u, h - 1u);
    let fy = y - floor(y);
    let x0 = u32(i32(xf) + i32(w)) % w;
    let x1 = (x0 + 1u) % w;
    let a = mix(b_mesh[at + y0 * w + x0].xyz, b_mesh[at + y0 * w + x1].xyz, fx);
    let b = mix(b_mesh[at + y1 * w + x0].xyz, b_mesh[at + y1 * w + x1].xyz, fx);
    return mix(a, b, fy);
}

// The image's radiance toward d, blurred for roughness r (between levels).
fn env_image(lb: u32, d: vec3<f32>, r: f32) -> vec3<f32> {
    let e = u32(i32(lb) + bitcast<i32>(b_mesh[lb + 5u].w));
    let uv = env_uv(lb, d);
    let n = u32(b_mesh[e].x);
    var k = 0u;
    for (var i = 1u; i + 1u < n; i++) {
        if b_mesh[e + 1u + i].w <= r { k = i; }
    }
    let la = b_mesh[e + 1u + k];
    let lb2 = b_mesh[e + 1u + min(k + 1u, n - 1u)];
    let a = env_tex(e + u32(la.x), u32(la.y), u32(la.z), uv);
    let b = env_tex(e + u32(lb2.x), u32(lb2.y), u32(lb2.z), uv);
    let t = clamp((r - la.w) / max(lb2.w - la.w, 1e-4), 0.0, 1.0);
    return mix(a, b, t) * b_mesh[lb].w;
}

// The image's light on a matte surface facing n (irradiance / π).
fn env_image_diffuse(lb: u32, n: vec3<f32>) -> vec3<f32> {
    let e = u32(i32(lb) + bitcast<i32>(b_mesh[lb + 5u].w));
    let d = b_mesh[e];
    return env_tex(e + u32(d.y), u32(d.z), u32(d.w), env_uv(lb, n)) * b_mesh[lb].w;
}

fn env_light(lb: u32, d: vec3<f32>, r: f32) -> vec3<f32> {
    if b_mesh[lb].z > 0.5 { return env_image(lb, d, r); }
    let up = -d.y;
    let sky = b_mesh[lb + 4u].xyz;
    let horizon = b_mesh[lb + 5u].xyz;
    let ground = b_mesh[lb + 6u].xyz;
    var c: vec3<f32>;
    if up >= 0.0 {
        c = mix(horizon, sky, smoothstep(0.0, 0.6 + r, up));
    } else {
        c = mix(horizon, ground, smoothstep(0.0, 0.2 + r, -up));
    }
    let lights = u32(b_mesh[lb].x);
    let lobes = u32(b_mesh[lb].y);
    let first = lb + 7u + lights * LROWS;
    for (var i = 0u; i < lobes; i++) {
        let l = b_mesh[first + i * 2u];
        let s2 = l.w * l.w;
        let w2 = s2 + r * r * 1.2;
        let k = exp((dot(d, l.xyz) - 1.0) / w2) * s2 / w2;
        c = c + b_mesh[first + i * 2u + 1u].xyz * k;
    }
    return c;
}

// What a matte surface facing world direction n gets from the
// environment (irradiance / π): the sky/horizon/ground blurred, and each
// lobe (a spherical Gaussian) by Hill's fitted cosine convolution, so
// small bright lobes (the sun) light as much as they do traced.
fn env_diffuse(lb: u32, n: vec3<f32>) -> vec3<f32> {
    if b_mesh[lb].z > 0.5 { return env_image_diffuse(lb, n); }
    return env_even(lb, n) + env_lobes_diffuse(lb, n);
}

// Of `env_diffuse` without an image: the sky, horizon and ground.
fn env_even(lb: u32, n: vec3<f32>) -> vec3<f32> {
    let up = -n.y;
    let sky = b_mesh[lb + 4u].xyz;
    let horizon = b_mesh[lb + 5u].xyz;
    let ground = b_mesh[lb + 6u].xyz;
    if up >= 0.0 { return mix(horizon, sky, smoothstep(0.0, 1.6, up)); }
    return mix(horizon, ground, smoothstep(0.0, 1.2, -up));
}

// And the lobes.
fn env_lobes_diffuse(lb: u32, n: vec3<f32>) -> vec3<f32> {
    var c = vec3<f32>(0.0);
    let lights = u32(b_mesh[lb].x);
    let lobes = u32(b_mesh[lb].y);
    let first = lb + 7u + lights * LROWS;
    for (var i = 0u; i < lobes; i++) {
        let l = b_mesh[first + i * 2u];
        let lam = 1.0 / max(l.w * l.w, 1e-6);
        let mu = dot(n, l.xyz);
        let eml = exp(-lam);
        let em2l = eml * eml;
        let rl = 1.0 / lam;
        let scale = 1.0 + 2.0 * em2l - rl;
        let bias = (eml - em2l) * rl - em2l;
        let x = sqrt(max(1.0 - scale, 0.0));
        let x0 = 0.36 * mu;
        let x1 = x / (4.0 * 0.36);
        let nn = x0 + x1;
        var y = clamp(mu, 0.0, 1.0);
        if abs(x0) <= x1 { y = nn * nn / max(x, 1e-6); }
        let e = max(scale * y + bias, 0.0);
        c = c + b_mesh[first + i * 2u + 1u].xyz * (e * 2.0 * rl * (1.0 - em2l));
    }
    return c;
}

// ------------------------------------------------------------ surface detail
// Seeded noise (noise.rs, exactly): PCG lattice hash, quintic value noise,
// fbm octaves, cellular F1.

fn n_pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn n_hash(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let h = n_pcg((bitcast<u32>(x) * 73856093u) ^ (bitcast<u32>(y) * 19349663u) ^ (bitcast<u32>(z) * 83492791u) ^ n_pcg(seed));
    return f32(h >> 8u) / 16777216.0;
}

fn n_fade(t: f32) -> f32 {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

fn n_value(q: vec3<f32>, seed: u32) -> f32 {
    let f = floor(q);
    let x = i32(f.x);
    let y = i32(f.y);
    let z = i32(f.z);
    let tx = n_fade(q.x - f.x);
    let ty = n_fade(q.y - f.y);
    let tz = n_fade(q.z - f.z);
    let a = mix(mix(n_hash(x, y, z, seed), n_hash(x + 1, y, z, seed), tx), mix(n_hash(x, y + 1, z, seed), n_hash(x + 1, y + 1, z, seed), tx), ty);
    let b = mix(mix(n_hash(x, y, z + 1, seed), n_hash(x + 1, y, z + 1, seed), tx), mix(n_hash(x, y + 1, z + 1, seed), n_hash(x + 1, y + 1, z + 1, seed), tx), ty);
    return mix(a, b, tz);
}

fn n_fbm(q: vec3<f32>, octaves: u32, seed: u32) -> f32 {
    var sum = 0.0;
    var amp = 1.0;
    var total = 0.0;
    var f = 1.0;
    for (var o = 0u; o < clamp(octaves, 1u, 8u); o++) {
        sum += amp * n_value(q * f, seed + o * 1013u);
        total += amp;
        amp *= 0.5;
        f *= 2.0;
    }
    return sum / total;
}

fn n_cellular(q: vec3<f32>, seed: u32) -> f32 {
    let f = floor(q);
    var best = 4.0;
    for (var dz = -1; dz <= 1; dz++) {
        for (var dy = -1; dy <= 1; dy++) {
            for (var dx = -1; dx <= 1; dx++) {
                let x = i32(f.x) + dx;
                let y = i32(f.y) + dy;
                let z = i32(f.z) + dz;
                let p = vec3<f32>(f32(x) + n_hash(x, y, z, seed), f32(y) + n_hash(x, y, z, seed ^ 0x9e37u), f32(z) + n_hash(x, y, z, seed ^ 0x7f4au));
                let d = p - q;
                best = min(best, dot(d, d));
            }
        }
    }
    return min(sqrt(best), 1.0);
}

// kind: 1 value, 2 fbm, 3 cellular (material row 9.x).
fn n_sample(kind: u32, q: vec3<f32>, octaves: u32, seed: u32) -> f32 {
    if kind == 1u { return n_value(q, seed); }
    if kind == 3u { return n_cellular(q, seed); }
    return n_fbm(q, octaves, seed);
}

// An image map texel (wrapping: maps tile), bilinear, level 0. Raw
// values (premultiplied sRGB for colour, data for normal and bump maps).
fn map_texel(r: vec4<f32>, x: i32, y: i32) -> vec4<f32> {
    let w = i32(bitcast<u32>(r.y));
    let h = i32(bitcast<u32>(r.z));
    let xx = ((x % w) + w) % w;
    let yy = ((y % h) + h) % h;
    return unpack(b_images[bitcast<u32>(r.x) + u32(yy * w + xx)]);
}

fn map_sample(r: vec4<f32>, t: vec2<f32>) -> vec4<f32> {
    let s = t * vec2<f32>(f32(bitcast<u32>(r.y)), f32(bitcast<u32>(r.z))) - vec2<f32>(0.5);
    let f = floor(s);
    let fx = s.x - f.x;
    let fy = s.y - f.y;
    let x = i32(f.x);
    let y = i32(f.y);
    return mix(mix(map_texel(r, x, y), map_texel(r, x + 1, y), fx), mix(map_texel(r, x, y + 1), map_texel(r, x + 1, y + 1), fx), fy);
}

fn map_height(r: vec4<f32>, t: vec2<f32>) -> f32 {
    let c = map_sample(r, t);
    return dot(c.xyz, vec3<f32>(0.2126, 0.7152, 0.0722));
}

struct Detail {
    base: vec3<f32>,
    rough: f32,
    n: vec3<f32>,
    rough_mul: f32,  // roughness map (green)
    metal_mul: f32,  // metallic map (blue)
    emit: vec3<f32>, // emissive map (multiplies the emission)
}

// A material's surface detail at barycentric b of a triangle (camera-space
// positions pos, noise-space positions nps, UVs uvs), shading normal n:
// its colour, roughness change and bent normal.
fn surface_detail(row: u32, pos: array<vec3<f32>, 3>, nps: array<vec3<f32>, 3>, uvs_in: array<vec2<f32>, 3>, b: vec3<f32>, n_in: vec3<f32>, base_in: vec3<f32>) -> Detail {
    var d: Detail;
    d.base = base_in;
    d.rough = 0.0;
    d.n = n_in;
    d.rough_mul = 1.0;
    d.metal_mul = 1.0;
    d.emit = vec3<f32>(1.0);
    let r9 = b_mesh[row + 9u];
    let r12 = b_mesh[row + 12u];
    let r13 = b_mesh[row + 13u];
    let r14 = b_mesh[row + 14u];
    let r25 = b_mesh[row + 25u];
    let r26 = b_mesh[row + 26u];
    let r29 = b_mesh[row + 29u];
    let pbr_maps = r25.w > 0.5 || r26.w > 0.5 || r29.w > 0.5;
    if r9.x < 0.5 && r12.w < 0.5 && r13.w < 0.5 && r14.w == 0.0 && !pbr_maps { return d; }
    let e1 = pos[1] - pos[0];
    let e2 = pos[2] - pos[0];
    var n = n_in;
    if r12.w > 0.5 || r13.w > 0.5 || r14.w != 0.0 || pbr_maps {
        // UVs: across a wrap seam, bring the corners together; then tile,
        // offset and turn (about the middle).
        var uvs = uvs_in;
        let wraps = u32(b_mesh[row + 16u].y);
        for (var k = 1u; k < 3u; k++) {
            if (wraps & 1u) != 0u {
                if uvs[k].x - uvs[0].x > 0.5 { uvs[k].x -= 1.0; }
                if uvs[k].x - uvs[0].x < -0.5 { uvs[k].x += 1.0; }
            }
            if (wraps & 2u) != 0u {
                if uvs[k].y - uvs[0].y > 0.5 { uvs[k].y -= 1.0; }
                if uvs[k].y - uvs[0].y < -0.5 { uvs[k].y += 1.0; }
            }
        }
        let r15 = b_mesh[row + 15u];
        let ang = b_mesh[row + 16u].x;
        let cs = cos(ang);
        let sn = sin(ang);
        for (var k = 0u; k < 3u; k++) {
            let c = uvs[k] - vec2<f32>(0.5);
            uvs[k] = vec2<f32>(c.x * cs - c.y * sn, c.x * sn + c.y * cs) * r15.xy + vec2<f32>(0.5) + r15.zw;
        }
        let t = uvs[0] * b.x + uvs[1] * b.y + uvs[2] * b.z;
        // How the surface runs along u and v.
        let d1 = uvs[1] - uvs[0];
        let d2 = uvs[2] - uvs[0];
        let det = d1.x * d2.y - d2.x * d1.y;
        var dpdu = vec3<f32>(0.0);
        var dpdv = vec3<f32>(0.0);
        if abs(det) > 1e-12 {
            dpdu = (e1 * d2.y - e2 * d1.y) / det;
            dpdv = (e2 * d1.x - e1 * d2.x) / det;
        }
        if r12.w > 0.5 {
            let c = map_sample(r12, t);
            var straight = vec3<f32>(0.0);
            if c.w > 0.0 { straight = c.xyz / c.w; }
            d.base = d.base * vec3<f32>(srgb_decode(straight.x), srgb_decode(straight.y), srgb_decode(straight.z));
        }
        // Linear data, as glTF packs it: roughness in green, metallic in blue.
        if r25.w > 0.5 {
            let c = map_sample(r25, t);
            if c.w > 0.0 { d.rough_mul = c.y / c.w; }
        }
        if r26.w > 0.5 {
            let c = map_sample(r26, t);
            if c.w > 0.0 { d.metal_mul = c.z / c.w; }
        }
        if r29.w > 0.5 {
            let c = map_sample(r29, t);
            d.emit = vec3<f32>(0.0);
            if c.w > 0.0 { d.emit = vec3<f32>(srgb_decode(c.x / c.w), srgb_decode(c.y / c.w), srgb_decode(c.z / c.w)); }
        }
        let lu = length(dpdu);
        let lv = length(dpdv);
        if lu > 1e-9 && lv > 1e-9 {
            let tu = normalize(dpdu - n * dot(n, dpdu));
            let tv = normalize(dpdv - n * dot(n, dpdv) - tu * dot(tu, dpdv));
            if r13.w > 0.5 {
                // Tangent space, green up (against v, which runs down the image).
                let m = map_sample(r13, t).xyz * 2.0 - vec3<f32>(1.0);
                n = normalize(tu * m.x - tv * m.y + n * max(m.z, 0.05));
            }
            if r14.w != 0.0 {
                let su = 1.0 / f32(bitcast<u32>(r14.y));
                let sv = 1.0 / f32(bitcast<u32>(r14.z));
                let dhdu = (map_height(r14, t + vec2<f32>(su, 0.0)) - map_height(r14, t - vec2<f32>(su, 0.0))) / (2.0 * su);
                let dhdv = (map_height(r14, t + vec2<f32>(0.0, sv)) - map_height(r14, t - vec2<f32>(0.0, sv))) / (2.0 * sv);
                n = normalize(n - r14.w * (tu * (dhdu / lu) + tv * (dhdv / lv)));
            }
        }
    }
    if r9.x > 0.5 {
        let kind = u32(r9.x + 0.5);
        let inv = r9.y;
        let octaves = u32(r9.z);
        let seed = bitcast<u32>(r9.w);
        let q = (nps[0] * b.x + nps[1] * b.y + nps[2] * b.z + b_mesh[row + 17u].xyz) * inv;
        let v = n_sample(kind, q, octaves, seed);
        let r10 = b_mesh[row + 10u];
        let r11 = b_mesh[row + 11u];
        d.base = mix(d.base, r10.xyz, r10.w * v);
        d.rough = r11.x * (2.0 * v - 1.0);
        if r11.y != 0.0 {
            // Bump: the noise's slope along the surface (two directions in
            // the triangle, carried into noise space by its Jacobian).
            let f1 = nps[1] - nps[0];
            let f2 = nps[2] - nps[0];
            let g11 = dot(e1, e1);
            let g12 = dot(e1, e2);
            let g22 = dot(e2, e2);
            let gd = g11 * g22 - g12 * g12;
            if abs(gd) > 1e-12 {
                let t1 = normalize(e1 - n_in * dot(n_in, e1));
                let t2 = cross(n_in, t1);
                let h = 0.15 / max(inv, 1e-6);
                var grad = vec3<f32>(0.0);
                for (var k = 0u; k < 2u; k++) {
                    var tk = t1;
                    if k == 1u { tk = t2; }
                    let c1 = dot(e1, tk);
                    let c2 = dot(e2, tk);
                    let a = (c1 * g22 - c2 * g12) / gd;
                    let bb = (c2 * g11 - c1 * g12) / gd;
                    let step = (f1 * a + f2 * bb) * (h * inv);
                    let dv = (n_sample(kind, q + step, octaves, seed) - v) / h;
                    grad += tk * dv;
                }
                n = normalize(n - r11.y * grad);
            }
        }
    }
    d.n = n;
    return d;
}

// Where the view ray through p enters and leaves the volume's box (or the
// ellipsoid in it), as distances from the eye (enter > leave: missed):
// camera space → the mesh's centred box (rows 21..23), half extents (row
// 24); a box exactly, other shapes as the ellipsoid in their box.
fn volume_span(row: u32, p: vec3<f32>) -> vec2<f32> {
    let d = normalize(p);
    let r0 = b_mesh[row + 21u];
    let r1 = b_mesh[row + 22u];
    let r2 = b_mesh[row + 23u];
    let h = max(b_mesh[row + 24u].xyz, vec3<f32>(1e-3));
    let o = vec3<f32>(r0.w, r1.w, r2.w);
    let dd = vec3<f32>(dot(r0.xyz, d), dot(r1.xyz, d), dot(r2.xyz, d));
    if b_mesh[row + 18u].z < 0.5 {
        let inv = vec3<f32>(1.0) / select(dd, vec3<f32>(1e-9), abs(dd) < vec3<f32>(1e-9));
        let t1 = (-h - o) * inv;
        let t2 = (h - o) * inv;
        let tn = min(t1, t2);
        let tf = max(t1, t2);
        let t0 = max(max(tn.x, tn.y), tn.z);
        let t3 = min(min(tf.x, tf.y), tf.z);
        return vec2<f32>(t0, t3);
    }
    let os = o / h;
    let ds = dd / h;
    let a = dot(ds, ds);
    let b = dot(os, ds);
    let c = dot(os, os) - 1.0;
    let disc = b * b - a * c;
    if disc <= 0.0 || a <= 0.0 { return vec2<f32>(1.0, 0.0); }
    let sq = sqrt(disc);
    return vec2<f32>((-b - sq) / a, (-b + sq) / a);
}


// A density grid's value at uvw (0..1 across the box; mirrors mesh3d.rs):
// trilinear, between two of its tiled z slices.
fn grid_density(row: u32, uvw: vec3<f32>) -> f32 {
    let r31 = b_mesh[row + 31u];
    if r31.w < 0.5 { return 0.0; }
    let n = b_mesh[row + 32u];
    let x = clamp(uvw.x * n.x - 0.5, 0.0, n.x - 1.0);
    let y = clamp(uvw.y * n.y - 0.5, 0.0, n.y - 1.0);
    let z = clamp(uvw.z * n.z - 0.5, 0.0, n.z - 1.0);
    let z0 = floor(z);
    let z1 = min(z0 + 1.0, n.z - 1.0);
    return mix(grid_slice(r31, n, z0, x, y), grid_slice(r31, n, z1, x, y), z - z0);
}

// Slice k of a grid image (n: cells x, y, z, tiles per row), bilinear
// inside its tile.
fn grid_slice(r31: vec4<f32>, n: vec4<f32>, k: f32, x: f32, y: f32) -> f32 {
    let ox = i32((k % n.w) * n.x);
    let oy = i32(floor(k / n.w) * n.y);
    let x0 = floor(x);
    let y0 = floor(y);
    let x1 = min(x0 + 1.0, n.x - 1.0);
    let y1 = min(y0 + 1.0, n.y - 1.0);
    let a = mix(map_texel(r31, ox + i32(x0), oy + i32(y0)).x, map_texel(r31, ox + i32(x1), oy + i32(y0)).x, x - x0);
    let b = mix(map_texel(r31, ox + i32(x0), oy + i32(y1)).x, map_texel(r31, ox + i32(x1), oy + i32(y1)).x, x - x0);
    return mix(a, b, y - y0);
}
// A volume's density at camera-space p, as a share of its sigma (mirrors
// `volume_density` in mesh3d.rs and pt.wgsl): 1 for an even medium; with
// noise, the noise above 1 − coverage, faded over `softness` and toward the
// container's edge (its outer 35%), so the mesh's shape never shows.
fn volume_density(row: u32, p: vec3<f32>) -> f32 {
    let r30 = b_mesh[row + 30u];
    if r30.z < 0.5 { return 1.0; }
    let r0 = b_mesh[row + 21u];
    let r1 = b_mesh[row + 22u];
    let r2 = b_mesh[row + 23u];
    let q = vec3<f32>(dot(r0.xyz, p) + r0.w, dot(r1.xyz, p) + r1.w, dot(r2.xyz, p) + r2.w);
    let s = q / max(b_mesh[row + 24u].xyz, vec3<f32>(1e-3));
    if r30.z > 1.5 {
        let uvw = s * 0.5 + vec3<f32>(0.5);
        if any(uvw < vec3<f32>(0.0)) || any(uvw > vec3<f32>(1.0)) { return 0.0; }
        return grid_density(row, uvw);
    }
    var e = length(s);
    if b_mesh[row + 18u].z < 0.5 { e = max(max(abs(s.x), abs(s.y)), abs(s.z)); }
    let fall = clamp((1.0 - e) / 0.35, 0.0, 1.0);
    if fall <= 0.0 { return 0.0; }
    let r9 = b_mesh[row + 9u];
    let at = (q + b_mesh[row + 17u].xyz) * r9.y;
    let n = n_sample(u32(r9.x + 0.5), at, u32(r9.z), bitcast<u32>(r9.w));
    return shaped_density(row, s, at, n, fall);
}

// A noise volume's density from its noise n at noise-space point `at`,
// box position s (-1..1) and edge fade (mirrors mesh3d.rs). Cumulus (row
// 33.w = 1): round billows from cellular noise twice the noise's size
// over the noise, a flat base at 18% of the height, a rounded top, and
// coverage that erodes faster with height (cauliflower heads).
fn shaped_density(row: u32, s: vec3<f32>, at: vec3<f32>, n: f32, fall: f32) -> f32 {
    let r30 = b_mesh[row + 30u];
    let r33 = b_mesh[row + 33u];
    if r33.w < 0.5 { return clamp((n * fall - (1.0 - r30.x)) / max(r30.y, 1e-3), 0.0, 1.0); }
    let t = clamp(dot(s, r33.xyz) * 0.5 + 0.5, 0.0, 1.0);
    let profile = smoothstep(0.18, 0.24, t) * (1.0 - smoothstep(0.6, 1.0, t));
    let billow = 1.0 - n_cellular(at * 0.5, bitcast<u32>(b_mesh[row + 9u].w) ^ 0x5bd1u);
    let v = (0.6 * billow + 0.4 * n) * fall * profile;
    return clamp((v - (1.0 - r30.x) - 0.25 * t) / max(r30.y, 1e-3), 0.0, 1.0);
}

fn hg_phase(g: f32, c: f32) -> f32 {
    let k = 1.0 + g * g - 2.0 * g * c;
    return (1.0 - g * g) / (4.0 * PI * max(k * sqrt(max(k, 0.0)), 1e-6));
}

// A volume's front face at p: the light it scatters toward the camera and
// gives off over its chord, and how much it covers (1 − transmittance).
fn volume_shade(row: u32, lb: u32, p: vec3<f32>, opacity: f32, occ: f32, sky: f32) -> vec4<f32> {
    let span = volume_span(row, p);
    let end = min(span.y, volume_stop(p, occ));
    if b_mesh[row + 30u].z > 0.5 { return volume_march(row, lb, p, opacity, vec2<f32>(span.x, end), sky); }
    let v18 = b_mesh[row + 18u];
    let chord = max(end - max(span.x, 0.0), 0.0);
    let a = (1.0 - exp(-v18.x * chord)) * opacity;
    if a <= 0.0 { return vec4<f32>(0.0); }
    let d = normalize(p);
    let straight = b_mesh[row + 19u].xyz * volume_lights(row, lb, p, d, 0.0, sky) + b_mesh[row + 20u].xyz;
    let t = tone_map(lb, straight);
    return vec4<f32>(encode(t.x) * a, encode(t.y) * a, encode(t.z) * a, a);
}

// A noise volume in the preview (mirrors mesh3d.rs): 16 steps through it
// along the view ray, each lit with one density tap toward every light for
// its self-shadow. The path tracer walks it exactly.
fn volume_march(row: u32, lb: u32, p: vec3<f32>, opacity: f32, span: vec2<f32>, sky: f32) -> vec4<f32> {
    let t0 = max(span.x, 0.0);
    if span.y <= t0 { return vec4<f32>(0.0); }
    let sigma = b_mesh[row + 18u].x;
    let d = normalize(p);
    // The tap reaches a quarter of the container's mean half size.
    let h = b_mesh[row + 24u].xyz;
    let k = (length(b_mesh[row + 21u].xyz) + length(b_mesh[row + 22u].xyz) + length(b_mesh[row + 23u].xyz)) / 3.0;
    let reach = 0.25 * (h.x + h.y + h.z) / 3.0 / max(k, 1e-6);
    let dt = (span.y - t0) / 16.0;
    var tr = 1.0;
    var lit = vec3<f32>(0.0);
    for (var i = 0u; i < 16u; i++) {
        let q = d * (t0 + (f32(i) + 0.5) * dt);
        let rho = volume_density(row, q);
        if rho <= 0.0 { continue; }
        let a = 1.0 - exp(-sigma * rho * dt);
        lit += tr * a * (b_mesh[row + 19u].xyz * volume_lights(row, lb, q, d, reach, sky) + b_mesh[row + 20u].xyz);
        tr *= 1.0 - a;
    }
    let cover = 1.0 - tr;
    let a = cover * opacity;
    if a <= 0.0 { return vec4<f32>(0.0); }
    let t = tone_map(lb, lit / cover);
    return vec4<f32>(encode(t.x) * a, encode(t.y) * a, encode(t.z) * a, a);
}

// How far along the view ray through p the surface behind lies (occ: its
// 1 / camera z; 0: none, never).
fn volume_stop(p: vec3<f32>, occ: f32) -> f32 {
    let d = normalize(p);
    if occ <= 0.0 || d.z <= 1e-6 { return 1e30; }
    return 1.0 / (occ * d.z);
}

// Light scattered toward the eye at p inside a volume (travelling along
// d): every light by its phase, and the environment evenly. With reach > 0
// (noise volumes) each light is dimmed by the medium one tap toward it,
// and light scattered many times is estimated in three octaves, each
// shadowed half as much with half the anisotropy (Wrenninge): the bright,
// soft look of clouds that the path tracer gets by walking. `sky`: how
// much of the sky the volume has there (sky visibility; 1 without): the
// ambient lights and the environment come by that much.
fn volume_lights(row: u32, lb: u32, p: vec3<f32>, d: vec3<f32>, reach: f32, sky: f32) -> vec3<f32> {
    let v18 = b_mesh[row + 18u];
    var sc = vec3<f32>(0.0);
    let lights = u32(b_mesh[lb].x);
    for (var i = 0u; i < lights; i++) {
        let row_l = b_mesh[lb + 7u + i * LROWS];
        var col = b_mesh[lb + 7u + i * LROWS + 1u].xyz;
        let kind = u32(row_l.w);
        if kind == 2u { sc += col * sky; continue; }
        var l = row_l.xyz;
        if kind == 1u || kind == 3u {
            let dl = row_l.xyz - p;
            let dist = sqrt(dot(dl, dl));
            l = dl / max(dist, 1e-20);
            col = col * range_window(dist, b_mesh[lb + 7u + i * LROWS + 2u].x);
            if kind == 3u {
                let area = max(b_mesh[lb + 7u + i * LROWS + 4u].w, 1.0);
                col = col * (1e6 / (dist * dist + area / PI));
            }
        }
        if reach > 0.0 {
            // Two taps toward the light: shaded sides go deep enough for the
            // sky's colour to show.
            let tau = v18.x * (volume_density(row, p + l * (0.5 * reach)) + volume_density(row, p + l * (1.5 * reach))) * reach;
            var ms = 0.0;
            var k = 1.0;
            for (var o = 0u; o < 3u; o++) {
                ms += k * exp(-tau * k) * hg_phase(v18.y * k, dot(l, d));
                k *= 0.5;
            }
            sc += col * (PI * ms);
            continue;
        }
        sc += col * (PI * hg_phase(v18.y, dot(l, d)));
    }
    // The environment, evenly (its mean light from above and below).
    sc += (env_diffuse(lb, vec3<f32>(0.0, -1.0, 0.0)) + env_diffuse(lb, vec3<f32>(0.0, 1.0, 0.0))) * (0.5 * sky);
    return sc;
}

const SHADOW_TAP_X = array<f32, 8>(-0.613, 0.170, -0.299, 0.645, -0.651, 0.421, -0.084, 0.874);
const SHADOW_TAP_Y = array<f32, 8>(0.617, -0.040, -0.792, 0.493, -0.075, -0.718, 0.290, -0.130);
const NO_SURFACE: f32 = -1.0e30;

fn shadow_lit(s: f32, c: f32, bias: f32, point: bool) -> f32 {
    if s <= NO_SURFACE * 0.5 { return 1.0; }
    var lit: bool;
    if point { lit = s <= 0.0 || 1.0 / s >= c * (1.0 - bias); } else { lit = s <= c + bias; }
    if lit { return 1.0; }
    return 0.0;
}

// Shadow maps the GPU draws (gpu.rs, from the mesh pool): pages of one
// depth atlas. Depth 0 is no surface; a point map's depth is closeness
// (1 / distance along its axis), a directional map's is closeness from
// `near` over `range`.
var t_shadow: texture_depth_2d;

// What `shadow_texel` needs of a map: where its texels are and how to
// read them.
struct ShadowTexels {
    base: u32,
    size: i32,
    point: bool,
    // Drawn by the GPU: its page's corner in the atlas, and a directional
    // map's closeness at depth 0 and over depth 1.
    gpu: bool,
    at: vec2<i32>,
    near: f32,
    range: f32,
}

fn shadow_texel(m: ShadowTexels, i: i32, j: i32, c: f32, bias: f32) -> f32 {
    if i < 0 || j < 0 || i >= m.size || j >= m.size { return 1.0; }
    var s: f32;
    if m.gpu {
        let d = textureLoad(t_shadow, m.at + vec2<i32>(i, j), 0);
        if m.point {
            s = d;
        } else {
            s = NO_SURFACE;
            if d > 0.0 { s = m.near + d * m.range; }
        }
    } else {
        let k = u32(j * m.size + i);
        s = b_mesh[m.base + 6u + k / 4u][k % 4u];
    }
    return shadow_lit(s, c, bias, m.point);
}

// Mirrors `shadow` in mesh3d.rs.
fn shadow(base: u32, p: vec3<f32>, n_in: vec3<f32>) -> f32 {
    let h0 = b_mesh[base];
    let h1 = b_mesh[base + 1u];
    let u = b_mesh[base + 2u];
    let v = b_mesh[base + 3u];
    let a = b_mesh[base + 4u];
    let pos = b_mesh[base + 5u];
    // Kinds: 0 directional, 1 point; 2 and 3 the same, drawn by the GPU.
    let kind = u32(h0.x);
    let point = (kind & 1u) == 1u;
    let size = i32(h0.y);
    var texels: ShadowTexels;
    texels.base = base;
    texels.size = size;
    texels.point = point;
    texels.gpu = kind >= 2u;
    if texels.gpu {
        texels.at = vec2<i32>(b_mesh[base + 6u].xy);
        texels.near = v.w;
        texels.range = a.w;
    }
    var offset = u.w;
    if point { offset = offset * max(dot(p - pos.xyz, a.xyz), 1.0); }
    var tw = a.xyz;
    if point { tw = pos.xyz - p; }
    let toward = tw / max(sqrt(dot(tw, tw)), 1e-20);
    var n = n_in;
    if dot(n, toward) < 0.0 { n = -n; }
    let po = p + n * offset;
    let cs = max(dot(n, toward), 0.05);
    let slope = min(sqrt(max(1.0 - cs * cs, 0.0)) / cs, 4.0);
    let bias = h1.z + u.w * h1.w * slope;
    var tu: f32;
    var tv: f32;
    var c: f32;
    if point {
        let q = po - pos.xyz;
        let z = dot(q, a.xyz);
        if z < 1.0 { return 1.0; }
        tu = dot(q, u.xyz) / z;
        tv = dot(q, v.xyz) / z;
        c = z;
    } else {
        tu = dot(po, u.xyz);
        tv = dot(po, v.xyz);
        c = dot(po, a.xyz);
    }
    let x = (tu - h0.z) * h1.x - 0.5;
    let y = (tv - h0.w) * h1.y - 0.5;
    var sum = 0.0;
    for (var t = 0u; t < 8u; t++) {
        let sx = x + SHADOW_TAP_X[t] * h1.w;
        let sy = y + SHADOW_TAP_Y[t] * h1.w;
        let fx = floor(sx);
        let fy = floor(sy);
        let ax = sx - fx;
        let ay = sy - fy;
        let i = i32(fx);
        let j = i32(fy);
        let t00 = shadow_texel(texels, i, j, c, bias);
        let t10 = shadow_texel(texels, i + 1, j, c, bias);
        let t01 = shadow_texel(texels, i, j + 1, c, bias);
        let t11 = shadow_texel(texels, i + 1, j + 1, c, bias);
        let top = t00 + (t10 - t00) * ax;
        let bottom = t01 + (t11 - t01) * ax;
        sum += top + (bottom - top) * ay;
    }
    return sum / 8.0;
}

// The shadow map linked from light i's colour row (0: none).
fn shadow_of(lb: u32, i: u32) -> i32 {
    return bitcast<i32>(b_mesh[lb + 7u + i * LROWS + 1u].w);
}

fn to_world(lb: u32, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(b_mesh[lb + 1u].xyz, v), dot(b_mesh[lb + 2u].xyz, v), dot(b_mesh[lb + 3u].xyz, v));
}

fn ggx(n_h: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = n_h * n_h * (a2 - 1.0) + 1.0;
    return a2 / max(PI * d * d, 1e-12);
}

fn smith(n_v: f32, n_l: f32, r: f32) -> f32 {
    let k = (r + 1.0) * (r + 1.0) / 8.0;
    return n_v / (n_v * (1.0 - k) + k) * (n_l / (n_l * (1.0 - k) + k));
}

fn env_brdf(r: f32, n_v: f32) -> vec2<f32> {
    let rr = r * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(rr.x * rr.x, exp2(-9.28 * n_v)) * rr.x + rr.y;
    return vec2<f32>(-1.04 * a004 + rr.z, 1.04 * a004 + rr.w);
}

// An area light (rows from `row`: [centre, 3], [colour], [range, ..],
// [u half extent, disc], [v half extent, area]) seen from p: the
// direction to its centre for diffuse, the point nearest the reflection
// ray for specular (Karis' representative point) with GGX alpha widened
// by its size, and the irradiance factor (radiance × solid angle).
struct AreaSample {
    ok: u32,
    l: vec3<f32>,
    ls: vec3<f32>,
    sa: f32,
    e: f32,
}

fn area_light(row: u32, p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, alpha: f32) -> AreaSample {
    var out: AreaSample;
    let c = b_mesh[row].xyz;
    let u = b_mesh[row + 3u];
    let w = b_mesh[row + 4u];
    let nl = normalize(cross(u.xyz, w.xyz));
    let area = max(w.w, 1.0);
    let dl = c - p;
    let d2 = max(dot(dl, dl), 1e-6);
    let dist = sqrt(d2);
    out.l = dl / dist;
    let cos_l = dot(-out.l, nl);
    // Behind the panel: nothing (unless the point is within its plane).
    if cos_l <= 0.0 && dot(p - c, nl) <= 0.0 { return out; }
    out.ok = 1u;
    // Irradiance facing it: radiance (1000² / area per unit intensity) ×
    // solid angle, kept finite up close.
    out.e = 1e6 * max(cos_l, 0.0) / (d2 + area / PI) * range_window(dist, b_mesh[row + 2u].x);
    let r = n * (2.0 * dot(n, v)) - v;
    let den = dot(r, nl);
    var q = c;
    if den < -1e-4 {
        let t = dot(c - p, nl) / den;
        if t > 0.0 { q = p + r * t; }
    }
    let rel = q - c;
    var x = dot(rel, u.xyz) / max(dot(u.xyz, u.xyz), 1e-6);
    var y = dot(rel, w.xyz) / max(dot(w.xyz, w.xyz), 1e-6);
    if u.w > 0.5 {
        let rr = sqrt(x * x + y * y);
        if rr > 1.0 { x = x / rr; y = y / rr; }
    } else {
        x = clamp(x, -1.0, 1.0);
        y = clamp(y, -1.0, 1.0);
    }
    let qs = c + u.xyz * x + w.xyz * y;
    out.ls = normalize(qs - p);
    out.sa = min(alpha + sqrt(area / PI) / (3.0 * dist), 1.0);
    return out;
}

// A point light's fade to its range (0: none): smooth, reaching zero there.
fn range_window(dist: f32, range: f32) -> f32 {
    if range <= 0.0 { return 1.0; }
    let x = dist / range;
    let w = clamp(1.0 - x * x * x * x, 0.0, 1.0);
    return w * w;
}

// A tangent perpendicular to n (any).
fn basis_t(n: vec3<f32>) -> vec3<f32> {
    var a = vec3<f32>(1.0, 0.0, 0.0);
    if abs(n.x) > 0.9 { a = vec3<f32>(0.0, 1.0, 0.0); }
    return normalize(cross(a, n));
}

// Anisotropic GGX: h in the (t, b, n) frame, roughness at along t, ab along b.
fn ggx_aniso(h_t: f32, h_b: f32, n_h: f32, at: f32, ab: f32) -> f32 {
    let x = h_t / at;
    let y = h_b / ab;
    let d = x * x + y * y + n_h * n_h;
    return 1.0 / max(PI * at * ab * d * d, 1e-12);
}

// Schlick with the F82 edge tint (Hoffman; Blender's metallic Fresnel):
// tint 1 is plain Schlick.
// f90: reflectance at grazing (1, less for surfaces that barely reflect).
fn fresnel_f82(f0: vec3<f32>, f82: vec3<f32>, f90: f32, mu: f32) -> vec3<f32> {
    let m = clamp(mu, 0.0, 1.0);
    let s = f0 + (vec3<f32>(f90) - f0) * pow5(1.0 - m);
    let sb = f0 + (vec3<f32>(f90) - f0) * 0.46266437;
    let a = sb * (vec3<f32>(1.0) - f82) / 0.0566527;
    let x = 1.0 - m;
    return max(s - a * (m * x * x * x * x * x * x), vec3<f32>(0.0));
}

// Sheen: Charlie distribution (alpha = roughness²) and Neubelt visibility.
fn charlie(n_h: f32, a: f32) -> f32 {
    let inv = 1.0 / a;
    let s2 = max(1.0 - n_h * n_h, 0.0078125);
    return (2.0 + inv) * pow(s2, inv * 0.5) / (2.0 * PI);
}

fn neubelt(n_v: f32, n_l: f32) -> f32 {
    return 1.0 / max(4.0 * (n_l + n_v - n_l * n_v), 1e-4);
}

// Directional albedo of the sheen lobe (precomputed: roughness 0.05..1 ×
// cos 0..1, 8 × 8), so the base under it loses what it reflects.
const SHEEN_E = array<f32, 64>(
    1.0000, 0.1364, 0.0009, 0.0000, 0.0000, 0.0000, 0.0000, 0.0000, 1.0000, 0.6862, 0.2519, 0.0837, 0.0229, 0.0044, 0.0004, 0.0000,
    1.0000, 0.6499, 0.3698, 0.2068, 0.1081, 0.0498, 0.0177, 0.0026, 0.8886, 0.5849, 0.3937, 0.2658, 0.1739, 0.1065, 0.0570, 0.0217,
    0.7538, 0.5358, 0.3933, 0.2921, 0.2137, 0.1504, 0.0981, 0.0545, 0.6738, 0.5014, 0.3874, 0.3044, 0.2377, 0.1814, 0.1323, 0.0885,
    0.6227, 0.4772, 0.3811, 0.3105, 0.2530, 0.2033, 0.1589, 0.1180, 0.5882, 0.4599, 0.3757, 0.3138, 0.2631, 0.2190, 0.1790, 0.1418);

fn sheen_albedo(n_v: f32, r: f32) -> f32 {
    let x = clamp(n_v, 0.0, 1.0) * 7.0;
    let y = clamp((r - 0.05) / 0.95, 0.0, 1.0) * 7.0;
    let x0 = min(u32(x), 6u);
    let y0 = min(u32(y), 6u);
    let fx = x - f32(x0);
    let fy = y - f32(y0);
    var e = SHEEN_E;
    let a = mix(e[y0 * 8u + x0], e[y0 * 8u + x0 + 1u], fx);
    let b = mix(e[(y0 + 1u) * 8u + x0], e[(y0 + 1u) * 8u + x0 + 1u], fx);
    return mix(a, b, fy);
}

// Lit colour → display: exposure, then the scene's curve (0 the standard
// shoulder, 1 Hable filmic, 2 AgX). The light block's rotation rows carry
// exposure (row 1 w) and the curve (row 2 w).
fn hable(v: f32) -> f32 {
    return ((v * (0.15 * v + 0.05) + 0.004) / (v * (0.15 * v + 0.5) + 0.06)) - 0.02 / 0.3;
}

fn agx(c: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(0.84247906, 0.04232824, 0.042375654, 0.0784336, 0.8784686, 0.0784336, 0.079223745, 0.07916613, 0.87914297);
    let outset = mat3x3<f32>(1.196879, -0.05289685, -0.052971635, -0.09802088, 1.1519031, -0.09804345, -0.09902974, -0.09896118, 1.1510737);
    let lo = -12.47393;
    let hi = 4.026069;
    var v = inset * c;
    v = (clamp(log2(max(v, vec3<f32>(1e-10))), vec3<f32>(lo), vec3<f32>(hi)) - vec3<f32>(lo)) / (hi - lo);
    let x2 = v * v;
    let x4 = x2 * x2;
    v = 15.5 * x4 * x2 - 40.14 * x4 * v + 31.96 * x4 - 6.868 * x2 * v + 0.4298 * x2 + 0.1191 * v - vec3<f32>(0.00232);
    return min(pow(max(outset * v, vec3<f32>(0.0)), vec3<f32>(2.2)), vec3<f32>(1.0));
}

fn tone_curve(x: vec3<f32>, kind: u32) -> vec3<f32> {
    if kind == 1u {
        let white = hable(11.2);
        return clamp(vec3<f32>(hable(max(x.x, 0.0) * 2.0), hable(max(x.y, 0.0) * 2.0), hable(max(x.z, 0.0) * 2.0)) / white, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if kind == 2u { return agx(x); }
    return vec3<f32>(shoulder(x.x), shoulder(x.y), shoulder(x.z));
}

fn tone_map(lb: u32, c: vec3<f32>) -> vec3<f32> {
    var e = b_mesh[lb + 1u].w;
    if e <= 0.0 { e = 1.0; }
    return tone_curve(c * e, u32(b_mesh[lb + 2u].w));
}

fn shoulder(x: f32) -> f32 {
    if x < 0.8 { return x; }
    return 0.8 + 0.2 * (1.0 - exp(-(x - 0.8) / 0.2));
}

fn encode(x_in: f32) -> f32 {
    let x = clamp(x_in, 0.0, 1.0);
    if x <= 0.0031308 { return x * 12.92; }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn pow5(x: f32) -> f32 {
    let x2 = x * x;
    return x2 * x2 * x;
}

// Edge function of a→b at q with the endpoints in a fixed order, so two
// triangles sharing an edge compute it identically (watertight).
fn edge_fn(a: vec2<f32>, b: vec2<f32>, q: vec2<f32>) -> f32 {
    if a.x < b.x || (a.x == b.x && a.y < b.y) {
        return (b.x - a.x) * (q.y - a.y) - (b.y - a.y) * (q.x - a.x);
    }
    return -((a.x - b.x) * (q.y - b.y) - (a.y - b.y) * (q.x - b.x));
}

fn owns(d: vec2<f32>) -> bool {
    return d.y > 0.0 || (d.y == 0.0 && d.x < 0.0);
}

struct Cover {
    e: vec3<f32>,
    inside: bool,
}

fn cover(r0: vec4<f32>, r1: vec4<f32>, q: vec2<f32>) -> Cover {
    var p = array<vec2<f32>, 3>(r0.xy, r0.zw, r1.xy);
    let sign = r1.z;
    var e = array<f32, 3>(0.0, 0.0, 0.0);
    var inside = true;
    for (var k = 0u; k < 3u; k++) {
        let a = p[(k + 1u) % 3u];
        let b = p[(k + 2u) % 3u];
        e[k] = edge_fn(a, b, q) * sign;
        if e[k] < 0.0 || (e[k] == 0.0 && !owns((b - a) * sign)) {
            inside = false;
        }
    }
    return Cover(vec3<f32>(e[0], e[1], e[2]), inside);
}

fn srgb_decode(x_in: f32) -> f32 {
    let x = clamp(x_in, 0.0, 1.0);
    if x <= 0.04045 { return x / 12.92; }
    return pow((x + 0.055) / 1.055, 2.4);
}

fn group_at(off: i32, w: i32, h: i32, x: i32, y: i32) -> vec4<f32> {
    return b_groups[u32(off + clamp(y, 0, h - 1) * w + clamp(x, 0, w - 1))];
}

// Mirrors `sample_group` in mesh3d.rs.
fn sample_group(prim: Prim, g: vec2<f32>) -> vec4<f32> {
    let off = i32(bitcast<u32>(prim.paint.x));
    let w = i32(bitcast<u32>(prim.paint.y));
    let h = i32(bitcast<u32>(prim.paint.z));
    let s = g - vec2<f32>(0.5);
    let x0 = floor(s.x);
    let y0 = floor(s.y);
    let fx = s.x - x0;
    let fy = s.y - y0;
    let xi = i32(x0);
    let yi = i32(y0);
    let a = group_at(off, w, h, xi, yi);
    let b = group_at(off, w, h, xi + 1, yi);
    let c = group_at(off, w, h, xi, yi + 1);
    let d = group_at(off, w, h, xi + 1, yi + 1);
    let top = a + (b - a) * fx;
    let bottom = c + (d - c) * fx;
    return top + (bottom - top) * fy;
}

const TIE: f32 = 2e-5;

// Mirrors `wire_distance` in mesh3d.rs.
fn wire_distance(r0: vec4<f32>, r1: vec4<f32>, e: vec3<f32>, mask: u32) -> f32 {
    var p = array<vec2<f32>, 3>(r0.xy, r0.zw, r1.xy);
    let ev = array<f32, 3>(e.x, e.y, e.z);
    var d = 3.4e38;
    for (var k = 0u; k < 3u; k++) {
        if (mask & (1u << k)) != 0u {
            let a = p[(k + 1u) % 3u];
            let b = p[(k + 2u) % 3u];
            let len = max(sqrt((b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y)), 1e-6);
            d = min(d, ev[k] / len);
        }
    }
    return d;
}

fn wire_stands(material: u32, r0: vec4<f32>, r1: vec4<f32>, tf: u32, q: vec2<f32>) -> bool {
    if b_mesh[material + 1u].w > 0.0 { return true; }
    let c = cover(r0, r1, q);
    return wire_distance(r0, r1, c.e, tf >> 2u) <= b_mesh[material + 3u].w * 0.5;
}

fn card_at(off: i32, w: i32, h: i32, x: i32, y: i32) -> vec4<f32> {
    if x < 0 || y < 0 || x >= w || y >= h { return vec4<f32>(0.0); }
    return b_groups[u32(off + y * w + x)];
}

// Rows per mesh material (mesh3d::MAT_ROWS).
const MAT_ROWS: u32 = 36u;
// Rows per light (mesh3d::LROWS).
const LROWS: u32 = 5u;
// Rows per vertex (mesh3d::VROWS).
const VROWS: u32 = 4u;
// Rows per mesh instance (mesh3d::IROWS) and per pooled vertex (PROWS).
const IROWS: u32 = 20u;
const PROWS: u32 = 2u;
// The camera's near plane (mesh3d::NEAR).
const MESH_NEAR: f32 = 1.0;

// A unit direction as two numbers (octahedral), and back.
fn oct_encode(n: vec3<f32>) -> vec2<f32> {
    let o = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    if n.z >= 0.0 { return o; }
    return (vec2<f32>(1.0) - abs(o.yx)) * vec2<f32>(select(-1.0, 1.0, o.x >= 0.0), select(-1.0, 1.0, o.y >= 0.0));
}
fn oct_decode(e: vec2<f32>) -> vec3<f32> {
    let z = 1.0 - abs(e.x) - abs(e.y);
    if z >= 0.0 { return normalize(vec3<f32>(e, z)); }
    let xy = (vec2<f32>(1.0) - abs(e.yx)) * vec2<f32>(select(-1.0, 1.0, e.x >= 0.0), select(-1.0, 1.0, e.y >= 0.0));
    return normalize(vec3<f32>(xy, z));
}

// How much of the sky the surface at target point q, camera point p, sees
// (`open.w`; below 0: not known, the whole sky as before), from where
// (`open.xyz`, camera space), the light that comes from the sky, horizon
// and ground through the open rays (not with an image) and back from what
// it sees instead (`back`), and what is open of the lobes (`lobes`): the
// list's sky visibility, which the path tracer's rays
// found at half the target's size (pt.wgsl `sky`; its group is named in
// the light block's two spare floats). Of the nine texels around q, those
// that show this surface, the nearer to q the more: a texel's surface is
// this one when p lies in its plane and it faces as the triangle does
// (`gn`, its true normal toward the camera). Depth alone would not tell:
// two surfaces at nearly one depth would mix (steps of a texel along the
// edge between them), and a floor seen at a glancing angle is at many
// depths. At an edge with none, the texel whose plane is nearest; but a
// see-through batch then has the whole sky as before (the texels behind
// it are of other things).
struct Sky { open: vec4<f32>, back: vec3<f32>, lobes: f32 }
fn sky_at(prim: Prim, lb: u32, q: vec2<f32>, p: vec3<f32>, gn: vec3<f32>) -> Sky {
    var none: Sky;
    none.open = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    let size = bitcast<u32>(b_mesh[lb + 6u].w);
    if size == 0u { return none; }
    let w = i32(size & 0xffffu);
    let h = i32((size >> 16u) & 0x7fffu);
    // (A see-through batch: only its own texels, see `Batch::set_sky`.)
    let own = (size >> 31u) != 0u;
    let off = i32(bitcast<u32>(prim.stroke.z) + bitcast<u32>(b_mesh[lb + 3u].w));
    let c = vec2<f32>(prim.fill.x + prim.fill.z * q.x, prim.fill.y + prim.fill.w * q.y);
    let g = c * 0.5 - 0.5;
    let g0 = floor(g + 0.5);
    var sum = vec4<f32>(0.0);
    var back = vec4<f32>(0.0);
    var weight = 0.0;
    var near = vec4<f32>(0.0, 0.0, 0.0, 1e30);
    var near_back = vec4<f32>(0.0);
    for (var k = 0; k < 9; k++) {
        let at = g0 + vec2<f32>(f32(k % 3 - 1), f32(k / 3 - 1));
        let t = group_at(off, w, h, i32(at.x), i32(at.y));
        if t.w <= 0.0 { continue; }
        let b = group_at(off + w * h, w, h, i32(at.x), i32(at.y));
        let plane = group_at(off + 2 * w * h, w, h, i32(at.x), i32(at.y));
        let nt = oct_decode(plane.xy);
        let away = abs(dot(nt, p) - plane.z) / (0.01 * p.z + 0.5) + max(0.9 - dot(nt, gn), 0.0) * 10.0;
        if away < near.w {
            near = vec4<f32>(t.xyz, away);
            near_back = b;
        }
        let d = abs(at - g);
        let wt = max(1.5 - d.x, 0.0) * max(1.5 - d.y, 0.0) * max(1.0 - away, 0.0);
        sum += vec4<f32>(oct_decode(t.xy), t.z) * wt;
        back += b * wt;
        weight += wt;
    }
    if near.w > 1e29 { return none; }
    var s: Sky;
    if weight <= 1e-3 {
        if own { return none; }
        s.open = vec4<f32>(oct_decode(near.xy), clamp(near.z, 0.0, 1.0));
        s.back = near_back.xyz;
        s.lobes = clamp(near_back.w, 0.0, 1.0);
        return s;
    }
    s.open = vec4<f32>(normalize(sum.xyz), clamp(sum.w / weight, 0.0, 1.0));
    s.back = back.xyz / weight;
    s.lobes = clamp(back.w / weight, 0.0, 1.0);
    return s;
}

// How much of the sky a volume at target point q has (of the
// environment's mean light from above and below, which is what the
// raster lights a volume by; 1: not known): of
// the list's sky visibility, its third row's last number (a volume's sky
// and one), between the four texels around q that have a volume.
fn sky_volume(prim: Prim, lb: u32, q: vec2<f32>) -> f32 {
    let size = bitcast<u32>(b_mesh[lb + 6u].w);
    if size == 0u { return 1.0; }
    let w = i32(size & 0xffffu);
    let h = i32((size >> 16u) & 0x7fffu);
    let off = i32(bitcast<u32>(prim.stroke.z) + bitcast<u32>(b_mesh[lb + 3u].w)) + 2 * w * h;
    let c = vec2<f32>(prim.fill.x + prim.fill.z * q.x, prim.fill.y + prim.fill.w * q.y);
    let g = c * 0.5 - 0.5;
    let g0 = floor(g);
    let f = g - g0;
    var sum = 0.0;
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let v = group_at(off, w, h, i32(g0.x) + (k & 1), i32(g0.y) + (k >> 1u)).w;
        if v <= 0.0 { continue; }
        var wt = 1.0 - f.x;
        if (k & 1) == 1 { wt = f.x; }
        if (k >> 1u) == 1 { wt *= f.y; } else { wt *= 1.0 - f.y; }
        sum += (v - 1.0) * wt;
        weight += wt;
    }
    if weight <= 1e-3 { return 1.0; }
    return clamp(sum / weight, 0.0, 2.0);
}

// Mirrors `card_sample` in mesh3d.rs: a card's picture at target point q.
fn card_sample(prim: Prim, material: u32, q: vec2<f32>) -> vec4<f32> {
    let r0 = b_mesh[material];
    let r1 = b_mesh[material + 1u];
    let c = vec2<f32>(prim.fill.x + prim.fill.z * q.x, prim.fill.y + prim.fill.w * q.y);
    let g = vec2<f32>((c.x - r0.x) / r0.z - 0.5, (c.y - r0.y) / r0.w - 0.5);
    let off = i32(bitcast<u32>(prim.stroke.z) + bitcast<u32>(r1.x));
    let w = i32(bitcast<u32>(r1.y));
    let h = i32(bitcast<u32>(r1.z));
    let x0 = floor(g.x);
    let y0 = floor(g.y);
    let fx = g.x - x0;
    let fy = g.y - y0;
    let xi = i32(x0);
    let yi = i32(y0);
    let a = card_at(off, w, h, xi, yi);
    let b = card_at(off, w, h, xi + 1, yi);
    let cc = card_at(off, w, h, xi, yi + 1);
    let d = card_at(off, w, h, xi + 1, yi + 1);
    let top = a + (b - a) * fx;
    let bottom = cc + (d - cc) * fx;
    return top + (bottom - top) * fy;
}

// A triangle's rows as the shading reads them: r0 [p0, p1] and r1 [p2,
// orientation sign, material] in target px, r2 [vertex ids, flags: card,
// wire, real-edge mask << 2] (ids 0 for instances' triangles). `compact`:
// built here from the shared record and its vertices' canvas positions
// (`prim.fill` maps canvas to target); else the per-target rows the CPU
// wrote.
struct TriRows {
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
}

fn tri_rows(prim: Prim, tri: u32, compact: bool) -> TriRows {
    if !compact {
        let tb = bitcast<u32>(prim.geom2.x) + tri * 4u;
        return TriRows(b_mesh[tb], b_mesh[tb + 1u], b_mesh[tb + 2u]);
    }
    let rec = b_mesh[bitcast<u32>(prim.geom2.x) + tri];
    let vb = bitcast<u32>(prim.geom2.y);
    let id = vec3<u32>(bitcast<u32>(rec.x), bitcast<u32>(rec.y), bitcast<u32>(rec.z));
    let packed = bitcast<u32>(rec.w);
    let material = packed & 0xffffffu;
    let to = vec2<f32>(prim.fill.x, prim.fill.y);
    let k = vec2<f32>(prim.fill.z, prim.fill.w);
    let a = (b_mesh[vb + id.x * VROWS + 3u].xy - to) / k;
    let b = (b_mesh[vb + id.y * VROWS + 3u].xy - to) / k;
    let c = (b_mesh[vb + id.z * VROWS + 3u].xy - to) / k;
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    var sign = 1.0;
    if area < 0.0 { sign = -1.0; }
    let mf = u32(b_mesh[bitcast<u32>(prim.geom2.z) + material * MAT_ROWS + 2u].w);
    let flags = u32((mf & 16u) != 0u) | (u32((mf & 32u) != 0u) << 1u) | ((packed >> 24u) << 2u);
    return TriRows(vec4<f32>(a, b), vec4<f32>(c, sign, bitcast<f32>(material)), vec4<f32>(rec.xyz, f32(flags)));
}

// A triangle with its vertices as shading reads them: camera position and
// 1 / z, normal and u, noise-space position and v.
struct TriGeo {
    t: TriRows,
    pos: array<vec4<f32>, 3>,
    nrm: array<vec4<f32>, 3>,
    aux: array<vec4<f32>, 3>,
}

// Triangle `tri` of a mesh primitive at target point q. `compact`: the
// visibility pass's primitives, whose triangles after those with records
// are their instances' (`mesh3d::Batch::add_instance`).
fn tri_geo(prim: Prim, tri: u32, q: vec2<f32>, compact: bool) -> TriGeo {
    let records = bitcast<u32>(prim.geom.z);
    if compact && tri >= records {
        let i = find_instance(prim, tri - records);
        return instance_tri(prim, i, tri - records - bitcast<u32>(b_mesh[i + 13u].w), q);
    }
    var g: TriGeo;
    g.t = tri_rows(prim, tri, compact);
    let vb = bitcast<u32>(prim.geom2.y);
    for (var k = 0u; k < 3u; k++) {
        let v = vb + bitcast<u32>(g.t.r2[k]) * VROWS;
        g.pos[k] = b_mesh[v];
        g.nrm[k] = b_mesh[v + 1u];
        g.aux[k] = b_mesh[v + 2u];
    }
    return g;
}

// The row of the instance holding triangle t (counted over the instances).
fn find_instance(prim: Prim, t: u32) -> u32 {
    let base = bitcast<u32>(prim.geom2.x) + bitcast<u32>(prim.geom.z);
    var lo = 0u;
    var hi = bitcast<u32>(prim.geom.w);
    loop {
        if hi - lo <= 1u { break; }
        let mid = (lo + hi) / 2u;
        if bitcast<u32>(b_mesh[base + mid * IROWS + 13u].w) <= t { lo = mid; } else { hi = mid; }
    }
    return base + lo * IROWS;
}

// Instance i's object point p in camera space.
fn inst_cam(i: u32, p: vec3<f32>) -> vec3<f32> {
    let h = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(b_mesh[i], h), dot(b_mesh[i + 1u], h), dot(b_mesh[i + 2u], h));
}

// Camera point q in output px, homogeneous (the camera's projection, then
// `root`): linear in q, so clipping it is clipping in camera space.
fn inst_out(i: u32, q: vec3<f32>) -> vec3<f32> {
    let c = b_mesh[i + 9u];
    let s = vec3<f32>(c.x * q.x + c.y * q.z, c.x * q.y + c.z * q.z, q.z);
    return vec3<f32>(dot(b_mesh[i + 10u].xyz, s), dot(b_mesh[i + 11u].xyz, s), dot(b_mesh[i + 12u].xyz, s));
}

// Camera point q (in front of the near plane) in target px, as `add_mesh`
// projects it.
fn inst_px(prim: Prim, i: u32, q: vec3<f32>) -> vec2<f32> {
    let c = b_mesh[i + 9u];
    let s = vec3<f32>(c.x * q.x / q.z + c.y, c.x * q.y / q.z + c.z, 1.0);
    let o = vec3<f32>(dot(b_mesh[i + 10u].xyz, s), dot(b_mesh[i + 11u].xyz, s), dot(b_mesh[i + 12u].xyz, s));
    return (o.xy / o.z - prim.fill.xy) / prim.fill.zw;
}

// A pooled triangle's material in its batch: its part's first, then its
// segment's colour.
fn inst_material(i: u32, packed: u32) -> u32 {
    let part = (packed >> 16u) & 7u;
    let first = bitcast<u32>(b_mesh[i + 15u + part / 4u][part % 4u]);
    let colors = max(bitcast<u32>(b_mesh[i + 17u + part / 4u][part % 4u]), 1u);
    return first + (packed & 0xffffu) % colors;
}

// Back faces of closed surfaces never show (`add_mesh`): the face's
// outward side is the pool's (from the vertex normals), turned over by a
// mirroring transform; open surfaces and see-through wireframes stay.
fn inst_culled(i: u32, packed: u32, q0: vec3<f32>, q1: vec3<f32>, q2: vec3<f32>) -> bool {
    let part = (packed >> 16u) & 7u;
    let xray = (bitcast<u32>(b_mesh[i + 14u].y) >> part) & 1u;
    let side = (packed >> 23u) & 3u;
    if (packed & (1u << 22u)) != 0u || xray != 0u || side == 0u { return false; }
    var g = cross(q1 - q0, q2 - q0);
    let mirrored = (bitcast<u32>(b_mesh[i + 9u].w) & 1u) != 0u;
    if (side == 2u) != mirrored { g = -g; }
    return dot(g, q0) >= 0.0;
}

// Triangle rows of target points a, b, c.
fn rows_of(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, material: u32, flags: u32) -> TriRows {
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    var sign = 1.0;
    if area < 0.0 { sign = -1.0; }
    return TriRows(vec4<f32>(a, b), vec4<f32>(c, sign, bitcast<f32>(material)), vec4<f32>(0.0, 0.0, 0.0, f32(flags)));
}

// A pooled vertex in camera space: position, normal and u, noise-space
// position and v.
struct InstVert {
    p: vec3<f32>,
    n: vec4<f32>,
    a: vec4<f32>,
}

fn inst_vertex(i: u32, v: u32) -> InstVert {
    let a = b_pool[v];
    let n = b_pool[v + 1u];
    let nn = vec3<f32>(dot(b_mesh[i + 3u].xyz, n.xyz), dot(b_mesh[i + 4u].xyz, n.xyz), dot(b_mesh[i + 5u].xyz, n.xyz));
    let ah = vec4<f32>(a.xyz, 1.0);
    return InstVert(inst_cam(i, a.xyz), vec4<f32>(nn / max(sqrt(dot(nn, nn)), 1e-12), a.w), vec4<f32>(dot(b_mesh[i + 6u], ah), dot(b_mesh[i + 7u], ah), dot(b_mesh[i + 8u], ah), n.w));
}

// Where edge x→y crosses the near plane.
fn near_cut(x: InstVert, y: InstVert) -> InstVert {
    let s = (MESH_NEAR - x.p.z) / (y.p.z - x.p.z);
    return InstVert(x.p + (y.p - x.p) * s, x.n + (y.n - x.n) * s, x.a + (y.a - x.a) * s);
}

fn geo_vertex(g: ptr<function, TriGeo>, k: u32, v: InstVert) {
    (*g).pos[k] = vec4<f32>(v.p, 1.0 / v.p.z);
    (*g).nrm[k] = v.n;
    (*g).aux[k] = v.a;
}

// Pooled triangle `tri` of the instance at row i, at target point q: its
// vertices moved into camera space. One crossing the near plane is cut
// there as `add_mesh` cuts it (what is left in front: a triangle, or a
// quad in two, of which the one at q); named vertices rather than a
// polygon array keep the shader's registers, and so every pass, lean.
fn instance_tri(prim: Prim, i: u32, tri: u32, q: vec2<f32>) -> TriGeo {
    let h = b_mesh[i + 13u];
    let vb = bitcast<u32>(h.x);
    let rec = b_pool[bitcast<u32>(h.y) + tri];
    let packed = bitcast<u32>(rec.w);
    let v0 = inst_vertex(i, vb + bitcast<u32>(rec.x) * PROWS);
    let v1 = inst_vertex(i, vb + bitcast<u32>(rec.y) * PROWS);
    let v2 = inst_vertex(i, vb + bitcast<u32>(rec.z) * PROWS);
    let material = inst_material(i, packed);
    var edges = (packed >> 19u) & 7u;
    let front = u32(v0.p.z >= MESH_NEAR) + u32(v1.p.z >= MESH_NEAR) + u32(v2.p.z >= MESH_NEAR);
    var a = v0;
    var b = v1;
    var c = v2;
    if front < 3u {
        // Turn the odd vertex out (the one in front, or the one behind) to x.
        let odd0 = (v0.p.z >= MESH_NEAR) == (front == 1u);
        let odd1 = (v1.p.z >= MESH_NEAR) == (front == 1u);
        var x = v2;
        var y = v0;
        var z = v1;
        if odd0 {
            x = v0;
            y = v1;
            z = v2;
        } else if odd1 {
            x = v1;
            y = v2;
            z = v0;
        }
        if front == 1u {
            a = x;
            b = near_cut(x, y);
            c = near_cut(z, x);
        } else {
            // x behind: the quad (x→y cut, y, z, z→x cut).
            let xy = near_cut(x, y);
            a = xy;
            b = y;
            c = z;
            let first = rows_of(inst_px(prim, i, xy.p), inst_px(prim, i, y.p), inst_px(prim, i, z.p), 0u, 0u);
            if !cover(first.r0, first.r1, q).inside {
                b = z;
                c = near_cut(z, x);
            }
        }
        edges = 7u;
    }
    var g: TriGeo;
    geo_vertex(&g, 0u, a);
    geo_vertex(&g, 1u, b);
    geo_vertex(&g, 2u, c);
    let mf = u32(b_mesh[bitcast<u32>(prim.geom2.z) + material * MAT_ROWS + 2u].w);
    let flags = u32((mf & 16u) != 0u) | (u32((mf & 32u) != 0u) << 1u) | (edges << 2u);
    g.t = rows_of(inst_px(prim, i, a.p), inst_px(prim, i, b.p), inst_px(prim, i, c.p), material, flags);
    return g;
}

// occ: the nearest occluder behind (1 / camera z; 0: none), where a volume
// stops.
fn shade_tri(prim: Prim, tri: u32, q: vec2<f32>, occ: f32, compact: bool) -> vec4<f32> {
    let g = tri_geo(prim, tri, q, compact);
    let t = g.t;
    let mb = bitcast<u32>(prim.geom2.z);
    let lb = bitcast<u32>(prim.geom2.w);
    let mat_flags = u32(b_mesh[mb + bitcast<u32>(t.r1.w) * MAT_ROWS + 2u].w);
    if (mat_flags & 4u) != 0u {
        // A depth-only occluder: another batch draws this surface.
        return vec4<f32>(0.0);
    }
    if (mat_flags & 16u) != 0u {
        return card_sample(prim, mb + bitcast<u32>(t.r1.w) * MAT_ROWS, q);
    }
    if (mat_flags & 32u) != 0u {
        let row = mb + bitcast<u32>(t.r1.w) * MAT_ROWS;
        let wc = cover(t.r0, t.r1, q);
        let on_wire = wire_distance(t.r0, t.r1, wc.e, u32(t.r2.w) >> 2u) <= b_mesh[row + 3u].w * 0.5;
        var c = b_mesh[row + 1u];
        if on_wire { c = b_mesh[row]; }
        return vec4<f32>(encode(c.x) * c.w, encode(c.y) * c.w, encode(c.z) * c.w, c.w);
    }
    let cv = cover(t.r0, t.r1, q);
    let ev = array<f32, 3>(cv.e.x, cv.e.y, cv.e.z);
    var w: array<f32, 3>;
    var pos: array<vec3<f32>, 3>;
    var nrm: array<vec3<f32>, 3>;
    for (var k = 0u; k < 3u; k++) {
        pos[k] = g.pos[k].xyz;
        nrm[k] = g.nrm[k].xyz;
        w[k] = max(ev[k], 0.0) * g.pos[k].w;
    }
    let s = max(w[0] + w[1] + w[2], 1e-30);
    let b = vec3<f32>(w[0] / s, w[1] / s, w[2] / s);
    let p = pos[0] * b.x + pos[1] * b.y + pos[2] * b.z;
    let navg = nrm[0] * b.x + nrm[1] * b.y + nrm[2] * b.z;
    let mat = bitcast<u32>(t.r1.w);
    let m0 = b_mesh[mb + mat * MAT_ROWS];
    let m1 = b_mesh[mb + mat * MAT_ROWS + 1u];
    let m2 = b_mesh[mb + mat * MAT_ROWS + 2u];
    let m3 = b_mesh[mb + mat * MAT_ROWS + 3u];
    let flags = u32(m2.w);
    var n = navg / max(sqrt(dot(navg, navg)), 1e-20);
    if (flags & 2u) != 0u {
        let gc = cross(pos[1] - pos[0], pos[2] - pos[0]);
        var g = gc / max(sqrt(dot(gc, gc)), 1e-20);
        if dot(g, navg) < 0.0 { g = -g; }
        n = g;
    }
    let vv = -p;
    let v = vv / max(sqrt(dot(vv, vv)), 1e-20);
    if dot(n, v) < 0.0 { n = -n; }
    var uvs: array<vec2<f32>, 3>;
    var nps: array<vec3<f32>, 3>;
    for (var k = 0u; k < 3u; k++) {
        uvs[k] = vec2<f32>(g.nrm[k].w, g.aux[k].w);
        nps[k] = g.aux[k].xyz;
    }
    // The surface's own normal, before its detail bends it: shadow maps
    // are asked along this one. (Along the bent normal a flat face with a
    // normal map shadowed itself in a patch wherever the map turned the
    // normal from the light: the lookup was moved into the face.)
    let ns = n;
    let det = surface_detail(mb + mat * MAT_ROWS, pos, nps, uvs, b, n, m0.xyz);
    n = det.n;
    let base = det.base;
    let opacity = m0.w;
    let emissive = m2.xyz * det.emit;
    if (flags & 64u) != 0u {
        return volume_shade(mb + mat * MAT_ROWS, lb, p, opacity, occ, sky_volume(prim, lb, q));
    }
    if (flags & 8u) != 0u {
        var blocked = 0.0;
        var total = 0.0;
        for (var i = 0u; i < u32(b_mesh[lb].x); i++) {
            let off = shadow_of(lb, i);
            if off != 0 {
                let w = dot(b_mesh[lb + 7u + i * LROWS + 1u].xyz, vec3<f32>(0.2126, 0.7152, 0.0722));
                blocked += w * (1.0 - shadow(u32(i32(lb) + off), p, ns));
                total += w;
            }
        }
        var sa = 0.0;
        if total > 0.0 { sa = blocked / total * opacity; }
        return vec4<f32>(encode(base.x) * sa, encode(base.y) * sa, encode(base.z) * sa, sa);
    }
    if (flags & 256u) != 0u {
        // Cel paint (mesh3d.rs mirrors this): the share of the lights'
        // brightness reaching the point, shadows included, cut into flat
        // bands; a hard glint where the light reflects toward the eye.
        let r34 = b_mesh[mb + mat * MAT_ROWS + 34u];
        let r35 = b_mesh[mb + mat * MAT_ROWS + 35u];
        var lit = 0.0;
        var total = 0.0;
        var glint = 0.0;
        for (var i = 0u; i < u32(b_mesh[lb].x); i++) {
            let lrow = b_mesh[lb + 7u + i * LROWS];
            let w = dot(b_mesh[lb + 7u + i * LROWS + 1u].xyz, vec3<f32>(0.2126, 0.7152, 0.0722));
            let kind = u32(lrow.w);
            if kind == 2u || w <= 0.0 { continue; }
            var l = lrow.xyz;
            if kind == 1u {
                l = normalize(lrow.xyz - p);
            } else if kind == 3u {
                let ar = area_light(lb + 7u + i * LROWS, p, n, v, 1.0);
                if ar.ok == 0u { continue; }
                l = ar.l;
            }
            total += w;
            let n_l = dot(n, l);
            if n_l <= 0.0 { continue; }
            var sh = 1.0;
            let soff = shadow_of(lb, i);
            if soff != 0 { sh = shadow(u32(i32(lb) + soff), p, ns); }
            lit += w * n_l * sh;
            glint = max(glint, dot(n, normalize(l + v)) * sh);
        }
        var t = 1.0;
        if total > 0.0 { t = lit / total; }
        let bands = max(floor(r34.w), 2.0);
        let thr = r34.w - floor(r34.w);
        var level = 0.0;
        if t > thr { level = min(1.0 + floor((t - thr) / max(1.0 - thr, 1e-3) * (bands - 1.0)), bands - 1.0) / (bands - 1.0); }
        var c = mix(r34.xyz, base, level);
        if r35.w > 0.0 && glint > 1.0 - 0.12 * r35.w { c = r35.xyz; }
        c = c + emissive;
        return vec4<f32>(encode(c.x) * opacity, encode(c.y) * opacity, encode(c.z) * opacity, opacity);
    }
    if (flags & 1u) != 0u {
        let c = base + emissive;
        return vec4<f32>(encode(c.x) * opacity, encode(c.y) * opacity, encode(c.z) * opacity, opacity);
    }
    let metal = m1.x * det.metal_mul;
    let rough = clamp(m1.y * det.rough_mul + det.rough, 0.03, 1.0);
    let cc = m1.z;
    let ccr = max(m1.w, 0.03);
    let trans = m3.x;
    let m4 = b_mesh[mb + mat * MAT_ROWS + 4u];
    let m5 = b_mesh[mb + mat * MAT_ROWS + 5u];
    let m6 = b_mesh[mb + mat * MAT_ROWS + 6u];
    let m7 = b_mesh[mb + mat * MAT_ROWS + 7u];
    let m8 = b_mesh[mb + mat * MAT_ROWS + 8u];
    // Reflectance head-on (dielectric: specular level × tint; metal: its
    // colour) and the metal's edge tint (F82).
    let f0 = mix(vec3<f32>(m3.w) * m4.xyz, base, metal);
    let f82 = mix(vec3<f32>(1.0), m4.xyz, metal);
    // No reflection head-on, none at grazing either (specular 0).
    let f90 = clamp(dot(f0, vec3<f32>(16.5)), 0.0, 1.0);
    let n_v = max(dot(n, v), 1e-4);
    let ab = env_brdf(rough, n_v);
    // Energy lost to single scattering, given back (rough metals stay bright).
    let comp = vec3<f32>(1.0) + f0 * (1.0 / max(ab.x + ab.y, 1e-3) - 1.0);
    let e_spec = min((f0 * ab.x + vec3<f32>(f90 * ab.y)) * comp, vec3<f32>(1.0));
    let sheen = m5.xyz;
    let sheen_r = m5.w;
    let e_sheen = sheen_albedo(n_v, sheen_r) * max(max(sheen.x, sheen.y), sheen.z);
    let diffuse = base * ((1.0 - metal) * (1.0 - trans) * (1.0 - e_sheen)) * (vec3<f32>(1.0) - e_spec);
    let fc_v = 0.04 + 0.96 * pow5(1.0 - n_v);
    let coat = 1.0 - cc * fc_v;
    let coat_tint = mix(vec3<f32>(1.0), m6.xyz, cc);
    // Brushed grain: tangent around the mesh's axis, turned by the rotation;
    // highlights stretch across it (along b).
    let aniso = m4.w;
    let alpha = rough * rough;
    var at = alpha;
    var ab_ = alpha;
    var tg = vec3<f32>(0.0);
    var bt = vec3<f32>(0.0);
    if aniso > 0.0 {
        var t = cross(m7.xyz, p - m8.xyz);
        t = t - n * dot(n, t);
        if dot(t, t) < 1e-12 { t = basis_t(n); }
        t = normalize(t);
        t = t * cos(m7.w) + cross(n, t) * sin(m7.w);
        tg = t;
        bt = cross(n, t);
        let aspect = sqrt(1.0 - 0.9 * aniso);
        at = alpha * aspect;
        ab_ = alpha / aspect;
    }
    var d_light = vec3<f32>(0.0);
    var s_light = vec3<f32>(0.0);
    var c_light = vec3<f32>(0.0);
    // What the point sees of the sky: light from all around (ambient
    // lights, the environment) comes by that much, the environment's from
    // the open side.
    var sky_g = cross(pos[1] - pos[0], pos[2] - pos[0]);
    sky_g = sky_g / max(sqrt(dot(sky_g, sky_g)), 1e-20);
    if dot(sky_g, p) > 0.0 { sky_g = -sky_g; }
    let sky_seen = sky_at(prim, lb, q, p, sky_g);
    let sky = sky_seen.open;
    var sky_part = 1.0;
    if sky.w >= 0.0 { sky_part = sky.w; }
    let lights = u32(b_mesh[lb].x);
    for (var i = 0u; i < lights; i++) {
        let row = b_mesh[lb + 7u + i * LROWS];
        var col = b_mesh[lb + 7u + i * LROWS + 1u].xyz;
        let extra = b_mesh[lb + 7u + i * LROWS + 2u];
        let kind = u32(row.w);
        if kind == 2u {
            d_light = d_light + diffuse * col * sky_part;
            continue;
        }
        var l = row.xyz;
        // Specular: toward ls, with GGX alpha sa (× spec_norm to keep energy).
        var ls = l;
        var sa = alpha;
        var spec_norm = 1.0;
        if kind == 1u {
            let dl = row.xyz - p;
            let dist = sqrt(dot(dl, dl));
            l = dl / max(dist, 1e-20);
            ls = l;
            col = col * range_window(dist, extra.x);
        } else if kind == 3u {
            let ar = area_light(lb + 7u + i * LROWS, p, n, v, alpha);
            if ar.ok == 0u { continue; }
            l = ar.l;
            ls = ar.ls;
            sa = ar.sa;
            spec_norm = (alpha / sa) * (alpha / sa);
            col = col * ar.e;
        }
        let n_l = dot(n, l);
        let n_ls = dot(n, ls);
        if n_l <= 0.0 && n_ls <= 0.0 { continue; }
        let soff = shadow_of(lb, i);
        if soff != 0 { col = col * shadow(u32(i32(lb) + soff), p, ns); }
        if n_l > 0.0 {
            d_light = d_light + diffuse * (col * (n_l * coat));
            if e_sheen > 0.0 {
                let hd = normalize(l + v);
                s_light = s_light + sheen * col * (charlie(max(dot(n, hd), 0.0), sheen_r * sheen_r) * neubelt(n_v, n_l) * n_l * PI * coat);
            }
        }
        if n_ls <= 0.0 { continue; }
        let hh = ls + v;
        let h = hh / max(sqrt(dot(hh, hh)), 1e-20);
        let n_h = max(dot(n, h), 0.0);
        let v_h = max(dot(v, h), 0.0);
        let fw = pow5(1.0 - v_h);
        let f = fresnel_f82(f0, f82, f90, v_h);
        var d = ggx(n_h, sa) * spec_norm;
        if aniso > 0.0 { d = ggx_aniso(dot(h, tg), dot(h, bt), n_h, at * sa / alpha, ab_ * sa / alpha) * spec_norm; }
        let spec = d * smith(n_v, n_ls, rough) / max(4.0 * n_v * n_ls, 1e-4) * PI;
        s_light = s_light + (f * comp * (spec * n_ls * coat)) * col;
        if cc > 0.0 {
            let fc = 0.04 + 0.96 * fw;
            let ca = max(ccr * ccr, sa - alpha + ccr * ccr);
            let sc = ggx(n_h, ca) * ((ccr * ccr) / ca) * ((ccr * ccr) / ca) * smith(n_v, n_ls, ccr) / max(4.0 * n_v * n_ls, 1e-4) * PI;
            c_light = c_light + col * (sc * fc * cc * n_ls);
        }
    }
    let nw = to_world(lb, n);
    var rn = n;
    if aniso > 0.0 {
        // Bent normal: reflections stretch across the grain too.
        let at_dir = cross(bt, v);
        let an = cross(at_dir, bt);
        rn = normalize(mix(n, an, aniso));
    }
    let r_view = rn * (2.0 * dot(rn, v)) - v;
    let rw = to_world(lb, r_view);
    var env_d = env_diffuse(lb, nw);
    // What is mirrored of the environment goes with what is seen of it,
    // the more so the rougher the surface and the more it is seen head-on
    // (Lagarde and de Rousiers' fit).
    var sky_spec = 1.0;
    var sky_back = vec3<f32>(0.0);
    if sky.w >= 0.0 {
        if b_mesh[lb].z > 0.5 {
            env_d = env_diffuse(lb, to_world(lb, normalize(mix(sky.xyz, n, sky_part)))) * sky_part;
            sky_back = sky_seen.back;
        } else {
            // The sky, horizon and ground came with the rays (in the
            // light back), for the surface without its detail: by how
            // the detail turns it. The lobes by what the rays found open
            // of them.
            env_d = env_lobes_diffuse(lb, nw) * sky_seen.lobes;
            let detail = env_even(lb, nw);
            let plain = env_even(lb, to_world(lb, ns));
            sky_back = sky_seen.back * min((detail.x + detail.y + detail.z) / max(plain.x + plain.y + plain.z, 1e-6), 2.0);
        }
        sky_spec = clamp(pow(n_v + sky_part, exp2(-16.0 * rough - 1.0)) - 1.0 + sky_part, 0.0, 1.0);
    }
    d_light = d_light + (diffuse * (env_d + sky_back)) * coat;
    let spec_env = env_light(lb, rw, rough) * (f0 * ab.x + f82 * (f90 * ab.y)) * comp * sky_spec;
    s_light = s_light + spec_env * coat;
    if e_sheen > 0.0 {
        s_light = s_light + sheen * env_d * (sheen_albedo(n_v, sheen_r) * coat);
    }
    if cc > 0.0 {
        let cr = n * (2.0 * dot(n, v)) - v;
        c_light = c_light + env_light(lb, to_world(lb, cr), ccr) * (fc_v * cc) * sky_spec;
    }
    // What is under the coat is seen through its colour.
    d_light = d_light * coat_tint;
    s_light = s_light * coat_tint + c_light;
    if trans > 0.0 && prim.paint.w > 0.5 {
        let ior = max(m3.y, 1.0);
        let i = -v;
        let eta = 1.0 / ior;
        let cosi = clamp(dot(n, v), 0.0, 1.0);
        let k = 1.0 - eta * eta * (1.0 - cosi * cosi);
        var t: vec3<f32>;
        if k < 0.0 { t = i - n * (2.0 * dot(n, i)); } else { t = i * eta + n * (eta * cosi - sqrt(k)); }
        let exit = p + t * m3.z;
        let z = max(exit.z, 1.0);
        let d = vec2<f32>(prim.stroke.x * (exit.x / z - p.x / p.z), prim.stroke.y * (exit.y / z - p.y / p.z));
        let g = vec2<f32>(prim.paint2.x + prim.paint2.z * (q.x + d.x), prim.paint2.y + prim.paint2.w * (q.y + d.y));
        let behind = sample_group(prim, g);
        let gf0 = ((ior - 1.0) / (ior + 1.0)) * ((ior - 1.0) / (ior + 1.0));
        let fr = gf0 + (1.0 - gf0) * pow5(1.0 - n_v);
        var seen = vec3<f32>(0.0);
        if behind.w > 0.0 {
            seen = vec3<f32>(srgb_decode(behind.x / behind.w) * base.x, srgb_decode(behind.y / behind.w) * base.y, srgb_decode(behind.z / behind.w) * base.z);
        }
        let through = trans * (1.0 - fr) * behind.w;
        let glit = seen * through + (d_light + emissive) + s_light;
        let gpeak = min(max(max(s_light.x, s_light.y), s_light.z), 1.0);
        let ga = clamp(through + (1.0 - trans) + max(1.0 - through - (1.0 - trans), 0.0) * gpeak, 0.0, 1.0);
        if ga <= 0.0 { return vec4<f32>(0.0); }
        let gt = tone_map(lb, glit / ga);
        let gc = vec3<f32>(encode(gt.x), encode(gt.y), encode(gt.z));
        let gao = ga * opacity;
        return vec4<f32>(gc * gao, gao);
    }
    let body = opacity * (1.0 - trans * (1.0 - fc_v));
    let sl = s_light * opacity;
    let lit = (d_light + emissive) * body + sl;
    let peak = min(max(max(sl.x, sl.y), sl.z), 1.0);
    let a = clamp(body + (1.0 - body) * peak, 0.0, 1.0);
    if a <= 0.0 { return vec4<f32>(0.0); }
    let lt = tone_map(lb, lit / a);
    let c = vec3<f32>(encode(lt.x), encode(lt.y), encode(lt.z));
    return vec4<f32>(c * a, a);
}

// The triangles a mesh primitive bins to the tile of pixel p: (start in
// b_bins, count).
fn tile_bins(prim: Prim, p: vec2<f32>) -> vec2<u32> {
    let tx = u32(p.x) / 16u;
    let ty = u32(p.y) / 16u;
    let tx0 = bitcast<u32>(prim.geom.y);
    let ty0 = bitcast<u32>(prim.geom.z);
    let tw = bitcast<u32>(prim.geom.w);
    if tx < tx0 || ty < ty0 || tx - tx0 >= tw { return vec2<u32>(0u, 0u); }
    let base = bitcast<u32>(prim.geom.x);
    let k = (ty - ty0) * tw + (tx - tx0);
    return vec2<u32>(base + b_bins[base + k * 2u], b_bins[base + k * 2u + 1u]);
}

// Quick reject: no sample of pixel p can be inside the triangle.
fn misses(r0: vec4<f32>, r1: vec4<f32>, p: vec2<f32>) -> bool {
    let c = cover(r0, r1, p);
    let ca = array<f32, 3>(c.e.x, c.e.y, c.e.z);
    var pts = array<vec2<f32>, 3>(r0.xy, r0.zw, r1.xy);
    for (var k = 0u; k < 3u; k++) {
        let ea = pts[(k + 1u) % 3u];
        let eb = pts[(k + 2u) % 3u];
        if ca[k] < -(abs(eb.x - ea.x) + abs(eb.y - ea.y)) * 0.4375 - 1e-3 { return true; }
    }
    return false;
}

// Per sample of pixel p, the nearest surface (1 / camera z; 0: none) of the
// tile's opaque mesh primitives tagged `tag` (a layer list): the depth that
// hides the rest of that list's meshes, and where its volumes stop.
// Mirrors `run_depth` in mesh3d.rs.
fn run_depth(first: u32, count: u32, tag: u32, p: vec2<f32>) -> array<f32, 8> {
    var scene: array<f32, 8>;
    for (var s = 0u; s < 8u; s++) { scene[s] = 0.0; }
    for (var k = 0u; k < count; k++) {
        let prim = b_prims[b_indices[first + k]];
        if prim.kind.x != 4u || prim.kind.w != tag { continue; }
        let span = tile_bins(prim, p);
        let tb = bitcast<u32>(prim.geom2.x);
        for (var j = 0u; j < span.y; j++) {
            let r = tb + b_bins[span.x + j] * 4u;
            let r0 = b_mesh[r];
            let r1 = b_mesh[r + 1u];
            let d = b_mesh[r + 3u];
            if misses(r0, r1, p) { continue; }
            for (var s = 0u; s < 8u; s++) {
                let q = vec2<f32>(p.x + SAMPLE_X[s] / 16.0, p.y + SAMPLE_Y[s] / 16.0);
                if !cover(r0, r1, q).inside { continue; }
                let z = d.x * q.x + d.y * q.y + d.z;
                if z <= scene[s] { continue; }
                let material = bitcast<u32>(prim.geom2.z) + bitcast<u32>(r1.w) * MAT_ROWS;
                if (u32(b_mesh[material + 2u].w) & 4u) != 0u { continue; }
                let tf = u32(b_mesh[r + 2u].w);
                var stands = true;
                if (tf & 1u) != 0u {
                    stands = card_sample(prim, material, q).w >= 1.0 / 512.0; // CARD_STANDS
                } else if (tf & 2u) != 0u {
                    stands = wire_stands(material, r0, r1, tf, q);
                }
                if stands { scene[s] = z; }
            }
        }
    }
    return scene;
}

// scene: run_depth of the primitive's layer list at p.
fn shade_mesh(prim: Prim, p: vec2<f32>, scene: array<f32, 8>) -> vec4<f32> {
    let span = tile_bins(prim, p);
    let start = span.x;
    let count = span.y;
    let tb = bitcast<u32>(prim.geom2.x);
    let opaque = (prim.kind.w & 1u) != 0u;
    var best: array<u32, 8>;
    var depth: array<f32, 8>;
    // The nearest occluder at each sample (1 / camera z; 0: none), where a
    // volume in front of it stops: the list's opaque surface, or a card
    // occluder nearer than it.
    var occ: array<f32, 8>;
    for (var s = 0u; s < 8u; s++) {
        best[s] = NO_TRI;
        depth[s] = 0.0;
        occ[s] = scene[s];
    }
    for (var j = 0u; j < count; j++) {
        let tri = b_bins[start + j];
        let r = tb + tri * 4u;
        let r0 = b_mesh[r];
        let r1 = b_mesh[r + 1u];
        let d = b_mesh[r + 3u];
        if misses(r0, r1, p) { continue; }
        for (var s = 0u; s < 8u; s++) {
            let q = vec2<f32>(p.x + SAMPLE_X[s] / 16.0, p.y + SAMPLE_Y[s] / 16.0);
            if cover(r0, r1, q).inside {
                let z = d.x * q.x + d.y * q.y + d.z;
                let material = bitcast<u32>(prim.geom2.z) + bitcast<u32>(r1.w) * MAT_ROWS;
                let occludes = (u32(b_mesh[material + 2u].w) & 4u) != 0u && z > occ[s];
                // Later surfaces win ties; cards only where their picture is.
                // The list's opaque surface hides what is behind it (an
                // opaque batch's own surface is in it, so ties pass; it wins
                // ties against what is see-through).
                var seen = z * (1.0 - TIE) > scene[s];
                if opaque { seen = z >= scene[s] * (1.0 - TIE); }
                let wins = seen && z >= depth[s] * (1.0 - TIE);
                if wins || occludes {
                    var stands = true;
                    let tf = u32(b_mesh[r + 2u].w);
                    if (tf & 1u) != 0u {
                        stands = card_sample(prim, material, q).w >= 1.0 / 512.0; // CARD_STANDS
                    } else if (tf & 2u) != 0u {
                        stands = wire_stands(material, r0, r1, tf, q);
                    }
                    if stands {
                        if occludes { occ[s] = z; }
                        if wins {
                            depth[s] = z;
                            best[s] = tri;
                        }
                    }
                }
            }
        }
    }
    return shade_samples(prim, p, best, occ, false) * prim.inv_y.w;
}

// Shades each distinct triangle of `best` (per sample; NO_TRI: none) once,
// at the centroid of the samples it won, weighted by their share.
fn shade_samples(prim: Prim, p: vec2<f32>, best: array<u32, 8>, occ: array<f32, 8>, compact: bool) -> vec4<f32> {
    var out = vec4<f32>(0.0);
    for (var s = 0u; s < 8u; s++) {
        let tri = best[s];
        if tri == NO_TRI { continue; }
        var seen = false;
        for (var j = 0u; j < s; j++) {
            if best[j] == tri { seen = true; }
        }
        if seen { continue; }
        var n = 0.0;
        var q = vec2<f32>(0.0);
        var oz = 0.0;
        for (var j = s; j < 8u; j++) {
            if best[j] == tri {
                n += 1.0;
                q = q + vec2<f32>(SAMPLE_X[j], SAMPLE_Y[j]);
                oz = max(oz, occ[j]);
            }
        }
        let centroid = vec2<f32>(p.x + q.x / (16.0 * n), p.y + q.y / (16.0 * n));
        out = out + shade_tri(prim, tri, centroid, oz, compact) * (n / 8.0);
    }
    return out;
}

// The hardware visibility pass (gpu.rs): per 8x sample, the id + 1 (0:
// none; a primitive's from `geom.y`) of the mesh triangle nearest there,
// and its depth (1 / camera z; NEAR = 1, so 0..1). Pages of one atlas, reused target by target.
var t_vis_ids: texture_multisampled_2d<u32>;
var t_vis_depth: texture_depth_multisampled_2d;
// Per primitive: atlas px = target px + xy of its page; zw likewise for its
// layer list's opaque page (the depth behind it); VIS_NONE: no page.
var<storage, read> b_vis: array<vec4<i32>>;
const VIS_NONE: i32 = -2147483647;

// A mesh primitive's colour from its hardware visibility page.
fn shade_mesh_vis(prim: Prim, index: u32, p: vec2<f32>) -> vec4<f32> {
    let page = b_vis[index];
    if page.x == VIS_NONE { return vec4<f32>(0.0); }
    let px = vec2<i32>(floor(p));
    // The primitive's triangle ids (`mesh3d::MeshCache::number_batches`).
    let tb = bitcast<u32>(prim.geom.y);
    let end = tb + prim.kind.y;
    var best: array<u32, 8>;
    var occ: array<f32, 8>;
    for (var s = 0u; s < 8u; s++) {
        best[s] = NO_TRI;
        // (dest.w: the pass's samples − 1; all eight on a device's own.)
        let hs = i32(s & u_pass.dest.w);
        let id = textureLoad(t_vis_ids, px + page.xy, hs).x;
        if id != 0u && id - 1u >= tb && id - 1u < end {
            best[s] = id - 1u - tb;
        }
        occ[s] = 0.0;
        if page.z != VIS_NONE {
            occ[s] = textureLoad(t_vis_depth, px + page.zw, hs);
        }
    }
    return shade_samples(prim, p, best, occ, true) * prim.inv_y.w;
}

struct VisPass {
    // Target px of the page's corner, and its size.
    page: vec4<f32>,
    // Atlas px of the page's corner, and its size there.
    atlas: vec4<f32>,
    // The pass's samples, primitive index, mode (0 clear, 1 opaque, 2 see-through: strictly
    // in front of what is there by TIE), what is drawn (0 the triangles
    // with records, 1 instances: one per draw instance).
    draw: vec4<u32>,
}
var<uniform> u_vis: VisPass;

struct VisOut {
    @builtin(position) pos: vec4<f32>,
    // The triangle's id + 1 (0: none).
    @location(0) @interpolate(flat) row: u32,
    // Its instance's row (instances only).
    @location(1) @interpolate(flat) inst: u32,
}

// A pooled mesh's triangle per three vertices (instance `inst`): moved
// into camera space and projected here. Back faces come out empty; the
// clip-space w is the projection's, so the hardware clips the triangle at
// the near plane (z ≤ w where camera z ≥ 1) with the depth 1 / camera z.
fn vis_instance(vi: u32, inst: u32) -> VisOut {
    var out: VisOut;
    let prim = b_prims[u_vis.draw.y];
    let records = bitcast<u32>(prim.geom.z);
    let i = bitcast<u32>(prim.geom2.x) + records + inst * IROWS;
    let h = b_mesh[i + 13u];
    let vb = bitcast<u32>(h.x);
    let tri = vi / 3u;
    let rec = b_pool[bitcast<u32>(h.y) + tri];
    let q0 = inst_cam(i, b_pool[vb + bitcast<u32>(rec.x) * PROWS].xyz);
    let q1 = inst_cam(i, b_pool[vb + bitcast<u32>(rec.y) * PROWS].xyz);
    let q2 = inst_cam(i, b_pool[vb + bitcast<u32>(rec.z) * PROWS].xyz);
    out.row = bitcast<u32>(prim.geom.y) + records + bitcast<u32>(h.w) + tri + 1u;
    out.inst = i;
    if inst_culled(i, bitcast<u32>(rec.w), q0, q1, q2) {
        // Past the far side of the depth range: clipped away.
        out.pos = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        return out;
    }
    var q = q0;
    if vi % 3u == 1u { q = q1; } else if vi % 3u == 2u { q = q2; }
    let o = inst_out(i, q);
    let t = (o.xy - o.z * prim.fill.xy) / prim.fill.zw;
    let f = (t - o.z * u_vis.page.xy) / u_vis.page.zw;
    var z = 1.0;
    if q.z != 0.0 { z = o.z / q.z; }
    if u_vis.draw.z == 2u { z = z * (1.0 - TIE); }
    out.pos = vec4<f32>(f.x * 2.0 - o.z, o.z - f.y * 2.0, z, o.z);
    return out;
}

// One mesh triangle per three vertices, from its record or its instance;
// mode 0 covers the page.
@vertex
fn vis_vertex(@builtin(vertex_index) vi: u32, @builtin(instance_index) inst: u32) -> VisOut {
    var out: VisOut;
    out.inst = 0u;
    if u_vis.draw.z == 0u {
        let c = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
        out.pos = vec4<f32>(c * 2.0 - 1.0, 0.0, 1.0);
        out.row = 0u;
        return out;
    }
    if u_vis.draw.w == 1u {
        return vis_instance(vi, inst);
    }
    // A shared triangle record: its vertex's canvas position mapped onto
    // this target, and its 1 / camera z.
    let prim = b_prims[u_vis.draw.y];
    let rec = b_mesh[bitcast<u32>(prim.geom2.x) + vi / 3u];
    let ids = vec3<u32>(bitcast<u32>(rec.x), bitcast<u32>(rec.y), bitcast<u32>(rec.z));
    let vrow = bitcast<u32>(prim.geom2.y) + ids[vi % 3u] * VROWS;
    let v = (b_mesh[vrow + 3u].xy - prim.fill.xy) / prim.fill.zw;
    // Cards on one plane (text on a panel) come out at depths that differ
    // in their last bits, and the depth test would pick between them
    // sample by sample. The later card is the one that shows, as where
    // the raster finds the nearest itself (it takes the later of two
    // within TIE): each card (two triangles) is drawn that much nearer
    // than the one before it.
    var z = b_mesh[vrow].w * (1.0 + TIE * f32(vi / 6u));
    if u_vis.draw.z == 2u { z = z * (1.0 - TIE); }
    // Clip space follows WebGPU: +y up (target y runs down).
    let f = (v - u_vis.page.xy) / u_vis.page.zw;
    out.pos = vec4<f32>(f.x * 2.0 - 1.0, 1.0 - f.y * 2.0, clamp(z, 0.0, 1.0), 1.0);
    out.row = bitcast<u32>(prim.geom.y) + vi / 3u + 1u;
    return out;
}

// The shadow pass (gpu.rs): a map's casters drawn from the mesh pool into
// its page of the depth atlas, one caster per instance. rows.x: the map's
// header row (mesh3d.rs `ShadowMap`), rows.y: its casters' first row
// (`CROWS` each: object → camera, then where its mesh is in the pool).
struct ShadowPass {
    rows: vec4<u32>,
}
var<uniform> u_shadow: ShadowPass;
const CROWS: u32 = 4u;

@vertex
fn shadow_vertex(@builtin(vertex_index) vi: u32, @builtin(instance_index) inst: u32) -> @builtin(position) vec4<f32> {
    let hb = u_shadow.rows.x;
    let c = u_shadow.rows.y + inst * CROWS;
    let h = b_mesh[c + 3u];
    let vb = bitcast<u32>(h.x);
    let rec = b_pool[bitcast<u32>(h.y) + vi / 3u];
    let q0 = inst_cam(c, b_pool[vb + bitcast<u32>(rec.x) * PROWS].xyz);
    let q1 = inst_cam(c, b_pool[vb + bitcast<u32>(rec.y) * PROWS].xyz);
    let q2 = inst_cam(c, b_pool[vb + bitcast<u32>(rec.z) * PROWS].xyz);
    let h0 = b_mesh[hb];
    let h1 = b_mesh[hb + 1u];
    let u = b_mesh[hb + 2u];
    let v = b_mesh[hb + 3u];
    let a = b_mesh[hb + 4u];
    let pos = b_mesh[hb + 5u];
    let point = (u32(h0.x) & 1u) == 1u;
    // Closed surfaces cast from the side that faces the light (as
    // `ShadowMap::build` keeps them): the pool knows which winding faces
    // out, a mirroring transform turns it over.
    let packed = bitcast<u32>(rec.w);
    let side = (packed >> 23u) & 3u;
    if (packed & (1u << 22u)) == 0u && side != 0u {
        var g = cross(q1 - q0, q2 - q0);
        let mirrored = (bitcast<u32>(h.w) & 1u) != 0u;
        if (side == 2u) != mirrored { g = -g; }
        var toward = a.xyz;
        if point { toward = pos.xyz - q0; }
        // Past the far side of the depth range: clipped away.
        if dot(g, toward) < 0.0 { return vec4<f32>(0.0, 0.0, 2.0, 1.0); }
    }
    var q = q0;
    if vi % 3u == 1u { q = q1; } else if vi % 3u == 2u { q = q2; }
    // Texels across the page to clip space (+y up: texel rows run down).
    let k = 2.0 / h0.y;
    if point {
        // Closeness 1 / z is the depth: clip z = 1, w = z, so the hardware
        // clips at z = 1 and interpolates 1 / z across the map.
        let r = q - pos.xyz;
        let z = dot(r, a.xyz);
        let x = (dot(r, u.xyz) - h0.z * z) * h1.x;
        let y = (dot(r, v.xyz) - h0.w * z) * h1.y;
        return vec4<f32>(x * k - z, z - y * k, 1.0, z);
    }
    let x = (dot(q, u.xyz) - h0.z) * h1.x;
    let y = (dot(q, v.xyz) - h0.w) * h1.y;
    let d = (dot(q, a.xyz) - v.w) / a.w;
    return vec4<f32>(x * k - 1.0, 1.0 - y * k, d, 1.0);
}

struct VisFrag {
    @location(0) id: u32,
    // The samples the triangle stands on.
    @builtin(sample_mask) mask: u32,
}

// Cards stand only where their picture is, wireframes on their wires:
// tested at each of the pass's eight samples, as where the raster finds
// the nearest triangles itself (at the pixel centre with another count:
// only the eight are where `SAMPLE_X` and `SAMPLE_Y` say).
@fragment
fn vis_fragment(in: VisOut) -> VisFrag {
    var out: VisFrag;
    out.id = in.row;
    out.mask = 0xffffffffu;
    if in.row != 0u {
        let prim = b_prims[u_vis.draw.y];
        // (The page's atlas px to the primitive's target px: they differ
        // where the page is another target's.)
        let q = (in.pos.xy - u_vis.atlas.xy) * (u_vis.page.zw / u_vis.atlas.zw) + u_vis.page.xy;
        let tri = in.row - 1u - bitcast<u32>(prim.geom.y);
        var t: TriRows;
        if u_vis.draw.w == 1u {
            // Only wireframes need the triangle's geometry here.
            let h = b_mesh[in.inst + 13u];
            let local = tri - bitcast<u32>(prim.geom.z) - bitcast<u32>(h.w);
            let material = inst_material(in.inst, bitcast<u32>(b_pool[bitcast<u32>(h.y) + local].w));
            if (u32(b_mesh[bitcast<u32>(prim.geom2.z) + material * MAT_ROWS + 2u].w) & 32u) == 0u { return out; }
            t = instance_tri(prim, in.inst, local, q).t;
        } else {
            t = tri_rows(prim, tri, true);
        }
        let tf = u32(t.r2.w);
        if (tf & 3u) != 0u {
            let r0 = t.r0;
            let r1 = t.r1;
            let material = bitcast<u32>(prim.geom2.z) + bitcast<u32>(r1.w) * MAT_ROWS;
            if u_vis.draw.x == 8u {
                var mask = 0u;
                for (var s = 0u; s < 8u; s++) {
                    let qs = vec2<f32>(q.x + SAMPLE_X[s] / 16.0, q.y + SAMPLE_Y[s] / 16.0);
                    var stands = true;
                    if (tf & 1u) != 0u {
                        stands = card_sample(prim, material, qs).w >= 1.0 / 512.0; // CARD_STANDS
                    } else {
                        stands = wire_stands(material, r0, r1, tf, qs);
                    }
                    if stands { mask |= 1u << s; }
                }
                if mask == 0u { discard; }
                out.mask = mask;
                return out;
            }
            var stands = true;
            if (tf & 1u) != 0u {
                stands = card_sample(prim, material, q).w >= 1.0 / 512.0; // CARD_STANDS
            } else {
                stands = wire_stands(material, r0, r1, tf, q);
            }
            if !stands { discard; }
        }
    }
    return out;
}

@compute @workgroup_size(16, 16, 1)
fn raster(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>) {
    let size = u_pass.size;
    let x = wg.x * 16u + lid.x;
    let y = wg.y * 16u + lid.y;
    if x >= size.x || y >= size.y { return; }
    let tile = size.w + wg.y * size.z + wg.x;
    let start = b_ranges[tile * 2u];
    let count = b_ranges[tile * 2u + 1u];
    let p = vec2<f32>(f32(x) + 0.5, f32(y) + 0.5);
    var c = u_pass.background;
    // The depth of the opaque meshes of the layer list last drawn.
    var scene_tag = 0xffffffffu;
    var scene: array<f32, 8>;
    for (var k = 0u; k < count; k++) {
        let index = b_indices[start + k];
        let prim = b_prims[index];
        var s: vec4<f32>;
        if prim.kind.x == 4u && u_pass.dest.z == 1u {
            s = shade_mesh_vis(prim, index, p);
        } else if prim.kind.x == 4u {
            let tag = prim.kind.w | 1u;
            if tag != scene_tag {
                scene = run_depth(start, count, tag, p);
                scene_tag = tag;
            }
            s = shade_mesh(prim, p, scene);
        } else {
            s = shade(prim, p);
        }
        if s.w > 0.0 {
            c = blend(c, s, prim.kind.z);
        }
    }
    let o = u_pass.dest.x + y * size.x + x;
    if u_pass.dest.y == 1u {
        b_target[o] = b_target[o] + c * u_pass.weight.x;
    } else if u_pass.dest.y == 2u {
        b_target[o] = c * u_pass.weight.x;
    } else {
        b_target[o] = c;
    }
}

@compute @workgroup_size(16, 16, 1)
fn blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = u_blur.size.x;
    let h = u_blur.size.y;
    if id.x >= w || id.y >= h { return; }
    let base = u_blur.size.z;
    let horizontal = u_blur.size.w == 1u;
    let sigma = u_blur.sigma.x;
    let radius = i32(u_blur.sigma.y);
    let inv_norm = u_blur.sigma.z;
    var acc = vec4<f32>(0.0);
    for (var d = -radius; d <= radius; d++) {
        var sx = i32(id.x);
        var sy = i32(id.y);
        if horizontal { sx += d; } else { sy += d; }
        if u_blur.sigma.w > 0.5 {
            sx = clamp(sx, 0, i32(w) - 1);
            sy = clamp(sy, 0, i32(h) - 1);
        } else if sx < 0 || sy < 0 || sx >= i32(w) || sy >= i32(h) { continue; }
        let wt = exp(-f32(d * d) / (2.0 * sigma * sigma)) * inv_norm;
        acc += b_blur_src[base + u32(sy) * w + u32(sx)] * wt;
    }
    b_blur_dst[base + id.y * w + id.x] = acc;
}

@compute @workgroup_size(16, 16, 1)
fn resolve(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = u_resolve.size.x;
    if id.x >= w || id.y >= u_resolve.size.y { return; }
    let i = id.y * w + id.x;
    let c = b_accum[i];
    let a = clamp(c.w, 0.0, 1.0);
    var k = 0.0;
    if a > 0.0 { k = 1.0 / a; }
    let rgb = vec3<u32>(clamp(c.xyz * k, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0 + vec3<f32>(0.5));
    let alpha = u32(a * 255.0 + 0.5);
    b_output[i] = rgb.x | (rgb.y << 8u) | (rgb.z << 16u) | (alpha << 24u);
}
