//! Procedural factory shell: painted concrete floor, corrugated walls, roof steel and lighting.

use super::gltf_loader::{CpuImage, CpuMaterial, CpuMesh, CpuModel, Vertex};
use glam::{Vec2, Vec3};

const HALF: f32 = 32.0;
const WALL_HEIGHT: f32 = 9.0;
const FLOOR_TEXELS: u32 = 1024;
/// Half width of the painted hub square; the hazard border sits just outside it.
const HUB_HALF: f32 = 6.0;
const HAZARD_WIDTH: f32 = 0.55;
const BAY_SPACING: f32 = 8.0;

/// Flat unit-radius disc facing up, with a slightly uneven rim so it reads as a spill.
pub fn unit_disc() -> (Vec<Vertex>, Vec<u32>) {
    const RIM: u32 = 48;
    let vertex = |x: f32, z: f32| Vertex {
        pos: [x, 0.0, z],
        normal: [0.0, 1.0, 0.0],
        uv: [x * 0.5 + 0.5, z * 0.5 + 0.5],
    };
    let mut vertices = vec![vertex(0.0, 0.0)];
    vertices.extend((0..RIM).map(|i| {
        let a = i as f32 / RIM as f32 * std::f32::consts::TAU;
        let r = 0.96 + 0.025 * (a * 5.0).sin() + 0.015 * (a * 9.0 + 1.0).sin();
        vertex(a.cos() * r, a.sin() * r)
    }));
    let indices = (0..RIM).flat_map(|i| [0, 1 + (i + 1) % RIM, 1 + i]).collect();
    (vertices, indices)
}

#[derive(Default)]
struct MeshBuilder {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
}

impl MeshBuilder {
    /// Planar quad with corners in order; UVs run 0..1 along the first two edges.
    fn quad(&mut self, corners: [Vec3; 4]) {
        let [a, b, c, _] = corners;
        let normal = (b - a).cross(c - b).normalize_or(Vec3::Y).to_array();
        let first = self.vertices.len() as u32;
        for (pos, uv) in corners.iter().zip([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]) {
            self.vertices.push(Vertex {
                pos: pos.to_array(),
                normal,
                uv,
            });
        }
        self.indices
            .extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }

    /// Box spanned by three half-axes, which must form a right-handed frame.
    fn oriented_box(&mut self, c: Vec3, x: Vec3, y: Vec3, z: Vec3) {
        for (n, u, v) in [(x, y, z), (y, z, x), (z, x, y)] {
            self.quad([c + n - u - v, c + n + u - v, c + n + u + v, c + n - u + v]);
            self.quad([c - n - u - v, c - n - u + v, c - n + u + v, c - n + u - v]);
        }
    }

    fn aabb(&mut self, min: Vec3, max: Vec3) {
        let h = (max - min) * 0.5;
        self.oriented_box((min + max) * 0.5, Vec3::X * h.x, Vec3::Y * h.y, Vec3::Z * h.z);
    }

    /// Square bar between two points.
    fn bar(&mut self, a: Vec3, b: Vec3, half: f32, side: Vec3) {
        let axis = (b - a) * 0.5;
        let y = side * half;
        let z = axis.cross(y).normalize_or(Vec3::Z) * half;
        self.oriented_box((a + b) * 0.5, axis, y, z);
    }

    /// I-beam between two points: flanges at +-`depth`/2 along `up`, `width` across.
    fn i_beam(&mut self, a: Vec3, b: Vec3, up: Vec3, depth: f32, width: f32) {
        let axis = (b - a) * 0.5;
        let side = axis.cross(up).normalize_or(Vec3::Z);
        let c = (a + b) * 0.5;
        let t = 0.02;
        self.oriented_box(c, axis, up * (depth * 0.5), side * t);
        for s in [-1.0, 1.0] {
            let flange = c + up * (s * (depth * 0.5 - t));
            self.oriented_box(flange, axis, up * t, side * (width * 0.5));
        }
    }

    fn finish(self, material: CpuMaterial) -> CpuMesh {
        CpuMesh {
            vertices: self.vertices,
            indices: self.indices,
            material,
        }
    }
}

fn paint(rgb: [f32; 3], metallic: f32, roughness: f32, grime: f32) -> CpuMaterial {
    CpuMaterial {
        base_color: [rgb[0], rgb[1], rgb[2], 1.0],
        metallic,
        roughness,
        grime,
        ..Default::default()
    }
}

/// Building lighting: fed by the factory grid, so it goes dark in a blackout.
fn glow(emissive: [f32; 3]) -> CpuMaterial {
    CpuMaterial {
        base_color: [0.05, 0.05, 0.05, 1.0],
        roughness: 0.4,
        emissive,
        grid_powered: 1.0,
        ..Default::default()
    }
}

/// One perimeter wall. `at(along, up, inward)` maps wall space to the world.
struct Wall {
    normal: Vec3,
    along: Vec3,
}

impl Wall {
    fn at(&self, along: f32, up: f32, inward: f32) -> Vec3 {
        self.along * along + Vec3::Y * up + self.normal * (inward - HALF)
    }

    fn slab(&self, b: &mut MeshBuilder, along: [f32; 2], up: [f32; 2], inward: [f32; 2]) {
        let p = self.at(along[0], up[0], inward[0]);
        let q = self.at(along[1], up[1], inward[1]);
        b.aabb(p.min(q), p.max(q));
    }
}

/// Everything static, in world space.
pub fn build_world() -> CpuModel {
    let mut meshes = Vec::new();

    let mut floor = MeshBuilder::default();
    floor.quad([
        Vec3::new(-HALF, 0.0, -HALF),
        Vec3::new(-HALF, 0.0, HALF),
        Vec3::new(HALF, 0.0, HALF),
        Vec3::new(HALF, 0.0, -HALF),
    ]);
    for v in &mut floor.vertices {
        v.uv = [0.5 + v.pos[0] / (2.0 * HALF), 0.5 + v.pos[2] / (2.0 * HALF)];
    }
    meshes.push(floor.finish(CpuMaterial {
        base_color_image: Some(0),
        ..paint([1.0; 3], 0.0, 0.62, 1.0)
    }));

    // North, West, East, South with their bay accent colours.
    let walls = [
        (Vec3::Z, [0.12, 0.55, 2.4]),
        (Vec3::X, [2.4, 1.05, 0.12]),
        (Vec3::NEG_X, [2.4, 0.14, 0.1]),
        (Vec3::NEG_Z, [0.16, 2.0, 0.6]),
    ]
    .map(|(normal, accent)| {
        let along = Vec3::Y.cross(normal);
        (Wall { normal, along }, accent)
    });

    let mut cladding = MeshBuilder::default();
    let mut steel = MeshBuilder::default();
    let mut band = MeshBuilder::default();
    for (wall, accent) in &walls {
        corrugated(&mut cladding, wall);
        wall.slab(&mut steel, [-HALF, HALF], [0.0, 0.32], [-0.1, 0.05]);
        wall.slab(&mut steel, [-HALF, HALF], [4.55, 4.75], [-0.1, 0.08]);
        wall.slab(&mut band, [-HALF, HALF], [1.05, 1.4], [-0.1, 0.02]);

        // Columns stay inside the player's collision margin.
        let mut x = -HALF;
        while x <= HALF {
            let (a, b) = (wall.at(x, 0.0, 0.14), wall.at(x, WALL_HEIGHT, 0.14));
            steel.i_beam(a, b, wall.normal, 0.28, 0.36);
            x += BAY_SPACING;
        }

        // Illuminated bay header with two slimmer strips beside it.
        wall.slab(&mut steel, [-11.0, 11.0], [5.45, 6.55], [-0.1, 0.32]);
        let mut sign = MeshBuilder::default();
        wall.slab(&mut sign, [-10.6, 10.6], [6.2, 6.34], [0.3, 0.36]);
        wall.slab(&mut sign, [-10.6, 10.6], [5.66, 5.8], [0.3, 0.36]);
        for i in -5..5 {
            let left = i as f32 * 2.0 + 0.35;
            wall.slab(&mut sign, [left, left + 1.3], [5.92, 6.08], [0.3, 0.34]);
        }
        for s in [-1.0, 1.0] {
            wall.slab(&mut sign, [s * 12.5, s * 30.5], [4.9, 4.98], [-0.05, 0.06]);
        }
        meshes.push(sign.finish(glow(*accent)));
    }

    let mut roof = MeshBuilder::default();
    let top = WALL_HEIGHT;
    roof.quad([
        Vec3::new(-HALF, top, -HALF),
        Vec3::new(HALF, top, -HALF),
        Vec3::new(HALF, top, HALF),
        Vec3::new(-HALF, top, HALF),
    ]);
    let mut z = -28.0;
    while z <= 28.0 {
        truss(&mut steel, z);
        z += BAY_SPACING;
    }
    for x in [-28.0, -16.0, 0.0, 16.0, 28.0] {
        let (a, b) = (Vec3::new(x, 8.87, -HALF), Vec3::new(x, 8.87, HALF));
        steel.i_beam(a, b, Vec3::Y, 0.22, 0.18);
    }

    let mut skylight = MeshBuilder::default();
    for x in [-22.0, -8.0, 8.0, 22.0] {
        for i in 0..8 {
            let z = -HALF + i as f32 * BAY_SPACING;
            for pane in 0..3 {
                let z0 = z + 0.55 + pane as f32 * 2.35;
                skylight.aabb(
                    Vec3::new(x - 0.7, top - 0.06, z0),
                    Vec3::new(x + 0.7, top + 0.02, z0 + 2.2),
                );
            }
        }
    }

    // High-bay fixtures under the nine overhead lights placed by the simulation.
    let mut lamps = MeshBuilder::default();
    for x in [-19.0, 0.0, 19.0] {
        for z in [-19.0, 0.0, 19.0] {
            let c = Vec3::new(x, 0.0, z);
            steel.aabb(c + Vec3::new(-0.95, 7.72, -0.3), c + Vec3::new(0.95, 7.9, 0.3));
            for s in [-0.7, 0.7] {
                let hook = c + Vec3::X * s;
                steel.bar(hook + Vec3::Y * 7.9, hook + Vec3::Y * top, 0.015, Vec3::X);
            }
            lamps.aabb(c + Vec3::new(-0.88, 7.66, -0.24), c + Vec3::new(0.88, 7.73, 0.24));
        }
    }

    meshes.push(cladding.finish(paint([0.2, 0.235, 0.265], 0.35, 0.55, 0.7)));
    meshes.push(steel.finish(paint([0.045, 0.052, 0.062], 0.5, 0.5, 0.4)));
    meshes.push(band.finish(paint([0.82, 0.5, 0.03], 0.0, 0.5, 0.8)));
    meshes.push(roof.finish(paint([0.06, 0.066, 0.075], 0.3, 0.7, 0.4)));
    meshes.push(skylight.finish(glow([0.24, 0.38, 0.68])));
    meshes.push(lamps.finish(glow([4.0, 3.6, 3.0])));

    CpuModel {
        meshes,
        images: vec![floor_image()],
        size: Vec3::new(2.0 * HALF, WALL_HEIGHT, 2.0 * HALF),
    }
}

/// Unit cube centred on the origin, for the hand-held emitter.
pub fn unit_cube() -> (Vec<Vertex>, Vec<u32>) {
    let mut b = MeshBuilder::default();
    b.aabb(Vec3::splat(-0.5), Vec3::splat(0.5));
    (b.vertices, b.indices)
}

/// Trapezoidal steel sheeting, folded behind the wall plane.
fn corrugated(b: &mut MeshBuilder, wall: &Wall) {
    const PITCH: f32 = 0.5;
    const DEPTH: f32 = -0.09;
    // (offset along the pitch, depth) of the fold lines.
    const FOLDS: [(f32, f32); 5] = [(0.0, 0.0), (0.2, 0.0), (0.27, DEPTH), (0.43, DEPTH), (0.5, 0.0)];
    let ribs = (2.0 * HALF / PITCH) as i32;
    for rib in 0..ribs {
        let x = -HALF + rib as f32 * PITCH;
        for pair in FOLDS.windows(2) {
            let ((x0, d0), (x1, d1)) = (pair[0], pair[1]);
            b.quad([
                wall.at(x + x0, 0.0, d0),
                wall.at(x + x1, 0.0, d1),
                wall.at(x + x1, WALL_HEIGHT, d1),
                wall.at(x + x0, WALL_HEIGHT, d0),
            ]);
        }
    }
}

/// Warren truss spanning X between two I-beam chords.
fn truss(b: &mut MeshBuilder, z: f32) {
    const LOW: f32 = 8.0;
    const HIGH: f32 = 8.68;
    const PANEL: f32 = 2.0;
    let p = |x: f32, y: f32| Vec3::new(x, y, z);
    b.i_beam(p(-HALF, LOW), p(HALF, LOW), Vec3::Y, 0.2, 0.2);
    b.i_beam(p(-HALF, HIGH), p(HALF, HIGH), Vec3::Y, 0.2, 0.2);
    let panels = (2.0 * HALF / PANEL) as i32;
    for i in 0..panels {
        let x = -HALF + i as f32 * PANEL;
        let (y0, y1) = if i % 2 == 0 { (LOW, HIGH) } else { (HIGH, LOW) };
        b.bar(p(x, y0), p(x + PANEL, y1), 0.035, Vec3::Z);
    }
}

// ---- Floor texture ---------------------------------------------------------------------------

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

fn noise(p: Vec2) -> f32 {
    let cell = p.floor();
    let f = p - cell;
    let u = f * f * (Vec2::splat(3.0) - 2.0 * f);
    let (x, y) = (cell.x as i32, cell.y as i32);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    lerp(
        lerp(hash(x, y), hash(x + 1, y), u.x),
        lerp(hash(x, y + 1), hash(x + 1, y + 1), u.x),
        u.y,
    )
}

fn fbm(p: Vec2) -> f32 {
    noise(p) * 0.5 + noise(p * 2.1 + 17.0) * 0.3 + noise(p * 4.3 + 41.0) * 0.2
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Oil stains as (centre, radius), scattered with a fixed pattern.
fn stains() -> Vec<(Vec2, f32)> {
    (0..46)
        .map(|i| {
            let at = Vec2::new(hash(i, 101) - 0.5, hash(i, 211) - 0.5) * (2.0 * HALF - 4.0);
            (at, 0.35 + 1.25 * hash(i, 307).powi(2))
        })
        .collect()
}

/// sRGB colour of the slab at a world XZ position.
fn floor_color(p: Vec2, stains: &[(Vec2, f32)]) -> Vec3 {
    let yellow = Vec3::new(0.93, 0.7, 0.1);
    let black = Vec3::new(0.09, 0.09, 0.1);

    let slab = (p / 4.0).floor();
    let tone = 0.47
        + 0.05 * (hash(slab.x as i32, slab.y as i32) - 0.5)
        + 0.16 * (fbm(p * 0.45) - 0.5)
        + 0.1 * (fbm(p * 3.0) - 0.5);
    let mut color = Vec3::new(tone, tone * 1.005, tone * 1.0);

    // Painted walkways: a cross from the hub to each bay plus a loop along the walls.
    let a = p.abs();
    let square = a.max_element();
    let wear = smoothstep(0.24, 0.42, fbm(p * 1.7 + 9.0));
    let hazard = square > HUB_HALF && square < HUB_HALF + HAZARD_WIDTH;
    let outside_hub = square > HUB_HALF + HAZARD_WIDTH + 0.4;
    let across = a.min_element();
    let in_lane = outside_hub && across < 1.5 && square < 27.5;
    let lane_edge = outside_hub && (across - 1.5).abs() < 0.075 && square < 27.5;
    let loop_edge = (square - 27.5).abs() < 0.075 && across > 1.5 || (square - 30.2).abs() < 0.075;
    if in_lane || (27.5..30.2).contains(&square) {
        color = color.lerp(Vec3::new(0.36, 0.43, 0.42), 0.5 * wear);
    }
    if lane_edge || loop_edge {
        color = color.lerp(yellow, 0.92 * wear);
    }
    if hazard {
        let stripe = (p.x + p.y).rem_euclid(1.0) < 0.5;
        color = color.lerp(if stripe { yellow } else { black }, 0.55 + 0.4 * wear);
    }

    // Saw-cut expansion joints every 4 m.
    let joint = ((p / 4.0) - (p / 4.0).round()).abs().min_element() * 4.0;
    color *= 1.0 - 0.48 * (1.0 - smoothstep(0.02, 0.07, joint));

    for &(at, radius) in stains {
        let d = p.distance(at);
        if d < radius * 1.6 {
            let ragged = d + (fbm(p * 2.6 + at) - 0.5) * radius * 1.1;
            let k = 1.0 - smoothstep(radius * 0.35, radius, ragged);
            color = color.lerp(Vec3::new(0.11, 0.1, 0.09), 0.72 * k);
        }
    }
    color
}

fn floor_image() -> CpuImage {
    let stains = stains();
    let metres = 2.0 * HALF / FLOOR_TEXELS as f32;
    let mut rgba = Vec::with_capacity((FLOOR_TEXELS * FLOOR_TEXELS * 4) as usize);
    for y in 0..FLOOR_TEXELS {
        for x in 0..FLOOR_TEXELS {
            let p = (Vec2::new(x as f32, y as f32) + 0.5) * metres - HALF;
            let c = floor_color(p, &stains).clamp(Vec3::ZERO, Vec3::ONE) * 255.0;
            rgba.extend([c.x as u8, c.y as u8, c.z as u8, 255]);
        }
    }
    CpuImage {
        width: FLOOR_TEXELS,
        height: FLOOR_TEXELS,
        rgba,
        // Seen at grazing angles across the whole hall, so it needs a mip chain.
        mipmaps: true,
    }
}
