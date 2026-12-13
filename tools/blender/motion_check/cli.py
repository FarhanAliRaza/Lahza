"""Check moving parts in a saved Blender file or folder without rendering.

Run tools/blender/check-motion --sets path/to/file.blend --markers
or tools/blender/check-motion --sets scenes --shots first second --substeps 16.
Open motion-report/index.html to inspect the results. Use --output to choose
another folder. A collision gives a nonzero exit status.
"""

import argparse
import gc
import json
import math
import sys
from collections import defaultdict
from fnmatch import fnmatchcase
from html import escape
from pathlib import Path
from urllib.parse import quote

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from motion_check import SUBSTEPS, scan


def mark(scene, result, folder, focus):
    """Emit an inspection copy with a colored pair, cue list and timeline marks."""
    here = folder / "marked"
    here.mkdir(exist_ok=True)
    out = here / (result["shot"] + ".blend")
    # Avoid overwriting user-edited .blends, including previously marked files.
    version = 1
    while out.exists() or out.is_symlink():
        version += 1
        out = here / f"{result['shot']}-{version}.blend"
    items = result["pairs"]
    txt = bpy.data.texts.new("Motion check — intervals.txt")
    txt.write("First and last sampled intersections in Blender frames\n\n")
    markers = defaultdict(list)
    for hit in items:
        name = " / ".join(hit["objects"])
        text = f"{hit['first_frame']:.5f} – {hit['last_frame']:.5f}    {name}"
        txt.write(text + "    " + hit["reason"] + "\n")
        markers[math.floor(hit["first_frame"])].append((hit["first_frame"], name))
    for f, entries in markers.items():
        at, name = entries[0]
        more = f" (+{len(entries) - 1})" if len(entries) > 1 else ""
        scene.timeline_markers.new(f"{at:g}  {name}{more}", frame=f)
    item = next(
        (e for e in items if any(s.lower() in o.lower() for s in focus for o in e["objects"])),
        items[0],
    )
    # Blender reopens a file at an integer frame. Prefer a tested whole
    # frame inside this interval. Keep the precise cue for subframe-only hits.
    mid = (item["first_frame"] + item["last_frame"]) * 0.5
    start = math.ceil(item["first_frame"])
    end = math.floor(item["last_frame"])
    if start <= end:
        at = sample = max(start, min(end, round(mid)))
    else:
        at = math.floor(mid)
        sample = item["first_frame"] + ((item["samples"] - 1) // 2) / result["substeps"]
        txt.write(f"\nSubframe-only hit. Enter frame {sample:.6f} to see the overlap.\n")
    scene.frame_set(at)
    view = bpy.context.view_layer
    for obj in view.objects:
        obj.select_set(False)
        if obj.type in {"MESH", "CURVE", "SURFACE", "FONT", "META"}:
            obj.color = (0.17, 0.23, 0.29, 1)
    for name, color in zip(item["objects"], [(1, 0.17, 0.04, 1), (0.045, 0.85, 0.78, 1)]):
        obj = scene.objects[name]
        obj.color = color
        if obj.name in view.objects:
            obj.select_set(True)
            view.objects.active = obj
    for screen in bpy.data.screens:
        for area in screen.areas:
            if area.type != "VIEW_3D":
                continue
            space = area.spaces.active
            space.shading.type = "SOLID"
            space.shading.color_type = "OBJECT"
            space.overlay.show_overlays = False
            if scene.camera:
                space.region_3d.view_perspective = "CAMERA"
    # Only this copy inherits the debug colors, selections, frame and markers.
    scene.render.filepath = "//inspection-"
    scene.show_subframe = True
    if bpy.ops.wm.save_as_mainfile(
        filepath=str(out), copy=True, relative_remap=True, compress=True
    ) != {"FINISHED"}:
        raise RuntimeError("Cannot save " + str(out))
    result["inspection"] = {
        "path": out.relative_to(folder).as_posix(),
        "objects": item["objects"],
        "frame": at,
        "sample": sample,
        "markers": len(markers),
    }


def describe(result, filename):
    """A report section with precise local times and links to the saved diagnostics."""
    rows = []
    for p in result["pairs"]:
        pair = " × ".join(map(escape, p["objects"]))
        frames = f"{p['first_frame']:.6f} – {p['last_frame']:.6f}"
        times = f"{p['first_seconds']:.6f} – {p['last_seconds']:.6f}"
        rows.append(
            f"<tr><td>{pair}</td><td>{frames}</td><td>{times}</td><td>{escape(p['reason'])}</td></tr>"
        )
    parts = [
        f"<details {'open' if rows else ''}><summary>{escape(result['shot'])} · {result['status']}</summary>",
        (
            f"<p>{result['moving']} moving parts · {result['poses']:,} poses · "
            f'<a href="{quote(filename)}">JSON</a></p>'
        ),
    ]
    if result["excluded"]:
        skipped = ", ".join(
            f"{escape(name)} ({count})" for name, count in result["excluded"].items()
        )
        parts.append(f"<p>Excluded object patterns and counts &nbsp; {skipped}</p>")
    if "inspection" in result:
        cue = result["inspection"]
        parts.append(
            f'<p><a href="{quote(cue["path"])}">Marked copy</a> opens at frame {cue["frame"]}. '
            f"Inspect the highlighted parts at frame {cue['sample']:.6f}.</p>"
        )
    if rows:
        parts.append(
            "<table><thead><tr><th>Objects</th><th>Blender frames</th><th>Seconds from start</th>"
            "<th>Reason</th></tr></thead><tbody>"
        )
        parts.extend(rows)
        parts.append("</tbody></table>")
    parts.append("</details>")
    return "\n".join(parts)


def main():
    opt = argparse.ArgumentParser(prog="check-motion", description=__doc__)
    opt.add_argument(
        "--sets", type=Path, required=True, help="A .blend file or a directory of .blend files"
    )
    opt.add_argument("--shots", nargs="+", help="Only check the named files, without .blend")
    opt.add_argument(
        "--substeps", type=int, default=SUBSTEPS, help="Poses per frame (1–128, default 8)"
    )
    opt.add_argument("--first", type=int, help="First Blender frame, inclusive")
    opt.add_argument("--last", type=int, help="Last Blender frame, inclusive")
    opt.add_argument(
        "--exclude",
        action="append",
        default=[],
        metavar="PATTERN",
        help="Skip objects matching a case-sensitive name or glob. Repeat for more patterns.",
    )
    opt.add_argument(
        "--output", type=Path, default=Path("motion-report"), help="Directory for the reports"
    )
    opt.add_argument("--markers", action="store_true", help="Save marked copies of failing scenes")
    opt.add_argument(
        "--focus", action="append", default=[], help="Prefer this object for the marked view"
    )
    args = opt.parse_args(sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else [])
    source = args.sets.resolve()
    files = sorted(source.iterdir()) if source.is_dir() else [source]
    specs = {p.stem: p for p in files if p.is_file() and p.suffix.lower() == ".blend"}
    shots = list(dict.fromkeys(args.shots or specs))
    if not specs:
        opt.error(f"No .blend files found at {source}")
    unknown = set(shots) - set(specs)
    if unknown:
        opt.error("No such scenes: " + ", ".join(sorted(unknown)))
    if not 1 <= args.substeps <= 128:
        opt.error("Choose between 1 and 128 poses per frame")
    folder = args.output.resolve()
    if any(p.parent == folder for p in specs.values()):
        opt.error("Choose an output folder separate from your Blender files")
    folder.mkdir(parents=True, exist_ok=True)
    index = {
        "status": "incomplete",
        "substeps": args.substeps,
        "exclude": args.exclude,
        "shots": shots,
        "files": {},
        "failing": [],
    }

    def save():
        (folder / "index.json").write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8")

    def excluded(_shot, obj):
        return next((pattern for pattern in args.exclude if fnmatchcase(obj.name, pattern)), None)

    page = folder / "index.html"
    save()
    page.write_text("<!doctype html><title>Motion check</title><p>Check incomplete.</p>")
    sections = []
    for shot in shots:
        print("Checking", shot, flush=True)
        bpy.ops.wm.open_mainfile(filepath=str(specs[shot]), load_ui=False, use_scripts=False)
        scene = bpy.context.scene
        result = scan(scene, shot, args.substeps, args.first, args.last, effect=excluded)
        pairs = result["pairs"]
        print(shot, result["status"], len(pairs), "intervals", result["poses"], "poses", flush=True)
        if pairs:
            index["failing"].append(shot)
            for hit in pairs[:4]:
                print(
                    "  ",
                    hit["objects"],
                    "frames",
                    hit["first_frame"],
                    "–",
                    hit["last_frame"],
                    flush=True,
                )
            if args.markers:
                mark(scene, result, folder, args.focus)
        filename = "scene-" + shot + ".json"
        (folder / filename).write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        index["files"][shot] = filename
        sections.append(describe(result, filename))
        save()
        gc.collect()
    page.write_text(
        """<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Motion check</title><style>
body{font:1rem/1.5 system-ui;max-width:72rem;margin:2rem auto;padding:0 1rem;color:#e5eef7;background:#111b25}
summary{cursor:pointer;font-weight:bold}details{margin:1rem 0;padding:1rem;background:#1b2b38;overflow:auto}
a{color:#7be4d1}table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums}
td,th{text-align:left;padding:.5rem;border-top:1px solid #496677}
</style><h1>Motion check</h1>"""
        + f"<p>{len(index['failing'])} of {len(shots)} files flagged · {args.substeps} poses per frame</p>"
        + "<p>Intervals show the first and last sampled intersections. Fast crossings between samples can be missed.</p>"
        + "\n".join(sections)
        + "</html>",
        encoding="utf-8",
    )
    index["status"] = "collision" if index["failing"] else "clear"
    save()
    print("Report", page, flush=True)
    if index["failing"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
