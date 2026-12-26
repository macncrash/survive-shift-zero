// Metallic-roughness PBR for the factory shell, SimReady assets and the viewmodel.

struct Camera {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    fog_color: vec4<f32>,
    // [ambient_strength, fog_density, grid_online, time]
    env_params: vec4<f32>,
};

struct Light {
    pos_radius: vec4<f32>,
    color_intensity: vec4<f32>,
    dir_spotcos: vec4<f32>,
    pad: vec4<f32>,
};

struct Lights {
    // x = number of active lights
    count: vec4<u32>,
    items: array<Light, 32>,
};

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
    // rgb = emissive, w = 1 for the first-person viewmodel
    emissive_mr: vec4<f32>,
};

struct Material {
    base_color: vec4<f32>,
    // rgb = emissive, w = how much of it depends on the power grid
    emissive_grid: vec4<f32>,
    // [metallic, roughness, normal_scale, procedural_grime]
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> lights: Lights;
@group(1) @binding(0) var<storage, read> instances: array<Instance>;
@group(2) @binding(0) var<uniform> material: Material;
@group(2) @binding(1) var material_sampler: sampler;
@group(2) @binding(2) var base_color_tex: texture_2d<f32>;
@group(2) @binding(3) var metal_rough_tex: texture_2d<f32>;
@group(2) @binding(4) var emissive_tex: texture_2d<f32>;
@group(2) @binding(5) var normal_tex: texture_2d<f32>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) instance: u32,
};

@vertex
fn vs_main(in: VsIn, @builtin(instance_index) index: u32) -> VsOut {
    let model = instances[index].model;
    let world = model * vec4<f32>(in.pos, 1.0);
    // Inverse transpose of a rotation * scale matrix.
    let n = in.normal / vec3<f32>(
        dot(model[0].xyz, model[0].xyz),
        dot(model[1].xyz, model[1].xyz),
        dot(model[2].xyz, model[2].xyz),
    );
    var out: VsOut;
    out.clip = camera.view_proj * world;
    out.world_pos = world.xyz;
    out.normal = model[0].xyz * n.x + model[1].xyz * n.y + model[2].xyz * n.z;
    out.uv = in.uv;
    out.instance = index;
    return out;
}

const PI: f32 = 3.14159265;

fn hash3(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}

fn value_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let x00 = mix(hash3(i), hash3(i + vec3<f32>(1.0, 0.0, 0.0)), u.x);
    let x10 = mix(hash3(i + vec3<f32>(0.0, 1.0, 0.0)), hash3(i + vec3<f32>(1.0, 1.0, 0.0)), u.x);
    let x01 = mix(hash3(i + vec3<f32>(0.0, 0.0, 1.0)), hash3(i + vec3<f32>(1.0, 0.0, 1.0)), u.x);
    let x11 = mix(hash3(i + vec3<f32>(0.0, 1.0, 1.0)), hash3(i + vec3<f32>(1.0, 1.0, 1.0)), u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

fn distribution_ggx(n_dot_h: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

fn visibility_smith(n_dot_v: f32, n_dot_l: f32, a: f32) -> f32 {
    let k = a * 0.5;
    let gv = n_dot_v * (1.0 - k) + k;
    let gl = n_dot_l * (1.0 - k) + k;
    return 0.25 / (gv * gl);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (1.0 - f0) * pow(max(1.0 - cos_theta, 0.0), 5.0);
}

// Karis' analytic fit of the split-sum environment BRDF.
fn env_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

fn sky_color() -> vec3<f32> {
    return mix(vec3<f32>(0.62, 0.72, 0.98), vec3<f32>(0.92, 0.96, 1.05), camera.env_params.z);
}

const GROUND: vec3<f32> = vec3<f32>(0.34, 0.31, 0.28);

// Stand-in for a reflection probe: dim floor, bright horizon and rows of roof lights.
fn environment(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let soft = mix(0.08, 0.8, roughness);
    var c = mix(GROUND, sky_color(), smoothstep(-soft, soft, dir.y));
    let plane = dir.x / max(dir.y, 0.15);
    let strip = smoothstep(0.55 - soft * 0.5, 1.0, cos(plane * 3.0)) * smoothstep(0.1, 0.5, dir.y);
    c += sky_color() * strip * mix(2.4, 0.2, roughness);
    return c;
}

fn aces(x: vec3<f32>) -> vec3<f32> {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Bend `n` by a tangent-space normal map. The meshes carry no tangents, so the frame comes from
// the screen-space derivatives of position and UV. glTF maps point +Y against increasing V.
fn perturb_normal(
    n: vec3<f32>,
    texel: vec3<f32>,
    dp_dx: vec3<f32>,
    dp_dy: vec3<f32>,
    duv_dx: vec2<f32>,
    duv_dy: vec2<f32>,
) -> vec3<f32> {
    let det = duv_dx.x * duv_dy.y - duv_dx.y * duv_dy.x;
    let uv_len = vec2<f32>(length(duv_dx), length(duv_dy));
    // Missing or collapsed UVs have no usable tangent. Also rejects det == 0.
    if (!(abs(det) > 1e-3 * uv_len.x * uv_len.y)) {
        return n;
    }
    let flip = sign(det);
    let along_u = (dp_dx * duv_dy.y - dp_dy * duv_dx.y) * flip;
    let along_v = (dp_dy * duv_dx.x - dp_dx * duv_dy.x) * flip;
    let t = along_u - n * dot(n, along_u);
    let t_len2 = dot(t, t);
    if (!(t_len2 > 1e-30)) {
        return n;
    }
    let tangent = t * inverseSqrt(t_len2);
    let side = cross(n, tangent);
    let bitangent = side * select(1.0, -1.0, dot(side, along_v) > 0.0);

    // 128/255 is the encoded zero, so a flat map leaves the normal untouched.
    let m = (texel * 255.0 - 128.0) / 127.0;
    // The maps have no mip chain: fade the relief out before it is minified into sparkle.
    let footprint = max(uv_len.x, uv_len.y) * f32(textureDimensions(normal_tex).x);
    let strength = material.params.z * (1.0 - smoothstep(1.5, 5.0, footprint));
    let bent = tangent * (m.x * strength) + bitangent * (m.y * strength) + n * max(m.z, 0.05);
    return normalize(bent);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let inst = instances[in.instance];
    let tex = textureSample(base_color_tex, material_sampler, in.uv);
    let mr = textureSample(metal_rough_tex, material_sampler, in.uv);
    let glow_tex = textureSample(emissive_tex, material_sampler, in.uv).rgb;
    let normal_texel = textureSample(normal_tex, material_sampler, in.uv).xyz;
    let dp_dx = dpdx(in.world_pos);
    let dp_dy = dpdy(in.world_pos);
    let duv_dx = dpdx(in.uv);
    let duv_dy = dpdy(in.uv);
    let face = cross(dp_dx, dp_dy);

    // No `discard` here: it would defeat hidden-surface removal for every opaque draw.
    let alpha = tex.a * material.base_color.a;

    let to_eye = camera.camera_pos.xyz - in.world_pos;
    let dist = length(to_eye);
    let v = to_eye / max(dist, 1e-4);
    // Two-sided shading that does not depend on the source winding.
    var n = normalize(in.normal);
    let facing_side = face * select(-1.0, 1.0, dot(face, v) >= 0.0);
    if (dot(n, facing_side) < 0.0) {
        n = -n;
    }
    n = perturb_normal(n, normal_texel, dp_dx, dp_dy, duv_dx, duv_dy);

    var albedo = tex.rgb * material.base_color.rgb;
    let base_luma = dot(albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
    albedo *= inst.tint.rgb;
    let metallic = clamp(mr.b * material.params.x, 0.0, 1.0);
    var roughness = mr.g * material.params.y;

    let grime = material.params.w;
    if (grime > 0.0) {
        let fade = 1.0 - smoothstep(6.0, 22.0, dist);
        let coarse = value_noise(in.world_pos * 0.9) * 0.6 + value_noise(in.world_pos * 3.1) * 0.4;
        let fine = mix(0.5, value_noise(in.world_pos * 38.0) * 0.6 + value_noise(in.world_pos * 90.0) * 0.4, fade);
        albedo *= 1.0 + grime * ((coarse - 0.5) * 0.45 + (fine - 0.5) * 0.4);
        roughness += grime * (coarse - 0.55) * 0.55;
    }
    roughness = clamp(roughness, 0.07, 1.0);

    let a = roughness * roughness;
    // Black-painted steel is flagged as metal in the source data; keep its clear-coat sheen.
    let f0 = max(vec3<f32>(0.04), mix(vec3<f32>(0.04), min(albedo, vec3<f32>(1.0)), metallic));
    let diffuse = albedo * (1.0 - metallic);
    let n_dot_v = max(dot(n, v), 1e-3);
    let viewmodel = inst.emissive_mr.w > 0.5;

    var color = vec3<f32>(0.0);
    for (var i = 0u; i < lights.count.x; i++) {
        let light = lights.items[i];
        let to_light = light.pos_radius.xyz - in.world_pos;
        let d2 = dot(to_light, to_light);
        let radius = light.pos_radius.w;
        if (d2 >= radius * radius) {
            continue;
        }
        let l = to_light / sqrt(max(d2, 1e-6));
        let n_dot_l = dot(n, l);
        if (n_dot_l <= 0.0) {
            continue;
        }
        let ratio = d2 / (radius * radius);
        let window = (1.0 - ratio * ratio) * (1.0 - ratio * ratio);
        var strength = light.color_intensity.w * window / (1.0 + 0.3 * d2);
        let spot_cos = light.dir_spotcos.w;
        if (spot_cos >= -0.5) {
            if (viewmodel) {
                // Held at arm's length: only spill from the torch reaches it.
                strength *= 0.05;
            } else {
                let c = dot(-l, light.dir_spotcos.xyz);
                let outer = mix(1.0, spot_cos, 1.25);
                let inner = mix(1.0, spot_cos, 0.35);
                let cone = smoothstep(outer, inner, c);
                // The torch has a wide lens; keep point-blank surfaces from washing out.
                strength *= cone * cone * (1.0 + 0.3 * d2) / (2.6 + 0.3 * d2);
            }
        }
        // The highlight is evaluated against a small area source, not a mathematical point.
        let ah = clamp(a + 0.02, 0.02, 1.0);
        let h = normalize(l + v);
        let n_dot_h = max(dot(n, h), 0.0);
        let f = fresnel_schlick(max(dot(v, h), 0.0), f0);
        let spec = min(distribution_ggx(n_dot_h, ah) * visibility_smith(n_dot_v, n_dot_l, ah), 24.0);
        color += (diffuse * (1.0 - f) + f * spec) * light.color_intensity.rgb * strength * n_dot_l;
    }

    // Hemisphere ambient; steel gets its share through the specular half.
    var ambient = camera.env_params.x;
    if (viewmodel) {
        ambient = max(ambient, 0.3);
    }
    let hemi = mix(GROUND, sky_color(), n.y * 0.5 + 0.5);
    // Cheap occlusion where surfaces approach the floor.
    let grounded = select(mix(0.55, 1.0, smoothstep(0.0, 0.7, in.world_pos.y)), 1.0, viewmodel || n.y > 0.7);
    let env_spec = environment(reflect(-v, n), roughness) * env_brdf(f0, roughness, n_dot_v);
    color += (diffuse * hemi + env_spec) * ambient * grounded;

    // Fixtures wired to the grid die down to an emergency glow in a blackout.
    let power = mix(1.0, mix(0.06, 1.0, camera.env_params.z), material.emissive_grid.w);
    color += material.emissive_grid.rgb * glow_tex * inst.tint.rgb * power;
    let rim = pow(max(1.0 - n_dot_v, 0.0), 3.0);
    color += inst.emissive_mr.rgb * (0.05 + 0.4 * base_luma + 0.5 * rim);

    if (!viewmodel) {
        let fog = 1.0 - exp(-dist * camera.env_params.y);
        color = mix(color, camera.fog_color.rgb, fog);
    }
    return vec4<f32>(aces(color), alpha * inst.tint.a);
}
