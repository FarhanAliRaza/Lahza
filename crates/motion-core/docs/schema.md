# Lahza motion project format (version 1)

A project is a folder, conventionally named `*.lahza/`:

```
project.json          settings, audio, assets, scene order
scenes/<id>.json      one scene (its layers, camera, timing)
markers/<track>.json  marker tracks: beat, bar, word, hit, …
assets/               files the project uses
history/<n>.json      edit history (ops and their inverses)
```

All times are **timeline seconds** unless written as a reference string
(see `lahza://catalog` → `time_references`). Indices in references are
1-based. Unknown fields are rejected.

## project.json

```json
{
  "version": 1,
  "settings": {"width": 1920, "height": 1080, "fps": 30, "duration": 20,
               "background": "#0b0b0b", "style": "promo.kinetic",
               "motion_blur": {"shutter": 180, "samples": 8}},
  "audio": {"music": {"path": "assets/music.wav", "at": 0, "trim": 0, "gain_db": 0}},
  "assets": [{"path": "assets/music.wav", "source": "user", "licence": "user-supplied"}],
  "scenes": ["intro", "drop"]
}
```

`fps` is a number or a ratio string (`"30000/1001"`).
`motion_blur` averages sub-frames across the shutter (`shutter` degrees:
180 is half the frame's time). `samples` is the most a frame takes: it
takes one for every 1.5 px anything on screen moves over the shutter (one
when nothing changes, two for a fade or a crawl), so slow passages cost a
fraction of fast ones; a shape, text or shader picture changing form takes
them all.
`renderer` picks how exports draw meshes: `raster` (default; what the
preview shows) or `path` (path traced, see Path tracing under mesh);
`samples` is the path tracer's paths per pixel (default 64; drafts trace a
quarter).

## scenes/<id>.json

```json
{
  "id": "intro",
  "start": "bar:1",
  "end": "bar:3",
  "camera": {"zoom": {"keys": [{"at": "bar:1", "v": 1}, {"at": "bar:3", "v": 1.08, "ease": "push"}]}},
  "layers": [ … bottom first … ]
}
```

A scene ends at its `end`, else `start + duration`, else the next scene's
start, else the project end. A cut on a marker leads it by one frame unless
`lead` says otherwise.

## Layers

Common fields: `id`, `kind`, `name`, `transform` (`position`, `anchor`,
`scale`, `rotation`, `opacity`), `time` (`start`, `end`, `duration`,
`step_fps`, `step_phase`, `offset`), `blend`, `effects` (`blur`, `shadow`,
`glow`), `matte` (`{"layer": "<sibling>", "mode": "alpha"}`), `parent`, `follow`, `hidden`,
`body` (the layer falls and collides: see [Simulation](#simulation)),
`space` (`"world"`, the default, or `"screen"`: the layer ignores the scene
camera's zoom, orbit and dolly and stays where its transform puts it on
screen, drawn in layer order above a moving 3D camera; use it for titles,
captions and finishing layers in 3D scenes).

What a layer is, for `check` (see the guide's
[Declaring intent](guide.md#declaring-intent-role-facing-allow)):
`role` (`background`, `subject`, `foreground`, `caption` or
`decoration`; a comp's role passes to its layers unless they set their
own), `facing` (`"right"`, `"left"`, `"up"`, `"down"` or degrees
clockwise from +x: the way the content points in its own space; a
`follow` with `rotate` faces the path's way unless `facing` says
otherwise) and `allow` (check kinds the layer and its children break on
purpose, e.g. `["text_below_floor"]`). Scenes take `allow` too
(`["world_crossfade"]`).

```json
{"id": "car", "kind": "image", "src": "assets/car.png", "role": "subject", "facing": "right"}
```

3D layers (`three_d`, and every `mesh`) also take `transform.z`,
`rotation_x`, `rotation_y` and `scale_z`. Space is x right, y down, z away
from the viewer; angles are degrees. A layer's point p goes to its
parent's space as

    position(x, y, z) · Ry(rotation_y) · Rx(rotation_x) · Rz(rotation) · S · (p − anchor)

so it is scaled first, then turned clockwise on screen (`rotation`), then
tilted (`rotation_x`: positive tips the top away), then turned
(`rotation_y`: positive turns the right side away), then moved; a parent's
transform applies after its child's. S scales x and y by `scale` and depth
by the mean of |scale x| and |scale y| times `scale_z` (default 1), so a
scale animation or a scaled parent scales depth too. To turn about another
axis first, parent the layer to a null and rotate that.

Kinds: `shape` (`circle`, `rect`, `capsule`, `ring`, `arc`, `polygon`,
`star`, `line`, `path` with SVG `d`, `field`), `text`, `image`, `video`, `comp`,
`instancer`, `mesh` (lit 3D objects, see [mesh](#mesh)).

```json
{"id": "route", "kind": "shape", "shape": "path", "d": "M -300 0 C -100 -200 100 200 300 0",
 "stroke": {"color": "#ffd23f", "width": 8},
 "trim": {"keys": [{"at": "word:route", "from": [0, 0], "v": [0, 1], "ease": "glide", "dur": "20f", "anchor": "start"}]}}
```

Path strokes take `cap` (`round`, `butt`, `square`), `join` (`round`,
`miter`, `bevel`), `miter_limit`, `dash` (`[dash, gap, …]` px),
`dash_offset` (animatable: key it linearly for marching ants), `feather` (px faded at the far end, so a stroke drawn on
with `trim` has a soft head) and `feather_start` (px faded at the start, a
fading tail):

```json
{"id": "guide", "kind": "shape", "shape": "path", "d": "M 0 450 H 1080",
 "stroke": {"color": "#3b35b0", "width": 3, "cap": "butt", "dash": [14, 12]}}
```

A path stroke with `ink` is a dip-pen line: a filled outline whose width
swells and thins with seeded `pressure` (0..1, a change every
`pressure_scale` px), whose open ends taper to points over `taper`
([start, end] px) and whose centre strays `wobble` px (every
`wobble_scale` px). The same path and `seed` always draw the same line, so
a part redrawn every frame does not shimmer. With `"fixed": true` the width and
taper are output px at any scale or camera zoom, so a close-up is drawn
with the same pen as a wide shot. `rough` on a path (`amount`
px, a bump every `scale` px, `seed`) cuts its edges by hand, fill and
stroke alike. A path can also be a smooth curve through points:
`{"points": [[x, y], …], "closed": true}` (Catmull-Rom; `smooth` 0 is
straight segments):

```json
{"id": "jaw", "kind": "shape", "shape": "path",
 "d": {"points": [[-60, 0], [-40, 38], [0, 52], [44, 36], [62, -4]]},
 "rough": {"amount": 1, "scale": 18, "seed": 4},
 "stroke": {"color": "#170b08", "width": 4,
            "ink": {"taper": [12, 16], "pressure": 0.45, "wobble": 0.7, "seed": 4}}}
```

`texture` fills a path, rect, circle or capsule with pen marks drawn
from a seed and clipped inside the outline (`inset` px clear of it), over
the fill and under a path's stroke: `kind` is `stone` (courses, joints,
cracks, speckle), `wood` (planks, grain, knots), `thatch`, `fur`, `hair`,
`cloth` (weave), `foliage` (scallops), `hatch` (broken parallel lines),
`stipple` or `contour` (broken lines following the outline inward,
`lines` of them). `scale` is the pattern's unit in px (14), `density`
packs marks closer, `angle` turns the pattern, `width` is the pen (1.6),
`color` the ink. `cover` below 1 keeps the marks to that share of the
shape on the side away from `light` (degrees the light comes from: 0
above, -45 top left), a crescent that follows the outline with a broken
edge: shading by line. `boil` redraws it per second like ink; `fixed`
keeps `scale`, `width` and `inset` in output px at any zoom. One texture
or a list:

```json
{"id": "wall", "kind": "shape", "shape": "rect", "size": [600, 400], "fill": "#d9c9a0",
 "texture": [{"kind": "stone", "scale": 18, "seed": 2},
             {"kind": "hatch", "scale": 10, "angle": -30, "cover": 0.4, "light": -45}]}
```

A path stroke's colour can run along its length: `gradient` replaces
`color`; offset 0 is the path's start and 1 its end, measured over the
full path, so `trim` reveals the colours without sliding them while it
draws on. It works with caps, joins, dashes and feathers (`along` is
`"length"`, the default). Other shapes: use a path primitive
(`"d": {"shape": "circle", "size": 200}`):

```json
{"id": "route", "kind": "shape", "shape": "path", "d": "M -300 0 C -100 -200 100 200 300 0",
 "stroke": {"width": 8, "gradient": {"stops": [[0, "#ff3d7f"], [1, "#ffd23f"]], "along": "length"}},
 "trim": {"keys": [{"at": 0, "v": [0, 0]}, {"at": 1, "v": [0, 1]}]}}
```

Gradient fills take `"units": "box"` to place `from`/`to` as fractions of
the shape's box ([0, 0] top-left, [1, 1] bottom-right; a path's box is its
bounds), so the gradient stretches with an animated `size`; radial ones
become ellipses. The default `"layer"` units are layer px:

```json
{"id": "bar", "kind": "shape", "shape": "rect", "size": {"keys": [{"at": 0, "v": [10, 40]}, {"at": 1, "v": [600, 40]}]},
 "fill": {"gradient": "linear", "units": "box", "from": [0, 0.5], "to": [1, 0.5], "stops": [[0, "#2d5bff"], [1, "#00d4a6"]]}}
```

`shape: "field"` fills its `size` box (corners rounded by `radius`) with a
smooth blend of coloured `points` (mesh / blob gradient backgrounds, one
GPU primitive). Each point has an animatable `position` (layer space,
centred like `d`), `color` and `radius` (px it holds its colour, default
200). `softness` (default 1; 0.25 crisp, 2 very soft) sets how far
colours blend; `warp` (px) and `warp_scale` (feature px, default 300) bend
the blend with noise:

```json
{"id": "bg", "kind": "shape", "shape": "field", "size": [1920, 1080], "transform": {"position": [960, 540]},
 "softness": 1, "warp": 40,
 "points": [{"position": {"keys": [{"at": 0, "v": [-600, -200]}, {"at": 6, "v": [-200, 100]}]}, "color": "#ff3355", "radius": 350},
            {"position": [500, 200], "color": "#7b61ff", "radius": 400},
            {"position": {"base": [0, 0], "add": [{"type": "wiggle", "hz": 0.2, "amp": [200, 120]}]}, "color": "#00d4a6"}]}
```

`follow` places a layer on a sibling path layer, evaluated at every
moment (motion-blur samples and stepped time included), from the path as
drawn: its morph, trim and full transform (parents and comps too). `at`
is `"head"` (the trim end, the default: a handle riding a stroke as it
draws on), `"tail"` (the trim start) or a fraction of the full length
(animatable, `{"keys": …}`). `rotate: true` also turns the layer along the
path's direction (added to its `rotation`); `offset` (px) moves it off the
point, along the path's direction frame when rotating. The follower's
`position` and `z` are not used, and it can't also have a `parent`:

```json
{"id": "pen", "kind": "shape", "shape": "ring", "size": 36, "thickness": 8, "fill": "#ffffff",
 "follow": {"layer": "route", "at": "head", "rotate": false, "offset": [0, 0]}}
```

An `instancer` (a cloner) draws its `layers`, the template, once per
point of its `layout`, each copy centred on its point in the instancer's
own space (its `position` is the layout's centre). Copies are cheap: use
one instancer, not hundreds of layers with their own keys.

```json
{"id": "dots", "kind": "instancer", "transform": {"position": [960, 540]},
 "layout": {"type": "grid", "columns": 48, "rows": 27, "spacing": [40, 40], "hex": true},
 "stagger": {"total": "20f", "order": "center"},
 "random": {"seed": 3, "scale": [0.6, 1.0]},
 "palette": ["#ffffff", "#ff3d7f"], "palette_order": "random",
 "fields": [{"type": "wave", "center": [0, 0], "at": 3.82, "speed": 900, "wavelength": 240, "scale": 1.5}],
 "layers": [{"id": "dot", "kind": "shape", "shape": "circle", "size": 12, "fill": "#ffffff"}]}
```

Layouts (`type`): `grid` (`columns`, `rows`, `spacing`, `hex`), `radial`
(`count`, `radius`, `start` and `sweep` in degrees from up, clockwise;
`align` turns each copy so its up points outward), `line` (`count`,
`from`, `to`, `align`), `random` (`count`, `size`, `area`: `box` or
`circle`, `seed`) and `path` (`count` spread along a sibling path layer
as drawn, `offset` slides them along it, `align`). `spacing`, `radius`,
`start`, `sweep`, `from`, `to`, `size` and `offset` are animatable.

`emitter` makes the template a particle: born `rate` per second over a
`size` box (or `area: "circle"`), launched `direction` (degrees, 0 = up)
± `spread`/2 at `speed` px/s (± `speed_jitter`), falling with `gravity`
[x, y] px/s² (default [0, 300]) and slowed by `drag` (fraction per s),
spinning up to `spin` °/s, living `lifetime` s (± `lifetime_jitter`).
`size_over_life`, `opacity_over_life` ([[life 0..1, value]]) and
`color_over_life` ([[life, colour]], tints the template) shape each
particle's life; the template's own animation plays from its birth.
Emission runs from `start` (layer time) to `stop`; `prewarm` starts full.
It is worked out per frame from the seed (scrub freely, frames repeat).

```json
{"id": "bubbles", "kind": "instancer", "transform": {"position": [960, 1000]},
 "layout": {"type": "emitter", "rate": 30, "lifetime": 3, "size": [600, 0], "speed": 180, "spread": 20,
            "gravity": [0, -60], "drag": 0.5, "size_over_life": [[0, 0.3], [0.2, 1], [1, 1.2]],
            "opacity_over_life": [[0, 0], [0.1, 0.9], [1, 0]]},
 "layers": [{"id": "bubble", "kind": "shape", "shape": "circle", "size": 18, "stroke": {"color": "#ffffff", "width": 2}}]}
```

Per copy:

- `stagger`: copy k sees time `t − delay`, its rank in `order`
  (`forward`, `reverse`, `center`: rings out from the middle, `edges`,
  `random`) times `each`, or the ranks spread over `total`; the template's
  keys and window start that much later.
- `random` (`seed`): `[min, max]` ranges for `scale` and `opacity`
  (multipliers), `rotation` (degrees) and `time` (extra delay, s);
  `position` a ± jitter in px; `color` a random mix of two colours.
- `palette` with `palette_order` (`cycle` or `random`) replaces the
  template's solid fill, stroke and text colours, keeping their alpha.

`fields` are effectors applied in order. Each gives every copy a value
0..1 at its layout point, then adds value × delta: `position` ([x, y]
px), `scale` (added to the copy's scale: 1 doubles it), `rotation`
(degrees), `opacity` (added: −1 hides) and `color` (mixed in). `ease`
reshapes the value (any curve), `invert` flips it, `amount` weights it.

| `type` | value | parameters |
|---|---|---|
| `radial` | 1 within `radius − falloff` of `center`, 0 from `radius` | `center`, `radius` (200), `falloff` (px, default the radius) |
| `linear` | ramps 0 → 1 over `range` px along `angle`, ½ at `center` | `center`, `angle` (degrees, 0 = +x), `range` (200) |
| `noise` | smooth noise | `size` (feature px, 200), `speed` (per second, 0.5), `seed` |
| `wave` | a ring leaving `center` at time `at` | `at` (default the layer start), `speed` (px/s, 600), `wavelength` (crest width px, 200), `cycles` (crests, 1; 0 = endless ripples), `decay` (px) |

Every field parameter and delta is animatable except `at`, `seed`,
`cycles` and `decay`. Copies whose opacity or scale reaches 0 are not
drawn. With opacity below 1, a blend mode, effects or a matte, the
instancer is drawn as one picture (like a comp).

A comp with `"cache": true` is drawn once as a picture (in its own space,
at its size on screen rounded up a quarter octave, cropped to what can
show) and reused while its layers stay the same: the camera can pan,
push and turn across it without a redraw. Cache what holds still and is
heavy to draw (a background of a hundred inked shapes), not what moves:
a cached comp whose picture changes nearly every frame is drawn live
again. A boil with `cycle` (2–3: the same few drawings in a loop, as an
animator traces a held cel) lets a boiling set stay cached; each of its
drawings is kept. Meshes and 3D layers inside are drawn live.

Scenes may arrive with a transition centred on their cut:
`"transition": {"type": "whip", "dur": "8f", "direction": "left"}`
(`fade`, `push`, `slide`, `zoom`, `wipe`, `whip`).

Depth of field (2.5D): the scene `camera` takes `aperture`, the blur
radius in px per 100 px of depth away from the focus plane (0 = off), and
`focus`, the sharp plane as a depth read like a layer's `z` (0 = the point
of interest's plane, the default; animatable for a rack focus) or the id of
a top-level layer to keep sharp. Every 3D layer (and each child of a 3D
comp) blurs by its distance from that plane, up to an eighth of the frame's
longer side (beyond that a layer is a soft wash of its colour); 2D layers
are unaffected:

```json
"camera": {"aperture": 2, "focus": {"keys": [{"at": "bar:3", "v": 0}, {"at": "bar:4", "v": 600, "ease": "glide"}]}}
```

Shapes and text are centred on their origin: `position` places their centre.

```json
{"id": "title", "kind": "text", "text": "MOVE FAST", "size": 160,
 "transform": {"position": [960, 540]},
 "time": {"start": "beat:1"},
 "animators": [{"at": "beat:1", "stagger": "1f", "dur": "8f", "ease": "enter",
                "from": {"y": 80, "opacity": 0}}]}
```

Text styling comes from the glyphs' distance field, so it stays crisp at
any size and per-glyph animators still apply. `stroke` (`color`, `width`
px, `align`: `outside` (default, drawn under every fill so touching
letters share one outline), `center` or `inside`) outlines the glyphs;
a transparent `color` with a stroke gives outline-only type. `weight` (px)
moves the edges outward for a faux bold (negative thins). `edge` (`color`,
`width` px, `angle`: where the light comes from, 0 = above, clockwise)
lays a rim light inside the edges that face the light. All of these are
animatable; weight plus an outside stroke reach at most ~0.11 em past the
outline.

```json
{"id": "logo", "kind": "text", "text": "LAHZA", "size": 180, "color": "#1d2a6b", "weight": 2,
 "stroke": {"color": "#ffffff", "width": 4},
 "edge": {"color": "#ffe9a0", "width": 6, "angle": -40}}
```

An animator's `order` can also come from position: `{"axis": "x"}`
(`"y"`, or the sweep direction in degrees, 0 = rightward, clockwise; with
`"from": "start" | "end" | "center"`) or `{"radial": [0.5, 0.5]}` (a centre
in fractions of the text block). Each unit's delay is its position across
the text (0 for the first, 1 for the last) times `stagger × (units − 1)`.
`"feather": 0.3` turns the opacity change into a soft wipe 30% of the
text wide that travels through the glyphs over the whole animation;
position, scale and rotation still move per unit. One feathered animator
per text layer.

```json
{"id": "reveal", "kind": "text", "text": "SWEEP", "size": 140,
 "animators": [{"at": "beat:1", "order": {"axis": "x", "feather": 0.25},
                "stagger": "2f", "dur": "10f", "from": {"opacity": 0, "y": 20}}]}
```

```json
{"id": "dot", "kind": "shape", "shape": "circle", "size": 120, "fill": "#d7ff3a",
 "transform": {"scale": {"keys": [{"at": "beat:5", "from": 0, "v": 1, "ease": "pop", "anchor": "start"}],
                         "add": [{"type": "drift", "rate": 0.01, "per": "frame", "mode": "mul"}]}}}
```

### mesh

A lit 3D object rendered by the engine (no Blender). Always 3D: it sorts by
depth with other 3D layers, and mesh layers next to each other share one
depth buffer, so they intersect correctly. Space is the layer's: x right,
y down, z away from the viewer, centred on the layer origin.

| field | meaning |
|---|---|
| `mesh` | geometry, by `type` (below) |
| `material` | surface (below); default preset `glossy`, white |
| `parts` | `front`, `back`, `side`, `bevel`, `caps`, `inside`: a material over `material` for that part |
| `segments` | split rings, revolves and sweeps into this many pieces (default 1) |
| `spans` | relative sizes of the pieces, in turn (`[1, 3]`: a quarter and three quarters); default equal |
| `gap` | between pieces: degrees (sweeps: a fraction of the length); animatable |
| `colors` | one colour per piece, in turn (animatable); parts with their own colour keep it |
| `detail` | tessellation multiplier (default 1: smooth at the drawn size; meshes are tessellated for their on-screen size, so small profiles scaled up stay smooth) |

Geometry (numbers animatable unless noted):

| `type` | fields |
|---|---|
| `sphere` | `radius` (100) |
| `plane` | `size` [w, h] ([100, 100]): a flat rectangle, both sides (floors, walls, backdrops; `rotation_x: 90` lays it flat) |
| `box` | `size` [w, h] ([100, 100]), `depth` (100), `bevel` (edge radius) |
| `cylinder` | `radius` (50), `top` (top radius: cones), `height` along y (100), `bevel` |
| `capsule` | `radius` (50), `height` end to end along y (200) |
| `torus` | `radius` to the tube centre (100), `tube` (20), `angles` [from, to] degrees, 0 = up, clockwise ([0, 360]), `caps`: `flat` \| `round` (not animatable) |
| `extrude` | `d` closed outline (SVG path, `{"shape": …}` primitive or morph keys; holes kept), `depth` (40), `bevel` |
| `revolve` | `profile` path in (x = distance from the axis, y = along it), `angles`, `axis`: `y` (standing, default) \| `z` (facing the camera) |
| `sweep` | `d` path in the layer plane, `radius` (10), `profile`: `circle` \| `square` \| `ribbon`, `width` (ribbon, 40), `trim` [from, to] (0..1), `caps`: `round` (default) \| `flat`, `head` (radius of a leading ball) |

A glTF mesh with a skin follows its skeleton: `"skin": {"index": 0,
"joints": ["hero-hips", "hero-spine", …]}` names, in the order of the
file's skin, the layers that are its joints (`model_import` writes it: a
joint node is a comp like any node). Each point goes where its joints
carry it by its weights (up to four a point), from the file's bind pose.
A joint is an ordinary layer: its keys (the file's animation, or yours),
a parent, or a simulation's bake pose the mesh, and the mesh's own layer
transform does not (glTF's rule). The CPU and GPU skin alike (the GPU in
its mesh pool, a pose a frame); the path tracer traces the skinned mesh.
Morph targets are not read.

A torus faces the camera like a `ring` shape; tilt it with `rotation_x`.
Rings and revolves name their faces by the way they face: `front`
(toward −axis: the camera for rings, the top for standing revolves),
`back`, `side` (away from the axis) and `inside` (toward it); flat ends
are `caps`. Any part's material can take its own `colors` (one per piece,
in turn), e.g. a ring whose fronts cycle colours while its sides stay one
colour.
Depth scales with `scale` (times `transform.scale_z`, default 1).

Material: `preset` (`matte`, `plastic`, `glossy`, `coated`, `metal`,
`chrome`, `brushed`, `velvet`, `liquid`, `glass`, `emissive`, `flat`, `cel`, `shadow`) then any of `color`,
`metallic` (0..1), `roughness` (0 mirror … 1 diffuse), `clearcoat` (0..1),
`clearcoat_roughness`, `emissive` (colour), `emissive_strength`, `opacity`,
`transmission` (0..1, glass), `ior` (glass: 1 no bending, 1.45 default,
2.4 diamond), `thickness` (glass: px the light travels inside, default 60),
`unlit` (bool), `faceted` (bool: one normal per triangle), `colors` (per
piece, in turn), `wireframe` (px: draw the edges instead of the surface,
unlit, in `color`; quad diagonals and cap fills are skipped) and `fill`
(wireframe face colour: hidden-line; without it the wires are see-through
and show the back edges). Preset `wireframe` is 1.5 px light grey wires.
Colours and numbers are animatable.

`cel` paints the surface like an animation cel: `{"bands": 2, "shade":
colour, "threshold": 0.2, "highlight": 0, "highlight_color": colour}`.
The share of the lights reaching a point (shadows included) is cut into
`bands` flat tones from `shade` (default: the colour darkened and cooled)
to the colour, with a hard edge; `highlight` > 0 adds a hard glint. Preset
`cel` sets it. A mesh layer's `outline` inks it: `{"color", "width":
output px (3.5), "crease": degrees (40), "inner": 0.6, "ink": pen}` draws
its silhouette, open edges and the edges between faces turned more than
`crease` apart (at `inner` × the width), chained into long strokes and
hidden where a nearer opaque mesh of the same layer list covers them:

```json
{"id": "hut", "kind": "mesh", "mesh": {"type": "box", "size": [320, 260], "depth": 260},
 "material": {"preset": "cel", "color": "#e2c79a"},
 "outline": {"width": 4, "ink": {"wobble": 0.6, "boil": 12}}}
```

The model follows Blender's Principled BSDF, so materials carry over:

| field | meaning |
|---|---|
| `specular` | dielectric reflection, 0..1: 0.5 (default) reflects 4% head-on like most plastics and paints, 0 none at all |
| `specular_tint` | colour: tints a dielectric's reflection and a metal's edges (Blender's F82 tint: gold turning paler, copper redder at grazing angles) |
| `anisotropy` | 0..1 brushed or spun metal: the grain runs around the mesh's axis (y; z for rings and revolves about z), highlights and reflections stretch across it |
| `anisotropy_rotation` | degrees the grain turns (90: along the axis) |
| `sheen`, `sheen_color`, `sheen_roughness` | soft light at grazing angles (velvet, fabric, peach skin); default colour white, roughness 0.5 |
| `clearcoat_color` | the coat's tint: what is under it is seen through this colour (candy paint) |
| `dispersion` | glass: rainbow fringes as 1 / Abbe number (0.02 window glass, 0.05 flint, more for a stylised prism); path tracing only |

Surface detail (raster and path tracer alike):

| field | meaning |
|---|---|
| `noise` | procedural noise on the surface, no UVs needed: `{"type": "fbm" (default) \| "value" \| "cellular", "scale": px feature size (40), "octaves": 4, "seed": 0, "space": "object" (moves with the mesh) \| "world", "drift": [x, y, z] px/s the noise flows (ripples, boiling), "color": colour where the noise is high, "amount": 0..1 toward it (1), "roughness": ± roughness, "bump": px of apparent height}` (scale, colour, amount, roughness and bump animatable) |
| `map` | an image (project path) over the UVs, multiplying `color`. Image maps (and image layers) are held in memory at the size they show, not the size of their files: a 4K map on a small or distant object costs little, and is loaded larger when the object grows on screen. A frame whose images need more than the image memory holds even so (a sixteenth of the GPU's memory, at least 192 MB) fails with what they need; `check` says so before a render |
| `normal_map` | a tangent-space normal map (green up) |
| `bump_map`, `bump` | a height image (bright = raised) and its height in px (2) |
| `roughness_map` | an image whose green channel scales `roughness` (glTF's metallic-roughness texture; a grey map works too): polished and dull patches on one surface |
| `metallic_map` | an image whose blue channel scales `metallic` (the same glTF texture) |
| `emissive_map` | a colour image that multiplies the emission (`emissive` × `emissive_strength`; white × strength when `emissive` is not set): city lights on a map, a screen's picture. Above 1 it glows past white and blooms |
| `subsurface` | 0..1 of the diffuse light enters the surface and scatters inside before it leaves (Principled subsurface, Cycles' random walk: marble, milky quartz, wax, skin, milk); path tracing only. The walk is traced where it shows: seen directly, in mirrors and through glass. Where the light would travel under a quarter of a pixel inside (a small or distant object), and in light that already bounced off a diffuse surface, the surface is diffuse in the same colour, which costs far fewer rays |
| `subsurface_radius` | how far each colour travels inside, relative, `[r, g, b]` (default `[1, 0.2, 0.1]`, as Blender: red furthest) |
| `subsurface_scale` | the radius' scale in px (default 5); an imported model's comes from Blender's Subsurface Scale × `unit` |
| `subsurface_anisotropy` | -1..1 scattering inside: forward (+), back (−), even (0) |
| `uv` | `{"scale": [x, y] repeats (1, 1), "offset": [x, y], "rotation": degrees}` (animatable) |

UVs run 0..1 across each flat face of planes, boxes and extrusions,
around (u) and along (v) cylinders, capsules and revolves (caps planar),
over spheres equirectangularly, and around and across a ring's tube.
A mesh's `displace` pushes its surface out and in for real (the
silhouette changes): `{"type", "scale", "octaves", "seed", "amount": px, "drift": [x, y, z] px/s}`;
the mesh is subdivided to the noise's scale (up to 200k triangles) and
stays closed. With `"src": "assets/height.png"` a height image over the
mesh's UVs pushes instead of noise: white rises `amount` px, black stays
(terrain from elevation data; 16-bit greys stay smooth). The mesh is
subdivided to about one texel per edge, within the same limits, so pair
it with the same image as `bump_map` for detail finer than the triangles.

```json
{"id": "land", "kind": "mesh", "mesh": {"type": "plane", "size": [1800, 1200]}, "transform": {"position": [960, 560], "rotation_x": 60},
 "displace": {"src": "assets/elevation.png", "amount": 40},
 "material": {"map": "assets/satellite.png", "bump_map": "assets/elevation.png", "bump": 4, "emissive_map": "assets/night_lights.png", "emissive_strength": 3}}
```

A liquid is a clear surface whose ripples flow: preset `liquid` (ior
1.33, a gentle ripple bump) with a drifting `noise` (and, for waves that
break the silhouette, a drifting `displace`):

```json
{"id": "acid", "kind": "mesh", "mesh": {"type": "plane", "size": [1600, 900]}, "transform": {"position": [960, 700], "rotation_x": 75},
 "material": {"preset": "liquid", "color": "#c8ffb0", "noise": {"scale": 60, "bump": 3, "drift": [30, 0, 25]}},
 "displace": {"scale": 140, "amount": 6, "drift": [0, 40, 0]}}
```

```json
{"id": "rock", "kind": "mesh", "mesh": {"type": "sphere", "radius": 120},
 "displace": {"type": "fbm", "scale": 60, "amount": 18},
 "material": {"preset": "matte", "color": "#8a7a68", "noise": {"type": "cellular", "scale": 20, "color": "#4a4038", "bump": 4}}}
```

A material's `volume` makes a closed mesh a volume of haze, smoke or a
beam instead of a surface: `{"density": light crossing 100 px keeps
e^−density of itself (1), "color": what scattered light takes on (white),
"anisotropy": −1 back … 1 forward scattering (0.3), "emission": colour of
a thick part's glow, "emission_strength": 1}` (all animatable). The path
tracer scatters light inside it (free flights, Henyey–Greenstein, shadow
rays to every light); the raster estimates single scattering along the
chord through the mesh's box (exact for boxes, the ellipsoid in the box
for other shapes). Even volumes cast no shadows and never hide what is
behind them; a laser is a thin `cylinder` of glowing volume, a light
column a cone (`cylinder` with `top`) of thin haze lit from above.

With the material's `noise`, the medium follows the noise instead of
filling the mesh: clouds, smoke, dust. `"coverage"` (0..1, default 0.5,
animatable) is how much of the noise is medium (animate it up and clouds
grow), `"softness"` (default 0.1; 0.4 for soft haze) how gradually it
fades at its edges, and it thins out toward the container's edge, so the
mesh's shape never shows (a `sphere` or stretched `box` sized to the
cloud). The noise's `scale` sets the puffs, `drift` makes them roll. The
path tracer walks it exactly (delta tracking): clouds shade themselves,
light bounces inside them, and they cast shadows onto everything below;
overlapping volumes add up. The preview marches 16 steps through it,
stopping at the surface behind, with a cheap self-shadow and an estimate
of the light scattered many times; it casts no shadows.

For smoke and clouds that billow, simulate them in Blender and give the
volume a `grid` instead of noise: `{"src": "assets/smoke/d_{frame:04}.png",
"size": [nx, ny, nz], "frame": keys}`. The image tiles the grid's z slices
(front to back, left to right then top to bottom, y down), grey is density,
and the grid fills the mesh's box (a `box` with the domain's proportions).
`export_density` in tools/blender/lahza_export.py writes these from a baked
smoke domain and returns `size`, the box in metres and the frame range; key
`frame` linearly over the shot to play the simulation. Atlases stay within
4096 px (the texture limit): about 128 cells a side.

```json
{"id": "cloud", "kind": "mesh", "mesh": {"type": "sphere", "radius": 220}, "transform": {"position": [900, 380], "z": -120, "scale": [1, 0.6]},
 "material": {"volume": {"density": 6, "color": "#f4f1ec", "anisotropy": 0.5, "coverage": {"keys": [{"at": 0, "v": 0.2}, {"at": 4, "v": 0.6}]}},
              "noise": {"type": "fbm", "scale": 90, "octaves": 5, "drift": [6, -4, 0]}}}
```

```json
{"id": "laser", "kind": "mesh", "mesh": {"type": "cylinder", "radius": 6, "height": 900}, "transform": {"position": [960, 400], "rotation": 90},
 "material": {"volume": {"density": 4, "color": "#000000", "emission": "#ff2a10", "emission_strength": 3}}}
```

Reflection keeps its energy at every roughness (rough metals stay bright,
as with multiple scattering), and the diffuse under a lobe gets only the
light that lobe leaves. Presets `brushed` (spun metal, anisotropy 0.8) and
`velvet` (matte with full sheen) start from these. With the path tracer
glass absorbs by depth: its `color` is what light keeps after `thickness`
px inside, so thick parts are deeper; a `plane` of glass is a thin pane.

```json
{"id": "cage", "kind": "mesh", "mesh": {"type": "torus", "radius": 200, "tube": 60},
 "material": {"preset": "wireframe", "color": "#ffb020", "fill": "#24262b"}}
```

Glass (`transmission` > 0) refracts what is drawn before it: the layers
behind are seen bent through it (by `ior` and `thickness`), tinted by its
colour, blurred by its `roughness` (frosted glass). The `shadow` preset is
invisible except for the shadows falling on it (`color` tints them,
`opacity` is their strength): a `plane` with it drops meshes' shadows onto
2D backgrounds, or, just in front of footage or another flat 3D layer in
the same list, onto that layer (a 3D object casting its shadow on a screen
recording).

Depth: mesh layers in the same layer list hide each other where nearer,
also when one has effects, a matte or depth of field. Meshes that let
what is behind show (opacity < 1, glass, a blend mode) are drawn after the
opaque ones and never hide them. Flat 3D layers (`three_d` shapes, text,
images, footage) in a list with meshes join the same depth test as cards
(their picture on a quad), and lists of two or more tilted 3D layers do
too, so planes cut through each other and through meshes. Cards are drawn
after the opaque meshes and blend by their picture's alpha, so their soft,
defocused and anti-aliased parts show the mesh behind them; a nearer
opaque mesh hides them. Coplanar layers keep their layer
order.

```json
{"id": "coin", "kind": "mesh", "mesh": {"type": "extrude", "d": {"shape": "circle", "size": 300}, "depth": 30, "bevel": 6},
 "material": {"preset": "metal", "color": "#ffc030"}, "parts": {"side": {"color": "#b07a10", "roughness": 0.5}},
 "transform": {"position": [960, 540], "rotation_y": {"keys": [{"at": 0, "v": 0}, {"at": 2, "v": 360, "ease": "glide"}]}}}
```

#### Path tracing

Exports can path-trace meshes instead of rasterising them: project
`settings.renderer: "path"`, or `lahza motion render --pt` (`--raster`
overrides the project; `--spp N` sets the samples). `lahza motion snapshot
--pt` previews a frame the same way (MCP: `pt` and `samples` on `render`
and `snapshot`). Each layer list with meshes becomes one traced picture
composited in the list's place, so 2D layers, effects on the list and
transitions around it are drawn as usual. The tracer shoots rays through
the same camera, so meshes stand exactly where the raster draws them, and
adds what rasterising cannot: shadows from every shadow-casting light by
ray, light bounced between surfaces, reflections of the scene, and glass
that refracts the meshes behind it. Flat 3D layers in the list are cards in
the traced scene. It needs a GPU with ray queries (Vulkan
`VK_KHR_ray_query`); elsewhere the frame is rasterised and a warning says
so. The same frame traces the same picture (samples are seeded by time).
Depth of field is a real thin lens (the camera's `aperture` and `focus`),
so defocus is exact per pixel, through glass and in reflections; motion
blur traces each shutter sub-frame with its share of the samples into one
picture, so it costs no more than a still frame, is denoised once, and
what moves in the traced scene blurs in light, before the look's tone
curve (as a camera's shutter does). A denoiser cleans the picture: Intel
Open Image Denoise, as in Blender's Cycles, where it is installed (Lahza
finds the copy Blender ships, or `$LAHZA_OIDN`; it runs on CUDA on NVIDIA),
which also removes depth of field's grain, else an edge-aware à-trous
filter of the lighting (of the whole colour where the lens blurs, so
defocused areas are smooth too; `LAHZA_DENOISER=builtin` forces it; the render's
warnings say when it was used), so a few samples per pixel give a clean
frame (`--no-denoise` / `denoise: false` to see the raw samples); in an
export each frame also builds on the previous ones, reprojected along
each surface's motion (camera and objects), and rejects history that no
longer matches, so animation does not boil or ghost. An export keeps the
GPU busy: while it traces one frame the next is built and recorded, and a
frame at the denoiser does not hold up the one being traced (if the
desktop stutters during a long trace, `LAHZA_TRACE_YIELD=1` hands it the
GPU between a frame's bands of rows, for a slower render). Lists with what the tracer does not
draw yet (wireframes, effects, mattes, blend modes on their 3D layers)
are rasterised, and the render's warnings name the list's layer and why
(for depth of field, use the camera's `aperture`, not a blur effect).

```json
"settings": {"width": 1920, "height": 1080, "fps": 30, "duration": 20, "renderer": "path", "samples": 128}
```

A scene's (or the project's, `settings.look`) `look` sets how lit 3D
content becomes the picture: `{"tone": "standard" (default soft shoulder)
| "filmic" (Hable: toe, long shoulder) | "agx" (Blender's default: bright
colours desaturate toward white like film), "exposure": stops (animatable),
"bloom": {"threshold": 0.8 (display brightness), "radius": 24 px,
"intensity": 0.8}}` (bloom values animatable). Tone mapping applies to
lit meshes (raster and path tracer alike); flat 2D layers, flat 3D
layers among meshes (cards: footage, type, shapes) and unlit materials
keep their exact colours. Bloom blurs what is brighter than the
threshold across the whole scene (2D layers too) and adds it on top.

Scenes light meshes with `lights` and `environment`:

```json
"lights": [{"type": "directional", "from": [-1, -1, -1], "intensity": 1.1},
           {"type": "directional", "from": [1, -0.4, 1], "color": "#a0c8ff", "intensity": 0.7},
           {"type": "point", "position": [960, 300, -400], "intensity": 0.5},
           {"type": "ambient", "intensity": 0.05}],
"environment": {"preset": "studio", "intensity": 1, "rotation": 0}
```

`from` points toward a directional light (y down, z away: `[-1, -1, -1]`
is upper left, in front); `position` places a point light in world px.
`from`, `position`, colours and intensities are animatable (keys of
`[x, y, z]`), so lights can move. Without `lights` a scene has a key
from the upper left front and a rim from behind on the right. Lights cast
soft shadows from every mesh onto every other mesh of the layer list:
`shadow` (bool; default true for the first directional or point light,
false for the rest) and `softness` (0 sharp … 1 very soft, default 0.35;
animatable; the path tracer makes it the light's size: a sun up to 0.1 rad
across, a ball up to 40 px in radius). A point light's `range` (px,
animatable) fades it smoothly to nothing at that distance; without one it
lights near and far alike.

Area lights are glowing panels: `{"type": "area", "position": [x, y, z],
"aim": [x, y, z], "size": [w, h], "shape": "rect" | "disc"}` (`aim`
defaults to the canvas centre at z 0; position, aim and size animatable).
Their light is soft and their shadows soften with their size; `intensity`
1 lights a surface facing it 1000 px away like a directional light of
intensity 1, whatever its size, so resizing a softbox changes its shadows,
not its brightness. Glossy surfaces show the panel's shape (the path
tracer exactly, the raster approximately); the camera does not see it.
`range` fades it like a point light.

```json
"lights": [{"type": "area", "position": [400, 100, -600], "size": [600, 300], "intensity": 1.2},
           {"type": "area", "position": [1600, 500, -300], "aim": [960, 540, 0], "size": [200, 200], "shape": "disc", "color": "#a0c8ff"}]
``` The
environment (`studio` default, `soft`, `sunset`, `night`, `none`; `sky`,
`horizon`, `ground` override its colours; all three are animatable) is
what glossy surfaces reflect and gives soft ambient light. A scene's
`background` is animatable too.

`"environment": {"image": "assets/studio.hdr", "intensity": 1, "rotation": 30}`
lights the scene with an equirectangular image instead of the preset
(image-based lighting): an HDR (`.hdr`, `.exr`) gives real light and
sharp bright reflections; `.png`/`.jpg` are read as sRGB. The image's
centre faces away from the viewer, its top is straight up; `rotation`
turns it. Glossy surfaces reflect it (blurred by roughness), matte ones
take its light, and the path tracer samples its bright parts directly, so
a small sun in it gives clean light and sharp shadows. It lights and is
reflected but is not drawn behind the scene (the 2D layers are). A
missing image is reported and leaves the environment dark.

## Simulation

Layers with a `body` are bodies of their scene's simulation: they fall,
collide, stack and are held by joints. A simulation has state and a frame
is drawn from its time alone, so it is **baked**: `sim_bake` (or `lahza
motion bake`) steps it at a fixed rate from its start and keeps every
body's place per frame in `sim/<scene>.bake`. Drawing reads the bake, so
snapshots, scrubbing, both renderers and exports work as for any layer.
The same project bakes to the same bytes. `check` reports a scene whose
bake is missing or stale (anything it was made from changed: a body, its
shape or keys, a joint, a push, the settings); until it is baked again the
old motion is what is drawn. A camera, material or light is not part of it.

A layer with a `body` inside an instancer is a body per copy (a wall of
bricks from one layer and a grid): copy `n`'s body is `<layer>#<n>`, the
name a joint, an event and the bake know it by. Not inside an emitter,
nor inside an instancer in an instancer.

Space is the scene's: px, x right, y down, z away. The simulator works in
metres, `unit` px to the metre (default 100: a 100 px box is a metre
across and falls as one does).

```json
{"id": "crate", "kind": "mesh", "mesh": {"type": "box", "size": [100, 100], "depth": 100},
 "transform": {"position": [960, 200], "rotation": 12},
 "body": {"bounce": 0.3, "pushes": [{"at": "beat:5", "velocity": [600, -300, 0]}]}}
```

`body` on a layer:

| field | meaning |
|---|---|
| `type` | `dynamic` (default: the simulation moves it), `fixed` (stands where its keys put it at the start: floors, walls), `kinematic` (follows its keys and pushes what it meets: a paddle, a door on keys) |
| `shape` | what collides. Default: from the layer's mesh — a sphere, box, capsule, cylinder or plane as such, anything else by its convex hull (its own triangles when the body is `fixed` or `kinematic`); a comp: the meshes inside it, as one body; a `rect` or `circle` shape layer: a thin slab or a ball. Given: `{"type": "box", "size": [w, h, d]}`, `{"type": "sphere", "radius": r}`, `{"type": "capsule" \| "cylinder", "radius": r, "height": h, "axis": "y"}` (px, the layer's space, with `offset` [x, y, z]), `{"type": "hull"}`, `{"type": "pieces"}` (the mesh cut into convex pieces: a letter's counter, a cup's hollow stay open; slower to bake), `{"type": "mesh"}` (the triangles; not for `dynamic`) |
| `mass` | kg (default: from `density` and the shape's volume) |
| `density` | 1 is water (default 1) |
| `friction`, `bounce` | 0.6 and 0.1 by default |
| `damping`, `spin_damping` | drag on moving and turning, per second (0) |
| `velocity`, `spin` | px/s [x, y, z] and degrees/s about x, y, z at release, added to what the layer's keys gave it |
| `release` | a time (reference): a dynamic body follows its keys until then (default: the simulation's start), then keeps the pose and speed they left it with |
| `pushes` | `[{"at": time, "velocity": [x, y, z], "spin": [x, y, z], "point": [x, y, z], "dur": seconds}]`: a change of speed (px/s, degrees/s) at a time, whatever the mass; at `point` (px, the layer's space) it also turns the body; over `dur` seconds when given |
| `ccd` | `true` for small fast bodies (tests the path between steps) |

A layer's own `scale` and `anchor` hold from its release; `parent` and
`follow` do not apply to a body once released (layers parented *to* a body
ride it). A body may be inside comps: the simulation is in the scene's
space whatever the comp's transform. A layer inside an instancer cannot be
a body.

The scene's `simulation` (all optional; a scene with bodies and none uses
the defaults):

| field | meaning |
|---|---|
| `unit` | px per metre (100) |
| `gravity` | m/s², [x, y, z] ([0, 9.81, 0]: down) |
| `start`, `end` | when stepping starts and stops (default: the scene's); bodies hold their last pose after `end` |
| `rate` | steps per second (240), rounded up to a whole number per frame |
| `ground` | `{"y": px, "friction": 0.6, "bounce": 0.1}`: a floor at that height |
| `flat` | `true`: bodies stay in the picture plane and turn about z only (flat layers as bodies) |
| `seed`, `jitter` | `jitter` px/s of random speed (and degrees/s of spin) for each body at its release; another `seed` is another take |
| `joints` | below |
| `ragdolls` | skeletons simulated bone by bone (below) |
| `crowds` | many characters walking to goals (below) |
| `blasts` | `[{"at": time, "origin": [x, y, z], "speed": px/s, "radius": px}]`: every body within `radius` is thrown away from `origin`, less the farther it is |

Joints hold body `a` to body `b`, or to the world when `b` is left out:

| `type` | fields |
|---|---|
| `fixed` | welded as they stand at the start |
| `hinge` | turns about `axis` ([0, 0, 1]) through `anchor`; `limits` [from, to] degrees from the starting pose; `motor` |
| `ball` | turns any way about `anchor`; `swing` (degrees it may bend), `twist` [from, to] degrees about `axis` |
| `slider` | slides along `axis`; `limits` [from, to] px; `motor` |
| `rope` | no farther apart than `length` px (default: as far as they start) |
| `spring` | pulled toward `length` apart by `stiffness` (100 N/m), calmed by `damping` (1) |

`anchor` and `axis` are in `a`'s layer space (px); `anchor_b` in `b`'s
(default: the same point at the start; for ropes and springs `b`'s origin,
or with no `b` a point of the scene). Jointed bodies do not collide with
each other unless `collide`. A `motor` drives a hinge (degrees) or slider
(px) toward a keyed target:

```json
"simulation": {"joints": [
  {"id": "hinge", "type": "hinge", "a": "door", "anchor": [-100, 0, 0], "axis": [0, 1, 0], "limits": [0, 100],
   "motor": {"target": {"keys": [{"at": "beat:3", "v": 0}, {"at": "beat:5", "v": 80, "ease": "glide"}]}, "stiffness": 400, "damping": 40}},
  {"type": "rope", "a": "wrecker", "anchor_b": [900, 60, 0], "length": 440, "draw": "cord"}
]}
```

A rope or spring is not seen unless it has `draw`: the id of a mesh
layer of the scene itself (a `cylinder`, `capsule` or `box`: its length
along y is the rope's, its radius the rope's thickness, its material the
rope's). That layer is drawn from anchor to anchor instead of where it
lies: a spring and a taut rope as one straight piece, a slack rope as
twelve along the curve a rope of its `length` hangs in (a parabola, down
the way gravity points; it does not swing of its own). Its bodies are
layers of the scene itself too.

#### Ragdolls

`simulation.ragdolls` makes a skeleton a body of many parts: every bone
(the comps `model_import` makes of a skin's joints) becomes a capsule
along it, held to its parent bone by a joint with limits. Until `release`
the bones follow their keys (the file's animation); from then the
simulation has them, starting with the pose and speed the animation left.
The skinned mesh follows the bones as always.

```json
"simulation": {"unit": 240, "ragdolls": [{
  "id": "doll", "root": "hero-hips", "release": "hit:3", "strength": 1,
  "limits": [{"bone": "shin", "swing": 140, "hinge": [-1, 0, 0]}, {"bone": "upper", "swing": 100, "twist": 60}],
  "shapes": [{"bone": "foot", "shape": {"type": "box", "size": [24, 14, 60], "offset": [0, 7, -12]}}],
  "strengths": [{"bone": "thigh_l", "strength": {"keys": [{"at": "hit:3", "v": 0}]}}],
  "hits": [{"at": "hit:3", "bone": "chest", "velocity": [600, 0, 0]}],
  "behaviours": [{"type": "balance"}, {"type": "step"}, {"type": "protect", "from": "hit:3 - 0.4", "to": "hit:3 + 0.6"}]
}]}
```

| field | meaning |
|---|---|
| `root` | the layer the skeleton hangs from (its first bone) |
| `bones` | the bones' layer ids (default: every comp under `root` that a skin names as a joint; with no skin, every comp under it) |
| `release` | a time: its keys until then (default: the simulation's start) |
| `rest` | the time whose pose is the joints' zero, from which `limits` are measured (default: the simulation's start; pick a moment it stands straight) |
| `mass` | kg (70), shared among the bones by volume |
| `thickness` | a capsule's radius as a fraction of its bone's length (0.22) |
| `limits` | per bone (its id, or text its id contains; the first that matches): `swing` degrees it may bend (40) and `twist` degrees about its length (20); with `hinge` [x, y, z] (an axis in the bone's space) it bends about that axis only, 0 to `swing` (knees, elbows: flip the axis to bend the other way). The limits must allow what the clip does |
| `shapes` | per bone, a collider in place of the capsule (`box`, `sphere`, `capsule`, `cylinder`, px in the bone's space): a foot is a box that stands flat |
| `self_collide` | true: its limbs meet its trunk and each other (all bones but those jointed together and those whose shapes overlap as it stands at `rest`). false: they pass through. A bone a behaviour is placing (an aimed arm, a body getting up) passes through meanwhile |
| `strength` | 0..1, animatable: how hard the motors hold the pose the clip has at each moment. 0 is limp (it only falls); 1 holds the pose like a statue, which topples as one unless a behaviour keeps it up |
| `strengths` | per bone and what hangs from it, a strength (animatable) times the body's: a leg that was hit bears no weight |
| `hits` | `[{"at": time, "bone": id, "velocity": [x, y, z] px/s, "dur": seconds}]`: a blow on a bone |
| `behaviours` | below |

A ragdoll's bones do not collide with each other (they collide with
everything else). A motor never gives more torque than a set acceleration
of what hangs from its joint needs, so a limb held against a wall presses
with that and no harder.

Behaviours set the motors' targets on top of the clip, from `from` to
`to` (times; default the whole simulation), by `amount` (0..1, animatable):

| `type` | what it does; `params` |
|---|---|
| `balance` | keeps its weight over its feet: leans at the ankles, and is helped by a force on the hips of at most `assist` (0.25) of its weight and the torque that would make. A push past that topples it; it then goes soft (to `limp`, 0.15, of its strength) and stays down (a `fall` event) unless it has `get_up`. `gain` (1): how far it leans. Needs feet (bones named `foot`) |
| `get_up` | with `balance`: once fallen and still for `wait` seconds (0.8) it rolls onto its front, pushes its hands down under its shoulders, folds its hips and knees under it and stands, in `time` seconds (2.4), facing the way its head lay; then it balances and follows its clip again (`get_up` and `rise` events). Its motors shape this, but what lifts and rights it is a force on its hips of at most `help` (0.6) of its weight and the torque that would make: a `rise` event's `speed` is the percent of its weight that force carried over the rise (a fifth to two fifths on the test figure; with `help` 0.2 it mostly fails, with 0 always). Knees fold only where the shin's limit has a `hinge`. `way`: `front` (the default: it rolls onto its front first), `back` (it sits up over its folded legs and stands facing the way its feet pointed; less sure: told so when it lies on its front it may not get over), `near` (whichever it lies nearer). One that fails lies again and tries again |
| `step` | with `balance`: when its weight is headed past its feet by `trigger` px it steps the foot behind to where it is falling to, at most `length` px, in `time` seconds (0.28); a `step` event each. The foot is carried there by a force, its leg soft |
| `guard` | the nearer hand (or `hand`: `left` \| `right`) to `target` (a body's layer id, or [x, y, z]) as it comes within `within` px |
| `reach` | a hand to where it was last hit (a `hits` entry, or a body striking it at speed), for `hold` seconds (1.5) |
| `protect` | both hands to the sides of the head |

A ragdoll's `controller` sets its motors' targets too, as turns made on
top of the clip's (behaviours then act on the result):

- `{"type": "search", "samples": 16, "horizon": 0.5, "every": 0.1,
  "spread": 12}`: no training. Every `every` seconds it tries `samples`
  plans `horizon` seconds ahead in copies of the simulation and keeps the
  one that leaves it most upright. A plan is leans at the ankles, hips
  and spine and a swing of each upper arm (within `spread` degrees of its
  last choice; arms twice that) and, when its weight is headed off its
  feet, perhaps a step of the foot behind to where it is falling to (a
  `step` event; the foot is carried there as the `step` behaviour's is).
  No force acts on its body. It costs the steps of every try: the
  defaults try about 65 for each one taken (a 4 s take bakes in 6 s on
  four cores; the tries run on every core, and the take is the same
  however many); `sim_bake` reports `tried_steps`. A longer `horizon`
  holds harder shoves (1 s: about as much as `balance` with its help)
  for as much more time.
- `{"type": "policy", "src": "assets/policy.onnx"}`: a network, run once
  a frame. Its input is `[1, 16 + 11·(B − 1) + F]` and its first output
  `[1, 3·(B − 1)]` f32 for a ragdoll of B bones and F feet: the layout is
  in `crates/motion-sim/src/policy.rs`. Lahza runs one (the bundled ONNX
  Runtime, Linux x86-64); it does not train one, and a policy holds for
  the body and simulator it was trained with.

Arms are bones named `hand` with the two above them; the head is the bone
named `head`. Bakes with ragdolls list `fall` and `step` events with the
touches.

#### Crowds

`simulation.crowds` walks many characters at once. Each agent is a comp
holding a character (a model imported once per agent), standing where its
keys put it at the simulation's start. The bake places the agents' comps:
each walks on the level to its goal at its own pace, round the other
agents and round any body that stands in its height. Its children are
shown at the time of their clip that the distance walked gives (`stride`
px a `cycle`), so feet do not slide and agents are out of step.

```json
"simulation": {"unit": 90, "crowds": [{
  "id": "walkers", "agents": ["p0", "p1", "p2"], "goals": [[1500, -100], [1500, 0], [1500, 100]],
  "speed": 144, "radius": 25, "height": 158, "stride": 144, "cycle": 1,
  "knock": 360, "ragdoll": {"mass": 70, "limits": [{"bone": "shin", "swing": 140, "hinge": [-1, 0, 0]}]}
}]}
```

| field | meaning |
|---|---|
| `agents` | the agents' comps (layer ids); or `character` (below) |
| `goals` | [x, z] px, one for all or one per agent in turn |
| `speed`, `vary` | px/s (140) and how much agents differ (0.2: a fifth either way, by `seed`) |
| `radius`, `height` | an agent's size, px (30; six radii) |
| `stride`, `cycle` | px one cycle of the clip covers (140) and the seconds it lasts (1) |
| `clip` | when the agents' clip starts on the timeline (default: the simulation's start); it is looped from there |
| `facing` | the way a character faces in its own space, [x, z] ([0, −1]: toward the viewer, as imported glTF does); agents turn to the way they walk |
| `knock` | px/s (300): a body striking an agent at this speed or more knocks it down (a `knock` event) |
| `plan` | true: when the straight line to its goal is shut by what stands still, an agent takes the shortest way round it. false: it only steers off what is near, and a wall across its way holds it |
| `dodge` | seconds (0.6) ahead an agent sees a body coming that would knock it down, and steps out of its line at up to 2.2 times its pace (a `dodge` event); 0: it does not look |
| `ragdoll` | `{mass, thickness, friction, limits, shapes}` as a ragdoll's: an agent knocked down falls as a ragdoll of the bones under its comp, from the pose its clip had, each bone moving and turning as it did in the clip. `strength` (0): how hard it holds the pose it fell in (0 limp, 1 goes down as it stood). Without `ragdoll` the agent stops where it stands |

**Instances.** For hundreds or thousands, name one comp as the crowd's
`character` instead of `agents`: every agent is an instance of it. The
layer is imported once and is not drawn itself; its keys give every
agent's level (y), turn and scale, and its clip is the walk.

```json
"simulation": {"unit": 90, "crowds": [{
  "id": "walkers", "character": "figure", "count": 1000, "area": [-2000, -2000, 2000, 2000],
  "march": [900, 0], "full": 150, "speed": 144, "radius": 25, "stride": 144, "cycle": 1,
  "ragdoll": {"mass": 70, "max": 12}
}]}
```

| field | meaning |
|---|---|
| `character` | the one comp (a layer of the scene itself) holding the character: meshes and the comps of its skeleton, nothing else |
| `starts` | where the agents start, [[x, z]] px; or |
| `count`, `area` | that many spread over [x0, z0, x1, z1] by `seed` (an error names how many fit) |
| `goals` or `march` | where they go: [[x, z]] as above, or [dx, dz] from where each starts |
| `full` | how many are drawn as the character's meshes, nearest the camera first (150); the rest are pictures of it |
| `near` | a depth from the camera (px) past which every agent is a picture |
| `ragdoll.max` | how many can be down as ragdolls in one take (24); one knocked after that stops where it stands |

The bake keeps four numbers an agent a frame (place, turn, the moment of
its clip), not a layer's track. An agent is drawn in one of 60 or so
poses of the clip's cycle, which agents share (one skinned mesh a pose,
however many agents). A picture is the character seen from the camera's
side at one of eight moments, sixteen turns and sixteen directions, drawn
once on the CPU when a frame first needs it and kept (when the lights
change, again); pictures cast and take no shadows. `knock` events name
the agent `<crowd>#<n>`.

Bodies bounce off agents (each is a capsule that is moved, not pushed).
A way is planned round the level box of what stands still (a wall at an
angle shuts its whole box), by each agent alone: a doorway jams.

A bake also lists what happened, for timing sound and cuts to it: the
first touches between bodies with their closing speed in px/s (`sim_bake`
returns them).

## Properties

Any animatable field is a plain value or

```json
{"keys": [ {"at": <time>, "v": <value>, "from"?, "ease"?, "anchor"?, "lead"?, "dur"?, "space"?} ],
 "add":  [ {"type": "drift" | "wiggle" | "sine", …} ],
 "step_fps"?: 12}
```

A key is a move that *arrives* at `v`. Without `dur` it runs from the
previous key's end to `at` (a classic keyframe). With `dur` or an `anchor`
other than `end`, it lasts `dur` (default: the ease's natural duration) and
is placed so its anchor moment (`start`, `peak` speed, `land` at 98%, or
`end`) falls on `at + lead`. A move that begins before the previous one
ends takes over from the current value, so motion stays continuous.

Values: numbers; `[x, y]` vectors (scale also takes one number); colours
`"#rgb"`, `"#rrggbb"`, `"#rrggbbaa"`.

## Sounds

`audio` holds the `music`, the narration (`vo`) and sound effects (`sfx`):

```json
"audio": {
  "music": {"path": "assets/track.wav", "at": 0, "gain_db": -2},
  "sfx": [
    {"id": "whoosh1", "path": "assets/sfx/whoosh.wav", "at": "#card.start - 3f", "gain_db": -6},
    {"id": "pop1", "path": "assets/sfx/pop.wav", "at": "beat:9", "length": 0.1}
  ]
}
```

Fields: `path`, `at` (any time reference: an effect anchored to a layer,
`#card.start`, moves when the layer moves), `trim` (seconds skipped in the
file), `gain_db`, `length` (seconds to play), `fade_in` and `fade_out`
(seconds, at the ends of what plays), `name`, `id`. Add one with
`{"op": "add_sound", "path": …, "at": …}` (`"kind": "music"` or `"vo"` for
those); then `set` and `remove` work on its id (`whoosh1.at`), and music and
narration answer to `music` and `vo`. Built-in effects (`sfx_add`):
whoosh, whoosh-out, swipe, pop, click, tick, type, thud, hit, boom, riser,
ding, sparkle, glitch.

## Components

`{"id": "caps", "kind": "component", "component": "captions", "params": {…}}`
generates ordinary layers from parameters: `captions`, `card`, `callout`,
`counter`, `chart` and `map`. The catalog (`lahza://catalog` →
`components`) lists each one's params.

- **Children are addressed as `<id>/<child>`** (`caps/c3`, `map/IRN`);
  `timeline_get` lists them.
- **`set`, `key`, `anchor` and `remove` on a child** are stored in
  `overrides` as a merge patch for that child, keyframes included. They are
  re-applied every time the component regenerates, for example after its
  params change.
- **`{"op": "detach", "id": "caps"}`** replaces the component with a comp of
  plain layers (`caps-c3`), with the overrides applied.
- **Map arcs** (`arcs` on a `map`) draw on with `trim`. `route: "bow"`
  (default) arches between the two points as they sit on the flat map,
  the way explainers draw routes: `lift` × their distance high (default
  0.2; positive toward the top of the map, negative toward the bottom),
  lowered where it would leave the map. `route: "great_circle"` is the true
  shortest route: across the date line it leaves one edge and comes back
  in at the other (separate subpaths, never a line across the map), and
  near a pole it stops at the map's top or bottom edge. The draw runs on
  from origin to destination across the subpaths.
- **Declared roles**: `captions` children have `"role": "caption"`; the
  map's water, countries and lakes are `"background"`; counter values
  `"allow": ["line_unread"]` (a count is read as one number). An override
  can change them.

## Time edits

`{"op": "insert_time", "at": 0, "duration": 5}` makes room at `at`:
every literal time at or after it (seconds or `"48f"`) moves later. That
covers:
- scene starts and ends, and layer `time.start` and `time.end`;
- keys, text animators and effects, read in each scene's and comp's own
  time (`pre_roll`, `time.offset`);
- sounds, the project length, user and transcript markers, and the
  narration;
- music analysis tracks, but only when the music itself moves.

References (`word:…`, `#id.end`, `beat:…`) are not rewritten: they move with
what they point at. A layer spanning `at` grows. The op undoes exactly.

`{"op": "shift", "ids": ["s07", "pop1"], "by": "-6f"}` moves scenes, layers
or sounds, with every literal time inside them, by `by`.

## Markers

`markers/<track>.json`:

```json
{"name": "beat", "source": "audio_analyze assets/music.wav",
 "markers": [{"t": 1.093}, {"t": 1.760, "value": 0.8}]}
```

Narration (`narration.json`, written by `narration_import`; not edited by
hand): clips with `id`, `path`, `text` (script with `[cue]` markup), `at`,
`duration` and aligned `words` (`text` as shown, `spoken` when it differs,
`start`/`end` in the clip, `loud` dB under the speech level). Its clips
appear in `audio.narration`; it derives the `line`, `sentence`, `word` and
`cue` tracks.

Marker fields: `t`, optional `end`, `label` (words, OCR text), `id` (a name it
also answers to: `line:hook`), `alt` (a word's spoken form), `value`
(strength), `bbox` ([x, y, w, h]).
