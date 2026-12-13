"""Solid contact tests using the meshes Blender actually evaluates.

A box overlap nominates a pair. It is never proof of a collision.
A proper transverse intersection needs triangles on both sides of each
other's planes. Tangent faces, shared edges and touching pads are legal.
An independent volume test also catches an object entirely inside another.
"""

from functools import cached_property

import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree

EPS = 2e-6  # World-space tolerance for surface contact.
DIRECTIONS = tuple(
    Vector(d).normalized()
    for d in ((1, 0.376414, 0.151735), (0.273354, -1, 0.314820), (-0.4162, 0.1723, 1))
)


class Shape:
    """Local evaluated triangles. Safe to reuse until a deformation changes them."""

    def __init__(self, obj, graph):
        ev = obj.evaluated_get(graph)
        mesh = ev.to_mesh() if ev.type != "MESH" else ev.data
        try:
            if mesh is None:
                raise RuntimeError("Cannot evaluate geometry of " + obj.name)
            v = np.empty(len(mesh.vertices) * 3, np.float32)
            mesh.vertices.foreach_get("co", v)
            self.xyz = v.reshape(-1, 3).astype(np.float64)
            f = np.empty(len(mesh.loop_triangles) * 3, np.int32)
            mesh.loop_triangles.foreach_get("vertices", f)
            self.tris = f.reshape(-1, 3)
            if not np.isfinite(v).all():
                raise ValueError("Invalid vertex in " + obj.name)
        finally:
            if ev.type != "MESH":
                ev.to_mesh_clear()

    @cached_property
    def topology(self):
        """Find connected shells. Weld coincident rims of lathed meshes first."""
        _, inv = np.unique(self.xyz.round(7), axis=0, return_inverse=True)
        ids = inv.reshape(-1)[self.tris]
        edge = np.stack((ids, np.roll(ids, -1, axis=1)), axis=-1).reshape(-1, 2)
        edge = edge[edge[:, 0] != edge[:, 1]]
        if not len(edge):
            return False, []
        edge.sort(axis=1)
        key = edge[:, 0].astype(np.int64) * len(self.xyz) + edge[:, 1]
        _, counts = np.unique(key, return_counts=True)
        # One representative face for *each* disconnected piece in e.g. a row of pins.
        label = np.arange(int(ids.max()) + 1)
        while True:
            old = label.copy()
            a, b = edge.T
            shared = np.minimum(label[a], label[b])
            np.minimum.at(label, a, shared)
            np.minimum.at(label, b, shared)
            label = label[label]
            if np.array_equal(label, old):
                break
        _, reps = np.unique(label[ids[:, 0]], return_index=True)
        return bool(np.all(counts == 2)), reps


class Solid:
    """World-space geometry for one pose."""

    def __init__(self, shape, mat):
        self.shape = shape
        self.faces = shape.tris
        self.xyz = shape.xyz @ mat[:3, :3].T + mat[:3, 3]
        self.lo = self.xyz.min(axis=0)
        self.hi = self.xyz.max(axis=0)

    @cached_property
    def tree(self):
        return BVHTree.FromPolygons(self.xyz.tolist(), self.faces.tolist(), all_triangles=True)

    @cached_property
    def seeds(self):
        f = self.faces[self.shape.topology[1]]
        return self.xyz[f].mean(axis=1)

    def inside(self, point):
        """Strict interior. No winding assumptions, so negative object scales work."""
        if not (np.all(point > self.lo + EPS) and np.all(point < self.hi - EPS)):
            return False
        if not self.shape.topology[0]:
            return False  # An open sheet has no defined inside.
        origin = Vector(point)
        if self.tree.find_nearest(origin, EPS)[0] is not None:
            return False
        votes = 0
        for direction in DIRECTIONS:
            start = origin
            count = 0
            for _ in range(len(self.faces) + 1):
                p, _normal, _, _dist = self.tree.ray_cast(start, direction)
                if p is None:
                    break
                # Advance beyond the shared edge of two adjacent triangles.
                nxt = p + direction * (EPS * 1.25)
                if (nxt - start).dot(direction) <= 0:
                    break
                start = nxt
                count += 1
            votes += count % 2
            if votes == 2:
                return True
        return False


def crosses(a, b, hits):
    """Test signed distances in both directions and length along the intersection."""
    for k in range(0, len(hits), 256):
        p, q = np.asarray(hits[k : k + 256], dtype=int).T
        ta, tb = a.xyz[a.faces[p]], b.xyz[b.faces[q]]

        def side(f, g):
            n = np.cross(g[:, 1] - g[:, 0], g[:, 2] - g[:, 0])
            d = np.einsum("ijk,ik->ij", f - g[:, :1], n)
            e = EPS * np.linalg.norm(n, axis=1)
            return (d.min(axis=1) < -e) & (d.max(axis=1) > e), d, n

        first, da, na = side(ta, tb)
        if not first.any():
            continue
        second, db, nb = side(tb, ta)
        for j in np.flatnonzero(first & second):
            axis = np.cross(na[j], nb[j])
            length = np.linalg.norm(axis)
            if length == 0:
                continue
            axis /= length

            def section(tri, distances, axis):
                vals = []
                for i in range(3):
                    u, v = distances[i - 1], distances[i]
                    if u * v <= 0 and u != v:
                        at = tri[i - 1] + (tri[i] - tri[i - 1]) * (u / (u - v))
                        vals.append(at @ axis)
                return min(vals), max(vals)

            a0, a1 = section(ta[j], da[j], axis)
            b0, b1 = section(tb[j], db[j], axis)
            if min(a1, b1) - max(a0, b0) > EPS:
                return True
    return False


def penetration(a, b):
    lo = np.maximum(a.lo, b.lo)
    hi = np.minimum(a.hi, b.hi)
    if np.any(a.lo + EPS >= b.hi) or np.any(b.lo + EPS >= a.hi):
        return None
    # For common aligned box penetrations the middle of the overlap is a witness.
    if np.all(hi - lo > EPS * 2):
        middle = 0.5 * (lo + hi)
        if a.inside(middle) and b.inside(middle):
            return "shared interior"
    hits = a.tree.overlap(b.tree)
    if hits and crosses(a, b, hits):
        return "crossing surfaces"
    # The surfaces need not intersect when an entire closed piece is swallowed.
    for outer, inner in ((a, b), (b, a)):
        if not outer.shape.topology[0]:
            continue
        pts = inner.seeds
        near = np.all((pts > outer.lo + EPS) & (pts < outer.hi - EPS), axis=1)
        if any(outer.inside(p) for p in pts[near]):
            return "inside solid"
    if hits:
        # Face-on-face overlaps can have no transverse intersection. Probe the
        # touched faces as well as the representative of each connected piece.
        for inner, outer, side in ((a, b, 0), (b, a, 1)):
            if not outer.shape.topology[0]:
                continue
            indices = np.unique(np.asarray(hits)[:, side])
            tri = inner.xyz[inner.faces[indices]]
            for pts in (tri.mean(axis=1), tri.reshape(-1, 3)):
                near = np.all((pts > outer.lo + EPS) & (pts < outer.hi - EPS), axis=1)
                if any(outer.inside(p) for p in pts[near]):
                    return "inside solid"
    return None
