//! Agent interface of the motion engine: the MCP server (`lahza mcp`) and
//! the `lahza motion` command line. Both run the same [`tools::Toolbox`].

pub mod measure;
pub mod server;
pub mod tools;

use lahza_motion_render::Backend;
use serde_json::{json, Value};
use tools::Toolbox;

const USAGE: &str = "\
Usage:
  lahza mcp [--cpu|--gpu]                 MCP server on stdio (for agents)
  lahza motion create <dir> [--size 1920x1080] [--fps 30] [--duration 20] [--style NAME] [--music FILE]
  lahza motion info <project>
  lahza motion analyze <project> [--audio FILE] [--offset SECONDS]
  lahza motion apply <project> <ops.json>
  lahza motion check <project> [--json]
  lahza motion sync-check <project> [--frames N] [--tracks a,b] [--all] [--json]
  lahza motion snapshot <project> [--at REF,REF,...] [--sheet] [--width PX] [--pt [--spp N] [--no-denoise]] [--fast [--warm N]] [--sky] [--profile] [-o out.png]
  lahza motion review <project> [-o DIR]  the whole film: scenes, cuts and phone-width sheets (default DIR review/)
  lahza motion compare <project> --against REF.mp4 [--at REF,...] [--from S] [--to S] [--offset S] [--width PX] [--drawn x,y,w,h]
                    [--video side_by_side.mp4] [-o compare.png]
                    (no --at: every frame, first to last, scored by SSIM per scene, plus a side-by-side video;
                     --drawn also scores one element's box)
  lahza motion track <video> (--color HEX [--tolerance N] [--region x,y,w,h] | --point x,y | --box x,y,w,h)
                    [--from S] [--to S] [--keys [--scale S] [--at S] [--layer ID]]
  lahza motion fit <samples.json> [--fps N]   samples [[t, value], …], or a track output (fits its x/y)
  lahza motion frame <project> --layer ID [--shot ecu|cu|mcu|medium|full|wide|N] [--at REF] [--place fx,fy] [--facing left|right]
                    [--move push|pull|drift-left|drift-right|crane-up|crane-down|punch [--amount A] [--until REF] [--punch REF]] [--handheld] [--apply]
                    frame a shot by intent: the camera that makes the layer fill the shot, placed on the thirds, with a move
  lahza motion strip <project|video> [--from REF] [--count N] [--every N] [--width PX] [--columns N] [--against REF.mp4 [--offset S]] [-o strip.png]
                    motion collage: consecutive frames, each with Δ (change since the frame before), a reference strip below
  lahza motion measure <video> motion [--against REF.mp4 [--offset S]]   change per frame, drawings per second, holds
  lahza motion measure <video> cuts|events|ink|captions|curve [--from S] [--to S] [--at S] [--region x,y,w,h]
                    [--color HEX | --point x,y | --box x,y,w,h]   (curve: track it, fit an ease)
  lahza motion fit-camera <project> <marks.json> [--scene ID] [--fix fov,shift] [--apply]
                    marks.json: {\"frames\": [{\"at\": REF, \"marks\": [{\"world\": [x, y, z], \"image\": [x, y]}]}], \"start\": {camera}}
  lahza motion model-import <project> <file.glb> --scene ID [--id ID] [--parent COMP] [--unit PX_PER_M] [--at S] [--position x,y] [--z Z] [--time START,END] [--source S] [--licence L]
                    [--frames N [--fps F] [--start K]]   a glTF model (Blender), or a baked sequence with {frame} in the name
  lahza motion bake <project> [--scene ID] [--seed N] [--force]   step the simulation (layers with \"body\") and keep it in sim/<scene>.bake
  lahza motion render <project> [-o out.mp4] [--draft] [--from S] [--to S] [--no-audio] [--cpu|--gpu]
                    [--unbaked]   render although a simulation is not baked or its bake is stale
                    [--pt|--raster] [--spp N] [--no-denoise]   path-trace meshes (default: the project's settings.renderer)
                    [--fast]   path-trace fast: 2 paths a pixel at half size through NVIDIA Ray Reconstruction (`just ngx`),
                               elsewhere 4 paths a pixel accumulated over the frames and denoised
                    [--sky]    rasterised meshes: the environment's light by how much of the sky each point sees (a GPU with ray queries)
                    [--profile]   where the time goes: CPU stages, GPU passes, path tracer work per layer
                    [--scale F] [--every N]   quick checks: output size ×F, every Nth frame only (played at fps/N)

Times and references: 2.5, \"48f\", beat:17, bar:5, word:canal, hit:2, \"#title.end + 0.25\".";

/// Handles `mcp` and `motion` sub-commands; `None` when `args` are not ours.
pub fn run_cli(args: &[String]) -> Option<i32> {
    let first = args.first()?.as_str();
    if first != "mcp" && first != "motion" {
        return None;
    }
    let mut toolbox = Toolbox::new();
    if args.iter().any(|a| a == "--cpu") {
        toolbox.backend = Backend::Cpu;
    } else if args.iter().any(|a| a == "--gpu") {
        toolbox.backend = Backend::Gpu;
    }
    if first == "mcp" {
        // A request sent from the editor: its edits carry the id.
        toolbox.request = std::env::var("LAHZA_REQUEST").ok().filter(|r| !r.is_empty());
        return Some(match server::serve(toolbox) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("lahza mcp: {e}");
                1
            }
        });
    }
    Some(match motion(&mut toolbox, &args[1..]) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("lahza motion: {e}");
            2
        }
    })
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// `--pt` / `--raster` and `--spp N` as the tools' `pt` and `samples`.
fn renderer_flags(args: &[String], a: &mut Value) -> Result<(), String> {
    if has(args, "--pt") {
        a["pt"] = json!(true);
    } else if has(args, "--raster") {
        a["pt"] = json!(false);
    }
    if let Some(n) = flag(args, "--spp") {
        a["samples"] = json!(n.parse::<u32>().map_err(|e| format!("--spp: {e}"))?);
    }
    if has(args, "--no-denoise") {
        a["denoise"] = json!(false);
    }
    if has(args, "--fast") {
        a["pt"] = json!(true);
        a["fast"] = json!(true);
    }
    if has(args, "--sky") {
        a["sky"] = json!(true);
    }
    if has(args, "--profile") {
        a["profile"] = json!(true);
    }
    Ok(())
}

/// A profile's readable lines, to stderr.
fn print_profile(report: &Value) {
    for line in report["profile"]["summary"].as_array().into_iter().flatten() {
        eprintln!("{}", line.as_str().unwrap_or(""));
    }
}

fn print(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

fn motion(tb: &mut Toolbox, args: &[String]) -> Result<(), String> {
    let command = args.first().map(String::as_str).unwrap_or("help");
    let target = args.get(1).cloned();
    let need = || target.clone().ok_or_else(|| format!("{command} needs a project folder\n\n{USAGE}"));
    match command {
        "create" => {
            let mut a = json!({"path": need()?});
            if let Some(size) = flag(args, "--size") {
                let (w, h) = size.split_once('x').ok_or("--size is WIDTHxHEIGHT")?;
                a["width"] = json!(w.parse::<u32>().map_err(|e| e.to_string())?);
                a["height"] = json!(h.parse::<u32>().map_err(|e| e.to_string())?);
            }
            for (f, k) in [("--fps", "fps"), ("--duration", "duration")] {
                if let Some(v) = flag(args, f) {
                    a[k] = json!(v.parse::<f64>().map_err(|e| e.to_string())?);
                }
            }
            for (f, k) in [("--style", "style"), ("--music", "music"), ("--background", "background")] {
                if let Some(v) = flag(args, f) {
                    a[k] = json!(v);
                }
            }
            print(&tb.call("project_create", a)?.json);
        }
        "info" => print(&tb.call("project_info", json!({"project": need()?}))?.json),
        "analyze" => {
            let mut a = json!({"project": need()?});
            if let Some(p) = flag(args, "--audio") {
                a["path"] = json!(p);
            }
            if let Some(o) = flag(args, "--offset") {
                a["offset"] = json!(o.parse::<f64>().map_err(|e| e.to_string())?);
            }
            let out = tb.call("audio_analyze", a)?;
            print(&out.json);
        }
        "apply" => {
            let file = args.get(2).ok_or("apply needs an ops JSON file")?;
            let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            let ops = v.get("ops").cloned().unwrap_or(v);
            print(&tb.call("edit_apply", json!({"project": need()?, "ops": ops, "author": "person"}))?.json);
        }
        "check" => {
            let out = tb.call("check", json!({"project": need()?, "verbose": has(args, "--json")}))?;
            if has(args, "--json") {
                print(&out.json);
            } else {
                let r = &out.json;
                println!(
                    "{}: {} errors, {} warnings, {} sync points, max drift {} f",
                    if r["ok"] == true { "OK" } else { "FAILED" },
                    r["errors"],
                    r["warnings"],
                    r["sync_count"],
                    r["max_drift_frames"]
                );
                // One line per cause; one issue per cause shown in full.
                for c in r["causes"].as_array().into_iter().flatten() {
                    let elements: Vec<&str> = c["elements"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                    let what = r["issues"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|i| i["severity"] == c["severity"] && i["kind"] == c["kind"] && elements.first().is_none_or(|e| i["element"] == *e))
                        .and_then(|i| i["message"].as_str())
                        .unwrap_or_else(|| c["what"].as_str().unwrap_or(""));
                    let count = c["count"].as_u64().unwrap_or(1);
                    println!(
                        "  {:<7} {:<9} {}{}{}",
                        c["severity"].as_str().unwrap_or(""),
                        c["kind"].as_str().unwrap_or(""),
                        elements.first().map(|e| format!("[{e}] ")).unwrap_or_default(),
                        what,
                        if count > 1 { format!("  (×{count}: {})", elements.join(", ")) } else { String::new() }
                    );
                }
            }
            if out.json["ok"] != true {
                return Err("check found errors".into());
            }
        }
        "sync-check" => {
            let mut a = json!({"project": need()?, "flagged": !has(args, "--all") && !has(args, "--json"), "limit": 100000});
            if let Some(n) = flag(args, "--frames") {
                a["frames"] = json!(n.parse::<f64>().map_err(|e| e.to_string())?);
            }
            if let Some(t) = flag(args, "--tracks") {
                a["tracks"] = json!(t.split(',').map(str::trim).collect::<Vec<_>>());
            }
            let r = tb.call("sync_check", a)?.json;
            if has(args, "--json") {
                print(&r);
            } else {
                println!("{} drift, {} unsynced (within {} f of {} markers)", r["drift"], r["unsynced"], r["frames"], r["markers"]);
                if let Some(note) = r["note"].as_str() {
                    println!("  {note}");
                }
                for e in r["events"].as_array().into_iter().flatten() {
                    let near = &e["nearest"];
                    println!(
                        "  {:>8.3} s  f{:<5} {:<7} {:<8} {}.{}{}  nearest {}",
                        e["t"].as_f64().unwrap_or(0.0),
                        e["frame"],
                        e["kind"].as_str().unwrap_or(""),
                        e["flag"].as_str().unwrap_or("ok"),
                        e["element"].as_str().unwrap_or(""),
                        e["what"].as_str().unwrap_or(""),
                        e["reference"].as_str().map(|r| format!(" on {r} ({:+} f)", e["drift_frames"])).unwrap_or_default(),
                        if near.is_null() { "none".to_string() } else { format!("{} {:+} f", near["marker"].as_str().unwrap_or(""), near["frames"]) }
                    );
                }
            }
            if r["drift"].as_u64().unwrap_or(0) > 0 {
                return Err("events drift from their markers".into());
            }
        }
        "frame" => {
            let mut a = json!({"project": need()?, "layer": flag(args, "--layer").ok_or("frame needs --layer ID")?});
            for f in ["shot", "facing", "move", "ease"] {
                if let Some(v) = flag(args, &format!("--{f}")) {
                    a[f] = v.parse::<f64>().map(|x| json!(x)).unwrap_or_else(|_| json!(v));
                }
            }
            for f in ["at", "until", "punch"] {
                if let Some(v) = flag(args, &format!("--{f}")) {
                    a[f] = v.parse::<f64>().map(|x| json!(x)).unwrap_or_else(|_| json!(v));
                }
            }
            if let Some(v) = flag(args, "--amount") {
                a["amount"] = json!(v.parse::<f64>().map_err(|e| format!("--amount: {e}"))?);
            }
            if let Some(v) = flag(args, "--place") {
                a["place"] = json!(v.split(',').map(|x| x.trim().parse::<f64>().unwrap_or(0.5)).collect::<Vec<_>>());
            }
            if has(args, "--handheld") {
                a["handheld"] = json!(true);
            }
            if has(args, "--apply") {
                a["apply"] = json!(true);
            }
            print(&tb.call("frame", a)?.json);
        }
        "strip" => {
            let src = args.get(1).ok_or("strip needs <project|video>")?;
            let is_video = [".mp4", ".mov", ".webm", ".mkv", ".gif"].iter().any(|e| src.to_lowercase().ends_with(e));
            let mut a = if is_video { json!({"video": src}) } else { json!({"project": src}) };
            if let Some(v) = flag(args, "--from") {
                a["from"] = v.parse::<f64>().map(|x| json!(x)).unwrap_or_else(|_| json!(v));
            }
            for f in ["count", "every", "width", "columns"] {
                if let Some(v) = flag(args, &format!("--{f}")) {
                    a[f] = json!(v.parse::<u64>().map_err(|e| format!("--{f}: {e}"))?);
                }
            }
            if let Some(v) = flag(args, "--against") {
                a["against"] = json!(v);
            }
            if let Some(v) = flag(args, "--offset") {
                a["offset"] = json!(v.parse::<f64>().map_err(|e| format!("--offset: {e}"))?);
            }
            let out = tb.call("strip", a)?;
            let path = flag(args, "-o").unwrap_or_else(|| "strip.png".into());
            std::fs::write(&path, &out.images[0]).map_err(|e| format!("{path}: {e}"))?;
            println!("{path}");
            print(&out.json);
        }
        "measure" => {
            let video = args.get(1).ok_or("measure needs <video> <kind>")?;
            let kind = args.get(2).ok_or("measure needs <video> <kind>")?;
            let mut a = json!({"video": video, "kind": kind});
            if let Some(v) = flag(args, "--against") {
                a["against"] = json!(v);
            }
            if let Some(v) = flag(args, "--offset") {
                a["offset"] = json!(v.parse::<f64>().map_err(|e| format!("--offset: {e}"))?);
            }
            for f in ["from", "to", "at", "tolerance"] {
                if let Some(v) = flag(args, &format!("--{f}")) {
                    a[f] = json!(v.parse::<f64>().map_err(|e| format!("--{f}: {e}"))?);
                }
            }
            for f in ["region", "point", "box"] {
                if let Some(v) = flag(args, &format!("--{f}")) {
                    a[f] = json!(v.split(',').map(|x| x.trim().parse::<f64>().unwrap_or(0.0)).collect::<Vec<_>>());
                }
            }
            if let Some(c) = flag(args, "--color") {
                a["color"] = json!(c);
            }
            print(&tb.call("measure", a)?.json);
        }
        "fit-camera" => {
            let file = args.get(2).ok_or("fit-camera needs <project> <marks.json>")?;
            let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
            let marks: Value = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            let mut a = json!({"project": need()?, "frames": marks["frames"].clone()});
            if !marks["start"].is_null() {
                a["start"] = marks["start"].clone();
            }
            if let Some(scene) = flag(args, "--scene") {
                a["scene"] = json!(scene);
            }
            if let Some(fix) = flag(args, "--fix") {
                a["fix"] = json!(fix.split(',').map(str::trim).collect::<Vec<_>>());
            }
            if has(args, "--apply") {
                a["apply"] = json!(true);
            }
            let out = tb.call("fit_camera", a)?.json;
            for f in out["frames"].as_array().into_iter().flatten() {
                println!("{:>10}  rms {:>6} px  {}", f["at"].as_str().unwrap_or(""), f["rms_px"], f["camera"]);
            }
            if out.get("ops").is_some() {
                print(&out["ops"]);
            }
        }
        "snapshot" => {
            let mut a = json!({"project": need()?});
            if let Some(at) = flag(args, "--at") {
                a["at"] = Value::Array(at.split(',').map(|s| s.trim().parse::<f64>().map(|v| json!(v)).unwrap_or_else(|_| json!(s.trim()))).collect());
            }
            if has(args, "--sheet") {
                a["sheet"] = json!(true);
            }
            if let Some(w) = flag(args, "--width") {
                a["width"] = json!(w.parse::<u32>().map_err(|e| e.to_string())?);
            }
            renderer_flags(args, &mut a)?;
            if let Some(n) = flag(args, "--warm") {
                a["warm"] = json!(n.parse::<u32>().map_err(|e| format!("--warm: {e}"))?);
            }
            let out = tb.call("snapshot", a)?;
            let base = flag(args, "-o").unwrap_or_else(|| "snapshot.png".into());
            for (i, png) in out.images.iter().enumerate() {
                let path = if out.images.len() == 1 { base.clone() } else { base.replace(".png", &format!("-{i:02}.png")) };
                std::fs::write(&path, png).map_err(|e| format!("{path}: {e}"))?;
                println!("{path}");
            }
            let mut shown = out.json.clone();
            if let Some(p) = shown.get_mut("profile").and_then(Value::as_object_mut) {
                p.remove("summary");
            }
            eprintln!("{}", serde_json::to_string(&shown).unwrap_or_default());
            print_profile(&out.json);
            if out.json["ok"] == false {
                return Err(format!("not drawn as asked: {}", out.json["errors"]));
            }
        }
        "review" => {
            let out = tb.call("review", json!({"project": need()?, "save": flag(args, "-o").unwrap_or_else(|| "review".into())}))?;
            for p in out.json["saved"].as_array().into_iter().flatten() {
                println!("{}", p.as_str().unwrap_or(""));
            }
            // Motion: every window's median Δ, frozen ones marked.
            let motion = out.json["motion"].as_array().cloned().unwrap_or_default();
            if !motion.is_empty() {
                println!("\nmotion (median Δ of six consecutive frames; under 2 reads as frozen):");
                for m in &motion {
                    println!("  {:>6.2}s {:<10} Δ {:>5.2}{}", m["t"].as_f64().unwrap_or(0.0), m["scene"].as_str().unwrap_or(""), m["median_delta"].as_f64().unwrap_or(0.0), if m["frozen"] == true { "  FROZEN" } else { "" });
                }
                println!("  {} frozen of {}", out.json["frozen_windows"], motion.len());
            }
            println!("\n{}", out.json["checklist"].as_str().unwrap_or(""));
            if out.json["ok"] == false {
                return Err(format!("not drawn as asked: {}", out.json["errors"]));
            }
        }
        "compare" => {
            let against = flag(args, "--against").ok_or("compare needs --against REF.mp4")?;
            let mut a = json!({"project": need()?, "against": against});
            if let Some(at) = flag(args, "--at") {
                a["at"] = Value::Array(at.split(',').map(|s| s.trim().parse::<f64>().map(|v| json!(v)).unwrap_or_else(|_| json!(s.trim()))).collect());
            }
            for f in ["offset", "from", "to"] {
                if let Some(v) = flag(args, &format!("--{f}")) {
                    a[f] = json!(v.parse::<f64>().map_err(|e| e.to_string())?);
                }
            }
            if let Some(w) = flag(args, "--width") {
                a["width"] = json!(w.parse::<u32>().map_err(|e| e.to_string())?);
            }
            if let Some(v) = flag(args, "--video") {
                a["video"] = json!(v);
            }
            if let Some(d) = flag(args, "--drawn") {
                let v: Vec<f64> = d.split(',').map(|s| s.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|e| format!("--drawn: {e}"))?;
                a["drawn"] = json!(v);
            }
            let out = tb.call("compare", a)?;
            let path = flag(args, "-o").unwrap_or_else(|| "compare.png".into());
            for (i, png) in out.images.iter().enumerate() {
                let p = if i == 0 { path.clone() } else { path.replace(".png", "-worst.png") };
                std::fs::write(&p, png).map_err(|e| format!("{p}: {e}"))?;
                println!("{p}");
            }
            let r = &out.json;
            // Shading ratio (ours ÷ reference) as a percentage; "–" when the reference is flat.
            let pct = |v: &Value| v.as_f64().map(|r| format!("{:.0}%", r * 100.0)).unwrap_or_else(|| "–".into());
            for row in r["rows"].as_array().into_iter().flatten() {
                println!("  {:<14} ours {:>6}s  reference {:>6}s  ssim {:>6}{}  difference {:>5}  missing detail {:>5}  extra {:>5}  shading {:>5}{}", row["at"].as_str().unwrap_or(""), row["t"], row["reference_t"], row["ssim"],
                         row["ssim_drawn"].as_f64().map(|v| format!(" (drawn {v})")).unwrap_or_default(), row["mean_difference"], row["missing_detail"], row["extra_detail"],
                         pct(&row["shading_ratio"]), row["shading_verdict"].as_str().map(|v| format!("  {v}")).unwrap_or_default());
            }
            if r.get("scenes").is_some() {
                println!("{} frames {}–{}s, mean difference {}{}", r["frames"], r["from"], r["to"], r["mean_difference"],
                         r["video"].as_str().map(|v| format!(", video {v}")).unwrap_or_default());
                println!("  {:<16} {:>7} {:>7} {:>6} {:>7} {:>7} {:>7}  verdict", "scene", "from", "to", "diff", "motion", "ref", "shading");
                for sc in r["scenes"].as_array().into_iter().flatten() {
                    println!("  {:<16} {:>7} {:>7} {:>6} {:>7} {:>7} {:>7}  {}", sc["scene"].as_str().unwrap_or(""), sc["from"], sc["to"], sc["mean_difference"],
                             sc["motion_ours"], sc["motion_reference"], pct(&sc["shading_ratio"]), sc["verdict"].as_str().unwrap_or(""));
                }
                // SSIM, as score.py prints it: mean, 5th percentile, worst grid cell.
                let ssim_line = |s: &Value| -> String {
                    let c = &s["worst_cell"];
                    format!("{:>6} {:>6}   worst cell {:>6} at {}", s["mean"], s["p05"], c["ssim"], c["box"])
                };
                let drawn = r["drawn"].is_object();
                println!("  {:<16} {:>6} {:>6}{}", "SSIM", "mean", "p05", if drawn { "   (whole frame  |  drawn box)" } else { "" });
                for sc in r["scenes"].as_array().into_iter().flatten() {
                    let d = if drawn { format!("  |  {}", ssim_line(&sc["drawn_ssim"])) } else { String::new() };
                    println!("  {:<16} {}{}", sc["scene"].as_str().unwrap_or(""), ssim_line(&sc["ssim"]), d);
                }
                let d = if drawn { format!("  |  {}", ssim_line(&r["drawn"]["ssim"])) } else { String::new() };
                println!("  {:<16} {}{}", "all", ssim_line(&r["ssim"]), d);
                println!("  worst stretches:");
                for w in r["worst"].as_array().into_iter().flatten() {
                    println!("    {:>6}–{:<6}s  {:<36} diff {:>5}  motion ours {:>5} ref {:>5}  missing detail {:>5}  shading {:>5}", w["from"], w["to"], w["verdict"].as_str().unwrap_or(""),
                             w["mean_difference"], w["motion_ours"], w["motion_reference"], w["missing_detail"], pct(&w["shading_ratio"]));
                }
                if let Some(t) = r["reference_ended_at"].as_f64() {
                    println!("  the reference ends at {t}s");
                }
            }
        }
        "model-import" => {
            let file = args.get(2).ok_or("model-import needs a file: lahza motion model-import <project> <file.glb> --scene ID")?;
            let mut a = json!({"project": need()?, "path": file});
            for (f, k) in [("--scene", "scene"), ("--id", "id"), ("--parent", "parent"), ("--source", "source"), ("--licence", "licence")] {
                if let Some(v) = flag(args, f) {
                    a[k] = json!(v);
                }
            }
            for (f, k) in [("--unit", "unit"), ("--at", "at"), ("--z", "z"), ("--fps", "fps")] {
                if let Some(v) = flag(args, f) {
                    a[k] = json!(v.parse::<f64>().map_err(|e| format!("{f}: {e}"))?);
                }
            }
            for (f, k) in [("--frames", "frames"), ("--start", "start")] {
                if let Some(v) = flag(args, f) {
                    a[k] = json!(v.parse::<u64>().map_err(|e| format!("{f}: {e}"))?);
                }
            }
            if let Some(v) = flag(args, "--position") {
                let p: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                a["position"] = json!(p);
            }
            if let Some(v) = flag(args, "--time") {
                // START,END: either may be left out ("2.17," or ",2.19").
                let (s, e) = v.split_once(',').unwrap_or((v.as_str(), ""));
                let mut time = json!({});
                for (k, x) in [("start", s), ("end", e)] {
                    if !x.trim().is_empty() {
                        time[k] = json!(x.trim().parse::<f64>().map_err(|e| format!("--time: {e}"))?);
                    }
                }
                a["time"] = time;
            }
            print(&tb.call("model_import", a)?.json);
        }
        "bake" => {
            let mut a = json!({"project": need()?, "force": has(args, "--force")});
            if let Some(v) = flag(args, "--scene") {
                a["scene"] = json!(v);
            }
            if let Some(v) = flag(args, "--seed") {
                a["seed"] = json!(v.parse::<u64>().map_err(|e| format!("--seed: {e}"))?);
            }
            print(&tb.call("sim_bake", a)?.json);
        }
        "render" => {
            let mut a = json!({"project": need()?, "wait": false});
            if let Some(o) = flag(args, "-o") {
                a["output"] = json!(o);
            }
            if has(args, "--draft") {
                a["quality"] = json!("draft");
            }
            if has(args, "--no-audio") {
                a["audio"] = json!(false);
            }
            if has(args, "--unbaked") {
                a["unbaked"] = json!(true);
            }
            if let Some(v) = flag(args, "--scale") {
                a["scale"] = json!(v.parse::<f64>().map_err(|e| format!("--scale: {e}"))?);
            }
            if let Some(v) = flag(args, "--every") {
                a["every"] = json!(v.parse::<u64>().map_err(|e| format!("--every: {e}"))?);
            }
            renderer_flags(args, &mut a)?;
            for f in ["from", "to"] {
                if let Some(v) = flag(args, &format!("--{f}")) {
                    a[f] = json!(v.parse::<f64>().map_err(|e| e.to_string())?);
                }
            }
            let job = tb.call("render", a)?.json["job"].as_str().unwrap_or("render-1").to_string();
            loop {
                let s = tb.call("render_status", json!({"job": job}))?.json;
                match s["state"].as_str() {
                    Some("running") => {
                        eprint!("\r{:>5.1}%  {}/{} frames  {}   ", s["progress"].as_f64().unwrap_or(0.0) * 100.0, s["frames_done"], s["frames"], s["status"].as_str().unwrap_or(""));
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                    Some("done") => {
                        eprintln!();
                        print(&s["report"]);
                        print_profile(&s["report"]);
                        if s["ok"] == false {
                            return Err(format!("rendered, but not as asked: {}", s["errors"]));
                        }
                        break;
                    }
                    _ => {
                        eprintln!();
                        return Err(s["error"].as_str().unwrap_or("render failed").to_string());
                    }
                }
            }
        }
        "track" => {
            let mut a = json!({"video": target.clone().ok_or("track needs a video")?});
            let nums = |s: String| -> Result<Value, String> { s.split(',').map(|v| v.trim().parse::<f64>().map(|x| json!(x)).map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>().map(Value::Array) };
            for k in ["color"] {
                if let Some(v) = flag(args, &format!("--{k}")) {
                    a[k] = json!(v);
                }
            }
            for k in ["point", "box", "region"] {
                if let Some(v) = flag(args, &format!("--{k}")) {
                    a[k] = nums(v)?;
                }
            }
            for k in ["tolerance", "search", "from", "to", "width"] {
                if let Some(v) = flag(args, &format!("--{k}")) {
                    a[k] = json!(v.parse::<f64>().map_err(|e| e.to_string())?);
                }
            }
            if let Some(w) = a.get("width").and_then(Value::as_f64) {
                a["width"] = json!(w as u64);
            }
            if has(args, "--keys") || flag(args, "--layer").is_some() {
                let mut k = json!({});
                if let Some(s) = flag(args, "--scale") {
                    k["scale"] = json!(s.parse::<f64>().map_err(|e| e.to_string())?);
                }
                if let Some(at) = flag(args, "--at") {
                    k["at"] = json!(at.parse::<f64>().map_err(|e| e.to_string())?);
                }
                if let Some(l) = flag(args, "--layer") {
                    k["layer"] = json!(l);
                }
                a["keys"] = k;
            }
            print(&tb.call("track", a)?.json);
        }
        "fit" => {
            let file = target.clone().ok_or("fit needs a samples JSON file ([[t, value], …], or a track output)")?;
            let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            // A track output: its found frames' centroids.
            let samples = match v.get("track").and_then(Value::as_array) {
                Some(rows) => rows.iter().filter(|r| r["found"] == true).map(|r| json!([r["t"], [r["x"], r["y"]]])).collect(),
                None => v.get("samples").cloned().unwrap_or(v),
            };
            let mut a = json!({"samples": samples});
            if let Some(f) = flag(args, "--fps") {
                a["fps"] = json!(f.parse::<f64>().map_err(|e| e.to_string())?);
            }
            print(&tb.call("fit_curve", a)?.json);
        }
        "help" | "--help" | "-h" => println!("{USAGE}"),
        other => return Err(format!("unknown command '{other}'\n\n{USAGE}")),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod sim_tests;
