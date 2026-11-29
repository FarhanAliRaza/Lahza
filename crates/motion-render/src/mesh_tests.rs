//! Mesh layers: depth, lighting, materials, parity with the GPU.

use super::*;
use lahza_motion_core::document::{Project, Scene};
use lahza_motion_core::time::Fps;
use serde_json::json;
use std::sync::Arc;

fn cpu() -> Renderer {
    Renderer::new(None, RenderOptions { backend: Backend::Cpu, ..Default::default() })
}

fn scene(w: u32, h: u32, scene: serde_json::Value) -> Project {
    let mut p = Project::new(w, h, Fps::whole(30), 2.0);
    p.settings.background = lahza_motion_core::value::Color::parse("#101014").unwrap();
    let mut s = scene;
    s["id"] = json!("s1");
    let scene: Scene = serde_json::from_value(s).unwrap();
    p.scenes.push(scene);
    p
}

fn showcase() -> Project {
    scene(960, 540, json!({"layers": [
        {"id": "ring", "kind": "mesh", "mesh": {"type": "torus", "radius": 150, "tube": 34},
         "segments": 4, "gap": 8, "colors": ["#ff3b5c", "#ffb020", "#2ec4ff", "#7b61ff"],
         "material": {"preset": "coated"},
         "transform": {"position": [250, 270], "rotation_x": 55, "rotation": 20}},
        {"id": "ball", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "chrome"},
         "transform": {"position": [250, 270]}},
        {"id": "box", "kind": "mesh", "mesh": {"type": "box", "size": [160, 160], "depth": 160, "bevel": 24},
         "material": {"color": "#f2f2f2", "preset": "plastic"},
         "transform": {"position": [560, 200], "rotation_x": -25, "rotation_y": 35}},
        {"id": "word", "kind": "mesh", "mesh": {"type": "extrude", "d": {"shape": "star", "size": 200, "sides": 5, "inner": 0.5}, "depth": 50, "bevel": 8},
         "material": {"color": "#ffd23f", "preset": "metal"}, "parts": {"side": {"color": "#b8860b"}},
         "transform": {"position": [790, 330], "rotation_y": -30, "rotation_x": 15}},
        {"id": "tube", "kind": "mesh", "mesh": {"type": "sweep", "d": "M -200 0 C -100 -150 100 150 200 0", "radius": 16, "head": 26, "trim": [0, 0.8]},
         "material": {"color": "#33ddaa", "preset": "glossy"},
         "transform": {"position": [560, 440], "rotation_x": 30}}
    ]}))
}

/// Writes the showcase to $LAHZA_MESH_OUT (manual look).
#[test]
#[ignore]
fn dump_showcase() {
    let p = showcase();
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let mut r = cpu();
    let t = std::time::Instant::now();
    let img = r.render(&c, 0.0);
    eprintln!("cpu frame {:?}", t.elapsed());
    let out = std::env::var("LAHZA_MESH_OUT").unwrap_or_else(|_| "/tmp/mesh.png".into());
    img.save(out).unwrap();
}

#[test]
fn gpu_matches_cpu_meshes() {
    crate::tests::assert_gpu_matches_cpu_within(&showcase_and_more(), &[0.0, 0.5], 0.0002);
}

/// The scene of `gpu_matches_cpu_meshes`.
fn showcase_and_more() -> Project {
    let mut p = showcase();
    // Every kind, part materials, faceted and unlit, glass, emissive, a
    // revolve, motion blur and depth of field (a blurred mesh group).
    let more = json!([
        {"id": "vase", "kind": "mesh", "mesh": {"type": "revolve", "profile": "M 0 60 L 40 60 C 60 20 20 -20 30 -60", "angles": [0, 300]},
         "material": {"color": "#88aaff", "faceted": true}, "transform": {"position": [80, 90], "rotation_x": 20}},
        {"id": "cyl", "kind": "mesh", "mesh": {"type": "cylinder", "radius": 40, "top": 20, "height": 80, "bevel": 6},
         "material": {"preset": "glass", "color": "#ccf0ff"}, "transform": {"position": [880, 100], "rotation_x": 30}},
        {"id": "cap", "kind": "mesh", "mesh": {"type": "capsule", "radius": 20, "height": 120}, "material": {"preset": "emissive", "color": "#ff66cc"},
         "transform": {"position": [420, 90], "rotation": {"keys": [{"at": 0, "v": 0}, {"at": 1, "v": 90}]}}},
        {"id": "flat", "kind": "mesh", "mesh": {"type": "box", "size": [60, 60], "depth": 60}, "material": {"preset": "flat", "color": "#00ff88"},
         "transform": {"position": [700, 480], "rotation_y": 30, "rotation_x": 20, "z": 200}}
    ]);
    for l in more.as_array().unwrap() {
        p.scenes[0].layers.push(serde_json::from_value(l.clone()).unwrap());
    }
    p.scenes[0].lights = serde_json::from_value(json!([
        {"type": "directional", "from": [-1, -1, -1], "intensity": 1.1},
        {"type": "point", "position": [480, 100, -300], "color": "#ffddaa", "intensity": 0.6},
        {"type": "ambient", "intensity": 0.05}
    ])).unwrap();
    p.scenes[0].environment = Some(serde_json::from_value(json!({"preset": "night", "rotation": 30})).unwrap());
    p.scenes[0].camera.aperture = lahza_motion_core::property::Property::Constant(0.6);
    p.settings.motion_blur = Some(lahza_motion_core::document::MotionBlur { shutter: 180.0, samples: 3 });
    p
}

fn render(p: &Project, t: f64) -> image::RgbaImage {
    let c = Compiled::new(p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    cpu().render(&c, t)
}

fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 4] {
    img.get_pixel(x, y).0
}

fn luma(c: [u8; 4]) -> f64 {
    0.2126 * c[0] as f64 + 0.7152 * c[1] as f64 + 0.0722 * c[2] as f64
}

const BG: [u8; 4] = [16, 16, 20, 255];

fn one(layer: serde_json::Value) -> Project {
    scene(320, 240, json!({"layers": [layer]}))
}

#[test]
fn every_kind_draws_its_silhouette() {
    let at = |mesh: serde_json::Value| one(json!({"id": "m", "kind": "mesh", "mesh": mesh, "material": {"preset": "flat", "color": "#ff0000"}, "transform": {"position": [160, 120]}}));
    // (mesh, filled pixels, empty pixels)
    let cases = [
        (json!({"type": "sphere", "radius": 50}), vec![(160, 120), (205, 120)], vec![(214, 120), (160, 60)]),
        (json!({"type": "box", "size": [100, 60], "depth": 40}), vec![(112, 95), (208, 145)], vec![(160, 85), (215, 120)]),
        (json!({"type": "cylinder", "radius": 40, "height": 100}), vec![(160, 75), (195, 160)], vec![(205, 120), (160, 60)]),
        (json!({"type": "capsule", "radius": 20, "height": 120}), vec![(160, 63), (160, 177)], vec![(160, 55), (185, 120)]),
        (json!({"type": "torus", "radius": 80, "tube": 15}), vec![(80, 120), (160, 45)], vec![(160, 120), (160, 20)]),
        (json!({"type": "torus", "radius": 80, "tube": 15, "angles": [0, 90]}), vec![(160, 45), (236, 112)], vec![(85, 120), (160, 195)]),
        (json!({"type": "extrude", "d": "M -80 -60 L 80 -60 L 80 60 L -80 60 Z M -30 -30 L -30 30 L 30 30 L 30 -30 Z", "depth": 20}), vec![(90, 70), (230, 170)], vec![(160, 120), (245, 120)]),
        (json!({"type": "revolve", "profile": "M 0 -50 L 50 0 L 0 50", "axis": "z"}), vec![(160, 120), (205, 120)], vec![(215, 120)]),
        (json!({"type": "sweep", "d": "M -100 0 L 100 0", "radius": 10, "trim": [0, 0.5]}), vec![(70, 120), (150, 120)], vec![(175, 120), (70, 135)]),
    ];
    for (mesh, filled, empty) in cases {
        let img = render(&at(mesh.clone()), 0.0);
        for (x, y) in filled {
            assert_eq!(px(&img, x, y), [255, 0, 0, 255], "{mesh} filled at {x},{y}");
        }
        for (x, y) in empty {
            assert_eq!(px(&img, x, y), BG, "{mesh} empty at {x},{y}");
        }
    }
}

#[test]
fn meshes_share_a_depth_buffer_and_intersect() {
    // Two slabs crossing like an X seen from above: left of centre the red
    // one is nearer, right of centre the blue one; in either layer order.
    for order in [0, 1] {
        let red = json!({"id": "a", "kind": "mesh", "mesh": {"type": "box", "size": [200, 100], "depth": 4}, "material": {"preset": "flat", "color": "#ff0000"},
            "transform": {"position": [160, 120], "rotation_y": 30}});
        let blue = json!({"id": "b", "kind": "mesh", "mesh": {"type": "box", "size": [200, 100], "depth": 4}, "material": {"preset": "flat", "color": "#0000ff"},
            "transform": {"position": [160, 120], "rotation_y": -30}});
        let layers = if order == 0 { json!([red, blue]) } else { json!([blue, red]) };
        let img = render(&scene(320, 240, json!({"layers": layers})), 0.0);
        assert_eq!(px(&img, 110, 120), [255, 0, 0, 255], "order {order}");
        assert_eq!(px(&img, 210, 120), [0, 0, 255, 255], "order {order}");
    }
}

#[test]
fn lights_shade_the_surface() {
    let lit = |from: [f64; 3]| {
        scene(320, 240, json!({"environment": {"preset": "none"}, "lights": [{"from": from}],
            "layers": [{"id": "s", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "matte", "color": "#cccccc"}, "transform": {"position": [160, 120]}}]}))
    };
    let left = render(&lit([-1.0, 0.0, -0.3]), 0.0);
    let right = render(&lit([1.0, 0.0, -0.3]), 0.0);
    assert!(luma(px(&left, 110, 120)) > luma(px(&left, 210, 120)) + 60.0);
    assert!(luma(px(&right, 210, 120)) > luma(px(&right, 110, 120)) + 60.0);
    // The lit side falls off smoothly toward the terminator: shading, not bands.
    let row: Vec<f64> = (90..160).map(|x| luma(px(&left, x, 120))).collect();
    let distinct: std::collections::BTreeSet<u8> = row.iter().map(|v| *v as u8).collect();
    assert!(distinct.len() > 25, "smooth gradient: {} levels", distinct.len());
    // Unlit stays one flat colour.
    let flat = render(&one(json!({"id": "s", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "flat", "color": "#336699"}, "transform": {"position": [160, 120]}})), 0.0);
    for x in (100..220).step_by(10) {
        assert_eq!(px(&flat, x, 120), [0x33, 0x66, 0x99, 255]);
    }
    // A point light lights the side facing it.
    let point = scene(320, 240, json!({"environment": {"preset": "none"}, "lights": [{"type": "point", "position": [160, 300, -50]}],
        "layers": [{"id": "s", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "matte"}, "transform": {"position": [160, 120]}}]}));
    let img = render(&point, 0.0);
    assert!(luma(px(&img, 160, 185)) > luma(px(&img, 160, 55)) + 60.0);
}

#[test]
fn materials_look_different() {
    let ball = |material: serde_json::Value, env: &str| {
        render(&scene(320, 240, json!({"environment": {"preset": env},
            "layers": [{"id": "s", "kind": "mesh", "mesh": {"type": "sphere", "radius": 90}, "material": material, "transform": {"position": [160, 120]}}]})), 0.0)
    };
    let spread = |img: &image::RgbaImage| {
        let v: Vec<f64> = (0..240).flat_map(|y| (0..320).map(move |x| (x, y))).filter(|&(x, y)| ((x as f64 - 160.0).powi(2) + (y as f64 - 120.0).powi(2)).sqrt() < 80.0).map(|(x, y)| luma(px(img, x, y))).collect();
        let max = v.iter().cloned().fold(0.0, f64::max);
        let min = v.iter().cloned().fold(255.0, f64::min);
        (max, min)
    };
    let (matte_max, _) = spread(&ball(json!({"preset": "matte", "color": "#808080"}), "studio"));
    let (chrome_max, chrome_min) = spread(&ball(json!({"preset": "chrome", "color": "#ffffff"}), "studio"));
    let (glossy_max, _) = spread(&ball(json!({"preset": "glossy", "color": "#808080"}), "studio"));
    assert!(chrome_max - chrome_min > 150.0, "chrome reflects the studio: {chrome_min}..{chrome_max}");
    assert!(glossy_max > matte_max + 25.0, "glossy highlights: {glossy_max} vs {matte_max}");
    // Gold metal tints its reflections.
    let gold = ball(json!({"preset": "metal", "color": "#ffc030"}), "studio");
    let c = (0..240).flat_map(|y| (0..320).map(move |x| (x, y))).map(|(x, y)| px(&gold, x, y)).max_by_key(|c| c[0] as u32 + c[1] as u32).unwrap();
    assert!(c[0] > c[2] + 60, "metal highlights take the colour: {c:?}");
    // Emissive shows with no light at all.
    let glow = render(&scene(320, 240, json!({"environment": {"preset": "none"}, "lights": [{"type": "ambient", "intensity": 0}],
        "layers": [{"id": "s", "kind": "mesh", "mesh": {"type": "sphere", "radius": 60}, "material": {"preset": "emissive", "color": "#ff2080"}, "transform": {"position": [160, 120]}}]})), 0.0);
    assert!(px(&glow, 160, 120)[0] > 240);
    // Half opacity and glass let the background through.
    let mut white = one(json!({"id": "s", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "glass"}, "transform": {"position": [160, 120]}}));
    white.settings.background = lahza_motion_core::value::Color::parse("#ff0000").unwrap();
    let glass = render(&white, 0.0);
    let c = px(&glass, 160, 120);
    assert!(c[0] > 150 && c[1] < 120, "glass shows the red behind it: {c:?}");
    let half = render(&one(json!({"id": "s", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "flat", "color": "#ffffff", "opacity": 0.5}, "transform": {"position": [160, 120]}})), 0.0);
    let c = px(&half, 160, 120);
    assert!((c[0] as i32 - 136).abs() <= 2, "{c:?}");
}

#[test]
fn segments_and_parts_take_their_colours() {
    let img = render(&one(json!({"id": "r", "kind": "mesh", "mesh": {"type": "torus", "radius": 80, "tube": 18}, "segments": 4, "gap": 10,
        "colors": ["#ff0000", "#00ff00", "#0000ff", "#ffff00"], "material": {"preset": "flat"}, "transform": {"position": [160, 120]}})), 0.0);
    // Clockwise from the top: up-right red, down-right green, down-left blue, up-left yellow.
    let d = 80.0 / std::f64::consts::SQRT_2;
    assert_eq!(px(&img, (160.0 + d) as u32, (120.0 - d) as u32), [255, 0, 0, 255]);
    assert_eq!(px(&img, (160.0 + d) as u32, (120.0 + d) as u32), [0, 255, 0, 255]);
    assert_eq!(px(&img, (160.0 - d) as u32, (120.0 + d) as u32), [0, 0, 255, 255]);
    assert_eq!(px(&img, (160.0 - d) as u32, (120.0 - d) as u32), [255, 255, 0, 255]);
    // The gaps at 0°, 90°, … are empty.
    assert_eq!(px(&img, 160, 40), BG);
    assert_eq!(px(&img, 240, 120), BG);
    // Parts: a slab turned sideways shows its side material.
    let slab = render(&one(json!({"id": "x", "kind": "mesh", "mesh": {"type": "extrude", "d": {"shape": "rect", "size": [120, 120]}, "depth": 120},
        "material": {"preset": "flat", "color": "#ff0000"}, "parts": {"side": {"color": "#0000ff"}}, "transform": {"position": [160, 120], "rotation_y": 45}})), 0.0);
    let reds = slab.pixels().filter(|p| p.0 == [255, 0, 0, 255]).count();
    let blues = slab.pixels().filter(|p| p.0 == [0, 0, 255, 255]).count();
    assert!(reds > 2000 && blues > 2000, "front {reds}, side {blues}");
}

#[test]
fn meshes_crossing_the_camera_are_clipped() {
    let mut p = one(json!({"id": "b", "kind": "mesh", "mesh": {"type": "box", "size": [400, 400], "depth": 2000}, "material": {"preset": "matte"}, "transform": {"position": [160, 120]}}));
    p.scenes[0].camera.dolly = lahza_motion_core::property::Property::Constant(0.0);
    let img = render(&p, 0.0);
    // The camera sits inside the box's depth: its walls fill the view
    // without panics or garbage.
    assert!(img.pixels().all(|p| p.0[3] == 255));
}

/// 1080p, 40 glossy meshes of a few thousand triangles each, 3 lights.
/// `cargo test -p lahza-motion-render --release -- --ignored --nocapture benchmark_meshes`
#[test]
#[ignore]
fn benchmark_meshes_1080p() {
    let mut layers = Vec::new();
    for i in 0..40 {
        let (x, y) = (160.0 + (i % 8) as f64 * 230.0, 140.0 + (i / 8) as f64 * 200.0);
        let mesh = match i % 4 {
            0 => json!({"type": "torus", "radius": 70, "tube": 22}),
            1 => json!({"type": "sphere", "radius": 75}),
            2 => json!({"type": "box", "size": [110, 110], "depth": 110, "bevel": 18}),
            _ => json!({"type": "extrude", "d": {"shape": "star", "size": 160, "sides": 5}, "depth": 40, "bevel": 6}),
        };
        layers.push(json!({"id": format!("m{i}"), "kind": "mesh", "mesh": mesh, "segments": if i % 4 == 0 { 4 } else { 1 },
            "colors": ["#ff3b5c", "#ffb020", "#2ec4ff", "#7b61ff"], "material": {"preset": "coated", "color": "#e0e0e0"},
            "transform": {"position": [x, y], "rotation_x": {"keys": [{"at": 0, "v": 0}, {"at": 2, "v": 360}]}, "rotation_y": 25 + i}}));
    }
    let mut p = scene(1920, 1080, json!({"layers": layers, "lights": [
        {"from": [-1, -1, -1]}, {"from": [1, -0.4, 1], "intensity": 0.7}, {"type": "point", "position": [960, 200, -400], "intensity": 0.5}]}));
    p.settings.duration = 2.0;
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let tris: usize = c.frame(0.0).layers.iter().filter_map(|l| match &l.content {
        Content::Mesh(m) => Some(lahza_motion_core::mesh::generate(&m.params).unwrap().tris.len()),
        _ => None,
    }).sum();
    for backend in [Backend::Gpu, Backend::Cpu] {
        let mut r = Renderer::new(None, RenderOptions { backend, allow_software_gpu: true, motion_blur: false, ..Default::default() });
        let label = r.backend_label();
        r.render(&c, 0.0);
        r.stats = Stats::default();
        let n = 10;
        let t = std::time::Instant::now();
        for i in 0..n {
            r.render(&c, 0.05 + i as f64 * 0.1);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
        eprintln!("{label}: {tris} triangles, {ms:.1} ms/frame (build {:.1} ms, raster {:.1} ms)", r.stats.build_ms / n as f64, r.stats.raster_ms / n as f64);
    }
}

#[test]
fn meshes_drawn_on_their_own_still_share_depth() {
    // The X of slabs again, with the red slab drawn on its own (an effect,
    // a blend mode, depth of field) and the blue one see-through.
    let slab = |id: &str, color: &str, turn: f64, extra: serde_json::Value| {
        let mut l = json!({"id": id, "kind": "mesh", "mesh": {"type": "box", "size": [200, 100], "depth": 4}, "material": {"preset": "flat", "color": color},
            "transform": {"position": [160, 120], "rotation_y": turn}});
        for (k, v) in extra.as_object().unwrap() {
            l[k] = v.clone();
        }
        l
    };
    let variants = [
        json!({"effects": [{"type": "brightness_contrast", "brightness": 0}]}),
        json!({"effects": [{"type": "blur", "radius": 0.2}]}),
    ];
    for extra in variants {
        for order in [0, 1] {
            let red = slab("a", "#ff0000", 30.0, extra.clone());
            let blue = slab("b", "#0000ff", -30.0, json!({}));
            let layers = if order == 0 { json!([red, blue]) } else { json!([blue, red]) };
            let img = render(&scene(320, 240, json!({"layers": layers})), 0.0);
            let (l, r) = (px(&img, 110, 120), px(&img, 210, 120));
            assert!(l[0] > 240 && l[2] < 15, "{extra} order {order}: left {l:?}");
            assert!(r[2] > 240 && r[0] < 15, "{extra} order {order}: right {r:?}");
        }
    }
    // A blend mode blends a mesh in front over the meshes behind it, and
    // hides nothing in front of it.
    for order in [0, 1] {
        let red = slab("a", "#ff0000", 30.0, json!({"blend": "lighten"}));
        let blue = slab("b", "#0000ff", -30.0, json!({}));
        let layers = if order == 0 { json!([red, blue]) } else { json!([blue, red]) };
        let img = render(&scene(320, 240, json!({"layers": layers})), 0.0);
        assert_eq!(px(&img, 110, 120), [255, 0, 255, 255], "order {order}");
        assert_eq!(px(&img, 210, 120), [0, 0, 255, 255], "order {order}");
    }
    // A half-transparent blue slab: in front (right) it tints the red
    // behind it; behind (left) the opaque red hides it.
    for order in [0, 1] {
        let red = slab("a", "#ff0000", 30.0, json!({}));
        let blue = slab("b", "#0000ff", -30.0, json!({"transform": {"position": [160, 120], "rotation_y": -30, "opacity": 0.5}}));
        let layers = if order == 0 { json!([red, blue]) } else { json!([blue, red]) };
        let img = render(&scene(320, 240, json!({"layers": layers})), 0.0);
        assert_eq!(px(&img, 110, 120), [255, 0, 0, 255], "order {order}");
        let r = px(&img, 210, 120);
        assert!((r[0] as i32 - 128).abs() <= 3 && (r[2] as i32 - 128).abs() <= 3, "order {order}: {r:?}");
    }
}

fn shadow_scene(floor: serde_json::Value, softness: f64) -> Project {
    scene(640, 400, json!({"camera": {"orbit": [0, 18]}, "lights": [{"from": [-0.8, -1.2, -0.5], "softness": softness}],
        "layers": [
            {"id": "bg", "kind": "shape", "shape": "rect", "size": [640, 400], "fill": {"gradient": "linear", "from": [0, -200], "to": [0, 200], "stops": [[0, "#e9e4da"], [1, "#c9c2b4"]]}, "transform": {"position": [320, 200]}},
            {"id": "floor", "kind": "mesh", "mesh": {"type": "plane", "size": [900, 700]}, "material": floor, "transform": {"position": [320, 300], "rotation_x": 90}},
            {"id": "ball", "kind": "mesh", "mesh": {"type": "sphere", "radius": 70}, "material": {"preset": "glossy", "color": "#ff3b5c"}, "transform": {"position": [240, 230]}},
            {"id": "ring", "kind": "mesh", "mesh": {"type": "torus", "radius": 70, "tube": 18}, "material": {"preset": "coated", "color": "#2d5bff"}, "transform": {"position": [430, 220], "rotation_y": 30}}
        ]}))
}

#[test]
#[ignore]
fn dump_shadows() {
    let out = std::env::var("LAHZA_MESH_OUT").unwrap_or_else(|_| "/tmp".into());
    for (name, floor, soft) in [("floor", json!({"preset": "matte", "color": "#e8e2d6"}), 0.35), ("catcher", json!({"preset": "shadow"}), 0.6), ("hard", json!({"preset": "matte", "color": "#e8e2d6"}), 0.0)] {
        let t = std::time::Instant::now();
        let img = render(&shadow_scene(floor, soft), 0.0);
        eprintln!("{name}: {:?}", t.elapsed());
        img.save(format!("{out}/shadow-{name}.png")).unwrap();
    }
}

#[test]
fn meshes_cast_soft_shadows() {
    let floor = json!({"preset": "matte", "color": "#e8e2d6"});
    let lit = render(&shadow_scene(floor.clone(), 0.35), 0.0);
    // Where the ball's shadow falls (behind it, away from the key on the
    // upper left) the floor is much darker than open floor.
    let shade = luma(px(&lit, 330, 280));
    let open = luma(px(&lit, 120, 360));
    assert!(open - shade > 50.0, "shadow {shade} vs open floor {open}");
    // Without shadows from that light the floor there is open floor.
    let mut p = shadow_scene(floor.clone(), 0.35);
    p.scenes[0].lights[0].shadow = Some(false);
    let off = render(&p, 0.0);
    assert!((luma(px(&off, 330, 280)) - luma(px(&off, 300, 360))).abs() < 25.0);
    // Softer shadows have a wider penumbra: more in-between pixels across
    // the shadow's edge.
    let edge = |img: &image::RgbaImage| (250..420).filter(|&x| { let l = luma(px(img, x, 285)); l > shade + 15.0 && l < open - 15.0 }).count();
    let (hard, soft) = (edge(&render(&shadow_scene(floor.clone(), 0.0), 0.0)), edge(&render(&shadow_scene(floor, 1.0), 0.0)));
    assert!(soft > hard + 4, "penumbra soft {soft} vs hard {hard}");
    // A shadow catcher is invisible except for the shadows: the 2D
    // background shows through, darkened only in the shadow.
    let catcher = render(&shadow_scene(json!({"preset": "shadow"}), 0.35), 0.0);
    let bg = |y: f64| 0xe9 as f64 + (0xc9 as f64 - 0xe9 as f64) * (y / 400.0);
    let open_c = px(&catcher, 120, 360);
    assert!((open_c[0] as f64 - bg(360.0)).abs() < 4.0, "open catcher shows the background: {open_c:?}");
    assert!(luma(px(&catcher, 330, 280)) < bg(280.0) - 40.0);
}

#[test]
fn gpu_matches_cpu_shadows_and_occluders() {
    let mut p = shadow_scene(json!({"preset": "matte", "color": "#e8e2d6"}), 0.5);
    p.scenes[0].lights.push(serde_json::from_value(json!({"type": "point", "position": [520, 80, -100], "intensity": 0.5, "softness": 0.1})).unwrap());
    p.scenes[0].layers.push(serde_json::from_value(json!({"id": "glow", "kind": "mesh", "mesh": {"type": "box", "size": [60, 60], "depth": 60, "bevel": 10},
        "material": {"preset": "glossy", "color": "#ffd23f"}, "effects": [{"type": "glow", "radius": 6}], "transform": {"position": [320, 250], "rotation_y": 30}})).unwrap());
    p.scenes[0].layers.push(serde_json::from_value(json!({"id": "catch", "kind": "mesh", "mesh": {"type": "plane", "size": [200, 200]}, "material": {"preset": "shadow"},
        "transform": {"position": [540, 300], "rotation_x": 90}})).unwrap());
    crate::tests::assert_gpu_matches_cpu_within(&p, &[0.0], 0.0005);
}

/// Glass over stripes: real refraction bends them (and frosts with roughness).
fn glass_scene(material: serde_json::Value) -> Project {
    let mut layers = vec![json!({"id": "bg", "kind": "shape", "shape": "rect", "size": [640, 400], "fill": "#f4f1ea", "transform": {"position": [320, 200]}})];
    for i in 0..16 {
        let fill = ["#ff3b5c", "#2d5bff", "#111111", "#ffd23f"][i % 4];
        layers.push(json!({"id": format!("stripe{i}"), "kind": "shape", "shape": "rect", "size": [18, 400], "fill": fill, "transform": {"position": [20 + i * 40, 200]}}));
    }
    layers.push(json!({"id": "t", "kind": "text", "text": "GLASS", "size": 90, "color": "#111111", "transform": {"position": [320, 340]}}));
    layers.push(json!({"id": "g", "kind": "mesh", "mesh": {"type": "sphere", "radius": 120}, "material": material, "transform": {"position": [220, 190]}}));
    layers.push(json!({"id": "c", "kind": "mesh", "mesh": {"type": "capsule", "radius": 50, "height": 260}, "material": {"preset": "glass", "roughness": 0.45}, "transform": {"position": [480, 190], "rotation": 30}}));
    scene(640, 400, json!({"layers": layers}))
}

#[test]
#[ignore]
fn dump_glass() {
    let out = std::env::var("LAHZA_MESH_OUT").unwrap_or_else(|_| "/tmp".into());
    let img = render(&glass_scene(json!({"preset": "glass"})), 0.0);
    img.save(format!("{out}/glass.png")).unwrap();
}

#[test]
fn glass_refracts_what_is_behind() {
    let clear = render(&glass_scene(json!({"preset": "glass"})), 0.0);
    let mut none = glass_scene(json!({"preset": "glass"}));
    none.scenes[0].layers.retain(|l| l.id != "g" && l.id != "c");
    let plain = render(&none, 0.0);
    // Through the sphere the stripes are bent: the row across it differs
    // from the plain stripes much more than tint and gloss alone would.
    let row = |img: &image::RgbaImage| (120..320).map(|x| px(img, x, 190)).collect::<Vec<_>>();
    let (a, b) = (row(&clear), row(&plain));
    let moved = a.iter().zip(&b).filter(|(p, q)| (0..3).map(|k| p[k].abs_diff(q[k]) as u32).sum::<u32>() > 120).count();
    assert!(moved > 40, "only {moved} pixels changed: no refraction");
    // Colours stay what is behind (red stays red, not grey).
    assert!(a.iter().any(|p| p[0] > 200 && p[1] < 120 && p[2] < 140), "the red stripes show through");
    // Frosted glass (the capsule) blurs: neighbouring pixels differ less
    // than the crisp stripes do.
    let contrast = |img: &image::RgbaImage, y: u32, x0: u32, x1: u32| (x0..x1).map(|x| luma(px(img, x + 1, y)) - luma(px(img, x, y))).map(f64::abs).sum::<f64>();
    let frosted = render(&glass_scene(json!({"preset": "glass"})), 0.0);
    assert!(contrast(&frosted, 190, 450, 510) < 0.35 * contrast(&plain, 190, 450, 510), "frosted glass blurs");
}

#[test]
fn gpu_matches_cpu_glass() {
    crate::tests::assert_gpu_matches_cpu_within(&glass_scene(json!({"preset": "glass", "color": "#e8f4ff", "ior": 1.6, "thickness": 90})), &[0.0], 0.0005);
}

#[test]
fn flat_3d_layers_share_the_mesh_depth_buffer() {
    // A red 3D rectangle and a blue slab crossing like an X: each is in
    // front on its own side, whatever the layer order.
    for order in [0, 1] {
        let card = json!({"id": "card", "kind": "shape", "shape": "rect", "size": [200, 100], "fill": "#ff0000", "three_d": true,
            "transform": {"position": [160, 120], "rotation_y": 30}});
        let slab = json!({"id": "slab", "kind": "mesh", "mesh": {"type": "box", "size": [200, 100], "depth": 4}, "material": {"preset": "flat", "color": "#0000ff"},
            "transform": {"position": [160, 120], "rotation_y": -30}});
        let layers = if order == 0 { json!([card, slab]) } else { json!([slab, card]) };
        let img = render(&scene(320, 240, json!({"layers": layers})), 0.0);
        assert_eq!(px(&img, 110, 120), [255, 0, 0, 255], "order {order}: left");
        assert_eq!(px(&img, 210, 120), [0, 0, 255, 255], "order {order}: right");
    }
    // A card only stands where its picture is: between two bars of a
    // 3D layer in front, the mesh behind shows.
    let bars = json!({"id": "bars", "kind": "shape", "shape": "path", "d": "M -100 -50 L -40 -50 L -40 50 L -100 50 Z M 40 -50 L 100 -50 L 100 50 L 40 50 Z",
        "fill": "#ff0000", "three_d": true, "transform": {"position": [160, 120], "z": -40}});
    let wall = json!({"id": "wall", "kind": "mesh", "mesh": {"type": "box", "size": [260, 160], "depth": 10}, "material": {"preset": "flat", "color": "#0000ff"},
        "transform": {"position": [160, 120], "z": 40}});
    let img = render(&scene(320, 240, json!({"layers": [wall, bars]})), 0.0);
    assert_eq!(px(&img, 160, 120), [0, 0, 255, 255], "the gap shows the mesh");
    assert_eq!(px(&img, 160 - 75, 120)[0], 255, "the bar in front");
    // A mesh with an effect (drawn on its own) is still hidden by a card.
    let mut blurred = json!({"id": "slab", "kind": "mesh", "mesh": {"type": "box", "size": [200, 100], "depth": 4}, "material": {"preset": "flat", "color": "#0000ff"},
        "effects": [{"type": "brightness_contrast", "brightness": 0}], "transform": {"position": [160, 120], "rotation_y": -30}});
    blurred["id"] = json!("slab2");
    let card = json!({"id": "card", "kind": "shape", "shape": "rect", "size": [200, 100], "fill": "#ff0000", "three_d": true,
        "transform": {"position": [160, 120], "rotation_y": 30}});
    let img = render(&scene(320, 240, json!({"layers": [card, blurred]})), 0.0);
    assert_eq!(px(&img, 110, 120), [255, 0, 0, 255]);
    assert_eq!(px(&img, 210, 120), [0, 0, 255, 255]);
}

#[test]
fn tilted_3d_layers_cut_through_each_other() {
    // Two flat 3D rectangles crossing like an X, no meshes at all.
    for order in [0, 1] {
        let a = json!({"id": "a", "kind": "shape", "shape": "rect", "size": [200, 100], "fill": "#ff0000", "three_d": true, "transform": {"position": [160, 120], "rotation_y": 30}});
        let b = json!({"id": "b", "kind": "shape", "shape": "rect", "size": [200, 100], "fill": "#0000ff", "three_d": true, "transform": {"position": [160, 120], "rotation_y": -30}});
        let layers = if order == 0 { json!([a, b]) } else { json!([b, a]) };
        let img = render(&scene(320, 240, json!({"layers": layers})), 0.0);
        assert_eq!(px(&img, 110, 120), [255, 0, 0, 255], "order {order}");
        assert_eq!(px(&img, 210, 120), [0, 0, 255, 255], "order {order}");
    }
    // Text on a card in the same tilted plane stays on top (paint order
    // breaks the tie).
    let card = json!({"id": "card", "kind": "shape", "shape": "rect", "size": [220, 120], "fill": "#202020", "three_d": true, "transform": {"position": [160, 120], "rotation_y": 35}});
    let text = json!({"id": "label", "kind": "shape", "shape": "rect", "size": [120, 40], "fill": "#ffffff", "three_d": true, "transform": {"position": [160, 120], "rotation_y": 35}});
    let img = render(&scene(320, 240, json!({"layers": [card, text]})), 0.0);
    assert_eq!(px(&img, 160, 120), [255, 255, 255, 255]);
}

#[test]
fn gpu_matches_cpu_cards() {
    let p = scene(320, 240, json!({"layers": [
        {"id": "wall", "kind": "mesh", "mesh": {"type": "box", "size": [260, 160], "depth": 10}, "material": {"preset": "glossy", "color": "#3355ff"}, "transform": {"position": [160, 120], "z": 40, "rotation_y": 20}},
        {"id": "card", "kind": "shape", "shape": "rect", "size": [200, 100], "radius": 12, "fill": "#ff3355", "three_d": true, "transform": {"position": [160, 120], "rotation_y": -25}},
        {"id": "word", "kind": "text", "text": "DEPTH", "size": 40, "color": "#ffffff", "three_d": true, "transform": {"position": [160, 120], "rotation_y": -25}},
        {"id": "glow", "kind": "mesh", "mesh": {"type": "torus", "radius": 70, "tube": 14}, "material": {"preset": "coated", "color": "#ffd23f"},
         "effects": [{"type": "glow", "radius": 4}], "transform": {"position": [160, 120], "rotation_x": 70}}
    ]}));
    crate::tests::assert_gpu_matches_cpu_within(&p, &[0.0], 0.001);
}

#[test]
fn two_tone_rings_colour_parts_per_segment() {
    // Front faces cycle red/green per segment; the sides stay blue.
    let img = render(&one(json!({"id": "r", "kind": "mesh", "mesh": {"type": "torus", "radius": 80, "tube": 20}, "segments": 2, "spans": [1, 3],
        "material": {"preset": "flat", "color": "#0000ff"}, "parts": {"front": {"colors": ["#ff0000", "#00ff00"]}},
        "transform": {"position": [160, 120]}})), 0.0);
    // Segment 0 spans 0–90° (up-right), segment 1 the other three quarters.
    let d = 80.0 / std::f64::consts::SQRT_2;
    assert_eq!(px(&img, (160.0 + d) as u32, (120.0 - d) as u32), [255, 0, 0, 255]);
    assert_eq!(px(&img, (160.0 - d) as u32, (120.0 + d) as u32), [0, 255, 0, 255]);
    assert_eq!(px(&img, (160.0 + d) as u32, (120.0 + d) as u32), [0, 255, 0, 255]);
    // Seen edge-on-ish, the outer side shows blue.
    let tilted = render(&one(json!({"id": "r", "kind": "mesh", "mesh": {"type": "torus", "radius": 80, "tube": 20}, "segments": 2,
        "material": {"preset": "flat", "color": "#0000ff"}, "parts": {"front": {"colors": ["#ff0000", "#00ff00"]}},
        "transform": {"position": [160, 120], "rotation_x": 75}})), 0.0);
    assert!(tilted.pixels().filter(|p| p.0 == [0, 0, 255, 255]).count() > 300);
}

fn wire_scene() -> Project {
    scene(640, 360, json!({"background": "#2a2c31", "camera": {"orbit": [20, 15]}, "layers": [
        {"id": "box", "kind": "mesh", "mesh": {"type": "box", "size": [140, 140], "depth": 140, "bevel": 20}, "material": {"preset": "wireframe"},
         "transform": {"position": [150, 180], "rotation_y": 25}},
        {"id": "torus", "kind": "mesh", "mesh": {"type": "torus", "radius": 90, "tube": 30}, "material": {"preset": "wireframe", "color": "#ffb020", "fill": "#3a3d44"},
         "transform": {"position": [340, 180], "rotation_x": 60}},
        {"id": "ball", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "glossy", "color": "#5fd4ff"}, "transform": {"position": [530, 180]}},
        {"id": "cage", "kind": "mesh", "mesh": {"type": "sphere", "radius": 95}, "material": {"preset": "wireframe", "wireframe": 1}, "transform": {"position": [530, 180]}}
    ]}))
}

#[test]
#[ignore]
fn dump_wireframe() {
    let out = std::env::var("LAHZA_MESH_OUT").unwrap_or_else(|_| "/tmp".into());
    render(&wire_scene(), 0.0).save(format!("{out}/wire.png")).unwrap();
}

#[test]
fn wireframes_draw_edges() {
    let img = render(&wire_scene(), 0.0);
    // The see-through box: thin light lines with the background between.
    let grey = img.pixels().filter(|p| p.0[0] > 200 && p.0[1] > 200 && p.0[2] > 200).count();
    assert!(grey > 1500, "wires drawn: {grey}");
    assert_eq!(px(&img, 150, 180), [0x2a, 0x2c, 0x31, 255], "inside the x-ray box is background");
    // The hidden-line torus: its fill shows between the orange wires.
    let fill = img.pixels().filter(|p| p.0 == [0x3a, 0x3d, 0x44, 255]).count();
    let orange = img.pixels().filter(|p| p.0[0] > 240 && p.0[1] > 160 && p.0[1] < 190 && p.0[2] < 60).count();
    assert!(fill > 3000 && orange > 1500, "fill {fill}, wires {orange}");
    // Quad diagonals are not drawn: a flat-shaded box face has only its outline.
    let face = render(&one(json!({"id": "b", "kind": "mesh", "mesh": {"type": "box", "size": [160, 160], "depth": 160}, "material": {"preset": "wireframe", "wireframe": 2, "fill": "#000000"}, "transform": {"position": [160, 120]}})), 0.0);
    let lit = |x0: u32, x1: u32, y: u32| (x0..x1).filter(|&x| face.get_pixel(x, y).0[0] > 100).count();
    assert_eq!(lit(100, 220, 120), 0, "no diagonal across the face");
    assert!(lit(30, 100, 120) >= 1, "the left edge");
}

#[test]
fn gpu_matches_cpu_wireframes() {
    crate::tests::assert_gpu_matches_cpu_within(&wire_scene(), &[0.0], 0.001);
}

/// A sphere of `material` under `lights`, in `environment`.
fn sphere_in(material: serde_json::Value, lights: serde_json::Value, environment: serde_json::Value) -> Project {
    scene(320, 240, json!({"layers": [{"id": "ball", "kind": "mesh", "mesh": {"type": "sphere", "radius": 90}, "material": material,
        "transform": {"position": [160, 120]}}], "lights": lights, "environment": environment}))
}

/// Linear 0.5 everywhere (sRGB 188), and no lights.
fn uniform() -> (serde_json::Value, serde_json::Value) {
    (json!([{"type": "ambient", "intensity": 0}]), json!({"preset": "none", "sky": "#bcbcbc", "horizon": "#bcbcbc", "ground": "#bcbcbc"}))
}

/// Mean of channel `c` over the sphere's disc (radius `r` around the centre).
fn disc_mean(img: &image::RgbaImage, r: f64, c: usize) -> f64 {
    let (mut sum, mut n) = (0.0, 0.0);
    for y in 0..240u32 {
        for x in 0..320u32 {
            if ((x as f64 - 160.0).powi(2) + (y as f64 - 120.0).powi(2)).sqrt() < r {
                sum += px(img, x, y)[c] as f64;
                n += 1.0;
            }
        }
    }
    sum / n
}

/// The furnace: white surfaces lit only by a uniform environment reflect
/// exactly what arrives, rough metals included (their light that single
/// scattering loses is given back), so they vanish against it.
#[test]
fn white_surfaces_vanish_in_a_uniform_environment() {
    let (lights, env) = uniform();
    for material in [
        json!({"preset": "metal", "color": "#ffffff", "roughness": 1}),
        json!({"preset": "metal", "color": "#ffffff", "roughness": 0.5}),
        json!({"preset": "matte", "color": "#ffffff"}),
        json!({"preset": "plastic", "color": "#ffffff", "roughness": 0.2}),
    ] {
        let img = render(&sphere_in(material.clone(), lights.clone(), env.clone()), 0.0);
        let mean = disc_mean(&img, 80.0, 1);
        assert!((mean - 188.0).abs() < 5.0, "{material}: mean {mean:.1}, environment 188");
    }
}

/// Pixels of the highlight (luma above `k` × the brightest) and their
/// spread (standard deviation) across x and y.
fn highlight_spread(img: &image::RgbaImage, k: f64) -> (f64, f64) {
    let max = img.pixels().map(|p| luma(p.0)).fold(0.0, f64::max);
    let pts: Vec<(f64, f64)> = img.enumerate_pixels().filter(|(_, _, p)| luma(p.0) > k * max).map(|(x, y, _)| (x as f64, y as f64)).collect();
    let n = pts.len() as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    ((pts.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>() / n).sqrt(), (pts.iter().map(|p| (p.1 - my).powi(2)).sum::<f64>() / n).sqrt())
}

/// Brushed metal: the grain runs around the mesh's axis (y), so a light's
/// highlight stretches across it, up and down the sphere; turned 90° it
/// stretches sideways.
#[test]
fn brushed_metal_stretches_highlights_across_the_grain() {
    let lights = json!([{"type": "directional", "from": [0, 0, -1], "intensity": 1.5}]);
    let env = json!({"preset": "none"});
    let spread = |m: serde_json::Value| highlight_spread(&render(&sphere_in(m, lights.clone(), env.clone()), 0.0), 0.5);
    let (px_, py_) = spread(json!({"preset": "metal", "color": "#ffffff", "roughness": 0.3}));
    assert!((px_ / py_ - 1.0).abs() < 0.2, "isotropic: round ({px_:.1} × {py_:.1})");
    let (bx, by) = spread(json!({"preset": "brushed", "color": "#ffffff"}));
    assert!(by > 1.8 * bx, "brushed: tall ({bx:.1} × {by:.1})");
    let (rx, ry) = spread(json!({"preset": "brushed", "color": "#ffffff", "anisotropy_rotation": 90}));
    assert!(rx > 1.8 * ry, "turned: wide ({rx:.1} × {ry:.1})");
}

/// Sheen lights a velvet's edges: brighter rim against the centre than the
/// same matte without it.
#[test]
fn sheen_brightens_the_rim() {
    let lights = json!([{"type": "directional", "from": [0, -0.3, -1]}]);
    let env = json!({"preset": "soft"});
    let rim_over_centre = |m: serde_json::Value| {
        let img = render(&sphere_in(m, lights.clone(), env.clone()), 0.0);
        let rim = (disc_mean(&img, 88.0, 1) * 88.0f64.powi(2) - disc_mean(&img, 80.0, 1) * 80.0f64.powi(2)) / (88.0f64.powi(2) - 80.0f64.powi(2));
        rim / disc_mean(&img, 30.0, 1)
    };
    let plain = rim_over_centre(json!({"preset": "matte", "color": "#802040"}));
    let velvet = rim_over_centre(json!({"preset": "velvet", "color": "#802040", "sheen_color": "#ffffff"}));
    assert!(velvet > plain * 1.3, "rim/centre: velvet {velvet:.2}, matte {plain:.2}");
}

/// `specular` sets how much a dielectric reflects (0: none) and
/// `specular_tint` colours it; `clearcoat_color` tints what is under a coat.
#[test]
fn specular_level_and_tints() {
    let lights = json!([{"type": "directional", "from": [0, 0, -1], "intensity": 0.5}]);
    let env = json!({"preset": "studio"});
    let shot = |m: serde_json::Value| render(&sphere_in(m, lights.clone(), env.clone()), 0.0);
    let off = shot(json!({"preset": "glossy", "color": "#000000", "clearcoat": 0, "specular": 0}));
    let on_ball = (0..240u32).flat_map(|y| (0..320u32).map(move |x| (x, y))).filter(|&(x, y)| ((x as f64 - 160.0).powi(2) + (y as f64 - 120.0).powi(2)).sqrt() < 85.0);
    let brightest = on_ball.map(|(x, y)| luma(px(&off, x, y))).fold(0.0, f64::max);
    assert!(brightest < 3.0, "no reflection at specular 0: {brightest}");
    let tinted = shot(json!({"preset": "glossy", "color": "#000000", "clearcoat": 0, "specular": 1, "specular_tint": "#ff2020", "roughness": 0.2}));
    let c = px(&tinted, 160, 120);
    assert!(c[0] > 60 && c[0] as f64 > 2.0 * c[1] as f64, "red reflection at the highlight: {c:?}");
    let candy = shot(json!({"preset": "coated", "color": "#ffffff", "clearcoat_color": "#ff3030"}));
    let c = px(&candy, 130, 150);
    assert!(c[0] as f64 > 2.0 * c[1] as f64, "red under the coat: {c:?}");
}

#[test]
fn gpu_matches_cpu_principled_materials() {
    let p = scene(640, 240, json!({"layers": [
        {"id": "spun", "kind": "mesh", "mesh": {"type": "cylinder", "radius": 60, "height": 50, "bevel": 6}, "material": {"preset": "brushed", "color": "#d0d4da", "anisotropy_rotation": 30},
         "transform": {"position": [90, 120], "rotation_x": 40}},
        {"id": "velvet", "kind": "mesh", "mesh": {"type": "sphere", "radius": 55}, "material": {"preset": "velvet", "color": "#5a1030", "sheen_color": "#ffc0d0"},
         "transform": {"position": [230, 120]}},
        {"id": "gold", "kind": "mesh", "mesh": {"type": "torus", "radius": 50, "tube": 18}, "material": {"preset": "metal", "color": "#ffc356", "specular_tint": "#ff8040", "roughness": 0.25},
         "transform": {"position": [370, 120], "rotation_x": 60}},
        {"id": "candy", "kind": "mesh", "mesh": {"type": "box", "size": [80, 80], "depth": 80, "bevel": 10}, "material": {"preset": "coated", "color": "#f0f0f0", "clearcoat_color": "#30a0ff", "specular": 0.8},
         "transform": {"position": [510, 120], "rotation_y": 30, "rotation_x": 20}}
    ]}));
    crate::tests::assert_gpu_matches_cpu_within(&p, &[0.0], 0.0002);
}

#[test]
#[ignore]
fn dump_principled() {
    let p = scene(960, 300, json!({"layers": [
        {"id": "spun", "kind": "mesh", "mesh": {"type": "cylinder", "radius": 90, "height": 40, "bevel": 8}, "material": {"preset": "brushed", "color": "#d0d4da"},
         "transform": {"position": [120, 150], "rotation_x": 55}},
        {"id": "velvet", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "velvet", "color": "#5a1030", "sheen_color": "#ffc0d0"},
         "transform": {"position": [330, 150]}},
        {"id": "gold", "kind": "mesh", "mesh": {"type": "torus", "radius": 70, "tube": 24}, "material": {"preset": "metal", "color": "#ffc356", "specular_tint": "#ff8040", "roughness": 0.25},
         "transform": {"position": [530, 150], "rotation_x": 60}},
        {"id": "candy", "kind": "mesh", "mesh": {"type": "box", "size": [110, 110], "depth": 110, "bevel": 14}, "material": {"preset": "coated", "color": "#f0f0f0", "clearcoat_color": "#30a0ff"},
         "transform": {"position": [720, 150], "rotation_y": 30, "rotation_x": 20}},
        {"id": "rough", "kind": "mesh", "mesh": {"type": "sphere", "radius": 70}, "material": {"preset": "metal", "color": "#ffffff", "roughness": 0.8},
         "transform": {"position": [880, 150]}}
    ]}));
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    cpu().render(&c, 0.0).save(std::env::var("LAHZA_MESH_OUT").unwrap_or_else(|_| "/tmp/principled.png".into())).unwrap();
}

/// Scene `background` and environment colours take keys: the backdrop
/// fades, and what the meshes reflect changes with it.
#[test]
fn background_and_environment_colours_animate() {
    let keys = |a: &str, b: &str| json!({"keys": [{"at": 0, "v": a}, {"at": 1, "v": b}]});
    let mut p = sphere_in(json!({"preset": "chrome", "color": "#ffffff"}), json!([{"type": "ambient", "intensity": 0}]),
        json!({"preset": "none", "sky": keys("#ff0000", "#0000ff"), "horizon": keys("#ff0000", "#0000ff"), "ground": keys("#ff0000", "#0000ff")}));
    p.scenes[0].background = Some(serde_json::from_value(keys("#000000", "#ffffff")).unwrap());
    let (a, b) = (render(&p, 0.0), render(&p, 1.0));
    assert_eq!(px(&a, 5, 5), [0, 0, 0, 255], "the backdrop starts black");
    assert_eq!(px(&b, 5, 5), [255, 255, 255, 255], "and ends white");
    let (ca, cb) = (px(&a, 160, 120), px(&b, 160, 120));
    assert!(ca[0] > 150 && ca[2] < 40 && cb[2] > 150 && cb[0] < 40, "the chrome reflects red, then blue: {ca:?} → {cb:?}");
}

/// A point light's `range`: it fades smoothly to nothing there; without
/// one it lights near and far alike (today's look).
#[test]
fn point_lights_fade_out_at_their_range() {
    let floor = |range: Option<f64>| {
        let mut light = json!({"type": "point", "position": [40, 120, -60], "intensity": 1.0, "shadow": false});
        if let Some(r) = range {
            light["range"] = json!(r);
        }
        scene(320, 240, json!({"layers": [{"id": "wall", "kind": "mesh", "mesh": {"type": "plane", "size": [2000, 2000]}, "material": {"preset": "matte", "color": "#ffffff"},
            "transform": {"position": [160, 120]}}], "lights": [light], "environment": {"preset": "none"}}))
    };
    let (open, ranged) = (render(&floor(None), 0.0), render(&floor(Some(220.0)), 0.0));
    let (near, far) = ((60, 120), (300, 120));
    assert!(luma(px(&open, far.0, far.1)) > 0.5 * luma(px(&open, near.0, near.1)), "no range: far still lit");
    assert!(luma(px(&ranged, near.0, near.1)) > 0.8 * luma(px(&open, near.0, near.1)), "in range: as before");
    assert!(luma(px(&ranged, far.0, far.1)) < 3.0, "beyond range: dark ({:?})", px(&ranged, far.0, far.1));
}

#[test]
fn gpu_matches_cpu_area_lights() {
    let p = scene(480, 240, json!({"layers": [
        {"id": "floor", "kind": "mesh", "mesh": {"type": "plane", "size": [2000, 2000]}, "material": {"preset": "matte", "color": "#d8d0c0"}, "transform": {"position": [240, 200], "rotation_x": 90}},
        {"id": "ball", "kind": "mesh", "mesh": {"type": "sphere", "radius": 60}, "material": {"preset": "plastic", "color": "#c03030", "roughness": 0.3}, "transform": {"position": [150, 140]}},
        {"id": "cube", "kind": "mesh", "mesh": {"type": "box", "size": [80, 80], "depth": 80}, "material": {"preset": "brushed", "color": "#d0d4da"}, "transform": {"position": [330, 160], "rotation_y": 30}}
    ], "lights": [
        {"type": "area", "position": [0, -200, -300], "size": [400, 150], "intensity": 1.2},
        {"type": "area", "position": [500, 0, -200], "aim": [300, 160, 0], "size": [120, 120], "shape": "disc", "color": "#a0c8ff", "range": 900}
    ], "environment": {"preset": "night"}}));
    crate::tests::assert_gpu_matches_cpu_within(&p, &[0.0], 0.0002);
}

/// An environment image lights and is reflected: a chrome ball shows its
/// red sky above and blue ground below; GPU and CPU agree; a missing image
/// is reported, not silently dark.
#[test]
fn environment_images_light_and_reflect() {
    let dir = std::env::temp_dir().join(format!("lahza-envimg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let hdr = dir.join("sky.hdr");
    crate::envmap::tests::write_hdr(&hdr, 0.0);
    let env = json!({"image": hdr.to_str().unwrap()});
    let p = sphere_in(json!({"preset": "metal", "color": "#ffffff", "roughness": 0}), json!([{"type": "ambient", "intensity": 0}]), env.clone());
    let img = render(&p, 0.0);
    let (top, bottom) = (px(&img, 160, 70), px(&img, 160, 170));
    assert!(top[0] > 150 && top[2] < 80, "sky above: {top:?}");
    assert!(bottom[2] > 150 && bottom[0] < 80, "ground below: {bottom:?}");
    let matte = sphere_in(json!({"preset": "matte", "color": "#ffffff"}), json!([{"type": "ambient", "intensity": 0}]), env);
    let m = render(&matte, 0.0);
    let (mt, mb) = (px(&m, 160, 50), px(&m, 160, 190));
    assert!(mt[0] > mt[2] && mb[2] > mb[0], "a matte ball takes the light from each side: {mt:?} {mb:?}");
    crate::tests::assert_gpu_matches_cpu_within(&p, &[0.0], 0.0002);
    crate::tests::assert_gpu_matches_cpu_within(&matte, &[0.0], 0.0002);
    let missing = sphere_in(json!({"preset": "matte"}), json!([]), json!({"image": dir.join("nope.hdr").to_str().unwrap()}));
    let c = Compiled::new(&missing);
    let mut r = cpu();
    r.render(&c, 0.0);
    assert!(r.dropped().iter().any(|d| d.contains("environment image")), "{:?}", r.dropped());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Writes a w × h checker (cells px, colours a and b) for map tests.
fn checker_png(path: &std::path::Path, w: u32, h: u32, cell: u32, a: [u8; 4], b: [u8; 4]) {
    image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(if (x / cell + y / cell) % 2 == 0 { a } else { b })).save(path).unwrap();
}

fn detail_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("lahza-detail-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Noise varies a surface's colour (seeded: the same seed, the same
/// pattern; another seed, another), and a colour map tiles across UVs.
#[test]
fn noise_and_maps_colour_surfaces() {
    let lights = json!([{"type": "ambient", "intensity": 1}]);
    let env = json!({"preset": "none"});
    let noisy = |seed: u32| render(&sphere_in(json!({"preset": "flat", "color": "#ffffff", "noise": {"type": "fbm", "scale": 30, "seed": seed, "color": "#ff0000"}}), lights.clone(), env.clone()), 0.0);
    let (a, a2, b) = (noisy(1), noisy(1), noisy(2));
    assert_eq!(a, a2, "seeded");
    assert_ne!(a, b, "another seed, another pattern");
    let greens: Vec<u8> = (60..180u32).map(|x| px(&a, x, 120)[1]).collect();
    let (lo, hi) = (*greens.iter().min().unwrap(), *greens.iter().max().unwrap());
    assert!(hi - lo > 60, "the noise moves the colour toward red: green {lo}..{hi}");
    // A checker map on a plane facing the camera: 4 cells across at uv
    // scale 1, 8 at scale 2.
    let dir = detail_dir("map");
    let tex = dir.join("check.png");
    checker_png(&tex, 64, 64, 16, [255, 255, 255, 255], [0, 0, 0, 255]);
    let plane = |scale: f64| {
        render(&scene(320, 240, json!({"layers": [{"id": "p", "kind": "mesh", "mesh": {"type": "plane", "size": [200, 200]},
            "material": {"preset": "flat", "color": "#ffffff", "map": tex.to_str().unwrap(), "uv": {"scale": [scale, scale]}},
            "transform": {"position": [160, 120]}}]})), 0.0)
    };
    let changes = |img: &image::RgbaImage| (62..258u32).filter(|&x| (px(img, x, 121)[0] > 128) != (px(img, x + 1, 121)[0] > 128)).count();
    let (one, two) = (changes(&plane(1.0)), changes(&plane(2.0)));
    assert_eq!(one, 3, "four cells across");
    assert_eq!(two, 7, "eight at twice the tiling");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Bump (a striped height map, or noise) bends the light on a flat wall
/// lit from the side; without it the wall is even.
#[test]
fn bumps_bend_the_light() {
    let dir = detail_dir("bump");
    let stripes = dir.join("stripes.png");
    image::RgbaImage::from_fn(64, 64, |x, _| {
        let v = (128.0 + 127.0 * (x as f64 / 64.0 * std::f64::consts::TAU * 4.0).sin()) as u8;
        image::Rgba([v, v, v, 255])
    })
    .save(&stripes)
    .unwrap();
    let wall = |material: serde_json::Value| {
        render(&scene(320, 240, json!({"layers": [{"id": "w", "kind": "mesh", "mesh": {"type": "plane", "size": [300, 220]}, "material": material, "transform": {"position": [160, 120]}}],
            "lights": [{"type": "directional", "from": [-1, 0, -0.4], "shadow": false}], "environment": {"preset": "none"}})), 0.0)
    };
    let spread = |img: &image::RgbaImage| {
        let v: Vec<f64> = (40..280u32).map(|x| luma(px(img, x, 120))).collect();
        v.iter().cloned().fold(0.0, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min)
    };
    let flat = spread(&wall(json!({"preset": "matte", "color": "#c0c0c0"})));
    let bumped = spread(&wall(json!({"preset": "matte", "color": "#c0c0c0", "bump_map": stripes.to_str().unwrap(), "bump": 20})));
    let noisy = spread(&wall(json!({"preset": "matte", "color": "#c0c0c0", "noise": {"scale": 20, "bump": 6}})));
    assert!(flat < 6.0, "even: {flat}");
    assert!(bumped > 40.0, "striped light: {bumped}");
    assert!(noisy > 20.0, "noisy light: {noisy}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Displacement reaches the silhouette: a displaced ball's outline is no
/// longer round.
#[test]
fn displacement_changes_the_silhouette() {
    let ball = |displace: serde_json::Value| {
        let mut l = json!({"id": "b", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "flat", "color": "#ffffff"}, "transform": {"position": [160, 120]}});
        if !displace.is_null() {
            l["displace"] = displace;
        }
        render(&scene(320, 240, json!({"layers": [l]})), 0.0)
    };
    let radii = |img: &image::RgbaImage| -> Vec<f64> {
        (0..36).map(|k| {
            let a = k as f64 * std::f64::consts::TAU / 36.0;
            (0..120).map(|r| r as f64).take_while(|r| {
                let (x, y) = ((160.0 + r * a.cos()) as u32, (120.0 + r * a.sin()) as u32);
                px(img, x, y)[0] > 128
            }).count() as f64
        }).collect()
    };
    let spread = |v: &[f64]| v.iter().cloned().fold(0.0, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min);
    let (round, rock) = (radii(&ball(serde_json::Value::Null)), radii(&ball(json!({"type": "fbm", "scale": 40, "amount": 12, "seed": 3}))));
    assert!(spread(&round) <= 3.0, "round: {round:?}");
    assert!(spread(&rock) >= 8.0, "rocky: {rock:?}");
}

/// The scene of `gpu_matches_cpu_surface_detail`: bumps, maps and
/// displacement on a ball, a box, a can and a ring.
fn detailed(dir: &std::path::Path) -> Project {
    let (tex, nrm) = (dir.join("check.png"), dir.join("normal.png"));
    checker_png(&tex, 32, 32, 8, [255, 200, 120, 255], [40, 60, 200, 255]);
    image::RgbaImage::from_fn(32, 32, |x, y| image::Rgba([(128.0 + 90.0 * ((x as f64) * 0.6).sin()) as u8, (128.0 + 90.0 * ((y as f64) * 0.6).cos()) as u8, 220, 255])).save(&nrm).unwrap();
    scene(640, 240, json!({"layers": [
        {"id": "rock", "kind": "mesh", "mesh": {"type": "sphere", "radius": 60}, "displace": {"type": "cellular", "scale": 30, "amount": 8},
         "material": {"preset": "matte", "color": "#a08060", "noise": {"type": "fbm", "scale": 15, "color": "#403020", "roughness": 0.3, "bump": 3}}, "transform": {"position": [90, 120]}},
        {"id": "tile", "kind": "mesh", "mesh": {"type": "box", "size": [110, 110], "depth": 110}, "material": {"preset": "plastic", "map": tex.to_str().unwrap(), "normal_map": nrm.to_str().unwrap(), "uv": {"scale": [2, 2], "rotation": 15}},
         "transform": {"position": [260, 120], "rotation_y": 30, "rotation_x": 20}},
        {"id": "can", "kind": "mesh", "mesh": {"type": "cylinder", "radius": 50, "height": 120}, "material": {"preset": "metal", "color": "#d0d0d0", "bump_map": tex.to_str().unwrap(), "bump": 4, "noise": {"type": "value", "scale": 25, "space": "world", "roughness": 0.2},
            "roughness_map": tex.to_str().unwrap(), "metallic_map": tex.to_str().unwrap()},
         "transform": {"position": [440, 120], "rotation_x": 20}},
        {"id": "ring", "kind": "mesh", "mesh": {"type": "torus", "radius": 50, "tube": 16}, "material": {"preset": "glossy", "color": "#ffffff", "map": tex.to_str().unwrap()}, "transform": {"position": [580, 120], "rotation_x": 50}}
    ]}))
}

#[test]
fn gpu_matches_cpu_surface_detail() {
    let dir = detail_dir("parity");
    crate::tests::assert_gpu_matches_cpu_within(&detailed(&dir), &[0.0], 0.0005);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Not a test (`--ignored --nocapture`): the seams between triangles in
/// the GPU's frame against the CPU's, measured on the CPU alone. A
/// hardware rasteriser has a triangle's corners on a grid of 1 / 256 of a
/// pixel, the CPU has them as they are; a sample that near an edge goes
/// to the other triangle, and each of a pixel's triangles is shaded at
/// the middle of the samples it won, so both are shaded elsewhere. How
/// many pixels of that scene differ by more than 3 levels between the
/// CPU's frame and the CPU's frame with its corners on such a grid; and
/// the same with every triangle of a pixel shaded at the pixel's middle,
/// where a sample changing hands moves no shading point.
#[test]
#[ignore]
fn measure_seams() {
    let dir = detail_dir("seams");
    let c = Compiled::new(&detailed(&dir));
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let frame = |steps: f64, middle: bool| {
        use std::sync::atomic::Ordering::Relaxed;
        crate::mesh3d::TEST_SEAMS.0.store(steps as u32, Relaxed);
        crate::mesh3d::TEST_SEAMS.1.store(middle, Relaxed);
        let img = crate::tests::cpu().render(&c, 0.0);
        crate::mesh3d::TEST_SEAMS.0.store(0, Relaxed);
        crate::mesh3d::TEST_SEAMS.1.store(false, Relaxed);
        img
    };
    let apart = |a: &image::RgbaImage, b: &image::RgbaImage| {
        let over = |x0: u32, x1: u32| (0..a.height()).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|(x, y)| (0..4).any(|k| a.get_pixel(*x, *y).0[k].abs_diff(b.get_pixel(*x, *y).0[k]) > 3)).count();
        (over(0, 640), [over(0, 165), over(165, 370), over(370, 515), over(515, 640)])
    };
    for middle in [false, true] {
        let exact = frame(0.0, middle);
        for steps in [256.0, 16.0] {
            let (all, each) = apart(&exact, &frame(steps, middle));
            eprintln!("corners on 1/{steps} px, shaded at {}: {all} px over 3 levels (the ball {}, the box {}, the can {}, the ring {})", if middle { "the pixel's middle" } else { "the middle of the samples won" }, each[0], each[1], each[2], each[3]);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A roughness map scales roughness by its green channel and a metallic map
/// metallic by its blue (glTF's metallic-roughness texture): where the map
/// is white the surface is as without it, where black it turns glossy (or
/// stops being metal).
#[test]
fn roughness_and_metallic_maps_scale_the_material() {
    let dir = detail_dir("pbr");
    let halves = dir.join("halves.png");
    // Left half black, right half white.
    image::RgbaImage::from_fn(64, 64, |x, _| image::Rgba(if x < 32 { [0, 0, 0, 255] } else { [255, 255, 255, 255] })).save(&halves).unwrap();
    let shot = |material: serde_json::Value| {
        scene(320, 240, json!({"layers": [{"id": "plate", "kind": "mesh", "mesh": {"type": "plane", "size": [280, 200]}, "material": material,
            "transform": {"position": [160, 120], "rotation_x": 35}}],
            "lights": [{"type": "directional", "from": [0.3, -1, -0.6], "intensity": 2}], "environment": {"preset": "studio"}}))
    };
    let path = halves.to_str().unwrap();
    let diff = |a: &image::RgbaImage, b: &image::RgbaImage, x0: u32, x1: u32| {
        let mut d = 0.0;
        for y in 60..180 {
            for x in x0..x1 {
                d += (luma(px(a, x, y)) - luma(px(b, x, y))).abs();
            }
        }
        d / ((x1 - x0) * 120) as f64
    };
    let rough = json!({"preset": "matte", "color": "#808890", "roughness": 0.9});
    let mut rough_mapped = rough.clone();
    rough_mapped["roughness_map"] = json!(path);
    let (plain, mapped) = (render(&shot(rough), 0.0), render(&shot(rough_mapped.clone()), 0.0));
    assert!(diff(&plain, &mapped, 175, 290) < 0.5, "white keeps the roughness: {}", diff(&plain, &mapped, 175, 290));
    assert!(diff(&plain, &mapped, 30, 145) > 3.0, "black makes it glossy: {}", diff(&plain, &mapped, 30, 145));
    let metal = json!({"preset": "metal", "color": "#c08040", "metallic": 1.0, "roughness": 0.4});
    let mut metal_mapped = metal.clone();
    metal_mapped["metallic_map"] = json!(path);
    let (plain, mapped) = (render(&shot(metal), 0.0), render(&shot(metal_mapped.clone()), 0.0));
    assert!(diff(&plain, &mapped, 175, 290) < 0.5, "white keeps the metal: {}", diff(&plain, &mapped, 175, 290));
    assert!(diff(&plain, &mapped, 30, 145) > 3.0, "black is not metal: {}", diff(&plain, &mapped, 30, 145));
    for m in [rough_mapped, metal_mapped] {
        crate::tests::assert_gpu_matches_cpu_within(&shot(m), &[0.0], 0.0005);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Tone mapping and exposure: AgX and filmic roll a hot light off into
/// a smooth falloff instead of the standard clip, exposure brightens; GPU
/// and CPU agree. Bloom spreads what is bright beyond its edge.
#[test]
fn looks_tone_map_and_bloom() {
    let shot = |look: serde_json::Value| {
        let mut s = json!({"layers": [{"id": "ball", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "matte", "color": "#ff8040"}, "transform": {"position": [160, 120]}}],
            "lights": [{"type": "directional", "from": [0, 0, -1], "intensity": 3, "shadow": false}], "environment": {"preset": "none"}});
        if !look.is_null() {
            s["look"] = look;
        }
        scene(320, 240, s)
    };
    let (standard, agx, filmic) = (render(&shot(serde_json::Value::Null), 0.0), render(&shot(json!({"tone": "agx"})), 0.0), render(&shot(json!({"tone": "filmic"})), 0.0));
    let c = |img: &image::RgbaImage| px(img, 160, 120);
    assert_ne!(c(&standard), c(&agx));
    assert_ne!(c(&standard), c(&filmic));
    // AgX desaturates the hot centre toward white more than standard.
    let sat = |p: [u8; 4]| p[0] as f64 - p[2] as f64;
    assert!(sat(c(&agx)) < sat(c(&standard)), "AgX {:?} vs standard {:?}", c(&agx), c(&standard));
    // Exposure: −2 stops is darker.
    let dark = render(&shot(json!({"exposure": -2})), 0.0);
    assert!(luma(c(&dark)) < luma(c(&standard)) - 30.0);
    // Bloom: light beyond the ball's edge.
    let bloom = render(&shot(json!({"bloom": {"threshold": 0.5, "radius": 30, "intensity": 1}})), 0.0);
    let outside = |img: &image::RgbaImage| luma(px(img, 160 + 90, 120));
    assert!(outside(&bloom) > outside(&standard) + 10.0, "bloom spreads: {} vs {}", outside(&bloom), outside(&standard));
    for look in [json!({"tone": "agx", "exposure": 0.5}), json!({"tone": "filmic"}), json!({"bloom": {"threshold": 0.6}})] {
        crate::tests::assert_gpu_matches_cpu_within(&shot(look), &[0.0], 0.0005);
    }
}

/// Liquids: drifting noise makes ripples move (frames differ) and a
/// drifting displacement moves the surface; the `liquid` preset ripples.
#[test]
fn drifting_noise_ripples() {
    let water = |t: f64, displace: bool| {
        let mut l = json!({"id": "w", "kind": "mesh", "mesh": {"type": "plane", "size": [300, 220]}, "material": {"preset": "liquid", "color": "#80c0ff", "noise": {"scale": 30, "bump": 4, "drift": [40, 0, 20]}},
            "transform": {"position": [160, 120], "rotation_x": 60}});
        if displace {
            l["displace"] = json!({"scale": 60, "amount": 10, "drift": [0, 30, 0]});
        }
        let mut p = scene(320, 240, json!({"layers": [l], "lights": [{"from": [-1, -1, -1]}], "environment": {"preset": "studio"}}));
        p.settings.duration = 4.0;
        render(&p, t)
    };
    assert_ne!(water(0.0, false), water(1.0, false), "the ripples move");
    assert_eq!(water(1.0, false), water(1.0, false), "deterministic");
    assert_ne!(water(0.0, true), water(1.0, true));
    let mut still = scene(320, 240, json!({"layers": [{"id": "w", "kind": "mesh", "mesh": {"type": "plane", "size": [300, 220]}, "material": {"preset": "liquid"}, "transform": {"position": [160, 120], "rotation_x": 60}}], "lights": [{"from": [-1, -1, -1]}]}));
    still.settings.duration = 4.0;
    let c = Compiled::new(&still);
    let lahza_motion_core::compile::Content::Mesh(m) = &c.frame(0.0).layers[0].content else { panic!() };
    assert!(m.materials[0].noise.is_some_and(|n| n.bump > 0.0), "the liquid preset ripples");
}

/// Volumes: a box of haze covers by its density (thicker, more opaque),
/// glows by its emission, scatters a light shining through it; casts no
/// shadow-map shadows; GPU and CPU agree.
#[test]
fn volumes_scatter_and_glow() {
    let haze = |density: f64, emission: Option<&str>| {
        let mut v = json!({"density": density, "color": "#ffffff"});
        if let Some(e) = emission {
            v["emission"] = json!(e);
            v["color"] = json!("#000000");
        }
        scene(320, 240, json!({"layers": [{"id": "haze", "kind": "mesh", "mesh": {"type": "box", "size": [160, 120], "depth": 160}, "material": {"volume": v}, "transform": {"position": [160, 120]}}],
            "lights": [{"type": "directional", "from": [0.3, -0.2, 1], "intensity": 1.5}], "environment": {"preset": "none"}}))
    };
    let alpha_of = |p: &Project| {
        let c = Compiled::new(p);
        let mut r = Renderer::new(None, RenderOptions { backend: Backend::Cpu, ..Default::default() });
        r.render(&c, 0.0);
        // The background is opaque: read coverage from brightness over black.
        let mut q = p.clone();
        q.settings.background = lahza_motion_core::value::Color::BLACK;
        let img = render(&q, 0.0);
        luma(px(&img, 160, 120))
    };
    let (thin, thick) = (alpha_of(&haze(0.3, None)), alpha_of(&haze(3.0, None)));
    assert!(thin > 5.0 && thick > thin * 1.5, "lit haze glows, more when thicker: {thin} vs {thick}");
    let glow = render(&haze(1.0, Some("#ff2000")), 0.0);
    assert!(px(&glow, 160, 120)[0] > px(&glow, 160, 120)[1] + 40, "an emissive volume glows its colour: {:?}", px(&glow, 160, 120));
    assert_eq!(px(&glow, 20, 20), px(&render(&scene(320, 240, json!({"layers": []})), 0.0), 20, 20), "outside it, the background");
    crate::tests::assert_gpu_matches_cpu_within(&haze(1.0, Some("#3080ff")), &[0.0], 0.0005);
    let mut cyl = haze(1.0, Some("#ff2000"));
    cyl.scenes[0].layers[0] = serde_json::from_value(json!({"id": "beam", "kind": "mesh", "mesh": {"type": "cylinder", "radius": 30, "height": 200}, "material": {"volume": {"density": 1, "emission": "#ff4000"}}, "transform": {"position": [160, 120], "rotation": 60}})).unwrap();
    crate::tests::assert_gpu_matches_cpu_within(&cyl, &[0.0], 0.0005);
}

/// A wall of 66 × 36 finely bevelled tiles is millions of triangles, but
/// one pooled mesh drawn 2376 times: the GPU's lists (instances of pooled
/// meshes) take it and still draw the meshes after it.
#[test]
fn a_wall_of_instanced_tiles_leaves_the_other_meshes_drawn() {
    let p = scene(1920, 1080, json!({"layers": [
        {"id": "wall", "kind": "instancer", "transform": {"position": [960, 540], "z": 300},
         "layout": {"type": "grid", "columns": 66, "rows": 36, "spacing": [130, 130]},
         "layers": [{"id": "tile", "kind": "mesh", "mesh": {"type": "box", "size": [120, 120], "depth": 40, "bevel": 30}, "detail": 2,
                     "material": {"preset": "glossy", "color": "#e8e4dc"}}]},
        {"id": "pipe", "kind": "mesh", "mesh": {"type": "torus", "radius": 120, "tube": 30}, "material": {"preset": "metal", "color": "#c08040"}, "transform": {"position": [500, 540]}},
        {"id": "rock", "kind": "mesh", "mesh": {"type": "sphere", "radius": 80}, "material": {"preset": "plastic", "color": "#d03734"}, "transform": {"position": [1300, 400]}}
    ]}));
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let state = c.frame(0.0);
    let mut r = cpu();
    let list = Builder { fonts: &mut r.fonts, images: &mut r.images, footage: &mut r.footage, meshes: &mut r.meshes, scale: 1.0, trace: None, sky: false, seed: 0, compact: true }.build(&state);
    let tiles = list.pool.iter().filter(|x| x.mesh.tris as usize == list.pool[0].mesh.tris as usize).count();
    let triangles: usize = list.pool.iter().map(|x| x.mesh.tris as usize).sum();
    assert!(triangles > 2 * 4_000_000, "the wall is over four million triangles: {}", triangles / 2);
    // (Each mesh twice: drawn, and as a caster of the list's shadow map.)
    assert_eq!(tiles, 2 * 66 * 36, "every tile is an instance");
    assert_eq!(list.pool.len(), 2 * (66 * 36 + 2), "and the pipe and the rock after them");
    assert_eq!(list.shadows.iter().map(|j| j.count).collect::<Vec<_>>(), [66 * 36 + 2]);
    assert!(r.meshes.warnings.is_empty() && r.meshes.dropped.is_empty(), "{:?} {:?}", r.meshes.warnings, r.meshes.dropped);
}

/// A jar's worth of glass bubbles under two shadow-casting lights: what
/// the shadow maps cost of building the frame's lists (run with
/// `--ignored --nocapture`). They are built on every core.
#[test]
#[ignore]
fn benchmark_shadow_maps_of_300_bubbles() {
    let mut layers = vec![json!({"id": "floor", "kind": "mesh", "mesh": {"type": "plane", "size": [1800, 1000]}, "material": {"preset": "matte"}, "transform": {"position": [480, 400], "rotation_x": 80}})];
    for i in 0..300 {
        layers.push(json!({"id": format!("b{i}"), "kind": "mesh", "mesh": {"type": "sphere", "radius": 14}, "material": {"preset": "glass"},
            "transform": {"position": [40 + (i % 30) * 30, 60 + (i / 30) * 40], "z": (i % 7) * 20}}));
    }
    let mut p = scene(960, 540, json!({"layers": layers}));
    p.scenes[0].lights = serde_json::from_value(json!([{"type": "directional", "from": [-0.4, -0.6, -1.0], "shadow": true}, {"type": "point", "position": [200, 100, -600], "shadow": true}])).unwrap();
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let state = c.frame(0.0);
    let mut r = cpu();
    // For the CPU's rasteriser (the maps built here, on every core) and
    // for the GPU's passes (it draws them: here only their frames).
    for compact in [false, false, false, true, true, true] {
        let t = std::time::Instant::now();
        let list = Builder { fonts: &mut r.fonts, images: &mut r.images, footage: &mut r.footage, meshes: &mut r.meshes, scale: 0.56, trace: None, sky: false, seed: 0, compact }.build(&state);
        eprintln!("{}: lists {:?}, of which shadow maps {:?} ({} for the GPU to draw)", if compact { "gpu" } else { "cpu" }, t.elapsed(), std::mem::take(&mut r.meshes.shadowing), list.shadows.len());
    }
}

/// A GPU renderer whose meshes go through the hardware visibility pass
/// and the mesh pool: on the device's 8x where it has it, else at 4x
/// (Mesa's software Vulkan). None without a GPU or without either.
fn vis_gpu() -> Option<Renderer> {
    let allow = std::env::var_os("LAHZA_MOTION_SOFTWARE_GPU").is_some();
    crate::gpu::TEST_VIS_AT_4X.with(|t| t.set(true));
    let r = Renderer::new(None, RenderOptions { backend: Backend::Gpu, allow_software_gpu: allow, ..Default::default() });
    crate::gpu::TEST_VIS_AT_4X.with(|t| t.set(false));
    (r.is_gpu() && r.gpu.as_ref().is_some_and(|g| g.has_vis())).then_some(r)
}

/// Mean and largest difference over the pixels' channels.
fn difference(a: &image::RgbaImage, b: &image::RgbaImage) -> (f64, u8) {
    let (mut sum, mut worst) = (0u64, 0u8);
    for (x, y) in a.pixels().zip(b.pixels()) {
        for k in 0..4 {
            let d = x.0[k].abs_diff(y.0[k]);
            sum += d as u64;
            worst = worst.max(d);
        }
    }
    (sum as f64 / (a.width() * a.height() * 4) as f64, worst)
}

/// Meshes drawn through the hardware visibility pass and the mesh pool
/// are the meshes the CPU draws (edges aside, where a device's samples
/// are not the CPU's).
#[test]
fn the_visibility_pass_draws_the_showcase() {
    let Some(mut gpu) = vis_gpu() else { return };
    let c = Compiled::new(&showcase());
    let (a, b) = (gpu.render(&c, 0.0), cpu().render(&c, 0.0));
    let (mean, _) = difference(&a, &b);
    assert!(mean < 1.0, "mean difference {mean:.3}");
}

/// Shadow maps drawn by the GPU from its mesh pool shade as the CPU's
/// maps do: a directional and a point light, soft and hard, onto a floor
/// and onto each other.
#[test]
fn gpu_drawn_shadow_maps_shade_as_the_cpus() {
    let Some(mut gpu) = vis_gpu() else { return };
    let mut cpu = cpu();
    for softness in [0.0, 0.5] {
        let mut p = shadow_scene(json!({"preset": "matte", "color": "#e8e2d6"}), softness);
        p.scenes[0].lights.push(serde_json::from_value(json!({"type": "point", "position": [520, 80, -100], "intensity": 0.5, "softness": 0.1, "shadow": true})).unwrap());
        let c = Compiled::new(&p);
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        let (a, b) = (gpu.render(&c, 0.0), cpu.render(&c, 0.0));
        // In the ball's shadow on the floor, and beside it in the light.
        let lum = |img: &image::RgbaImage, x: u32, y: u32| img.get_pixel(x, y).0[..3].iter().map(|v| *v as f64).sum::<f64>() / 3.0;
        let darkest = |img: &image::RgbaImage| (300..380u32).flat_map(|y| (60..600u32).map(move |x| (x, y))).map(|(x, y)| lum(img, x, y)).fold(f64::INFINITY, f64::min);
        assert!(darkest(&b) < lum(&b, 600, 390) - 30.0, "the CPU's frame has a shadow on the floor");
        assert!((darkest(&a) - darkest(&b)).abs() < 12.0, "softness {softness}: darkest floor {} on the GPU, {} on the CPU", darkest(&a), darkest(&b));
        let (mean, _) = difference(&a, &b);
        assert!(mean < 1.2, "softness {softness}: mean difference {mean:.3}");
        // Where they differ by much is edges (of meshes at 4x, of shadows
        // whose maps' frames differ a little): few pixels.
        let off = a.pixels().zip(b.pixels()).filter(|(x, y)| (0..3).any(|k| x.0[k].abs_diff(y.0[k]) > 24)).count();
        assert!(off < (640 * 400) / 50, "softness {softness}: {off} pixels differ by more than 24");
    }
    assert!(gpu.dropped().is_empty() && gpu.warnings().is_empty(), "{:?} {:?}", gpu.dropped(), gpu.warnings());
}

/// With the hardware pass a wall of instanced tiles and the meshes after
/// it are all drawn (the frame is the CPU's, edges aside).
#[test]
fn the_visibility_pass_draws_a_tile_wall_and_its_neighbours() {
    let Some(mut gpu) = vis_gpu() else { return };
    let p = scene(640, 360, json!({"lights": [{"from": [-0.4, -0.6, -1.0]}], "layers": [
        {"id": "wall", "kind": "instancer", "transform": {"position": [320, 180], "z": 200},
         "layout": {"type": "grid", "columns": 24, "rows": 12, "spacing": [30, 30]},
         "layers": [{"id": "tile", "kind": "mesh", "mesh": {"type": "box", "size": [26, 26], "depth": 10, "bevel": 3}, "material": {"preset": "glossy", "color": "#e8e4dc"}}]},
        {"id": "pipe", "kind": "mesh", "mesh": {"type": "torus", "radius": 60, "tube": 16}, "material": {"preset": "metal", "color": "#c08040"}, "transform": {"position": [180, 180]}},
        {"id": "rock", "kind": "mesh", "mesh": {"type": "sphere", "radius": 40}, "material": {"preset": "plastic", "color": "#d03734"}, "transform": {"position": [460, 150]}}
    ]}));
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let (a, b) = (gpu.render(&c, 0.0), cpu().render(&c, 0.0));
    let red = a.get_pixel(460, 150).0;
    assert!(red[0] > red[2] + 60, "the rock is drawn: {red:?}");
    let (mean, _) = difference(&a, &b);
    assert!(mean < 1.5, "mean difference {mean:.3}");
}

/// Lists for the GPU's passes carry their shadow maps as jobs (a header
/// and the casters' rows), not as texels rasterised here.
#[test]
fn lists_for_the_gpu_leave_their_shadow_maps_to_it() {
    let mut p = shadow_scene(json!({"preset": "matte", "color": "#e8e2d6"}), 0.5);
    p.scenes[0].lights.push(serde_json::from_value(json!({"type": "point", "position": [520, 80, -100], "intensity": 0.5, "shadow": true})).unwrap());
    let c = Compiled::new(&p);
    let state = c.frame(0.0);
    let mut r = cpu();
    let mut build = |compact: bool| Builder { fonts: &mut r.fonts, images: &mut r.images, footage: &mut r.footage, meshes: &mut r.meshes, scale: 1.0, trace: None, sky: false, seed: 0, compact }.build(&state);
    let (cpu_list, gpu_list) = (build(false), build(true));
    assert!(cpu_list.shadows.is_empty());
    assert_eq!(gpu_list.shadows.len(), 2, "a map per shadow-casting light");
    for job in &gpu_list.shadows {
        assert_eq!(job.count, 3, "the floor, the ball and the ring cast");
        let kind = gpu_list.mesh[job.header as usize][0];
        assert!(kind == 2.0 || kind == 3.0, "a map for the GPU: {kind}");
    }
    assert_eq!(gpu_list.shadows[0].casters, gpu_list.shadows[1].casters, "the list's maps share its casters' rows");
    // Each caster's mesh is the pool's to place.
    let first = gpu_list.shadows[0].casters;
    assert_eq!(gpu_list.pool.iter().filter(|r| r.row >= first && r.row < first + 3 * crate::mesh3d::CROWS as u32).count(), 3);
    // Two 1024² maps are half a million rows of texels the CPU's list holds.
    assert!(cpu_list.mesh.len() > gpu_list.mesh.len() + 400_000, "{} rows for the CPU, {} for the GPU", cpu_list.mesh.len(), gpu_list.mesh.len());
}

/// What slangc makes of `slang_mesh::KERNEL` for a generator `wave` (a
/// dome over a grid of `WAVE_CELLS` cells, params size and height), written
/// by hand: Slang's names for the globals, its binding attributes, the
/// author's values written as bits. `bad`: point 7 is not a number and
/// triangle 5 names a point the mesh does not have.
fn wave_kernel(out: lahza_motion_core::slang_mesh::Outputs, bad: bool) -> String {
    let normal = if out.normals { "wave_normal(i, t, size, height)" } else { "vec3<f32>(0.0)" };
    let uv = if out.uvs { "vec2<f32>(f32(i % (CELLS + 1u)), f32(i / (CELLS + 1u))) / f32(CELLS)" } else { "vec2<f32>(0.0)" };
    let segment = if out.segments { "((i / 2u) % CELLS) * 3u / CELLS" } else { "0u" };
    let (bad_point, bad_triangle) = if bad { ("if i == 7u { let z = f32(u_mesh_0.counts_0.w); v.y = z / z; }", "if i == 5u { k.z = 99999u; }") } else { ("", "") };
    format!(
        r#"
struct LahzaMeshPass_std140_0 {{
    @align(16) counts_0 : vec4<u32>,
    @align(16) time_0 : vec4<f32>,
    @align(16) params_0 : array<vec4<f32>, i32(8)>,
}};
@binding(0) @group(0) var<uniform> u_mesh_0 : LahzaMeshPass_std140_0;
@binding(1) @group(0) var<storage, read_write> b_mesh_0 : array<vec4<u32>>;

const CELLS: u32 = {WAVE_CELLS}u;

fn wave_grid(i: u32) -> vec2<f32> {{
    let n = CELLS + 1u;
    return vec2<f32>(f32(i % n), f32(i / n)) / f32(CELLS) * 2.0 - 1.0;
}}
fn wave_position(i: u32, t: f32, size: f32, height: f32) -> vec3<f32> {{
    let g = wave_grid(i);
    return vec3<f32>(g * size * 0.5, -height * (1.0 + 0.5 * t) * (1.0 - g.x * g.x) * (1.0 - g.y * g.y));
}}
fn wave_normal(i: u32, t: f32, size: f32, height: f32) -> vec3<f32> {{
    let g = wave_grid(i);
    let h = -height * (1.0 + 0.5 * t);
    let slope = vec2<f32>(-2.0 * g.x * (1.0 - g.y * g.y), -2.0 * g.y * (1.0 - g.x * g.x)) * h / (size * 0.5);
    return vec3<f32>(slope, -1.0) * 3.0;
}}
fn wave_triangle(j: u32) -> vec3<u32> {{
    let n = CELLS + 1u;
    let q = j / 2u;
    let a = (q / CELLS) * n + q % CELLS;
    if j % 2u == 0u {{
        return vec3<u32>(a, a + n, a + 1u);
    }}
    return vec3<u32>(a + 1u, a + n, a + n + 1u);
}}

@compute @workgroup_size(64, 1, 1)
fn lahza_mesh(@builtin(global_invocation_id) id : vec3<u32>) {{
    let i = id.x;
    let t = u_mesh_0.time_0.x;
    let size = u_mesh_0.params_0[0].x;
    let height = u_mesh_0.params_0[0].y;
    if u_mesh_0.counts_0.w == 0u {{
        if i >= u_mesh_0.counts_0.x {{
            return;
        }}
        var v = wave_position(i, t, size, height);
        {bad_point}
        let n = {normal};
        let w = {uv};
        let at = u_mesh_0.counts_0.z + i * 2u;
        b_mesh_0[at] = vec4<u32>(bitcast<vec3<u32>>(v), bitcast<u32>(w.x));
        b_mesh_0[at + 1u] = vec4<u32>(bitcast<vec3<u32>>(n), bitcast<u32>(w.y));
    }} else {{
        if i >= u_mesh_0.counts_0.y {{
            return;
        }}
        var k = wave_triangle(i);
        {bad_triangle}
        let s = {segment};
        b_mesh_0[u_mesh_0.counts_0.z + u_mesh_0.counts_0.x * 2u + i] = vec4<u32>(k, s);
    }}
}}
"#
    )
}

const WAVE_CELLS: u32 = 40;

/// The generator `wave_kernel` stands for, as a layer's mesh at local
/// time `t`: its kernel for the GPU and, for the CPU (there is no library
/// to call), the mesh `SlangShape::generate` makes of the same values.
fn wave_shape(out: lahza_motion_core::slang_mesh::Outputs, two_sided: bool, t: f32, kernel: Option<&str>) -> lahza_motion_core::slang_mesh::SlangShape {
    use lahza_motion_core::slang_mesh::{Generated, Kernel, SlangShape};
    let (size, height) = (360.0f32, 90.0f32);
    let (cells, n) = (WAVE_CELLS, WAVE_CELLS + 1);
    let grid = |i: u32| [(i % n) as f32 / cells as f32 * 2.0 - 1.0, (i / n) as f32 / cells as f32 * 2.0 - 1.0];
    let (mut pos, mut nor, mut uv, mut tri, mut seg) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for i in 0..n * n {
        let g = grid(i);
        let h = -height * (1.0 + 0.5 * t);
        pos.extend([g[0] * size * 0.5, g[1] * size * 0.5, h * (1.0 - g[0] * g[0]) * (1.0 - g[1] * g[1])]);
        if out.normals {
            let k = h / (size * 0.5);
            nor.extend([-2.0 * g[0] * (1.0 - g[1] * g[1]) * k * 3.0, -2.0 * g[1] * (1.0 - g[0] * g[0]) * k * 3.0, -3.0]);
        }
        if out.uvs {
            uv.extend([(i % n) as f32 / cells as f32, (i / n) as f32 / cells as f32]);
        }
    }
    for j in 0..cells * cells * 2 {
        let q = j / 2;
        let a = (q / cells) * n + q % cells;
        tri.extend(if j % 2 == 0 { [a, a + n, a + 1] } else { [a + 1, a + n, a + n + 1] });
        if out.segments {
            seg.push((q % cells) * 3 / cells);
        }
    }
    let mut shape = SlangShape {
        function: "wave".into(),
        call: lahza_motion_core::slang::Linker::default().export("lahza_mesh_wave_test", String::new),
        vertices: n * n,
        triangles: cells * cells * 2,
        params: vec![size, height],
        time: t,
        animated: true,
        outputs: out,
        two_sided,
        bounds: Some([[-180.0, -180.0, -150.0], [180.0, 180.0, 0.0]]),
        gpu: Some(Arc::new(Kernel::stand_in("wave", kernel.unwrap_or(&wave_kernel(out, false))))),
        generated: Default::default(),
    };
    shape.generated = Generated::of(shape.assemble(&pos, &nor, &uv, &tri, &seg).unwrap());
    shape
}

/// A lit scene whose one mesh layer is `shape`, at `turn` degrees about y.
fn wave_states(shape: lahza_motion_core::slang_mesh::SlangShape, turn: f64) -> Vec<lahza_motion_core::compile::FrameState> {
    use lahza_motion_core::compile::Content;
    let p = scene(
        640,
        400,
        json!({"lights": [{"type": "ambient", "intensity": 0.25}, {"type": "directional", "from": [-0.5, -0.7, -1.0], "intensity": 1.0, "shadow": true}],
        "layers": [
            {"id": "floor", "kind": "mesh", "mesh": {"type": "plane", "size": [900, 700]}, "material": {"preset": "matte", "color": "#d8d2c6"}, "transform": {"position": [320, 200], "z": 60}},
            {"id": "wave", "kind": "mesh", "mesh": {"type": "plane", "size": [10, 10]}, "colors": ["#ff3b5c", "#ffd23f", "#2ec4ff"],
             "material": {"preset": "plastic"}, "transform": {"position": [320, 200], "rotation_y": turn, "rotation_x": 20}}]}),
    );
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let mut state = c.frame(0.0);
    for layer in state.layers.iter_mut().filter(|l| &*l.id == "wave") {
        let Content::Mesh(m) = &mut layer.content else { panic!("a mesh layer") };
        let mut params = (*m.params).clone();
        params.shape = lahza_motion_core::mesh::MeshShape::Slang(shape.clone());
        m.params = Arc::new(params);
    }
    vec![state]
}

/// A Slang mesh the GPU generates in its mesh pool is the mesh the CPU
/// generates and uploads: with the author's normals, UVs and segments and
/// without (smooth normals from the faces, planar UVs), open and closed
/// (which side of a triangle is out), over time; and its shadow.
#[test]
fn the_gpu_generates_slang_meshes_in_its_pool() {
    use lahza_motion_core::slang_mesh::Outputs;
    let (Some(mut gpu), Some(mut cpu)) = (vis_gpu(), vis_gpu()) else { return };
    // The same GPU raster, the mesh from the CPU.
    cpu.meshes.gpu_geometry = false;
    let all = Outputs { normals: true, uvs: true, segments: true };
    let mut frames = 0;
    let mut shown = Vec::new();
    for (out, two_sided, turn) in [(Outputs::default(), true, 0.0), (all, false, 0.0), (all, false, 180.0), (Outputs { segments: true, ..Default::default() }, false, 25.0)] {
        for t in [0.0f32, 1.0] {
            let states = wave_states(wave_shape(out, two_sided, t, None), turn);
            let (a, b) = (gpu.try_render_states(&states).unwrap(), cpu.try_render_states(&states).unwrap());
            frames += 1;
            let (mean, worst) = difference(&a, &b);
            assert!(mean < 0.02 && worst <= 24, "{out:?} two-sided {two_sided} turned {turn} at {t}: mean difference {mean:.4}, worst {worst}");
            let floor = a.get_pixel(40, 200).0;
            shown.push(a.pixels().filter(|p| (0..3).any(|k| p.0[k].abs_diff(floor[k]) > 40)).count());
        }
    }
    // The mesh is there (not empty frames alike): seen from behind, the
    // closed one is culled, and only its shadow shows.
    assert!(shown[0] > 4000 && shown[2] > 4000 && shown[6] > 4000 && shown[4] > 100 && shown[4] * 4 < shown[2], "pixels of the mesh and its shadow: {shown:?}");
    let ((generated, _), (none, uploads)) = (gpu.gpu.as_ref().unwrap().pool_counts(), cpu.gpu.as_ref().unwrap().pool_counts());
    assert_eq!((generated, none), (frames, 0), "a mesh generated per frame on one, none on the other");
    assert!(uploads >= frames, "{uploads} uploads");
    assert!(gpu.dropped().is_empty() && gpu.warnings().is_empty(), "{:?} {:?}", gpu.dropped(), gpu.warnings());
    // Over time the mesh changes (the frames above were not one picture).
    let at = |r: &mut Renderer, t: f32| r.try_render_states(&wave_states(wave_shape(all, false, t, None), 0.0)).unwrap();
    assert!(difference(&at(&mut gpu, 0.0), &at(&mut gpu, 1.0)).0 > 0.5);
}

/// What the CPU reports of a generated mesh (a value that is not a
/// number, a triangle naming a point the mesh does not have) the GPU
/// reports too, once the frame is back; the rest of the mesh is drawn.
#[test]
fn a_gpu_generated_mesh_reports_what_is_wrong_with_it() {
    use lahza_motion_core::slang_mesh::Outputs;
    let Some(mut gpu) = vis_gpu() else { return };
    let out = Outputs::default();
    let good = gpu.try_render_states(&wave_states(wave_shape(out, true, 0.0, None), 0.0)).unwrap();
    assert!(gpu.dropped().is_empty(), "{:?}", gpu.dropped());
    let bad = gpu.try_render_states(&wave_states(wave_shape(out, true, 0.5, Some(&wave_kernel(out, true))), 0.0)).unwrap();
    let dropped = gpu.dropped();
    let n = (WAVE_CELLS + 1) * (WAVE_CELLS + 1);
    assert_eq!(
        dropped,
        [
            "slang mesh 'wave': 1 of its points have a position, normal or UV that is not a number (the first is point 7); they are drawn at the origin".to_string(),
            format!("slang mesh 'wave': 1 of its triangles name points it does not have (the first is wave_triangle(5), past the {n} vertices); they are not drawn"),
        ]
    );
    let floor = bad.get_pixel(40, 200).0;
    let drawn = |img: &image::RgbaImage| img.pixels().filter(|p| (0..3).any(|k| p.0[k].abs_diff(floor[k]) > 40)).count();
    assert!(drawn(&bad) * 10 > drawn(&good) * 8, "{} pixels of the bad mesh, {} of the good", drawn(&bad), drawn(&good));
}

/// A kernel this GPU does not take as WGSL is not a lost mesh: the CPU
/// generates it, and the render says so once.
#[test]
fn a_kernel_the_gpu_refuses_falls_back_to_the_cpu() {
    use lahza_motion_core::slang_mesh::Outputs;
    let (Some(mut gpu), Some(mut cpu)) = (vis_gpu(), vis_gpu()) else { return };
    cpu.meshes.gpu_geometry = false;
    let out = Outputs { normals: true, ..Default::default() };
    for t in [0.0, 1.0] {
        let states = wave_states(wave_shape(out, true, t, Some("fn lahza_mesh() { this is not WGSL }")), 0.0);
        let (a, b) = (gpu.try_render_states(&states).unwrap(), cpu.try_render_states(&states).unwrap());
        assert_eq!(difference(&a, &b), (0.0, 0), "at {t}");
    }
    assert_eq!(gpu.gpu.as_ref().unwrap().pool_counts().0, 0);
    assert_eq!(gpu.warnings(), ["slang mesh 'wave': its GPU kernel is not WGSL this GPU takes (compilation failed); the CPU generates it"]);
    assert!(gpu.dropped().is_empty(), "{:?}", gpu.dropped());
}

/// Which meshes the GPU generates: Slang generators whose layer gives
/// `bounds`, with nothing moving their points afterwards. The others come
/// from the CPU as before.
#[test]
fn only_meshes_the_cpu_need_not_see_are_generated_on_the_gpu() {
    use lahza_motion_core::mesh::MeshShape;
    let shape = wave_shape(Default::default(), true, 0.0, None);
    let states = wave_states(shape.clone(), 0.0);
    let lahza_motion_core::compile::Content::Mesh(m) = &states[0].layers.iter().find(|l| &*l.id == "wave").unwrap().content else { panic!() };
    assert!(m.params.gpu_generator().is_some());
    let with = |change: &dyn Fn(&mut lahza_motion_core::mesh::MeshParams)| {
        let mut p = (*m.params).clone();
        change(&mut p);
        p.gpu_generator().is_some()
    };
    let slang = |p: &mut lahza_motion_core::mesh::MeshParams, change: &dyn Fn(&mut lahza_motion_core::slang_mesh::SlangShape)| {
        if let MeshShape::Slang(s) = &mut p.shape {
            change(s)
        }
    };
    assert!(!with(&|p| slang(p, &|s| s.bounds = None)), "no bounds: the CPU measures the points");
    assert!(!with(&|p| slang(p, &|s| s.gpu = None)), "no kernel");
    assert!(!with(&|p| slang(p, &|s| s.triangles = 0)), "nothing to generate");
    assert!(!with(&|p| slang(p, &|s| s.params = vec![0.0; 33])), "more params than the kernel's uniform holds");
    assert!(!with(&|p| p.displace = Some((lahza_motion_core::mesh::Displacement::Image("h.png".into()), 4.0))), "displaced on the CPU");
    assert!(!with(&|p| p.shape = MeshShape::Sphere { radius: 40.0 }), "not Slang");
}

/// With slangc: a project's own generators, run by the GPU as the kernel
/// slangc makes of them, draw the meshes the CPU generates from the same
/// functions (animated, with and without the author's normals, UVs and
/// segments, open and closed).
#[test]
fn the_gpu_runs_the_projects_generators() {
    if lahza_motion_core::slang::compiler().is_err() {
        return;
    }
    let (Some(mut gpu), Some(mut cpu)) = (vis_gpu(), vis_gpu()) else { return };
    cpu.meshes.gpu_geometry = false;
    let mut p = scene(
        640,
        400,
        json!({"lights": [{"type": "ambient", "intensity": 0.25}, {"type": "directional", "from": [-0.5, -0.7, -1.0], "intensity": 1.0, "shadow": true}],
        "layers": [
            {"id": "floor", "kind": "mesh", "mesh": {"type": "plane", "size": [900, 700]}, "material": {"preset": "matte", "color": "#d8d2c6"}, "transform": {"position": [320, 200], "z": 60}},
            {"id": "dome", "kind": "mesh", "colors": ["#ff3b5c", "#ffd23f", "#2ec4ff"], "material": {"preset": "plastic"},
             "mesh": {"type": "slang", "function": "dome", "vertices": 1681, "triangles": 3200, "animated": true, "normals": true, "uvs": true, "segments": true, "one_sided": true,
                      "params": {"size": 240, "height": 70}, "bounds": [[-120, -120, -140], [120, 120, 0]]},
             "transform": {"position": [190, 200], "rotation_x": 20}},
            {"id": "plain", "kind": "mesh", "material": {"preset": "plastic", "color": "#7b61ff"},
             "mesh": {"type": "slang", "function": "dome", "vertices": 1681, "triangles": 3200, "animated": true,
                      "params": {"size": 240}, "bounds": [[-120, -120, -140], [120, 120, 0]]},
             "transform": {"position": [450, 200], "rotation_y": -25}}]}),
    );
    p.shaders.push(lahza_motion_core::slang::Shader {
        name: "geo".into(),
        source: "
struct dome_params { float size = 200; float height = 90; }
static const uint CELLS = 40;
float2 dome_grid(uint i) { uint n = CELLS + 1; return float2(float(i % n), float(i / n)) / float(CELLS) * 2.0 - 1.0; }
float3 dome_position(uint i, float t, dome_params p) {
    float2 g = dome_grid(i);
    return float3(g * p.size * 0.5, -p.height * (1.0 + 0.5 * t) * (1.0 - g.x * g.x) * (1.0 - g.y * g.y));
}
float3 dome_normal(uint i, float t, dome_params p) {
    float2 g = dome_grid(i);
    float h = -p.height * (1.0 + 0.5 * t);
    return float3(float2(-2.0 * g.x * (1.0 - g.y * g.y), -2.0 * g.y * (1.0 - g.x * g.x)) * h / (p.size * 0.5), -1.0) * 3.0;
}
float2 dome_uv(uint i, float t, dome_params p) { return dome_grid(i) * 0.5 + 0.5; }
uint3 dome_triangle(uint j, float t, dome_params p) {
    uint n = CELLS + 1, q = j / 2;
    uint a = (q / CELLS) * n + q % CELLS;
    return (j % 2 == 0) ? uint3(a, a + n, a + 1) : uint3(a + 1, a + n, a + n + 1);
}
uint dome_segment(uint j, float t, dome_params p) { return ((j / 2) % CELLS) * 3 / CELLS; }
"
        .into(),
    });
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    for t in [0.0, 0.5, 1.0] {
        let (a, b) = (gpu.render(&c, t), cpu.render(&c, t));
        let (mean, worst) = difference(&a, &b);
        assert!(mean < 0.05 && worst <= 32, "at {t}: mean difference {mean:.4}, worst {worst}");
        let floor = a.get_pixel(40, 380).0;
        let shown = a.pixels().filter(|p| (0..3).any(|k| p.0[k].abs_diff(floor[k]) > 40)).count();
        assert!(shown > 8000, "at {t}: {shown} pixels of the meshes");
    }
    let ((generated, _), (none, uploads)) = (gpu.gpu.as_ref().unwrap().pool_counts(), cpu.gpu.as_ref().unwrap().pool_counts());
    assert_eq!((generated, none), (6, 0), "two meshes generated a frame on one, none on the other");
    assert!(uploads >= 6, "{uploads} uploads");
    assert!(gpu.dropped().is_empty() && gpu.warnings().is_empty(), "{:?} {:?}", gpu.dropped(), gpu.warnings());
}

/// With slangc: a deformer the GPU runs as the kernel slangc makes of it
/// moves a mesh as the CPU does (subdivided, along the normals its copies
/// share, shaded from the moved faces), rasterised and path traced; the
/// mesh before the move is uploaded once, and the tracer takes the moved
/// one, and a generated one, from the GPU's mesh pool.
#[test]
fn the_gpu_runs_the_projects_deformers() {
    if lahza_motion_core::slang::compiler().is_err() {
        return;
    }
    let (Some(mut gpu), Some(mut cpu)) = (vis_gpu(), vis_gpu()) else { return };
    cpu.meshes.gpu_geometry = false;
    let mut p = scene(
        640,
        400,
        json!({"lights": [{"type": "ambient", "intensity": 0.25}, {"type": "directional", "from": [-0.5, -0.7, -1.0], "intensity": 1.0, "shadow": true}],
        "layers": [
            {"id": "floor", "kind": "mesh", "mesh": {"type": "plane", "size": [900, 700]}, "material": {"preset": "matte", "color": "#d8d2c6"}, "transform": {"position": [320, 200], "z": 60}},
            {"id": "blob", "kind": "mesh", "material": {"preset": "plastic", "color": "#ff3b5c"},
             "mesh": {"type": "box", "size": [150, 150], "depth": 150, "bevel": 12},
             "deform": {"function": "swell", "animated": true, "subdivide": 2, "reach": 40, "params": {"amount": 30}},
             "transform": {"position": [190, 200], "rotation_x": 25, "rotation_y": 30}},
            {"id": "ridge", "kind": "mesh", "material": {"preset": "plastic", "color": "#2ec4ff"},
             "mesh": {"type": "slang", "function": "ridge", "vertices": 441, "triangles": 800, "animated": true, "bounds": [[-110, -110, -60], [110, 110, 0]]},
             "transform": {"position": [460, 200], "rotation_x": 20}}]}),
    );
    p.shaders.push(lahza_motion_core::slang::Shader {
        name: "geo".into(),
        source: "
struct swell_params { float amount = 10; }
float3 swell(float3 p, float3 n, float t, swell_params q) { return p + n * q.amount * (0.6 + 0.4 * sin(p.x * 0.05 + t * 3.0)); }
static const uint CELLS = 20;
float3 ridge_position(uint i, float t) {
    uint n = CELLS + 1;
    float2 g = float2(float(i % n), float(i / n)) / float(CELLS) * 2.0 - 1.0;
    return float3(g * 110.0, -50.0 * (1.0 + 0.2 * t) * (1.0 - g.x * g.x) * (1.0 - g.y * g.y));
}
uint3 ridge_triangle(uint j, float t) {
    uint n = CELLS + 1, q = j / 2;
    uint a = (q / CELLS) * n + q % CELLS;
    return (j % 2 == 0) ? uint3(a, a + n, a + 1) : uint3(a + 1, a + n, a + n + 1);
}
"
        .into(),
    });
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    for t in [0.0, 0.5, 1.0] {
        let (a, b) = (gpu.render(&c, t), cpu.render(&c, t));
        let (mean, worst) = difference(&a, &b);
        assert!(mean < 0.05 && worst <= 32, "at {t}: mean difference {mean:.4}, worst {worst}");
        let floor = a.get_pixel(40, 380).0;
        let shown = a.pixels().filter(|p| (0..3).any(|k| p.0[k].abs_diff(floor[k]) > 40)).count();
        assert!(shown > 8000, "at {t}: {shown} pixels of the meshes");
    }
    // Two meshes made on the GPU a frame; the box before its move went
    // up once, with the floor.
    let ((generated, uploads), (none, _)) = (gpu.gpu.as_ref().unwrap().pool_counts(), cpu.gpu.as_ref().unwrap().pool_counts());
    assert_eq!((generated, uploads, none), (6, 2, 0), "meshes the GPU made and meshes uploaded");
    assert!(gpu.dropped().is_empty() && gpu.warnings().is_empty(), "{:?} {:?}", gpu.dropped(), gpu.warnings());
    // Path traced: the tracer takes both from the pool (the CPU never
    // makes them), and the frames are the CPU's meshes' but for the noise
    // a point's last bits move.
    if !gpu.can_trace() {
        return;
    }
    for r in [&mut gpu, &mut cpu] {
        r.set_path(Some(crate::pt::TraceOptions { spp: 16, bounces: 3, ..Default::default() }));
    }
    let (a, b) = (gpu.render(&c, 0.5), cpu.render(&c, 0.5));
    let (mean, _) = difference(&a, &b);
    assert!(mean < 1.0, "traced: mean difference {mean:.4}");
    let (generated, uploads) = gpu.gpu.as_ref().unwrap().pool_counts();
    assert_eq!((generated, uploads), (8, 2), "the traced frame's two meshes were made in the pool too");
    assert!(gpu.dropped().is_empty() && gpu.warnings().is_empty(), "{:?} {:?}", gpu.dropped(), gpu.warnings());
}

/// With slangc: a generated mesh with a deformer is the GPU's all the way
/// (generated in its pool, readied for the deformer there, moved), and is
/// the mesh the CPU makes: copies of one point move along one normal, so
/// a seam between two faces stays closed. And a deformer that moves a
/// point to a value that is not a number has its mesh refused, as on the
/// CPU.
#[test]
fn the_gpu_moves_the_meshes_it_generates() {
    if lahza_motion_core::slang::compiler().is_err() {
        return;
    }
    let (Some(mut gpu), Some(mut cpu)) = (vis_gpu(), vis_gpu()) else { return };
    cpu.meshes.gpu_geometry = false;
    let roof = |deform: serde_json::Value| {
        json!({"id": "roof", "kind": "mesh", "material": {"preset": "plastic", "color": "#2ec4ff"},
            "mesh": {"type": "slang", "function": "roof", "vertices": 8, "triangles": 4, "animated": true, "normals": true, "bounds": [[-120, -80, -80], [120, 80, 0]]},
            "deform": deform, "transform": {"position": [320, 210], "rotation_x": 35, "rotation_y": 20}})
    };
    let project = |layer: serde_json::Value| {
        let mut p = scene(
            640,
            400,
            json!({"lights": [{"type": "ambient", "intensity": 0.3}, {"type": "directional", "from": [-0.5, -0.7, -1.0], "intensity": 1.0}],
            "layers": [{"id": "floor", "kind": "mesh", "mesh": {"type": "plane", "size": [900, 700]}, "material": {"preset": "matte", "color": "#d8d2c6"}, "transform": {"position": [320, 200], "z": 120}}, layer]}),
        );
        p.shaders.push(lahza_motion_core::slang::Shader {
            name: "geo".into(),
            source: "
// Two faces meeting along the ridge x = 0, each with its own four points
// and its own normal: the ridge's points are there twice.
float3 roof_position(uint i, float t) {
    uint k = i % 4;
    float side = i < 4 ? -1.0 : 1.0;
    float x = (k == 0 || k == 3) ? 0.0 : side * 110.0;
    float y = (k < 2) ? -70.0 : 70.0;
    return float3(x, y, x == 0.0 ? -60.0 - 10.0 * t : 0.0);
}
float3 roof_normal(uint i, float t) { return normalize(float3(i < 4 ? -60.0 : 60.0, 0.0, -110.0)); }
uint3 roof_triangle(uint j, float t) {
    uint b = (j / 2) * 4;
    uint3 k = (j % 2 == 0) ? uint3(0, 1, 2) : uint3(0, 2, 3);
    return (j < 2) ? uint3(b + k.x, b + k.y, b + k.z) : uint3(b + k.x, b + k.z, b + k.y);
}
struct puff_params { float amount = 10; }
float3 puff(float3 p, float3 n, float t, puff_params q) { return p + n * q.amount * (1.0 + 0.5 * t); }
// (Bends more where the points are further out: flat faces show it only
// once they are subdivided.)
struct bend_params { float amount = 10; }
float3 bend(float3 p, float3 n, float t, bend_params q) { return p + n * q.amount * sin(p.x * 0.04 + t) * cos(p.y * 0.05); }
// (The root of a negative number: not a number on the CPU and the GPU.)
float3 broken(float3 p, float3 n, float t) { return p * sqrt(-1.0 - p.x * p.x); }
"
            .into(),
        });
        p
    };
    let c = Compiled::new(&project(roof(json!({"function": "puff", "animated": true, "reach": 40, "params": {"amount": 20}}))));
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    for t in [0.0, 0.5, 1.0] {
        let (a, b) = (gpu.render(&c, t), cpu.render(&c, t));
        if let Ok(dir) = std::env::var("LAHZA_MOTION_DUMP") {
            a.save(format!("{dir}/roof-gpu-{t}.png")).unwrap();
            b.save(format!("{dir}/roof-cpu-{t}.png")).unwrap();
        }
        let (mean, worst) = difference(&a, &b);
        assert!(mean < 0.05 && worst <= 32, "at {t}: mean difference {mean:.4}, worst {worst}");
        let floor = a.get_pixel(40, 380).0;
        let shown = a.pixels().filter(|p| (0..3).any(|k| p.0[k].abs_diff(floor[k]) > 40)).count();
        assert!(shown > 8000, "at {t}: {shown} pixels of the roof");
    }
    // A frame: the roof generated, and moved; the floor went up once.
    let ((generated, uploads), (none, _)) = (gpu.gpu.as_ref().unwrap().pool_counts(), cpu.gpu.as_ref().unwrap().pool_counts());
    assert_eq!((generated, uploads, none), (6, 1, 0), "meshes the GPU made and meshes uploaded");
    assert!(gpu.dropped().is_empty() && gpu.warnings().is_empty(), "{:?} {:?}", gpu.dropped(), gpu.warnings());
    // Subdivided for the deformer on the GPU too: every triangle in four,
    // twice, with the midpoints two triangles share moved as one.
    let fine = Compiled::new(&project(roof(json!({"function": "bend", "animated": true, "subdivide": 2, "reach": 40, "params": {"amount": 20}}))));
    assert!(fine.errors.is_empty(), "{:?}", fine.errors);
    let (Some(mut gpu), Some(mut cpu)) = (vis_gpu(), vis_gpu()) else { return };
    cpu.meshes.gpu_geometry = false;
    for t in [0.0, 0.7] {
        let (a, b) = (gpu.render(&fine, t), cpu.render(&fine, t));
        if let Ok(dir) = std::env::var("LAHZA_MOTION_DUMP") {
            a.save(format!("{dir}/fine-gpu-{t}.png")).unwrap();
            b.save(format!("{dir}/fine-cpu-{t}.png")).unwrap();
        }
        let (mean, worst) = difference(&a, &b);
        assert!(mean < 0.05 && worst <= 32, "subdivided, at {t}: mean difference {mean:.4}, worst {worst}");
    }
    let (generated, uploads) = gpu.gpu.as_ref().unwrap().pool_counts();
    assert_eq!((generated, uploads), (4, 1), "the subdivided roof was generated and moved on the GPU");
    assert!(gpu.dropped().is_empty() && gpu.warnings().is_empty(), "{:?} {:?}", gpu.dropped(), gpu.warnings());
    // A generated mesh whose deformer returns what is not a number: the GPU refuses it
    // whole, and says so once the frame is back.
    let broken = Compiled::new(&project(roof(json!({"function": "broken", "reach": 10}))));
    assert!(broken.errors.is_empty(), "{:?}", broken.errors);
    let a = gpu.render(&broken, 0.0);
    let floor = a.get_pixel(40, 380).0;
    assert!(a.pixels().filter(|p| (0..3).any(|k| p.0[k].abs_diff(floor[k]) > 40)).count() < 200, "the broken roof is not drawn");
    gpu.render(&broken, 0.5);
    assert!(gpu.dropped().iter().any(|e| e.contains("deform 'broken'") && e.contains("not a number") && e.contains("not drawn")), "{:?}", gpu.dropped());
    // A box whose deformer returns what is not a number: refused whole, and said so.
    let Some(mut gpu) = vis_gpu() else { return };
    let bad = Compiled::new(&project(json!({"id": "bad", "kind": "mesh", "material": {"preset": "plastic", "color": "#ff3b5c"},
        "mesh": {"type": "box", "size": [150, 150], "depth": 150}, "deform": {"function": "broken", "reach": 10}, "transform": {"position": [320, 200]}})));
    assert!(bad.errors.is_empty(), "{:?}", bad.errors);
    let a = gpu.render(&bad, 0.0);
    let floor = a.get_pixel(40, 380).0;
    assert!(a.pixels().filter(|p| (0..3).any(|k| p.0[k].abs_diff(floor[k]) > 40)).count() < 200, "the broken box is not drawn");
    assert!(gpu.dropped().iter().any(|e| e.contains("broken") && e.contains("not a number")), "{:?}", gpu.dropped());
}

/// A ground plane that reaches behind the camera has no box on screen, and
/// still hides what is behind it across pictures of their own: with depth
/// of field every 3D layer is one (blurred by its depth), and a sky drawn
/// as a card after the meshes must not show over the far ground.
#[test]
fn a_ground_that_crosses_the_camera_hides_the_sky_behind_it() {
    let p = scene(320, 240, json!({"camera": {"fov": 40.0, "orbit": [0, 6], "aperture": 0.08},
        "lights": [{"type": "ambient", "intensity": 1.0}],
        "layers": [
            {"id": "sky", "kind": "shape", "shape": "rect", "size": [40000, 8000], "fill": "#2050ff", "three_d": true, "transform": {"position": [160, 120], "z": 6000}},
            {"id": "ground", "kind": "mesh", "mesh": {"type": "plane", "size": [20000, 6000]}, "material": {"preset": "flat", "color": "#c8a078"},
             "transform": {"position": [160, 200], "z": 1500, "rotation_x": 90}}
        ]}));
    let c = Compiled::new(&p);
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let img = crate::tests::cpu().render(&c, 0.0);
    // Every row from the horizon down is ground: none is the sky's blue.
    let blue = |x: u32, y: u32| {
        let q = img.get_pixel(x, y).0;
        q[2] > q[0].saturating_add(40)
    };
    let horizon = (0..240).find(|&y| !blue(160, y)).expect("the ground shows");
    assert!(horizon > 20 && horizon < 200, "the horizon is at row {horizon}");
    let sky_below = (horizon..240).filter(|&y| blue(160, y) || blue(40, y) || blue(280, y)).count();
    assert_eq!(sky_below, 0, "rows of sky under the horizon (row {horizon})");
}

/// A GPU shadow map's frame takes each caster's span from its box and
/// from the ball its points are in: never narrower than the points
/// themselves (whatever turns and stretches the mesh), never wider than
/// the box, and across a ball's diagonal the ball's own width where the
/// box alone is √3 times it.
#[test]
fn a_casters_span_holds_its_points_and_is_no_wider_than_its_box() {
    use crate::mesh3d::CasterBox;
    use lahza_motion_core::space::Mat4;
    let mut seed = 0x2545f491u32;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f64 / u32::MAX as f64
    };
    let span = |pts: &[[f64; 3]], mv: &Mat4, d: [f64; 3]| {
        pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            let q = mv.apply(p[0], p[1], p[2]);
            let x = q[0] * d[0] + q[1] * d[1] + q[2] * d[2];
            (lo.min(x), hi.max(x))
        })
    };
    let caster = |pts: &[[f64; 3]], mv: &Mat4, round: bool| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in pts {
            for k in 0..3 {
                (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]));
            }
        }
        let reach = pts.iter().map(|p| (0..3).map(|k| (p[k] - (lo[k] + hi[k]) * 0.5).powi(2)).sum::<f64>()).fold(0.0, f64::max).sqrt();
        CasterBox::new(lo, hi, round.then_some(reach), mv)
    };
    for _ in 0..200 {
        let pts: Vec<[f64; 3]> = (0..40).map(|_| [next() * 80.0 - 30.0, next() * 20.0 - 5.0, next() * 140.0 - 90.0]).collect();
        let mv = Mat4::translate(next() * 500.0, next() * 300.0, next() * 900.0)
            .then(Mat4::rotate_x(next() * 360.0))
            .then(Mat4::rotate_y(next() * 360.0))
            .then(Mat4::rotate_z(next() * 360.0))
            .then(Mat4::scale(0.2 + next() * 3.0, 0.2 + next() * 3.0, if next() < 0.2 { -1.0 } else { 0.2 + next() * 3.0 }));
        let d = {
            let v = [next() - 0.5, next() - 0.5, next() - 0.5];
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let (truth, with, boxed) = (span(&pts, &mv, d), caster(&pts, &mv, true).span(d), caster(&pts, &mv, false).span(d));
        assert!(with.0 <= truth.0 + 1e-6 && with.1 >= truth.1 - 1e-6, "the span {with:?} leaves out points of {truth:?}");
        assert!(with.0 >= boxed.0 - 1e-9 && with.1 <= boxed.1 + 1e-9, "the span {with:?} is wider than the box's {boxed:?}");
    }
    // A ball of radius 50 seen across its box's diagonal.
    let ball: Vec<[f64; 3]> = (0..2000)
        .map(|_| {
            let (z, a) = (next() * 2.0 - 1.0, next() * std::f64::consts::TAU);
            let r = (1.0 - z * z).sqrt();
            [50.0 * r * a.cos(), 50.0 * r * a.sin(), 50.0 * z]
        })
        .collect();
    let d = [1.0 / 3f64.sqrt(); 3];
    let width = |s: (f64, f64)| s.1 - s.0;
    let (with, boxed) = (width(caster(&ball, &Mat4::IDENTITY, true).span(d)), width(caster(&ball, &Mat4::IDENTITY, false).span(d)));
    assert!((with - 100.0).abs() < 1.0, "a ball of 100 across spans {with}");
    assert!(boxed > 170.0, "its box alone spans {boxed}");
}

/// A point light's GPU-drawn map frames its casters nearly as the CPU's
/// does from their points (`CasterBox::seen_from`): a caster in front of
/// the light by its box and no wider than its ball is seen; one around
/// the light by its triangles wholly in front, as the CPU leaves out one
/// with a point behind the light; one whose points are not at hand by its
/// box cut at the light's plane, not by the whole view.
#[test]
fn a_point_lights_frame_holds_its_casters_and_little_more() {
    use crate::mesh3d::CasterBox;
    use lahza_motion_core::mesh::Mesh;
    use lahza_motion_core::space::Mat4;
    use std::sync::Arc;
    let mut seed = 0x9e3779b9u32;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f64 / u32::MAX as f64
    };
    let (pos, axis, u, v) = ([10.0, -20.0, 5.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    // What the CPU's map takes: the points of the triangles (here: all
    // points, or those of `tris`) wholly in front, as x / z and y / z.
    let seen = |pts: &[[f64; 3]], tris: Option<&[[u32; 3]]>| {
        let q: Vec<[f64; 3]> = pts.iter().map(|p| [p[0] - pos[0], p[1] - pos[1], p[2] - pos[2]]).collect();
        let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let mut take = |q: [f64; 3]| b = [b[0].min((q[0] / q[2]).clamp(-3.0, 3.0)), b[1].min((q[1] / q[2]).clamp(-3.0, 3.0)), b[2].max((q[0] / q[2]).clamp(-3.0, 3.0)), b[3].max((q[1] / q[2]).clamp(-3.0, 3.0))];
        match tris {
            None => q.iter().for_each(|q| take(*q)),
            Some(tris) => tris.iter().filter(|t| t.iter().all(|k| q[*k as usize][2] >= 1.0)).for_each(|t| t.iter().for_each(|k| take(q[*k as usize]))),
        }
        b
    };
    let caster = |pts: &[[f64; 3]], round: bool| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in pts {
            for k in 0..3 {
                (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]));
            }
        }
        let reach = pts.iter().map(|p| (0..3).map(|k| (p[k] - (lo[k] + hi[k]) * 0.5).powi(2)).sum::<f64>()).fold(0.0, f64::max).sqrt();
        CasterBox::new(lo, hi, round.then_some(reach), &Mat4::IDENTITY)
    };
    let holds = |frame: [f64; 4], truth: [f64; 4]| frame[0] <= truth[0] + 1e-9 && frame[1] <= truth[1] + 1e-9 && frame[2] >= truth[2] - 1e-9 && frame[3] >= truth[3] - 1e-9;
    let area = |b: [f64; 4]| (b[2] - b[0]) * (b[3] - b[1]);
    // In front of the light: clouds of points anywhere there.
    for _ in 0..200 {
        let c = [next() * 400.0 - 200.0, next() * 400.0 - 200.0, 150.0 + next() * 400.0];
        let pts: Vec<[f64; 3]> = (0..40).map(|_| [c[0] + next() * 120.0 - 60.0, c[1] + next() * 40.0 - 20.0, c[2] + next() * 90.0 - 45.0]).collect();
        let (truth, with, boxed) = (seen(&pts, None), caster(&pts, true).seen_from(pos, axis, u, v).unwrap(), caster(&pts, false).seen_from(pos, axis, u, v).unwrap());
        assert!(holds(with, truth), "the frame {with:?} leaves out points of {truth:?}");
        assert!(holds(boxed, with), "the frame {with:?} is wider than the box's {boxed:?}");
    }
    // A ball of radius 50 off to one side: seen as wide as it is, where
    // its box is seen half again as large.
    let ball: Vec<[f64; 3]> = (0..4000)
        .map(|_| {
            let (z, a) = (next() * 2.0 - 1.0, next() * std::f64::consts::TAU);
            let r = (1.0 - z * z).sqrt();
            [150.0 + 50.0 * r * a.cos(), 90.0 + 50.0 * r * a.sin(), 200.0 + 50.0 * z]
        })
        .collect();
    let (truth, with, boxed) = (seen(&ball, None), caster(&ball, true).seen_from(pos, axis, u, v).unwrap(), caster(&ball, false).seen_from(pos, axis, u, v).unwrap());
    assert!(holds(with, truth) && area(with) < area(truth) * 1.05, "a ball's frame {with:?} for {truth:?}");
    assert!(area(boxed) > area(truth) * 1.3, "its box alone: {boxed:?}");
    // A floor around the light (the light over its middle, looking along
    // it): a grid of 8 x 8 quads from z = -400 to 400.
    let n = 9u32;
    let floor: Vec<[f64; 3]> = (0..n * n).map(|k| [(k % n) as f64 * 100.0 - 400.0, 60.0, (k / n) as f64 * 100.0 - 400.0]).collect();
    let tris: Vec<[u32; 3]> = (0..(n - 1) * (n - 1)).flat_map(|k| { let i = k / (n - 1) * n + k % (n - 1); [[i, i + 1, i + n], [i + 1, i + n + 1, i + n]] }).collect();
    let truth = seen(&floor, Some(&tris));
    let mut with = caster(&floor, false);
    with.points = Some((Arc::new(Mesh { positions: floor.iter().map(|p| p.map(|x| x as f32)).collect(), tris: tris.clone(), ..Default::default() }), Mat4::IDENTITY));
    let with = with.seen_from(pos, axis, u, v).unwrap();
    assert!((0..4).all(|k| (with[k] - truth[k]).abs() < 1e-6), "a floor around the light: {with:?}, the CPU's {truth:?}");
    assert!(area(with) < 36.0 * 0.9, "and not the whole view: {with:?}");
    // A directional light's frame from the same points is theirs exactly.
    {
        let mut c = caster(&ball, true);
        let d = [[0.6, 0.0, 0.8], [0.0, 1.0, 0.0], [-0.8, 0.0, 0.6]];
        let boxed = c.spans(d);
        c.points = Some((Arc::new(Mesh { positions: ball.iter().map(|p| p.map(|x| x as f32)).collect(), ..Default::default() }), Mat4::IDENTITY));
        let exact = c.spans(d);
        for k in 0..3 {
            let truth = ball.iter().map(|p| p[0] * d[k][0] + p[1] * d[k][1] + p[2] * d[k][2]).fold((f64::INFINITY, f64::NEG_INFINITY), |m, x| (m.0.min(x), m.1.max(x)));
            assert!((exact[k].0 - truth.0).abs() < 1e-3 && (exact[k].1 - truth.1).abs() < 1e-3, "{:?} for {truth:?}", exact[k]);
            assert!(boxed[k].0 <= exact[k].0 + 1e-3 && boxed[k].1 >= exact[k].1 - 1e-3);
        }
    }
    // The same without its points: its box cut at the light's plane,
    // which holds what the CPU frames and is within the view.
    let cut = caster(&floor, false).seen_from(pos, axis, u, v).unwrap();
    assert!(holds(cut, truth) && cut.iter().all(|x| x.abs() <= 3.0), "{cut:?} for {truth:?}");
    // A small thing beside the light, across its plane: a corner of the
    // view, where it was all of it.
    let beside: Vec<[f64; 3]> = (0..8).map(|k| [pos[0] + 300.0 + (k & 1) as f64 * 40.0, pos[1] + (k >> 1 & 1) as f64 * 40.0, pos[2] - 20.0 + (k >> 2) as f64 * 220.0]).collect();
    let cut = caster(&beside, false).seen_from(pos, axis, u, v).unwrap();
    assert!(area(cut) < 36.0 * 0.2 && cut[0] > 1.0, "{cut:?}");
    // Behind the light: not in the map.
    let behind: Vec<[f64; 3]> = beside.iter().map(|p| [p[0], p[1], p[2] - 400.0]).collect();
    assert!(caster(&behind, true).seen_from(pos, axis, u, v).is_none());
}

/// A comp with a mesh under a glow, beside a mesh that moves across the
/// frame (`turn`: the comp's mesh turns too), with motion blur.
pub(crate) fn still_mesh_beside_a_mover(w: u32, h: u32, samples: u32, turn: f64) -> Project {
    let k = w as f64 / 320.0;
    let mut p = scene(w, h, json!({"layers": [
        // (A picture before the comp's that changes in every sub-frame.)
        {"id": "haze", "kind": "shape", "shape": "circle", "size": [60.0 * k, 60.0 * k], "fill": "#7b61ff", "effects": [{"type": "blur", "radius": 6.0 * k}],
         "transform": {"position": {"keys": [{"at": 0, "v": [40.0 * k, 40.0 * k]}, {"at": 2, "v": [280.0 * k, 40.0 * k]}]}}},
        {"id": "sign", "kind": "comp", "effects": [{"type": "glow", "color": "#ffd23f", "radius": 6.0 * k, "intensity": 0.8}], "layers": [
            {"id": "ball", "kind": "mesh", "mesh": {"type": "torus", "radius": 34.0 * k, "tube": 12.0 * k}, "material": {"preset": "plastic", "color": "#ffd23f"},
             "transform": {"position": [100.0 * k, 90.0 * k], "rotation_x": 50, "rotation_y": {"keys": [{"at": 0, "v": 0}, {"at": 2, "v": turn}]}}}]},
        {"id": "mover", "kind": "mesh", "mesh": {"type": "box", "size": [36.0 * k, 36.0 * k], "depth": 36.0 * k}, "material": {"preset": "plastic", "color": "#3070e0"},
         "transform": {"position": {"keys": [{"at": 0, "v": [40.0 * k, 130.0 * k]}, {"at": 2, "v": [300.0 * k, 130.0 * k]}]}, "rotation_y": 30}}
    ]}));
    p.settings.motion_blur = Some(lahza_motion_core::document::MotionBlur { shutter: 180.0, samples });
    p
}

/// A mesh that stands still in a picture of its own (a comp under a
/// glow) is not drawn again by a motion-blurred frame's sub-frames
/// because another mesh moved (`gpu::same_groups` goes by what each mesh
/// primitive reads, not by the list's mesh rows whole), and the frame is
/// the one drawn with every group drawn in every sub-frame; a blurred
/// shape that moves, drawn in a group before it, does not have it drawn
/// again either. One whose own mesh turns is drawn each time. Through the compute raster and
/// through the visibility pass and the mesh pool.
#[test]
fn a_still_mesh_group_is_not_drawn_again_beside_a_moving_mesh() {
    let allow = std::env::var_os("LAHZA_MOTION_SOFTWARE_GPU").is_some();
    let plain = || Some(Renderer::new(None, RenderOptions { backend: Backend::Gpu, allow_software_gpu: allow, ..Default::default() })).filter(|r| r.is_gpu());
    for (name, make) in [("the compute raster", &plain as &dyn Fn() -> Option<Renderer>), ("the visibility pass", &vis_gpu)] {
        let frame = |turn: f64, off: bool| {
            let c = Compiled::new(&still_mesh_beside_a_mover(320, 180, 4, turn));
            assert!(c.errors.is_empty(), "{:?}", c.errors);
            let mut r = make()?;
            crate::gpu::TEST_STILL.with(|t| t.set((off, 0)));
            let img = r.render(&c, 1.0);
            let reused = crate::gpu::TEST_STILL.with(|t| t.replace((false, 0))).1;
            Some((img, reused))
        };
        let Some((with, reused)) = frame(0.0, false) else {
            eprintln!("skipping {name}: no such GPU");
            continue;
        };
        let (without, none) = frame(0.0, true).unwrap();
        eprintln!("{name}: {reused} groups left as the sub-frame before drew them");
        assert!(reused >= 1, "{name}: the still mesh's group is left as drawn in each later sub-frame ({reused})");
        assert_eq!(none, 0);
        assert!(with == without, "{name}: the frame is the one with every group drawn");
        let (_, turning) = frame(90.0, false).unwrap();
        // (The moving shape's own blurred picture may be left as drawn
        // either way: it moves whole.)
        assert!(turning < reused, "{name}: a group whose mesh turns is drawn in every sub-frame ({turning} left of {reused})");
    }
}

/// A flat face with a normal map does not shadow itself. Shadow maps are
/// asked along the surface's own normal, not along the one its detail
/// bends: along that, wherever the map turned the normal from the light
/// the lookup was moved into the face, which then shadowed itself in a
/// patch a period of the map (and by other amounts on the GPU and on the
/// CPU, their maps being drawn otherwise: the spots of the two's
/// comparison). The face under a light that casts shadows is the face
/// under the same light casting none.
#[test]
fn a_normal_mapped_face_does_not_shadow_itself() {
    let dir = detail_dir("self-shadow");
    let (tex, nrm) = (dir.join("check.png"), dir.join("normal.png"));
    checker_png(&tex, 32, 32, 8, [255, 200, 120, 255], [40, 60, 200, 255]);
    image::RgbaImage::from_fn(32, 32, |x, y| image::Rgba([(128.0 + 90.0 * ((x as f64) * 0.6).sin()) as u8, (128.0 + 90.0 * ((y as f64) * 0.6).cos()) as u8, 220, 255])).save(&nrm).unwrap();
    // (Other things beside it: the light's map is as wide as they are,
    // and its texels, by which the lookup is moved, that much larger.)
    let build = |shadow: bool| {
        scene(640, 240, json!({"layers": [
            {"id": "rock", "kind": "mesh", "mesh": {"type": "sphere", "radius": 60}, "material": {"preset": "matte", "color": "#a08060"}, "transform": {"position": [90, 120]}},
            {"id": "tile", "kind": "mesh", "mesh": {"type": "box", "size": [110, 110], "depth": 110},
             "material": {"preset": "plastic", "map": tex.to_str().unwrap(), "normal_map": nrm.to_str().unwrap(), "uv": {"scale": [2, 2], "rotation": 15}},
             "transform": {"position": [260, 120], "rotation_y": 30, "rotation_x": 20}},
            {"id": "can", "kind": "mesh", "mesh": {"type": "cylinder", "radius": 50, "height": 120}, "material": {"preset": "metal", "color": "#d0d0d0"}, "transform": {"position": [440, 120], "rotation_x": 20}},
            {"id": "ring", "kind": "mesh", "mesh": {"type": "torus", "radius": 50, "tube": 16}, "material": {"preset": "glossy", "color": "#ffffff"}, "transform": {"position": [580, 120], "rotation_x": 50}}
        ], "lights": [{"type": "directional", "from": [-200, -300, -400], "intensity": 1.0, "shadow": shadow}]}))
    };
    // The middle of the box's front face, which nothing else shadows.
    let darker = |lit: &image::RgbaImage, shadowed: &image::RgbaImage| {
        let l = |img: &image::RgbaImage, x: u32, y: u32| img.get_pixel(x, y).0[..3].iter().map(|v| *v as f64).sum::<f64>() / 3.0;
        let d: Vec<f64> = (60..148u32).flat_map(|y| (230..310u32).map(move |x| (x, y))).map(|(x, y)| l(lit, x, y) - l(shadowed, x, y)).collect();
        (d.iter().cloned().fold(0.0, f64::max), d.iter().filter(|v| **v > 2.0).count())
    };
    let (lit, shadowed) = (Compiled::new(&build(false)), Compiled::new(&build(true)));
    assert!(lit.errors.is_empty() && shadowed.errors.is_empty(), "{:?} {:?}", lit.errors, shadowed.errors);
    let on_cpu = darker(&crate::tests::cpu().render(&lit, 0.0), &crate::tests::cpu().render(&shadowed, 0.0));
    eprintln!("the face's own shadow on the CPU: darker by up to {:.0} levels, {} px of 7040 by more than 2", on_cpu.0, on_cpu.1);
    assert!(on_cpu.0 <= 2.0, "the CPU: {on_cpu:?}");
    if let Some(mut gpu) = vis_gpu() {
        let through = darker(&gpu.render(&lit, 0.0), &gpu.render(&shadowed, 0.0));
        eprintln!("through the visibility pass and the GPU's own map: up to {:.0} levels, {} px", through.0, through.1);
        assert!(through.0 <= 2.0, "the visibility pass: {through:?}");
    }
    crate::tests::assert_gpu_matches_cpu_within(&build(true), &[0.0], 0.0005);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Not a test (`--ignored --nocapture`): what a hardware rasteriser's
/// grid alone does to the two other frames that leave the CPU's on the
/// card (`gpu_matches_cpu_meshes`, 215 pixels there;
/// `defocused_instancer_copies_keep_their_depth`, 3): the CPU's frame
/// against the CPU's frame with its triangles' corners on 1 / 256 of a
/// pixel (`mesh3d::TEST_SEAMS`), pixels more than 3 levels apart.
#[test]
#[ignore]
fn measure_snapping_in_the_cards_other_tests() {
    use std::sync::atomic::Ordering::Relaxed;
    for (name, p, times) in [("meshes", showcase_and_more(), vec![0.0, 0.5]), ("the instancer's copies", crate::tests::pegs(0.3), vec![0.0])] {
        let c = Compiled::new(&p);
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        for t in times {
            let exact = crate::tests::cpu().render(&c, t);
            for steps in [256u32, 16] {
                crate::mesh3d::TEST_SEAMS.0.store(steps, Relaxed);
                let snapped = crate::tests::cpu().render(&c, t);
                crate::mesh3d::TEST_SEAMS.0.store(0, Relaxed);
                let d: Vec<u8> = exact.pixels().zip(snapped.pixels()).map(|(a, b)| (0..4).map(|k| a.0[k].abs_diff(b.0[k])).max().unwrap()).collect();
                eprintln!("{name} at {t}: corners on 1/{steps} px, {} px over 3 levels (most {}), {} px that differ at all", d.iter().filter(|v| **v > 3).count(), d.iter().max().unwrap(), d.iter().filter(|v| **v > 0).count());
            }
        }
    }
}

/// Four hundred mesh layers that drift, for a traced frame's lists.
fn four_hundred() -> Project {
    let mut layers = Vec::new();
    for i in 0..400 {
        let (x, y) = (40 + (i % 25) * 36, 40 + (i / 25) * 30);
        let mesh = if i % 3 == 0 { json!({"type": "box", "size": [20, 20], "depth": 20}) } else { json!({"type": "sphere", "radius": 12}) };
        let (preset, color) = (["plastic", "metal", "matte", "glossy"][i % 4], ["#c03030", "#30a0c0", "#d0c040"][i % 3]);
        layers.push(json!({"id": format!("m{i}"), "kind": "mesh", "mesh": mesh,
            "material": {"preset": preset, "color": color, "roughness": 0.2 + (i % 5) as f64 * 0.1},
            "transform": {"position": {"keys": [{"at": 0, "v": [x, y]}, {"at": 2, "v": [x + 40, y]}]}, "z": (i % 7) * 20}}));
    }
    scene(960, 540, json!({"layers": layers}))
}

/// Not a test (`--ignored --nocapture`): what a traced frame's display
/// lists cost the CPU, four sub-frames of four hundred mesh layers that
/// move (the film's s01 has about that many): ms a list, and how many of
/// the lists' material rows were made anew.
#[test]
#[ignore]
fn benchmark_traced_lists_of_400_layers() {
    let c = Compiled::new(&four_hundred());
    assert!(c.errors.is_empty(), "{:?}", c.errors);
    let states: Vec<_> = (0..4).map(|k| c.frame(0.5 + k as f64 / 240.0)).collect();
    let mut r = cpu();
    let options = crate::pt::TraceOptions { spp: 4, ..Default::default() };
    for round in 0..4 {
        let t = std::time::Instant::now();
        let made = r.meshes.material_rows_made;
        let lists: Vec<_> = states.iter().map(|s| Builder { fonts: &mut r.fonts, images: &mut r.images, footage: &mut r.footage, meshes: &mut r.meshes, scale: 1.0, trace: Some(options), sky: false, seed: 0, compact: false }.build(s)).collect();
        let rows: usize = lists.iter().flat_map(|l| &l.traces).flat_map(|t| &t.instances).map(|i| i.materials.len()).sum();
        eprintln!("round {round}: {:.2} ms a list; {} material rows in the lists, {} made anew", t.elapsed().as_secs_f64() * 250.0, rows, r.meshes.material_rows_made - made);
    }
}

fn cel_scene() -> Project {
    scene(320, 240, json!({"environment": {"preset": "none"}, "lights": [{"from": [-1, 0, -0.4], "softness": 0}],
        "layers": [
            {"id": "back", "kind": "mesh", "mesh": {"type": "box", "size": [120, 120], "depth": 60}, "material": {"preset": "cel", "color": "#3070ff"},
             "outline": {"width": 3, "color": "#000000"}, "transform": {"position": [200, 120], "z": 200}},
            {"id": "ball", "kind": "mesh", "mesh": {"type": "sphere", "radius": 60}, "material": {"preset": "cel", "color": "#ff4020", "cel": {"bands": 3, "shade": "#401008"}},
             "outline": {"width": 3, "color": "#000000", "crease": 0}, "transform": {"position": [130, 120]}}
        ]}))
}

#[test]
fn cel_paints_flat_bands_and_outlines_hide_behind_nearer_meshes() {
    let img = render(&cel_scene(), 0.0);
    // The ball: lit from the left, so its left is the full colour and its
    // right the shade, in a few flat tones (not a gradient).
    let (lit, shade) = (px(&img, 95, 120), px(&img, 170, 120));
    assert!(lit[0] > 200 && lit[1] < 120, "lit side is the colour: {lit:?}");
    assert!(shade[0] < 100, "far side is the shade: {shade:?}");
    let mut tones = std::collections::HashSet::new();
    for x in 80..180 {
        let p = px(&img, x, 110);
        if p[0] > 40 {
            tones.insert(p);
        }
    }
    // Three bands, plus anti-aliased edges between them.
    assert!(tones.len() <= 14, "flat bands, not a gradient: {} tones", tones.len());
    // Its silhouette is inked: dark px just inside its edge at the top.
    let top = (55..65).map(|y| px(&img, 130, y)).filter(|p| p[0] < 40 && p[1] < 40 && p[2] < 40).count();
    assert!(top >= 2, "the ball's outline at its top ({top} px)");
    // The box behind: its outline shows where it is not covered...
    let right = (255..265).map(|x| px(&img, x, 120)).filter(|p| p[0] < 40 && p[1] < 40 && p[2] < 40).count();
    assert!(right >= 2, "the box's own edge is inked ({right} px)");
    // ...and none of its lines cross the ball in front of it.
    for (x, y) in [(150, 80), (160, 120), (150, 160), (165, 100)] {
        let p = px(&img, x, y);
        assert!(p[0] > 60, "a hidden line drew over the ball at {x},{y}: {p:?}");
    }
}

#[test]
fn gpu_matches_cpu_cel() {
    crate::tests::assert_gpu_matches_cpu_within(&cel_scene(), &[0.0], 0.002);
}

#[test]
#[ignore]
fn dump_cel() {
    render(&cel_scene(), 0.0).save(std::env::var("LAHZA_MESH_OUT").unwrap_or_else(|_| "/tmp/cel.png".into())).unwrap();
}
