"""Build the grounded-neutral generator workshop model and export its game GLB."""

import json
import math
import os
import struct
import sys

import bmesh
import bpy
from mathutils import Matrix, Vector


ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BLEND_PATH = os.path.join(ROOT, "blender", "element.generator.workshop.blend")
GLB_PATH = os.path.join(ROOT, "content", "resource", "meshes", "element.generator.workshop.glb")
PREVIEW_DIR = os.path.join(ROOT, "blender", "previews")
RENDER = "--render" in sys.argv

# Game-space model ports of the workshop generator: (position, normal, direction).
# The export step below turns each into a marker node with a single three-point
# LINE_STRIP mesh and an `extras.port` role, matching the GLB model format.
PORT_MARKERS = (
    ((-0.65, 0.0, 3.0), (0.0, 0.0, 1.0), (0.0, 0.0, 1.0)),
    ((0.0, 0.0, 3.0), (0.0, 0.0, 1.0), (0.0, 0.0, 1.0)),
    ((0.65, 0.0, 3.0), (0.0, 0.0, 1.0), (0.0, 0.0, 1.0)),
)

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj, do_unlink=True)
for child in list(bpy.data.collections):
    bpy.data.collections.remove(child)
for material in list(bpy.data.materials):
    bpy.data.materials.remove(material)

scene = bpy.context.scene
scene.unit_settings.system = "METRIC"
scene.unit_settings.scale_length = 1.0


def srgb_channel(value):
    value /= 255.0
    if value <= 0.04045:
        return value / 12.92
    return ((value + 0.055) / 1.055) ** 2.4


def make_material(name, hex_color, roughness=0.62, metallic=0.0):
    raw = hex_color.lstrip("#")
    srgb = [int(raw[i : i + 2], 16) / 255.0 for i in (0, 2, 4)]
    linear = [srgb_channel(round(c * 255)) for c in srgb]
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    material.diffuse_color = (*srgb, 1.0)
    material.roughness = roughness
    material.metallic = metallic
    bsdf = material.node_tree.nodes.get("Principled BSDF")
    bsdf.inputs["Base Color"].default_value = (*linear, 1.0)
    bsdf.inputs["Roughness"].default_value = roughness
    bsdf.inputs["Metallic"].default_value = metallic
    return material


MATERIALS = {
    "concrete": make_material("MAT-concrete", "#A9A59B"),
    "floor": make_material("MAT-floor", "#BDB9AE"),
    "wall": make_material("MAT-wall", "#46616D"),
    "wall_rib": make_material("MAT-wall-rib", "#5C7884"),
    "roof": make_material("MAT-roof", "#324650"),
    "roof_rib": make_material("MAT-roof-rib", "#466170"),
    "frame": make_material("MAT-frame", "#263238", metallic=0.15),
    "steel": make_material("MAT-steel", "#8D989D", metallic=0.25),
    "machine": make_material("MAT-machine", "#4C5C67"),
    "machine_dark": make_material("MAT-machine-dark", "#303C45"),
    "motor_yellow": make_material("MAT-safety-yellow", "#D6AD3A"),
    "orange": make_material("MAT-orange", "#D57632"),
    "copper": make_material("MAT-copper", "#B56C39", roughness=0.4, metallic=0.35),
    "porcelain": make_material("MAT-porcelain", "#80513C"),
    "phase_a": make_material("MAT-phase-a", "#DDB23D"),
    "phase_b": make_material("MAT-phase-b", "#4D9F68"),
    "phase_c": make_material("MAT-phase-c", "#C85248"),
    "earth_green": make_material("MAT-earth-green", "#4C9A59"),
    "rubber": make_material("MAT-rubber", "#242A2E"),
}


def new_collection(name):
    collection = bpy.data.collections.new(name)
    scene.collection.children.link(collection)
    return collection


COL_WORKSHOP = new_collection("COL_Workshop")
COL_GENERATOR = new_collection("COL_Generator")
COL_ELECTRICAL = new_collection("COL_Electrical")
COL_TERMINALS = new_collection("COL_Terminals")
COL_PREVIEW = new_collection("COL_Preview")
MODEL_COLLECTIONS = (COL_WORKSHOP, COL_GENERATOR, COL_ELECTRICAL, COL_TERMINALS)
MODEL_OBJECTS = []


def finish_mesh(mesh, material, name, collection, bevel):
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.recalc_face_normals(bm, faces=list(bm.faces))
    if bevel > 0.0:
        bmesh.ops.bevel(
            bm,
            geom=list(bm.edges),
            offset=bevel,
            offset_type="OFFSET",
            segments=1,
            profile=0.5,
            affect="EDGES",
            clamp_overlap=True,
            loop_slide=True,
        )
        bmesh.ops.recalc_face_normals(bm, faces=list(bm.faces))
    bm.to_mesh(mesh)
    bm.free()
    mesh.validate()
    for polygon in mesh.polygons:
        polygon.use_smooth = False
    if isinstance(material, (list, tuple)):
        for entry in material:
            mesh.materials.append(entry)
    else:
        mesh.materials.append(material)
    obj = bpy.data.objects.new(name, mesh)
    collection.objects.link(obj)
    MODEL_OBJECTS.append(obj)
    return obj


def add_box(name, center, size, material, collection, bevel=0.0, rot=None):
    hx, hy, hz = (dimension / 2.0 for dimension in size)
    vertices = [
        Vector((x, y, z))
        for x in (-hx, hx)
        for y in (-hy, hy)
        for z in (-hz, hz)
    ]
    if rot is not None:
        vertices = [rot @ vertex for vertex in vertices]
    center = Vector(center)
    vertices = [vertex + center for vertex in vertices]
    faces = [
        (0, 1, 3, 2),
        (4, 6, 7, 5),
        (0, 4, 5, 1),
        (2, 3, 7, 6),
        (0, 2, 6, 4),
        (1, 5, 7, 3),
    ]
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(vertices, [], faces)
    mesh.update()
    return finish_mesh(mesh, material, name, collection, bevel)


def add_cylinder(
    name,
    center,
    radius,
    depth,
    material,
    collection,
    axis="Z",
    sides=24,
    bevel=0.0,
    radius_top=None,
):
    radius_top = radius if radius_top is None else radius_top
    vertices = []
    for z, r in ((-depth / 2.0, radius), (depth / 2.0, radius_top)):
        for index in range(sides):
            angle = 2.0 * math.pi * index / sides
            vertices.append(Vector((r * math.cos(angle), r * math.sin(angle), z)))
    faces = [tuple(reversed(range(sides))), tuple(range(sides, 2 * sides))]
    for index in range(sides):
        nxt = (index + 1) % sides
        faces.append((index, nxt, sides + nxt, sides + index))
    rotation = {
        "Z": Matrix.Identity(3),
        "X": Vector((0, 0, 1)).rotation_difference(Vector((1, 0, 0))).to_matrix(),
        "Y": Vector((0, 0, 1)).rotation_difference(Vector((0, 1, 0))).to_matrix(),
    }[axis]
    center = Vector(center)
    vertices = [rotation @ vertex + center for vertex in vertices]
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(vertices, [], faces)
    mesh.update()
    return finish_mesh(mesh, material, name, collection, bevel)


def add_prism_yz(name, profile, x_center, thickness, material, collection, bevel=0.0):
    x0 = x_center - thickness / 2.0
    x1 = x_center + thickness / 2.0
    vertices = [Vector((x0, y, z)) for y, z in profile] + [
        Vector((x1, y, z)) for y, z in profile
    ]
    count = len(profile)
    faces = [tuple(reversed(range(count))), tuple(range(count, 2 * count))]
    for index in range(count):
        nxt = (index + 1) % count
        faces.append((index, nxt, count + nxt, count + index))
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(vertices, [], faces)
    mesh.update()
    return finish_mesh(mesh, material, name, collection, bevel)


def smoothed_path(control_points, samples=10):
    points = [Vector(point) for point in control_points]
    extended = [points[0]] + points + [points[-1]]
    path = []
    for index in range(1, len(extended) - 2):
        p0, p1, p2, p3 = extended[index - 1 : index + 3]
        for step in range(samples):
            t = step / samples
            point = 0.5 * (
                2.0 * p1
                + (-p0 + p2) * t
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t
            )
            path.append(point)
    path.append(points[-1])
    cleaned = []
    for point in path:
        if not cleaned or (point - cleaned[-1]).length > 1e-6:
            cleaned.append(point)
    return cleaned


def add_tube(name, points, radius, material, collection, sides=10, smooth=False):
    if smooth:
        points = smoothed_path(points)
    points = [Vector(point) for point in points]
    vertices = []
    previous_normal = None
    for index, point in enumerate(points):
        if index == 0:
            tangent = (points[1] - point).normalized()
        elif index == len(points) - 1:
            tangent = (point - points[index - 1]).normalized()
        else:
            tangent = (points[index + 1] - points[index - 1]).normalized()
        if previous_normal is None:
            reference = Vector((0, 0, 1))
            if abs(reference.dot(tangent)) > 0.9:
                reference = Vector((0, 1, 0))
            normal = tangent.cross(reference).normalized()
        else:
            normal = previous_normal - tangent * previous_normal.dot(tangent)
            if normal.length < 1e-6:
                reference = Vector((0, 0, 1))
                if abs(reference.dot(tangent)) > 0.9:
                    reference = Vector((0, 1, 0))
                normal = tangent.cross(reference)
            normal.normalize()
        previous_normal = normal
        binormal = tangent.cross(normal).normalized()
        for side in range(sides):
            angle = 2.0 * math.pi * side / sides
            offset = normal * math.cos(angle) + binormal * math.sin(angle)
            vertices.append(point + offset * radius)
    faces = [
        tuple(reversed(range(sides))),
        tuple(range((len(points) - 1) * sides, len(points) * sides)),
    ]
    for segment in range(len(points) - 1):
        for side in range(sides):
            nxt = (side + 1) % sides
            a = segment * sides + side
            b = segment * sides + nxt
            c = (segment + 1) * sides + nxt
            d = (segment + 1) * sides + side
            faces.append((a, b, c, d))
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(vertices, [], faces)
    mesh.update()
    return finish_mesh(mesh, material, name, collection, 0.0)


def add_striped_tube(
    name,
    control_points,
    radius,
    materials,
    collection,
    sides=8,
    stripe_length=0.075,
):
    points = smoothed_path(control_points)
    vertices = []
    previous_normal = None
    for index, point in enumerate(points):
        if index == 0:
            tangent = (points[1] - point).normalized()
        elif index == len(points) - 1:
            tangent = (point - points[index - 1]).normalized()
        else:
            tangent = (points[index + 1] - points[index - 1]).normalized()
        if previous_normal is None:
            reference = Vector((0, 0, 1))
            if abs(reference.dot(tangent)) > 0.9:
                reference = Vector((0, 1, 0))
            normal = tangent.cross(reference).normalized()
        else:
            normal = previous_normal - tangent * previous_normal.dot(tangent)
            if normal.length < 1e-6:
                reference = Vector((0, 0, 1))
                if abs(reference.dot(tangent)) > 0.9:
                    reference = Vector((0, 1, 0))
                normal = tangent.cross(reference)
            normal.normalize()
        previous_normal = normal
        binormal = tangent.cross(normal).normalized()
        for side in range(sides):
            angle = 2.0 * math.pi * side / sides
            offset = normal * math.cos(angle) + binormal * math.sin(angle)
            vertices.append(point + offset * radius)
    faces = [
        tuple(reversed(range(sides))),
        tuple(range((len(points) - 1) * sides, len(points) * sides)),
    ]
    face_materials = [0, 0]
    distances = [0.0]
    for a, b in zip(points, points[1:]):
        distances.append(distances[-1] + (b - a).length)
    for segment in range(len(points) - 1):
        midpoint = (distances[segment] + distances[segment + 1]) / 2.0
        material_index = int(midpoint / stripe_length) % 2
        for side in range(sides):
            nxt = (side + 1) % sides
            a = segment * sides + side
            b = segment * sides + nxt
            c = (segment + 1) * sides + nxt
            d = (segment + 1) * sides + side
            faces.append((a, b, c, d))
            face_materials.append(material_index)
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(vertices, [], faces)
    mesh.update()
    for polygon, material_index in zip(mesh.polygons, face_materials):
        polygon.material_index = material_index
    return finish_mesh(mesh, list(materials), name, collection, 0.0)


# ---------------------------------------------------------------------------
# Workshop shell

add_box("GEO-slab", (0, 0, 0.06), (2.80, 1.80, 0.12), MATERIALS["concrete"], COL_WORKSHOP, 0.035)
add_box("GEO-floor", (0, -0.01, 0.13), (2.42, 1.42, 0.02), MATERIALS["floor"], COL_WORKSHOP, 0.006)

wall_top = 2.06
wall_bottom = 0.12

# Front wall around the open bay
for side, x_center in (("L", -1.06), ("R", 1.06)):
    add_box(
        f"GEO-front-pier-{side}",
        (x_center, -0.74, (wall_top + wall_bottom) / 2),
        (0.44, 0.08, wall_top - wall_bottom),
        MATERIALS["wall"],
        COL_WORKSHOP,
        0.015,
    )
add_box(
    "GEO-front-lintel",
    (0, -0.74, 1.94),
    (2.56, 0.08, 0.24),
    MATERIALS["wall"],
    COL_WORKSHOP,
    0.012,
)
for side, x_center in (("L", -1.24), ("R", 1.24)):
    add_box(
        f"GEO-side-wall-{side}",
        (x_center, 0, (2.02 + wall_bottom) / 2),
        (0.08, 1.56, 2.02 - wall_bottom),
        MATERIALS["wall"],
        COL_WORKSHOP,
        0.012,
    )
    add_prism_yz(
        f"GEO-gable-{side}",
        [(-0.78, 1.99), (0.78, 1.99), (0.0, 2.50)],
        x_center,
        0.08,
        MATERIALS["wall"],
        COL_WORKSHOP,
        0.01,
    )
add_box(
    "GEO-back-wall",
    (0, 0.74, (wall_top + wall_bottom) / 2),
    (2.56, 0.08, wall_top - wall_bottom),
    MATERIALS["wall"],
    COL_WORKSHOP,
    0.012,
)

# Roll-up shutter housing, frame and threshold
add_box("GEO-shutter-housing", (0, -0.83, 1.79), (1.83, 0.11, 0.15), MATERIALS["frame"], COL_WORKSHOP, 0.018)
add_box("GEO-shutter-rib", (0, -0.889, 1.79), (1.70, 0.018, 0.025), MATERIALS["steel"], COL_WORKSHOP, 0.004)
for side, x_center in (("L", -0.86), ("R", 0.86)):
    add_box(
        f"GEO-door-post-{side}",
        (x_center, -0.81, 0.90),
        (0.075, 0.07, 1.56),
        MATERIALS["frame"],
        COL_WORKSHOP,
        0.012,
    )
add_box("GEO-front-accent", (0, -0.79, 1.875), (1.90, 0.03, 0.055), MATERIALS["orange"], COL_WORKSHOP, 0.008)

# Corrugated wall ribs
for x in (-1.20, -1.10, -1.00, 0.98, 1.08, 1.18):
    add_box(
        f"GEO-front-rib-{x:.2f}",
        (x, -0.7925, 0.97),
        (0.03, 0.025, 1.70),
        MATERIALS["wall_rib"],
        COL_WORKSHOP,
        0.0,
    )
for index in range(13):
    x = -1.20 + index * 0.20
    add_box(
        f"GEO-lintel-rib-{index}",
        (x, -0.7925, 1.965),
        (0.03, 0.025, 0.18),
        MATERIALS["wall_rib"],
        COL_WORKSHOP,
        0.0,
    )
for side, x in (("L", -1.2925), ("R", 1.2925)):
    for index in range(11):
        y = -0.65 + index * 0.13
        add_box(
            f"GEO-side-rib-{side}-{index}",
            (x, y, 1.07),
            (0.025, 0.028, 1.90),
            MATERIALS["wall_rib"],
            COL_WORKSHOP,
            0.0,
        )
for index in range(13):
    x = -1.20 + index * 0.20
    add_box(
        f"GEO-back-rib-{index}",
        (x, 0.7925, 1.07),
        (0.03, 0.025, 1.90),
        MATERIALS["wall_rib"],
        COL_WORKSHOP,
        0.0,
    )

# Louver vents on both side walls
for side, sign in (("L", -1.0), ("R", 1.0)):
    x_frame = sign * 1.302
    add_box(
        f"GEO-louver-frame-{side}",
        (x_frame, 0.20, 1.42),
        (0.045, 0.55, 0.36),
        MATERIALS["frame"],
        COL_WORKSHOP,
        0.008,
    )
    for index in range(6):
        z = 1.275 + index * 0.058
        rot = Matrix.Rotation(sign * math.radians(28), 3, "Y")
        add_box(
            f"GEO-louver-slat-{side}-{index}",
            (sign * 1.329, 0.20, z),
            (0.018, 0.47, 0.042),
            MATERIALS["steel"],
            COL_WORKSHOP,
            0.004,
            rot,
        )

# Roof panels, ribs, trim and ridge cap
roof_theta = math.atan2(0.51, 0.84)
roof_length = math.hypot(0.84, 0.51)
for side, sign in (("front", -1.0), ("back", 1.0)):
    angle = -sign * roof_theta
    rotation = Matrix.Rotation(angle, 3, "X")
    normal = rotation @ Vector((0, 0, 1))
    center = Vector((0, sign * 0.42, 2.305))
    add_box(
        f"GEO-roof-{side}",
        center,
        (2.72, roof_length, 0.06),
        MATERIALS["roof"],
        COL_WORKSHOP,
        0.01,
        rotation,
    )
    for index in range(12):
        x = -1.22 + index * 0.222
        rib_center = center + normal * (0.03 + 0.011)
        add_box(
            f"GEO-roof-rib-{side}-{index}",
            (x, rib_center.y, rib_center.z),
            (0.042, roof_length - 0.03, 0.022),
            MATERIALS["roof_rib"],
            COL_WORKSHOP,
            0.0,
            rotation,
        )
    for side_x, sign_x in (("L", -1.0), ("R", 1.0)):
        trim_center = center + normal * 0.012
        add_box(
            f"GEO-bargeboard-{side}-{side_x}",
            (sign_x * 1.352, trim_center.y, trim_center.z),
            (0.035, roof_length + 0.015, 0.07),
            MATERIALS["frame"],
            COL_WORKSHOP,
            0.006,
            rotation,
        )
    add_box(
        f"GEO-eave-fascia-{side}",
        (0, sign * 0.85, 2.06),
        (2.72, 0.04, 0.08),
        MATERIALS["frame"],
        COL_WORKSHOP,
        0.006,
    )
add_box("GEO-ridge-cap", (0, 0, 2.615), (2.70, 0.15, 0.04), MATERIALS["frame"], COL_WORKSHOP, 0.008)

# Interior roof frames
for sign in (-1.0, 1.0):
    rotation = Matrix.Rotation(-sign * roof_theta, 3, "X")
    normal = rotation @ Vector((0, 0, 1))
    center = Vector((0, sign * 0.42, 2.305))
    for x in (-0.82, 0.82):
        rafter_center = center - normal * 0.067
        add_box(
            f"GEO-rafter-{sign}-{x}",
            (x, rafter_center.y, rafter_center.z),
            (0.075, roof_length - 0.02, 0.075),
            MATERIALS["frame"],
            COL_WORKSHOP,
            0.008,
            rotation,
        )
for x in (-0.82, 0.82):
    add_box(
        f"GEO-tie-beam-{x}",
        (x, 0, 1.94),
        (0.06, 1.50, 0.075),
        MATERIALS["frame"],
        COL_WORKSHOP,
        0.01,
    )

# Threshold, bollards and slab anchors
for index in range(8):
    x = -0.735 + index * 0.21
    material = MATERIALS["motor_yellow"] if index % 2 == 0 else MATERIALS["frame"]
    add_box(
        f"GEO-threshold-{index}",
        (x, -0.84, 0.123),
        (0.21, 0.075, 0.008),
        material,
        COL_WORKSHOP,
        0.002,
    )
for side, x in (("L", -0.98), ("R", 0.98)):
    add_cylinder(
        f"GEO-bollard-{side}",
        (x, -0.84, 0.43),
        0.043,
        0.62,
        MATERIALS["motor_yellow"],
        COL_WORKSHOP,
        sides=20,
        bevel=0.003,
    )
    add_cylinder(
        f"GEO-bollard-band-{side}",
        (x, -0.84, 0.52),
        0.046,
        0.09,
        MATERIALS["frame"],
        COL_WORKSHOP,
        sides=20,
    )

# ---------------------------------------------------------------------------
# Generator, terminal box and neutral-ground assembly

plinth = add_box(
    "GEO-generator-plinth",
    (0, -0.17, 0.257),
    (1.64, 0.76, 0.244),
    MATERIALS["concrete"],
    COL_GENERATOR,
    0.035,
)
for x in (-0.72, 0.72):
    for y in (-0.48, 0.12):
        add_cylinder(
            f"GEO-plinth-bolt-{x}-{y}",
            (x, y, 0.385),
            0.022,
            0.025,
            MATERIALS["steel"],
            COL_GENERATOR,
            sides=12,
        )

motor_y = -0.15
motor_z = 0.80
for side, x in (("L", -0.31), ("R", 0.31)):
    add_box(
        f"GEO-motor-foot-{side}",
        (x, motor_y, 0.455),
        (0.15, 0.43, 0.16),
        MATERIALS["machine_dark"],
        COL_GENERATOR,
        0.016,
    )
add_cylinder(
    "GEO-stator",
    (0, motor_y, motor_z),
    0.33,
    0.82,
    MATERIALS["machine"],
    COL_GENERATOR,
    axis="X",
    sides=32,
    bevel=0.012,
)
for sign in (-1.0, 1.0):
    add_cylinder(
        f"GEO-stator-ring-{sign}",
        (sign * 0.421, motor_y, motor_z),
        0.347,
        0.038,
        MATERIALS["steel"],
        COL_GENERATOR,
        axis="X",
        sides=32,
        bevel=0.008,
    )

# Radial cooling fins around the stator, leaving room for feet and terminal box.
for index in range(16):
    angle = 360.0 * index / 16
    if min(abs(angle - 90.0), abs(angle - 270.0)) <= 36.0:
        continue
    radians = math.radians(angle)
    rotation = Matrix.Rotation(radians, 3, "X")
    offset = rotation @ Vector((0, 0, 0.33 + 0.022))
    add_box(
        f"GEO-stator-fin-{index}",
        (0, motor_y + offset.y, motor_z + offset.z),
        (0.68, 0.035, 0.048),
        MATERIALS["machine_dark"],
        COL_GENERATOR,
        0.006,
        rotation,
    )

add_cylinder(
    "GEO-bearing-housing",
    (-0.475, motor_y, motor_z),
    0.155,
    0.09,
    MATERIALS["machine_dark"],
    COL_GENERATOR,
    axis="X",
    sides=24,
    bevel=0.012,
)
add_cylinder(
    "GEO-shaft",
    (-0.58, motor_y, motor_z),
    0.055,
    0.17,
    MATERIALS["steel"],
    COL_GENERATOR,
    axis="X",
    sides=20,
    bevel=0.006,
)
add_cylinder(
    "GEO-coupling",
    (-0.565, motor_y, motor_z),
    0.105,
    0.05,
    MATERIALS["steel"],
    COL_GENERATOR,
    axis="X",
    sides=24,
    bevel=0.01,
)
add_cylinder(
    "GEO-exciter",
    (0.572, motor_y, motor_z),
    0.215,
    0.29,
    MATERIALS["machine"],
    COL_GENERATOR,
    axis="X",
    sides=28,
    bevel=0.012,
)
add_cylinder(
    "GEO-exciter-band",
    (0.57, motor_y, motor_z),
    0.222,
    0.055,
    MATERIALS["orange"],
    COL_GENERATOR,
    axis="X",
    sides=28,
    bevel=0.006,
)
add_cylinder(
    "GEO-exciter-end",
    (0.73, motor_y, motor_z),
    0.18,
    0.036,
    MATERIALS["machine_dark"],
    COL_GENERATOR,
    axis="X",
    sides=28,
    bevel=0.008,
)

# Open terminal box on top of the stator
box_x = 0.0
box_y = motor_y
box_base_z = 1.205
add_box(
    "GEO-terminal-box",
    (box_x, box_y, 1.15),
    (0.44, 0.30, 0.13),
    MATERIALS["machine_dark"],
    COL_GENERATOR,
    0.014,
)
add_box(
    "GEO-terminal-board",
    (box_x, box_y, 1.221),
    (0.39, 0.25, 0.02),
    MATERIALS["rubber"],
    COL_GENERATOR,
    0.004,
)
for name, center, size in (
    ("front", (box_x, box_y - 0.137, 1.255), (0.44, 0.026, 0.08)),
    ("back", (box_x, box_y + 0.137, 1.255), (0.44, 0.026, 0.08)),
    ("left", (box_x - 0.207, box_y, 1.255), (0.026, 0.30, 0.08)),
    ("right", (box_x + 0.207, box_y, 1.255), (0.026, 0.30, 0.08)),
):
    add_box(
        f"GEO-terminal-rim-{name}",
        center,
        size,
        MATERIALS["machine_dark"],
        COL_GENERATOR,
        0.005,
    )
add_box(
    "GEO-terminal-divider",
    (box_x, box_y, 1.252),
    (0.40, 0.018, 0.045),
    MATERIALS["steel"],
    COL_GENERATOR,
    0.004,
)

phases = (
    ("A", -0.115, MATERIALS["phase_a"]),
    ("B", 0.0, MATERIALS["phase_b"]),
    ("C", 0.115, MATERIALS["phase_c"]),
)
for phase, x, phase_material in phases:
    for row, y in (("line", box_y - 0.07), ("neutral", box_y + 0.07)):
        add_cylinder(
            f"GEO-stud-{phase}-{row}",
            (x, y, 1.265),
            0.018,
            0.075,
            MATERIALS["copper"],
            COL_GENERATOR,
            sides=12,
            bevel=0.003,
        )
        add_cylinder(
            f"GEO-stud-collar-{phase}-{row}",
            (x, y, 1.245),
            0.029,
            0.018,
            phase_material,
            COL_GENERATOR,
            sides=14,
        )

# Copper neutral busbar on two porcelain standoffs, in front of the machine
neutral_bar_y = -0.485
neutral_bar_z = 0.622
add_box(
    "GEO-neutral-bar",
    (-0.33, neutral_bar_y, neutral_bar_z),
    (0.37, 0.058, 0.036),
    MATERIALS["copper"],
    COL_ELECTRICAL,
    0.008,
)
for index, x in enumerate((-0.44, -0.33, -0.22)):
    add_cylinder(
        f"GEO-neutral-bolt-{index}",
        (x, neutral_bar_y, neutral_bar_z + 0.023),
        0.016,
        0.018,
        MATERIALS["steel"],
        COL_ELECTRICAL,
        sides=12,
    )
for side, x in (("L", -0.42), ("R", -0.24)):
    add_cylinder(
        f"GEO-neutral-insulator-{side}",
        (x, neutral_bar_y, 0.492),
        0.04,
        0.23,
        MATERIALS["porcelain"],
        COL_ELECTRICAL,
        sides=20,
        bevel=0.004,
    )
    add_cylinder(
        f"GEO-neutral-insulator-foot-{side}",
        (x, neutral_bar_y, 0.392),
        0.055,
        0.035,
        MATERIALS["steel"],
        COL_ELECTRICAL,
        sides=20,
    )

# Phase feeders: terminal box line studs to the three roof bushings.
feeder_paths = {
    "A": [
        (-0.115, box_y - 0.07, 1.295),
        (-0.14, -0.26, 1.48),
        (-0.31, -0.31, 1.79),
        (-0.54, -0.25, 2.10),
        (-0.65, -0.11, 2.34),
        (-0.65, 0.0, 2.49),
    ],
    "B": [
        (0.0, box_y - 0.07, 1.295),
        (0.0, -0.28, 1.55),
        (0.0, -0.31, 1.91),
        (0.0, -0.22, 2.21),
        (0.0, -0.08, 2.42),
        (0.0, 0.0, 2.51),
    ],
    "C": [
        (0.115, box_y - 0.07, 1.295),
        (0.15, -0.26, 1.51),
        (0.33, -0.31, 1.81),
        (0.55, -0.25, 2.11),
        (0.65, -0.11, 2.34),
        (0.65, 0.0, 2.49),
    ],
}
for phase, path in feeder_paths.items():
    add_tube(
        f"GEO-feeder-{phase}",
        path,
        0.023,
        MATERIALS[f"phase_{phase.lower()}"],
        COL_ELECTRICAL,
        sides=10,
        smooth=True,
    )

# Winding ends: three neutral tails converge on the copper busbar.
tail_paths = {
    "A": [
        (-0.115, box_y + 0.07, 1.295),
        (-0.16, -0.17, 1.26),
        (-0.29, -0.33, 1.14),
        (-0.43, -0.455, 0.94),
        (-0.455, -0.49, 0.78),
        (-0.44, neutral_bar_y, 0.652),
    ],
    "B": [
        (0.0, box_y + 0.07, 1.295),
        (-0.03, -0.20, 1.23),
        (-0.16, -0.38, 1.09),
        (-0.33, -0.48, 0.90),
        (-0.35, -0.49, 0.76),
        (-0.33, neutral_bar_y, 0.652),
    ],
    "C": [
        (0.115, box_y + 0.07, 1.295),
        (0.06, -0.22, 1.21),
        (-0.07, -0.40, 1.04),
        (-0.23, -0.485, 0.85),
        (-0.24, -0.49, 0.73),
        (-0.22, neutral_bar_y, 0.652),
    ],
}
for phase, path in tail_paths.items():
    path[-1] = (path[-1][0], neutral_bar_y, 0.648)
    add_tube(
        f"GEO-neutral-tail-{phase}",
        path,
        0.014,
        MATERIALS[f"phase_{phase.lower()}"],
        COL_ELECTRICAL,
        sides=8,
        smooth=True,
    )

# Neutral-to-earth conductor: yellow with green bands, down to a floor electrode.
add_striped_tube(
    "GEO-ground-conductor",
    [
        (-0.505, neutral_bar_y, 0.622),
        (-0.58, -0.535, 0.56),
        (-0.63, -0.59, 0.44),
        (-0.64, -0.63, 0.34),
        (-0.64, -0.635, 0.26),
    ],
    0.018,
    [MATERIALS["motor_yellow"], MATERIALS["earth_green"]],
    COL_ELECTRICAL,
    sides=8,
    stripe_length=0.075,
)

add_box(
    "GEO-ground-plate",
    (-0.64, -0.635, 0.154),
    (0.23, 0.125, 0.028),
    MATERIALS["copper"],
    COL_ELECTRICAL,
    0.008,
)
for x in (-0.725, -0.555):
    for y in (-0.665, -0.605):
        add_cylinder(
            f"GEO-ground-plate-bolt-{x}-{y}",
            (x, y, 0.174),
            0.014,
            0.012,
            MATERIALS["steel"],
            COL_ELECTRICAL,
            sides=12,
        )
add_cylinder(
    "GEO-ground-rod",
    (-0.655, -0.635, 0.206),
    0.03,
    0.08,
    MATERIALS["copper"],
    COL_ELECTRICAL,
    sides=18,
    bevel=0.003,
)
add_cylinder(
    "GEO-ground-clamp",
    (-0.655, -0.635, 0.248),
    0.04,
    0.022,
    MATERIALS["steel"],
    COL_ELECTRICAL,
    sides=18,
    bevel=0.004,
)

# ---------------------------------------------------------------------------
# Roof output terminals (exactly three, anchors at z = 3.0)

PORT_X = (-0.65, 0.0, 0.65)
for phase, x, phase_material in (
    ("A", PORT_X[0], MATERIALS["phase_a"]),
    ("B", PORT_X[1], MATERIALS["phase_b"]),
    ("C", PORT_X[2], MATERIALS["phase_c"]),
):
    add_cylinder(
        f"GEO-bushing-base-{phase}",
        (x, 0, 2.651),
        0.09,
        0.03,
        MATERIALS["frame"],
        COL_TERMINALS,
        sides=20,
        bevel=0.006,
    )
    add_cylinder(
        f"GEO-bushing-flange-{phase}",
        (x, 0, 2.68),
        0.068,
        0.028,
        MATERIALS["steel"],
        COL_TERMINALS,
        sides=20,
    )
    add_cylinder(
        f"GEO-bushing-core-{phase}",
        (x, 0, 2.80),
        0.05,
        0.24,
        MATERIALS["porcelain"],
        COL_TERMINALS,
        sides=20,
    )
    add_cylinder(
        f"GEO-bushing-phase-{phase}",
        (x, 0, 2.716),
        0.075,
        0.032,
        phase_material,
        COL_TERMINALS,
        sides=20,
    )
    for index in range(4):
        z = 2.75 + index * 0.052
        add_cylinder(
            f"GEO-bushing-shed-{phase}-{index}",
            (x, 0, z),
            0.091 - index * 0.003,
            0.022,
            MATERIALS["porcelain"],
            COL_TERMINALS,
            sides=20,
            bevel=0.005,
        )
    add_cylinder(
        f"GEO-bushing-cap-{phase}",
        (x, 0, 2.9575),
        0.046,
        0.085,
        MATERIALS["copper"],
        COL_TERMINALS,
        sides=20,
        bevel=0.006,
    )
    add_cylinder(
        f"GEO-bushing-cap-ring-{phase}",
        (x, 0, 2.936),
        0.06,
        0.022,
        MATERIALS["copper"],
        COL_TERMINALS,
        sides=20,
        bevel=0.004,
    )

# ---------------------------------------------------------------------------
# Interior control cabinet and conduit

add_box(
    "GEO-control-cabinet",
    (-0.79, 0.615, 0.82),
    (0.40, 0.16, 1.10),
    MATERIALS["machine_dark"],
    COL_GENERATOR,
    0.018,
)
add_box(
    "GEO-control-door",
    (-0.79, 0.531, 0.82),
    (0.34, 0.014, 0.98),
    MATERIALS["machine"],
    COL_GENERATOR,
    0.004,
)
for index, (x, material) in enumerate(
    ((-0.89, MATERIALS["phase_a"]), (-0.79, MATERIALS["phase_b"]), (-0.69, MATERIALS["phase_c"]))
):
    add_cylinder(
        f"GEO-control-lamp-{index}",
        (x, 0.519, 1.15),
        0.024,
        0.022,
        material,
        COL_GENERATOR,
        axis="Y",
        sides=16,
        bevel=0.004,
    )
add_box("GEO-control-handle", (-0.64, 0.519, 0.82), (0.018, 0.02, 0.11), MATERIALS["steel"], COL_GENERATOR, 0.004)
add_tube(
    "GEO-control-conduit",
    [(-0.99, 0.64, 1.37), (-1.03, 0.66, 1.60), (-1.03, 0.67, 1.92)],
    0.022,
    MATERIALS["steel"],
    COL_GENERATOR,
    sides=10,
    smooth=True,
)

# ---------------------------------------------------------------------------
# Preview scene (kept in its own collection, never exported)

preview_floor = add_box(
    "PREVIEW-floor",
    (0, 0, -0.025),
    (18.0, 18.0, 0.05),
    make_material("MAT-preview-floor", "#C7C6C0", roughness=0.8),
    COL_PREVIEW,
    0.0,
)
MODEL_OBJECTS.remove(preview_floor)

camera_data = bpy.data.cameras.new("PREVIEW-camera")
camera = bpy.data.objects.new("PREVIEW-camera", camera_data)
COL_PREVIEW.objects.link(camera)
camera_data.lens = 58.0
scene.camera = camera


def aim_camera(location, target):
    camera.location = Vector(location)
    direction = Vector(target) - Vector(location)
    camera.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()


def add_area_light(name, location, target, energy, size, color):
    light_data = bpy.data.lights.new(name, "AREA")
    light_data.energy = energy
    light_data.shape = "DISK"
    light_data.size = size
    light_data.color = color
    light = bpy.data.objects.new(name, light_data)
    COL_PREVIEW.objects.link(light)
    light.location = Vector(location)
    light.rotation_euler = (Vector(target) - Vector(location)).to_track_quat("-Z", "Y").to_euler()
    return light


add_area_light("PREVIEW-key", (-3.8, -5.0, 6.0), (0, -0.1, 1.2), 1250.0, 4.0, (1.0, 0.94, 0.86))
add_area_light("PREVIEW-fill", (4.5, -2.5, 3.5), (0, -0.1, 1.2), 520.0, 3.5, (0.80, 0.89, 1.0))
add_area_light("PREVIEW-rim", (1.5, 4.5, 5.0), (0, 0.1, 1.6), 850.0, 3.0, (1.0, 0.92, 0.82))

world = bpy.data.worlds.get("World") or bpy.data.worlds.new("World")
scene.world = world
world.use_nodes = True
background = world.node_tree.nodes.get("Background")
background.inputs["Color"].default_value = (0.56, 0.61, 0.64, 1.0)
background.inputs["Strength"].default_value = 0.45

scene.render.engine = "BLENDER_EEVEE"
scene.render.resolution_x = 1200
scene.render.resolution_y = 900
scene.render.resolution_percentage = 100
scene.render.image_settings.file_format = "PNG"
scene.render.film_transparent = False
scene.view_settings.look = "AgX - Medium High Contrast"
scene.render.image_settings.color_mode = "RGB"
aim_camera((-4.5, -6.3, 3.7), (0.0, 0.0, 1.42))

def append_port_markers(path, markers):
    """Adds marker nodes and single three-point LINE_STRIP meshes to a GLB.

    The Blender exporter emits ordinary geometry only; port markers are
    appended here so each node carries the role extras and each marker mesh is
    a single LINE_STRIP primitive exactly as the resource loader requires.
    """
    with open(path, "rb") as source:
        data = source.read()
    if data[:4] != b"glTF":
        raise RuntimeError("unexpected GLB header")
    position = 12
    chunks = []
    while position < len(data):
        length, chunk_type = struct.unpack_from("<II", data, position)
        chunks.append((chunk_type, data[position + 8 : position + 8 + length]))
        position += 8 + length
    document = json.loads(chunks[0][1].decode("utf-8"))
    binary = bytearray(chunks[1][1]) if len(chunks) > 1 else bytearray()

    def to_gltf(point):
        x, y, z = point
        return [x, z, -y]

    scene_index = document.get("scene", 0)
    roots = document["scenes"][scene_index].setdefault("nodes", [])
    for role_index, (position, normal, direction) in enumerate(markers):
        end = position
        middle = [position[k] - direction[k] for k in range(3)]
        start = [middle[k] - normal[k] for k in range(3)]
        while len(binary) % 4:
            binary.append(0)
        offset = len(binary)
        for point in (start, middle, end):
            binary += struct.pack("<3f", *to_gltf(point))
        view_index = len(document.setdefault("bufferViews", []))
        document["bufferViews"].append(
            {"buffer": 0, "byteOffset": offset, "byteLength": 36}
        )
        accessor_index = len(document.setdefault("accessors", []))
        document["accessors"].append(
            {
                "bufferView": view_index,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
            }
        )
        mesh_index = len(document.setdefault("meshes", []))
        document["meshes"].append(
            {
                "primitives": [
                    {
                        "attributes": {"POSITION": accessor_index},
                        "mode": 3,
                    }
                ]
            }
        )
        node_index = len(document.setdefault("nodes", []))
        document["nodes"].append(
            {"mesh": mesh_index, "extras": {"port": role_index}}
        )
        roots.append(node_index)

    while len(binary) % 4:
        binary.append(0)
    if document.get("buffers"):
        document["buffers"][0]["byteLength"] = len(binary)
    json_bytes = json.dumps(
        document, separators=(",", ":"), ensure_ascii=False
    ).encode("utf-8")
    while len(json_bytes) % 4:
        json_bytes += b" "
    total = 12 + 8 + len(json_bytes) + (8 + len(binary) if binary else 0)
    output = bytearray()
    output += struct.pack("<4sII", b"glTF", 2, total)
    output += struct.pack("<II", len(json_bytes), 0x4E4F534A) + json_bytes
    if binary:
        output += struct.pack("<II", len(binary), 0x004E4942) + binary
    with open(path, "wb") as target:
        target.write(output)


# Select only model objects for the GLB export.
for obj in bpy.data.objects:
    obj.select_set(False)
for obj in MODEL_OBJECTS:
    obj.select_set(True)
bpy.context.view_layer.objects.active = MODEL_OBJECTS[0]

os.makedirs(os.path.dirname(BLEND_PATH), exist_ok=True)
os.makedirs(os.path.dirname(GLB_PATH), exist_ok=True)
os.makedirs(PREVIEW_DIR, exist_ok=True)

bpy.ops.wm.save_as_mainfile(filepath=BLEND_PATH)
bpy.ops.export_scene.gltf(
    filepath=GLB_PATH,
    export_format="GLB",
    use_selection=True,
    export_apply=True,
    export_yup=True,
    export_normals=False,
    export_texcoords=False,
    export_materials="EXPORT",
    export_cameras=False,
    export_lights=False,
    export_animations=False,
    export_skins=False,
    export_morph=False,
    export_extras=False,
)
append_port_markers(GLB_PATH, PORT_MARKERS)

# Geometry report
minimum = Vector((1e9, 1e9, 1e9))
maximum = Vector((-1e9, -1e9, -1e9))
triangles = 0
vertices = 0
for obj in MODEL_OBJECTS:
    for vertex in obj.data.vertices:
        point = obj.matrix_world @ vertex.co
        minimum.x = min(minimum.x, point.x)
        minimum.y = min(minimum.y, point.y)
        minimum.z = min(minimum.z, point.z)
        maximum.x = max(maximum.x, point.x)
        maximum.y = max(maximum.y, point.y)
        maximum.z = max(maximum.z, point.z)
    obj.data.calc_loop_triangles()
    triangles += len(obj.data.loop_triangles)
    vertices += len(obj.data.vertices)
print(
    "WORKSHOP_REPORT "
    f"objects={len(MODEL_OBJECTS)} vertices={vertices} triangles={triangles} "
    f"bounds=({minimum.x:.3f},{minimum.y:.3f},{minimum.z:.3f})"
    f"..({maximum.x:.3f},{maximum.y:.3f},{maximum.z:.3f})"
)

if RENDER:
    views = (
        ("workshop-hero", (-4.5, -6.3, 3.7), (0.0, 0.0, 1.42)),
        ("workshop-front", (0.0, -7.6, 2.6), (0.0, 0.0, 1.45)),
        ("workshop-rear", (5.4, 6.4, 4.0), (0.0, 0.0, 1.32)),
        ("workshop-interior", (-2.1, -4.1, 2.15), (-0.2, -0.4, 0.95)),
    )
    for name, location, target in views:
        aim_camera(location, target)
        scene.render.filepath = os.path.join(PREVIEW_DIR, f"{name}.png")
        bpy.ops.render.render(write_still=True)
    aim_camera((-4.5, -6.3, 3.7), (0.0, 0.0, 1.42))
    bpy.ops.wm.save_as_mainfile(filepath=BLEND_PATH)
