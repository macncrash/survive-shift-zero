//! CPU-side GLB loading: flattens the node hierarchy into one unit-height mesh per material.

use anyhow::{bail, Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec2, Vec3};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

const MAX_TEXTURE_SIZE: u32 = 512;
/// SimReady lamps are authored for physical exposure; keep them within display range.
const MAX_EMISSIVE_STRENGTH: f32 = 3.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// Tightly packed RGBA8 image.
pub struct CpuImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub mipmaps: bool,
}

/// Texture fields index into `CpuModel::images`.
#[derive(Debug, Clone)]
pub struct CpuMaterial {
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    /// 0 = self-powered, 1 = emissive follows the factory grid.
    pub grid_powered: f32,
    /// Strength of the procedural surface grime.
    pub grime: f32,
    /// Strength of the normal map's X and Y.
    pub normal_scale: f32,
    pub blend: bool,
    pub base_color_image: Option<usize>,
    pub metal_rough_image: Option<usize>,
    pub emissive_image: Option<usize>,
    /// Tangent-space normals; flat when absent.
    pub normal_image: Option<usize>,
}

impl Default for CpuMaterial {
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            metallic: 0.0,
            roughness: 0.8,
            emissive: [0.0; 3],
            grid_powered: 0.0,
            grime: 0.0,
            normal_scale: 1.0,
            blend: false,
            base_color_image: None,
            metal_rough_image: None,
            emissive_image: None,
            normal_image: None,
        }
    }
}

pub struct CpuMesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub material: CpuMaterial,
}

pub struct CpuModel {
    pub meshes: Vec<CpuMesh>,
    pub images: Vec<CpuImage>,
    /// Extents after normalisation; `size.y` is 1 for loaded assets.
    pub size: Vec3,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_glb(path: &Path) -> Result<CpuModel> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    load_glb_slice(&bytes).with_context(|| format!("loading {}", path.display()))
}

/// Load a GLB, centred on X/Z, resting on Y = 0 and scaled to a height of one metre.
pub fn load_glb_slice(bytes: &[u8]) -> Result<CpuModel> {
    // The assets require KHR_texture_transform, which this build of the gltf crate neither
    // accepts during validation nor exposes, so extensions are read from the raw JSON.
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice_without_validation(bytes)?;
    let blob = blob.context("GLB has no binary chunk")?;
    let glb = gltf::binary::Glb::from_slice(bytes)?;
    let json: Value = serde_json::from_slice(&glb.json)?;

    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .context("GLB has no scene")?;
    let mut meshes: BTreeMap<Option<usize>, (Vec<Vertex>, Vec<u32>)> = BTreeMap::new();
    for node in scene.nodes() {
        collect_node(&node, Mat4::IDENTITY, &blob, &json, &mut meshes)?;
    }

    let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for v in meshes.values().flat_map(|(vertices, _)| vertices) {
        min = min.min(Vec3::from(v.pos));
        max = max.max(Vec3::from(v.pos));
    }
    let height = max.y - min.y;
    if !height.is_finite() || height <= 1e-6 {
        bail!("model has no volume");
    }
    let origin = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
    for v in meshes.values_mut().flat_map(|(vertices, _)| vertices) {
        v.pos = ((Vec3::from(v.pos) - origin) / height).to_array();
    }

    let mut images = ImageCache {
        document: &document,
        blob: &blob,
        slots: HashMap::new(),
        images: Vec::new(),
    };
    let meshes = meshes
        .into_iter()
        .map(|(material, (vertices, indices))| {
            let material = match material.and_then(|i| document.materials().nth(i)) {
                Some(m) => read_material(&m, &json, &mut images)?,
                None => CpuMaterial::default(),
            };
            Ok(CpuMesh {
                vertices,
                indices,
                material,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(CpuModel {
        meshes,
        images: images.images,
        size: (max - min) / height,
    })
}

fn collect_node(
    node: &gltf::Node,
    parent: Mat4,
    blob: &[u8],
    json: &Value,
    meshes: &mut BTreeMap<Option<usize>, (Vec<Vertex>, Vec<u32>)>,
) -> Result<()> {
    let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        for primitive in mesh.primitives() {
            if primitive.mode() == gltf::mesh::Mode::Triangles {
                let (vertices, indices) = meshes.entry(primitive.material().index()).or_default();
                append_primitive(&primitive, world, blob, json, vertices, indices)?;
            }
        }
    }
    for child in node.children() {
        collect_node(&child, world, blob, json, meshes)?;
    }
    Ok(())
}

fn append_primitive(
    primitive: &gltf::Primitive,
    world: Mat4,
    blob: &[u8],
    json: &Value,
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
) -> Result<()> {
    let reader = primitive.reader(|_| Some(blob));
    let positions: Vec<Vec3> = reader
        .read_positions()
        .context("primitive has no positions")?
        .map(|p| world.transform_point3(Vec3::from(p)))
        .collect();
    let mut local: Vec<u32> = match reader.read_indices() {
        Some(i) => i.into_u32().collect(),
        None => (0..positions.len() as u32).collect(),
    };
    local.truncate(local.len() / 3 * 3);
    if local.iter().any(|&i| i as usize >= positions.len()) {
        bail!("primitive index out of range");
    }
    let linear = Mat3::from_mat4(world);
    if linear.determinant() < 0.0 {
        // Mirrored nodes flip the winding.
        for tri in local.chunks_exact_mut(3) {
            tri.swap(1, 2);
        }
    }

    let uv_map = UvMap::for_material(primitive.material().index(), json);
    let uvs: Vec<[f32; 2]> = match reader.read_tex_coords(uv_map.set) {
        Some(uv) => uv.into_f32().map(|uv| uv_map.apply(uv)).collect(),
        None => vec![[0.0; 2]; positions.len()],
    };
    let uv_at = |i: usize| uvs.get(i).copied().unwrap_or([0.0; 2]);

    let first = vertices.len() as u32;
    if let Some(normals) = reader.read_normals() {
        let normal_matrix = linear.inverse().transpose();
        for (i, (pos, n)) in positions.iter().zip(normals).enumerate() {
            vertices.push(Vertex {
                pos: pos.to_array(),
                normal: (normal_matrix * Vec3::from(n)).normalize_or(Vec3::Y).to_array(),
                uv: uv_at(i),
            });
        }
        indices.extend(local.iter().map(|i| first + i));
    } else {
        for tri in local.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| positions[i as usize]);
            let normal = (b - a).cross(c - a).normalize_or(Vec3::Y).to_array();
            for &i in tri {
                indices.push(vertices.len() as u32);
                vertices.push(Vertex {
                    pos: positions[i as usize].to_array(),
                    normal,
                    uv: uv_at(i as usize),
                });
            }
        }
    }
    Ok(())
}

/// UV set and KHR_texture_transform shared by all textures of a material.
struct UvMap {
    set: u32,
    offset: Vec2,
    scale: Vec2,
    rotation: f32,
}

impl UvMap {
    fn for_material(material: Option<usize>, json: &Value) -> Self {
        let material = material.map_or(&Value::Null, |i| &json["materials"][i]);
        let pbr = &material["pbrMetallicRoughness"];
        let info = [
            &pbr["baseColorTexture"],
            &pbr["metallicRoughnessTexture"],
            &material["emissiveTexture"],
            &material["normalTexture"],
        ]
        .into_iter()
        .find(|t| !t.is_null())
        .unwrap_or(&Value::Null);
        let transform = &info["extensions"]["KHR_texture_transform"];
        let vec2 = |v: &Value, default: f32| {
            let at = |i: usize| v[i].as_f64().map_or(default, |x| x as f32);
            Vec2::new(at(0), at(1))
        };
        Self {
            set: transform["texCoord"]
                .as_u64()
                .or_else(|| info["texCoord"].as_u64())
                .unwrap_or(0) as u32,
            offset: vec2(&transform["offset"], 0.0),
            scale: vec2(&transform["scale"], 1.0),
            rotation: transform["rotation"].as_f64().unwrap_or(0.0) as f32,
        }
    }

    fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        let p = Vec2::from(uv) * self.scale;
        let (s, c) = self.rotation.sin_cos();
        (self.offset + Vec2::new(c * p.x + s * p.y, -s * p.x + c * p.y)).to_array()
    }
}

fn read_material(m: &gltf::Material, json: &Value, images: &mut ImageCache) -> Result<CpuMaterial> {
    let extensions = m
        .index()
        .map_or(&Value::Null, |i| &json["materials"][i]["extensions"]);
    let strength = extensions["KHR_materials_emissive_strength"]["emissiveStrength"]
        .as_f64()
        .map_or(1.0, |s| (s as f32).min(MAX_EMISSIVE_STRENGTH));
    let transmission = extensions["KHR_materials_transmission"]["transmissionFactor"]
        .as_f64()
        .unwrap_or(0.0) as f32;

    let pbr = m.pbr_metallic_roughness();
    let mut base_color = pbr.base_color_factor();
    // Glass becomes a thin translucent sheet.
    if transmission > 0.0 {
        for c in &mut base_color[..3] {
            *c *= 0.25;
        }
        base_color[3] *= 1.0 - 0.8 * transmission;
    }
    let mut image = |texture: Option<gltf::Texture>| {
        texture
            .map(|t| images.get(t.source().index()))
            .transpose()
    };
    let (mut metallic, mut roughness) = (pbr.metallic_factor(), pbr.roughness_factor());
    if pbr.metallic_roughness_texture().is_none() && metallic == 1.0 && roughness == 1.0 {
        // The USD conversion dropped the surface response and left glTF's defaults, which
        // render as soot. Dark paints become a glossy coat, bright ones satin steel.
        let bright = base_color[..3].iter().sum::<f32>() > 0.75;
        metallic = if bright { 0.9 } else { 0.0 };
        roughness = 0.38;
    }
    Ok(CpuMaterial {
        base_color,
        metallic,
        roughness,
        emissive: m.emissive_factor().map(|c| c * strength),
        normal_scale: m.normal_texture().map_or(1.0, |t| t.scale()),
        blend: transmission > 0.0 || m.alpha_mode() == gltf::material::AlphaMode::Blend,
        base_color_image: image(pbr.base_color_texture().map(|t| t.texture()))?,
        metal_rough_image: image(pbr.metallic_roughness_texture().map(|t| t.texture()))?,
        emissive_image: image(m.emissive_texture().map(|t| t.texture()))?,
        normal_image: image(m.normal_texture().map(|t| t.texture()))?,
        ..Default::default()
    })
}

/// Decodes each referenced image once.
struct ImageCache<'a> {
    document: &'a gltf::Document,
    blob: &'a [u8],
    slots: HashMap<usize, usize>,
    images: Vec<CpuImage>,
}

impl ImageCache<'_> {
    fn get(&mut self, index: usize) -> Result<usize> {
        if let Some(&slot) = self.slots.get(&index) {
            return Ok(slot);
        }
        let image = self.document.images().nth(index).context("missing image")?;
        let gltf::image::Source::View { view, .. } = image.source() else {
            bail!("image {index} is not embedded");
        };
        let data = self
            .blob
            .get(view.offset()..view.offset() + view.length())
            .context("image data out of range")?;
        let mut decoded =
            image::load_from_memory(data).with_context(|| format!("decoding image {index}"))?;
        if decoded.width().max(decoded.height()) > MAX_TEXTURE_SIZE {
            decoded = decoded.resize(
                MAX_TEXTURE_SIZE,
                MAX_TEXTURE_SIZE,
                image::imageops::FilterType::Triangle,
            );
        }
        let rgba = decoded.into_rgba8();
        let slot = self.images.len();
        self.images.push(CpuImage {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
            mipmaps: false,
        });
        self.slots.insert(index, slot);
        Ok(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One triangle referenced by a parent (moved up 10) and its child (rotated 90 degrees
    /// about Z, scaled by 2 and moved a further 3 along X).
    fn sample_glb() -> Vec<u8> {
        let mut bin = Vec::new();
        for v in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            bin.extend_from_slice(bytemuck::bytes_of(&v));
        }
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let mut json = serde_json::json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}],
            "nodes": [
                {"mesh": 0, "translation": [0, 10, 0], "children": [1]},
                {"mesh": 0, "translation": [3, 0, 0], "rotation": [0, 0, h, h], "scale": [2, 2, 2]}
            ],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                           "min": [0, 0, 0], "max": [1, 1, 0]}],
            "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "buffers": [{"byteLength": bin.len()}]
        })
        .to_string()
        .into_bytes();
        json.resize(json.len().next_multiple_of(4), b' ');

        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
        for (tag, chunk) in [(b"JSON", &json), (b"BIN\0", &bin)] {
            glb.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            glb.extend_from_slice(tag);
            glb.extend_from_slice(chunk);
        }
        glb
    }

    #[test]
    fn nested_nodes_are_flattened_and_normalised() {
        let model = load_glb_slice(&sample_glb()).unwrap();
        assert_eq!(model.meshes.len(), 1);
        let v = &model.meshes[0].vertices;
        // Root space spans x 0..3 (child reaches x = 3 - 2), y 10..12.
        let expected = [
            [-1.5, 0.0], [-0.5, 0.0], [-1.5, 1.0], // parent
            [1.5, 0.0], [1.5, 2.0], [-0.5, 0.0], // child
        ];
        for (v, [x, y]) in v.iter().zip(expected) {
            let want = Vec3::new(x / 2.0, y / 2.0, 0.0);
            assert!(Vec3::from(v.pos).abs_diff_eq(want, 1e-5), "{:?} != {want}", v.pos);
            assert!(Vec3::from(v.normal).abs_diff_eq(Vec3::Z, 1e-5));
        }
        assert!(model.size.abs_diff_eq(Vec3::new(1.5, 1.0, 0.0), 1e-5));
    }

    #[test]
    fn texture_transform_rotates_about_the_origin() {
        let json = serde_json::json!({"materials": [{"pbrMetallicRoughness": {"baseColorTexture": {
            "index": 0,
            "extensions": {"KHR_texture_transform": {
                "offset": [0.5, 0.0], "scale": [2, 3], "rotation": std::f32::consts::FRAC_PI_2
            }}
        }}}]});
        let uv = UvMap::for_material(Some(0), &json).apply([1.0, 1.0]);
        // offset + R * (2, 3), with R mapping (x, y) to (y, -x) at 90 degrees.
        assert!(Vec2::from(uv).abs_diff_eq(Vec2::new(3.5, -2.0), 1e-5), "{uv:?}");
    }
}
