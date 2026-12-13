"""Blender integration tests for the contact preflight. Never calls render()."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from motion_check import guard, scan
from motion_check.cli import mark


def box(name, loc=(0, 0, 0), dims=(1, 1, 1), parent=None):
    bpy.ops.mesh.primitive_cube_add(size=1, location=loc)
    o = bpy.context.object
    o.name = name
    o.scale = dims
    o.parent = parent
    return o


def move(obj, *keys, path="location"):
    for t, value in keys:
        setattr(obj, path, value)
        obj.keyframe_insert(data_path=path, frame=t)
    for layer in obj.id_data.animation_data.action.layers:
        for strip in layer.strips:
            for bag in strip.channelbags:
                for f in bag.fcurves:
                    for k in f.keyframe_points:
                        k.interpolation = "LINEAR"
    return obj


class MotionTests(unittest.TestCase):
    def setUp(self):
        bpy.ops.wm.read_factory_settings(use_empty=True)
        self.s = bpy.context.scene
        self.s.frame_start, self.s.frame_end = 1, 3
        self.s.render.fps = 24
        self.s.frame_set(2, subframe=0.375)

    def result(self, n=8):
        info = scan(self.s, "fixture", n)
        self.assertEqual((self.s.frame_current, self.s.frame_subframe), (2, 0.375))
        return info

    def test_subframe_only_and_render_stop(self):
        box("Guide", dims=(0.12, 1, 1))
        move(box("Disk", dims=(0.12, 0.3, 0.3)), (1, (-1, 0, 0)), (2, (1, 0, 0)))
        self.assertEqual(self.result(1)["pairs"], [])
        data = self.result()
        self.assertEqual(data["pairs"][0]["first_frame"], 1.5)
        with tempfile.TemporaryDirectory() as folder:
            dest = Path(folder) / "proof.json"
            with self.assertRaisesRegex(RuntimeError, "Disk.*Guide"):
                guard(self.s, "fixture", dest)
            self.assertEqual(json.loads(dest.read_text())["status"], "collision")

    def test_inspection_copy_for_between_frame_hit(self):
        box("Guide", dims=(0.12, 1, 1))
        move(box("Disk", dims=(0.12, 0.3, 0.3)), (1, (-1, 0, 0)), (2, (1, 0, 0)))
        data = self.result()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            path = root / "marked/fixture.blend"
            path.parent.mkdir()
            path.write_bytes(b"preserve the earlier inspection")
            mark(self.s, data, root, [])
            self.assertEqual(path.read_bytes(), b"preserve the earlier inspection")
            info = data["inspection"]
            self.assertEqual((info["frame"], info["sample"]), (1, 1.5))
            bpy.ops.wm.open_mainfile(
                filepath=str(root / info["path"]), load_ui=False, use_scripts=False
            )
            self.assertEqual(bpy.context.scene.frame_current, 1)
            self.assertTrue(any("1.5" in m.name for m in bpy.context.scene.timeline_markers))
            self.assertEqual({o.name for o in bpy.context.selected_objects}, {"Guide", "Disk"})

    def test_different_timeline_origin_and_mirrored_part(self):
        self.s.frame_start = 101
        self.s.frame_end = 110
        self.s.render.fps = 30
        box("Crosspiece")
        move(box("Shaft", dims=(-0.2, 0.3, 0.4)), (101, (1.5, 0, 0)), (107, (0, 0, 0)))
        p = scan(self.s, "fixture", 8, first=106, last=108)["pairs"][0]
        self.assertEqual(p["first_frame"], 106)
        self.assertAlmostEqual(p["first_seconds"], 5 / 30, 6)
        self.assertEqual(p["samples"], 24)

    def test_exclusions_are_explicit_and_recorded(self):
        box("Fluid")
        move(box("Ball"), (1, (0, 0, 0)), (3, (0, 0, 1)))

        def effect(shot, obj):
            if obj.name == "Fluid":
                return "liquid"

        info = scan(self.s, "fixture", effect=effect)
        self.assertEqual(info["excluded"], {"liquid": 1})
        self.assertEqual(info["pairs"], [])
        joint = scan(self.s, "fixture", interface=lambda shot, a, b: "test joint")
        self.assertGreater(joint["exceptions"]["test joint"], 0)
        self.assertEqual(joint["pairs"], [])
        self.assertEqual(self.result()["status"], "collision")

    def test_overlay_visibility_does_not_count_as_motion(self):
        box("Backing")
        decal = box("Label")
        for t, state in [(1, True), (2, False)]:
            decal.hide_render = state
            decal.keyframe_insert(data_path="hide_render", frame=t)
        self.assertEqual(self.result()["status"], "static")

    def test_rolling_on_a_surface_then_sinking(self):
        box("Table", (0, 0, -0.5), (8, 4, 1))
        bpy.ops.mesh.primitive_cylinder_add(
            vertices=64, radius=0.5, depth=0.14, rotation=(1.5707963267948966, 0, 0)
        )
        disk = move(bpy.context.object, (1, (-1, 0, 0.5)), (3, (1, 0, 0.5)))
        move(
            disk,
            (1, (1.5707963267948966, 0, 0)),
            (3, (1.5707963267948966, 4, 0)),
            path="rotation_euler",
        )
        self.assertEqual(self.result()["status"], "clear")
        move(disk, (3, (1, 0, 0.485)))
        self.assertEqual(self.result()["status"], "collision")

    def test_rotated_shared_face_and_tiny_air_gap(self):
        for gap in (0, 0.000007):
            self.setUp()
            bpy.ops.object.empty_add(type="PLAIN_AXES")
            parent = bpy.context.object
            parent.rotation_euler = (0.485, 0.23, -0.711)
            box("Rail", parent=parent)
            move(box("Shoe", parent=parent), (1, (0.55, 0, 1 + gap)), (2, (-0.5, 0, 1 + gap)))
            self.assertEqual(self.result()["status"], "clear")

    def test_identical_meshes(self):
        box("A")
        move(box("B"), (1, (0, 0, 0)), (3, (4, 0, 0)))
        self.assertEqual(self.result()["pairs"][0]["first_frame"], 1)

    def test_wholly_enclosed(self):
        bpy.ops.mesh.primitive_uv_sphere_add(radius=2)
        move(box("Inside", dims=(0.02, 0.02, 0.02)), (1, (0.9, 0, 0)), (3, (1.1, 0, 0)))
        self.assertEqual(self.result()["pairs"][0]["samples"], 24)

    def test_real_hole_and_false_bounding_box_hit(self):
        bpy.ops.mesh.primitive_torus_add(major_radius=1, minor_radius=0.2)
        shaft = box("Shaft", dims=(0.22, 0.22, 3))
        move(shaft, (1, (0, 0, -0.33)), (3, (0, 0, 0.33)))
        info = self.result()
        self.assertGreater(info["mesh_tests"], 0)
        self.assertEqual(info["status"], "clear")
        move(shaft, (3, (1, 0, 0.33)))
        self.assertEqual(self.result()["status"], "collision")

    def test_nested_motion(self):
        bpy.ops.object.empty_add(type="PLAIN_AXES")
        carriage = bpy.context.object
        move(carriage, (1, (0, 0, 0)), (2, (1, 1, 0)))
        box("Fixed jaw", parent=carriage)
        box("Bolt", parent=carriage)
        self.assertEqual(self.result()["pairs"], [])  # rigid hardware
        move(box("Moving jaw", parent=carriage), (1, (0, 0, 2)), (2, (0, 0, 0.5)))
        self.assertEqual(len(self.result()["pairs"]), 2)

    def test_hidden_object_and_two_intervals(self):
        box("Stop")
        o = move(box("Piston"), (1, (0, 0, 0.8)), (3, (0, 0, 0.8)))
        for at, value in [(1, False), (1.75, True), (2.5, False)]:
            o.hide_render = value
            o.keyframe_insert(data_path="hide_render", frame=at)
        pairs = self.result()["pairs"]
        self.assertEqual(
            [(p["first_frame"], p["last_frame"]) for p in pairs], [(1.0, 1.625), (2.5, 3.875)]
        )

    def test_shape_keys(self):
        box("Machinery", (0, 0, 1.5))
        body = box("Flexible")
        body.shape_key_add(name="Basis")
        key = body.shape_key_add(name="Extended")
        for v in key.data:
            if v.co.z > 0:
                v.co.z += 1.25
        move(key, (1, 0), (2, 1), (3, 0), path="value")
        p = self.result()["pairs"][0]
        self.assertTrue(1 < p["first_frame"] < 2 < p["last_frame"] < 3)

    def test_moving_deformed_parent_and_bolted_child(self):
        hub = move(box("Hub"), (1, (0, 0, 0)), (3, (0.5, 1, 0)))
        box("Tip", (1.4, 0, 0), parent=hub)
        hub.shape_key_add(name="Basis")
        key = hub.shape_key_add(name="Extend")
        for v in key.data:
            if v.co.x > 0:
                v.co.x += 0.8
        move(key, (1, 0), (2, 1), (3, 0), path="value")
        p = self.result()["pairs"][0]
        self.assertEqual(set(p["objects"]), {"Hub", "Tip"})
        self.assertTrue(1 < p["first_frame"] < 2 < p["last_frame"] < 3)

    def test_rotation_through_edge(self):
        # Thin solids with a volume intersection but no vertices inside each other.
        box("Beam", (0, 0, 0), (4, 0.16, 0.25))
        o = box("Lever", (0, 0, 0), (0.13, 4, 0.13))
        move(o, (1, (0, 0, 0.22)), (2, (0, 0, -0.22)), path="rotation_euler")
        self.assertEqual(self.result()["status"], "collision")

    def test_separate_island_in_a_batch(self):
        box("Small", (0, 0, 0), (0.09, 0.09, 0.09))
        box("Distant", (6, 0, 0), (0.1, 0.1, 0.1))
        bpy.ops.object.select_all(action="SELECT")
        bpy.ops.object.join()
        move(box("Container"), (1, (0, 0, 0)), (2, (0, 0.1, 0)))
        self.assertEqual(self.result()["status"], "collision")

    def test_animated_parent_and_thin_sheet(self):
        bpy.ops.mesh.primitive_plane_add(size=4)
        bpy.ops.object.empty_add(type="PLAIN_AXES")
        carrier = bpy.context.object
        move(carrier, (1, (0, 0, 0.5)), (3, (0, 0, -0.5)))
        box("Cargo", dims=(1, 0.5, 0.1), parent=carrier)
        self.assertEqual(self.result()["status"], "collision")

    def test_no_accidental_empty_scan(self):
        with self.assertRaises(ValueError):
            scan(self.s, "fixture", 0)
        with self.assertRaises(ValueError):
            scan(self.s, "fixture", 4, first=6, last=8)


if __name__ == "__main__":
    checks = unittest.TextTestRunner(verbosity=2).run(
        unittest.defaultTestLoader.loadTestsFromTestCase(MotionTests)
    )
    if not checks.wasSuccessful():
        raise RuntimeError("Motion test failure")
