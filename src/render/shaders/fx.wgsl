// Build hologram, contact shadows, particles, arc beams and billboarded bars.
// Everything is written with premultiplied alpha: alpha 0 makes a fragment purely additive.

struct Camera {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    fog_color: vec4<f32>,
    // [ambient_strength, fog_density, grid_online, time]
    env_params: vec4<f32>,
};

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
    emissive_mr: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var<storage, read> instances: array<Instance>;

// ---- Hologram -------------------------------------------------------------------------------

struct GhostOut {
    // Invariant so the colour pass matches the depth pre-pass exactly.
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) local_y: f32,
    @location(3) @interpolate(flat) color: vec4<f32>,
};

@vertex
fn vs_ghost(
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @builtin(instance_index) index: u32,
) -> GhostOut {
    let inst = instances[index];
    let world = inst.model * vec4<f32>(pos, 1.0);
    var out: GhostOut;
    out.clip = camera.view_proj * world;
    out.world_pos = world.xyz;
    out.normal = (inst.model * vec4<f32>(normal, 0.0)).xyz;
    out.local_y = pos.y;
    out.color = inst.tint;
    return out;
}

@fragment
fn fs_ghost(in: GhostOut) -> @location(0) vec4<f32> {
    let v = normalize(camera.camera_pos.xyz - in.world_pos);
    let rim = pow(max(1.0 - abs(dot(normalize(in.normal), v)), 0.0), 2.0);
    let time = camera.env_params.w;
    let scan = 0.75 + 0.25 * sin(in.local_y * 90.0 - time * 7.0);
    let sweep = 1.0 - smoothstep(0.0, 0.07, abs(in.local_y - fract(time * 0.45) * 1.2));
    let glow = (0.2 + 0.85 * rim) * scan + 0.7 * sweep;
    return vec4<f32>(in.color.rgb * glow, in.color.a * (0.3 + 0.3 * rim));
}

// ---- Sprites, beams and bars ----------------------------------------------------------------

struct FxOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) kind: f32,
};

@vertex
fn vs_fx(
    @location(0) pos: vec3<f32>,
    @location(1) kind: f32,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
) -> FxOut {
    var out: FxOut;
    out.clip = camera.view_proj * vec4<f32>(pos, 1.0);
    out.world_pos = pos;
    out.uv = uv;
    out.color = color;
    out.kind = kind;
    return out;
}

@fragment
fn fs_fx(in: FxOut) -> @location(0) vec4<f32> {
    let c = in.color;
    // Contact shadows: soft-edged footprint on the slab.
    if (in.kind > 3.5) {
        let edge = vec2<f32>(1.0) - smoothstep(vec2<f32>(0.5), vec2<f32>(1.0), abs(in.uv));
        return vec4<f32>(0.0, 0.0, 0.0, c.a * edge.x * edge.y);
    }
    // Bars: flat alpha blend, never fogged.
    if (in.kind > 2.5) {
        return vec4<f32>(c.rgb * c.a, c.a);
    }
    let haze = exp(-distance(camera.camera_pos.xyz, in.world_pos) * camera.env_params.y);
    // Beams: hot core with a soft halo across the ribbon.
    if (in.kind > 1.5) {
        let x = abs(in.uv.x);
        let halo = pow(max(1.0 - x, 0.0), 2.5);
        let core = 1.0 - smoothstep(0.05, 0.22, x);
        return vec4<f32>((c.rgb * halo + vec3<f32>(core)) * c.a * haze, 0.0);
    }
    let r = length(in.uv);
    if (r >= 1.0) {
        discard;
    }
    let falloff = (1.0 - r * r) * (1.0 - r * r);
    // Mist and smoke occlude; sparks and fire only add light.
    if (in.kind > 0.5) {
        let a = c.a * falloff;
        return vec4<f32>(c.rgb * a, a);
    }
    let hot = pow(max(1.0 - r, 0.0), 5.0) * 0.8;
    return vec4<f32>((c.rgb * falloff + vec3<f32>(hot)) * c.a * haze, 0.0);
}
