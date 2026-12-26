#!/usr/bin/env python3
"""
Download curated NVIDIA SimReady USD assets (CC-BY-4.0) from Hugging Face
and batch-convert them via Blender 5.3 into optimized PBR .glb files + manifest.json.
"""
import concurrent.futures
import json
import os
import pathlib
import re
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
CACHE = ROOT / ".simready_cache"
OUT_MODELS = ROOT / "assets" / "models"
OUT_THUMBS = ROOT / "assets" / "thumbs"
MANIFEST_PATH = ROOT / "assets" / "manifest.json"

ASSETS = [
    ("generator",       "appliance_powerGenerator_taiwanese_a01", "Diesel Power Generator",    "machine",   1024, 10000),
    ("fabricator",      "equipment_3d_printer_a01",               "Auto-Fabricator 3D Printer","machine",    512,  8000),
    ("welder",          "powerTool_welding_station_a01",          "Arc Welding Station",       "machine",    512,  8000),
    ("turret",          "equipment_airCompressor_a01",            "Pressurized Arc Turret",    "defense",    512,  8000),
    ("conveyor",        "conveyor_belt_a02",                      "Industrial Conveyor Belt",  "logistics",  512,  8000),
    ("breaker",         "warehouse_EF_electricPanel_a01",         "Sector Breaker Panel",      "machine",    512,  6000),
    ("siren",           "equipment_alarm_siren_a01",              "Lockdown Alarm Siren",      "hazard",     512,  5000),
    ("workbench",       "furniture_workbench_modular_a01",        "Modular Workbench",         "machine",    512,  8000),
    ("rack",            "rack_h3m_s01",                           "3m Warehouse Storage Rack", "prop",       512,  8000),
    ("forklift",        "vehicle_forklift_orange_a01",            "Warehouse Forklift",        "prop",      1024, 12000),
    ("pallet",          "pallet_rackable_blue_a01",               "Heavy Rackable Pallet",     "prop",       512,  4000),
    ("crate",           "crate_blue_a01",                         "Supply Crate",              "loot",       512, 16000),
    ("box",             "warehouse_cardboardBox_sealed_b01",      "Cargo Parcel Box",          "loot",       512,  3000),
    ("drum",            "drum_steel_a01",                         "Pressurized Fuel Drum",     "hazard",     512,  4000),
    ("barricade",       "barrier_fence_metal_a02",                "Steel Safety Barricade",    "defense",    512,  6000),
    ("floodlight",      "lighting_taskLight_tripodFlood_a01",     "Tripod Floodlight",         "defense",    512,  6000),
    ("scout_bot",       "robotics_small_bot_a01",                 "Autonomous Scout Bot",      "enemy",      512,  8000),
    ("heavy_bot",       "equipment_robot_trolley_a01",            "Heavy Loader Bot",          "enemy",      512, 24000),
    ("charger",         "equipment_robot_charger_a01",            "Robotics Charging Dock",    "enemy_dock", 512, 28000),
    ("sledge",          "handTool_hammer_sledge_a01",             "Sledgehammer",              "tool",       512,  4000),
    ("drill",           "powerTool_drill_a01",                    "Cordless Power Drill",      "tool",       512,  5000),
    ("medkit",          "safety_firstAidKit_box_plastic_a01",     "First-Aid Kit",             "pickup",     512,  4000),
    ("battery",         "electricalSystem_battery_a01",           "12V Industrial Battery",    "pickup",     512,  4000),
    ("fuel",            "appliance_gasTank_painted_a01",          "Propane Fuel Tank",         "pickup",     512,  4000),
    ("extinguisher",    "fireExtinguisher_abc_a03",               "ABC Fire Extinguisher",     "hazard",     512,  4000),
    ("vending",         "machine_coffee_vending_a01",             "Breakroom Coffee Dispenser","machine",    512,  8000),
]

BLENDER_SCRIPT = r"""
import bpy, json, os, sys, mathutils

argv = sys.argv[sys.argv.index("--") + 1:]
usd_path, glb_path, tex_max_str, max_tris_str, meta_out = argv
tex_max = int(tex_max_str)
max_tris = int(max_tris_str)

bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.wm.usd_import(filepath=usd_path, support_scene_instancing=False)

# Remove non-mesh helper empties while preserving exact world transforms of all meshes
meshes = [o for o in bpy.data.objects if o.type == 'MESH']
if not meshes:
    raise RuntimeError(f"No meshes imported from {usd_path}")

bpy.context.view_layer.update()
saved_mats = {o: o.matrix_world.copy() for o in meshes}
bpy.ops.object.select_all(action='DESELECT')
for o in meshes:
    o.parent = None
    o.matrix_world = saved_mats[o]
for o in list(bpy.data.objects):
    if o.type != 'MESH':
        bpy.data.objects.remove(o, do_unlink=True)
bpy.context.view_layer.update()

# Apply transforms cleanly into mesh data before bounds & decimation
for o in meshes:
    bpy.ops.object.select_all(action='DESELECT')
    o.select_set(True)
    bpy.context.view_layer.objects.active = o
    if o.data.users > 1:
        o.data = o.data.copy()
    bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)

# Compute combined world bounding box across all meshes
min_co = [1e9, 1e9, 1e9]
max_co = [-1e9, -1e9, -1e9]
depsgraph = bpy.context.evaluated_depsgraph_get()
total_tris = 0
for o in bpy.data.objects:
    if o.type != 'MESH':
        continue
    eval_obj = o.evaluated_get(depsgraph)
    mesh = eval_obj.to_mesh()
    total_tris += sum(max(1, len(p.vertices) - 2) for p in mesh.polygons)
    for v in mesh.vertices:
        w = o.matrix_world @ v.co
        for i in range(3):
            if w[i] < min_co[i]: min_co[i] = w[i]
            if w[i] > max_co[i]: max_co[i] = w[i]
    eval_obj.to_mesh_clear()

# Center X, Y and place min Z at 0 directly on mesh vertices (Blender Z-up -> glTF Y-up floor at y=0)
cx = 0.5 * (min_co[0] + max_co[0])
cy = 0.5 * (min_co[1] + max_co[1])
cz = min_co[2]
for o in bpy.data.objects:
    if o.type == 'MESH':
        for v in o.data.vertices:
            v.co.x -= cx
            v.co.y -= cy
            v.co.z -= cz
        o.data.update()

dims = [round(max_co[i] - min_co[i], 4) for i in range(3)]

# Decimate high-poly meshes cleanly to hit triangle budget (no 0.05 floor)
if total_tris > max_tris and total_tris > 0:
    ratio = max(0.005, min(1.0, max_tris / float(total_tris)))
    for o in bpy.data.objects:
        if o.type == 'MESH' and len(o.data.polygons) > 32:
            if o.data.users > 1:
                o.data = o.data.copy()
            mod = o.modifiers.new(name="Decimate", type='DECIMATE')
            mod.ratio = ratio
            bpy.context.view_layer.objects.active = o
            try:
                bpy.ops.object.modifier_apply(modifier=mod.name)
            except Exception:
                pass
    # Measure post-decimation triangle count
    final_tris = sum(sum(max(1, len(p.vertices) - 2) for p in o.data.polygons) for o in bpy.data.objects if o.type == 'MESH')
else:
    final_tris = total_tris

# Resolve UDIM tiled textures to primary tile 1001 so glTF 2.0 can export them cleanly
for mat in bpy.data.materials:
    nt = getattr(mat, "node_tree", None)
    if not nt:
        continue
    for n in nt.nodes:
        if n.type == 'TEX_IMAGE' and n.image is not None:
            img = n.image
            if img.source == 'TILED' or '<UDIM>' in img.filepath or '<UDIM>' in img.name:
                raw_fp = bpy.path.abspath(img.filepath).replace('<UDIM>', '1001')
                if not os.path.exists(raw_fp):
                    # Try finding any tile (1001..1010) in same directory
                    d = os.path.dirname(raw_fp)
                    base_prefix = os.path.basename(img.filepath).split('<UDIM>')[0]
                    if os.path.isdir(d):
                        for fn in sorted(os.listdir(d)):
                            if fn.startswith(base_prefix) and fn.endswith('.png'):
                                raw_fp = os.path.join(d, fn)
                                break
                if os.path.exists(raw_fp):
                    cs = img.colorspace_settings.name
                    new_img = bpy.data.images.load(raw_fp, check_existing=True)
                    new_img.colorspace_settings.name = cs
                    n.image = new_img

# Downscale massive 4K textures to tex_max so GLB files load in milliseconds
for img in list(bpy.data.images):
    if img.source == 'TILED':
        continue
    try:
        w, h = img.size[0], img.size[1]
        if w > tex_max or h > tex_max:
            scale = tex_max / float(max(w, h))
            nw = max(64, int(w * scale))
            nh = max(64, int(h * scale))
            img.scale(nw, nh)
            img.pack()
    except Exception as e:
        print("Warn scaling image:", img.name, e)

# Sanitize materials: unlink any broken/empty TEX_IMAGE or unbacked NORMAL_MAP nodes
# so Blender 5.3 glTF exporter never sees a None texture index.
for mat in bpy.data.materials:
    nt = getattr(mat, "node_tree", None)
    if not nt:
        continue
    bad_nodes = []
    for n in nt.nodes:
        if n.type == 'TEX_IMAGE':
            img = n.image
            if img is None or img.size[0] == 0 or img.size[1] == 0:
                bad_nodes.append(n)
    for n in bad_nodes:
        for out in n.outputs:
            for lk in list(out.links):
                nt.links.remove(lk)
    for n in nt.nodes:
        if n.type == 'NORMAL_MAP':
            col_in = n.inputs.get("Color")
            if col_in is None or not col_in.is_linked:
                for out in n.outputs:
                    for lk in list(out.links):
                        nt.links.remove(lk)
        elif n.type == 'BSDF_PRINCIPLED':
            # Also ensure alpha/clearcoat/emissive have valid finite floats
            for inp in n.inputs:
                if not inp.is_linked and hasattr(inp, "default_value"):
                    dv = inp.default_value
                    if isinstance(dv, float) and (dv != dv or abs(dv) > 1e6):
                        inp.default_value = 0.0

os.makedirs(os.path.dirname(glb_path), exist_ok=True)
bpy.ops.export_scene.gltf(
    filepath=glb_path,
    export_format='GLB',
    export_yup=True,
    export_apply=True,
    export_image_format='JPEG',
    export_image_quality=82,
    export_materials='EXPORT',
    export_texcoords=True,
    export_normals=True,
    export_tangents=False,
)

# Dimensions in glTF Y-up space: [width(X), height(Z->Y), depth(Y->Z)]
meta = {
    "dimensions": [dims[0], dims[2], dims[1]],
    "orig_tris": total_tris,
    "final_tris": final_tris,
    "glb_bytes": os.path.getsize(glb_path),
}
with open(meta_out, "w") as f:
    json.dump(meta, f)
print("EXPORTED", glb_path, meta)
"""

def parse_simready_physics(asset_dir: pathlib.Path):
    info = {"material": "industrial", "density": 2500.0, "staticFriction": 0.4, "restitution": 0.15}
    for rel in ["simready_usd/payloads/Physics/physics.usda", "simready_usd/payloads/materials.usda"]:
        p = asset_dir / rel
        if not p.exists():
            continue
        txt = p.read_text(errors="ignore")
        m = re.search(r'physics:density\s*=\s*([0-9.]+)', txt)
        if m: info["density"] = float(m.group(1))
        m = re.search(r'physics:staticFriction\s*=\s*([0-9.]+)', txt)
        if m: info["staticFriction"] = float(m.group(1))
        m = re.search(r'physics:restitution\s*=\s*([0-9.]+)', txt)
        if m: info["restitution"] = float(m.group(1))
        m = re.search(r'semantics:labels:material\s*=\s*\["([^"]+)"', txt)
        if m: info["material"] = m.group(1)
        m = re.search(r'pxr:usd:physics_fillRatio\s*=\s*([0-9.]+)', txt)
        if m: info["fillRatio"] = float(m.group(1))
    return info

def download_asset(key, sim_id):
    base_api = f"https://huggingface.co/api/datasets/nvidia/simready-assets/tree/main/{sim_id}/simready_usd?recursive=true"
    base_dl = "https://huggingface.co/datasets/nvidia/simready-assets/resolve/main/"
    with urllib.request.urlopen(base_api, timeout=30) as r:
        files = json.loads(r.read().decode())

    root_usda = None
    thumb_src = None
    for f in files:
        if f["type"] != "file":
            continue
        p = f["path"]
        if "/source_assets/" in p or "/runnables/" in p:
            continue
        dest = CACHE / p
        dest.parent.mkdir(parents=True, exist_ok=True)
        if not dest.exists() or dest.stat().st_size == 0:
            urllib.request.urlretrieve(base_dl + p, dest)
        if p.endswith((".usd", ".usda", ".usdc")) and p.count("/") == 2:
            root_usda = dest
        if "/.thumbs/" in p and p.endswith(".png"):
            thumb_src = dest
    return root_usda, thumb_src

def find_cached_asset(sim_id: str):
    usd_dir = CACHE / sim_id / "simready_usd"
    root_usd = None
    thumb_src = None
    if usd_dir.exists():
        for p in sorted(usd_dir.iterdir()):
            if p.is_file() and p.suffix in (".usd", ".usda", ".usdc"):
                root_usd = p
                break
        thumbs = list((usd_dir / ".thumbs").rglob("*.png")) if (usd_dir / ".thumbs").exists() else []
        if thumbs:
            thumb_src = thumbs[0]
    return root_usd, thumb_src

def main():
    convert_only = "--convert-only" in sys.argv
    force = "--force" in sys.argv
    OUT_MODELS.mkdir(parents=True, exist_ok=True)
    OUT_THUMBS.mkdir(parents=True, exist_ok=True)
    blender_script_path = CACHE / "_convert_usd_to_glb.py"
    CACHE.mkdir(parents=True, exist_ok=True)
    blender_script_path.write_text(BLENDER_SCRIPT)

    # Step 1: Parallel download from Hugging Face (or use local cache)
    downloaded = {}
    if convert_only:
        print(f"[1/2] Reading {len(ASSETS)} cached NVIDIA SimReady assets from local disk...")
        for (k, sid, label, role, tex, tris) in ASSETS:
            root_usda, thumb_src = find_cached_asset(sid)
            downloaded[k] = (sid, label, role, tex, tris, root_usda, thumb_src)
    else:
        print(f"[1/2] Downloading {len(ASSETS)} NVIDIA SimReady assets in parallel...")
        with concurrent.futures.ThreadPoolExecutor(max_workers=6) as ex:
            futs = {ex.submit(download_asset, k, sid): (k, sid, label, role, tex, tris) for (k, sid, label, role, tex, tris) in ASSETS}
            for fut in concurrent.futures.as_completed(futs):
                k, sid, label, role, tex, tris = futs[fut]
                try:
                    root_usda, thumb_src = fut.result()
                    downloaded[k] = (sid, label, role, tex, tris, root_usda, thumb_src)
                    print(f"  [DL OK] {k:14s} <- {sid}")
                except Exception as e:
                    print(f"  [DL FAIL] {k} ({sid}): {e}", file=sys.stderr)

    # Step 2: Parallel Blender USD -> GLB conversion
    print(f"[2/2] Converting {len(downloaded)} USD assets to optimized PBR .glb via Blender 5.3...")
    manifest = {}

    def convert_one(k, entry):
        sid, label, role, tex, tris, root_usda, thumb_src = entry
        glb_path = OUT_MODELS / f"{k}.glb"
        meta_path = CACHE / f"{k}.meta.json"
        if not root_usda or not root_usda.exists():
            raise RuntimeError(f"Missing root usda for {sid}")
        if force or not glb_path.exists() or not meta_path.exists():
            cmd = [
                "blender", "--background", "--python-exit-code", "1",
                "--python", str(blender_script_path), "--",
                str(root_usda), str(glb_path), str(tex), str(tris), str(meta_path)
            ]
            res = subprocess.run(cmd, capture_output=True, text=True)
            if res.returncode != 0 or not glb_path.exists():
                raise RuntimeError(f"Blender failed for {k}: {res.stderr[-400:]}")
        meta = json.loads(meta_path.read_text())
        phys = parse_simready_physics(CACHE / sid)
        w, h, d = meta["dimensions"]
        vol = max(0.001, w * h * d)
        fill = phys.get("fillRatio", 0.12)
        est_mass = round(max(0.4, min(2800.0, vol * phys["density"] * fill * 0.15)), 1)
        thumb_rel = None
        if thumb_src and thumb_src.exists():
            t_dst = OUT_THUMBS / f"{k}.png"
            t_dst.write_bytes(thumb_src.read_bytes())
            thumb_rel = f"/assets/thumbs/{k}.png"
        return k, {
            "key": k,
            "simreadyId": sid,
            "label": label,
            "role": role,
            "modelUrl": f"/assets/models/{k}.glb",
            "thumbUrl": thumb_rel,
            "dimensions": meta["dimensions"],
            "massKg": est_mass,
            "material": phys["material"],
            "density": phys["density"],
            "friction": phys["staticFriction"],
            "glbBytes": meta["glb_bytes"],
            "license": "CC-BY-4.0 (NVIDIA SimReady Assets)",
        }

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as ex:
        futs = {ex.submit(convert_one, k, entry): k for k, entry in downloaded.items()}
        for fut in concurrent.futures.as_completed(futs):
            k = futs[fut]
            try:
                key, item = fut.result()
                manifest[key] = item
                kb = item["glbBytes"] // 1024
                print(f"  [GLB OK] {key:14s} {kb:5d} KB  dims={item['dimensions']}  mass={item['massKg']}kg  mat={item['material']}")
            except Exception as e:
                print(f"  [GLB FAIL] {k}: {e}", file=sys.stderr)

    MANIFEST_PATH.write_text(json.dumps({
        "dataset": "nvidia/simready-assets",
        "license": "CC-BY-4.0",
        "count": len(manifest),
        "assets": manifest,
    }, indent=2))
    print(f"\nWrote manifest with {len(manifest)}/{len(ASSETS)} assets to {MANIFEST_PATH}")

if __name__ == "__main__":
    main()
