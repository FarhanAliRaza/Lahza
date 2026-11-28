"""The opening of "Olga of Kyiv" (shots S01–S03) as a HyperFrames
composition: the same shots, acting, camera, voice, captions and sound as
the Lahza engine build, translated to SVG + GSAP so the two can be compared.

    python3 hyperframes.py OUT_DIR HF_PROJECT_DIR

OUT_DIR is the film folder (manifest.json, vo/, olga.lahza with its sfx);
writes HF_PROJECT_DIR/index.html, copies audio, and the GSAP build.

Translation: each engine layer becomes an SVG group (position → outer
translate, rotation/scale → a pose group about the pivot, anchor → an inner
translate), path layers become filled ink outlines (the same dip-pen
algorithm as the engine, in Python), track mattes become clip paths, blurs
and rim light become SVG filters, and every animated key becomes a GSAP
tween on one paused timeline. Line boil is SVG turbulence whose seed steps
12 times a second.
"""
import html
import json
import math
import os
import random
import shutil
import sys

OUT = os.path.abspath(sys.argv[1])
HF = os.path.abspath(sys.argv[2])
sys.argv = [sys.argv[0], OUT, "build"]
import film  # noqa: E402  (timing, shots and stage from the engine build)
from kit import seed_of  # noqa: E402

W, H, FPS = 1080, 1920, 30
SHOTS = film.SHOTS[:3]
END = round(SHOTS[2]["t1"] - 2 / 30, 3)  # before S03's whip out

# ----------------------------------------------------------- geometry ----


def catmull(points, closed, smooth=1.0, steps=10):
    n = len(points)
    if n < 2:
        return [tuple(p) for p in points]
    at = lambda i: points[i % n] if closed else points[max(0, min(n - 1, i))]
    out = []
    segs = n if closed else n - 1
    k = smooth / 6.0
    for i in range(segs):
        p0, p1, p2, p3 = at(i - 1), at(i), at(i + 1), at(i + 2)
        c1 = (p1[0] + (p2[0] - p0[0]) * k, p1[1] + (p2[1] - p0[1]) * k)
        c2 = (p2[0] - (p3[0] - p1[0]) * k, p2[1] - (p3[1] - p1[1]) * k)
        for s in range(steps):
            t = s / steps
            u = 1 - t
            out.append((u ** 3 * p1[0] + 3 * u * u * t * c1[0] + 3 * u * t * t * c2[0] + t ** 3 * p2[0],
                        u ** 3 * p1[1] + 3 * u * u * t * c1[1] + 3 * u * t * t * c2[1] + t ** 3 * p2[1]))
    out.append(tuple(at(segs)) if not closed else tuple(points[0]))
    return out


def parse_ml(d):
    """Subpaths of simple M/L/Z path data: [(points, closed)]."""
    toks = d.replace(",", " ").split()
    subs, cur, i = [], None, 0
    while i < len(toks):
        t = toks[i]
        if t in ("M", "L"):
            p = (float(toks[i + 1]), float(toks[i + 2]))
            if t == "M":
                cur = [[p], False]
                subs.append(cur)
            else:
                cur[0].append(p)
            i += 3
        elif t == "Z":
            cur[1] = True
            i += 1
        else:
            i += 1
    return [(pts, c) for pts, c in subs]


def noise1(x, seed, period=0):
    i = math.floor(x)
    f = x - i

    def h(k):
        k = k % period if period > 0 else k
        return random.Random((k * 73856093) ^ (seed * 19349663)).random() * 2 - 1
    a, b = h(i), h(i + 1)
    return a + (b - a) * (f * f * (3 - 2 * f))


def densify(line, step):
    pts, s, acc = [line[0]], [0.0], 0.0
    for a, b in zip(line, line[1:]):
        l = math.hypot(b[0] - a[0], b[1] - a[1])
        n = max(1, min(400, math.ceil(l / step)))
        for k in range(1, n + 1):
            t = k / n
            pts.append((a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t))
            s.append(acc + l * t)
        acc += l
    return pts, s


def normals(pts, closed):
    n = len(pts)
    out = []
    for i in range(n):
        a = pts[(i - 1) % n] if closed else pts[max(0, i - 1)]
        b = pts[(i + 1) % n] if closed else pts[min(n - 1, i + 1)]
        dx, dy = b[0] - a[0], b[1] - a[1]
        l = math.hypot(dx, dy) or 1
        out.append((-dy / l, dx / l))
    return out


def ink_outline(line, width, ink, closed):
    """The engine's dip-pen outline (path.rs ink_outline), in Python."""
    step = max(0.3, min(width * 1.5, ink.get("wobble_scale", 36) / 5, ink.get("pressure_scale", 48) / 5))
    pts, s = densify(line, step)
    total = s[-1]
    if total < 1e-6:
        return []
    if closed:
        pts, s = pts[:-1], s[:-1]
    nrm = normals(pts, closed)
    seed = ink.get("seed", 0)
    ps, ws = ink.get("pressure_scale", 48), ink.get("wobble_scale", 36)

    def coord(sv, scale):
        if closed:
            cells = max(3, round(total / scale))
            return sv / total * cells, cells
        return sv / scale, 0
    taper = ink.get("taper", [14, 14])
    t0, t1 = min(taper[0], total * 0.45), min(taper[1], total * 0.45)
    ease = lambda u: 1 - (1 - max(0, min(1, u))) ** 2
    left, right = [], []
    for p, n, sv in zip(pts, nrm, s):
        x, per = coord(sv, ps)
        w = width * max(0, 1 + ink.get("pressure", 0.4) * noise1(x, seed, per))
        if not closed:
            if t0 > 0:
                w *= ease(sv / t0)
            if t1 > 0:
                w *= ease((total - sv) / t1)
        x, per = coord(sv, ws)
        off = ink.get("wobble", 0.6) * noise1(x, seed ^ 0x5bd1, per)
        c = (p[0] + n[0] * off, p[1] + n[1] * off)
        left.append((c[0] + n[0] * w / 2, c[1] + n[1] * w / 2))
        right.append((c[0] - n[0] * w / 2, c[1] - n[1] * w / 2))
    if closed:
        return [left, right[::-1]]
    return [left + right[::-1]]


def roughen(pts, closed, rough):
    amount, scale, seed = rough.get("amount", 1.5), rough.get("scale", 24), rough.get("seed", 0)
    line = pts + ([pts[0]] if closed else [])
    dense, s = densify(line, max(0.5, scale / 5))
    total = s[-1] or 1
    if closed:
        dense, s = dense[:-1], s[:-1]
    nrm = normals(dense, closed)
    cells = max(3, round(total / scale))
    out = []
    for p, n, sv in zip(dense, nrm, s):
        k = amount * (noise1(sv / total * cells, seed, cells) if closed else noise1(sv / scale, seed))
        out.append((p[0] + n[0] * k, p[1] + n[1] * k))
    return out


def poly_d(polys):
    return " ".join("M" + " L".join(f"{x:.1f} {y:.1f}" for x, y in p) + " Z" for p in polys if len(p) >= 3)


# -------------------------------------------------------- translation ----

TL = []      # GSAP tween lines
DEFS = []    # SVG defs
_n = [0]

EASES = {"linear": "none", "push": "none", "in": "power3.in", "out": "power3.out", "in-out": "power3.inOut", "gesture": "power3.inOut",
         "zoom": "power2.inOut", "snap": "expo.out", "glide": "power3.out", "settle": "power2.out", "enter": "power4.out",
         "pop": "back.out(2)", "land": "back.out(1.4)", "squash": "elastic.out(1,0.4)", "bounce": "bounce.out", "slam": "power2.in"}
DUR = {"snap": 0.32, "glide": 0.68, "settle": 0.84, "enter": 0.4, "gesture": 0.28, "pop": 0.28, "land": 0.9, "squash": 0.9, "bounce": 1.2, "slam": 0.24, "zoom": 0.6}


def uid(p):
    _n[0] += 1
    return f"{p}{_n[0]}"


def dur_s(d):
    if d is None:
        return None
    if isinstance(d, (int, float)):
        return float(d)
    if isinstance(d, str) and d.endswith("f"):
        return float(d[:-1]) / FPS
    return float(d)


def static(prop, default):
    """A property's value at its start (keys → first key, base → base)."""
    if prop is None:
        return default
    if isinstance(prop, dict):
        if "keys" in prop:
            return prop["keys"][0]["v"]
        if "base" in prop:
            return prop["base"]
    return prop


def keys_to_tweens(sel, prop, conv, t_off=0.0):
    """GSAP tweens for an engine property's keys and wiggles."""
    if not isinstance(prop, dict):
        return
    ks_ = prop.get("keys", [])
    for a, b in zip(ks_, ks_[1:]):
        e = b.get("ease", "linear")
        if not isinstance(e, str):
            e = "linear"
        tb = float(b["at"])
        if e == "hold":
            TL.append(f'tl.set("{sel}", {json.dumps(conv(b["v"]))}, {tb:.3f});')
            continue
        d = dur_s(b.get("dur")) or (tb - float(a["at"]))
        d = max(1 / FPS, min(d, tb - float(a["at"])) if tb > float(a["at"]) else d)
        start = tb - d
        TL.append(f'tl.fromTo("{sel}", {json.dumps(conv(a["v"]))}, {json.dumps({**conv(b["v"]), "duration": round(d, 3), "ease": EASES.get(e, "none"), "immediateRender": False})}, {start:.3f});')


def wiggles(sel, prop, names, origin=False):
    """The engine's additive wiggles, on a group of their own (so they add to
    the keyed motion instead of fighting it): a deterministic sway per axis."""
    if not isinstance(prop, dict):
        return
    for add in prop.get("add", []):
        if add.get("type") != "wiggle":
            continue
        amp, hz = add.get("amp", 1), add.get("hz", 1)
        for j, key in enumerate(names):
            rate = hz * (1 + 0.23 * j)
            extra = ', svgOrigin: "0 0"' if origin else ""
            TL.append(f'tl.fromTo("{sel}", {{{key}: {-amp / 2:.2f}{extra}}}, {{{key}: {amp / 2:.2f}{extra}, duration: {0.5 / rate:.3f}, ease: "sine.inOut", yoyo: true, repeat: {int(END * rate * 2)}}}, 0);')


def layer_svg(L, scale=1.0, t_off=0.0, siblings=None):
    """SVG for an engine layer dict (and its tweens)."""
    lid = L.get("id") or uid("l")
    sid = lid.replace(".", "_")
    tf = L.get("transform", {}) or {}
    pos = static(tf.get("position"), [0, 0])
    anchor = static(tf.get("anchor"), [0, 0])
    sc = static(tf.get("scale"), [1, 1])
    sc = sc if isinstance(sc, list) else [sc, sc]
    rot = static(tf.get("rotation"), 0)
    op = static(tf.get("opacity"), 1)
    my_scale = scale * max(abs(sc[0]), abs(sc[1]), 1e-3)
    attrs = []
    if L.get("hidden"):
        return ""
    filt = []
    for e in L.get("effects", []) or []:
        if e["type"] == "blur":
            fid = uid("f")
            r = static(e.get("radius"), 0)
            DEFS.append(f'<filter id="{fid}" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="{r / max(scale, 1e-3):.2f}"/></filter>')
            filt.append(fid)
        elif e["type"] == "rim":
            fid = uid("r")
            ang = math.radians(static(e.get("angle"), -45))
            wpx = static(e.get("width"), 6) / max(scale, 1e-3)
            dx, dy = math.sin(ang) * wpx, -math.cos(ang) * wpx
            DEFS.append(f'<filter id="{fid}" x="-10%" y="-10%" width="120%" height="120%"><feOffset in="SourceAlpha" dx="{-dx:.2f}" dy="{-dy:.2f}" result="o"/>'
                        f'<feComposite in="SourceAlpha" in2="o" operator="out" result="edge"/><feGaussianBlur in="edge" stdDeviation="{wpx * 0.25:.2f}" result="soft"/>'
                        f'<feFlood flood-color="{e.get("color", "#ffffff")}" flood-opacity="{static(e.get("intensity"), 1)}"/><feComposite in2="soft" operator="in" result="rim"/>'
                        f'<feMerge><feMergeNode in="SourceGraphic"/><feMergeNode in="rim"/></feMerge></filter>')
            filt.append(fid)
        elif e["type"] == "directional_blur":
            fid = uid("w")
            DEFS.append(f'<filter id="{fid}" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur id="{fid}-b" stdDeviation="0 0"/></filter>')
            filt.append(fid)
            length = e.get("length")
            ang = static(e.get("angle"), 0)
            if isinstance(length, dict):
                horiz = ang == 0
                keys_to_tweens(f"#{fid}-b", length, lambda v, h=horiz: {"attr": {"stdDeviation": f"{v / 3:.1f} 0" if h else f"0 {v / 3:.1f}"}})
    clip = ""
    if L.get("matte") and siblings is not None:
        m = siblings.get(L["matte"]["layer"])
        if m:
            cid = uid("c")
            DEFS.append(f'<clipPath id="{cid}">{shape_svg(m, scale, as_clip=True)}</clipPath>')
            clip = f' clip-path="url(#{cid})"'
    inner = ""
    if L.get("kind") == "comp":
        kids = L.get("layers", [])
        mattes = {k["matte"]["layer"] for k in kids if k.get("matte")}
        sib = {k.get("id"): k for k in kids}
        inner = "".join(layer_svg(k, my_scale, t_off, sib) for k in kids if k.get("id") not in mattes)
    elif L.get("kind") == "shape":
        inner = shape_svg(L, my_scale)
    elif L.get("kind") == "text":
        return ""
    if L.get("time"):
        st = static(L["time"].get("start"), None)
        en = static(L["time"].get("end"), None)
        if st is not None:
            TL.append(f'tl.set("#{sid}", {{visibility: "hidden"}}, 0); tl.set("#{sid}", {{visibility: "visible"}}, {float(st):.3f});')
        if en is not None:
            TL.append(f'tl.set("#{sid}", {{visibility: "hidden"}}, {float(en):.3f});')
    fattr = "".join(f' filter="url(#{f})"' for f in filt[:1])
    inner_wrapped = inner
    for f in filt[1:]:
        inner_wrapped = f'<g filter="url(#{f})">{inner_wrapped}</g>'
    # outer: position + opacity; pose: rotation/scale about the pivot; inner: −anchor.
    TL.append(f'tl.set("#{sid}", {{x: {pos[0]}, y: {pos[1]}, opacity: {op}}}, 0); tl.set("#{sid}-p", {{rotation: {rot}, scaleX: {sc[0]}, scaleY: {sc[1]}, svgOrigin: "0 0"}}, 0); tl.set("#{sid}-a", {{x: {-anchor[0]}, y: {-anchor[1]}}}, 0);')
    keys_to_tweens(f"#{sid}", tf.get("position"), lambda v: {"x": v[0], "y": v[1]})
    keys_to_tweens(f"#{sid}", tf.get("opacity"), lambda v: {"opacity": v})
    keys_to_tweens(f"#{sid}-p", tf.get("rotation"), lambda v: {"rotation": v, "svgOrigin": "0 0"})
    keys_to_tweens(f"#{sid}-p", tf.get("scale"), lambda v: {"scaleX": (v if isinstance(v, list) else [v, v])[0], "scaleY": (v if isinstance(v, list) else [v, v])[1], "svgOrigin": "0 0"})
    keys_to_tweens(f"#{sid}-a", tf.get("anchor"), lambda v: {"x": -v[0], "y": -v[1]})
    wiggles(f"#{sid}-p", tf.get("position"), ["x", "y"])
    wiggles(f"#{sid}-p", tf.get("anchor"), ["x", "y"])
    wiggles(f"#{sid}", tf.get("rotation"), ["rotation"], origin=True)
    return f'<g id="{sid}"{clip}><g id="{sid}-p"><g id="{sid}-a"{fattr}>{inner_wrapped}</g></g></g>'


def shape_svg(L, scale, as_clip=False):
    """A path layer: fill and dip-pen outline as filled paths."""
    d = L.get("d")
    if isinstance(d, dict) and "keys" in d:
        d = d["keys"][0]["v"]
    out = []
    fill = static(L.get("fill"), None)
    if isinstance(d, dict):
        pts = [tuple(p) for p in d["points"]]
        closed = d.get("closed", False)
        poly = catmull(pts, closed, d.get("smooth", 1.0))
        subs = [(poly[:-1] if closed else poly, closed)]
    elif isinstance(d, str):
        if "A" in d:  # dots: circles, filled as they are
            return f'<path d="{d}" fill="{fill or "#000"}"/>'
        subs = parse_ml(d)
    else:
        return ""
    rough = L.get("rough")
    if rough:
        subs = [(roughen(p, c, rough), c) for p, c in subs]
    if fill or as_clip:
        dd = " ".join("M" + " L".join(f"{x:.1f} {y:.1f}" for x, y in p) + (" Z" if True else "") for p, c in subs if len(p) >= 2)
        if as_clip:
            return f'<path d="{dd}"/>'
        op = ""
        if len(fill) == 9:
            op = f' fill-opacity="{int(fill[7:9], 16) / 255:.2f}"'
            fill = fill[:7]
        out.append(f'<path d="{dd}" fill="{fill}"{op}/>')
    st = L.get("stroke")
    if st:
        width = static(st.get("width"), 4)
        ink = st.get("ink") or {}
        if ink.get("fixed"):
            width = width / max(scale, 1e-3)
            ink = dict(ink, taper=[t / max(scale, 1e-3) for t in ink.get("taper", [14, 14])])
        color = st.get("color", "#000")
        op = ""
        if len(color) == 9:
            op = f' fill-opacity="{int(color[7:9], 16) / 255:.2f}"'
            color = color[:7]
        polys = []
        for p, c in subs:
            line = p + ([p[0]] if c else [])
            polys += ink_outline(line, width, ink, c)
        if polys:
            out.append(f'<path d="{poly_d(polys)}" fill="{color}"{op} fill-rule="nonzero" class="ink"/>')
    return "".join(out)


# ------------------------------------------------------------- build ----

def build():
    os.makedirs(HF, exist_ok=True)
    film.NOW = (0, 1)
    svg_shots = []
    for k, s in enumerate(SHOTS):
        film.NOW = (s["t0"], s["t1"])
        spec = s["fn"](s)
        root = film.stage(s, spec, k)
        svg_shots.append(layer_svg(root, 1.0))
    # Line boil: turbulence displacing every ink path, re-seeded 12× a second.
    DEFS.append('<filter id="boil" x="-5%" y="-5%" width="110%" height="110%"><feTurbulence id="boilt" type="fractalNoise" baseFrequency="0.035" numOctaves="1" seed="1"/>'
                '<feDisplacementMap in="SourceGraphic" scale="2.2" xChannelSelector="R" yChannelSelector="G"/></filter>')
    for i in range(int(END * 12) + 1):
        TL.append(f'tl.set("#boilt", {{attr: {{seed: {i + 1}}}}}, {i / 12:.3f});')
    # Captions: the engine build's chunks and timing.
    caps = []
    for c in film.chunks():
        a = c[0][0] - 2 / FPS
        if a >= END:
            break
        nxt = [ch for ch in film.chunks() if ch[0][0] > c[0][0]]
        b = (nxt[0][0][0] - 2 / FPS) if nxt else c[-1][1] + 1.2
        text = " ".join(tx for _, _, tx in c).rstrip(",;:")
        cid = uid("cap")
        caps.append(f'<div id="{cid}" class="cap">{html.escape(text)}</div>')
        TL.append(f'tl.set("#{cid}", {{opacity: 0}}, 0); tl.set("#{cid}", {{opacity: 0.5}}, {a:.3f}); tl.set("#{cid}", {{opacity: 1}}, {a + 3 / FPS:.3f}); tl.set("#{cid}", {{opacity: 0}}, {min(b, END):.3f});')
    # Audio: narration lines and the opening's sound effects.
    audio = []
    os.makedirs(os.path.join(HF, "audio"), exist_ok=True)
    for clip in film.MAN["clips"]:
        st = film.LINE_START[clip["id"]]
        if st >= END:
            continue
        src = os.path.join(OUT, clip["audio"])
        shutil.copy(src, os.path.join(HF, "audio", os.path.basename(src)))
        import soundfile as sf
        info = sf.info(src)
        audio.append(f'<audio id="{clip["id"]}" src="audio/{os.path.basename(src)}" data-start="{st:.3f}" data-duration="{info.duration:.3f}" data-volume="1"></audio>')
    proj = json.load(open(os.path.join(OUT, "olga.lahza", "project.json")))
    for clip in proj.get("audio", {}).get("sfx", []):
        at = clip.get("at")
        if not isinstance(at, (int, float)) or at >= END:
            continue
        src = os.path.join(OUT, "olga.lahza", clip["path"])
        name = os.path.basename(src)
        shutil.copy(src, os.path.join(HF, "audio", name))
        import soundfile as sf
        d_ = sf.info(src).duration
        vol = 10 ** (clip.get("gain_db", 0) / 20)
        audio.append(f'<audio id="{clip.get("id", uid("sfx"))}" src="audio/{name}" data-start="{at:.3f}" data-duration="{d_:.3f}" data-volume="{vol:.3f}"></audio>')
    shutil.copy(os.path.join(os.path.dirname(HF), "node_modules", "gsap", "dist", "gsap.min.js"), os.path.join(HF, "gsap.min.js"))
    shutil.copy("/usr/share/fonts/truetype/quicksand/Quicksand-Bold.ttf", os.path.join(HF, "Quicksand-Bold.ttf"))
    page = f'''<!doctype html>
<html><head><meta charset="utf-8">
<style>
@font-face {{ font-family: "Quicksand"; src: url("Quicksand-Bold.ttf"); font-weight: 700; }}
html, body {{ margin: 0; background: #170b08; }}
#root {{ position: relative; width: {W}px; height: {H}px; overflow: hidden; background: #170b08; }}
#art {{ position: absolute; inset: 0; filter: sepia(0.12) saturate(1.05) contrast(1.04); }}
.ink {{ }}
#grain {{ position: absolute; inset: 0; pointer-events: none; mix-blend-mode: overlay; opacity: 0.35; }}
#vignette {{ position: absolute; inset: 0; pointer-events: none; background: radial-gradient(ellipse at 50% 45%, rgba(0,0,0,0) 55%, rgba(30,14,8,0.45) 100%); }}
.cap {{ position: absolute; left: 0; right: 0; top: 1500px; text-align: center; font: 700 66px "Quicksand"; color: #ffe21a;
        -webkit-text-stroke: 9px #170b08; paint-order: stroke fill; opacity: 0; }}
</style>
<script src="gsap.min.js"></script>
</head><body>
<div id="root" data-composition-id="root" data-start="0" data-duration="{END}" data-width="{W}" data-height="{H}" data-fps="{FPS}">
  <svg id="art" viewBox="0 0 {W} {H}" width="{W}" height="{H}" xmlns="http://www.w3.org/2000/svg">
    <defs>{"".join(DEFS)}
      <filter id="grainf"><feTurbulence id="graint" type="fractalNoise" baseFrequency="0.9" numOctaves="2" seed="1"/><feColorMatrix type="saturate" values="0"/></filter>
    </defs>
    <g filter="url(#boil)">{"".join(svg_shots)}</g>
  </svg>
  <svg id="grain" viewBox="0 0 {W} {H}" width="{W}" height="{H}"><rect width="{W}" height="{H}" filter="url(#grainf)"/></svg>
  <div id="vignette"></div>
  {"".join(caps)}
  {"".join(audio)}
</div>
<script>
  const tl = gsap.timeline({{ paused: true }});
  {chr(10).join("  " + t for t in TL)}
  for (let i = 0; i < {int(END * 24)}; i++) tl.set("#graint", {{attr: {{seed: i + 1}}}}, i / 24);
  tl.set({{}}, {{}}, {END});
  window.__timelines = window.__timelines || {{}};
  window.__timelines["root"] = tl;
</script>
</body></html>
'''
    open(os.path.join(HF, "index.html"), "w").write(page)
    print(f"{os.path.join(HF, 'index.html')}: {len(page) / 1e6:.1f} MB, {len(TL)} tweens, {len(DEFS)} defs, {END}s")


if __name__ == "__main__":
    build()
