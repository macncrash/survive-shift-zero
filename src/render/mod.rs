//! wgpu renderer: PBR scene, hologram, particles, beams, bars and first-person viewmodel.

mod gltf_loader;
mod world_geo;

use crate::types::{
    buildable_for_slot, recipe_for, AssetKey, BeamEvent, ParticleEvent, ParticleEventKind,
    RenderFrame,
};
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use gltf_loader::{CpuImage, CpuMaterial, CpuModel, Vertex};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use rand::{rngs::StdRng, Rng, SeedableRng};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use wgpu::util::DeviceExt;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
#[cfg(not(target_arch = "wasm32"))]
const HEADLESS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const SAMPLES: u32 = 4;
const MAX_LIGHTS: usize = 32;
const MAX_PARTICLES: usize = 4096;
const FOV_Y: f32 = 70.0 * PI / 180.0;
const BEAM_LIFE: f32 = 0.16;
const BAR_RANGE: f32 = 45.0;
const SHADOW_RANGE: f32 = 40.0;

// ---- GPU data layouts ------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_proj: Mat4,
    camera_pos: Vec4,
    fog_color: Vec4,
    /// [ambient_strength, fog_density, grid_online, time]
    env_params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LightRaw {
    pos_radius: [f32; 4],
    color_intensity: [f32; 4],
    dir_spotcos: [f32; 4],
    pad: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LightsUniform {
    count: [u32; 4],
    items: [LightRaw; MAX_LIGHTS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: Mat4,
    tint: [f32; 4],
    /// rgb = emissive, w = 1 for the viewmodel.
    emissive_mr: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    emissive_grid: [f32; 4],
    /// [metallic, roughness, normal_scale, grime]
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FxVertex {
    pos: Vec3,
    kind: f32,
    uv: Vec2,
    color: [f32; 4],
}

/// `FxVertex::kind` values understood by `fx.wgsl`.
const FX_GLOW: f32 = 0.0;
const FX_MIST: f32 = 1.0;
const FX_BEAM: f32 = 2.0;
const FX_SOLID: f32 = 3.0;
const FX_SHADOW: f32 = 4.0;

// ---- GPU resources ---------------------------------------------------------------------------

struct GpuSubMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
    material_bind_group: wgpu::BindGroup,
    blend: bool,
}

struct GpuModel {
    submeshes: Vec<GpuSubMesh>,
    /// Extents of the unit-height mesh.
    size: Vec3,
}

/// A buffer that is rewritten every frame and grows on demand.
struct DynamicBuffer {
    buffer: wgpu::Buffer,
    usage: wgpu::BufferUsages,
}

impl DynamicBuffer {
    fn new(device: &wgpu::Device, usage: wgpu::BufferUsages, size: u64) -> Self {
        let usage = usage | wgpu::BufferUsages::COPY_DST;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dynamic"),
            size,
            usage,
            mapped_at_creation: false,
        });
        Self { buffer, usage }
    }

    /// Returns true when the buffer was reallocated.
    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) -> bool {
        let needed = data.len() as u64;
        let grow = needed > self.buffer.size();
        if grow {
            *self = Self::new(device, self.usage, needed.next_power_of_two());
        }
        if !data.is_empty() {
            queue.write_buffer(&self.buffer, 0, data);
        }
        grow
    }
}

struct Pipelines {
    opaque: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    ghost_depth: wgpu::RenderPipeline,
    ghost: wgpu::RenderPipeline,
    fx: wgpu::RenderPipeline,
}

struct Targets {
    width: u32,
    height: u32,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
}

impl Targets {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        let attachment = |format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("multisampled attachment"),
                    size: extent(width, height),
                    mip_level_count: 1,
                    sample_count: SAMPLES,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        Self {
            width,
            height,
            color: attachment(format),
            depth: attachment(DEPTH_FORMAT),
        }
    }
}

struct WindowSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

// ---- Draw lists ------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum ModelRef {
    World,
    Asset(AssetKey),
    EmitterBody,
    EmitterGlow,
    Block,
    Puddle,
}

/// A run of consecutive instances of one model.
struct Batch {
    model: ModelRef,
    first: u32,
    count: u32,
    /// Draw every submesh alpha-blended, not just the glass.
    translucent: bool,
}

#[derive(Default)]
struct DrawLists {
    instances: Vec<InstanceRaw>,
    scene: Vec<Batch>,
    ghosts: Vec<Batch>,
    viewmodel: Vec<Batch>,
    viewmodel_ghosts: Vec<Batch>,
}

fn push_batch(
    instances: &mut Vec<InstanceRaw>,
    list: &mut Vec<Batch>,
    model: ModelRef,
    translucent: bool,
    items: impl IntoIterator<Item = InstanceRaw>,
) {
    let first = instances.len() as u32;
    instances.extend(items);
    let count = instances.len() as u32 - first;
    if count > 0 {
        list.push(Batch {
            model,
            first,
            count,
            translucent,
        });
    }
}

struct View {
    view: Mat4,
    view_proj: Mat4,
    pos: Vec3,
}

impl View {
    /// Conservative sphere test against the side and far planes.
    fn sees(&self, center: Vec3, radius: f32) -> bool {
        let m = self.view_proj;
        [
            m.row(3) + m.row(0),
            m.row(3) - m.row(0),
            m.row(3) + m.row(1),
            m.row(3) - m.row(1),
            m.row(3) - m.row(2),
        ]
        .into_iter()
        .all(|p| p.dot(center.extend(1.0)) >= -radius * p.truncate().length())
    }
}

// ---- Renderer --------------------------------------------------------------------------------

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    backend: String,
    format: wgpu::TextureFormat,
    window: Option<WindowSurface>,
    targets: Targets,
    pipelines: Pipelines,
    instance_layout: wgpu::BindGroupLayout,
    camera_buf: wgpu::Buffer,
    lights_buf: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    instance_buf: DynamicBuffer,
    instance_bind_group: wgpu::BindGroup,
    fx_buf: DynamicBuffer,
    assets: HashMap<AssetKey, GpuModel>,
    world: GpuModel,
    emitter_body: GpuModel,
    emitter_glow: GpuModel,
    block: GpuModel,
    puddle: GpuModel,
    fx: FxSystem,
    time: f32,
}

impl WindowSurface {
    fn new(
        surface: wgpu::Surface<'static>,
        adapter: &wgpu::Adapter,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let caps = surface.get_capabilities(adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .context("surface is not supported by the adapter")?;
        // Without a native sRGB swapchain, render through an sRGB view of it.
        let format = surface_format.add_srgb_suffix();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: if format == surface_format {
                vec![]
            } else {
                vec![format]
            },
        };
        Ok(Self { surface, config })
    }

    /// Format the scene is rendered in; always sRGB-encoded where the surface allows it.
    fn view_format(&self) -> wgpu::TextureFormat {
        self.config.format.add_srgb_suffix()
    }
}

/// Where the renderer draws: a surface, or offscreen at a fixed size.
struct Output {
    window: Option<WindowSurface>,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
}

#[cfg(not(target_arch = "wasm32"))]
impl Renderer {
    pub fn new_for_window(
        window: std::sync::Arc<winit::window::Window>,
        assets_dir: &Path,
    ) -> Result<Self> {
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window)
            .context("creating window surface")?;
        let adapter = pollster::block_on(request_adapter(&instance, Some(&surface)))?;
        let window = WindowSurface::new(surface, &adapter, size.width, size.height)?;
        let output = Output {
            format: window.view_format(),
            window: Some(window),
            width: size.width,
            height: size.height,
        };
        Self::with_asset_dir(&adapter, output, assets_dir)
    }

    pub fn new_headless(width: u32, height: u32, assets_dir: &Path) -> Result<Self> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(request_adapter(&instance, None))?;
        let output = Output {
            window: None,
            format: HEADLESS_FORMAT,
            width,
            height,
        };
        Self::with_asset_dir(&adapter, output, assets_dir)
    }

    fn with_asset_dir(adapter: &wgpu::Adapter, output: Output, assets_dir: &Path) -> Result<Self> {
        let (device, queue) = pollster::block_on(request_device(adapter))?;
        let uploader = Uploader::new(&device, &queue);
        let assets = load_assets(assets_dir)?
            .iter()
            .map(|(key, model)| (*key, uploader.model(model)))
            .collect();
        let info = adapter.get_info();
        let backend = format!("{:?} · {}", info.backend, info.name);
        Ok(Self::new(&uploader, output, assets, backend))
    }
}

#[cfg(target_arch = "wasm32")]
impl Renderer {
    /// Draw to a canvas, given the bytes of every asset's `.glb`.
    pub async fn new_for_canvas(
        canvas: web_sys::HtmlCanvasElement,
        width: u32,
        height: u32,
        mut assets: HashMap<AssetKey, Vec<u8>>,
    ) -> Result<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU,
            ..Default::default()
        });
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .context("creating canvas surface")?;
        let adapter = request_adapter(&instance, Some(&surface)).await?;
        let window = WindowSurface::new(surface, &adapter, width, height)?;
        let output = Output {
            format: window.view_format(),
            window: Some(window),
            width,
            height,
        };
        let (device, queue) = request_device(&adapter).await?;
        let uploader = Uploader::new(&device, &queue);
        let mut models = HashMap::new();
        for key in AssetKey::ALL {
            let name = key.as_str();
            let bytes = assets
                .remove(&key)
                .with_context(|| format!("asset '{name}' was not provided"))?;
            let model = gltf_loader::load_glb_slice(&bytes)
                .with_context(|| format!("loading asset '{name}'"))?;
            models.insert(key, uploader.model(&model));
            // Decoding takes a while and there is only one thread; keep the page alive.
            next_task().await;
        }
        Ok(Self::new(&uploader, output, models, "WebGPU".to_owned()))
    }
}

impl Renderer {
    fn new(
        uploader: &Uploader,
        output: Output,
        assets: HashMap<AssetKey, GpuModel>,
        backend: String,
    ) -> Self {
        let Uploader { device, queue, .. } = uploader;
        let Output {
            window,
            format,
            width,
            height,
        } = output;

        let buffer_entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame"),
            entries: &[
                buffer_entry(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
                buffer_entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
            ],
        });
        let instance_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("instances"),
            entries: &[buffer_entry(
                0,
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                wgpu::BufferBindingType::Storage { read_only: true },
            )],
        });

        let uniform = |label, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let camera_buf = uniform("camera", size_of::<CameraUniform>());
        let lights_buf = uniform("lights", size_of::<LightsUniform>());
        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame"),
            layout: &frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: lights_buf.as_entire_binding(),
                },
            ],
        });
        let instance_buf = DynamicBuffer::new(
            device,
            wgpu::BufferUsages::STORAGE,
            1024 * size_of::<InstanceRaw>() as u64,
        );
        let instance_bind_group = instance_group(device, &instance_layout, &instance_buf.buffer);
        let fx_buf = DynamicBuffer::new(
            device,
            wgpu::BufferUsages::VERTEX,
            4096 * size_of::<FxVertex>() as u64,
        );

        let world = uploader.model(&world_geo::build_world());
        let emitter_body = uploader.cube(CpuMaterial {
            base_color: [0.07, 0.08, 0.095, 1.0],
            metallic: 0.6,
            roughness: 0.42,
            ..Default::default()
        });
        let emitter_glow = uploader.cube(CpuMaterial {
            base_color: [0.02, 0.05, 0.06, 1.0],
            roughness: 0.3,
            emissive: [0.15, 1.7, 2.3],
            ..Default::default()
        });
        let block = uploader.cube(CpuMaterial {
            metallic: 0.2,
            roughness: 0.5,
            ..Default::default()
        });
        let puddle = uploader.flat(
            world_geo::unit_disc(),
            Vec3::new(2.0, 0.0, 2.0),
            CpuMaterial {
                base_color: [0.03, 0.2, 0.26, 1.0],
                roughness: 0.1,
                ..Default::default()
            },
        );
        let pipelines = create_pipelines(
            device,
            format,
            &frame_layout,
            &instance_layout,
            &uploader.material_layout,
        );

        let mut renderer = Self {
            backend,
            targets: Targets::new(device, format, 1, 1),
            device: device.clone(),
            queue: queue.clone(),
            format,
            window,
            pipelines,
            instance_layout,
            camera_buf,
            lights_buf,
            frame_bind_group,
            instance_buf,
            instance_bind_group,
            fx_buf,
            assets,
            world,
            emitter_body,
            emitter_glow,
            block,
            puddle,
            fx: FxSystem::new(),
            time: 0.0,
        };
        renderer.resize(width, height);
        renderer
    }

    pub fn backend_name(&self) -> String {
        self.backend.clone()
    }

    pub fn loaded_asset_count(&self) -> usize {
        self.assets.len()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        // A minimised window reports zero; keep the previous targets until it returns.
        if width == 0 || height == 0 {
            return;
        }
        let max = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.min(max), height.min(max));
        if let Some(w) = &mut self.window {
            w.config.width = width;
            w.config.height = height;
            w.surface.configure(&self.device, &w.config);
        }
        if (width, height) != (self.targets.width, self.targets.height) {
            self.targets = Targets::new(&self.device, self.format, width, height);
        }
    }

    pub fn render_window(&mut self, frame: &RenderFrame, dt: f32) -> Result<()> {
        self.try_render_window(frame, dt).map(|_| ())
    }

    /// Returns false when a transient surface issue requires another redraw.
    pub(crate) fn try_render_window(&mut self, frame: &RenderFrame, dt: f32) -> Result<bool> {
        // Effects are handed over once, so consume them even if this frame is not presented.
        self.advance(frame, dt);
        let window = self
            .window
            .as_ref()
            .context("render_window called on a headless renderer")?;
        if window.config.width == 0 || window.config.height == 0 {
            return Ok(false);
        }
        let output = match window.surface.get_current_texture() {
            Ok(output) => output,
            Err(wgpu::SurfaceError::Timeout) => return Ok(false),
            Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                window.surface.configure(&self.device, &window.config);
                return Ok(false);
            }
            Err(e) => return Err(e).context("acquiring swapchain image"),
        };
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.format),
            ..Default::default()
        });
        let encoder = self.encode(frame, &view);
        self.queue.submit([encoder.finish()]);
        output.present();
        Ok(true)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn render_rgba(&mut self, frame: &RenderFrame, dt: f32) -> Result<Vec<u8>> {
        self.advance(frame, dt);
        let (width, height) = (self.targets.width, self.targets.height);
        let size = extent(width, height);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("capture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut encoder = self.encode(frame, &texture.create_view(&Default::default()));

        let row = width * 4;
        let padded_row = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture readback"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            size,
        );
        self.queue.submit([encoder.finish()]);

        let (tx, rx) = std::sync::mpsc::channel();
        let slice = staging.slice(..);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .context("GPU readback was dropped")?
            .context("mapping readback buffer")?;

        let mut pixels = Vec::with_capacity((row * height) as usize);
        for line in slice.get_mapped_range().chunks_exact(padded_row as usize) {
            pixels.extend_from_slice(&line[..row as usize]);
        }
        if self.format == wgpu::TextureFormat::Bgra8UnormSrgb {
            for px in pixels.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        } else if self.format != HEADLESS_FORMAT {
            anyhow::bail!("cannot read back {:?} capture as RGBA8", self.format);
        }
        Ok(pixels)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn render_to_png(&mut self, frame: &RenderFrame, dt: f32, out_path: &Path) -> Result<()> {
        let (width, height) = (self.targets.width, self.targets.height);
        let pixels = self.render_rgba(frame, dt)?;
        if let Some(dir) = out_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        image::save_buffer(out_path, &pixels, width, height, image::ExtendedColorType::Rgba8)
            .with_context(|| format!("writing {}", out_path.display()))
    }

    /// Move particles and beams along without drawing the frame.
    pub fn advance(&mut self, frame: &RenderFrame, dt: f32) {
        self.time += dt;
        self.fx.spawn(&frame.new_particles, &frame.new_beams);
        self.fx.step(dt.clamp(0.0, 0.1));
    }

    fn view(&self, frame: &RenderFrame) -> View {
        let pos = Vec3::from(frame.camera_pos);
        let (sy, cy) = frame.camera_yaw.sin_cos();
        let (sp, cp) = frame.camera_pitch.sin_cos();
        let mut dir = Vec3::new(-sy * cp, sp, -cy * cp);
        if frame.is_title {
            dir = (Vec3::from(frame.title_look_at) - pos).normalize_or(dir);
        }
        let amount = frame.screen_shake.clamp(0.0, 1.5).powi(2) * 0.05;
        let t = self.time;
        let shake = Quat::from_euler(
            glam::EulerRot::XYZ,
            amount * ((t * 47.0).sin() + 0.5 * (t * 83.0).sin()),
            amount * ((t * 53.0).cos() + 0.5 * (t * 71.0).sin()),
            amount * (t * 39.0).sin(),
        );
        let view = Mat4::from_quat(shake) * Mat4::look_to_rh(pos, dir, Vec3::Y);
        let aspect = self.targets.width as f32 / self.targets.height as f32;
        View {
            view,
            view_proj: Mat4::perspective_rh(FOV_Y, aspect, 0.05, 160.0) * view,
            pos,
        }
    }

    fn build_draws(&self, frame: &RenderFrame, view: &View) -> DrawLists {
        let mut d = DrawLists::default();
        let world = InstanceRaw {
            model: Mat4::IDENTITY,
            tint: [1.0; 4],
            emissive_mr: [0.0; 4],
        };
        push_batch(&mut d.instances, &mut d.scene, ModelRef::World, false, [world]);

        for key in AssetKey::ALL {
            let size = self.assets[&key].size;
            for translucent in [false, true] {
                let items = frame
                    .instances
                    .iter()
                    .filter(|i| i.asset == key && (i.tint[3] < 0.999) == translucent)
                    .filter(|i| {
                        let half = i.target_height * 0.5;
                        view.sees(Vec3::from(i.pos) + Vec3::Y * half, half * size.length())
                    })
                    .map(|i| InstanceRaw {
                        model: placement(i.pos, i.rot_y, i.target_height),
                        tint: i.tint,
                        emissive_mr: [i.emissive[0], i.emissive[1], i.emissive[2], 0.0],
                    });
                let model = ModelRef::Asset(key);
                push_batch(&mut d.instances, &mut d.scene, model, translucent, items);
            }
        }

        if let Some((center, radius)) = frame.puddle {
            // A thin outer film around the deep part softens the edge.
            let layers = [(1.0, 0.35, 0.014), (0.93, 0.75, 0.018)].map(|(scale, alpha, y)| InstanceRaw {
                model: Mat4::from_translation(Vec3::new(center[0], y, center[2]))
                    * Mat4::from_scale(Vec3::new(radius * scale, 1.0, radius * scale)),
                tint: [1.0, 1.0, 1.0, alpha],
                emissive_mr: [0.0, 0.04, 0.06, 0.0],
            });
            push_batch(&mut d.instances, &mut d.scene, ModelRef::Puddle, true, layers);
        }
        for translucent in [false, true] {
            let items = frame
                .blocks
                .iter()
                .filter(|b| (b.color[3] < 0.999) == translucent)
                .filter(|b| view.sees(Vec3::from(b.center), Vec3::from(b.size).length() * 0.5))
                .map(|b| InstanceRaw {
                    model: Mat4::from_scale_rotation_translation(
                        Vec3::from(b.size),
                        Quat::from_rotation_y(b.rot_y),
                        Vec3::from(b.center),
                    ),
                    tint: b.color,
                    emissive_mr: [b.emissive[0], b.emissive[1], b.emissive[2], 0.0],
                });
            push_batch(&mut d.instances, &mut d.scene, ModelRef::Block, translucent, items);
        }

        if let Some(g) = &frame.ghost {
            let color = if g.valid {
                [0.1, 0.85, 1.0, 1.0]
            } else {
                [1.0, 0.08, 0.12, 1.0]
            };
            let item = InstanceRaw {
                model: placement(g.pos, g.rot_y, g.target_height),
                tint: color,
                emissive_mr: [0.0; 4],
            };
            let model = ModelRef::Asset(g.asset);
            push_batch(&mut d.instances, &mut d.ghosts, model, true, [item]);
        }

        if !frame.is_title {
            self.build_viewmodel(frame, view, &mut d);
        }
        d
    }

    /// First-person tool, posed in view space (+X right, +Y up, -Z forward).
    fn build_viewmodel(&self, frame: &RenderFrame, view: &View, d: &mut DrawLists) {
        let to_world = view.view.inverse();
        let bob = frame.walk_bob_phase;
        let speed = frame.walk_speed_norm.clamp(0.0, 1.5);
        let idle = (self.time * 1.6).sin() * 0.004;
        let sway = Mat4::from_translation(Vec3::new(
            bob.sin() * 0.014 * speed,
            idle - bob.cos().abs() * 0.016 * speed,
            0.0,
        )) * Mat4::from_rotation_z(bob.sin() * 0.012 * speed);
        let part = |model: Mat4, tint: [f32; 4]| InstanceRaw {
            model: to_world * sway * model,
            tint,
            emissive_mr: [0.0, 0.0, 0.0, 1.0],
        };
        let swing = frame.swing_progress.clamp(0.0, 1.0);

        match frame.active_slot {
            1 => {
                // Native pose: handle along X with the head at -X, striking face at +Z.
                let size = self.assets[&AssetKey::Sledge].size;
                let scale = 0.7 / size.x;
                let (pitch, reach) = sledge_swing(swing);
                let up = Vec3::new(-0.2, 1.0, -0.16).normalize();
                let face = Vec3::new(-0.3, 0.0, -1.0).reject_from(up).normalize();
                let basis = Mat3::from_cols(-up, face.cross(-up), face);
                let grip = Vec3::new(size.x * 0.34, 0.5, 0.0);
                let model = Mat4::from_translation(Vec3::new(0.4 - reach * 0.26, -0.42, -0.66 - reach * 0.12))
                    * Mat4::from_rotation_z(reach * 0.35)
                    * Mat4::from_rotation_x(pitch)
                    * Mat4::from_mat3(basis)
                    * Mat4::from_scale(Vec3::splat(scale))
                    * Mat4::from_translation(-grip);
                let model = [part(model, [1.0; 4])];
                let key = ModelRef::Asset(AssetKey::Sledge);
                push_batch(&mut d.instances, &mut d.viewmodel, key, false, model);
            }
            2 => {
                // Native pose: chuck along +X, battery down.
                let push = if swing > 0.0 { (swing * PI).sin() } else { 0.0 };
                let buzz = if swing > 0.0 && frame.swing_is_drill { 0.004 } else { 0.0 };
                let jitter = Vec3::new((self.time * 190.0).sin(), (self.time * 230.0).cos(), 0.0) * buzz;
                let model = Mat4::from_translation(Vec3::new(0.25, -0.41, -0.58 - 0.1 * push) + jitter)
                    * Mat4::from_rotation_x(0.06 + 0.05 * push)
                    * Mat4::from_rotation_y(PI * 0.5 + 0.16)
                    * Mat4::from_scale(Vec3::splat(0.34));
                let model = [part(model, [1.0; 4])];
                let key = ModelRef::Asset(AssetKey::Drill);
                push_batch(&mut d.instances, &mut d.viewmodel, key, false, model);
            }
            slot => {
                let Some(kind) = buildable_for_slot(slot) else {
                    return;
                };
                let recipe = recipe_for(kind);
                let kick = (swing * PI).sin();
                let base = Mat4::from_translation(Vec3::new(0.28, -0.27 - 0.03 * kick, -0.56 + 0.05 * kick))
                    * Mat4::from_rotation_y(0.22)
                    * Mat4::from_rotation_x(0.18 + 0.2 * kick)
                    * Mat4::from_scale(Vec3::splat(0.8));
                let cube = |c: [f32; 3], s: [f32; 3]| {
                    let local = Mat4::from_translation(Vec3::from(c)) * Mat4::from_scale(Vec3::from(s));
                    part(base * local, [1.0; 4])
                };
                let body = [
                    cube([0.0, 0.0, 0.0], [0.15, 0.065, 0.24]),
                    cube([0.0, -0.1, 0.06], [0.045, 0.15, 0.06]),
                    cube([-0.068, 0.045, -0.09], [0.014, 0.03, 0.05]),
                    cube([0.068, 0.045, -0.09], [0.014, 0.03, 0.05]),
                    cube([0.0, 0.0, -0.13], [0.11, 0.045, 0.03]),
                ];
                let pulse = 0.85 + 0.25 * (self.time * 5.0).sin() + kick;
                let glow = [
                    cube([0.0, 0.034, -0.06], [0.09, 0.006, 0.09]),
                    cube([0.0, 0.0, -0.147], [0.07, 0.02, 0.006]),
                    cube([-0.0755, 0.0, 0.02], [0.003, 0.014, 0.17]),
                    cube([0.0755, 0.0, 0.02], [0.003, 0.014, 0.17]),
                    cube([0.0, 0.034, 0.07], [0.05, 0.004, 0.03]),
                ]
                .map(|mut i| {
                    i.tint = [pulse, pulse, pulse, 1.0];
                    i
                });
                push_batch(&mut d.instances, &mut d.viewmodel, ModelRef::EmitterBody, false, body);
                push_batch(&mut d.instances, &mut d.viewmodel, ModelRef::EmitterGlow, false, glow);

                // Miniature of the selected machine floating over the emitter plate.
                let size = self.assets[&recipe.asset_key].size;
                let mini = base
                    * Mat4::from_translation(Vec3::new(0.0, 0.05, -0.06))
                    * Mat4::from_rotation_y(self.time * 0.9)
                    * Mat4::from_scale(Vec3::splat(0.13 / size.max_element()));
                let mini = [part(mini, [0.1, 0.75, 0.95, 1.0])];
                let key = ModelRef::Asset(recipe.asset_key);
                push_batch(&mut d.instances, &mut d.viewmodel_ghosts, key, true, mini);
            }
        }
    }

    fn encode(&mut self, frame: &RenderFrame, target: &wgpu::TextureView) -> wgpu::CommandEncoder {
        let view = self.view(frame);
        let draws = self.build_draws(frame, &view);
        let (camera, clear) = self.camera_uniform(frame, &view);
        self.queue
            .write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&camera));
        self.queue
            .write_buffer(&self.lights_buf, 0, bytemuck::bytes_of(&lights_uniform(frame)));
        if self
            .instance_buf
            .write(&self.device, &self.queue, bytemuck::cast_slice(&draws.instances))
        {
            self.instance_bind_group =
                instance_group(&self.device, &self.instance_layout, &self.instance_buf.buffer);
        }
        let mut sprites = Vec::new();
        self.push_contact_shadows(&mut sprites, frame, &view);
        self.fx.push_vertices(&mut sprites, &view, self.time);
        push_hp_bars(&mut sprites, frame, &view);
        self.fx_buf
            .write(&self.device, &self.queue, bytemuck::cast_slice(&sprites));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        // The viewmodel gets its own pass with a fresh depth buffer so it never clips into walls.
        let has_viewmodel = !draws.viewmodel.is_empty();
        {
            let resolve = (!has_viewmodel).then_some(target);
            let mut pass = self.begin_pass(&mut encoder, "scene", wgpu::LoadOp::Clear(clear), resolve);
            self.draw_models(&mut pass, &draws.scene);
            self.draw_ghosts(&mut pass, &draws.ghosts);
            if !sprites.is_empty() {
                pass.set_pipeline(&self.pipelines.fx);
                pass.set_vertex_buffer(0, self.fx_buf.buffer.slice(..));
                pass.draw(0..sprites.len() as u32, 0..1);
            }
        }
        if has_viewmodel {
            let mut pass = self.begin_pass(&mut encoder, "viewmodel", wgpu::LoadOp::Load, Some(target));
            self.draw_models(&mut pass, &draws.viewmodel);
            self.draw_ghosts(&mut pass, &draws.viewmodel_ghosts);
        }
        encoder
    }

    /// Darken the slab under everything standing on it, which stops props from floating.
    fn push_contact_shadows(&self, out: &mut Vec<FxVertex>, frame: &RenderFrame, view: &View) {
        for i in &frame.instances {
            let pos = Vec3::from(i.pos);
            let distance = view.pos.distance(pos);
            if pos.y > 0.05 || distance > SHADOW_RANGE {
                continue;
            }
            let half = self.assets[&i.asset].size * i.target_height * 0.5;
            let rot = Quat::from_rotation_y(i.rot_y);
            let margin = 0.16 + 0.2 * i.target_height.min(2.0);
            let alpha = 0.88 * (1.0 - distance / SHADOW_RANGE);
            push_sprite(
                out,
                Vec3::new(pos.x, 0.012, pos.z),
                rot * Vec3::X * (half.x + margin),
                rot * Vec3::Z * (half.z + margin),
                FX_SHADOW,
                [0.0, 0.0, 0.0, alpha],
            );
        }
    }

    fn camera_uniform(&self, frame: &RenderFrame, view: &View) -> (CameraUniform, wgpu::Color) {
        let efficiency = frame.power_efficiency.clamp(0.0, 1.0);
        let grid = if frame.grid_online {
            0.4 + 0.6 * efficiency
        } else {
            0.0
        };
        let ambient = 0.11 + 0.27 * grid;
        let mut fog = Vec3::new(0.007, 0.009, 0.014).lerp(Vec3::new(0.034, 0.042, 0.054), grid);
        if frame.wave_active {
            fog += Vec3::new(0.012, 0.002, 0.0);
        }
        if frame.siren_active {
            fog += Vec3::new(0.03, 0.002, 0.0) * (0.5 + 0.5 * (self.time * 12.0).sin());
        }
        let uniform = CameraUniform {
            view_proj: view.view_proj,
            camera_pos: view.pos.extend(1.0),
            fog_color: fog.extend(1.0),
            env_params: [ambient, 0.02 - 0.008 * grid, grid, self.time],
        };
        let clear = wgpu::Color {
            r: fog.x.into(),
            g: fog.y.into(),
            b: fog.z.into(),
            a: 1.0,
        };
        (uniform, clear)
    }

    fn begin_pass<'e>(
        &self,
        encoder: &'e mut wgpu::CommandEncoder,
        label: &str,
        load: wgpu::LoadOp<wgpu::Color>,
        resolve_target: Option<&wgpu::TextureView>,
    ) -> wgpu::RenderPass<'e> {
        // The multisampled image is only needed again while it has not been resolved.
        let store = if resolve_target.is_some() {
            wgpu::StoreOp::Discard
        } else {
            wgpu::StoreOp::Store
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.targets.color,
                resolve_target,
                ops: wgpu::Operations { load, store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.targets.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(1, &self.instance_bind_group, &[]);
        pass
    }

    fn model(&self, model: ModelRef) -> &GpuModel {
        match model {
            ModelRef::World => &self.world,
            ModelRef::Asset(key) => &self.assets[&key],
            ModelRef::EmitterBody => &self.emitter_body,
            ModelRef::EmitterGlow => &self.emitter_glow,
            ModelRef::Block => &self.block,
            ModelRef::Puddle => &self.puddle,
        }
    }

    fn draw_models(&self, pass: &mut wgpu::RenderPass, batches: &[Batch]) {
        for blended in [false, true] {
            pass.set_pipeline(if blended {
                &self.pipelines.blend
            } else {
                &self.pipelines.opaque
            });
            for batch in batches {
                for mesh in &self.model(batch.model).submeshes {
                    if (mesh.blend || batch.translucent) == blended {
                        pass.set_bind_group(2, &mesh.material_bind_group, &[]);
                        draw_submesh(pass, mesh, batch);
                    }
                }
            }
        }
    }

    /// Depth first, so only the front surface of the hologram is shaded.
    fn draw_ghosts(&self, pass: &mut wgpu::RenderPass, batches: &[Batch]) {
        if batches.is_empty() {
            return;
        }
        for pipeline in [&self.pipelines.ghost_depth, &self.pipelines.ghost] {
            pass.set_pipeline(pipeline);
            for batch in batches {
                for mesh in &self.model(batch.model).submeshes {
                    draw_submesh(pass, mesh, batch);
                }
            }
        }
    }
}

fn draw_submesh(pass: &mut wgpu::RenderPass, mesh: &GpuSubMesh, batch: &Batch) {
    pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
    pass.set_index_buffer(mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..mesh.index_count, 0, batch.first..batch.first + batch.count);
}

/// Unit-height mesh placed on its footprint centre.
fn placement(pos: [f32; 3], rot_y: f32, height: f32) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        Vec3::splat(height),
        Quat::from_rotation_y(rot_y),
        Vec3::from(pos),
    )
}

/// (pitch, reach) of the sledge over a swing: wind up, strike, recover. Rest at 0 and 1.
fn sledge_swing(t: f32) -> (f32, f32) {
    const KEYS: [(f32, f32, f32); 5] = [
        (0.0, 0.0, 0.0),
        (0.28, 0.55, -0.15),
        (0.5, -1.25, 1.0),
        (0.62, -1.15, 0.9),
        (1.0, 0.0, 0.0),
    ];
    for pair in KEYS.windows(2) {
        let ((t0, p0, r0), (t1, p1, r1)) = (pair[0], pair[1]);
        if t <= t1 {
            let u = (t - t0) / (t1 - t0);
            let u = u * u * (3.0 - 2.0 * u);
            return (p0 + (p1 - p0) * u, r0 + (r1 - r0) * u);
        }
    }
    (0.0, 0.0)
}

fn lights_uniform(frame: &RenderFrame) -> LightsUniform {
    let mut out = LightsUniform::zeroed();
    for (slot, l) in out.items.iter_mut().zip(&frame.lights) {
        let dir = Vec3::from(l.dir).normalize_or_zero();
        // A spot without a direction is treated as an omni light.
        let spot_cos = if dir == Vec3::ZERO { -1.0 } else { l.spot_cos };
        *slot = LightRaw {
            pos_radius: Vec3::from(l.pos).extend(l.radius.max(0.01)).to_array(),
            color_intensity: Vec3::from(l.color).extend(l.intensity).to_array(),
            dir_spotcos: dir.extend(spot_cos).to_array(),
            pad: [0.0; 4],
        };
        out.count[0] += 1;
    }
    out
}

// ---- Setup helpers ---------------------------------------------------------------------------

async fn request_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter> {
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: surface,
        })
        .await
        .context("no compatible GPU adapter found")
}

async fn request_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue)> {
    adapter
        .request_device(
            &wgpu::DeviceDescriptor {
                label: Some("survive device"),
                required_features: wgpu::Features::empty(),
                // The defaults are what every WebGPU implementation guarantees.
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        )
        .await
        .context("requesting GPU device")
}

/// Let the browser run other work, such as painting, before continuing.
#[cfg(target_arch = "wasm32")]
async fn next_task() {
    let timer = js_sys::Promise::new(&mut |resolve, _| {
        // Without a timer the promise would never settle.
        let scheduled = web_sys::window()
            .and_then(|w| w.set_timeout_with_callback(&resolve).ok())
            .is_some();
        if !scheduled {
            let _ = resolve.call0(&wasm_bindgen::JsValue::UNDEFINED);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(timer).await;
}

fn instance_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("instances"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}

/// Parse every asset on a small thread pool; texture decoding dominates start-up time.
#[cfg(not(target_arch = "wasm32"))]
fn load_assets(assets_dir: &Path) -> Result<Vec<(AssetKey, CpuModel)>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(AssetKey::ALL.len()));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..workers.min(AssetKey::ALL.len()) {
            scope.spawn(|| {
                while let Some(&key) = AssetKey::ALL.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let path = assets_dir.join("models").join(format!("{}.glb", key.as_str()));
                    let model = gltf_loader::load_glb(&path).map(|m| (key, m));
                    done.lock().expect("asset loader panicked").push(model);
                }
            });
        }
    });
    done.into_inner()
        .map_err(|_| anyhow::anyhow!("asset loader panicked"))?
        .into_iter()
        .collect()
}

struct Uploader {
    device: wgpu::Device,
    queue: wgpu::Queue,
    material_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::TextureView,
    flat_normal: wgpu::TextureView,
}

impl Uploader {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(2),
                texture(3),
                texture(4),
                texture(5),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("material"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let texel = |rgba: [u8; 4]| {
            let image = CpuImage {
                width: 1,
                height: 1,
                rgba: rgba.to_vec(),
                mipmaps: false,
            };
            upload_image(device, queue, &image, wgpu::TextureFormat::Rgba8Unorm)
        };
        Self {
            device: device.clone(),
            queue: queue.clone(),
            material_layout,
            sampler,
            white: texel([255; 4]),
            flat_normal: texel([128, 128, 255, 255]),
        }
    }

    fn model(&self, model: &CpuModel) -> GpuModel {
        // Colour maps are sRGB; metal/roughness and normal maps are linear data.
        let mut views: HashMap<(usize, wgpu::TextureFormat), wgpu::TextureView> = HashMap::new();
        let mut view = |image: Option<usize>, format, default: &wgpu::TextureView| match image {
            Some(i) => views
                .entry((i, format))
                .or_insert_with(|| upload_image(&self.device, &self.queue, &model.images[i], format))
                .clone(),
            None => default.clone(),
        };
        let submeshes = model
            .meshes
            .iter()
            .map(|mesh| {
                let m = &mesh.material;
                let maps = [
                    view(m.base_color_image, wgpu::TextureFormat::Rgba8UnormSrgb, &self.white),
                    view(m.metal_rough_image, wgpu::TextureFormat::Rgba8Unorm, &self.white),
                    view(m.emissive_image, wgpu::TextureFormat::Rgba8UnormSrgb, &self.white),
                    view(m.normal_image, wgpu::TextureFormat::Rgba8Unorm, &self.flat_normal),
                ];
                self.submesh(&mesh.vertices, &mesh.indices, m, &maps)
            })
            .collect();
        GpuModel {
            submeshes,
            size: model.size,
        }
    }

    fn cube(&self, material: CpuMaterial) -> GpuModel {
        self.flat(world_geo::unit_cube(), Vec3::ONE, material)
    }

    /// Model with one untextured material.
    fn flat(&self, mesh: (Vec<Vertex>, Vec<u32>), size: Vec3, material: CpuMaterial) -> GpuModel {
        let (vertices, indices) = mesh;
        let white = || self.white.clone();
        let maps = [white(), white(), white(), self.flat_normal.clone()];
        GpuModel {
            submeshes: vec![self.submesh(&vertices, &indices, &material, &maps)],
            size,
        }
    }

    fn submesh(
        &self,
        vertices: &[Vertex],
        indices: &[u32],
        m: &CpuMaterial,
        maps: &[wgpu::TextureView; 4],
    ) -> GpuSubMesh {
        let buffer = |label, contents, usage| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                })
        };
        let uniform = MaterialUniform {
            base_color: m.base_color,
            emissive_grid: Vec3::from(m.emissive).extend(m.grid_powered).to_array(),
            params: [m.metallic, m.roughness, m.normal_scale, m.grime],
        };
        let uniform = buffer(
            "material",
            bytemuck::bytes_of(&uniform),
            wgpu::BufferUsages::UNIFORM,
        );
        let map = |binding: u32| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(&maps[binding as usize - 2]),
        };
        let material_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                map(2),
                map(3),
                map(4),
                map(5),
            ],
        });
        GpuSubMesh {
            vertex_buf: buffer(
                "vertices",
                bytemuck::cast_slice(vertices),
                wgpu::BufferUsages::VERTEX,
            ),
            index_buf: buffer(
                "indices",
                bytemuck::cast_slice(indices),
                wgpu::BufferUsages::INDEX,
            ),
            index_count: indices.len() as u32,
            material_bind_group,
            blend: m.blend,
        }
    }
}

fn upload_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &CpuImage,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let size = extent(image.width, image.height);
    let mut data = image.rgba.clone();
    let mut mip_level_count = 1;
    if image.mipmaps {
        mip_level_count = size.max_mips(wgpu::TextureDimension::D2);
        let mut level = image::RgbaImage::from_raw(image.width, image.height, image.rgba.clone())
            .expect("image buffer matches its dimensions");
        for _ in 1..mip_level_count {
            let (w, h) = ((level.width() / 2).max(1), (level.height() / 2).max(1));
            level = image::imageops::resize(&level, w, h, image::imageops::FilterType::Triangle);
            data.extend_from_slice(level.as_raw());
        }
    }
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("material map"),
                size,
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &data,
        )
        .create_view(&Default::default())
}

fn create_pipelines(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    frame_layout: &wgpu::BindGroupLayout,
    instance_layout: &wgpu::BindGroupLayout,
    material_layout: &wgpu::BindGroupLayout,
) -> Pipelines {
    let pbr = device.create_shader_module(wgpu::include_wgsl!("shaders/pbr.wgsl"));
    let fx = device.create_shader_module(wgpu::include_wgsl!("shaders/fx.wgsl"));
    let layout = |groups: &[&wgpu::BindGroupLayout]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: groups,
            push_constant_ranges: &[],
        })
    };
    let pbr_layout = layout(&[frame_layout, instance_layout, material_layout]);
    let fx_layout = layout(&[frame_layout, instance_layout]);

    let mesh_attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
    let mesh_buffer = wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &mesh_attributes,
    };
    let fx_attributes =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x2, 3 => Float32x4];
    let fx_buffer = wgpu::VertexBufferLayout {
        array_stride: size_of::<FxVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &fx_attributes,
    };

    struct Spec<'a> {
        label: &'a str,
        layout: &'a wgpu::PipelineLayout,
        module: &'a wgpu::ShaderModule,
        vertex: &'a str,
        fragment: &'a str,
        buffer: wgpu::VertexBufferLayout<'a>,
        blend: Option<wgpu::BlendState>,
        write_color: bool,
        write_depth: bool,
    }
    let build = |s: Spec| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(s.label),
            layout: Some(s.layout),
            vertex: wgpu::VertexState {
                module: s.module,
                entry_point: Some(s.vertex),
                compilation_options: Default::default(),
                buffers: &[s.buffer],
            },
            // Many source meshes are open shells, so nothing is culled.
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: s.write_depth,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: SAMPLES,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: s.module,
                entry_point: Some(s.fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: s.blend,
                    write_mask: if s.write_color {
                        wgpu::ColorWrites::ALL
                    } else {
                        wgpu::ColorWrites::empty()
                    },
                })],
            }),
            multiview: None,
            cache: None,
        })
    };
    let pbr_spec = |label, blend: Option<wgpu::BlendState>| Spec {
        label,
        layout: &pbr_layout,
        module: &pbr,
        vertex: "vs_main",
        fragment: "fs_main",
        buffer: mesh_buffer.clone(),
        blend,
        write_color: true,
        write_depth: blend.is_none(),
    };
    let ghost_spec = |label, depth_only: bool| Spec {
        label,
        layout: &fx_layout,
        module: &fx,
        vertex: "vs_ghost",
        fragment: "fs_ghost",
        buffer: mesh_buffer.clone(),
        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        write_color: !depth_only,
        write_depth: depth_only,
    };
    Pipelines {
        opaque: build(pbr_spec("pbr opaque", None)),
        blend: build(pbr_spec("pbr blend", Some(wgpu::BlendState::ALPHA_BLENDING))),
        ghost_depth: build(ghost_spec("ghost depth", true)),
        ghost: build(ghost_spec("ghost", false)),
        fx: build(Spec {
            label: "fx",
            layout: &fx_layout,
            module: &fx,
            vertex: "vs_fx",
            fragment: "fs_fx",
            buffer: fx_buffer,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_color: true,
            write_depth: false,
        }),
    }
}

// ---- Particles, beams and bars ---------------------------------------------------------------

struct Particle {
    pos: Vec3,
    vel: Vec3,
    color: Vec3,
    kind: f32,
    alpha: f32,
    size: f32,
    /// Radius gained per second.
    growth: f32,
    /// Vertical acceleration; positive values rise.
    lift: f32,
    /// Fraction of velocity lost per second.
    drag: f32,
    /// Seconds of motion drawn as a streak.
    streak: f32,
    age: f32,
    life: f32,
}

struct Beam {
    from: Vec3,
    to: Vec3,
    color: Vec3,
    age: f32,
    seed: u64,
}

struct FxSystem {
    particles: Vec<Particle>,
    beams: Vec<Beam>,
    rng: StdRng,
}

impl FxSystem {
    fn new() -> Self {
        Self {
            particles: Vec::new(),
            beams: Vec::new(),
            rng: StdRng::seed_from_u64(9),
        }
    }

    fn spawn(&mut self, particles: &[ParticleEvent], beams: &[BeamEvent]) {
        for e in particles {
            let at = Vec3::from(e.pos);
            let color = Vec3::from(e.color);
            match e.kind {
                ParticleEventKind::Sparks => self.sparks(at, color, 26, 5.5),
                ParticleEventKind::Hit => self.sparks(at, color, 12, 3.5),
                ParticleEventKind::Explosion => self.explosion(at, color),
                ParticleEventKind::Cryo => self.cryo(at, color),
                ParticleEventKind::Build => self.build_burst(at, color),
                ParticleEventKind::Steam => self.steam(at, color),
                ParticleEventKind::Fire => self.fire(at, color),
            }
        }
        for b in beams {
            self.beams.push(Beam {
                from: Vec3::from(b.from),
                to: Vec3::from(b.to),
                color: Vec3::from(b.color),
                age: 0.0,
                seed: self.rng.gen(),
            });
        }
        // Drop the oldest first when a chain reaction floods the pool.
        let excess = self.particles.len().saturating_sub(MAX_PARTICLES);
        self.particles.drain(..excess);
    }

    fn direction(&mut self) -> Vec3 {
        let y: f32 = self.rng.gen_range(-1.0..1.0);
        let (s, c) = self.rng.gen_range(0.0..TAU).sin_cos();
        let r = (1.0 - y * y).sqrt();
        Vec3::new(r * c, y, r * s)
    }

    fn sparks(&mut self, at: Vec3, color: Vec3, count: usize, speed: f32) {
        for _ in 0..count {
            let dir = (self.direction() + Vec3::Y * 0.45).normalize_or(Vec3::Y);
            let p = Particle {
                pos: at + dir * 0.05,
                vel: dir * speed * self.rng.gen_range(0.3..1.0),
                color,
                kind: FX_GLOW,
                alpha: 1.6,
                size: self.rng.gen_range(0.018..0.035),
                growth: -0.01,
                lift: -9.8,
                drag: 0.8,
                streak: 0.035,
                age: 0.0,
                life: self.rng.gen_range(0.3..0.85),
            };
            self.particles.push(p);
        }
        // Brief flash at the contact point.
        self.particles.push(Particle {
            pos: at,
            vel: Vec3::ZERO,
            color,
            kind: FX_GLOW,
            alpha: 0.9,
            size: 0.05 * speed,
            growth: 0.6,
            lift: 0.0,
            drag: 0.0,
            streak: 0.0,
            age: 0.0,
            life: 0.1,
        });
    }

    fn explosion(&mut self, at: Vec3, color: Vec3) {
        for i in 0..64 {
            let dir = self.direction();
            let smoke = i < 22;
            let p = Particle {
                pos: at + dir * self.rng.gen_range(0.05..0.45),
                vel: dir * self.rng.gen_range(0.8..4.2) + Vec3::Y * 1.1,
                color: if smoke {
                    Vec3::splat(self.rng.gen_range(0.02..0.05))
                } else {
                    color * self.rng.gen_range(0.6..1.2)
                },
                kind: if smoke { FX_MIST } else { FX_GLOW },
                alpha: if smoke { 0.4 } else { 0.75 },
                size: self.rng.gen_range(0.25..0.6),
                growth: if smoke { 1.1 } else { 0.7 },
                lift: if smoke { 0.7 } else { 1.2 },
                drag: 2.4,
                streak: 0.0,
                age: 0.0,
                life: if smoke {
                    self.rng.gen_range(1.1..2.2)
                } else {
                    self.rng.gen_range(0.3..0.8)
                },
            };
            self.particles.push(p);
        }
        self.particles.push(Particle {
            pos: at,
            vel: Vec3::ZERO,
            color: color.lerp(Vec3::ONE, 0.4),
            kind: FX_GLOW,
            alpha: 1.4,
            size: 1.6,
            growth: 9.0,
            lift: 0.0,
            drag: 0.0,
            streak: 0.0,
            age: 0.0,
            life: 0.16,
        });
        self.sparks(at, color.lerp(Vec3::new(1.0, 0.8, 0.4), 0.5), 40, 10.0);
    }

    fn cryo(&mut self, at: Vec3, color: Vec3) {
        for i in 0..70 {
            let mut dir = self.direction();
            dir.y = dir.y.abs() * 0.45;
            let crystal = i % 3 == 0;
            let p = Particle {
                pos: at + dir * self.rng.gen_range(0.0..0.4),
                vel: dir * self.rng.gen_range(1.5..6.0),
                color: color * 0.75,
                kind: if crystal { FX_GLOW } else { FX_MIST },
                alpha: if crystal { 0.9 } else { 0.2 },
                size: if crystal { 0.025 } else { self.rng.gen_range(0.3..0.7) },
                growth: if crystal { 0.0 } else { 0.8 },
                lift: if crystal { -1.8 } else { -0.25 },
                drag: 2.0,
                streak: 0.0,
                age: 0.0,
                life: self.rng.gen_range(0.8..2.0),
            };
            self.particles.push(p);
        }
    }

    fn steam(&mut self, at: Vec3, color: Vec3) {
        for _ in 0..4 {
            let mut dir = self.direction();
            dir.y = dir.y.abs() * 0.4;
            let p = Particle {
                pos: at + dir * 0.15,
                vel: dir * self.rng.gen_range(0.8..2.6),
                color: color * 0.6,
                kind: FX_MIST,
                alpha: 0.14,
                size: self.rng.gen_range(0.2..0.45),
                growth: 0.7,
                lift: 0.1,
                drag: 1.4,
                streak: 0.0,
                age: 0.0,
                life: self.rng.gen_range(0.7..1.5),
            };
            self.particles.push(p);
        }
    }

    fn fire(&mut self, at: Vec3, color: Vec3) {
        for i in 0..6 {
            let smoke = i == 0;
            let spread = self.direction() * Vec3::new(0.3, 0.45, 0.3);
            let p = Particle {
                pos: at + spread,
                vel: Vec3::Y * self.rng.gen_range(0.5..1.5),
                color: if smoke { Vec3::splat(0.03) } else { color },
                kind: if smoke { FX_MIST } else { FX_GLOW },
                alpha: if smoke { 0.3 } else { 0.55 },
                size: self.rng.gen_range(0.12..0.28),
                growth: if smoke { 0.5 } else { -0.15 },
                lift: 1.2,
                drag: 0.8,
                streak: 0.0,
                age: 0.0,
                life: if smoke { 1.8 } else { self.rng.gen_range(0.3..0.7) },
            };
            self.particles.push(p);
        }
    }

    fn build_burst(&mut self, at: Vec3, color: Vec3) {
        for i in 0..36 {
            let (s, c) = (i as f32 / 36.0 * TAU).sin_cos();
            let p = Particle {
                pos: at + Vec3::new(c, 0.0, s) * self.rng.gen_range(0.4..0.8),
                vel: Vec3::new(c * 0.7, self.rng.gen_range(0.4..2.4), s * 0.7),
                color,
                kind: FX_GLOW,
                alpha: 1.0,
                size: self.rng.gen_range(0.02..0.05),
                growth: 0.0,
                lift: 0.6,
                drag: 1.2,
                streak: 0.05,
                age: 0.0,
                life: self.rng.gen_range(0.4..1.0),
            };
            self.particles.push(p);
        }
    }

    fn step(&mut self, dt: f32) {
        for p in &mut self.particles {
            p.age += dt;
            p.vel.y += p.lift * dt;
            p.vel *= (-p.drag * dt).exp();
            p.pos += p.vel * dt;
            p.size = (p.size + p.growth * dt).max(0.004);
            // Falling debris skips off the slab.
            if p.lift < -5.0 && p.pos.y < 0.02 && p.vel.y < 0.0 {
                p.pos.y = 0.02;
                p.vel = Vec3::new(p.vel.x * 0.6, p.vel.y * -0.35, p.vel.z * 0.6);
            }
        }
        self.particles.retain(|p| p.age < p.life);
        for b in &mut self.beams {
            b.age += dt;
        }
        self.beams.retain(|b| b.age < BEAM_LIFE);
    }

    fn push_vertices(&self, out: &mut Vec<FxVertex>, view: &View, time: f32) {
        let (right, up) = billboard_axes(view);

        // Occluding mist goes first, far to near; additive light is order independent.
        let mut mist: Vec<&Particle> = self.particles.iter().filter(|p| p.kind == FX_MIST).collect();
        mist.sort_by(|a, b| {
            let depth = |p: &Particle| p.pos.distance_squared(view.pos);
            depth(b).total_cmp(&depth(a))
        });
        let glow = self.particles.iter().filter(|p| p.kind != FX_MIST);
        for p in mist.into_iter().chain(glow) {
            let t = p.age / p.life;
            let fade = if p.kind == FX_MIST {
                (t * 8.0).min(1.0) * (1.0 - t)
            } else {
                1.0 - t * t
            };
            // Hot particles redden as they cool.
            let cool = if p.kind == FX_GLOW { t * 0.6 } else { 0.0 };
            let color = p.color * Vec3::new(1.0, 1.0 - cool * 0.6, 1.0 - cool);
            let color = color.extend(p.alpha * fade).to_array();
            let streak = p.vel * p.streak;
            if streak.length() > p.size {
                let side = streak.cross(p.pos - view.pos).normalize_or(right) * p.size;
                push_sprite(out, p.pos, side, streak * 0.5, p.kind, color);
            } else {
                push_sprite(out, p.pos, right * p.size, up * p.size, p.kind, color);
            }
        }
        for beam in &self.beams {
            beam.push_vertices(out, view, time);
        }
    }
}

impl Beam {
    /// Jagged arc with two short forks, re-rolled about 40 times a second.
    fn push_vertices(&self, out: &mut Vec<FxVertex>, view: &View, time: f32) {
        let mut rng = StdRng::seed_from_u64(self.seed ^ (time * 40.0) as u64);
        let alpha = 1.0 - (self.age / BEAM_LIFE).powi(2);
        let length = self.from.distance(self.to);
        let main = jagged_path(&mut rng, self.from, self.to, 0.05 * length.min(6.0));
        push_ribbon(out, view, &main, 0.24, self.color * 0.45, alpha * 0.5);
        push_ribbon(out, view, &main, 0.07, self.color, alpha * 1.3);
        for _ in 0..2 {
            let start = main[rng.gen_range(2..main.len() - 3)];
            let spread = Vec3::new(
                rng.gen_range(-1.0..1.0),
                rng.gen_range(-1.0..1.0),
                rng.gen_range(-1.0..1.0),
            );
            let end = start + (self.to - self.from) * 0.15 + spread * (0.1 * length).clamp(0.2, 0.9);
            let fork = jagged_path(&mut rng, start, end, 0.08);
            push_ribbon(out, view, &fork, 0.04, self.color, alpha * 0.8);
        }
    }
}

fn jagged_path(rng: &mut StdRng, from: Vec3, to: Vec3, amplitude: f32) -> Vec<Vec3> {
    let axis = (to - from).normalize_or(Vec3::Z);
    let (u, v) = axis.any_orthonormal_pair();
    let segments = ((to - from).length() * 3.0).clamp(8.0, 32.0) as usize;
    (0..=segments)
        .map(|i| {
            let t = i as f32 / segments as f32;
            // Pinned at both ends.
            let k = amplitude * (t * PI).sin().max(0.0).sqrt();
            let jitter = u * rng.gen_range(-1.0..1.0) + v * rng.gen_range(-1.0..1.0);
            from.lerp(to, t) + jitter * k
        })
        .collect()
}

/// Camera-facing strip; joints share their side vector so the strip has no gaps.
fn push_ribbon(out: &mut Vec<FxVertex>, view: &View, path: &[Vec3], half: f32, color: Vec3, alpha: f32) {
    let color = color.extend(alpha).to_array();
    let side = |i: usize| {
        let tangent = path[(i + 1).min(path.len() - 1)] - path[i.saturating_sub(1)];
        tangent.cross(path[i] - view.pos).normalize_or(Vec3::Y) * half
    };
    for i in 0..path.len() - 1 {
        let (a, b, sa, sb) = (path[i], path[i + 1], side(i), side(i + 1));
        let corners = [(a - sa, -1.0), (a + sa, 1.0), (b + sb, 1.0), (b - sb, -1.0)];
        for k in [0, 1, 2, 0, 2, 3] {
            let (pos, x) = corners[k];
            out.push(FxVertex {
                pos,
                kind: FX_BEAM,
                uv: Vec2::new(x, 0.0),
                color,
            });
        }
    }
}

fn push_sprite(out: &mut Vec<FxVertex>, c: Vec3, x: Vec3, y: Vec3, kind: f32, color: [f32; 4]) {
    for (u, v) in [
        (-1.0, -1.0),
        (1.0, -1.0),
        (1.0, 1.0),
        (-1.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
    ] {
        out.push(FxVertex {
            pos: c + x * u + y * v,
            kind,
            uv: Vec2::new(u, v),
            color,
        });
    }
}

/// World-space right and up vectors of the camera.
fn billboard_axes(view: &View) -> (Vec3, Vec3) {
    (view.view.row(0).truncate(), view.view.row(1).truncate())
}

fn push_hp_bars(out: &mut Vec<FxVertex>, frame: &RenderFrame, view: &View) {
    let (right, up) = billboard_axes(view);
    let mut bars: Vec<_> = frame
        .hp_bars
        .iter()
        .map(|b| (view.pos.distance(Vec3::from(b.pos)), b))
        .filter(|(distance, _)| *distance < BAR_RANGE)
        .collect();
    bars.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (distance, bar) in bars {
        let pos = Vec3::from(bar.pos);
        // Grow slightly with distance so bars stay readable across the hall.
        let scale = (distance / 9.0).clamp(0.7, 2.2);
        let (w, h) = (0.42 * scale, 0.036 * scale);
        let border = 0.012 * scale;
        let ratio = bar.ratio.clamp(0.0, 1.0);
        let color = Vec3::from(bar.color);
        let mut rect = |center: f32, half_w: f32, half_h: f32, c: Vec3, a: f32| {
            let at = pos + right * center;
            let c = c.extend(a).to_array();
            push_sprite(out, at, right * half_w, up * half_h, FX_SOLID, c);
        };
        rect(0.0, w + border, h + border, Vec3::splat(0.006), 0.85);
        rect(0.0, w, h, color * 0.12, 0.9);
        if ratio > 0.0 {
            rect(-w * (1.0 - ratio), w * ratio, h, color, 1.0);
        }
    }
}
