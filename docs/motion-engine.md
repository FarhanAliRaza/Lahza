# Motion engine (phase 1)

A timing-first motion-graphics engine an AI agent drives through MCP, built
from [`notes/MOTION_ENGINE_DESIGN.md`](../notes/MOTION_ENGINE_DESIGN.md).
Phase 1 is the time and motion core with a GPU 2D renderer and the agent
interface; the editor UI comes in the next phase. The recording editor and
exporter are unchanged.

| Crate | What it does |
|---|---|
| [`crates/motion-core`](../crates/motion-core) | Project document, rational time, stepped clocks, the measured curve presets, marker tracks, time references with sync anchors, additive tracks, per-glyph text animators, precomps, track mattes, effects, scene transitions, atomic edit ops with inverses, `check`. Pure Rust, no GPU, no I/O beyond project folders. |
| [`crates/motion-audio`](../crates/motion-audio) | Music → marker tracks: tempo (with a tempo map when it changes), meter (3/4, 4/4), first downbeat, beat/bar/half/sixteenth/triplet grids, straight vs triplet feel, onsets per band (refined to ~1 ms), `hit`, `stop` (silence→hit), `drop` (bass dropout before a downbeat), `music.start/end`. |
| [`crates/motion-render`](../crates/motion-render) | Display list of SDF shapes, Bézier paths, HarfBuzz-shaped SDF glyphs and images binned into 16×16 tiles; Vulkan compute rasteriser on `blade-graphics` with a CPU path that runs the same math; offscreen groups for precomps, mattes, blur/shadow/glow (large blurs at reduced resolution); shutter motion blur; frame cache; export through ffmpeg (NVENC/VAAPI/libx264, VP9, GIF) with audio mix and ducking; contact sheets. |
| [`crates/motion-track`](../crates/motion-track) | Tracking footage: a flat region followed frame by frame as one plane (direct alignment of the picture, no model), and the lens and pose a rectangle seen in perspective implies. Pure Rust, no GPU, no I/O. |
| [`crates/motion-mcp`](../crates/motion-mcp) | `lahza mcp` (MCP server on the official `rmcp` SDK) and `lahza motion …` (CLI). Both run one transport-free `Toolbox`. |

## Use it from an agent

```bash
claude mcp add lahza -- lahza mcp
```

Any MCP client works: the server speaks stdio. `lahza-motion mcp` (from
`cargo build -p lahza-motion-mcp`) is the same server without the desktop
dependencies. Pass `--cpu` to force the CPU renderer.

Tools: `project_create`, `project_open`, `project_info`, `timeline_get`,
`markers_query`, `markers_import`, `edit_apply`, `check`, `snapshot`,
`render`, `render_status`, `history`, `audio_analyze`, `media_import`,
`blender_run`, `sim_bake`, `recording_info`, `recording_place`, `recording_edit`,
`recording_export`, `sfx_add`, `recording_sound_add`.
Resources: `lahza://guide` (the production loop and timing rules),
`lahza://schema` (the project format), `lahza://catalog` (presets with
their measured numbers, curves, anchors, references, layer kinds, ops),
`lahza://styles` and `lahza://styles/<pack>`.
Prompts: `make_promo`, `make_explainer`, `make_product_demo`, `make_ident`.

The loop: create a project with a style pack and the music → `audio_analyze`
→ `markers_query` → `edit_apply` scene by scene, anchoring keys to markers
(`"at": "beat:13", "anchor": "peak", "lead": -1`) → `check` (no errors,
drift ≤ ±1 frame) → `snapshot` contact sheet at the sync points → `render`.

## Use it from the shell

```bash
lahza motion create promo --style promo.kinetic --duration 20 --music track.wav
lahza motion analyze promo.lahza
lahza motion apply promo.lahza ops.json
lahza motion check promo.lahza
lahza motion sync-check promo.lahza --tracks beat    # events off the beat; --all lists every event
lahza motion snapshot promo.lahza --sheet -o sheet.png
lahza motion render promo.lahza -o promo.mp4          # --draft, --from/--to, --no-audio
```

### Profiling exports and changing a soundtrack

```bash
lahza motion render promo.lahza --profile -o picture.mp4 > render.json
lahza motion render effects.lahza --video-from picture.mp4 -o effects.mp4
```

`--profile` prints timings to stderr and includes them in the JSON report.
`seconds` covers the frame loop through encoder shutdown. `profile.setup_ms`
measures device creation, encoder selection and input preparation separately.
Rows containing `›` are included in their parent. The footage wait measures
time on the rendering thread, so decoding that overlaps drawing can be
nearly invisible there. `footage_frames_decoded` counts source frames.

Use `--video-from` (the render tool's `video_from`) only when the picture is
locked. It copies the selected H.264 video stream and mixes the current
project's audio into a separate MP4. It checks size, frame rate, duration
and frame count. It ignores all visual edits, including text, and cannot
tell whether two projects look alike. Use a normal export after a visual
change. Ranges, draft quality and picture overrides require a normal export.

The [Reflex export benchmark](motion-export-performance.md) includes
measurements, comparison commands and checks for frame and audio timing.

## Timing model in one paragraph

A key is a *move* that arrives at its value. Without `dur` it is a classic
keyframe; with `dur` (or an anchor other than `end`) it is placed so its
`start`, `peak` speed, `land` (98%) or `end` falls on `at + lead`. Times are
numbers or references: `beat:17`, `bar:5`, `word:canal`, `hit:2`,
`#title.end + 0.25`, `bar:5 - 2f`. Cuts on markers lead by one frame. Moves
that overlap take over from the current value, so motion never jumps.
Additive `drift`, `wiggle` and `sine` tracks sit on top ("nothing stops
dead"). `step_fps` on a layer or scene gives stop-motion with bit-identical
held frames while the camera stays smooth. `check` measures each anchor on
the real frame grid, through stepping and pre-roll, and reports the drift.

## Verified in this phase

- Curve presets reproduce the study numbers (tests in `motion-core/src/curve.rs`):
  snap/glide/settle 90% frames, `enter` 90% in 4–6 f, `pop` 9% overshoot
  settling ≤ 6 f with its peak at 2.5 f, `land` 6–17% overshoot, bounce
  durations ×0.43 and heights ×0.18.
- Anchored peaks land within ±0.5 frame of their marker after lead.
- Audio: synthetic rebuilds of the study tracks — 90 BPM with the first
  downbeat at 1.093 s, 110 BPM, 133.3 BPM with triplet feel, stop→hit,
  bass drop before a downbeat — within one 25 fps frame.
- Rendering is deterministic; GPU (Vulkan) and CPU output match within
  3/255 per channel (run with a Vulkan device; on llvmpipe set
  `LAHZA_MOTION_SOFTWARE_GPU=1`).
- Benchmark `crates/motion-mcp/tests/promo.rs`: an original 20 s
  kinetic-type promo on a supplied track, built only through tool calls;
  `check` passes with every anchor within ±1 frame; the draft renders with
  audio. `LAHZA_PROMO_OUT=<dir>` keeps the contact sheet and a full render.

Performance, 1080p, 200 animated shapes and four per-glyph text layers
(`cargo test -p lahza-motion-render --release -- --ignored --nocapture benchmark`):
frame evaluation 0.16 ms and display-list build 0.8 ms per frame; raster on a
4-core container is 47 ms (llvmpipe Vulkan) / 69 ms (CPU path). Hardware GPU
numbers (the RTX 3060 target) still need measuring on that machine. The full
20 s promo exported at 0.85× real time on the 4-core CPU path.

## Sound effects

Sound effects are clips with ids, placed by any time reference, so an
effect anchored to an animation (`"#card.start - 3f"`) moves when the
animation moves; `set` and `remove` work on them by id, with undo. Fourteen
effects are built in, synthesised at 48 kHz with nothing to source or
license: whoosh, whoosh-out, swipe, pop, click, tick, type, thud, hit, boom,
riser, ding, sparkle and glitch (`lahza://catalog` lists what each is for).

- **Motion editor:** one row per sound with its waveform. **Add sound**
  places an effect at the playhead (on a selected layer's start it anchors
  to that layer). Drag a sound to retime it: it snaps to a layer's start or
  end and then follows that layer, or to a key; Shift snaps to beats.
  Drag a bar's ends to trim it and the dots on its top corners to fade it
  in and out (the envelope is drawn over the waveform); trimming the start
  of an anchored sound keeps the anchor (`#card.start + 0.120`). Selecting
  one shows its time, what plays of the file, gain (±3 dB), fade in and out
  (50 ms steps), Reset trim and fades, and Delete.
- **Video timeline:** **+ Media → Sound effect…** adds one at the playhead
  on the Music / SFX lane, where it can be moved, trimmed and faded like any
  audio clip.
- **Agents:** `sfx_add` in a motion project; `recording_sound_add` on a
  recording, whose `recording_info` lists the clicks, keystrokes and zooms
  in edited-video seconds. The studio shows an agent's sounds live.

## Motion inside screen recordings

Motion designs live inside the recording they belong to, at
`<recording>.lahzarec/motion/<name>.lahza/`. The recording's edit document
lists where each plays (`motionPieces`: start on the edited video,
placement, opacity). Pieces share the recording's files: `../../screen.mkv`
is the raw recording, and media imported into a piece goes to the
recording's `media/` folder.

- **Over the video** pieces are drawn in the recording's own pixels, under
  the annotations, so the video's zooms, crop and camera moves carry them.
  Titles, callouts, highlights, stickers.
- **Full screen** pieces cover the frame like an inserted clip: intros,
  chapter cards, outros. A piece can use the recording itself as footage.

In the studio the complexity stays out of the way: a **Motion** lane shows
one bar per piece (drag to move it), and selecting one shows its placement,
opacity, **Edit design** and Delete. **Edit design** opens the motion editor
in the same window, with the recording under an over-the-video piece as a
guide, and **‹ Video** returns. Pieces play in the preview with their
sound, and export renders them at export size. An agent adds and moves
pieces with `project_create {recording}` and `recording_place`; the studio
picks the change up live.

## Editor

`lahza project.lahza` opens a standalone motion project in the editor; pieces
inside a recording open from the studio instead:
- **Preview:** rendered on a worker thread (GPU when available), with a half-size proxy while playing or dragging. Beside the prompt bar: Raster, Raster + sky, or Traced (the fast path-traced mode; both need a GPU with ray queries and say so when there is none). Traced builds up while playing and warms up after a scrub or an edit; a drag always draws the raster proxy.
- **Timeline:** the ruler, beat/bar/hit and word markers, the sound's waveform, scenes, and layer bars with key diamonds.
- **Sound:** music, narration, effects and footage sound play in sync while playing.
- **Inspector:** two tabs. Properties: scrubbable transform values (3D values on 3D layers), a text layer's words, font, colour, size and tracking, and each effect's values (numbers, two-part values, colours) with buttons to add and remove effects. Colours are picked from swatches or typed as #rrggbb. AI: what was asked about the layer and what came of it.
- **Prompt bar:** under the preview (see below).
- **Simulation:** when a scene's bodies have no bake, or changed since it, a pill beside the prompt bar says so and bakes in one click (off the UI thread); the editor reloads when a bake is made elsewhere.
- **Shortcuts:** Space plays, arrows step frames, Home/End jump, Delete removes the selected layer, Ctrl+Z / Ctrl+Shift+Z undo and redo, `\` held compares a proposal with what was there before. Any other printable key begins a prompt.

Click a layer in the preview or the timeline and drag it to move it. Drag a value to change it; on an animated property this adds a key at the playhead. Drag a key diamond to retime it; hold Shift to snap it to the nearest beat, which writes `beat:N` so the key stays in sync. Every drag draws the half-size proxy and changes only the dragged layer in a copy of the project; it is saved on release.

Every edit goes through the same tools the MCP server uses, so a person and an agent share one history and undo stack. Edits an agent makes over MCP appear live. Both may write at once: whoever writes takes the project's lock (`<project>/.lock`), loads what the other wrote, then writes.

### Directing an agent from the editor

Select, type, Enter. The prompt bar is the same on a motion project and on a recording's Motion tab.

- **What the words act on** shows as chips that can be removed: the selected layer (Ctrl- or Shift-click rows for more), a span of time (drag along the strip at the top of the ruler), and the conversation being continued. With them go the playhead, the scene and the frame as a picture.
- **The agent** is Claude Code without its terminal, started as a child process with `lahza mcp` as its only tools. It needs Claude Code installed and signed in; the bar says so when it is not. `src/motion_agent.rs` keeps this behind one trait (`Runner`). A second runner needs only an API key (`ANTHROPIC_API_KEY`, or typed masked in the AI tab and kept in the app's settings folder as `anthropic-api-key`): our own loop on the Claude API with the same tools in process. The AI tab chooses between them (Auto: Claude Code where installed and signed in, else the API key), and the bar names the one in use.
- **At work:** each step shows in the bar, as a ghost clip over the span being made, and in the AI tab; Stop ends it. The editor stays usable.
- **What comes back is a proposal:** Keep, Undo (everything the request changed, as one history step), Again, and Hold to compare. The edits of a request carry its id in the history (`history` with `undo_request`, or `by_request` to count a request as one step of `undo`).
- On a recording with no piece open, the words ask for a new piece placed on the span.

## 3D objects in the engine

`mesh` layers are real lit 3D objects rendered by the engine itself, live in the preview and identical on GPU and CPU: spheres, rounded boxes, cylinders and cones, capsules, tori and torus arcs split into coloured segments, outlines extruded with bevels (logos, letters, coins), profiles revolved about an axis, and tubes swept along paths that grow with `trim`. Materials are physically based (presets glossy, coated, metal, chrome, glass, emissive, matte, flat, shadow; roughness, clear coat, per-part materials) under the scene's lights and a procedural studio environment. Lights cast soft shadows (CPU-built shadow maps, filtered on the GPU), glass refracts and frosts what is behind it, and flat 3D layers join the meshes' depth test as cards. Meshes next to each other share a depth buffer, so they intersect correctly; they sort by depth with 2.5D planes and take effects, mattes, depth of field and motion blur like any layer. The display list bins each batch's triangles into the renderer's 16×16 tiles; each pixel finds the nearest triangle at 8 samples (watertight edges) and shades each winner once.

## Things placed in footage

`track_plane` follows a flat surface in a video (a table top, a wall, a floor, a screen) so that 3D layers can stand on it. Mark it once: the four corners of a real rectangle on the surface (the table's own corners, a book, a tile), in source pixels, on any one frame. It needs no model and no GPU.

How it follows:

- **By the picture itself.** Every pixel of the region with some gradient pulls the fit (a homography), coarse to fine. Each frame is first placed from the frame before, which always looks nearly the same; the frame the corners were marked on then corrects it for as long as it still matches closely, so the steps do not add up to a drift. When the view or the focus has changed too much for that, the template is taken again from the current frame.
- **What covers the surface is left out.** Changes of brightness are matched away, and the parts of the region where the picture disagrees (a hand, an arm, a thing standing on the surface seen from a new side) are remembered on a grid and kept out of the next step.
- **A camera on a tripod settles a blank surface.** A white table with cups and hands on it has nothing of its own to follow. When the scene behind has not moved since the marked frame, the corners stay where they were marked (`camera_still_frames`). Say `moving: true` when the surface itself moves in the scene (a thing carried, a held screen).
- **It says when it does not know.** A frame where the surface cannot be matched (a cut away, the region out of frame) is `lost`, and the track picks up when it comes back. With a moving camera and a surface that has little of its own on it (`texture`), the result carries a `warning`.

With `camera: {scene}` it also solves the scene's camera for every frame. How the surface lies comes from one of two things, and `camera.plane` says which:

- **`rectangle`**: the marked corners are a real rectangle's. Its perspective gives the lens (or give `fov`; when it is seen too squarely to tell, 39.6° is assumed and the result says so). One frame is enough, so this also works under a still camera.
- **`motion`**: the surface has no rectangle on it (a worktop, a round table), so any four points on it were marked, well apart. While the camera changes its place, there is one tilt of the surface for which the four points keep one shape in every frame; that tilt is found, and the lens with it. It is tried by itself when the corners do not fit a rectangle. The plane comes out well (the points within a fraction of a pixel); the lens only roughly, so things standing tall are a little off unless `fov` is given. A camera that only turns on the spot says nothing of the tilt, and the tool says so.

The marked shape becomes `camera.points` on the scene's z = 0, with `camera.rect` the box round them:

- keep the footage's video layer in `"space": "screen"`, drawn as the result's `footage` says;
- put 3D layers on the rectangle. Toward the viewer is −z, so a box `depth` deep sits at `z: -depth / 2`;
- a `plane` mesh with material preset `shadow` at z = 0 takes their shadows.

```bash
lahza motion track-plane shot.mp4 --corners 412,300,905,318,960,560,380,540 --at 1.5 \
    --project comp.lahza --scene s1 --apply
```

With a file, `corners` and the times are the video's own. Give `layer` (a video layer of the project) in place of `video` and they are what the editor shows: corners in canvas pixels, as a snapshot has them, and `at`, `from`, `to` in timeline seconds. The layer's own placement and timing are then used: footage drawn smaller or off centre gets the scene camera's lens shift, and footage that starts later gets its keys there.

In the editor, Alt+click on the preview marks a point on the picture (up to four, numbered; Esc clears them; they belong to the frame they were put on). A request sent from the prompt bar carries them, so "put a mug on this surface" with four points going round the table is all there is to say.

[`examples/track/table.py`](../examples/track/table.py) makes its own footage (a table under a moving camera), tracks it and stands a box, a ball and a cylinder on it. [`examples/track/verify.py`](../examples/track/verify.py) checks any track against its footage: it warps each frame's region back onto the marked one and measures what is left, with a search of its own.

Measured, on a cloud container's CPU, decoding included:

| Footage | Result |
|---|---|
| The engine's own shot, 1280 × 720, H.264 | corners within 0.24 px, lens 44.99° for 45°, a point standing above the table within 0.17 px; about 50 frames a second |
| The same with a shaking camera, motion blur, noise, a small bitrate and an arm crossing the table | every frame found; corners 0.7 px off on average, 1.4 px at worst |
| The same shot from four points that are no rectangle's, by the camera's motion | lens 46.6° for 45°; the points within 0.18 px, a point 150 px above the table within 5 px |
| A hand-held phone shot of a stone worktop with an apple on it (1296 × 720, 10 fps, 5 s) | every frame found; 0.4 px of slip over any second, about 1 px from the marked frame after 4.8 s; 50 frames a second. Camera by motion from four points: it fits them to 0.25 px on average, 0.46 at worst; two regions marked apart give the lens as 31° and 32° |
| A wall behind children jumping, the camera pushing in (960 × 540, 200 frames) | every frame found; 0.4 px of slip over any ten frames, 1.2 px at worst |
| Three tripod shots of a table with hands, cups, blocks and a kettle moving on it, two of the tables blank white | corners held where marked, to 0.1 px |

The real clips are demo footage of two public research repositories; they are not in this repository.

Limits:

- One plane per scene (the camera is what moves).
- Under a still camera the surface needs a real rectangle to mark (four points that only look square, taken as one, were 10 to 40 px off on the worktop above). Under a moving one any four points do, with a rougher lens.
- A surface with nothing of its own on it, under a moving camera, cannot be followed by its look.
- The track follows from where the last frame was, so it does not find a surface again in a different shot of it.
- Nothing yet hides a placed object behind what passes in front of it (that needs a matte), and footage is not relit.

`TODO.md` ("Tracking footage") has what is planned.

## 3D with Blender

`blender_run` runs Blender headless. It takes an agent-written `bpy` script and/or a `.blend` file, and renders a transparent PNG sequence into `assets/blender/<name>/`. A `video` layer then places it, so 3D assets composite with type, shapes, effects, mattes and 2.5D layers in one timeline. Blender handles real 3D (geometry, lights, materials); Lahza handles motion, timing and composition. Cycles works without a display. EEVEE is much faster with a GPU and a display.

Final multi-frame Cycles jobs keep scene data between frames. On OptiX,
the runner also enables GPU denoising when Blender exposes the setting.
The report includes `blender.persistent_data` and `blender.denoising_use_gpu`.
The supplied script runs after these defaults and can disable either option
for large scenes or to reproduce a CPU-denoised reference.

## Compared with After Effects and browser editors

| Capability | Lahza motion |
|---|---|
| Keyframes, easing, springs | ✔ measured presets plus raw curves; moves anchored by start, peak, land or end to markers |
| Audio-driven timing | ✔ automatic beats, bars (3/4 and 4/4), tempo maps, hits, stops, drops and words |
| Wiggle and loop expressions | ✔ drift, wiggle and sine additive tracks; no general expressions yet |
| Shape layers, trim paths, **morphs** | ✔ primitives and Bézier paths with fill, stroke and trim; keyed path morphs between any shapes |
| Text animators | ✔ per glyph, word or line, with stagger orders and ranges; HarfBuzz shaping and bidi |
| Precomps, parenting, time offset | ✔ comps render as one picture when they need to; parenting; time offsets; stepped time |
| Track mattes | ✔ alpha, luma and inverted |
| **Footage** | ✔ video and image sequences with alpha: trim, speed, loop, time remap, sound in the mix |
| **Blend modes** | ✔ all of AE's separable and non-separable modes (19) |
| **Effects** | ✔ blur, shadow, glow, exposure, brightness/contrast, levels, hue/saturation, tint, gradient map, invert, fill, `.cube` LUT, displacement, directional blur, RGB split, vignette, grain |
| Transitions | ✔ fade, push, slide, zoom, wipe and whip |
| Motion blur | ✔ shutter angle per scene |
| **3D** | ✔ lit 3D meshes in the engine (primitives, extrude, revolve, sweep; PBR materials, lights, environment, depth buffer) plus 2.5D layers (z, x/y rotation, perspective camera with orbit and dolly, depth sort); Blender for fluids and complex models |
| **Timeline UI** | ✔ editor window (see above) |
| Masks on a layer | ◐ through track mattes; no per-layer mask paths with feather |
| Expressions, scripting | ✘ (planned: `code_put` for expressions, shaders, WASM) |
| Particles, repeaters, booleans, text on a path | ✘ |
| Motion tracking, rotoscoping, keying | ◐ a flat surface followed as a plane, and the scene camera from it (`track_plane`); no mattes, rotoscoping or keying |

Against Chrome-based editors (Remotion, Hyperframes and other React or canvas tools), Lahza has these advantages:
- Native GPU compute rendering, with the CPU path drawing the same picture.
- Deterministic frames, and exports that pipe straight to a hardware encoder.
- Timing derived from the audio.
- Sync checked frame by frame.
- One project format that agents and people edit together.

## Known limits

- **Editor:** it doesn't yet edit text or effects in the inspector; agents and JSON do that. There are no graph editor, multi-select or copy/paste yet.
- **Shadow and glow on a matted layer:** they use the unmatted picture.
- **Trim on a filled path:** it trims only the stroke.
- **3D depth:** meshes and flat 3D layers in one layer list share a depth test (flat layers as alpha-tested cards), so they intersect in any order; 3D layers in different comps still sort by origin. Cards are cut at half opacity: a plane with layer opacity below 1, a blend mode or effects is drawn as before (sorted by origin).
- **Meshes:** shadows are shadow maps (soft, from directional and point lights); there is no global illumination or caustics. Glass refracts what is drawn before it in its layer list (screen space: nothing outside the frame, no glass behind glass).
- **Motion pieces:** an over-the-video piece takes the recording's shape; the
  editor's guide shows the raw recording from the piece's start, so cuts
  inside a piece's range are not reflected there. Speed-changed footage and
  music ducking play only in exports.
- **Missing design tools:** `code_put`, `voiceover`, `ocr` and `assets_search`/`assets_fetch`. These depend on asset sourcing, which is undecided, or on later phases.
