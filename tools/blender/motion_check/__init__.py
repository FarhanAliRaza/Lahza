"""Evaluate rigid, nested and deforming objects in the Blender dependency graph."""

import json
import os
import time
from collections import Counter
from functools import lru_cache
from pathlib import Path

import bpy
import numpy as np

from .contact import EPS, Shape, Solid, penetration

SUBSTEPS = 8


def active(data):
    return (
        data
        and data.animation_data
        and (
            data.animation_data.action
            or data.animation_data.drivers
            or data.animation_data.nla_tracks
        )
    )


def driven_transform(obj):
    if not active(obj):
        return False
    ad = obj.animation_data
    if ad.drivers or ad.nla_tracks:
        return True
    return any(
        f.data_path not in {"hide_render", "hide_viewport"}
        for layer in ad.action.layers
        for strip in layer.strips
        for bag in strip.channelbags
        for f in bag.fcurves
    )


def deforms(obj):
    modifier_keys = bool(
        active(obj)
        and any(
            f.data_path.startswith("modifiers[")
            for layer in getattr(obj.animation_data.action, "layers", [])
            for strip in layer.strips
            for bag in strip.channelbags
            for f in bag.fcurves
        )
    )
    return bool(
        active(obj.data)
        or active(getattr(obj.data, "shape_keys", None))
        or modifier_keys
        or (obj.modifiers and active(obj) and obj.animation_data.drivers)
        or any(
            m.type not in {"BEVEL", "WEIGHTED_NORMAL", "SOLIDIFY", "SUBSURF", "TRIANGULATE"}
            for m in obj.modifiers
        )
    )


def driver(obj, morph):
    # Children bolted together under one parent cannot gain or lose clearance.
    # Independently animated children have different drivers even on the same rig.
    if morph:
        return obj
    while obj:
        if driven_transform(obj) or obj.constraints or obj.parent_type == "BONE" or obj.rigid_body:
            return obj
        obj = obj.parent
    return None


def span_data(event, scene, substeps):
    for side in ("first", "last"):
        tick = event.pop(side)
        event[side + "_frame"] = scene.frame_start + tick / substeps
        event[side + "_seconds"] = round(
            (tick / substeps) * scene.render.fps_base / scene.render.fps, 7
        )
    return event


class Body:
    def __init__(self, obj):
        self.obj = obj
        self.name = obj.name
        self.morph = deforms(obj)
        self.root = driver(obj, self.morph)
        self.matrix = self.solid = self.shape = None
        self.version = None
        self.trim_only = False
        if obj.type == "CURVE" and self.morph and not obj.modifiers and not obj.data.shape_keys:
            ad = obj.data.animation_data
            self.trim_only = (
                ad
                and ad.action
                and not ad.drivers
                and not ad.nla_tracks
                and all(
                    f.data_path == "bevel_factor_end"
                    for layer in ad.action.layers
                    for strip in layer.strips
                    for bag in strip.channelbags
                    for f in bag.fcurves
                )
            )

    def prepare(self, graph, tick):
        # Blender's bounds for a trimmed spline can extend a full unit beyond
        # both ends. Get exact bounds from its evaluated triangles instead.
        ver = self.obj.data.bevel_factor_end if self.trim_only else (tick if self.morph else -1)
        if self.version != ver:
            self.matrix = self.solid = None
            self.shape = Shape(self.obj, graph)
            self.version = ver
            v = self.shape.xyz
            if len(v):
                self.bounds = v.min(axis=0), v.max(axis=0)
            else:
                self.bounds = None
        return self.bounds

    def at(self, mat, graph, tick):
        # Keep the local mesh for rigid bodies but rebuild after a deformation.
        if self.shape is None:
            self.prepare(graph, tick)
        if not len(self.shape.tris):
            return None
        key = mat.tobytes()
        if key != self.matrix:
            self.matrix = key
            self.solid = Solid(self.shape, mat)
        return self.solid


def scan(scene, shot, substeps=SUBSTEPS, first=None, last=None, *, effect=None, interface=None):
    """Check the active scene, including subframes of the last requested frame.

    Optional effect(shot, obj) and interface(shot, obj_a, obj_b) callbacks
    return a reason for excluding a non-solid or deliberate joint, or None.
    They must be independent of time. No names are exempt by default.
    """
    started = time.monotonic()
    first = scene.frame_start if first is None else first
    last = scene.frame_end if last is None else last
    if not (1 <= substeps <= 128 and scene.frame_start <= first <= last <= scene.frame_end):
        raise ValueError((first, last, substeps))
    original = scene.frame_current, scene.frame_subframe
    try:
        scene.frame_set(first)
        graph = bpy.context.evaluated_depsgraph_get()
        excluded = Counter()
        bodies = []
        for obj in scene.objects:
            if obj.type not in ("MESH", "CURVE", "SURFACE", "FONT", "META"):
                continue
            if obj.hide_render and not active(obj):
                continue
            skip = effect(shot, obj) if effect else None
            if skip:
                excluded[skip] += 1
                continue
            bodies.append(Body(obj))
        bodies.sort(key=lambda b: (b.root is None, b.name))
        m = sum(b.root is not None for b in bodies)
        n = len(bodies)
        metrics = {
            "shot": shot,
            "first_frame": first,
            "last_frame": last,
            "substeps": substeps,
            "fps": scene.render.fps / scene.render.fps_base,
            "origin": scene.frame_start,
            "objects": n,
            "moving": m,
            "excluded": dict(excluded),
            "poses": 0,
            "epsilon": EPS,
            "bounds_pairs": 0,
            "mesh_tests": 0,
            "exceptions": {},
            "pairs": [],
            "status": "static",
        }
        if not m:
            return metrics
        # Use the evaluated world matrix, including constraints, parent scale,
        # rotation and child offsets. Animated geometry also gets fresh bounds.
        mats = np.array([b.obj.matrix_world for b in bodies], np.float64)
        boxes = np.array([b.obj.bound_box for b in bodies], np.float64)
        lo, hi = boxes.min(axis=1), boxes.max(axis=1)
        ctr, ext = 0.5 * (hi + lo), 0.5 * (hi - lo)
        # A shape key changes the mesh relative to its own fixed children,
        # even when they share a transform. Keep that surface independent.
        roots = np.array(
            [
                -(i + 1) if b.morph else (b.root.as_pointer() if b.root else 0)
                for i, b in enumerate(bodies)
            ],
            dtype=np.int64,
        )
        moving = bodies[:m]
        dynamic = [(i, b) for i, b in enumerate(moving) if b.morph]
        shown = [(i, b.obj) for i, b in enumerate(bodies) if active(b.obj)]
        visible = np.ones(n, dtype=bool)
        for i, b in enumerate(bodies):
            if b.obj.type != "MESH" and not b.morph:
                box = b.prepare(graph, 0)
                if box is None:
                    continue
                low, high = box
                ctr[i], ext[i] = 0.5 * (low + high), 0.5 * (high - low)
        # Store only the upper triangle, without pairs on a common rigid driver.
        candidate = (roots[:m, None] != roots[None, :]) & (
            np.arange(m)[:, None] < np.arange(n)[None, :]
        )
        mask = np.empty_like(candidate)
        aux = np.empty_like(candidate)
        lo, hi = np.empty((3, n)), np.empty((3, n))

        def bounds(length):
            rot = mats[:length, :3, :3]
            c = np.einsum("ijk,ik->ij", rot, ctr[:length]) + mats[:length, :3, 3]
            d = np.einsum("ijk,ik->ij", np.abs(rot), ext[:length])
            lo[:, :length], hi[:, :length] = (c - d).T, (c + d).T

        bounds(n)
        reasons = Counter()

        @lru_cache(None)
        def reason(i, j):
            if interface:
                return interface(shot, bodies[i].obj, bodies[j].obj)

        intervals, last_pose = {}, {}
        start = (first - scene.frame_start) * substeps
        end = (last + 1 - scene.frame_start) * substeps
        for tick in range(start, end):
            frame, rem = divmod(tick, substeps)
            scene.frame_set(frame + scene.frame_start, subframe=rem / substeps)
            metrics["poses"] += 1
            mats[:m] = [b.obj.matrix_world for b in moving]
            if not np.isfinite(mats[:m]).all():
                raise ValueError(
                    f"Non-finite transform at {frame + scene.frame_start}+{rem}/{substeps}"
                )
            for i, obj in shown:
                visible[i] = not obj.hide_render
            for i, b in dynamic:
                if b.obj.hide_render:
                    continue
                box = b.prepare(graph, tick)
                visible[i] = box is not None
                if not visible[i]:
                    continue
                low, high = box
                ctr[i], ext[i] = 0.5 * (low + high), 0.5 * (high - low)
            bounds(m)
            # Broad phase. Don't compare object centres or assume that a
            # rotated cylinder fills its box. Surfaces may meet at zero gap.
            np.logical_and(candidate, visible[:, None][:m], out=mask)
            np.logical_and(mask, visible[None, :], out=mask)
            for axis in (2, 0, 1):
                np.greater(hi[axis, :m, None], lo[axis, None, :] + EPS, out=aux)
                mask &= aux
                np.less(lo[axis, :m, None] + EPS, hi[axis, None, :], out=aux)
                mask &= aux
            ii, jj = mask.nonzero()
            metrics["bounds_pairs"] += len(ii)
            if len(ii):
                # Additional separating axes of the two transformed boxes.
                # This keeps contacts tangent in the turning rig's own frame.
                aa, bb = mats[ii, :3, :3], mats[jj, :3, :3]
                dc = ((lo[:, ii] + hi[:, ii]) - (lo[:, jj] + hi[:, jj])).T * 0.5
                valid = np.ones(len(ii), dtype=bool)
                for axes in (aa, bb):
                    projections = axes.transpose(0, 2, 1)
                    d = np.abs(np.einsum("ijk,ik->ij", projections, dc))
                    radius = np.einsum("ijk,ik->ij", np.abs(projections @ aa), ext[ii])
                    radius += np.einsum("ijk,ik->ij", np.abs(projections @ bb), ext[jj])
                    lengths = np.linalg.norm(projections, axis=2)
                    valid &= np.all((d + EPS * lengths < radius) | (lengths == 0), axis=1)
                ii, jj = ii[valid], jj[valid]
            for i, j in zip(ii.tolist(), jj.tolist()):
                a, b = bodies[i], bodies[j]
                why = reason(i, j)
                if why:
                    reasons[why] += 1
                    continue
                key = (i, j)
                # The same exact pose is common while a camera is in motion.
                # Cache only the last result and never reuse deformed shapes.
                signature = (mats[i].tobytes(), mats[j].tobytes(), a.version, b.version)
                prev = last_pose.get(key)
                if prev and prev[0] == signature:
                    hit = prev[1]
                else:
                    shape_a, shape_b = a.at(mats[i], graph, tick), b.at(mats[j], graph, tick)
                    hit = penetration(shape_a, shape_b) if shape_a and shape_b else None
                    metrics["mesh_tests"] += 1
                    last_pose[key] = (signature, hit)
                if not hit:
                    continue
                spans = intervals.setdefault(key, [])
                if not spans or spans[-1]["last"] != tick - 1:
                    spans.append(
                        {
                            "objects": [a.name, b.name],
                            "drivers": [p.root.name if p.root else None for p in (a, b)],
                            "first": tick,
                            "last": tick,
                            "samples": 0,
                            "reason": hit,
                        }
                    )
                spans[-1]["last"] = tick
                spans[-1]["samples"] += 1
        metrics["exceptions"] = dict(reasons)
        metrics["pairs"] = sorted(
            (span_data(x, scene, substeps) for spans in intervals.values() for x in spans),
            key=lambda p: (p["first_frame"], p["objects"]),
        )
        metrics["status"] = "collision" if metrics["pairs"] else "clear"
        return metrics
    finally:
        scene.frame_set(original[0], subframe=original[1])
        if "metrics" in locals():
            metrics["elapsed_s"] = round(time.monotonic() - started, 3)


def guard(
    scene, shot, path, first=None, last=None, *, substeps=SUBSTEPS, effect=None, interface=None
):
    """Stop a new render before the first image or scene file is written."""
    path = Path(path)
    path.parent.mkdir(exist_ok=True, parents=True)
    tmp = path.with_suffix(f".{os.getpid()}.tmp")

    def save(info):
        tmp.write_text(json.dumps(info, indent=2) + "\n")
        os.replace(tmp, path)

    save({"shot": shot, "status": "incomplete"})
    result = scan(scene, shot, substeps, first, last, effect=effect, interface=interface)
    save(result)
    if result["pairs"]:
        item = result["pairs"][0]
        a, b = item["objects"]
        raise RuntimeError(
            f"{shot} stopped before render. {a} intersects {b} at "
            f"frame {item['first_frame']:g} ({item['first_seconds']:.6f} s). See {path}"
        )
    print("Motion check", shot, result["status"], result["poses"], "poses", flush=True)
    return result
