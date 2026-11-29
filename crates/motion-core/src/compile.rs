//! Compilation: every time reference resolved once, so evaluating a frame
//! is pure arithmetic. [`Compiled::frame`] turns a time into the flat,
//! paint-ordered list of layer states a renderer draws.

use crate::curve::Curve;
use crate::document::*;
use crate::markers::Markers;
use crate::property::{compile as compile_prop, Ctx, Prop, Property, SyncPoint};
use crate::time::{Duration, Fps, Lead, Step, TimeBase};
use crate::timeref::{Anchor, Edge, ElementTimes, TimeRef};
use crate::space::{Camera3, Mat4, Proj};
use crate::value::{Animatable, Color, Vec2};
use crate::Result;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

thread_local! {
    /// The pictures of the frame being put together (`FrameState::pictures`).
    static PICTURES: std::cell::RefCell<Vec<Arc<Picture>>> = const { std::cell::RefCell::new(Vec::new()) };
}

mod crowd;
mod instancer;
mod meshes;
mod ragdoll;
mod sim;

pub use sim::{CSim, SimStatus};
pub use meshes::frame_path;
use instancer::CInstancer;
pub use meshes::{srgb_to_linear, EnvState, LightState, Lighting, Lobe, MaterialState, MeshState, SkinPose};
use meshes::{CLighting, CMesh};

/// 2D affine transform: (x, y) → (a·x + c·y + e, b·x + d·y + f).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    pub fn translate(x: f64, y: f64) -> Self {
        Affine([1.0, 0.0, 0.0, 1.0, x, y])
    }
    pub fn scale(x: f64, y: f64) -> Self {
        Affine([x, 0.0, 0.0, y, 0.0, 0.0])
    }
    /// Clockwise degrees in a y-down space.
    pub fn rotate(degrees: f64) -> Self {
        let (s, c) = crate::dm::sin_cos(degrees.to_radians());
        Affine([c, s, -s, c, 0.0, 0.0])
    }
    /// self ∘ other: apply `other` first.
    pub fn then(self, other: Affine) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let [a2, b2, c2, d2, e2, f2] = other.0;
        Affine([
            a * a2 + c * b2,
            b * a2 + d * b2,
            a * c2 + c * d2,
            b * c2 + d * d2,
            a * e2 + c * f2 + e,
            b * e2 + d * f2 + f,
        ])
    }
    pub fn apply(self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
    pub fn determinant(self) -> f64 {
        self.0[0] * self.0[3] - self.0[1] * self.0[2]
    }
    pub fn inverse(self) -> Option<Affine> {
        let det = self.determinant();
        if det.abs() < 1e-12 || !det.is_finite() {
            return None;
        }
        let [a, b, c, d, e, f] = self.0;
        let inv = 1.0 / det;
        Some(Affine([
            d * inv,
            -b * inv,
            -c * inv,
            a * inv,
            (c * f - d * e) * inv,
            (b * e - a * f) * inv,
        ]))
    }
    /// Largest scale factor (for blur radii and anti-aliasing widths).
    pub fn max_scale(self) -> f64 {
        let sx = (self.0[0] * self.0[0] + self.0[1] * self.0[1]).sqrt();
        let sy = (self.0[2] * self.0[2] + self.0[3] * self.0[3]).sqrt();
        sx.max(sy)
    }
}

// ---------------------------------------------------------------- output

#[derive(Clone, Debug, PartialEq)]
pub struct FrameState {
    pub t: f64,
    pub scene: Option<Arc<str>>,
    pub background: Color,
    pub width: u32,
    pub height: u32,
    pub layers: Vec<LayerState>,
    /// Pictures that image layers of the frame name (`Content::Image`'s
    /// `src`): a renderer draws each once and keeps it.
    pub pictures: Vec<Arc<Picture>>,
}

/// A picture made of layers (a crowd's far agents are pictures of its
/// character): `layers` on a clear ground, `width` by `height` px.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub name: Arc<str>,
    /// Changes when what the picture shows does.
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub layers: Vec<LayerState>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerState {
    pub id: Arc<str>,
    /// Layer space → canvas pixels, camera included (a homography for
    /// 3D layers, affine otherwise).
    pub matrix: Proj,
    pub opacity: f64,
    pub blend: Blend,
    /// Applied to the layer as one picture, in order (canvas pixels).
    pub effects: Vec<EffectState>,
    pub matte: Option<Box<MatteState>>,
    pub content: Content,
    /// 3D layers: layer space → camera space (x right, y down, z forward),
    /// for depth against meshes. `None` for flat layers.
    pub view: Option<Mat4>,
}

impl LayerState {
    /// Needs its own offscreen pass (effects, matte or a grouped comp).
    pub fn is_isolated(&self) -> bool {
        !self.effects.is_empty() || self.matte.is_some() || matches!(self.content, Content::Group(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EffectState {
    /// `lens`: depth of field's blur (a path tracer's lens makes it instead).
    Blur { sigma: f64, repeat_edges: bool, lens: bool },
    /// What is brighter than `threshold` (display 0..1), blurred and added.
    Bloom { threshold: f64, sigma: f64, intensity: f64 },
    Shadow { color: Color, offset: Vec2, sigma: f64 },
    Glow { color: Color, sigma: f64, intensity: f64 },
    /// Per-pixel post effects applied when the layer is composited.
    Post(PostState),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PostKind {
    Exposure,
    BrightnessContrast,
    Levels,
    HueSaturation,
    Tint,
    GradientMap,
    Invert,
    Fill,
    Lut,
    Displace,
    DirectionalBlur,
    RgbSplit,
    /// Unsharp mask [sigma px, amount].
    Sharpen,
    /// [radius px, offset x px, offset y px].
    ChromaBlur,
    Vignette,
    Grain,
    /// [amount, scale px, speed × t].
    Mottle,
    /// [width px, angle°, intensity] + colour.
    Rim,
}

/// Evaluated post effect: numbers in `v` by kind (lengths in canvas px):
/// exposure [stops]; brightness_contrast [b, c]; levels [in_b, in_w, γ,
/// out_b, out_w]; hue_saturation [hue°, sat, light]; tint [amount] with
/// colours [black, white]; gradient_map [amount] + stops; invert [amount];
/// fill [amount] + colours[0]; lut [amount] + path; displace [amount,
/// scale, time]; directional_blur [dx, dy]; rgb_split [dx, dy]; vignette
/// [amount, softness]; grain [amount, size] + seed.
#[derive(Clone, Debug, PartialEq)]
pub struct PostState {
    pub kind: PostKind,
    pub v: [f64; 5],
    pub colors: [Color; 2],
    pub stops: Option<Arc<Vec<(f64, Color)>>>,
    pub path: Option<Arc<str>>,
    pub seed: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatteState {
    pub mode: MatteMode,
    /// The matte layer; `None` when it is not visible at this time.
    pub source: Option<LayerState>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Shape(ShapeState),
    Text(TextState),
    Image { src: Arc<str>, size: Option<Vec2> },
    /// A footage frame: the renderer decodes `source_time` of `src`.
    Video(VideoState),
    /// A comp drawn as one picture (AE precomp): children carry absolute
    /// matrices; the group's opacity, blend, effects and matte apply once.
    Group(Vec<LayerState>),
    /// A lit 3D object.
    Mesh(Box<MeshState>),
    /// A picture a Slang function paints (`crate::slang_layer`).
    Shader(ShaderState),
}

/// A shader layer this frame: its function paints a `size` box centred
/// on the layer.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderState {
    pub program: Arc<crate::slang_layer::Program>,
    pub size: Vec2,
    /// Seconds since the layer started.
    pub t: f64,
    /// The arguments after `t` (unused components 0).
    pub params: Vec<[f64; 4]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoState {
    pub src: Arc<str>,
    pub size: Option<Vec2>,
    /// Seconds into the source (before looping).
    pub source_time: f64,
    pub looped: bool,
    /// For looping: where the loop restarts.
    pub trim: f64,
    /// Image sequences: frames per second.
    pub fps: f64,
}

/// Where a footage layer's sound plays, for the audio mix.
#[derive(Clone, Debug, PartialEq)]
pub struct FootageAudio {
    pub src: Arc<str>,
    /// Timeline seconds where the layer starts and ends.
    pub start: f64,
    pub end: f64,
    pub trim: f64,
    pub speed: f64,
    pub gain_db: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeState {
    pub shape: ShapeKind,
    pub size: Vec2,
    pub radius: f64,
    pub thickness: f64,
    pub sides: u32,
    pub inner: f64,
    pub angles: Vec2,
    pub trim: Vec2,
    pub fill: Option<PaintState>,
    pub stroke: Option<(Color, f64)>,
    /// Caps, joins, dashes and feather for path strokes; `None` is the
    /// default round caps and joins.
    pub stroke_style: Option<Arc<crate::document::StrokeStyle>>,
    /// Path strokes: colour stops along the full path's length (0 = start).
    pub stroke_gradient: Option<Arc<Vec<(f64, Color)>>>,
    /// Path for `ShapeKind::Path`, possibly mid-morph.
    pub path: Option<PathMorph>,
    /// `ShapeKind::Field`: its points this frame.
    pub field: Option<FieldState>,
    /// Path: hand-cut edges.
    pub rough: Option<crate::document::Rough>,
    /// Path: pen marks filling the shape (seeds stepped by boil).
    pub texture: Vec<crate::document::Texture>,
}

/// A field shape's evaluated points (layer space) and blend.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldState {
    /// (position, colour, radius px).
    pub points: Vec<(Vec2, Color, f64)>,
    pub softness: f64,
    /// Noise displacement amplitude and feature size, px.
    pub warp: f64,
    pub warp_scale: f64,
}

/// `from` morphing toward `to` by `t` (0…1; springs may overshoot).
#[derive(Clone, Debug, PartialEq)]
pub struct PathMorph {
    pub from: Arc<str>,
    pub to: Option<Arc<str>>,
    pub t: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaintState {
    Solid(Color),
    Gradient(Arc<Gradient>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextState {
    pub text: Arc<str>,
    pub font: Arc<str>,
    pub size: f64,
    pub color: Color,
    pub tracking: f64,
    pub line_height: f64,
    pub align: Align,
    /// Per character (`text.chars()`), empty when no animator is active.
    /// Position-ordered animators are not in it: see `sweeps`.
    pub glyphs: Vec<GlyphState>,
    /// Which unit each character's pivot belongs to, per character.
    pub pivots: Arc<[u32]>,
    /// Faux bold, px the edges move outward.
    pub weight: f64,
    /// Outline colour, width (px) and placement.
    pub stroke: Option<(Color, f64, StrokeAlign)>,
    /// Rim light colour, width (px) and light angle (degrees, 0 = above).
    pub edge: Option<(Color, f64, f64)>,
    /// Position-ordered animators; the renderer applies them from the
    /// laid-out unit positions.
    pub sweeps: Vec<Sweep>,
    /// Per character: glyph, word and line unit (u32::MAX = none).
    pub units: Arc<[[u32; 3]]>,
}

/// A text animator ordered by position, evaluated at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct Sweep {
    /// 0 glyph, 1 word, 2 line (index into `TextState::units`).
    pub unit: usize,
    /// Animated units [lo, hi) (0-based).
    pub range: (usize, usize),
    pub order: SpatialOrder,
    /// Seconds since the first unit started.
    pub elapsed: f64,
    /// Delay of the last unit (position 1): stagger × (units − 1).
    pub span: f64,
    pub dur: f64,
    pub curve: Curve,
    pub from: [f64; 5],
    pub to: [f64; 5],
}

impl Sweep {
    /// The unit at normalised position `s` (0…1 along the sweep).
    pub fn values(&self, s: f64) -> [f64; 5] {
        let p = self.curve.progress(self.elapsed - s * self.span, self.dur);
        std::array::from_fn(|k| self.from[k] + (self.to[k] - self.from[k]) * p)
    }
    /// Feathered sweeps: where the opacity wipe's middle is (0…1 along
    /// the text extent); it travels from −feather/2 to 1 + feather/2 over
    /// the whole animation (span + dur), eased.
    pub fn front(&self) -> f64 {
        let f = self.order.feather;
        -f / 2.0 + (1.0 + f) * self.curve.progress(self.elapsed, self.span + self.dur)
    }
}

/// Adds one animator's values to a character's state; `opacity: false`
/// leaves opacity to a feathered wipe.
pub fn apply_unit(g: &mut GlyphState, v: [f64; 5], opacity: bool) {
    g.x += v[0];
    g.y += v[1];
    g.scale *= v[2];
    g.rotation += v[3];
    if opacity {
        g.opacity *= v[4].clamp(0.0, 1.0);
    }
}

/// Offsets applied to one character, about its unit's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphState {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub rotation: f64,
    pub opacity: f64,
    /// Fill colour from a colour animator; None is the text's colour.
    pub color: Option<Color>,
}

impl GlyphState {
    pub const IDENTITY: GlyphState = GlyphState { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0, opacity: 1.0, color: None };
}

// --------------------------------------------------------- compiled form

pub struct Compiled {
    pub settings: Settings,
    pub base: TimeBase,
    pub scenes: Vec<Arc<CScene>>,
    /// Every requested sync point, for `check`.
    pub syncs: Vec<SyncRecord>,
    /// Cuts, layers appearing and keys landing, for `sync_check`.
    pub events: Vec<VisualEvent>,
    /// Problems found while compiling; a project with errors still
    /// evaluates (bad properties keep their initial value).
    pub errors: Vec<String>,
    /// Declared roles, facings and allowed checks by layer id (components
    /// expanded), for `check`.
    pub intents: HashMap<Arc<str>, crate::check::Intent>,
    /// What lets one scene be compiled again by itself; None when the
    /// project's scenes share more than their windows (components, Slang).
    local: Option<Local>,
}

/// What one scene's compile added, in the order it was added.
struct ScenePart {
    errors: Vec<String>,
    syncs: Vec<SyncRecord>,
    events: Vec<VisualEvent>,
}

struct Local {
    /// The errors found before any scene (settings, ids).
    head: Vec<String>,
    parts: Vec<Arc<ScenePart>>,
}

#[derive(Clone, Debug)]
pub struct SyncRecord {
    pub element: String,
    pub what: String,
    pub reference: String,
    pub anchor: Anchor,
    /// Requested timeline time (reference + lead).
    pub requested: f64,
    pub kind: SyncKind,
}

/// A visual event: a cut, a layer appearing, a key landing or a value
/// jumping (a hold or a change within a frame), at timeline time `t`.
#[derive(Clone, Debug)]
pub struct VisualEvent {
    pub element: String,
    pub what: String,
    pub kind: EventKind,
    pub t: f64,
    /// The marker reference the key or edge was authored against.
    pub reference: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EventKind {
    Cut,
    Appear,
    Land,
    Jump,
}

#[derive(Clone, Debug)]
pub enum SyncKind {
    /// A move: content time = timeline time + shift, sampled through `step`.
    Move { curve: Curve, start: f64, dur: f64, step: Option<Step>, shift: f64 },
    /// A cut or layer edge: lands on the first frame at or after it.
    Edge,
}

pub struct CScene {
    pub id: Arc<str>,
    pub start: f64,
    pub end: f64,
    pub pre_roll: f64,
    /// At scene content time (t + pre_roll).
    pub background: Prop<Color>,
    pub motion_blur: Option<MotionBlur>,
    camera_position: Option<Prop<Vec2>>,
    camera_zoom: Prop<f64>,
    camera_rotation: Prop<f64>,
    camera_fov: Prop<f64>,
    camera_orbit: Prop<Vec2>,
    camera_dolly: Prop<f64>,
    camera_shift: Prop<Vec2>,
    camera_focus: Option<CFocus>,
    camera_aperture: Prop<f64>,
    lighting: CLighting,
    /// Bloom over the scene: threshold, radius px, intensity.
    bloom: Option<(Prop<f64>, Prop<f64>, Prop<f64>)>,
    transition: Option<CTransition>,
    pub layers: Vec<CLayer>,
    /// The scene's simulation (the defaults when it has none).
    pub sim: CSim,
    /// Some mesh of the scene has a skin (its joints are placed per frame).
    skinned: bool,
}

enum CFocus {
    Depth(Prop<f64>),
    /// A top-level layer of the scene.
    Layer(usize),
}

struct CTransition {
    kind: TransitionKind,
    dur: f64,
    curve: Curve,
    direction: Direction,
}

impl CScene {
    /// Half the incoming transition (the scene shows this much early).
    pub fn lead_in(&self) -> f64 {
        self.transition.as_ref().map(|t| t.dur / 2.0).unwrap_or(0.0)
    }
}

struct CPost {
    kind: PostKind,
    v: Vec<Prop<f64>>,
    colors: Vec<Prop<Color>>,
    stops: Option<Arc<Vec<(f64, Color)>>>,
    path: Option<Arc<str>>,
    seed: u32,
}

enum CEffect {
    Post(CPost),
    Blur(Prop<f64>, bool),
    Shadow { color: Prop<Color>, offset: Prop<Vec2>, radius: Prop<f64> },
    Glow { color: Prop<Color>, radius: Prop<f64>, intensity: Prop<f64> },
}

pub struct CLayer {
    pub id: Arc<str>,
    pub start: f64,
    pub end: f64,
    /// `None` inherits; `Some(fps 0)` turns stepping off.
    step: Option<Step>,
    offset: f64,
    position: Prop<Vec2>,
    anchor: Prop<Vec2>,
    scale: Prop<Vec2>,
    rotation: Prop<f64>,
    opacity: Prop<f64>,
    z: Prop<f64>,
    rotation_x: Prop<f64>,
    rotation_y: Prop<f64>,
    scale_z: Option<Prop<f64>>,
    three_d: bool,
    /// Placed on the canvas, outside the scene camera (`space: "screen"`).
    screen: bool,
    blend: Blend,
    effects: Vec<CEffect>,
    matte: Option<(usize, MatteMode)>,
    /// Used as another layer's matte: not drawn by itself.
    is_matte: bool,
    parent: Option<usize>,
    follow: Option<CFollow>,
    hidden: bool,
    /// A comp drawn once as a picture and reused (`CompLayer::cache`).
    cached: bool,
    /// Whether its pictures are being reused (`cached_comp`).
    cache_guard: std::sync::Mutex<CacheGuard>,
    kind: CKind,
    /// A body of the scene's simulation: the bake places it.
    body: Option<Box<sim::CBody>>,
    /// A crowd's character: the bake places its instances.
    herd: Option<Box<crowd::CHerd>>,
    /// Drawn as a rope or spring between two bodies.
    rope: Option<Box<sim::CRope>>,
}

/// `follow`: placed on sibling `target`'s path.
struct CFollow {
    target: usize,
    at: CFollowAt,
    rotate: bool,
    offset: Prop<Vec2>,
}

enum CFollowAt {
    Head,
    Tail,
    Fraction(Prop<f64>),
}

impl CLayer {
    pub fn children(&self) -> &[CLayer] {
        match &self.kind {
            CKind::Comp(children) => children,
            CKind::Instancer(n) => &n.layers,
            _ => &[],
        }
    }
}

/// Element references against compiled windows (for times given to tools).
impl Compiled {
    /// Resolves a time reference against this project's markers and
    /// element times (`#card.start`), e.g. where a sound plays.
    pub fn resolve(&self, markers: &crate::markers::Markers, at: &crate::timeref::TimeRef) -> Result<f64> {
        let mut me = self;
        at.resolve(markers, &self.base, &mut me)
    }
}

impl ElementTimes for &Compiled {
    fn element_time(&mut self, id: &str, edge: Edge) -> Result<f64> {
        let (s, e) = self.element_window(id).ok_or_else(|| crate::Error(format!("no layer or scene with id '{id}'")))?;
        Ok(if edge == Edge::End { e } else { s })
    }
}

enum CKind {
    Shape(CShape),
    Text(CText),
    Image { src: Arc<str>, size: Option<Prop<Vec2>> },
    Video(CVideo),
    Comp(Vec<CLayer>),
    Instancer(Box<CInstancer>),
    Mesh(Box<CMesh>),
    Shader(CShader),
}

struct CShader {
    program: Arc<crate::slang_layer::Program>,
    size: Prop<Vec2>,
    params: Vec<CParam>,
}

enum CParam {
    Float(Prop<f64>),
    Float2(Prop<Vec2>),
    Float3(Prop<crate::value::Vec3>),
    Float4(Prop<crate::value::Vec4>),
}

impl CParam {
    fn at(&self, t: f64) -> [f64; 4] {
        let pad = |v: &dyn Fn(usize) -> f64, n: usize| std::array::from_fn(|i| if i < n { v(i) } else { 0.0 });
        match self {
            CParam::Float(p) => pad(&|_| p.at(t), 1),
            CParam::Float2(p) => {
                let v = p.at(t);
                pad(&|i| v.get(i), 2)
            }
            CParam::Float3(p) => {
                let v = p.at(t);
                pad(&|i| v.get(i), 3)
            }
            CParam::Float4(p) => p.at(t).0,
        }
    }
}

struct CVideo {
    src: Arc<str>,
    size: Option<Prop<Vec2>>,
    trim: f64,
    speed: f64,
    looped: bool,
    remap: Option<Prop<f64>>,
    fps: f64,
    gain_db: f64,
    mute: bool,
}

struct CShape {
    shape: ShapeKind,
    size: Prop<Vec2>,
    radius: Prop<f64>,
    thickness: Prop<f64>,
    sides: u32,
    inner: Prop<f64>,
    angles: Prop<Vec2>,
    trim: Prop<Vec2>,
    fill: Option<CPaint>,
    stroke: Option<(Prop<Color>, Prop<f64>)>,
    stroke_style: Option<Arc<crate::document::StrokeStyle>>,
    /// Animated dash offset (the style holds it when constant).
    dash_offset: Option<Prop<f64>>,
    stroke_gradient: Option<Arc<Vec<(f64, Color)>>>,
    path: Option<(Vec<Arc<str>>, Prop<f64>)>,
    field: Option<CField>,
    rough: Option<crate::document::Rough>,
    texture: Vec<crate::document::Texture>,
}

struct CField {
    points: Vec<(Prop<Vec2>, Prop<Color>, Prop<f64>)>,
    softness: Prop<f64>,
    warp: Prop<f64>,
    warp_scale: Prop<f64>,
}

enum CPaint {
    Solid(Prop<Color>),
    Gradient(Arc<Gradient>),
}

struct CText {
    text: Arc<str>,
    font: Arc<str>,
    size: Prop<f64>,
    color: Prop<Color>,
    tracking: Prop<f64>,
    line_height: f64,
    align: Align,
    weight: Prop<f64>,
    stroke: Option<(Prop<Color>, Prop<f64>, StrokeAlign)>,
    edge: Option<(Prop<Color>, Prop<f64>, Prop<f64>)>,
    animators: Vec<CAnim>,
    /// Per character: unit index for glyph, word and line (u32::MAX = none).
    units: Arc<[[u32; 3]]>,
    pivots: Arc<[u32]>,
}

struct CAnim {
    unit: usize,
    /// Position-driven order (applied by the renderer).
    spatial: Option<SpatialOrder>,
    /// Per unit: its rank in the animation order.
    ranks: Vec<f64>,
    start: f64,
    stagger: f64,
    dur: f64,
    curve: Curve,
    from: [f64; 5],
    to: [f64; 5],
    /// Colour from → to (None: the text's colour); only when either is set.
    colors: Option<(Option<Color>, Option<Color>)>,
    range: (usize, usize),
}

// -------------------------------------------------- element time windows

enum Elem<'a> {
    Scene(usize),
    Layer { layer: &'a Layer, parent: Parent<'a> },
}

#[derive(Clone, Copy)]
enum Parent<'a> {
    Scene(usize),
    Layer(&'a Layer),
}

struct Windows<'a> {
    project: &'a Project,
    base: TimeBase,
    elems: HashMap<&'a str, Elem<'a>>,
    memo: HashMap<(String, bool), f64>,
    visiting: HashSet<(String, bool)>,
}

impl<'a> Windows<'a> {
    fn new(project: &'a Project, base: TimeBase, errors: &mut Vec<String>) -> Self {
        let mut elems = HashMap::new();
        for (i, scene) in project.scenes.iter().enumerate() {
            if elems.insert(scene.id.as_str(), Elem::Scene(i)).is_some() {
                errors.push(format!("duplicate id '{}'", scene.id));
            }
            fn add<'a>(layers: &'a [Layer], parent: Parent<'a>, elems: &mut HashMap<&'a str, Elem<'a>>, errors: &mut Vec<String>) {
                for layer in layers {
                    if elems.insert(layer.id.as_str(), Elem::Layer { layer, parent }).is_some() {
                        errors.push(format!("duplicate id '{}'", layer.id));
                    }
                    add(layer.children(), Parent::Layer(layer), elems, errors);
                }
            }
            add(&scene.layers, Parent::Scene(i), &mut elems, errors);
        }
        Self { project, base, elems, memo: HashMap::new(), visiting: HashSet::new() }
    }

    fn resolve(&mut self, r: &TimeRef) -> Result<f64> {
        let markers: &Markers = &self.project.markers;
        let base = self.base;
        r.resolve(markers, &base, self)
    }

    fn scene_time(&mut self, i: usize, end: bool) -> Result<f64> {
        let scene = &self.project.scenes[i];
        if !end {
            let mut t = self.resolve(&scene.start)?;
            let lead = match scene.lead {
                Some(Lead(d)) => d.seconds(&self.base)?,
                None if scene.start.is_marker() => -self.base.fps.frame(),
                None => 0.0,
            };
            t += lead;
            return Ok(t);
        }
        if let Some(end) = &scene.end {
            return self.resolve(end);
        }
        if let Some(d) = scene.duration {
            return Ok(self.scene_time(i, false)? + d.seconds(&self.base)?);
        }
        if i + 1 < self.project.scenes.len() {
            return self.scene_time(i + 1, false);
        }
        Ok(self.project.settings.duration)
    }

    fn parent_time(&mut self, parent: Parent<'a>, end: bool) -> Result<f64> {
        match parent {
            Parent::Scene(i) => self.window(&self.project.scenes[i].id.clone(), end),
            // An emitter's template plays in particle time, from each
            // particle's birth (age 0): the scene's window, in timeline
            // seconds, hid every particle younger than the scene's start.
            Parent::Layer(Layer { kind: LayerKind::Instancer(n), .. }) if matches!(n.layout, crate::document::Layout::Emitter(_)) => {
                Ok(if end { f64::INFINITY } else { 0.0 })
            }
            Parent::Layer(l) => self.window(&l.id.clone(), end),
        }
    }

    fn window(&mut self, id: &str, end: bool) -> Result<f64> {
        let key = (id.to_string(), end);
        if let Some(t) = self.memo.get(&key) {
            return Ok(*t);
        }
        if !self.visiting.insert(key.clone()) {
            crate::bail!("circular time reference through #{id}");
        }
        let result = match self.elems.get(id) {
            None => Err(crate::Error(format!("no layer or scene with id '{id}'"))),
            Some(Elem::Scene(i)) => {
                let i = *i;
                self.scene_time(i, end)
            }
            Some(Elem::Layer { layer, parent }) => {
                let (layer, parent) = (*layer, *parent);
                let time = &layer.common.time;
                if !end {
                    match &time.start {
                        Some(r) => self.resolve(r),
                        None => self.parent_time(parent, false),
                    }
                } else if let Some(r) = &time.end {
                    self.resolve(r)
                } else if let Some(d) = time.duration {
                    let start = self.window(id, false)?;
                    Ok(start + d.seconds(&self.base)?)
                } else {
                    self.parent_time(parent, true)
                }
            }
        };
        self.visiting.remove(&key);
        let t = result?;
        self.memo.insert(key, t);
        Ok(t)
    }
}

impl ElementTimes for Windows<'_> {
    fn element_time(&mut self, id: &str, edge: Edge) -> Result<f64> {
        self.window(id, edge == Edge::End)
    }
}

// --------------------------------------------------------------- compile

struct Compiler<'a> {
    windows: Windows<'a>,
    /// Slang functions the project's properties use (linked at the end).
    slang: crate::slang::Linker,
    /// Slang surface functions the project's materials use.
    surfaces: crate::surface::Surfaces,
    /// Shader layers' functions, by function and argument components.
    programs: HashMap<(String, Vec<(String, usize)>), Arc<crate::slang_layer::Program>>,
    /// Slang meshes' GPU kernels, by function, param names and outputs
    /// (None: the GPU cannot take that one).
    mesh_kernels: HashMap<(String, Vec<String>, crate::slang_mesh::Outputs), Option<Arc<crate::slang_mesh::Kernel>>>,
    errors: Vec<String>,
    syncs: Vec<SyncRecord>,
    events: Vec<VisualEvent>,
    /// The bake of the scene being compiled.
    bake: Option<Arc<crate::sim::Bake>>,
}

impl<'a> Compiler<'a> {
    fn prop<T: Animatable>(&mut self, p: &Property<T>, element: &str, what: &str, origin: f64, step: Option<Step>, shift: f64) -> Prop<T> {
        let markers = &self.windows.project.markers;
        let base = self.windows.base;
        let mut ctx = Ctx { markers, base, elements: &mut self.windows, origin, slang: &self.slang };
        match compile_prop(p, &mut ctx) {
            Ok(prop) => {
                for seg in &prop.segments {
                    if let Some(SyncPoint { reference, anchor, requested, start, dur }) = &seg.sync {
                        self.syncs.push(SyncRecord {
                            element: element.into(),
                            what: what.into(),
                            reference: reference.clone(),
                            anchor: *anchor,
                            requested: requested - shift,
                            kind: SyncKind::Move { curve: seg.curve.clone(), start: *start, dur: *dur, step: prop.step.or(step), shift },
                        });
                    }
                }
                let frame = 1.0 / base.fps.as_f64();
                for seg in &prop.segments {
                    if seg.from == seg.to {
                        continue;
                    }
                    let jump = seg.curve == Curve::Hold || seg.dur < 1.5 * frame;
                    self.events.push(VisualEvent {
                        element: element.into(),
                        what: what.into(),
                        kind: if jump { EventKind::Jump } else { EventKind::Land },
                        t: seg.end() - shift,
                        reference: seg.sync.as_ref().map(|s| s.reference.clone()),
                    });
                }
                prop
            }
            Err(e) => {
                self.errors.push(format!("{element}.{what}: {e}"));
                Prop::constant(p.initial())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn post(&mut self, kind: PostKind, v: &[&Property<f64>], colors: &[&Property<Color>], id: &str, what: &dyn Fn(&str) -> String, start: f64, step: Option<Step>, shift: f64) -> CEffect {
        let v = v.iter().enumerate().map(|(i, p)| self.prop(p, id, &what(&format!("v{i}")), start, step, shift)).collect();
        let colors = colors.iter().enumerate().map(|(i, p)| self.prop(p, id, &what(&format!("color{i}")), start, step, shift)).collect();
        CEffect::Post(CPost { kind, v, colors, stops: None, path: None, seed: 0 })
    }

    fn time(&mut self, r: &TimeRef, element: &str, what: &str) -> Option<f64> {
        match self.windows.resolve(r) {
            Ok(t) => Some(t),
            Err(e) => {
                self.errors.push(format!("{element}.{what}: {e}"));
                None
            }
        }
    }

    fn seconds(&mut self, d: Duration, element: &str, what: &str) -> f64 {
        match d.seconds(&self.windows.base) {
            Ok(s) => s,
            Err(e) => {
                self.errors.push(format!("{element}.{what}: {e}"));
                0.0
            }
        }
    }

    fn layers(&mut self, layers: &[Layer], inherited: Option<Step>, shift: f64) -> Vec<CLayer> {
        let ids: HashMap<&str, usize> = layers.iter().enumerate().map(|(i, l)| (l.id.as_str(), i)).collect();
        let mut out = Vec::with_capacity(layers.len());
        for layer in layers {
            out.push(self.layer(layer, inherited, shift, &ids));
        }
        let sources: Vec<usize> = out.iter().filter_map(|l| l.matte.map(|m| m.0)).collect();
        for i in sources {
            out[i].is_matte = true;
        }
        // Reject parent cycles.
        for i in 0..out.len() {
            let mut seen = HashSet::new();
            let mut cur = Some(i);
            while let Some(c) = cur {
                if !seen.insert(c) {
                    self.errors.push(format!("{}: parent chain forms a cycle", out[i].id));
                    out[i].parent = None;
                    break;
                }
                cur = out[c].parent;
            }
        }
        // A follower needs a path target whose placement does not depend
        // on the follower itself (through parents and follows).
        for i in 0..out.len() {
            let Some(target) = out[i].follow.as_ref().map(|f| f.target) else { continue };
            let is_path = matches!(&out[target].kind, CKind::Shape(s) if s.path.is_some());
            let error = if !is_path {
                Some(format!("{}.follow: '{}' is not a path layer (shape \"path\" with \"d\")", out[i].id, out[target].id))
            } else if depends_on(&out, target, i) {
                Some(format!("{}.follow: '{}' depends on '{}' through parent or follow (a cycle)", out[i].id, out[target].id, out[i].id))
            } else {
                None
            };
            if let Some(e) = error {
                self.errors.push(e);
                out[i].follow = None;
            }
        }
        // Instancers laid out along a path need a path layer.
        for i in 0..out.len() {
            let CKind::Instancer(n) = &out[i].kind else { continue };
            let Some(target) = n.path_target() else { continue };
            if !matches!(&out[target].kind, CKind::Shape(s) if s.path.is_some()) {
                self.errors.push(format!("{}.layout.layer: '{}' is not a path layer (shape \"path\" with \"d\")", out[i].id, out[target].id));
                if let CKind::Instancer(n) = &mut out[i].kind {
                    n.clear_path_target();
                }
            }
        }
        out
    }

    fn layer(&mut self, layer: &Layer, inherited: Option<Step>, shift: f64, siblings: &HashMap<&str, usize>) -> CLayer {
        let id = layer.id.as_str();
        let c = &layer.common;
        let start = self.windows.window(id, false).unwrap_or_else(|e| {
            self.errors.push(format!("{id}.time.start: {e}"));
            0.0
        });
        let end = self.windows.window(id, true).unwrap_or_else(|e| {
            self.errors.push(format!("{id}.time.end: {e}"));
            f64::INFINITY
        });
        if start.is_finite() {
            let reference = c.time.start.as_ref().filter(|r| r.is_marker()).map(|r| r.text());
            self.events.push(VisualEvent { element: id.into(), what: "appear".into(), kind: EventKind::Appear, t: start - shift, reference });
        }
        if let Some(r) = &c.time.start {
            if r.is_marker() {
                self.syncs.push(SyncRecord {
                    element: id.into(),
                    what: "time.start".into(),
                    reference: r.text(),
                    anchor: Anchor::Start,
                    requested: start - shift,
                    kind: SyncKind::Edge,
                });
            }
        }
        let step = match c.time.step_fps {
            Some(fps) => Some(Step { fps, phase: c.time.step_phase.unwrap_or(0.0) }),
            None => inherited,
        };
        let offset = c.time.offset.map(|d| self.seconds(d, id, "time.offset")).unwrap_or(0.0);
        let t = &c.transform;
        let position = self.prop(&t.position, id, "transform.position", start, step, shift);
        let anchor = self.prop(&t.anchor, id, "transform.anchor", start, step, shift);
        let scale = self.prop(&t.scale, id, "transform.scale", start, step, shift);
        let rotation = self.prop(&t.rotation, id, "transform.rotation", start, step, shift);
        let opacity = self.prop(&t.opacity, id, "transform.opacity", start, step, shift);
        let z = self.prop(&t.z, id, "transform.z", start, step, shift);
        let rotation_x = self.prop(&t.rotation_x, id, "transform.rotation_x", start, step, shift);
        let rotation_y = self.prop(&t.rotation_y, id, "transform.rotation_y", start, step, shift);
        let scale_z = t.scale_z.as_ref().map(|p| self.prop(p, id, "transform.scale_z", start, step, shift));
        let mut effects = Vec::new();
        for (i, e) in c.effects.iter().enumerate() {
            let what = |f: &str| format!("effects.{i}.{f}");
            effects.push(match e {
                Effect::Blur { radius, repeat_edges } => CEffect::Blur(self.prop(radius, id, &what("radius"), start, step, shift), *repeat_edges),
                Effect::Shadow { color, offset, radius } => CEffect::Shadow {
                    color: self.prop(color, id, &what("color"), start, step, shift),
                    offset: self.prop(offset, id, &what("offset"), start, step, shift),
                    radius: self.prop(radius, id, &what("radius"), start, step, shift),
                },
                Effect::Exposure { stops } => self.post(PostKind::Exposure, &[stops], &[], id, &what, start, step, shift),
                Effect::BrightnessContrast { brightness, contrast } => self.post(PostKind::BrightnessContrast, &[brightness, contrast], &[], id, &what, start, step, shift),
                Effect::Levels { in_black, in_white, gamma, out_black, out_white } => {
                    self.post(PostKind::Levels, &[in_black, in_white, gamma, out_black, out_white], &[], id, &what, start, step, shift)
                }
                Effect::HueSaturation { hue, saturation, lightness } => self.post(PostKind::HueSaturation, &[hue, saturation, lightness], &[], id, &what, start, step, shift),
                Effect::Tint { black, white, amount } => self.post(PostKind::Tint, &[amount], &[black, white], id, &what, start, step, shift),
                Effect::GradientMap { stops, amount } => {
                    let mut e = self.post(PostKind::GradientMap, &[amount], &[], id, &what, start, step, shift);
                    if let CEffect::Post(p) = &mut e {
                        let mut s = stops.clone();
                        s.sort_by(|a, b| a.0.total_cmp(&b.0));
                        if s.is_empty() {
                            self.errors.push(format!("{id}.{}: gradient_map needs stops", what("stops")));
                            s.push((0.0, Color::BLACK));
                        }
                        p.stops = Some(Arc::new(s));
                    }
                    e
                }
                Effect::Invert { amount } => self.post(PostKind::Invert, &[amount], &[], id, &what, start, step, shift),
                Effect::Fill { color, amount } => self.post(PostKind::Fill, &[amount], &[color], id, &what, start, step, shift),
                Effect::Lut { path, amount } => {
                    let mut e = self.post(PostKind::Lut, &[amount], &[], id, &what, start, step, shift);
                    if let CEffect::Post(p) = &mut e {
                        p.path = Some(path.as_str().into());
                    }
                    e
                }
                Effect::Displace { amount, scale, speed, seed } => {
                    let mut e = self.post(PostKind::Displace, &[amount, scale, speed], &[], id, &what, start, step, shift);
                    if let CEffect::Post(p) = &mut e {
                        p.seed = *seed;
                    }
                    e
                }
                Effect::DirectionalBlur { angle, length } => self.post(PostKind::DirectionalBlur, &[angle, length], &[], id, &what, start, step, shift),
                Effect::RgbSplit { amount, angle } => self.post(PostKind::RgbSplit, &[amount, angle], &[], id, &what, start, step, shift),
                Effect::Sharpen { radius, amount } => self.post(PostKind::Sharpen, &[radius, amount], &[], id, &what, start, step, shift),
                Effect::ChromaBlur { radius, offset, angle } => self.post(PostKind::ChromaBlur, &[radius, offset, angle], &[], id, &what, start, step, shift),
                Effect::Mottle { amount, scale, speed, seed } => {
                    let mut e = self.post(PostKind::Mottle, &[amount, scale, speed], &[], id, &what, start, step, shift);
                    if let CEffect::Post(p) = &mut e {
                        p.seed = *seed;
                    }
                    e
                }
                Effect::Rim { color, width, angle, intensity } => self.post(PostKind::Rim, &[width, angle, intensity], &[color], id, &what, start, step, shift),
                Effect::Vignette { amount, softness } => self.post(PostKind::Vignette, &[amount, softness], &[], id, &what, start, step, shift),
                Effect::Grain { amount, size, seed } => {
                    let mut e = self.post(PostKind::Grain, &[amount, size], &[], id, &what, start, step, shift);
                    if let CEffect::Post(p) = &mut e {
                        p.seed = *seed;
                    }
                    e
                }
                Effect::Glow { color, radius, intensity } => CEffect::Glow {
                    color: self.prop(color, id, &what("color"), start, step, shift),
                    radius: self.prop(radius, id, &what("radius"), start, step, shift),
                    intensity: self.prop(intensity, id, &what("intensity"), start, step, shift),
                },
            });
        }
        let matte = c.matte.as_ref().and_then(|m| match siblings.get(m.layer.as_str()) {
            Some(i) if m.layer != id => Some((*i, m.mode)),
            _ => {
                self.errors.push(format!("{id}.matte: no sibling layer '{}'", m.layer));
                None
            }
        });
        let mut parent = c.parent.as_ref().and_then(|p| match siblings.get(p.as_str()) {
            Some(i) => Some(*i),
            None => {
                self.errors.push(format!("{id}.parent: no sibling layer '{p}'"));
                None
            }
        });
        let follow = c.follow.as_ref().and_then(|f| match siblings.get(f.layer.as_str()) {
            Some(&target) if f.layer != id => {
                if parent.take().is_some() {
                    self.errors.push(format!("{id}: follow places the layer, so it can't also have a parent"));
                }
                Some(CFollow {
                    target,
                    at: match &f.at {
                        FollowAt::Head => CFollowAt::Head,
                        FollowAt::Tail => CFollowAt::Tail,
                        FollowAt::Fraction(p) => CFollowAt::Fraction(self.prop(p, id, "follow.at", start, step, shift)),
                    },
                    rotate: f.rotate,
                    offset: self.prop(&f.offset, id, "follow.offset", start, step, shift),
                })
            }
            _ => {
                self.errors.push(format!("{id}.follow: no sibling layer '{}'", f.layer));
                None
            }
        });
        let kind = match &layer.kind {
            LayerKind::Shape(s) => {
                let fill = s.fill.as_ref().map(|f| match f {
                    Paint::Solid(p) => CPaint::Solid(self.prop(p, id, "fill", start, step, shift)),
                    Paint::Gradient(g) => CPaint::Gradient(Arc::new(g.clone())),
                });
                let stroke = s.stroke.as_ref().map(|st| {
                    (
                        self.prop(&st.color, id, "stroke.color", start, step, shift),
                        self.prop(&st.width, id, "stroke.width", start, step, shift),
                    )
                });
                CKind::Shape(CShape {
                    shape: s.shape,
                    size: self.prop(&s.size, id, "size", start, step, shift),
                    radius: self.prop(&s.radius, id, "radius", start, step, shift),
                    thickness: self.prop(&s.thickness, id, "thickness", start, step, shift),
                    sides: s.sides.clamp(3, 64),
                    inner: self.prop(&s.inner, id, "inner", start, step, shift),
                    angles: self.prop(&s.angles, id, "angles", start, step, shift),
                    trim: self.prop(&s.trim, id, "trim", start, step, shift),
                    fill,
                    stroke,
                    stroke_style: s.stroke.as_ref().and_then(|st| st.style()).map(|mut style| {
                        if let Some(Property::Constant(v)) = s.stroke.as_ref().map(|st| &st.dash_offset) {
                            style.dash_offset = *v;
                        }
                        Arc::new(style)
                    }),
                    dash_offset: s.stroke.as_ref().filter(|st| st.dash_offset.is_animated()).map(|st| self.prop(&st.dash_offset, id, "stroke.dash_offset", start, step, shift)),
                    stroke_gradient: s.stroke.as_ref().and_then(|st| st.gradient.as_ref()).and_then(|g| {
                        if g.stops.is_empty() {
                            self.errors.push(format!("{id}.stroke.gradient: needs at least one stop"));
                            return None;
                        }
                        let mut stops = g.stops.clone();
                        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                        Some(Arc::new(stops))
                    }),
                    field: (s.shape == ShapeKind::Field).then(|| {
                        if s.points.is_empty() {
                            self.errors.push(format!("{id}: shape \"field\" needs \"points\""));
                        }
                        CField {
                            points: s
                                .points
                                .iter()
                                .enumerate()
                                .map(|(i, p)| {
                                    let what = |f: &str| format!("points[{i}].{f}");
                                    (
                                        self.prop(&p.position, id, &what("position"), start, step, shift),
                                        self.prop(&p.color, id, &what("color"), start, step, shift),
                                        self.prop(&p.radius, id, &what("radius"), start, step, shift),
                                    )
                                })
                                .collect(),
                            softness: self.prop(&s.softness, id, "softness", start, step, shift),
                            warp: self.prop(&s.warp, id, "warp", start, step, shift),
                            warp_scale: self.prop(&s.warp_scale, id, "warp_scale", start, step, shift),
                        }
                    }),
                    rough: s.rough,
                    texture: s.texture.clone(),
                    path: match (s.shape, &s.d) {
                        (ShapeKind::Path, Some(PathData::Static(v))) => Some((vec![v.svg().into()], Prop::constant(0.0))),
                        (ShapeKind::Path, Some(PathData::Keys(keys))) => {
                            // Key i's value is path i; the morph index animates
                            // with the usual eases, anchors and leads.
                            let paths: Vec<Arc<str>> = keys.iter().map(|k| k.v.svg().into()).collect();
                            let index = Property::Animated(crate::property::Animated {
                                keys: keys
                                    .iter()
                                    .enumerate()
                                    .map(|(i, k)| crate::property::Key {
                                        at: k.at.clone(),
                                        v: i as f64,
                                        from: None,
                                        ease: k.ease.clone(),
                                        anchor: k.anchor,
                                        lead: k.lead,
                                        dur: k.dur,
                                        space: None,
                                    })
                                    .collect(),
                                add: Vec::new(),
                                step_fps: None,
                                base: None,
                            });
                            Some((paths, self.prop(&index, id, "d", start, step, shift)))
                        }
                        (ShapeKind::Path, None) => {
                            self.errors.push(format!("{id}: shape \"path\" needs \"d\" (SVG path data)"));
                            None
                        }
                        _ => None,
                    },
                })
            }
            LayerKind::Text(tx) => CKind::Text(self.text(tx, id, start, step, shift)),
            LayerKind::Image(img) => CKind::Image {
                src: img.src.as_str().into(),
                size: img.size.as_ref().map(|s| self.prop(s, id, "size", start, step, shift)),
            },
            LayerKind::Video(v) => CKind::Video(CVideo {
                src: v.src.as_str().into(),
                size: v.size.as_ref().map(|s| self.prop(s, id, "size", start, step, shift)),
                trim: v.trim,
                speed: if v.speed.is_finite() && v.speed != 0.0 { v.speed } else { 1.0 },
                looped: v.looped,
                remap: v.time_remap.as_ref().map(|r| self.prop(r, id, "time_remap", start, step, shift)),
                fps: v.fps.unwrap_or(self.windows.base.fps).as_f64(),
                gain_db: v.volume_db,
                mute: v.mute,
            }),
            LayerKind::Comp(comp) => CKind::Comp(self.layers(&comp.layers, step, shift - offset)),
            LayerKind::Instancer(n) => CKind::Instancer(Box::new(self.instancer(n, id, start, step, shift, siblings))),
            LayerKind::Mesh(m) => CKind::Mesh(Box::new(self.mesh(m, id, start, step, shift))),
            LayerKind::Shader(s) => CKind::Shader(self.shader(s, id, start, step, shift)),
            // Expanded before compiling (`components::expand_project`).
            LayerKind::Component(_) => CKind::Comp(Vec::new()),
        };
        // Meshes are always placed in 3D.
        let screen = c.space == crate::document::LayerSpace::Screen;
        let three_d = !screen && (c.three_d || matches!(kind, CKind::Mesh(_)));
        CLayer {
            id: id.into(),
            start,
            end,
            step,
            offset,
            position,
            anchor,
            scale,
            rotation,
            opacity,
            z,
            rotation_x,
            rotation_y,
            scale_z,
            three_d,
            screen,
            blend: c.blend,
            effects,
            matte,
            is_matte: false,
            parent,
            follow,
            hidden: c.hidden,
            cached: matches!(&layer.kind, LayerKind::Comp(c) if c.cache),
            cache_guard: Default::default(),
            kind,
            body: self.body(c, id, shift),
            herd: None,
            rope: None,
        }
    }

    fn shader(&mut self, s: &ShaderLayer, id: &str, start: f64, step: Option<Step>, shift: f64) -> CShader {
        let settings = &self.windows.project.settings;
        let frame = Vec2::new(settings.width as f64, settings.height as f64);
        let size = match &s.size {
            Some(p) => self.prop(p, id, "size", start, step, shift),
            None => Prop::constant(frame),
        };
        let mut params = Vec::new();
        for (name, p) in &s.params {
            let what = format!("params.{name}");
            params.push(match p {
                ShaderParam::Float(p) => CParam::Float(self.prop(p, id, &what, start, step, shift)),
                ShaderParam::Float2(p) => CParam::Float2(self.prop(p, id, &what, start, step, shift)),
                ShaderParam::Float3(p) => CParam::Float3(self.prop(p, id, &what, start, step, shift)),
                ShaderParam::Float4(p) => CParam::Float4(self.prop(p, id, &what, start, step, shift)),
            });
        }
        let passed: Vec<(String, usize)> = s.params.iter().map(|(name, p)| (name.clone(), p.components())).collect();
        let key = (s.function.clone(), passed);
        let program = match self.programs.get(&key) {
            Some(p) => p.clone(),
            None => {
                let (program, check) = crate::slang_layer::Program::new(&self.slang, &self.windows.project.shaders, &key.0, &key.1);
                if let Err(e) = check {
                    self.errors.push(format!("{id}: {e}"));
                }
                let program = Arc::new(program);
                self.programs.insert(key, program.clone());
                program
            }
        };
        CShader { program, size, params }
    }

    fn text(&mut self, tx: &TextLayer, id: &str, start: f64, step: Option<Step>, shift: f64) -> CText {
        // Units per character: glyphs skip whitespace; words split on
        // whitespace; lines on newlines.
        let mut units = Vec::new();
        let (mut g, mut w, mut l) = (0u32, 0u32, 0u32);
        let mut in_word = false;
        for ch in tx.text.chars() {
            if ch == '\n' {
                if in_word {
                    w += 1;
                }
                in_word = false;
                units.push([u32::MAX, u32::MAX, l]);
                l += 1;
                continue;
            }
            if ch.is_whitespace() {
                if in_word {
                    w += 1;
                }
                in_word = false;
                units.push([u32::MAX, u32::MAX, l]);
                continue;
            }
            in_word = true;
            units.push([g, w, l]);
            g += 1;
        }
        let counts = [g as usize, (w + in_word as u32) as usize, (l + 1) as usize];
        let mut animators = Vec::new();
        let mut pivot_unit = 0usize;
        for (i, a) in tx.animators.iter().enumerate() {
            let what = format!("animators.{i}");
            let unit = a.unit as usize;
            pivot_unit = pivot_unit.max(unit);
            let n = counts[unit];
            let ease_curve = match Curve::compile(&a.ease, &self.windows.base) {
                Ok(c) => c,
                Err(e) => {
                    self.errors.push(format!("{id}.{what}.ease: {e}"));
                    Curve::Linear
                }
            };
            let dur = match a.dur {
                Some(d) => self.seconds(d, id, &what),
                None => a.ease.natural_duration(self.windows.base.fps),
            };
            let stagger = self.seconds(a.stagger, id, &format!("{what}.stagger"));
            let lead = a.lead.map(|Lead(d)| self.seconds(d, id, &format!("{what}.lead"))).unwrap_or(0.0);
            let Some(at) = self.time(&a.at, id, &format!("{what}.at")) else { continue };
            let requested = at + lead;
            let first = requested - ease_curve.anchor_time(a.anchor, dur);
            let (lo, hi) = match a.range {
                Some([lo, hi]) => (lo.max(1) - 1, hi.min(n)),
                None => (0, n),
            };
            let span = hi.saturating_sub(lo);
            let (index_order, spatial) = match a.order {
                UnitOrder::Index(o) => (o, None),
                UnitOrder::Spatial(s) => {
                    if s.axis.is_some() && s.radial.is_some() {
                        self.errors.push(format!("{id}.{what}.order: give either axis or radial, not both"));
                    }
                    if !(s.feather >= 0.0) {
                        self.errors.push(format!("{id}.{what}.order.feather: must be ≥ 0"));
                    }
                    (Order::Forward, Some(SpatialOrder { feather: s.feather.max(0.0), ..s }))
                }
            };
            let order: Vec<f64> = (0..n)
                .map(|u| {
                    if u < lo || u >= hi {
                        return 0.0;
                    }
                    let k = (u - lo) as f64;
                    let last = span.saturating_sub(1) as f64;
                    match index_order {
                        Order::Forward => k,
                        Order::Reverse => last - k,
                        Order::Center => (k - last / 2.0).abs().floor(),
                        Order::Edges => (last / 2.0).floor() - (k - last / 2.0).abs().floor(),
                        Order::Random => 0.0,
                    }
                })
                .collect();
            let ranks = if index_order == Order::Random {
                let mut idx: Vec<usize> = (lo..hi).collect();
                let mut state = (a.seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
                for i in (1..idx.len()).rev() {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    idx.swap(i, (state % (i as u64 + 1)) as usize);
                }
                let mut ranks = vec![0.0; n];
                for (rank, u) in idx.into_iter().enumerate() {
                    ranks[u] = rank as f64;
                }
                ranks
            } else {
                order
            };
            let state = |s: &UnitState| {
                [s.x.unwrap_or(0.0), s.y.unwrap_or(0.0), s.scale.unwrap_or(1.0), s.rotation.unwrap_or(0.0), s.opacity.unwrap_or(1.0)]
            };
            if a.at.is_marker() || matches!(a.at, TimeRef::Expr(_)) {
                self.syncs.push(SyncRecord {
                    element: id.into(),
                    what,
                    reference: a.at.text(),
                    anchor: a.anchor,
                    requested: requested - shift,
                    kind: SyncKind::Move { curve: ease_curve.clone(), start: first, dur, step, shift },
                });
            }
            animators.push(CAnim {
                unit,
                spatial,
                ranks,
                start: first,
                stagger,
                dur,
                curve: ease_curve,
                from: state(&a.from),
                to: state(&a.to),
                colors: (a.from.color.is_some() || a.to.color.is_some()).then_some((a.from.color, a.to.color)),
                range: (lo, hi),
            });
        }
        let pivots: Arc<[u32]> = units.iter().map(|u| u[pivot_unit]).collect();
        CText {
            text: tx.text.as_str().into(),
            font: tx.font.as_str().into(),
            size: self.prop(&tx.size, id, "size", start, step, shift),
            color: self.prop(&tx.color, id, "color", start, step, shift),
            tracking: self.prop(&tx.tracking, id, "tracking", start, step, shift),
            line_height: tx.line_height,
            align: tx.align,
            weight: self.prop(&tx.weight, id, "weight", start, step, shift),
            stroke: tx.stroke.as_ref().map(|s| {
                (
                    self.prop(&s.color, id, "stroke.color", start, step, shift),
                    self.prop(&s.width, id, "stroke.width", start, step, shift),
                    s.align,
                )
            }),
            edge: tx.edge.as_ref().map(|e| {
                (
                    self.prop(&e.color, id, "edge.color", start, step, shift),
                    self.prop(&e.width, id, "edge.width", start, step, shift),
                    self.prop(&e.angle, id, "edge.angle", start, step, shift),
                )
            }),
            animators,
            units: units.into(),
            pivots,
        }
    }
}

impl Compiler<'_> {
    /// One scene, compiled. Besides the scene itself it reads only the
    /// windows (other elements' starts and ends) and what the project
    /// holds for every scene (settings, bakes).
    fn scene(&mut self, project: &Project, scene: &Scene) -> CScene {
        let id = scene.id.as_str();
        if !valid_id(id) {
            self.errors.push(format!("bad scene id '{id}'"));
        }
        let start = self.windows.window(id, false).unwrap_or_else(|e| {
            self.errors.push(format!("{id}.start: {e}"));
            0.0
        });
        let end = self.windows.window(id, true).unwrap_or_else(|e| {
            self.errors.push(format!("{id}.end: {e}"));
            start
        });
        if end <= start {
            self.errors.push(format!("{id}: scene ends ({end:.3}s) before it starts ({start:.3}s)"));
        }
        let reference = scene.start.is_marker().then(|| scene.start.text());
        self.events.push(VisualEvent { element: id.into(), what: "cut".into(), kind: EventKind::Cut, t: start, reference });
        if scene.start.is_marker() {
            self.syncs.push(SyncRecord {
                element: id.into(),
                what: "cut".into(),
                reference: scene.start.text(),
                anchor: Anchor::Start,
                requested: start,
                kind: SyncKind::Edge,
            });
        }
        let pre_roll = scene.pre_roll.map(|d| self.seconds(d, id, "pre_roll")).unwrap_or(0.0);
        let step = scene.step_fps.map(|fps| Step { fps, phase: 0.0 });
        // Content time = timeline time + pre_roll.
        let camera_position = scene.camera.position.as_ref().map(|p| self.prop(p, id, "camera.position", start, None, pre_roll));
        let camera_zoom = self.prop(&scene.camera.zoom, id, "camera.zoom", start, None, pre_roll);
        let camera_rotation = self.prop(&scene.camera.rotation, id, "camera.rotation", start, None, pre_roll);
        let camera_fov = self.prop(&scene.camera.fov, id, "camera.fov", start, None, pre_roll);
        let camera_orbit = self.prop(&scene.camera.orbit, id, "camera.orbit", start, None, pre_roll);
        let camera_dolly = self.prop(&scene.camera.dolly, id, "camera.dolly", start, None, pre_roll);
        let camera_shift = self.prop(&scene.camera.shift, id, "camera.shift", start, None, pre_roll);
        let camera_aperture = self.prop(&scene.camera.aperture, id, "camera.aperture", start, None, pre_roll);
        let background = match &scene.background {
            Some(b) => self.prop(b, id, "background", start, None, pre_roll),
            None => Prop::constant(project.settings.background),
        };
        let camera_focus = match &scene.camera.focus {
            None => None,
            Some(Focus::Depth(p)) => Some(CFocus::Depth(self.prop(p, id, "camera.focus", start, None, pre_roll))),
            Some(Focus::Layer(layer)) => match scene.layers.iter().position(|l| l.id == *layer) {
                Some(i) => Some(CFocus::Layer(i)),
                None => {
                    self.errors.push(format!("{id}.camera.focus: no top-level layer '{layer}' in the scene"));
                    None
                }
            },
        };
        self.bake = project.bakes.get(id).cloned();
        let layers = self.layers(&scene.layers, step, pre_roll);
        let sim = self.simulation(scene, start, end, pre_roll);
        let mut layers = layers;
        crowd::bind_herds(&mut layers, &sim, pre_roll);
        sim::bind_ropes(&mut layers, &sim, pre_roll);
        let skinned = sim::check_skins(&layers, &mut self.errors);
        let lighting = self.lighting(scene, pre_roll, start);
        let bloom = scene.look.as_ref().or(project.settings.look.as_ref()).and_then(|l| l.bloom.as_ref()).map(|b| {
            (self.prop(&b.threshold, id, "look.bloom.threshold", start, None, pre_roll), self.prop(&b.radius, id, "look.bloom.radius", start, None, pre_roll), self.prop(&b.intensity, id, "look.bloom.intensity", start, None, pre_roll))
        });
        let transition = scene.transition.as_ref().map(|t| CTransition {
            kind: t.kind,
            dur: t.dur.seconds(&self.windows.base).unwrap_or(0.0).max(0.0),
            curve: Curve::compile(&t.ease, &self.windows.base).unwrap_or(Curve::Linear),
            direction: t.direction,
        });
        CScene {
            id: id.into(),
            start,
            end,
            pre_roll,
            background,
            motion_blur: scene.motion_blur.or(project.settings.motion_blur),
            camera_position,
            camera_zoom,
            camera_rotation,
            camera_fov,
            camera_orbit,
            camera_dolly,
            camera_shift,
            camera_focus,
            camera_aperture,
            lighting,
            bloom,
            transition,
            layers,
            sim,
            skinned,
        }
    }
}

impl Compiled {
    pub fn new(project: &Project) -> Compiled {
        // Components become comps of their generated layers first, so every
        // child is an ordinary layer from here on.
        let mut expand_errors = Vec::new();
        let expanded = crate::components::expand_project(project, &mut expand_errors);
        let project = expanded.as_ref().unwrap_or(project);
        let mut base = TimeBase::new(project.settings.fps);
        base.beat = project.markers.get("beat").and_then(|t| t.median_interval());
        base.bar = project.markers.get("bar").and_then(|t| t.median_interval());
        let mut errors = expand_errors;
        if project.settings.width == 0 || project.settings.height == 0 || project.settings.width > 8192 || project.settings.height > 8192 {
            errors.push("settings: width and height must be 1..8192".into());
        }
        if !(project.settings.duration > 0.0) {
            errors.push("settings.duration must be positive".into());
        }
        let windows = Windows::new(project, base, &mut errors);
        let mut c = Compiler { windows, slang: Default::default(), surfaces: Default::default(), programs: HashMap::new(), mesh_kernels: HashMap::new(), errors, syncs: Vec::new(), events: Vec::new(), bake: None };
        let mut scenes = Vec::new();
        // What each scene added to the errors, syncs and events: kept so
        // one scene can be compiled again by itself (`with_layer_changed`).
        let head = c.errors.len();
        let mut parts = Vec::new();
        for scene in &project.scenes {
            let (e, s, v) = (c.errors.len(), c.syncs.len(), c.events.len());
            scenes.push(Arc::new(c.scene(project, scene)));
            parts.push(Arc::new(ScenePart { errors: c.errors[e..].to_vec(), syncs: c.syncs[s..].to_vec(), events: c.events[v..].to_vec() }));
        }
        // The Slang functions the properties asked for, built into one
        // library they read from (an error, never a silent zero).
        if !c.slang.is_empty() {
            // The project's modules plus the built-in `lahza` module.
            let modules = crate::surface::modules(&project.shaders);
            match c.slang.link(&modules) {
                Ok(_) => {
                    // Materials' functions reach the GPU through the program.
                    if !c.surfaces.is_empty() {
                        if let Err(e) = c.surfaces.finish(&project.shaders) {
                            c.errors.push(e);
                        }
                    }
                    // Shader layers' GPU kernels: the same sources, so they
                    // build once the CPU library did.
                    let mut programs: Vec<_> = c.programs.values().collect();
                    programs.sort_by(|a, b| a.function.cmp(&b.function));
                    for p in programs {
                        if let Err(e) = p.build_gpu(&modules) {
                            c.errors.push(format!("shader '{}' (GPU): {e}", p.function));
                        }
                    }
                    // Slang meshes' GPU kernels, likewise. One that does
                    // not build is no error: the CPU generates that mesh,
                    // as it does for the CPU renderer and the path tracer.
                    // (The kernel keeps why, for the renderer's warning.)
                    for k in c.mesh_kernels.values().flatten() {
                        k.build_gpu(&modules);
                    }
                }
                // An error in Lahza's generated callers: arguments that do
                // not fit the function.
                Err(e) if !c.programs.is_empty() && e.contains("lahza_cpu.slang") => {
                    c.errors.push(format!("{e} (in Lahza's callers: a shader layer passes uv, px, t, then its params in name order; compare them with its function's arguments)"))
                }
                Err(e) => c.errors.push(e),
            }
        }
        // Scenes that share nothing but windows: no components (they
        // are expanded project-wide) and no Slang (one library for all).
        let alone = expanded.is_none() && c.slang.is_empty() && c.surfaces.is_empty() && c.programs.is_empty() && c.mesh_kernels.is_empty();
        let Compiler { errors, syncs, mut events, .. } = c;
        let local = alone.then(|| Local { head: errors[..head].to_vec(), parts });
        events.sort_by(|a, b| a.t.total_cmp(&b.t));
        let intents = crate::check::intents(&project.scenes);
        Compiled { settings: project.settings.clone(), base, scenes, syncs, events, errors, intents, local }
    }

    /// `self` compiled again for `project`, which differs from the project
    /// `self` was compiled from only in the fields of layer `layer` (a
    /// drag's tick): only that layer's scene is compiled, the others are
    /// shared. `None` whenever that cannot be shown to equal
    /// `Compiled::new(project)`; the caller then compiles in full.
    ///
    /// A scene's compile reads, outside itself, only other elements'
    /// windows (`Compiler::scene`), so the other scenes stay as they are
    /// when every window in the changed scene is what it was. Returned
    /// only then, and only when nothing is shared across scenes besides:
    /// no components, no Slang, the same settings, time base and
    /// project-wide errors.
    pub fn with_layer_changed(&self, project: &Project, layer: &str) -> Option<Compiled> {
        let local = self.local.as_ref()?;
        // (One scene: compiling it again is compiling everything.)
        if self.scenes.len() < 2 {
            return None;
        }
        fn holds(layers: &[Layer], id: &str) -> bool {
            layers.iter().any(|l| l.id == id || holds(l.children(), id))
        }
        fn components(layers: &[Layer]) -> bool {
            layers.iter().any(|l| matches!(l.kind, LayerKind::Component(_)) || components(l.children()))
        }
        let index = project.scenes.iter().position(|s| holds(&s.layers, layer))?;
        if project.scenes.len() != self.scenes.len() || project.settings != self.settings || components(&project.scenes[index].layers) {
            return None;
        }
        // A scene with a simulation reads its bake, binds its crowds and
        // makes their pictures: not shown to be local, so the whole compile.
        if project.scenes[index].simulation.is_some() {
            return None;
        }
        let mut base = TimeBase::new(project.settings.fps);
        base.beat = project.markers.get("beat").and_then(|t| t.median_interval());
        base.bar = project.markers.get("bar").and_then(|t| t.median_interval());
        if base.beat != self.base.beat || base.bar != self.base.bar {
            return None;
        }
        // The checks every compile makes before its scenes: the same
        // errors as before, or this is not the project it was.
        let mut errors = Vec::new();
        if project.settings.width == 0 || project.settings.height == 0 || project.settings.width > 8192 || project.settings.height > 8192 {
            errors.push("settings: width and height must be 1..8192".into());
        }
        if !(project.settings.duration > 0.0) {
            errors.push("settings.duration must be positive".into());
        }
        let windows = Windows::new(project, base, &mut errors);
        if errors != local.head {
            return None;
        }
        let mut c = Compiler { windows, slang: Default::default(), surfaces: Default::default(), programs: HashMap::new(), mesh_kernels: HashMap::new(), errors: Vec::new(), syncs: Vec::new(), events: Vec::new(), bake: None };
        let scene = c.scene(project, &project.scenes[index]);
        if !(c.slang.is_empty() && c.surfaces.is_empty() && c.programs.is_empty() && c.mesh_kernels.is_empty()) {
            return None;
        }
        // Every window of the scene is what it was: nothing another scene
        // reads of this one moved.
        fn same(a: &[CLayer], b: &[CLayer]) -> bool {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.id == b.id && a.start == b.start && a.end == b.end && same(a.children(), b.children()))
        }
        let was = &self.scenes[index];
        if scene.id != was.id || scene.start != was.start || scene.end != was.end || scene.pre_roll != was.pre_roll || !same(&scene.layers, &was.layers) {
            return None;
        }
        let mut scenes = self.scenes.clone();
        scenes[index] = Arc::new(scene);
        let mut parts = local.parts.clone();
        let Compiler { errors, syncs, events, .. } = c;
        parts[index] = Arc::new(ScenePart { errors, syncs, events });
        // Put together as `new` does: in scene order, the events by time.
        let mut errors = local.head.clone();
        let (mut syncs, mut events) = (Vec::new(), Vec::new());
        for part in &parts {
            errors.extend(part.errors.iter().cloned());
            syncs.extend(part.syncs.iter().cloned());
            events.extend(part.events.iter().cloned());
        }
        events.sort_by(|a, b| a.t.total_cmp(&b.t));
        let intents = crate::check::intents(&project.scenes);
        Some(Compiled { settings: project.settings.clone(), base, scenes, syncs, events, errors, intents, local: Some(Local { head: local.head.clone(), parts }) })
    }

    pub fn fps(&self) -> Fps {
        self.settings.fps
    }

    /// Sound of footage layers (constant speed, not muted, no time remap),
    /// clipped to the scenes that show them.
    pub fn footage_audio(&self) -> Vec<FootageAudio> {
        fn walk(layers: &[CLayer], scene: (f64, f64), shift: f64, out: &mut Vec<FootageAudio>) {
            for l in layers {
                match &l.kind {
                    CKind::Video(v) if !v.mute && v.remap.is_none() && !l.hidden => {
                        // Layer times are content times: timeline = content − shift.
                        let start = (l.start - shift).max(scene.0);
                        let end = (l.end - shift).min(scene.1);
                        if end > start {
                            out.push(FootageAudio {
                                src: v.src.clone(),
                                start,
                                end,
                                trim: v.trim + (start - (l.start - shift)) * v.speed,
                                speed: v.speed,
                                gain_db: v.gain_db,
                            });
                        }
                    }
                    CKind::Comp(children) => walk(children, scene, shift + l.offset, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for s in &self.scenes {
            walk(&s.layers, (s.start, s.end), s.pre_roll, &mut out);
        }
        out
    }

    /// Resolved [start, end) of a scene or layer by id.
    pub fn element_window(&self, id: &str) -> Option<(f64, f64)> {
        fn find(layers: &[CLayer], id: &str) -> Option<(f64, f64)> {
            layers.iter().find_map(|l| if &*l.id == id { Some((l.start, l.end)) } else { find(l.children(), id) })
        }
        self.scenes
            .iter()
            .find_map(|s| if &*s.id == id { Some((s.start, s.end)) } else { find(&s.layers, id) })
    }

    pub fn frame_count(&self) -> u64 {
        self.settings.fps.frame_count(self.settings.duration)
    }

    /// The scene shown at timeline time `t` (the last one that covers it).
    pub fn scene_at(&self, t: f64) -> Option<&CScene> {
        self.scenes.iter().rev().find(|s| s.start <= t + 1e-9 && t < s.end - 1e-9).map(|s| &**s)
    }

    /// Motion-blur settings in effect at `t`.
    pub fn motion_blur_at(&self, t: f64) -> Option<MotionBlur> {
        self.scene_at(t)
            .and_then(|s| s.motion_blur)
            .filter(|m| m.shutter > 0.0 && m.samples > 1)
    }

    /// Everything visible at timeline time `t`, in paint order.
    pub fn frame(&self, t: f64) -> FrameState {
        let mut frame = FrameState {
            t,
            scene: None,
            background: self.settings.background,
            width: self.settings.width,
            height: self.settings.height,
            layers: Vec::new(),
            pictures: Vec::new(),
        };
        // A transition centred on scene j's cut shows j−1 and j together.
        for j in (1..self.scenes.len()).rev() {
            let b = &self.scenes[j];
            let Some(tr) = b.transition.as_ref().filter(|tr| tr.dur > 0.0) else { continue };
            let from = b.start - tr.dur / 2.0;
            if t < from || t >= b.start + tr.dur / 2.0 {
                continue;
            }
            let a = &self.scenes[j - 1];
            let p = tr.curve.progress(t - from, tr.dur);
            // The outgoing scene holds its last moment, the incoming its first.
            let ta = t.min(a.end - 1e-6).max(a.start);
            let tb = t.max(b.start);
            frame.scene = Some(b.id.clone());
            frame.background = a.background.at(ta + a.pre_roll);
            frame.layers = self.transition(a, b, tr, p, ta, tb);
            frame.pictures = PICTURES.with(|p| std::mem::take(&mut *p.borrow_mut()));
            return frame;
        }
        let Some(scene) = self.scene_at(t) else { return frame };
        frame.scene = Some(scene.id.clone());
        frame.background = scene.background.at(t + scene.pre_roll);
        self.scene_layers(scene, t, &mut frame.layers);
        frame.pictures = PICTURES.with(|p| std::mem::take(&mut *p.borrow_mut()));
        frame
    }

    /// The flat camera of the scene showing timeline time `t`: the scene's
    /// id, the scene point at the canvas centre, zoom and roll (degrees).
    pub fn flat_camera(&self, t: f64) -> Option<(Arc<str>, Vec2, f64, f64)> {
        let scene = self.scene_at(t)?;
        let tc = t + scene.pre_roll;
        let (w, h) = (self.settings.width as f64, self.settings.height as f64);
        let center = scene.camera_position.as_ref().map(|p| p.at(tc)).unwrap_or(Vec2::new(w / 2.0, h / 2.0));
        Some((scene.id.clone(), center, scene.camera_zoom.at(tc), scene.camera_rotation.at(tc)))
    }

    fn camera(&self, scene: &CScene, tc: f64) -> Space {
        let (w, h) = (self.settings.width as f64, self.settings.height as f64);
        let zoom = scene.camera_zoom.at(tc);
        let roll = scene.camera_rotation.at(tc);
        let center = scene.camera_position.as_ref().map(|p| p.at(tc)).unwrap_or(Vec2::new(w / 2.0, h / 2.0));
        let flat = Affine::translate(w / 2.0, h / 2.0)
            .then(Affine::scale(zoom, zoom))
            .then(Affine::rotate(-roll))
            .then(Affine::translate(-center.x(), -center.y()));
        let orbit = scene.camera_orbit.at(tc);
        let (fov, dolly) = (scene.camera_fov.at(tc), scene.camera_dolly.at(tc));
        let shift = scene.camera_shift.at(tc);
        let cam = Camera3::new(w, h, (center.x(), center.y()), zoom, roll, fov, (orbit.x(), orbit.y()), dolly).shifted((shift.x(), shift.y()));
        let mut space = Space { world: Mat4::IDENTITY, flat, cam, three_d: false, dof: None, keyed: false, copy: None };
        let aperture = scene.camera_aperture.at(tc);
        if aperture > 0.0 {
            // Depths are view-space z; the point of interest sits at the
            // camera's distance, so a focus depth reads like a layer's z.
            let plane = match &scene.camera_focus {
                None => Some(crate::space::focal(h, fov) - dolly),
                Some(CFocus::Depth(p)) => Some(crate::space::focal(h, fov) - dolly + p.at(tc)),
                Some(CFocus::Layer(i)) => {
                    let mut cache = vec![None; scene.layers.len()];
                    let world = layer_matrix(&scene.layers, *i, tc, None, &space, &mut cache);
                    Some(view_depth(&space, world))
                }
            };
            let max = self.settings.width.max(self.settings.height) as f64 / 8.0;
            space.dof = plane.map(|plane| Dof { plane, per_px: aperture / 100.0, max });
        }
        space
    }

    fn scene_layers(&self, scene: &CScene, t: f64, out: &mut Vec<LayerState>) {
        let tc = t + scene.pre_roll;
        let first = out.len();
        emit(&scene.layers, tc, None, &self.camera(scene, tc), 1.0, out);
        PICTURES.with(|p| p.borrow_mut().extend(crowd::take_pictures(&|| Arc::new(scene.lighting.at(tc)))));
        if has_meshes(&out[first..]) {
            let lighting = Arc::new(scene.lighting.at(tc));
            meshes::light_meshes(&mut out[first..], &lighting);
            if scene.skinned {
                sim::pose_skins(scene, tc, &self.camera(scene, tc), &mut out[first..]);
            }
        }
        // Bloom: the scene's layers as one group that blooms.
        if let Some((threshold, radius, intensity)) = &scene.bloom {
            let (threshold, sigma, intensity) = (threshold.at(tc).clamp(0.0, 0.999), radius.at(tc).max(0.0) / 2.0, intensity.at(tc).max(0.0));
            if sigma > 0.0 && intensity > 0.0 && out.len() > first {
                let layers: Vec<LayerState> = out.drain(first..).collect();
                let mut g = self.scene_group_layers(&format!("{}-bloom", scene.id), layers);
                g.effects.push(EffectState::Bloom { threshold, sigma, intensity });
                out.push(g);
            }
        }
    }

    /// A whole scene as one group with its background, for transitions.
    fn scene_group(&self, scene: &CScene, t: f64, matrix: Affine, opacity: f64) -> LayerState {
        self.scene_group_bg(scene, t, matrix, opacity, 1.0)
    }

    /// `bg` scales the scene's background about the canvas centre, so a
    /// scene drawn smaller than the canvas still fills the frame with its
    /// own background colour.
    fn scene_group_bg(&self, scene: &CScene, t: f64, matrix: Affine, opacity: f64, bg: f64) -> LayerState {
        let matrix = Proj::from(matrix);
        let (w, h) = (self.settings.width as f64, self.settings.height as f64);
        let mut background = canvas_rect(&format!("{}-background", scene.id), (w * bg).ceil(), (h * bg).ceil(), scene.background.at(t + scene.pre_roll));
        background.matrix = Affine::translate(w / 2.0, h / 2.0).into();
        let mut layers = vec![background];
        self.scene_layers(scene, t, &mut layers);
        LayerState { id: scene.id.clone(), matrix, opacity, blend: Blend::Normal, effects: Vec::new(), matte: None, content: Content::Group(layers), view: None }
    }

    fn scene_group_layers(&self, id: &str, layers: Vec<LayerState>) -> LayerState {
        LayerState { id: id.into(), matrix: Proj::from(Affine::IDENTITY), opacity: 1.0, blend: Blend::Normal, effects: Vec::new(), matte: None, content: Content::Group(layers), view: None }
    }

    fn transition(&self, a: &CScene, b: &CScene, tr: &CTransition, p: f64, ta: f64, tb: f64) -> Vec<LayerState> {
        let (w, h) = (self.settings.width as f64, self.settings.height as f64);
        let (dx, dy) = match tr.direction {
            Direction::Left => (-w, 0.0),
            Direction::Right => (w, 0.0),
            Direction::Up => (0.0, -h),
            Direction::Down => (0.0, h),
        };
        // Whole-pixel offsets: the two scenes' edges meet exactly, with no
        // partially covered seam for the background to show through.
        let shift = |k: f64| Affine::translate((dx * k).round(), (dy * k).round());
        // The incoming scene sits exactly one canvas behind the outgoing
        // one (rounding each separately could open a one-pixel gap).
        let behind = |k: f64| Affine::translate((dx * k).round() - dx, (dy * k).round() - dy);
        let about_centre = |k: f64| Affine::translate(w / 2.0, h / 2.0).then(Affine::scale(k, k)).then(Affine::translate(-w / 2.0, -h / 2.0));
        let id = Affine::IDENTITY;
        match tr.kind {
            TransitionKind::Fade => vec![self.scene_group(a, ta, id, 1.0), self.scene_group(b, tb, id, p)],
            TransitionKind::Push => vec![
                self.scene_group(a, ta, shift(p), 1.0),
                self.scene_group(b, tb, behind(p), 1.0),
            ],
            TransitionKind::Slide => vec![
                self.scene_group(a, ta, id, 1.0),
                self.scene_group(b, tb, shift(p - 1.0), 1.0),
            ],
            TransitionKind::Zoom => {
                // The incoming scene grows from half size; its background
                // is drawn large enough to fill the frame the whole time,
                // so no hard-edged box or border shows around it.
                let k = crate::dm::powf(0.5f64, 1.0 - p);
                vec![
                    self.scene_group(a, ta, about_centre(crate::dm::powf(4f64, p)), (1.0 - p).clamp(0.0, 1.0)),
                    self.scene_group_bg(b, tb, about_centre(k), p.clamp(0.0, 1.0), 1.0 / k + 0.02),
                ]
            }
            TransitionKind::Whip => {
                // One blur over both scenes together, like a camera whip:
                // the edge where they meet smears instead of staying sharp.
                let sigma = 120.0 * p * (1.0 - p) * (w / 1920.0);
                if sigma > 0.3 {
                    // The renderer blurs at reduced resolution (a texel is
                    // `q` canvas px; see `factor_for` in motion-render's
                    // list.rs). Snapping the offset to that grid puts the
                    // seam on a texel edge, so no partly covered texel lets
                    // a covered background bleed into the smear.
                    let factor = if sigma <= 4.0 { 1.0 } else { crate::dm::powf(2f64, crate::dm::log2(sigma / 4.0).ceil()).min(16.0) };
                    let len = if dx != 0.0 { w } else { h };
                    let q = len / (len / factor).ceil();
                    let at = |k: f64| ((dx * k / q).round() * q, (dy * k / q).round() * q);
                    let (sx, sy) = at(p);
                    let pair = vec![
                        self.scene_group(a, ta, Affine::translate(sx, sy), 1.0),
                        self.scene_group(b, tb, Affine::translate(sx - dx, sy - dy), 1.0),
                    ];
                    let mut g = self.scene_group_layers(&format!("{}-whip", b.id), pair);
                    g.effects.push(EffectState::Blur { sigma, repeat_edges: true, lens: false });
                    vec![g]
                } else {
                    vec![self.scene_group(a, ta, shift(p), 1.0), self.scene_group(b, tb, behind(p), 1.0)]
                }
            }
            TransitionKind::Wipe => {
                // The revealed part grows from the edge opposite `direction`.
                let (rw, rh, cx, cy) = match tr.direction {
                    Direction::Left => (w * p, h, w * (1.0 - p / 2.0), h / 2.0),
                    Direction::Right => (w * p, h, w * p / 2.0, h / 2.0),
                    Direction::Up => (w, h * p, w / 2.0, h * (1.0 - p / 2.0)),
                    Direction::Down => (w, h * p, w / 2.0, h * p / 2.0),
                };
                let mut gb = self.scene_group(b, tb, id, 1.0);
                let mut mask = canvas_rect(&format!("{}-wipe", b.id), rw.max(0.0), rh.max(0.0), Color::WHITE);
                mask.matrix = Affine::translate(cx, cy).into();
                gb.matte = Some(Box::new(MatteState { mode: MatteMode::Alpha, source: Some(mask) }));
                vec![self.scene_group(a, ta, id, 1.0), gb]
            }
        }
    }
}

/// A cached comp (`CompLayer::cache`) as an image of a picture of its
/// children, drawn in the comp's own space (no camera) at its scale on
/// screen rounded up to a quarter octave: while the children stay the
/// same, panning, turning and zooming within the step reuse the picture.
/// `None` (draw it as usual) when something inside needs the camera:
/// meshes or 3D layers.
#[allow(clippy::too_many_arguments)]
fn cached_comp(l: &CLayer, t: f64, tc: f64, step: Option<Step>, space: &Space, matrix: Proj, opacity: f64, effects: &[EffectState], matte: &Option<Box<MatteState>>) -> Option<LayerState> {
    if l.cache_guard.lock().map_or(true, |g| g.off) {
        return None;
    }
    let scale = 2f64.powf((matrix.max_scale().max(1e-6).log2() * 4.0).ceil() / 4.0);
    let ct = sim::child_time(l, t, tc, space);
    let local = |world: Mat4| Space { world, three_d: false, flat: Affine::IDENTITY, ..*space };
    let mut kids = Vec::new();
    emit(l.children(), ct, step, &local(Mat4::scale(scale, scale, 1.0)), 1.0, &mut kids);
    fn needs_camera(layers: &[LayerState]) -> bool {
        layers.iter().any(|l| l.view.is_some() || matches!(&l.content, Content::Group(c) if needs_camera(c)))
    }
    if kids.is_empty() || has_meshes(&kids) || needs_camera(&kids) {
        return None;
    }
    // Everything's box; anything of unknown size (text) is drawn live.
    let mut b: Option<[f64; 4]> = None;
    for k in &kids {
        let kb = picture_bounds(k)?;
        b = Some(match b {
            None => kb,
            Some(b) => [b[0].min(kb[0]), b[1].min(kb[1]), b[2].max(kb[2]), b[3].max(kb[3])],
        });
    }
    // A margin for strokes, ink and blur past the shapes' own bounds.
    let b = b?;
    let pad = 8.0 + 3.0 * scale;
    let b = [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad];
    // Only what can show: the canvas seen through the comp (in picture
    // px). The window drawn is a little larger and kept while the view
    // stays inside it (a push in, a drift), so the camera moving does not
    // make new pictures; where the window lies changes only which pixels
    // are kept, not their values.
    let b = match matrix.inverse() {
        Some(inv) => {
            let (cw, ch) = (space.cam.centre.0 * 2.0, space.cam.centre.1 * 2.0);
            let corners = [(0.0, 0.0), (cw, 0.0), (cw, ch), (0.0, ch)].map(|(x, y)| inv.apply(x, y));
            let v = [
                corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min) * scale,
                corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min) * scale,
                corners.iter().map(|c| c.0).fold(f64::NEG_INFINITY, f64::max) * scale,
                corners.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max) * scale,
            ];
            let mut g = l.cache_guard.lock().ok()?;
            let window = match g.window {
                Some((w, s)) if s == scale && w[0] <= v[0] && w[1] <= v[1] && w[2] >= v[2] && w[3] >= v[3] => w,
                _ => {
                    let (mx, my) = ((v[2] - v[0]) * 0.12, (v[3] - v[1]) * 0.12);
                    let w = [((v[0] - mx) / 64.0).floor() * 64.0, ((v[1] - my) / 64.0).floor() * 64.0, ((v[2] + mx) / 64.0).ceil() * 64.0, ((v[3] + my) / 64.0).ceil() * 64.0];
                    g.window = Some((w, scale));
                    w
                }
            };
            [b[0].max(window[0]), b[1].max(window[1]), b[2].min(window[2]), b[3].min(window[3])]
        }
        None => b,
    };
    let (x0, y0) = (b[0].floor(), b[1].floor());
    let (w, h) = (b[2].ceil() - x0, b[3].ceil() - y0);
    if w < 1.0 || h < 1.0 {
        // Nothing of it can show.
        return Some(LayerState { id: l.id.clone(), matrix, opacity: 0.0, blend: l.blend, effects: Vec::new(), matte: None, content: Content::Group(Vec::new()), view: None });
    }
    if !(w >= 1.0 && h >= 1.0 && w <= 8192.0 && h <= 8192.0) {
        return None;
    }
    // What the picture shows, so a change redraws it.
    struct Hash(crate::sim::Fnv);
    impl std::fmt::Write for Hash {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.bytes(s.as_bytes());
            Ok(())
        }
    }
    let mut hash = Hash(crate::sim::Fnv::default());
    let _ = std::fmt::Write::write_fmt(&mut hash, format_args!("{x0} {y0} {w} {h} {kids:?}"));
    // The children moved onto the window: one group (no second evaluation).
    let layers = vec![LayerState { id: l.id.clone(), matrix: Proj::from(Affine::translate(-x0, -y0)), opacity: 1.0, blend: Blend::Normal, effects: Vec::new(), matte: None, content: Content::Group(kids), view: None }];
    // Something inside moves every frame: a picture per frame costs more
    // than drawing it live, so stop.
    if let Ok(mut g) = l.cache_guard.lock() {
        if !g.saw(hash.0 .0) {
            if std::env::var_os("LAHZA_MOTION_STATS").is_some() {
                eprintln!("stats: cached comp '{}' changes nearly every frame: drawn live from {t:.2}s (cache only what holds still)", l.id);
            }
            return None;
        }
    }
    // One picture per drawing: a boil that loops finds its drawings kept.
    let name: Arc<str> = format!("cache:{}:{:x}", l.id, hash.0 .0).into();
    PICTURES.with(|p| p.borrow_mut().push(Arc::new(Picture { name: name.clone(), key: hash.0 .0, width: w as u32, height: h as u32, layers })));
    let (dw, dh) = (w / scale, h / scale);
    Some(LayerState {
        id: l.id.clone(),
        matrix: matrix.then(Affine::translate(x0 / scale + dw / 2.0, y0 / scale + dh / 2.0)),
        opacity,
        blend: l.blend,
        effects: effects.to_vec(),
        matte: matte.clone(),
        content: Content::Image { src: name, size: Some(Vec2::new(dw, dh)) },
        view: None,
    })
}

/// A cached comp's recent pictures (keys), and whether each of its last
/// frames needed a new one.
#[derive(Default)]
pub(crate) struct CacheGuard {
    seen: std::collections::VecDeque<u64>,
    fresh: std::collections::VecDeque<bool>,
    off: bool,
    /// The window of the comp last drawn (picture px) and its scale.
    window: Option<([f64; 4], f64)>,
}

impl CacheGuard {
    /// Notes a frame's picture; false once most recent frames have each
    /// needed a new one (then it stays off).
    fn saw(&mut self, key: u64) -> bool {
        let new = !self.seen.contains(&key);
        if new {
            self.seen.push_back(key);
            if self.seen.len() > 16 {
                self.seen.pop_front();
            }
        }
        self.fresh.push_back(new);
        if self.fresh.len() > 24 {
            self.fresh.pop_front();
        }
        if self.fresh.len() == 24 && self.fresh.iter().filter(|&&f| f).count() >= 18 {
            self.off = true;
        }
        !self.off
    }
}

/// A layer's box on its target, for a cached comp's picture: paths by
/// their outline (padded by stroke, rough edges and effects), groups by
/// their children; `None` when it cannot be known (text).
fn picture_bounds(l: &LayerState) -> Option<[f64; 4]> {
    let effects_pad: f64 = l
        .effects
        .iter()
        .map(|e| match e {
            EffectState::Blur { sigma, .. } => 3.0 * sigma,
            EffectState::Shadow { offset, sigma, .. } => offset.x().abs().max(offset.y().abs()) + 3.0 * sigma,
            EffectState::Glow { sigma, .. } => 3.0 * sigma,
            _ => 0.0,
        })
        .sum();
    let grow = |b: [f64; 4], p: f64| [b[0] - p, b[1] - p, b[2] + p, b[3] + p];
    let b = match &l.content {
        Content::Group(children) => {
            let mut b: Option<[f64; 4]> = None;
            for c in children {
                let mut c = c.clone();
                c.matrix = l.matrix.then(c.matrix);
                let cb = picture_bounds(&c)?;
                b = Some(match b {
                    None => cb,
                    Some(b) => [b[0].min(cb[0]), b[1].min(cb[1]), b[2].max(cb[2]), b[3].max(cb[3])],
                });
            }
            b?
        }
        Content::Shape(s) if s.shape == crate::document::ShapeKind::Path => {
            let m = s.path.as_ref()?;
            let polys = crate::path::morph(m, 1.0).ok()?;
            let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
            for (pts, _) in &polys {
                for &(x, y) in pts {
                    let (x, y) = l.matrix.apply(x, y);
                    b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                }
            }
            if !b[0].is_finite() {
                return Some([0.0; 4]);
            }
            let stroke = s.stroke.map_or(0.0, |(_, w)| w) * 1.5 + s.rough.map_or(0.0, |r| r.amount * 2.0);
            grow(b, stroke * l.matrix.max_scale())
        }
        _ => crate::check::bounds(l, None)?,
    };
    Some(grow(b, effects_pad))
}

/// Which drawing of a boil shows at `t`: a new one every 1 / `boil` s,
/// looping through `cycle` of them when it is not 0.
pub(crate) fn boil_step(t: f64, boil: f64, cycle: u32) -> u32 {
    let k = (t * boil).floor() as i64;
    if cycle > 0 { k.rem_euclid(cycle as i64) as u32 } else { k as u32 }
}

fn has_meshes(layers: &[LayerState]) -> bool {
    layers.iter().any(|l| match &l.content {
        Content::Mesh(_) => true,
        Content::Group(c) => has_meshes(c),
        _ => false,
    } || l.matte.as_ref().and_then(|m| m.source.as_ref()).is_some_and(|s| has_meshes(std::slice::from_ref(s))))
}

/// A solid rectangle covering w × h, centred on the canvas.
fn canvas_rect(id: &str, w: f64, h: f64, color: Color) -> LayerState {
    LayerState {
        id: id.into(),
        matrix: Affine::translate(w / 2.0, h / 2.0).into(),
        opacity: 1.0,
        blend: Blend::Normal,
        effects: Vec::new(),
        matte: None,
        content: Content::Shape(ShapeState {
            shape: ShapeKind::Rect,
            size: Vec2::new(w, h),
            radius: 0.0,
            thickness: 0.0,
            sides: 4,
            inner: 0.5,
            angles: Vec2::ZERO,
            trim: Vec2::new(0.0, 1.0),
            fill: Some(PaintState::Solid(color)),
            stroke: None,
            stroke_style: None,
            stroke_gradient: None,
            path: None,
            field: None,
            rough: None,
            texture: Vec::new(),
        }),
        view: None,
    }
}

/// Where layers are being placed: the comp chain's world transform and the
/// scene's cameras (flat for 2D layers, perspective for 3D ones).
#[derive(Clone, Copy)]
struct Space {
    world: Mat4,
    flat: Affine,
    cam: Camera3,
    /// Inside a 3D comp: everything is on its plane, projected.
    three_d: bool,
    /// Depth of field for 3D layers.
    dof: Option<Dof>,
    /// Bodies stand where their keys put them (no bake): what a bake is
    /// made from.
    keyed: bool,
    /// Inside an instancer's copy: which (of the outer instancer, then of
    /// one inside it, `u32::MAX` when there is none), and how much later
    /// it plays. (A body in it is the bake's `<layer>#<copy>`, or
    /// `<layer>#<copy>#<copy>`.)
    copy: Option<([u32; 2], f64)>,
}

/// Depth of field: blur sigma = `per_px` × |view depth − `plane`| canvas px.
#[derive(Clone, Copy)]
struct Dof {
    plane: f64,
    per_px: f64,
    /// Largest blur (px): past about an eighth of the frame a defocused
    /// layer is a smooth wash, and more blur only costs memory.
    max: f64,
}

/// View-space depth of a layer's origin.
fn view_depth(space: &Space, world: Mat4) -> f64 {
    space.cam.view.then(world).apply(0.0, 0.0, 0.0)[2]
}

impl Space {
    fn screen(&self, world: Mat4, three_d: bool) -> Proj {
        if three_d {
            self.cam.project.then(world).plane()
        } else {
            Proj::from(self.flat.then(world.to_affine()))
        }
    }
}

/// The copy a layer is in, one instancer further in.
fn copy_in(outer: Option<([u32; 2], f64)>, k: u32, delay: f64) -> Option<([u32; 2], f64)> {
    Some(match outer {
        Some(([a, _], d)) => ([a, k], d + delay),
        None => ([k, u32::MAX], delay),
    })
}

fn layer_matrix(layers: &[CLayer], i: usize, tc: f64, inherited: Option<Step>, space: &Space, cache: &mut [Option<Mat4>]) -> Mat4 {
    if let Some(m) = cache[i] {
        return m;
    }
    let l = &layers[i];
    let t = clock(l.step.or(inherited), tc);
    // A body from its release on: where the bake has it (the scene's
    // space), in this layer list's.
    if let (false, Some(w)) = (space.keyed, l.body.as_ref().and_then(|b| b.baked(t, space.copy))) {
        let m = crate::sim::inverse(space.world).then(w);
        cache[i] = Some(m);
        return m;
    }
    let s = l.scale.at(t);
    let a = l.anchor.at(t);
    // Depth scale: meshes scale uniformly with x unless told otherwise.
    // Depth scales with the layer's scale (so pop-ins and scaled parents
    // scale depth too), times `scale_z`.
    let sz = (s.x().abs() + s.y().abs()) / 2.0 * l.scale_z.as_ref().map(|p| p.at(t)).unwrap_or(1.0);
    let local = |origin: Mat4| {
        origin
            .then(Mat4::rotate_y(l.rotation_y.at(t)))
            .then(Mat4::rotate_x(l.rotation_x.at(t)))
            .then(Mat4::rotate_z(l.rotation.at(t)))
            .then(Mat4::scale(s.x(), s.y(), sz))
            .then(Mat4::translate(-a.x(), -a.y(), 0.0))
    };
    let m = match &l.follow {
        Some(f) => local(follow_origin(layers, f, t, tc, inherited, space, cache)),
        None => {
            let p = l.position.at(t);
            let local = local(Mat4::translate(p.x(), p.y(), l.z.at(t)));
            match l.parent {
                Some(pi) => layer_matrix(layers, pi, tc, inherited, space, cache).then(local),
                None => local,
            }
        }
    };
    cache[i] = Some(m);
    m
}

/// Where a follower sits: the point on its target's path (as drawn at
/// this moment: morph, trim and full transform), turned along the path
/// when `rotate`, then moved by `offset`. `t` is the follower's clock.
#[allow(clippy::too_many_arguments)]
fn follow_origin(layers: &[CLayer], f: &CFollow, t: f64, tc: f64, inherited: Option<Step>, space: &Space, cache: &mut [Option<Mat4>]) -> Mat4 {
    let target = &layers[f.target];
    let tm = layer_matrix(layers, f.target, tc, inherited, space, cache);
    let tt = clock(target.step.or(inherited), tc);
    let mut point = ((0.0, 0.0), (1.0, 0.0));
    if let CKind::Shape(CShape { path: Some((paths, index)), trim, .. }) = &target.kind {
        let trim = trim.at(tt);
        let fraction = match &f.at {
            CFollowAt::Head => trim.y(),
            CFollowAt::Tail => trim.x(),
            CFollowAt::Fraction(p) => p.at(t),
        };
        // Flattened exactly as the renderer flattens the target, so the
        // point lies on the drawn stroke.
        let screen = space.screen(space.world.then(tm), space.three_d || target.three_d);
        let tolerance = crate::path::tolerance(screen.max_scale());
        if let Ok(subpaths) = crate::path::morph(&path_morph(paths, index.at(tt)), tolerance) {
            point = crate::path::point_at(&subpaths, fraction).unwrap_or(point);
        }
    }
    let ((x, y), (dx, dy)) = point;
    let p = tm.apply(x, y, 0.0);
    let mut m = Mat4::translate(p[0], p[1], p[2]);
    if f.rotate {
        let q = tm.apply(x + dx, y + dy, 0.0);
        m = m.then(Mat4::rotate_z(crate::dm::atan2(q[1] - p[1], q[0] - p[0]).to_degrees()));
    }
    let o = f.offset.at(t);
    m.then(Mat4::translate(o.x(), o.y(), 0.0))
}

/// Whether layer `from`'s placement depends on layer `on` (through parents
/// and follow targets), or is it.
fn depends_on(layers: &[CLayer], from: usize, on: usize) -> bool {
    let mut stack = vec![from];
    let mut seen = HashSet::new();
    while let Some(c) = stack.pop() {
        if c == on {
            return true;
        }
        if seen.insert(c) {
            stack.extend(layers[c].parent);
            stack.extend(layers[c].follow.as_ref().map(|f| f.target));
        }
    }
    false
}

/// Path keys `paths` at morph index `x` (springs may overshoot the last).
fn path_morph(paths: &[Arc<str>], x: f64) -> PathMorph {
    let last = paths.len() - 1;
    let i = (x.floor().max(0.0) as usize).min(last.saturating_sub(1));
    if last == 0 {
        PathMorph { from: paths[0].clone(), to: None, t: 0.0 }
    } else {
        // Overshooting springs extrapolate past the last path.
        let t = if x >= last as f64 { x - (last - 1) as f64 } else { x - i as f64 };
        let i = if x >= last as f64 { last - 1 } else { i };
        if t.abs() < 1e-9 {
            PathMorph { from: paths[i].clone(), to: None, t: 0.0 }
        } else if (t - 1.0).abs() < 1e-9 {
            PathMorph { from: paths[i + 1].clone(), to: None, t: 0.0 }
        } else {
            PathMorph { from: paths[i].clone(), to: Some(paths[i + 1].clone()), t }
        }
    }
}

fn clock(step: Option<Step>, t: f64) -> f64 {
    match step {
        Some(s) => s.quantize(t),
        None => t,
    }
}

fn emit(layers: &[CLayer], tc: f64, inherited: Option<Step>, space: &Space, parent_opacity: f64, out: &mut Vec<LayerState>) {
    let mut cache = vec![None; layers.len()];
    // Paint order, with runs of 3D layers sorted back to front by depth.
    let mut order: Vec<usize> = (0..layers.len()).collect();
    let mut i = 0;
    while i < order.len() {
        let sorted = |l: &CLayer| !l.screen && (l.three_d || space.three_d);
        if !sorted(&layers[order[i]]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < order.len() && sorted(&layers[order[i]]) {
            i += 1;
        }
        let mut depth: Vec<(f64, usize)> = order[start..i]
            .iter()
            .map(|&k| {
                let world = space.world.then(layer_matrix(layers, k, tc, inherited, space, &mut cache));
                (view_depth(space, world), k)
            })
            .collect();
        // Stable: equal depths keep list order.
        depth.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (slot, (_, k)) in order[start..i].iter_mut().zip(depth) {
            *slot = k;
        }
    }
    for i in order {
        if layers[i].is_matte {
            continue;
        }
        layer(layers, i, tc, inherited, space, parent_opacity, &mut cache, false, out);
    }
}

/// Emits layer `i`: flattened comps push their children into `out`;
/// everything else pushes one state. `isolate` forces comps into a group
/// (matte sources).
#[allow(clippy::too_many_arguments)]
fn layer(layers: &[CLayer], i: usize, tc: f64, inherited: Option<Step>, space: &Space, parent_opacity: f64, cache: &mut [Option<Mat4>], isolate: bool, out: &mut Vec<LayerState>) {
    let l = &layers[i];
    // A matte source still shapes its layer when hidden (hiding the
    // source is how After Effects users mark it); it never draws itself.
    if (l.hidden && !isolate) || tc < l.start - 1e-9 || tc >= l.end - 1e-9 {
        return;
    }
    let step = l.step.or(inherited);
    let t = clock(step, tc);
    let own_opacity = l.opacity.at(t).clamp(0.0, 1.0);
    if own_opacity * parent_opacity <= 0.0 {
        return;
    }
    let world = space.world.then(layer_matrix(layers, i, tc, inherited, space, cache));
    // Screen layers (and what is inside them) skip the camera.
    let (three_d, flat) = if l.screen { (false, Affine::IDENTITY) } else { (space.three_d || l.three_d, space.flat) };
    let matrix = if l.screen { Proj::from(world.to_affine()) } else { space.screen(world, three_d) };
    let scale = matrix.max_scale();
    let inner = Space { world, three_d, flat, ..*space };
    let effects: Vec<EffectState> = l
        .effects
        .iter()
        .filter_map(|e| match e {
            CEffect::Blur(r, repeat_edges) => {
                let sigma = r.at(t).max(0.0) * scale;
                (sigma > 0.05).then_some(EffectState::Blur { sigma, repeat_edges: *repeat_edges, lens: false })
            }
            CEffect::Shadow { color, offset, radius } => {
                let o = offset.at(t);
                // Offsets follow the layer's scale, not its rotation (AE).
                Some(EffectState::Shadow { color: clamp_color(color.at(t)), offset: Vec2::new(o.x() * scale, o.y() * scale), sigma: radius.at(t).max(0.0) * scale })
            }
            CEffect::Post(p) => {
                let mut v = [0.0; 5];
                for (slot, prop) in v.iter_mut().zip(&p.v) {
                    *slot = prop.at(t);
                }
                let mut colors = [Color::BLACK, Color::WHITE];
                for (slot, prop) in colors.iter_mut().zip(&p.colors) {
                    *slot = clamp_color(prop.at(t));
                }
                match p.kind {
                    // Lengths follow the layer's scale.
                    PostKind::Displace => {
                        v[0] *= scale;
                        v[1] *= scale;
                        v[2] *= t;
                    }
                    PostKind::DirectionalBlur => {
                        let (s, c) = crate::dm::sin_cos(v[0].to_radians());
                        let len = v[1] * scale;
                        v = [c * len, s * len, 0.0, 0.0, 0.0];
                    }
                    PostKind::RgbSplit => {
                        let (s, c) = crate::dm::sin_cos(v[1].to_radians());
                        let len = v[0] * scale;
                        v = [c * len, s * len, 0.0, 0.0, 0.0];
                    }
                    PostKind::Grain => v[1] *= scale,
                    PostKind::Sharpen => v[0] *= scale,
                    PostKind::ChromaBlur => {
                        let (s, c) = crate::dm::sin_cos(v[2].to_radians());
                        let len = v[1] * scale;
                        v = [v[0] * scale, c * len, s * len, 0.0, 0.0];
                    }
                    PostKind::Mottle => {
                        v[1] *= scale;
                        v[2] *= t;
                    }
                    PostKind::Rim => {
                        // Toward the light, as an offset of `width` px.
                        let (s, c) = crate::dm::sin_cos(v[1].to_radians());
                        let len = v[0] * scale;
                        v = [s * len, -c * len, v[2], 0.0, 0.0];
                    }
                    _ => {}
                }
                // An effect that does nothing now is left out, so a layer
                // whose only effect is idle (a whip's blur between whips)
                // draws directly instead of through an offscreen picture.
                let idle = match p.kind {
                    PostKind::DirectionalBlur | PostKind::RgbSplit => v[0].hypot(v[1]) < 0.25,
                    PostKind::Sharpen => v[0] < 0.3 || v[1].abs() < 1e-3,
                    PostKind::ChromaBlur => v[0] < 0.3 && v[1].hypot(v[2]) < 0.25,
                    PostKind::Mottle | PostKind::Grain | PostKind::Vignette | PostKind::Exposure => v[0].abs() < 1e-4,
                    PostKind::Displace => v[0].abs() < 0.05,
                    PostKind::Rim => v[2] <= 1e-3 || v[0].hypot(v[1]) < 0.25,
                    _ => false,
                };
                if idle {
                    return None;
                }
                // Grain changes every frame (and holds on stepped frames).
                let seed = if p.kind == PostKind::Grain { p.seed.wrapping_add((t * 240.0).floor() as i64 as u32) } else { p.seed };
                Some(EffectState::Post(PostState { kind: p.kind, v, colors, stops: p.stops.clone(), path: p.path.clone(), seed }))
            }
            CEffect::Glow { color, radius, intensity } => {
                let intensity = intensity.at(t).max(0.0);
                if intensity <= 1e-4 {
                    return None;
                }
                Some(EffectState::Glow { color: clamp_color(color.at(t)), sigma: radius.at(t).max(0.0) * scale, intensity })
            }
        })
        .collect();
    let mut effects = effects;
    // Depth of field blurs each 3D layer by its distance from the focus
    // plane. Comps and instancers pass it on to their children and copies
    // instead: blurring the whole group would draw it as one picture,
    // outside the mesh depth test, at one depth for every copy.
    if let (true, Some(dof), false) = (three_d, space.dof, matches!(l.kind, CKind::Comp(_) | CKind::Instancer(_))) {
        // A thin lens: per_px of blur per px of depth near the focus plane,
        // levelling off far away (σ = per_px · f² · |1/f − 1/z|).
        let z = view_depth(space, world);
        let sigma = if z > 1.0 { (dof.per_px * dof.plane * dof.plane * (1.0 / dof.plane - 1.0 / z).abs()).min(dof.max) } else { dof.max };
        if sigma > 0.05 {
            effects.insert(0, EffectState::Blur { sigma, repeat_edges: false, lens: true });
        }
    }
    let matte = l.matte.map(|(mi, mode)| {
        let mut src = Vec::new();
        layer(layers, mi, tc, inherited, space, 1.0, cache, true, &mut src);
        Box::new(MatteState { mode, source: src.pop() })
    });
    if l.cached && !three_d && l.herd.is_none() && matrix.is_affine() && matches!(l.kind, CKind::Comp(_)) {
        if let Some(state) = cached_comp(l, t, tc, step, space, matrix, parent_opacity * own_opacity, &effects, &matte) {
            out.push(state);
            return;
        }
    }
    let content = match &l.kind {
        CKind::Comp(_) | CKind::Instancer(_) => {
            // Children (or copies) paint straight into `out` unless the
            // layer must be drawn as one picture.
            let pieces = match &l.kind {
                CKind::Instancer(n) => n.count() * n.layers.len(),
                _ => l.children().len(),
            };
            let group = isolate || !effects.is_empty() || matte.is_some() || l.blend != Blend::Normal || own_opacity < 1.0 && pieces > 1;
            let mut kids = Vec::new();
            let (target, opacity) = if group { (&mut kids, 1.0) } else { (&mut *out, parent_opacity * own_opacity) };
            match &l.kind {
                CKind::Instancer(n) => instancer::emit_copies(n, layers, i, tc, t, step, inherited, space, &inner, opacity, cache, target),
                _ => match &l.herd {
                    Some(h) if !space.keyed => crowd::emit_agents(l, h, t, step, space, opacity, target),
                    _ => emit(l.children(), sim::child_time(l, t, tc, space), step, &inner, opacity, target),
                },
            }
            if !group {
                return;
            }
            let inner = kids;
            out.push(LayerState {
                id: l.id.clone(),
                matrix: Proj::IDENTITY,
                opacity: parent_opacity * own_opacity,
                blend: l.blend,
                effects,
                matte,
                content: Content::Group(inner),
                view: None,
            });
            return;
        }
        CKind::Shape(s) => Content::Shape(ShapeState {
            shape: s.shape,
            size: s.size.at(t),
            radius: s.radius.at(t).max(0.0),
            thickness: s.thickness.at(t).max(0.0),
            sides: s.sides,
            inner: s.inner.at(t).clamp(0.0, 1.0),
            angles: s.angles.at(t),
            trim: s.trim.at(t),
            fill: s.fill.as_ref().map(|f| match f {
                CPaint::Solid(p) => PaintState::Solid(clamp_color(p.at(t))),
                CPaint::Gradient(g) => PaintState::Gradient(g.clone()),
            }),
            stroke: s.stroke.as_ref().map(|(c, w)| (clamp_color(c.at(t)), w.at(t).max(0.0))),
            stroke_style: match (&s.stroke_style, &s.dash_offset) {
                (Some(style), Some(offset)) => Some(Arc::new(crate::document::StrokeStyle { dash_offset: offset.at(t), ..(**style).clone() })),
                (style, _) => style.clone(),
            }
            .map(|style| match style.ink {
                // Line boil: a new drawing of the line every 1/boil s.
                Some(ink) if ink.boil > 0.0 => {
                    let k = boil_step(t, ink.boil, ink.cycle);
                    Arc::new(crate::document::StrokeStyle { ink: Some(crate::document::Ink { seed: ink.seed.wrapping_add(k.wrapping_mul(7919)), ..ink }), ..(*style).clone() })
                }
                _ => style,
            }),
            stroke_gradient: s.stroke_gradient.clone(),
            path: s.path.as_ref().map(|(paths, index)| path_morph(paths, index.at(t))),
            field: s.field.as_ref().map(|f| FieldState {
                points: f.points.iter().map(|(p, c, r)| (p.at(t), clamp_color(c.at(t)), r.at(t).max(1e-3))).collect(),
                softness: f.softness.at(t).clamp(0.05, 10.0),
                warp: f.warp.at(t),
                warp_scale: f.warp_scale.at(t).max(1e-3),
            }),
            rough: s.rough.map(|r| if r.boil > 0.0 { crate::document::Rough { seed: r.seed.wrapping_add(boil_step(t, r.boil, r.cycle).wrapping_mul(104_729)), ..r } } else { r }),
            texture: s.texture.iter().map(|x| if x.boil > 0.0 { crate::document::Texture { seed: x.seed.wrapping_add(boil_step(t, x.boil, x.cycle).wrapping_mul(15_485_863)), ..*x } } else { *x }).collect(),
        }),
        CKind::Text(tx) => Content::Text(text_state(tx, t)),
        CKind::Mesh(m) => match &l.rope {
            // A rope's layer is drawn along the rope, not where it lies.
            Some(rope) => {
                for (k, world) in rope.pieces(layers, tc, inherited, space, cache, &m.state(t, world, space.cam, None)).into_iter().enumerate() {
                    let matrix = space.screen(world, true);
                    out.push(LayerState { id: if k == 0 { l.id.clone() } else { format!("{}#{k}", l.id).into() }, matrix, opacity: parent_opacity * own_opacity, blend: l.blend, effects: Vec::new(), matte: None, content: Content::Mesh(Box::new(m.state(t, world, space.cam, space.dof.map(|d| [d.plane, d.per_px])))), view: Some(space.cam.view.then(world)) });
                }
                return;
            }
            None => Content::Mesh(Box::new(m.state(t, world, space.cam, space.dof.map(|d| [d.plane, d.per_px])))),
        },
        CKind::Image { src, size } => Content::Image { src: src.clone(), size: size.as_ref().map(|s| s.at(t)) },
        CKind::Shader(s) => Content::Shader(ShaderState {
            program: s.program.clone(),
            size: s.size.at(t),
            t: t - l.start,
            params: s.params.iter().map(|p| p.at(t)).collect(),
        }),
        CKind::Video(v) => Content::Video(VideoState {
            src: v.src.clone(),
            size: v.size.as_ref().map(|s| s.at(t)),
            source_time: match &v.remap {
                Some(r) => r.at(t),
                None => v.trim + (t - l.start) * v.speed,
            },
            looped: v.looped,
            trim: v.trim,
            fps: v.fps,
        }),
    };
    let view = three_d.then(|| space.cam.view.then(world));
    out.push(LayerState { id: l.id.clone(), matrix, opacity: parent_opacity * own_opacity, blend: l.blend, effects, matte, content, view });
}

fn clamp_color(c: Color) -> Color {
    Color::from_fn(|i| c.0[i].clamp(0.0, 1.0))
}

fn text_state(tx: &CText, t: f64) -> TextState {
    let text_color = clamp_color(tx.color.at(t));
    let mut glyphs = Vec::new();
    let mut sweeps = Vec::new();
    if !tx.animators.is_empty() {
        glyphs = vec![GlyphState::IDENTITY; tx.units.len()];
        for a in &tx.animators {
            if let Some(order) = a.spatial {
                sweeps.push(Sweep {
                    unit: a.unit,
                    range: a.range,
                    order,
                    elapsed: t - a.start,
                    span: a.stagger * a.range.1.saturating_sub(a.range.0).saturating_sub(1) as f64,
                    dur: a.dur,
                    curve: a.curve.clone(),
                    from: a.from,
                    to: a.to,
                });
                continue;
            }
            for (ci, units) in tx.units.iter().enumerate() {
                let u = units[a.unit];
                if u == u32::MAX {
                    continue;
                }
                let u = u as usize;
                if u < a.range.0 || u >= a.range.1 {
                    continue;
                }
                let start = a.start + a.ranks[u] * a.stagger;
                let p = a.curve.progress(t - start, a.dur);
                let v: [f64; 5] = std::array::from_fn(|k| a.from[k] + (a.to[k] - a.from[k]) * p);
                apply_unit(&mut glyphs[ci], v, true);
                if let Some((c0, c1)) = a.colors {
                    if t >= start {
                        let base = glyphs[ci].color.unwrap_or(text_color);
                        let (c0, c1) = (c0.unwrap_or(base), c1.unwrap_or(base));
                        glyphs[ci].color = Some(Color(std::array::from_fn(|k| c0.0[k] + (c1.0[k] - c0.0[k]) * p)));
                    }
                }
            }
        }
    }
    TextState {
        weight: tx.weight.at(t),
        stroke: tx.stroke.as_ref().map(|(c, w, align)| (clamp_color(c.at(t)), w.at(t).max(0.0), *align)),
        edge: tx.edge.as_ref().map(|(c, w, a)| (clamp_color(c.at(t)), w.at(t).max(0.0), a.at(t))),
        sweeps,
        units: tx.units.clone(),
        text: tx.text.clone(),
        font: tx.font.clone(),
        size: tx.size.at(t).max(0.0),
        color: clamp_color(tx.color.at(t)),
        tracking: tx.tracking.at(t),
        line_height: tx.line_height,
        align: tx.align,
        glyphs,
        pivots: tx.pivots.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markers::MarkerTrack;

    fn project() -> Project {
        let mut p = Project::new(1920, 1080, Fps::whole(30), 8.0);
        p.markers.insert(MarkerTrack::from_times("beat", (0..16).map(|i| 0.5 + i as f64 * 0.5)));
        let scene: Scene = serde_json::from_value(serde_json::json!({
            "id": "s1", "start": 0,
            "layers": [
                {"id": "box", "kind": "shape", "shape": "rect", "size": [200, 100], "fill": "#ff0000",
                 "transform": {"position": {"keys": [{"at": 0, "v": [0, 540]}, {"at": "beat:3", "v": [960, 540], "ease": "glide", "dur": "10f", "anchor": "start"}]}},
                 "time": {"start": "beat:1"}},
                {"id": "title", "kind": "text", "text": "HI THERE",
                 "transform": {"position": [960, 300]}, "time": {"start": "#box.start + 0.5", "step_fps": 12},
                 "animators": [{"at": "#title.start", "from": {"y": 50, "opacity": 0}, "stagger": "2f", "dur": "6f"}]},
                {"id": "group", "kind": "comp", "transform": {"position": [100, 100], "opacity": 0.5},
                 "layers": [{"id": "dot", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff",
                             "transform": {"position": [10, 0]}}]}
            ]
        }))
        .unwrap();
        p.scenes.push(scene);
        p
    }

    /// Three scenes: the second reads the first's `box` for its start and
    /// has a reference that cannot resolve (an error in its own part).
    fn three_scenes() -> Project {
        let mut p = project();
        for scene in [
            serde_json::json!({"id": "s2", "start": 3, "layers": [
                {"id": "late", "kind": "shape", "shape": "rect", "size": [50, 50], "fill": "#00ff00", "time": {"start": "#box.end - 1"},
                 "transform": {"position": {"keys": [{"at": 3, "v": [0, 0]}, {"at": "beat:9", "v": [100, 0]}]}}},
                {"id": "lost", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff", "time": {"start": "#nobody.start"}}
            ]}),
            serde_json::json!({"id": "s3", "start": 6, "layers": [
                {"id": "last", "kind": "text", "text": "END", "transform": {"position": [960, 540], "opacity": {"keys": [{"at": 6, "v": 0}, {"at": 7, "v": 1}]}}}
            ]}),
        ] {
            p.scenes.push(serde_json::from_value(scene).unwrap());
        }
        p
    }

    /// `project` after `ops` on one layer, by `edit::apply`.
    fn edited(project: &Project, ops: serde_json::Value) -> Project {
        crate::edit::apply(project, ops.as_array().unwrap()).unwrap().project
    }

    /// Everything a `Compiled` shows: its lists, and every frame.
    fn assert_same(a: &Compiled, b: &Compiled, what: &str) {
        assert_eq!(a.errors, b.errors, "{what}: errors");
        assert_eq!(format!("{:?}", a.syncs), format!("{:?}", b.syncs), "{what}: syncs");
        assert_eq!(format!("{:?}", a.events), format!("{:?}", b.events), "{what}: events");
        assert_eq!(a.intents, b.intents, "{what}: intents");
        assert_eq!(a.settings, b.settings);
        for n in 0..a.frame_count() {
            let t = a.fps().time_of(n as i64);
            assert_eq!(a.frame(t), b.frame(t), "{what}: frame {n}");
        }
        for id in ["s1", "s2", "s3", "box", "title", "group", "dot", "late", "lost", "last"] {
            assert_eq!(a.element_window(id), b.element_window(id), "{what}: {id}");
        }
    }

    #[test]
    fn one_scene_compiled_again_equals_the_whole_compile() {
        let p = three_scenes();
        let whole = Compiled::new(&p);
        assert!(whole.errors.iter().any(|e| e.contains("nobody")), "{:?}", whole.errors);
        // Edits of one layer that move no window: a value, a key, an
        // effect, a keyed value's key, a child in a comp, the last scene.
        for (layer, ops) in [
            ("title", serde_json::json!([{"op": "set", "target": "title.transform.position", "value": [100, 200]}])),
            ("title", serde_json::json!([{"op": "set", "target": "title.text", "value": "BYE"}, {"op": "set", "target": "title.role", "value": "caption"}])),
            ("box", serde_json::json!([{"op": "key", "target": "box.transform.position", "at": 1.0, "v": [300, 300]}])),
            ("box", serde_json::json!([{"op": "set", "target": "box.effects", "value": [{"type": "blur", "radius": 4}]}])),
            ("dot", serde_json::json!([{"op": "set", "target": "dot.transform.scale", "value": [2, 2]}])),
            ("late", serde_json::json!([{"op": "anchor", "target": "late.transform.position", "key": 2, "at": "beat:10"}])),
            ("last", serde_json::json!([{"op": "key", "target": "last.transform.opacity", "at": 6.5, "v": 0.2}])),
        ] {
            let next = edited(&p, ops.clone());
            let one = whole.with_layer_changed(&next, layer).unwrap_or_else(|| panic!("{layer} {ops}: only its scene changed"));
            assert_same(&one, &Compiled::new(&next), &format!("{layer} {ops}"));
            // The other scenes are the same ones, not copies.
            let changed = next.scenes.iter().position(|s| s.layers.iter().any(|l| l.id == layer || l.children().iter().any(|c| c.id == layer))).unwrap();
            for i in 0..3 {
                assert_eq!(Arc::ptr_eq(&one.scenes[i], &whole.scenes[i]), i != changed, "{layer}: scene {i}");
            }
            // And a tick after a tick: from the one-scene result too.
            let again = edited(&next, serde_json::json!([{"op": "set", "target": format!("{layer}.transform.rotation"), "value": 15}]));
            assert_same(&one.with_layer_changed(&again, layer).unwrap(), &Compiled::new(&again), &format!("{layer}: a second tick"));
        }
    }

    #[test]
    fn what_could_reach_another_scene_takes_the_whole_compile() {
        let p = three_scenes();
        let whole = Compiled::new(&p);
        let none = |next: &Project, layer: &str, why: &str| assert!(whole.with_layer_changed(next, layer).is_none(), "{why}");
        // A window moves: `late` in the next scene starts by `#box.end`.
        none(&edited(&p, serde_json::json!([{"op": "set", "target": "box.time.end", "value": 2.0}])), "box", "box ends earlier");
        none(&edited(&p, serde_json::json!([{"op": "set", "target": "box.time.start", "value": "beat:2"}])), "box", "box starts later (title follows it)");
        // Even with no one reading it: a window is what other scenes may read.
        none(&edited(&p, serde_json::json!([{"op": "set", "target": "last.time.start", "value": 6.5}])), "last", "a window nobody reads");
        // A child added or taken (the layers are not the ones compiled).
        none(&edited(&p, serde_json::json!([{"op": "set", "target": "group.layers", "value": []}])), "group", "the comp lost its child");
        // Not this project: other settings, a scene more, a layer unknown.
        let mut other = p.clone();
        other.settings.duration = 9.0;
        none(&other, "title", "another duration");
        let mut other = p.clone();
        other.scenes.pop();
        none(&other, "title", "a scene fewer");
        none(&p, "nobody", "no such layer");
        let mut other = p.clone();
        other.markers.insert(MarkerTrack::from_times("beat", (0..16).map(|i| 0.4 + i as f64 * 0.4)));
        none(&other, "title", "another beat");
        // Project-wide errors changed (a second layer with a taken id).
        let twice = edited(&p, serde_json::json!([{"op": "set", "target": "group.layers", "value": [{"id": "dot", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff"}, {"id": "last", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff"}]}]));
        none(&twice, "group", "an id taken twice");
        // Components are expanded for the whole project, and Slang is one
        // library for every scene: neither is compiled a scene at a time.
        let with_component = edited(&p, serde_json::json!([{"op": "add", "scene": "s3", "id": "count", "kind": "component", "component": "counter", "params": {"from": 0, "to": 30, "at": 6.2, "dur": 1.0}}]));
        let c = Compiled::new(&with_component);
        let moved = edited(&with_component, serde_json::json!([{"op": "set", "target": "title.transform.position", "value": [1, 2]}]));
        assert!(c.with_layer_changed(&moved, "title").is_none(), "a project with a component");
        // The component arriving by the edit itself.
        let becomes = edited(&p, serde_json::json!([{"op": "set", "target": "group.layers", "value": [{"id": "dot", "kind": "component", "component": "counter", "params": {"from": 0, "to": 3, "at": 1.0, "dur": 1.0}}]}]));
        none(&becomes, "group", "a component in the changed scene");
        let with_shader = edited(&p, serde_json::json!([{"op": "add", "scene": "s3", "id": "fx", "kind": "shader", "function": "plasma"}]));
        let c = Compiled::new(&with_shader);
        let moved = edited(&with_shader, serde_json::json!([{"op": "set", "target": "title.transform.position", "value": [1, 2]}]));
        assert!(c.with_layer_changed(&moved, "title").is_none(), "a project with a shader layer");
        let becomes = edited(&p, serde_json::json!([{"op": "set", "target": "group.layers", "value": [{"id": "dot", "kind": "shader", "function": "plasma"}]}]));
        none(&becomes, "group", "Slang in the changed scene");
    }

    #[test]
    fn frames_evaluate_in_paint_order() {
        let c = Compiled::new(&project());
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        let f = c.frame(0.25);
        // box starts at beat 1 (0.5 s); the comp is visible.
        assert_eq!(f.layers.iter().map(|l| &*l.id).collect::<Vec<_>>(), vec!["dot"]);
        let dot = &f.layers[0];
        assert_eq!(dot.matrix.apply(0.0, 0.0), (110.0, 100.0));
        assert_eq!(dot.opacity, 0.5);
        let f = c.frame(3.0);
        assert_eq!(f.layers.len(), 3);
        assert_eq!(f.layers[0].matrix.apply(0.0, 0.0), (960.0, 540.0));
    }

    #[test]
    fn element_references_and_text_animators() {
        let c = Compiled::new(&project());
        let title = |t: f64| {
            c.frame(t).layers.into_iter().find(|l| &*l.id == "title").map(|l| match l.content {
                Content::Text(tx) => tx,
                _ => panic!(),
            })
        };
        assert!(title(0.9).is_none());
        let tx = title(1.0).unwrap();
        // H at its from state, second glyph not started yet.
        assert_eq!(tx.glyphs[0].opacity, 0.0);
        let tx = title(3.0).unwrap();
        assert!(tx.glyphs.iter().all(|g| g.opacity == 1.0 && g.y == 0.0));
        // Space has no glyph unit and stays identity.
        assert_eq!(tx.pivots[2], u32::MAX);
    }

    #[test]
    fn spatial_order_becomes_a_sweep() {
        let mut p = Project::new(320, 180, Fps::whole(30), 2.0);
        let scene: Scene = serde_json::from_value(serde_json::json!({"id": "s", "layers": [
            {"id": "t", "kind": "text", "text": "AB CD", "weight": 2, "stroke": {"color": "#f00", "width": 3, "align": "center"},
             "edge": {"angle": 45},
             "animators": [
                {"at": 0.5, "order": {"axis": "y", "from": "end", "feather": 0.25}, "stagger": "2f", "dur": "4f", "from": {"opacity": 0}},
                {"at": 0, "order": "reverse", "from": {"y": 10}, "dur": "4f"}]},
            {"id": "bad", "kind": "text", "text": "X", "animators": [{"at": 0, "order": {"axis": "x", "radial": [0.5, 0.5]}}]}
        ]}))
        .unwrap();
        p.scenes.push(scene);
        let c = Compiled::new(&p);
        assert_eq!(c.errors.len(), 1, "{:?}", c.errors);
        assert!(c.errors[0].contains("bad.animators.0.order"), "{:?}", c.errors);
        let f = c.frame(0.6);
        let Content::Text(tx) = &f.layers[0].content else { panic!() };
        assert_eq!(tx.weight, 2.0);
        assert_eq!(tx.stroke, Some((Color::parse("#f00").unwrap(), 3.0, StrokeAlign::Center)));
        assert_eq!(tx.edge, Some((Color::WHITE, 3.0, 45.0)));
        // The spatial animator is handed to the renderer, not applied here.
        assert_eq!(tx.sweeps.len(), 1);
        let sw = &tx.sweeps[0];
        assert_eq!(sw.order.axis, Some(Axis::Named(AxisName::Y)));
        assert_eq!(sw.order.from, SweepFrom::End);
        assert!((sw.elapsed - 0.1).abs() < 1e-9);
        // Four glyphs: the last starts 3 × 2 f after the first.
        assert!((sw.span - 0.2).abs() < 1e-9, "{}", sw.span);
        assert!(tx.glyphs.iter().all(|g| g.opacity == 1.0));
        assert_eq!(tx.units.len(), 5);
        // Linear timing per position: position 0 is 3 of 4 frames in at
        // 0.6 s; position 1 hasn't started.
        let lin = Sweep { curve: Curve::Linear, ..sw.clone() };
        assert!((lin.values(0.0)[4] - 0.75).abs() < 1e-9);
        assert_eq!(lin.values(1.0)[4], 0.0);
        assert!((lin.values(0.25)[4] - 0.375).abs() < 1e-9);
        // The wipe front travels from −f/2 to 1 + f/2 over span + dur.
        let at = |elapsed: f64| Sweep { elapsed, ..lin.clone() }.front();
        assert!((at(0.0) + 0.125).abs() < 1e-9);
        assert!((at(0.2 + 4.0 / 30.0) - 1.125).abs() < 1e-9);
        // The index-ordered animator still applies per glyph.
        let f = c.frame(0.0);
        let Content::Text(tx) = &f.layers[0].content else { panic!() };
        assert_eq!(tx.glyphs[4].y, 10.0);
    }

    #[test]
    fn stepped_layers_are_bit_identical_between_steps() {
        let c = Compiled::new(&project());
        let a = c.frame(1.0 + 1.0 / 30.0);
        let b = c.frame(1.0 + 2.0 / 30.0);
        let title = |f: &FrameState| f.layers.iter().find(|l| &*l.id == "title").cloned().unwrap();
        // 12 fps steps at 30 fps: frames 31 and 32 share a step.
        assert_eq!(Step { fps: 12.0, phase: 0.0 }.quantize(1.0 + 1.0 / 30.0), Step { fps: 12.0, phase: 0.0 }.quantize(1.0 + 2.0 / 30.0));
        assert_eq!(title(&a), title(&b));
    }

    #[test]
    fn errors_name_the_element() {
        let mut p = project();
        p.scenes[0].layers[0].common.time.start = Some("hit:2".into());
        let c = Compiled::new(&p);
        assert!(c.errors.iter().any(|e| e.contains("box") && e.contains("hit")), "{:?}", c.errors);
    }

    fn follow_project(layers: serde_json::Value) -> Project {
        let mut p = Project::new(1000, 1000, Fps::whole(30), 4.0);
        p.scenes.push(serde_json::from_value(serde_json::json!({"id": "s", "start": 0, "layers": layers})).unwrap());
        p
    }

    /// Where layer `id`'s origin lands on the canvas, and its x axis there.
    fn placed(c: &Compiled, t: f64, id: &str) -> ((f64, f64), (f64, f64)) {
        let f = c.frame(t);
        let m = f.layers.iter().find(|l| &*l.id == id).unwrap().matrix;
        let (o, x) = (m.apply(0.0, 0.0), m.apply(1.0, 0.0));
        (o, (x.0 - o.0, x.1 - o.1))
    }

    fn near(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn follow_rides_head_tail_and_fractions() {
        let c = Compiled::new(&follow_project(serde_json::json!([
            {"id": "line", "kind": "shape", "shape": "path", "d": "M 0 0 L 400 0", "stroke": {"color": "#fff", "width": 4},
             "transform": {"position": [100, 500]}, "trim": {"keys": [{"at": 0, "v": [0, 0]}, {"at": 2, "v": [0, 1]}]}},
            {"id": "band", "kind": "shape", "shape": "path", "d": "M 0 0 L 400 0", "stroke": {"color": "#fff", "width": 4},
             "transform": {"position": [100, 700]}, "trim": [0.25, 0.75]},
            {"id": "head", "kind": "shape", "shape": "ring", "size": 20, "fill": "#fff", "transform": {"position": [999, 999]}, "follow": {"layer": "line"}},
            {"id": "tail", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff", "follow": {"layer": "band", "at": "tail"}},
            {"id": "head2", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff", "follow": {"layer": "band", "at": "head", "offset": [0, -30]}},
            {"id": "frac", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff",
             "follow": {"layer": "line", "at": {"keys": [{"at": 0, "v": 0}, {"at": 2, "v": 1}]}}}
        ])));
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        for (t, x) in [(0.0, 100.0), (0.5, 200.0), (1.0, 300.0), (1.5, 400.0), (2.0, 500.0), (3.0, 500.0)] {
            assert!(near(placed(&c, t, "head").0, (x, 500.0)), "head at {t}: {:?}", placed(&c, t, "head"));
            assert!(near(placed(&c, t, "frac").0, (x, 500.0)), "fraction at {t}");
        }
        assert!(near(placed(&c, 1.0, "tail").0, (200.0, 700.0)));
        assert!(near(placed(&c, 1.0, "head2").0, (400.0, 670.0)), "offset in canvas axes without rotate");
    }

    #[test]
    fn follow_uses_the_targets_full_transform_and_turns_with_it() {
        // Parent turned 90° clockwise; the path scaled 2× about its anchor.
        let c = Compiled::new(&follow_project(serde_json::json!([
            {"id": "p", "kind": "shape", "shape": "circle", "size": 1, "fill": "#00000000", "transform": {"position": [500, 500], "rotation": 90}},
            {"id": "path", "kind": "shape", "shape": "path", "d": "M 0 0 L 100 0", "stroke": {"color": "#fff", "width": 4}, "parent": "p",
             "transform": {"position": [10, 0], "scale": 2, "anchor": [50, 0]}, "trim": [0, 0.75]},
            {"id": "arrow", "kind": "shape", "shape": "polygon", "sides": 3, "size": 20, "fill": "#fff",
             "transform": {"rotation": 10}, "follow": {"layer": "path", "rotate": true, "offset": [0, -20]}}
        ])));
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        // Head (75, 0) → ((75 − 50)·2 + 10, 0) = (60, 0) → turned: (0, 60) → (500, 560);
        // the offset turns with the path: (0, −20) → (20, 0).
        let (o, x) = placed(&c, 0.0, "arrow");
        assert!(near(o, (520.0, 560.0)), "{o:?}");
        // Path direction (down) plus its own 10°.
        let (s, k) = crate::dm::sin_cos(100f64.to_radians());
        assert!(near(x, (k, s)), "{x:?}");
    }

    #[test]
    fn follow_tracks_a_morphing_path_and_stepped_time() {
        let c = Compiled::new(&follow_project(serde_json::json!([
            {"id": "m", "kind": "shape", "shape": "path", "stroke": {"color": "#fff", "width": 4},
             "d": {"keys": [{"at": 0, "v": "M 0 0 L 100 0"}, {"at": 2, "v": "M 0 100 L 100 100"}]}},
            {"id": "a", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff", "follow": {"layer": "m", "at": 0.5}},
            {"id": "stepped", "kind": "shape", "shape": "path", "d": "M 0 0 L 300 0", "stroke": {"color": "#fff", "width": 4},
             "time": {"step_fps": 10}, "trim": {"keys": [{"at": 0, "v": [0, 0]}, {"at": 3, "v": [0, 1]}]}},
            {"id": "b", "kind": "shape", "shape": "circle", "size": 10, "fill": "#fff", "follow": {"layer": "stepped"}}
        ])));
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        assert!(near(placed(&c, 1.0, "a").0, (50.0, 50.0)), "{:?}", placed(&c, 1.0, "a"));
        // The stepped stroke holds 0.3 s → its head (and the follower) hold too.
        assert!(near(placed(&c, 0.31, "b").0, (30.0, 0.0)));
        assert!(near(placed(&c, 0.39, "b").0, (30.0, 0.0)));
        assert!(near(placed(&c, 0.41, "b").0, (40.0, 0.0)));
    }

    #[test]
    fn follow_errors_name_the_problem() {
        let errors = |layers| Compiled::new(&follow_project(layers)).errors;
        let e = errors(serde_json::json!([{"id": "a", "kind": "shape", "shape": "circle", "follow": {"layer": "nope"}}]));
        assert!(e.iter().any(|e| e.contains("a.follow: no sibling layer 'nope'")), "{e:?}");
        let e = errors(serde_json::json!([
            {"id": "dot", "kind": "shape", "shape": "circle"},
            {"id": "a", "kind": "shape", "shape": "circle", "follow": {"layer": "dot"}}
        ]));
        assert!(e.iter().any(|e| e.contains("a.follow: 'dot' is not a path layer")), "{e:?}");
        let e = errors(serde_json::json!([
            {"id": "path", "kind": "shape", "shape": "path", "d": "M 0 0 L 10 0", "parent": "a"},
            {"id": "a", "kind": "shape", "shape": "circle", "follow": {"layer": "path"}}
        ]));
        assert!(e.iter().any(|e| e.contains("a.follow") && e.contains("cycle")), "{e:?}");
        let bad: std::result::Result<Layer, _> = Layer::from_json(serde_json::json!({"id": "a", "kind": "shape", "shape": "circle", "follow": {"layer": "p", "at": "middle"}}));
        assert!(bad.unwrap_err().contains("\"head\", \"tail\" or a fraction"));
    }

    #[test]
    fn scene_cut_on_marker_leads_one_frame() {
        let mut p = project();
        p.scenes[0].start = "beat:2".into();
        let c = Compiled::new(&p);
        assert!((c.scenes[0].start - (1.0 - 1.0 / 30.0)).abs() < 1e-12);
    }

    #[test]
    fn screen_layers_ignore_the_camera() {
        let mut p = Project::new(640, 360, Fps::whole(30), 2.0);
        p.scenes.push(serde_json::from_value(serde_json::json!({"id": "s1",
            "camera": {"zoom": {"keys": [{"at": 0, "v": 1}, {"at": 2, "v": 1.6}]}, "orbit": {"keys": [{"at": 0, "v": [0, 0]}, {"at": 2, "v": [25, 10]}]},
                       "dolly": {"keys": [{"at": 0, "v": 0}, {"at": 2, "v": 200}]}},
            "layers": [
                {"id": "card", "kind": "shape", "shape": "rect", "fill": "#fff", "three_d": true, "transform": {"position": [320, 180]}},
                {"id": "flat", "kind": "shape", "shape": "rect", "fill": "#fff", "transform": {"position": [100, 60]}},
                {"id": "title", "kind": "shape", "shape": "rect", "fill": "#fff", "space": "screen", "transform": {"position": [100, 60]}}]}))
        .unwrap());
        let c = Compiled::new(&p);
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        let at = |t: f64, id: &str| c.frame(t).layers.iter().find(|l| l.id.as_ref() == id).map(|l| l.matrix.apply(0.0, 0.0)).unwrap();
        // The world layers move with the camera; the screen layer stays put.
        assert!((at(0.0, "flat").0 - at(1.9, "flat").0).abs() > 10.0);
        assert_eq!(at(0.0, "title"), (100.0, 60.0));
        assert_eq!(at(1.9, "title"), (100.0, 60.0));
    }
}
