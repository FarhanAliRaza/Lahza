//! The `character` component: a drawn character that acts.
//!
//! The drawing is the user's own layers, one set per view (`front`,
//! `three_quarter`, `side`, …); the component makes them act from a few
//! lines of intent instead of hundreds of keys:
//!
//! - `view`: which drawing shows (switched in one frame, like a cut to a
//!   new drawing).
//! - `poses` + `act`: named poses (offsets of parts' rotation, position,
//!   scale, opacity from the drawing) played at cue times, on twos by
//!   default: each move is a few held drawings, not a smooth tween.
//! - `blink`: the open and closed eyes swapped at seeded, irregular
//!   intervals.
//! - `breathe`: a slow rise and fall of a part's scale.
//! - `mouth`: lip sync from the narration's word track: mouth drawings
//!   chosen by each word's letters (open, wide, round, closed), changed at
//!   most `rate` times a second, resting between phrases.
//! - `springs`: secondary motion: a part (hair, a plait, a sleeve, an
//!   ear-ring) lags behind and overshoots the rotation of the part it
//!   hangs from, then settles.
//!
//! Children: one comp per view (`<component>/<view>`) holding that view's
//! layers as `<component>/<view>-<id>`.

use crate::components::Ctx;
use serde_json::{json, Map, Value};

type R<T> = Result<T, String>;

fn resolve(v: &Value, ctx: &Ctx, what: &str) -> R<f64> {
    let r: crate::timeref::TimeRef = serde_json::from_value(v.clone()).map_err(|e| format!("character {what}: {e}"))?;
    let base = crate::time::TimeBase::new(ctx.fps);
    r.resolve(ctx.markers, &base, &mut crate::timeref::NoElements).map_err(|e| format!("character {what}: {e}"))
}

fn round3(t: f64) -> f64 {
    (t * 1000.0).round() / 1000.0
}

/// The layer with `id` anywhere in a layer tree.
fn find<'a>(layers: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    for l in layers.iter_mut() {
        if l["id"] == id {
            return Some(l);
        }
        if let Some(kids) = l.get_mut("layers").and_then(Value::as_array_mut) {
            if let Some(f) = find(kids, id) {
                return Some(f);
            }
        }
    }
    None
}

/// A transform channel's drawn value (its constant, or its first key's).
fn base_of(layer: &Value, channel: &str, default: Value) -> Value {
    let v = &layer["transform"][channel];
    match v {
        Value::Null => default,
        Value::Object(o) => o.get("keys").and_then(|k| k.get(0)).and_then(|k| k.get("v")).cloned().or_else(|| o.get("base").cloned()).unwrap_or(default),
        other => other.clone(),
    }
}

fn vec2(v: &Value) -> [f64; 2] {
    match v {
        Value::Array(a) => [a.first().and_then(Value::as_f64).unwrap_or(0.0), a.get(1).and_then(Value::as_f64).unwrap_or(0.0)],
        Value::Number(n) => {
            let x = n.as_f64().unwrap_or(0.0);
            [x, x]
        }
        _ => [0.0, 0.0],
    }
}

/// A pose's change to one channel of one part.
#[derive(Clone, Copy)]
enum Delta {
    Rotation(f64),
    Position([f64; 2]),
    Scale([f64; 2]),
    Opacity(f64),
}

const CHANNELS: [&str; 4] = ["rotation", "position", "scale", "opacity"];

fn delta(pose: &Value, part: &str, channel: &str) -> Option<Delta> {
    let p = pose.get(part)?;
    let v = p.get(channel)?;
    Some(match channel {
        "rotation" => Delta::Rotation(v.as_f64()?),
        "position" => Delta::Position(vec2(v)),
        "scale" => Delta::Scale(vec2(v)),
        _ => Delta::Opacity(v.as_f64()?),
    })
}

/// The channel's value with a pose's delta (neutral without one).
fn posed(base: &Value, channel: &str, d: Option<Delta>) -> Value {
    match channel {
        "rotation" => json!(base.as_f64().unwrap_or(0.0) + if let Some(Delta::Rotation(r)) = d { r } else { 0.0 }),
        "position" => {
            let b = vec2(base);
            let o = if let Some(Delta::Position(o)) = d { o } else { [0.0, 0.0] };
            json!([b[0] + o[0], b[1] + o[1]])
        }
        "scale" => {
            let b = vec2(base);
            let s = if let Some(Delta::Scale(s)) = d { s } else { [1.0, 1.0] };
            json!([b[0] * s[0], b[1] * s[1]])
        }
        _ => {
            let b = base.as_f64().unwrap_or(1.0);
            json!(if let Some(Delta::Opacity(o)) = d { o } else { b })
        }
    }
}

/// A cue of `act`: time, pose name, move length (s), ease.
struct Cue {
    t: f64,
    pose: String,
    dur: f64,
    ease: Value,
}

/// Smooth progress of a move (for the springs' drivers).
fn smooth(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

pub fn generate(params: &Value, ctx: &Ctx) -> R<Vec<Value>> {
    let views = params.get("views").and_then(Value::as_object).filter(|v| !v.is_empty()).ok_or("character: needs \"views\": {name: [layers], …}")?;
    let names: Vec<String> = views.keys().cloned().collect();
    let frame = 1.0 / ctx.fps.as_f64();
    let on_twos = params.get("on").and_then(Value::as_str).unwrap_or("twos") != "ones";
    let step = if on_twos { Some(ctx.fps.as_f64() / 2.0) } else { None };

    // Which view shows when: [(t, name)].
    let mut view_keys: Vec<(f64, String)> = match params.get("view") {
        None | Some(Value::Null) => vec![(0.0, names[0].clone())],
        Some(Value::String(s)) => vec![(0.0, s.clone())],
        Some(Value::Array(keys)) => {
            let mut out = Vec::new();
            for k in keys {
                let t = resolve(k.get("at").unwrap_or(&json!(0)), ctx, "view.at")?;
                let v = k.get("v").and_then(Value::as_str).ok_or("character view: each key needs \"v\": a view name")?;
                out.push((t, v.to_string()));
            }
            out.sort_by(|a, b| a.0.total_cmp(&b.0));
            out
        }
        Some(_) => return Err("character view: a view name or [{at, v}, …]".into()),
    };
    for (_, v) in &view_keys {
        if !views.contains_key(v) {
            return Err(format!("character view: no view '{v}' (views: {})", names.join(", ")));
        }
    }
    if view_keys.first().is_some_and(|k| k.0 > 0.0) {
        let first = view_keys[0].1.clone();
        view_keys.insert(0, (0.0, first));
    }

    // Cues.
    let poses = params.get("poses").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut cues = Vec::new();
    for c in params.get("act").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
        let pose = c.get("pose").and_then(Value::as_str).ok_or("character act: each cue needs \"pose\"")?.to_string();
        if pose != "neutral" && !poses.contains_key(&pose) {
            return Err(format!("character act: no pose '{pose}' (poses: {})", poses.keys().cloned().collect::<Vec<_>>().join(", ")));
        }
        let t = resolve(c.get("at").unwrap_or(&json!(0)), ctx, "act.at")?;
        let dur = match c.get("dur") {
            None => 6.0 * frame,
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
            Some(Value::String(s)) => crate::time::Duration::parse(s).and_then(|d| d.seconds(&crate::time::TimeBase::new(ctx.fps))).map_err(|e| format!("character act.dur: {e}"))?,
            Some(_) => return Err("character act.dur: seconds or \"6f\"".into()),
        };
        cues.push(Cue { t, pose, dur: dur.max(frame), ease: c.get("ease").cloned().unwrap_or(json!("gesture")) });
    }
    cues.sort_by(|a, b| a.t.total_cmp(&b.t));
    let empty = Map::new();
    let pose_of = |name: &str| -> Value { Value::Object(poses.get(name).and_then(Value::as_object).cloned().unwrap_or_else(|| empty.clone())) };
    // Every part any pose moves, and which channels.
    let mut moved: Vec<(String, &str)> = Vec::new();
    for p in poses.values() {
        if let Some(parts) = p.as_object() {
            for (part, chans) in parts {
                for ch in CHANNELS {
                    if chans.get(ch).is_some() && !moved.iter().any(|(a, b)| a == part && *b == ch) {
                        moved.push((part.clone(), ch));
                    }
                }
            }
        }
    }

    let springs: Vec<Value> = params.get("springs").and_then(Value::as_array).cloned().unwrap_or_default();
    let until = params.get("until").map(|v| resolve(v, ctx, "until")).transpose()?.unwrap_or(120.0);

    let mut out = Vec::new();
    for name in &names {
        let mut layers: Vec<Value> = views[name].as_array().cloned().ok_or_else(|| format!("character views.{name}: a list of layers"))?;
        // Poses: keys on each moved part's channels.
        if !cues.is_empty() {
            for (part, ch) in &moved {
                let Some(layer) = find(&mut layers, part) else { continue };
                let default = match *ch {
                    "rotation" => json!(0),
                    "position" => json!([0, 0]),
                    "scale" => json!([1, 1]),
                    _ => json!(1),
                };
                let base = base_of(layer, ch, default);
                let mut keys = Vec::new();
                if cues[0].t > 0.0 {
                    keys.push(json!({"at": 0, "v": posed(&base, ch, None)}));
                }
                for c in &cues {
                    let d = delta(&pose_of(&c.pose), part, ch);
                    keys.push(json!({"at": round3(c.t), "v": posed(&base, ch, d), "dur": round3(c.dur), "ease": c.ease, "anchor": "start"}));
                }
                let mut prop = json!({"keys": keys});
                if let Some(s) = step {
                    prop["step_fps"] = json!(s);
                }
                layer["transform"][*ch] = prop;
            }
        }
        // Springs: a part lags the rotation of the part it hangs from.
        for s in &springs {
            let part = s.get("part").and_then(Value::as_str).ok_or("character springs: each needs \"part\"")?;
            let follow = s.get("follow").and_then(Value::as_str).ok_or("character springs: each needs \"follow\" (the part it hangs from)")?;
            if moved.iter().any(|(p, c)| p == part && *c == "rotation") {
                return Err(format!("character springs: '{part}' is posed; spring a part the poses leave alone"));
            }
            let (k, c, gain) = (s.get("stiffness").and_then(Value::as_f64).unwrap_or(90.0), s.get("damping").and_then(Value::as_f64).unwrap_or(7.0), s.get("gain").and_then(Value::as_f64).unwrap_or(1.0));
            // The driver's posed rotation offset over time.
            let drive = |t: f64| -> f64 {
                let mut v = 0.0;
                for cue in &cues {
                    if t < cue.t {
                        break;
                    }
                    let target = match delta(&pose_of(&cue.pose), follow, "rotation") {
                        Some(Delta::Rotation(r)) => r,
                        _ => 0.0,
                    };
                    v += (target - v) * smooth((t - cue.t) / cue.dur);
                }
                v
            };
            if cues.is_empty() {
                continue;
            }
            let Some(layer) = find(&mut layers, part) else { continue };
            let base = base_of(layer, "rotation", json!(0)).as_f64().unwrap_or(0.0);
            let end = (cues.last().map(|c| c.t + c.dur).unwrap_or(0.0) + 3.0).min(until);
            let (dt, mut phi, mut vel) = (1.0 / 240.0, drive(0.0), 0.0);
            let mut keys = Vec::new();
            let sample = 1.0 / step.unwrap_or(ctx.fps.as_f64());
            let mut next = 0.0;
            let mut t = 0.0;
            while t <= end {
                let th = drive(t);
                if t + 1e-9 >= next {
                    keys.push(json!({"at": round3(t), "v": ((base + gain * (phi - th)) * 100.0).round() / 100.0, "ease": "linear"}));
                    next += sample;
                }
                vel += (-k * (phi - th) - c * vel) * dt;
                phi += vel * dt;
                t += dt;
            }
            // Drop keys that change nothing (rest).
            keys.dedup_by(|a, b| a["v"] == b["v"]);
            let mut prop = json!({"keys": keys});
            if let Some(s) = step {
                prop["step_fps"] = json!(s);
            }
            layer["transform"]["rotation"] = prop;
        }
        // Blinks: the closed eyes for a few frames at irregular intervals.
        if let Some(b) = params.get("blink").filter(|b| !b.is_null()) {
            let open = b.get("open").and_then(Value::as_str).ok_or("character blink: needs \"open\" (the open eyes' layer)")?;
            let closed = b.get("closed").and_then(Value::as_str).ok_or("character blink: needs \"closed\" (the closed eyes' layer)")?;
            let every = b.get("every").and_then(Value::as_f64).unwrap_or(3.2).max(0.5);
            let dur = b.get("dur").and_then(Value::as_f64).unwrap_or(4.0 * frame).max(frame);
            let seed = b.get("seed").and_then(Value::as_u64).unwrap_or(1) as u32;
            let mut times = Vec::new();
            let mut t = every * 0.4;
            let mut i = 0u32;
            while t < until {
                times.push(t);
                let h = crate::noise::hash3(i as i32, 3, 0, seed) as f64;
                // Now and then a double blink.
                t += if h < 0.12 { dur * 2.5 } else { every * (0.55 + 0.9 * h) };
                i += 1;
            }
            let hold = |shown_in_blink: f64| -> Value {
                let mut keys = vec![json!({"at": 0, "v": 1.0 - shown_in_blink})];
                for &t in &times {
                    keys.push(json!({"at": round3(t), "v": shown_in_blink, "ease": "hold", "dur": round3(frame)}));
                    keys.push(json!({"at": round3(t + dur), "v": 1.0 - shown_in_blink, "ease": "hold", "dur": round3(frame)}));
                }
                json!({"keys": keys})
            };
            if let Some(l) = find(&mut layers, open) {
                l["transform"]["opacity"] = hold(0.0);
            }
            if let Some(l) = find(&mut layers, closed) {
                l["transform"]["opacity"] = hold(1.0);
            }
        }
        // Breathing: a slow sine on a part's scale (anchor it at the base).
        if let Some(b) = params.get("breathe").filter(|b| !b.is_null()) {
            let part = b.get("part").and_then(Value::as_str).ok_or("character breathe: needs \"part\"")?;
            let amount = b.get("amount").and_then(Value::as_f64).unwrap_or(0.015);
            let period = b.get("period").and_then(Value::as_f64).unwrap_or(3.6).max(0.5);
            if let Some(l) = find(&mut layers, part) {
                let sine = json!({"type": "sine", "hz": 1.0 / period, "amp": [amount * 0.4, amount]});
                let scale = &mut l["transform"]["scale"];
                match scale {
                    Value::Object(o) if o.contains_key("keys") => {
                        o.entry("add").or_insert(json!([])).as_array_mut().map(|a| a.push(sine));
                    }
                    other => {
                        let base = if other.is_null() { json!([1, 1]) } else { json!(vec2(other)) };
                        *other = json!({"base": base, "add": [sine]});
                    }
                }
            }
        }
        // Lip sync.
        if let Some(m) = params.get("mouth").filter(|m| !m.is_null()) {
            let shapes = m.get("shapes").and_then(Value::as_object).ok_or("character mouth: needs \"shapes\": {rest, open, wide, round, closed: layer ids}")?;
            let rest = shapes.get("rest").and_then(Value::as_str).ok_or("character mouth.shapes: needs \"rest\"")?.to_string();
            let pick = |want: &str| -> String {
                let chain: &[&str] = match want {
                    "wide" => &["wide", "open"],
                    "round" => &["round", "open"],
                    "closed" => &["closed", "rest"],
                    "open" => &["open", "wide", "round"],
                    _ => &["rest"],
                };
                chain.iter().find_map(|k| shapes.get(*k).and_then(Value::as_str)).unwrap_or(&rest).to_string()
            };
            let track = m.get("track").and_then(Value::as_str).unwrap_or("word");
            let words = ctx.markers.get(track).ok_or_else(|| format!("character mouth: no '{track}' track (narration_import builds it)"))?;
            let from = m.get("from").map(|v| resolve(v, ctx, "mouth.from")).transpose()?.unwrap_or(f64::NEG_INFINITY);
            let to = m.get("to").map(|v| resolve(v, ctx, "mouth.to")).transpose()?.unwrap_or(f64::INFINITY);
            let rate = m.get("rate").and_then(Value::as_f64).unwrap_or(12.0).clamp(4.0, 30.0);
            let tick = 1.0 / rate;
            // (time, shape) changes.
            let mut seq: Vec<(f64, String)> = vec![(0.0, rest.clone())];
            let ws: Vec<(f64, f64, String)> = words.markers.iter().filter(|w| w.t >= from && w.t < to).filter_map(|w| Some((w.t, w.end.unwrap_or(w.t + 0.25), w.label.clone()?))).collect();
            for (i, (t0, t1, word)) in ws.iter().enumerate() {
                let shapes = visemes(word);
                let n = shapes.len().max(1);
                let span = (t1 - t0).max(tick);
                // As many drawings as the rate allows over the word.
                let slots = ((span / tick).floor() as usize).clamp(1, n);
                for s in 0..slots {
                    let t = t0 + span * s as f64 / slots as f64;
                    let v = &shapes[s * n / slots];
                    let shape = pick(v);
                    if seq.last().is_some_and(|l| l.1 == shape) {
                        continue;
                    }
                    // On the rate's grid (no two changes closer than a tick).
                    let t = (t / tick).round() * tick;
                    if seq.last().is_some_and(|l| t - l.0 < tick * 0.99) {
                        continue;
                    }
                    seq.push((t, shape));
                }
                // Rest in a pause.
                let next = ws.get(i + 1).map(|w| w.0).unwrap_or(f64::INFINITY);
                if next - t1 > 0.18 {
                    let t = ((t1 + 0.02) / tick).round() * tick;
                    if seq.last().is_some_and(|l| l.1 != rest && t - l.0 >= tick * 0.99) {
                        seq.push((t, rest.clone()));
                    }
                }
            }
            let ids: Vec<String> = ["rest", "open", "wide", "round", "closed"].iter().filter_map(|k| shapes.get(*k).and_then(Value::as_str).map(String::from)).collect();
            for id in ids {
                let Some(l) = find(&mut layers, &id) else { continue };
                let mut keys = vec![json!({"at": 0, "v": if id == rest { 1 } else { 0 }})];
                let mut shown = id == rest;
                for (t, s) in &seq {
                    let now = *s == id;
                    if now != shown {
                        keys.push(json!({"at": round3(*t), "v": if now { 1 } else { 0 }, "ease": "hold", "dur": round3(frame)}));
                        shown = now;
                    }
                }
                l["transform"]["opacity"] = json!({"keys": keys});
            }
        }
        // The view's own ids: <view>-<id>, references inside it too.
        prefix_tree(&mut layers, &format!("{name}-"));
        // Shown while it is the current view.
        let mut keys = Vec::new();
        let mut shown = None;
        for (t, v) in &view_keys {
            let now = v == name;
            if shown != Some(now) {
                if shown.is_none() {
                    keys.push(json!({"at": 0, "v": if now { 1 } else { 0 }}));
                } else {
                    keys.push(json!({"at": round3(*t), "v": if now { 1 } else { 0 }, "ease": "hold", "dur": round3(frame)}));
                }
                shown = Some(now);
            }
        }
        out.push(json!({"id": name, "kind": "comp", "layers": layers, "transform": {"opacity": if keys.len() == 1 { keys[0]["v"].clone() } else { json!({"keys": keys}) }}}));
    }
    Ok(out)
}

/// Prefixes every id in a layer tree, and the references to them.
pub(crate) fn prefix_tree(layers: &mut [Value], prefix: &str) {
    crate::components::rename(layers, prefix, true);
    for l in layers.iter_mut() {
        if let Some(kids) = l.get_mut("layers").and_then(Value::as_array_mut) {
            prefix_tree(kids, prefix);
        }
    }
}

/// Mouth drawings for a word, in order: one per vowel group, with closed
/// lips for m, b, p (and f, v: lip on teeth) between them.
pub(crate) fn visemes(word: &str) -> Vec<&'static str> {
    let w: Vec<char> = word.to_lowercase().chars().filter(|c| c.is_alphabetic()).collect();
    let mut out: Vec<&'static str> = Vec::new();
    let mut i = 0;
    while i < w.len() {
        let c = w[i];
        let v = match c {
            'm' | 'b' | 'p' | 'f' | 'v' => Some("closed"),
            'o' | 'u' | 'w' => Some("round"),
            'e' | 'i' | 'y' => Some("wide"),
            'a' => Some("open"),
            _ => None,
        };
        if let Some(v) = v {
            if out.last() != Some(&v) {
                out.push(v);
            }
        }
        i += 1;
    }
    if out.is_empty() {
        out.push("open");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::{Compiled, Content, LayerState};

    fn figure() -> Value {
        // A head (anchored at the neck) with eyes, three mouths and a plait
        // hanging from it, and an arm.
        let view = |dx: f64| json!([
            {"id": "head", "kind": "shape", "shape": "circle", "size": [100, 120], "fill": "#e0b090", "transform": {"position": [dx, 0], "anchor": [0, 60]}, "layers": null},
            {"id": "eyes", "kind": "shape", "shape": "rect", "size": [50, 8], "fill": "#000000", "parent": "head", "transform": {"position": [0, -10]}},
            {"id": "shut", "kind": "shape", "shape": "rect", "size": [50, 2], "fill": "#000000", "parent": "head", "transform": {"position": [0, -8]}},
            {"id": "m-rest", "kind": "shape", "shape": "rect", "size": [20, 3], "fill": "#000000", "parent": "head", "transform": {"position": [0, 30]}},
            {"id": "m-open", "kind": "shape", "shape": "circle", "size": [18, 16], "fill": "#000000", "parent": "head", "transform": {"position": [0, 30]}},
            {"id": "m-round", "kind": "shape", "shape": "circle", "size": [10, 12], "fill": "#000000", "parent": "head", "transform": {"position": [0, 30]}},
            {"id": "plait", "kind": "shape", "shape": "rect", "size": [12, 90], "fill": "#402010", "parent": "head", "transform": {"position": [40, 40], "anchor": [0, -45]}},
            {"id": "arm", "kind": "shape", "shape": "rect", "size": [20, 100], "fill": "#806040", "transform": {"position": [dx + 70.0, 80], "anchor": [0, -50]}}
        ]);
        let mut front = view(0.0);
        let mut side = view(10.0);
        for v in [&mut front, &mut side] {
            for l in v.as_array_mut().unwrap() {
                l.as_object_mut().unwrap().remove("layers");
            }
        }
        json!({
            "views": {"front": front, "side": side},
            "view": [{"at": 0, "v": "front"}, {"at": 2.0, "v": "side"}],
            "poses": {"nod": {"head": {"rotation": 12}}, "reach": {"arm": {"rotation": -70}, "head": {"rotation": -6}}},
            "act": [{"at": 0.5, "pose": "nod", "dur": "6f"}, {"at": "word:bury", "pose": "reach", "dur": "8f"}, {"at": 2.6, "pose": "neutral"}],
            "blink": {"open": "eyes", "closed": "shut", "every": 1.0, "seed": 4},
            "breathe": {"part": "arm", "amount": 0.02},
            "mouth": {"shapes": {"rest": "m-rest", "open": "m-open", "round": "m-round"}},
            "springs": [{"part": "plait", "follow": "head"}]
        })
    }

    fn project() -> crate::document::Project {
        let mut p = crate::document::Project::new(640, 480, crate::time::Fps::whole(30), 4.0);
        p.scenes.push(crate::document::Scene::new("s1"));
        let words = [("She", 0.3, 0.5), ("would", 0.5, 0.8), ("bury", 1.2, 1.6), ("them", 1.6, 1.9), ("alive.", 1.9, 2.4)];
        p.markers.insert(crate::markers::MarkerTrack {
            name: "word".into(),
            source: None,
            markers: words.iter().map(|(w, t, e)| crate::markers::Marker { t: *t, end: Some(*e), label: Some(w.to_string()), ..Default::default() }).collect(),
        });
        let p = crate::edit::apply(&p, &[json!({"op": "add", "scene": "s1", "id": "olga", "kind": "component", "component": "character", "params": figure(), "transform": {"position": [320, 200]}})]).unwrap().project;
        p
    }

    fn layer<'a>(frame: &'a [LayerState], id: &str) -> Option<&'a LayerState> {
        for l in frame {
            if &*l.id == id {
                return Some(l);
            }
            if let Content::Group(kids) = &l.content {
                if let Some(f) = layer(kids, id) {
                    return Some(f);
                }
            }
        }
        None
    }

    #[test]
    fn a_character_acts_blinks_talks_and_its_plait_follows() {
        let p = project();
        let c = Compiled::new(&p);
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        let at = |t: f64| c.frame(t).layers;
        let opacity = |t: f64, id: &str| layer(&at(t), id).map(|l| l.opacity).unwrap_or(0.0);
        // The view: front, then the side drawing from 2 s.
        assert!(opacity(1.0, "olga/front-head") > 0.99 && opacity(1.0, "olga/side-head") < 0.01);
        assert!(opacity(2.5, "olga/side-head") > 0.99 && opacity(2.5, "olga/front-head") < 0.01);
        // The nod: the head turns 12° by the end of its move, on twos
        // (held for two frames at a time while it moves).
        let angle = |t: f64, id: &str| {
            let frame = at(t);
            let m = layer(&frame, id).unwrap().matrix.0;
            m[3].atan2(m[0]).to_degrees()
        };
        assert!(angle(0.4, "olga/front-head").abs() < 0.5);
        assert!((angle(1.0, "olga/front-head") - 12.0).abs() < 0.5, "nod: {}", angle(1.0, "olga/front-head"));
        let f = 1.0 / 30.0;
        let moving: Vec<f64> = (0..6).map(|k| angle(0.5 + k as f64 * f, "olga/front-head")).collect();
        assert!(moving.windows(2).filter(|w| (w[0] - w[1]).abs() < 1e-6).count() >= 2, "on twos: {moving:?}");
        // The reach lands on "bury".
        assert!(angle(1.2 + 10.0 * f, "olga/front-arm") < -60.0);
        // Blinks: the shut eyes show sometimes, never with the open ones.
        let (mut shut, mut both) = (0, 0);
        for k in 0..60 {
            let t = k as f64 * f;
            let (o, s) = (opacity(t, "olga/front-eyes"), opacity(t, "olga/front-shut"));
            shut += (s > 0.5) as u32;
            both += (o > 0.5 && s > 0.5) as u32;
        }
        assert!(shut >= 2 && shut <= 20, "blinks: {shut} frames shut");
        assert_eq!(both, 0);
        // Lip sync: exactly one mouth at a time; "would" rounds the lips,
        // the pause after "would" rests them.
        for k in 0..60 {
            let t = k as f64 * f;
            let shown = ["m-rest", "m-open", "m-round"].iter().filter(|m| opacity(t, &format!("olga/front-{m}")) > 0.5).count();
            assert_eq!(shown, 1, "one mouth at {t:.2}s");
        }
        assert!((0..9).any(|k| opacity(0.5 + k as f64 * f, "olga/front-m-round") > 0.5), "\"would\" rounds the lips");
        assert!(opacity(1.05, "olga/front-m-rest") > 0.5, "rests in the pause");
        // The plait lags the nod: it swings back, past rest, and settles.
        let plait = |t: f64| angle(t, "olga/front-plait") - angle(t, "olga/front-head");
        let swing: Vec<f64> = (0..40).map(|k| plait(0.5 + k as f64 * f)).collect();
        let (lo, hi) = swing.iter().fold((f64::MAX, f64::MIN), |a, &v| (a.0.min(v), a.1.max(v)));
        assert!(lo < -3.0 && hi > 0.5, "the plait lags and overshoots: {lo:.1}..{hi:.1}");
        let settled = angle(3.9, "olga/side-plait") - angle(3.9, "olga/side-head");
        assert!(settled.abs() < 1.0, "and settles (in the side view, shown by then): {settled}");
    }

    #[test]
    fn visemes_follow_the_letters() {
        assert_eq!(visemes("bury"), vec!["closed", "round", "wide"]);
        assert_eq!(visemes("Olga,"), vec!["round", "open"]);
        assert_eq!(visemes("hmm"), vec!["closed"]);
        assert_eq!(visemes("st"), vec!["open"]);
    }
}
