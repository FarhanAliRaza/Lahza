//! Footage: video files and image sequences as per-frame textures.
//!
//! Each video source keeps one ffmpeg process streaming raw RGBA from the
//! last position: playback and export read frames in order (no seeking),
//! a jump backwards or far ahead restarts the stream at the new time
//! (scrubbing). Recently used frames stay in a small cache, so held
//! frames, stepped layers and motion-blur sub-samples cost nothing.
//!
//! Frames go into a per-frame texture pool (`dynamic`) that is rebuilt for
//! every output frame and uploaded to its own GPU buffer, so footage never
//! fills the static image pool.

use crate::images::{pack, Texture};
use lahza_motion_core::compile::{Content, FrameState, LayerState};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Longest side decoded; larger footage is scaled down by ffmpeg.
const MAX_SIDE: u32 = 3840;
/// Frames kept per source.
const CACHE_FRAMES: usize = 24;
/// Image sequences can have hundreds of shots. Share one cache between
/// them, bounded by bytes as well as by frame count.
const SEQUENCE_BYTES: usize = 256 << 20;
/// Leave room for the decoder's own scratch space and the current frame.
const PREFETCH_BYTES: usize = 128 << 20;
/// Reading ahead this many frames is cheaper than a restart.
const MAX_SKIP: i64 = 48;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub frames: u64,
    pub has_audio: bool,
    pub has_alpha: bool,
    pub codec: String,
    /// "video" or "sequence".
    pub kind: &'static str,
}

/// Probes a video file with ffprobe.
/// Duration and whether there is sound, for any audio or video file
/// (`probe` needs a video stream).
pub fn probe_sound(path: &Path) -> Result<(f64, bool), String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type:format=duration", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("cannot run ffprobe (install ffmpeg): {e}"))?;
    if !out.status.success() {
        return Err(format!("{}: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let has_audio = v["streams"].as_array().is_some_and(|s| s.iter().any(|s| s["codec_type"] == "audio"));
    let duration = v["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).unwrap_or(0.0);
    Ok((duration, has_audio))
}

pub fn probe(path: &Path) -> Result<MediaInfo, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_streams", "-show_format", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("cannot run ffprobe (install ffmpeg): {e}"))?;
    if !out.status.success() {
        return Err(format!("{}: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let video = streams.iter().find(|s| s["codec_type"] == "video").ok_or_else(|| format!("{} has no video stream", path.display()))?;
    let rate = |s: &str| -> f64 {
        let (n, d) = s.split_once('/').unwrap_or((s, "1"));
        let (n, d) = (n.parse::<f64>().unwrap_or(0.0), d.parse::<f64>().unwrap_or(1.0));
        if d > 0.0 { n / d } else { 0.0 }
    };
    let mut fps = rate(video["avg_frame_rate"].as_str().unwrap_or("0/1"));
    if !(fps > 0.0 && fps < 1000.0) {
        fps = rate(video["r_frame_rate"].as_str().unwrap_or("30/1"));
    }
    let duration = video["duration"].as_str().or(v["format"]["duration"].as_str()).and_then(|d| d.parse::<f64>().ok()).unwrap_or(0.0);
    let pix = video["pix_fmt"].as_str().unwrap_or("");
    let codec = video["codec_name"].as_str().unwrap_or("").to_string();
    let alpha_tag = video["tags"]["alpha_mode"].as_str() == Some("1") || video["tags"]["ALPHA_MODE"].as_str() == Some("1");
    let has_alpha = alpha_tag || pix.contains('a') && (pix.starts_with("yuva") || pix.starts_with("rgba") || pix.starts_with("argb") || pix.starts_with("bgra") || pix.starts_with("gbrap") || pix.starts_with("pal8") || pix == "ya8" || pix.starts_with("ya16"));
    Ok(MediaInfo {
        width: video["width"].as_u64().unwrap_or(0) as u32,
        height: video["height"].as_u64().unwrap_or(0) as u32,
        fps: if fps > 0.0 { fps } else { 30.0 },
        duration,
        frames: video["nb_frames"].as_str().and_then(|n| n.parse().ok()).unwrap_or((duration * fps).round() as u64),
        has_audio: streams.iter().any(|s| s["codec_type"] == "audio"),
        has_alpha,
        codec,
        kind: "video",
    })
}

/// An image sequence: `name_####.png` (Blender's `#` padding) or a folder.
fn sequence_frames(root: &Path, src: &str) -> Option<Vec<PathBuf>> {
    let path = root.join(src);
    let mut files: Vec<PathBuf> = if path.is_dir() {
        std::fs::read_dir(&path).ok()?.flatten().map(|e| e.path()).filter(|p| is_image(p)).collect()
    } else if src.contains('#') {
        let file = Path::new(src).file_name()?.to_str()?;
        let dir = root.join(Path::new(src).parent().unwrap_or(Path::new("")));
        let (prefix, rest) = file.split_at(file.find('#')?);
        let hashes = rest.chars().take_while(|c| *c == '#').count();
        let suffix = &rest[hashes..];
        std::fs::read_dir(&dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                n.len() >= prefix.len() + suffix.len()
                    && n.starts_with(prefix)
                    && n.ends_with(suffix)
                    && n[prefix.len()..n.len() - suffix.len()].chars().all(|c| c.is_ascii_digit())
                    && n.len() - prefix.len() - suffix.len() >= hashes
            })
            .collect()
    } else {
        return None;
    };
    // Natural order by the frame number.
    files.sort_by_key(|p| {
        let n = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let digits: String = n.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
        (digits.parse::<u64>().unwrap_or(0), n.to_string())
    });
    (!files.is_empty()).then_some(files)
}

fn is_image(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "exr" | "tif" | "tiff" | "bmp" | "tga")
    )
}

struct Stream {
    child: Child,
    out: ChildStdout,
    /// Frame index the next read returns.
    next: i64,
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Video {
    path: PathBuf,
    info: MediaInfo,
    /// Decoded size.
    w: u32,
    h: u32,
    stream: Option<Stream>,
    alpha_decoder: bool,
}

enum Source {
    Video(Box<Video>),
    /// The last decoded size (including mip levels) estimates the space
    /// required for each upcoming frame of this particular sequence.
    Sequence { frames: Vec<PathBuf>, texels: usize },
    Missing,
}

/// A decoded sequence frame, ready to append to any frame's texture pool.
struct Picture {
    texture: Texture,
    pixels: Vec<u32>,
}

fn read_picture(path: &Path) -> image::ImageResult<Picture> {
    let image = image::open(path)?;
    let (w, h) = (image.width(), image.height());
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4 / 3 + 16);
    let texture = match image {
        // A rendered RGB plate has no alpha to premultiply. Pack it
        // directly, avoiding an extra full-frame RGBA conversion.
        image::DynamicImage::ImageRgb8(rgb) => {
            pixels.extend(rgb.as_raw().chunks_exact(3).map(|p| pack([p[0], p[1], p[2], 255])));
            append_mips(&mut pixels, 0, w, h)
        }
        other => place(&mut pixels, &other.into_rgba8()),
    };
    Ok(Picture { texture, pixels })
}

#[derive(Default)]
struct Sequences {
    cache: VecDeque<(PathBuf, Picture)>,
    readers: Option<rayon::ThreadPool>,
    pending: HashMap<PathBuf, ReadAhead>,
    /// The first picture lends its allocation to the dynamic pool. Only
    /// its original prefix goes back in the cache at the next frame.
    active: Option<(PathBuf, Texture, usize)>,
}

struct ReadAhead {
    texels: usize,
    result: mpsc::Receiver<image::ImageResult<Picture>>,
}

impl Drop for Sequences {
    fn drop(&mut self) {
        // Cancellation or an encode error can leave a few reads in flight.
        self.finish_reads();
    }
}

impl Sequences {
    fn finish_reads(&mut self) {
        for (_, job) in self.pending.drain() {
            let _ = job.result.recv();
        }
    }
    fn prefetch(&mut self, path: &Path, texels: usize, limit: usize) {
        if texels == 0 || self.pending.len() >= limit
            || self.pending.values().map(|read| read.texels).sum::<usize>() + texels > PREFETCH_BYTES / 4
            || self.pending.contains_key(path)
            || self.active.as_ref().is_some_and(|(p, ..)| p == path)
            || self.cache.iter().any(|(p, _)| p == path)
        {
            return;
        }
        // Use a separate pool: the compositor may be blocking on a read.
        if self.readers.is_none() {
            self.readers = rayon::ThreadPoolBuilder::new().num_threads(limit).build().ok();
        }
        let Some(readers) = &self.readers else { return };
        let (tx, rx) = mpsc::channel();
        let file = path.to_owned();
        readers.spawn(move || {
            if let Ok(result) = std::panic::catch_unwind(|| read_picture(&file)) {
                let _ = tx.send(result);
            }
        });
        self.pending.insert(path.to_owned(), ReadAhead { texels, result: rx });
    }

    fn get(&mut self, path: &Path, decoded: &mut u64) -> image::ImageResult<Picture> {
        if let Some(index) = self.cache.iter().position(|(p, _)| p == path) {
            return Ok(self.cache.remove(index).unwrap().1);
        }
        let picture = match self.pending.remove(path) {
            Some(job) => job.result.recv().map_err(|_| std::io::Error::other("image decoder stopped"))??,
            None => read_picture(path)?,
        };
        *decoded += 1;
        Ok(picture)
    }

    fn remember(&mut self, path: PathBuf, picture: Picture) {
        if picture.pixels.capacity() > SEQUENCE_BYTES / 4 {
            return;
        }
        self.cache.push_back((path, picture));
        let mut texels: usize = self.cache.iter().map(|(_, image)| image.pixels.capacity()).sum();
        while self.cache.len() > 1 && (self.cache.len() > CACHE_FRAMES || texels > SEQUENCE_BYTES / 4) {
            texels -= self.cache.pop_front().unwrap().1.pixels.capacity();
        }
    }
}

pub struct Footage {
    root: Option<PathBuf>,
    sources: HashMap<String, Source>,
    cache: HashMap<String, VecDeque<(i64, Arc<image::RgbaImage>)>>,
    sequences: Sequences,
    /// This output frame's textures (rebuilt every frame).
    pub dynamic: Vec<u32>,
    placed: HashMap<(String, i64), Texture>,
    pub warnings: Vec<String>,
    pub decoded: u64,
    pub seeks: u64,
    pub(crate) decoding: Duration,
    pub(crate) placing: Duration,
}

impl Footage {
    pub fn new(root: Option<&Path>) -> Self {
        Self {
            root: root.map(Path::to_path_buf),
            sources: HashMap::new(),
            cache: HashMap::new(),
            sequences: Sequences::default(),
            dynamic: Vec::new(),
            placed: HashMap::new(),
            warnings: Vec::new(),
            decoded: 0,
            seeks: 0,
            decoding: Duration::ZERO,
            placing: Duration::ZERO,
        }
    }

    /// Starts a new output frame: the dynamic pool is rebuilt.
    pub fn begin_frame(&mut self) {
        if let Some((path, texture, len)) = self.sequences.active.take() {
            let mut pixels = std::mem::take(&mut self.dynamic);
            pixels.truncate(len);
            self.sequences.remember(path, Picture { texture, pixels });
        } else {
            self.dynamic.clear();
        }
        self.placed.clear();
    }

    /// All queued samples have been submitted. A read that was never
    /// consumed (e.g. a hidden matte) should not occupy a slot in the
    /// next shot or report an error for a file we did not draw.
    pub(crate) fn finish_reads(&mut self) {
        self.sequences.finish_reads();
    }

    /// Read only images requested by upcoming export samples. Use the
    /// evaluated source time, including remapping, looping and frame skips.
    /// Let the first actual draw discover a source: looking ahead should
    /// never probe a movie, start its stream or report a missing file.
    pub(crate) fn prefetch(&mut self, states: &[FrameState], limit: usize) -> bool {
        fn layer(footage: &mut Footage, l: &LayerState, limit: usize) {
            if l.opacity <= 0.0 || footage.sequences.pending.len() >= limit {
                return;
            }
            match &l.content {
                Content::Video(v) => {
                    if let Some(Source::Sequence { frames, texels }) = footage.sources.get(&*v.src) {
                        let index = sequence_index(v.source_time, v.fps, v.looped, v.trim, frames.len());
                        footage.sequences.prefetch(&frames[index], *texels, limit);
                    }
                }
                Content::Group(children) => {
                    for child in children {
                        layer(footage, child, limit);
                    }
                }
                _ => {}
            }
            if let Some(matte) = l.matte.as_ref().and_then(|m| m.source.as_ref()) {
                layer(footage, matte, limit);
            }
        }
        let before = self.sequences.pending.len();
        if before < limit && !self.sources.is_empty() {
            for l in states.iter().flat_map(|s| &s.layers) {
                layer(self, l, limit);
            }
        }
        self.sequences.pending.len() > before
    }

    fn root(&self) -> PathBuf {
        self.root.clone().unwrap_or_else(|| PathBuf::from("."))
    }

    fn source(&mut self, src: &str) -> &mut Source {
        if !self.sources.contains_key(src) {
            let root = self.root();
            let source = if let Some(frames) = sequence_frames(&root, src) {
                Source::Sequence { frames, texels: 0 }
            } else {
                let path = root.join(src);
                match probe(&path) {
                    Ok(info) => {
                        let k = (MAX_SIDE as f64 / info.width.max(info.height).max(1) as f64).min(1.0);
                        let w = ((info.width as f64 * k).round() as u32).max(1);
                        let h = ((info.height as f64 * k).round() as u32).max(1);
                        // VP8/VP9 keep alpha in a side stream only libvpx decodes.
                        let alpha_decoder = info.has_alpha && (info.codec == "vp9" || info.codec == "vp8");
                        Source::Video(Box::new(Video { path, info, w, h, stream: None, alpha_decoder }))
                    }
                    Err(e) => {
                        self.warnings.push(format!("footage '{src}': {e}"));
                        Source::Missing
                    }
                }
            };
            self.sources.insert(src.to_string(), source);
        }
        self.sources.get_mut(src).unwrap()
    }

    /// Which source frames this output frame uses (frame-cache key).
    pub fn signature(&self) -> Vec<u8> {
        let mut keys: Vec<(&String, &i64)> = self.placed.keys().map(|(s, i)| (s, i)).collect();
        keys.sort();
        let mut out = Vec::new();
        for (s, i) in keys {
            out.extend_from_slice(s.as_bytes());
            out.extend_from_slice(&i.to_le_bytes());
        }
        out
    }

    /// Facts about a source (size, fps, duration, alpha, audio).
    pub fn info(&mut self, src: &str) -> Option<MediaInfo> {
        match self.source(src) {
            Source::Video(v) => Some(v.info.clone()),
            Source::Sequence { frames, .. } => {
                let n = frames.len();
                let first = frames[0].clone();
                let dims = image::image_dimensions(&first).ok()?;
                Some(MediaInfo {
                    width: dims.0,
                    height: dims.1,
                    fps: 0.0,
                    duration: 0.0,
                    frames: n as u64,
                    has_audio: false,
                    has_alpha: true,
                    codec: first.extension().and_then(|e| e.to_str()).unwrap_or("").into(),
                    kind: "sequence",
                })
            }
            Source::Missing => None,
        }
    }

    /// The texture for `src` at `source_time` seconds, placed in this
    /// frame's dynamic pool (`fps` is the rate of image sequences).
    pub fn frame(&mut self, src: &str, source_time: f64, looped: bool, trim: f64, seq_fps: f64) -> Option<Texture> {
        let (index, file) = match self.source(src) {
            Source::Video(v) => {
                let fps = v.info.fps;
                let count = (v.info.frames.max(1)) as i64;
                (time_to_index(source_time, fps, looped, trim, count).clamp(0, count - 1), None)
            }
            Source::Sequence { frames, .. } => {
                let i = sequence_index(source_time, seq_fps, looped, trim, frames.len());
                (i as i64, Some(frames[i].clone()))
            }
            Source::Missing => return None,
        };
        if let Some(t) = self.placed.get(&(src.to_string(), index)) {
            return Some(*t);
        }
        let started = Instant::now();
        let texture = if let Some(path) = file {
            let picture = self.sequences.get(&path, &mut self.decoded);
            let decoded = Instant::now();
            self.decoding += decoded - started;
            let picture = match picture {
                Ok(image) => image,
                Err(e) => {
                    self.warnings.push(format!("{}: {e}", path.display()));
                    return None;
                }
            };
            let texture = Texture { offset: self.dynamic.len() as u32, ..picture.texture };
            if let Some(Source::Sequence { texels, .. }) = self.sources.get_mut(src) {
                *texels = picture.pixels.len();
            }
            if self.dynamic.is_empty() {
                self.sequences.active = Some((path, texture, picture.pixels.len()));
                self.dynamic = picture.pixels;
            } else {
                self.dynamic.extend_from_slice(&picture.pixels);
                self.sequences.remember(path, picture);
            }
            self.placing += decoded.elapsed();
            texture
        } else {
            let image = self.decode(src, index);
            let decoded = Instant::now();
            self.decoding += decoded - started;
            let texture = place(&mut self.dynamic, image?.as_ref());
            self.placing += decoded.elapsed();
            texture
        };
        self.placed.insert((src.to_string(), index), texture);
        Some(texture)
    }

    fn cached(&self, src: &str, index: i64) -> Option<Arc<image::RgbaImage>> {
        self.cache.get(src)?.iter().find(|(i, _)| *i == index).map(|(_, f)| f.clone())
    }

    fn remember(&mut self, src: &str, index: i64, image: Arc<image::RgbaImage>) {
        let c = self.cache.entry(src.to_string()).or_default();
        c.push_back((index, image));
        while c.len() > CACHE_FRAMES {
            c.pop_front();
        }
    }

    fn decode(&mut self, src: &str, index: i64) -> Option<Arc<image::RgbaImage>> {
        if let Some(f) = self.cached(src, index) {
            return Some(f);
        }
        let image = match self.source(src) {
            Source::Video(v) => match read_video(v, index) {
                Some((frame, seeked)) => {
                    self.seeks += seeked as u64;
                    frame
                }
                // Past the real end (container frame counts can be off):
                // hold the last frame decoded.
                None => return self.cache.get(src).and_then(|c| c.iter().max_by_key(|(i, _)| *i).map(|(_, f)| f.clone())),
            },
            _ => return None,
        };
        self.decoded += 1;
        self.remember(src, index, image.clone());
        Some(image)
    }
}

fn sequence_index(t: f64, fps: f64, looped: bool, trim: f64, count: usize) -> usize {
    time_to_index(t, fps.max(1e-3), looped, trim, count as i64).clamp(0, count as i64 - 1) as usize
}

fn time_to_index(t: f64, fps: f64, looped: bool, trim: f64, count: i64) -> i64 {
    // A small epsilon keeps exact frame times on their own frame.
    let mut i = ((t * fps) + 1e-6).floor() as i64;
    if looped && count > 0 {
        let start = ((trim * fps) + 1e-6).floor() as i64;
        let len = (count - start.clamp(0, count - 1)).max(1);
        if i >= count {
            i = start + (i - start).rem_euclid(len);
        }
    }
    i
}

fn spawn(v: &Video, index: i64) -> Option<Stream> {
    let t = index as f64 / v.info.fps;
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-nostdin"]);
    if v.alpha_decoder {
        cmd.args(["-c:v", if v.info.codec == "vp8" { "libvpx" } else { "libvpx-vp9" }]);
    }
    // Seek a hair before the frame so rounding never lands one late.
    cmd.args(["-ss", &format!("{:.6}", (t - 0.25 / v.info.fps).max(0.0))]).arg("-i").arg(&v.path);
    let mut vf = format!("fps={}", v.info.fps);
    if v.w != v.info.width || v.h != v.info.height {
        vf.push_str(&format!(",scale={}:{}:flags=bicubic", v.w, v.h));
    }
    cmd.args(["-an", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-"]).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let out = child.stdout.take()?;
    Some(Stream { child, out, next: index })
}

/// Reads frame `index`, reusing the running stream when it is at or a
/// little before it. Returns the frame and whether a seek was needed.
fn read_video(v: &mut Video, index: i64) -> Option<(Arc<image::RgbaImage>, bool)> {
    let mut seeked = false;
    let usable = v.stream.as_ref().is_some_and(|s| s.next <= index && index - s.next <= MAX_SKIP);
    if !usable {
        v.stream = spawn(v, index);
        seeked = true;
    }
    let bytes = (v.w * v.h * 4) as usize;
    let mut buf = vec![0u8; bytes];
    loop {
        let s = v.stream.as_mut()?;
        if s.out.read_exact(&mut buf).is_err() {
            v.stream = None;
            return None;
        }
        let at = s.next;
        s.next += 1;
        if at == index {
            break;
        }
    }
    image::RgbaImage::from_raw(v.w, v.h, buf).map(|i| (Arc::new(i), seeked))
}

/// Premultiplies `img` into `pool` with a 2×2 box mip chain. Runs once
/// per decoded frame, so it stays in 8-bit integers (opaque video, the
/// common case, is copied as is).
fn place(pool: &mut Vec<u32>, img: &image::RgbaImage) -> Texture {
    let (w, h) = img.dimensions();
    let offset = pool.len() as u32;
    pool.reserve((w as usize * h as usize) * 4 / 3 + 16);
    pool.extend(img.as_raw().chunks_exact(4).map(|p| {
        let a = p[3] as u32;
        if a == 255 {
            pack([p[0], p[1], p[2], 255])
        } else {
            let m = |v: u8| ((v as u32 * a + 127) / 255) as u8;
            pack([m(p[0]), m(p[1]), m(p[2]), a as u8])
        }
    }));
    append_mips(pool, offset, w, h)
}

fn append_mips(pool: &mut Vec<u32>, offset: u32, w: u32, h: u32) -> Texture {
    let mut start = offset as usize;
    let (mut lw, mut lh) = (w, h);
    let mut levels = 1;
    while !(lw == 1 && lh == 1) && levels < 12 {
        let (nw, nh) = ((lw / 2).max(1), (lh / 2).max(1));
        let end = pool.len();
        pool.resize(end + (nw * nh) as usize, 0);
        let (prev, next) = pool.split_at_mut(end);
        let level = &prev[start..];
        for (y, row) in next.chunks_exact_mut(nw as usize).enumerate() {
            let first = y * 2 * lw as usize;
            let second = first + if lh == 1 { 0 } else { lw as usize };
            let top = &level[first..first + lw as usize];
            let bottom = &level[second..second + lw as usize];
            if lw == 1 {
                row[0] = box_filter(top[0], top[0], bottom[0], bottom[0]);
            } else {
                for ((pixel, a), b) in row.iter_mut().zip(top.chunks_exact(2)).zip(bottom.chunks_exact(2)) {
                    *pixel = box_filter(a[0], a[1], b[0], b[1]);
                }
            }
        }
        start = end;
        lw = nw;
        lh = nh;
        levels += 1;
    }
    Texture { offset, width: w, height: h, levels, natural: [w, h] }
}

/// Average R/B and G/A in pairs. Four 8-bit samples plus rounding fit
/// independently in each 16-bit lane.
#[inline]
fn box_filter(a: u32, b: u32, c: u32, d: u32) -> u32 {
    const MASK: u32 = 0x00ff_00ff;
    let pair = |a, b, c, d| (((a & MASK) + (b & MASK) + (c & MASK) + (d & MASK) + 0x0002_0002) >> 2) & MASK;
    pair(a, b, c, d) | (pair(a >> 8, b >> 8, c >> 8, d >> 8) << 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_mips_match_independent_channels_at_the_edges() {
        for (w, h) in [(1, 1), (1, 17), (24, 1), (13, 10), (34, 33)] {
            let image = image::RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([(x * 57 + y) as u8, (y * 137) as u8, 255, [0, 1, 128, 254, 255][(x + y) as usize % 5]])
            });
            let mut actual = vec![0x1234_5678];
            let texture = place(&mut actual, &image);
            let mut level: Vec<[u8; 4]> = image.pixels().map(|p| {
                let mut rgba = p.0;
                for v in &mut rgba[..3] {
                    *v = ((*v as u32 * p[3] as u32 + 127) / 255) as u8;
                }
                rgba
            }).collect();
            let mut expected = vec![0x1234_5678];
            let (mut width, mut height) = (w, h);
            let mut levels = 0;
            loop {
                levels += 1;
                expected.extend(level.iter().map(|&rgba| pack(rgba)));
                if width == 1 && height == 1 {
                    break;
                }
                let mut next = Vec::new();
                for y in 0..(height / 2).max(1) {
                    for x in 0..(width / 2).max(1) {
                        next.push(std::array::from_fn(|channel| {
                            let mut sum = 0u32;
                            for dy in 0..2 {
                                for dx in 0..2 {
                                    let i = (2 * y + dy).min(height - 1) * width + (2 * x + dx).min(width - 1);
                                    sum += level[i as usize][channel] as u32;
                                }
                            }
                            ((sum + 2) / 4) as u8
                        }));
                    }
                }
                level = next;
                width = (width / 2).max(1);
                height = (height / 2).max(1);
            }
            assert_eq!(texture.offset, 1);
            assert_eq!(texture.levels, levels);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn sequence_reads_are_ordered_by_the_draw_and_only_report_used_files() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let files = (0..4).map(|n| dir.join(format!("p{n}.png"))).collect::<Vec<_>>();
        for (n, path) in files.iter().take(3).enumerate() {
            image::RgbaImage::from_pixel(9, 17, image::Rgba([n as u8, 20, 30, 255])).save(path).unwrap();
        }
        std::fs::write(&files[3], b"broken").unwrap();
        let mut f = Footage::new(Some(dir));
        f.sequences.prefetch(&files[2], 200, 2);
        f.sequences.prefetch(&files[0], PREFETCH_BYTES / 4, 2);
        assert_eq!(f.sequences.pending.len(), 1, "read-ahead also respects its byte budget");
        f.sequences.prefetch(&files[3], 200, 2);
        f.sequences.prefetch(&files[0], 200, 2);
        assert_eq!(f.sequences.pending.len(), 2);
        let frame = |f: &mut Footage, i| f.frame("p#.png", i as f64, false, 0.0, 1.0).unwrap();
        let a = frame(&mut f, 2);
        let size = f.dynamic.len();
        assert_eq!(a, frame(&mut f, 2));
        let b = frame(&mut f, 0);
        assert_eq!(b.offset as usize, size);
        assert_eq!(f.dynamic[0], pack([2, 20, 30, 255]));
        assert_eq!(f.dynamic[size], pack([0, 20, 30, 255]));
        f.begin_frame();
        assert_eq!(frame(&mut f, 0).offset, 0);
        assert_eq!(frame(&mut f, 2).offset as usize, size);
        assert_eq!(f.dynamic.len(), 2 * size);
        assert_eq!(f.dynamic[size], pack([2, 20, 30, 255]));
        assert_eq!(f.decoded, 2);
        assert!(f.warnings.is_empty());
        assert!(f.frame("p#.png", 3.0, false, 0.0, 1.0).is_none());
        assert!(f.warnings[0].contains("p3.png"));
        f.sequences.prefetch(&files[3], 200, 2);
        assert_eq!(f.sequences.pending.len(), 1);
        f.finish_reads();
        assert!(f.sequences.pending.is_empty());
        assert_eq!(f.warnings.len(), 1, "unused read errors stay silent");
    }

    #[test]
    fn looping_and_holding() {
        assert_eq!(time_to_index(0.0, 30.0, false, 0.0, 10), 0);
        assert_eq!(time_to_index(1.0 / 30.0, 30.0, false, 0.0, 10), 1);
        assert_eq!(time_to_index(0.5, 30.0, true, 0.0, 10), 5);
        // Loop region is frames 3..9: frame 12 wraps to 5.
        assert_eq!(time_to_index(12.0 / 30.0, 30.0, true, 0.1, 10), 5);
    }
}
