//! Pakjesavond: you are a package tumbling down an endless path, with other packages.
//!
//! Everything is a rigid body under gravity (avian3d): the path gets steeper the
//! further it goes, so you get faster. Other packages tumble down with you and get
//! knocked about. Touch a wall or a burning package and you explode.

#![allow(clippy::type_complexity, clippy::too_many_arguments)]

use avian3d::prelude::*;
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::WindowPlugin;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

const HALF_WIDTH: f32 = 9.0;
/// Length of one road tile, along its surface.
const TILE: f32 = 10.0;
/// How far each tile reaches past its neighbours, so bends leave no gaps.
const OVERLAP: f32 = 2.0;
const AHEAD: f32 = 160.0;
const BEHIND: f32 = 40.0;
/// Seconds in pieces before the next run.
const REBIRTH: f32 = 2.5;
const PLAYER_SIZE: f32 = 1.2;
/// Sideways push from steering, newtons per kilogram.
const STEER: f32 = 14.0;
/// Push down the road (W) or back up it (S), newtons per kilogram.
const PUSH: f32 = 9.0;
/// Gravity, m/s²: stronger than any push, so you have weight.
const GRAVITY: f32 = 25.0;
const TEX: u32 = 64;

/// The commit this wasm was built from, stamped by CI; "local" otherwise.
pub const COMMIT: &str = match option_env!("SINTERKLAAS_COMMIT") {
    Some(c) => c,
    None => "local",
};
/// When CI built this wasm, UTC.
pub const BUILT: &str = match option_env!("SINTERKLAAS_BUILT") {
    Some(b) => b,
    None => "local",
};

/// Metres down the road this run; the page shows it once you die.
static DISTANCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static DEAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Metres you got before you died, or -1 while you are still going.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn score() -> i32 {
    use std::sync::atomic::Ordering::Relaxed;
    if DEAD.load(Relaxed) { DISTANCE.load(Relaxed) as i32 } else { -1 }
}

/// Which build is running: `commit built`.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn build() -> String {
    format!("{COMMIT} {BUILT}")
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = Math, js_name = random)]
    fn js_random() -> f64;
    #[wasm_bindgen(js_namespace = console, js_name = log)]
    fn console_log(s: &str);
}

#[cfg(target_arch = "wasm32")]
fn seed() -> u64 {
    (js_random() * u64::MAX as f64) as u64
}

#[cfg(not(target_arch = "wasm32"))]
fn seed() -> u64 {
    0x9E37_79B9_7F4A_7C15
}

/// 「[Opus 5.5] Randomness: seeded once from the browser's Math.random, xorshift after.」
#[derive(Resource)]
struct Dice(u64);

impl Dice {
    fn new() -> Self {
        Dice(seed() | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// 「[Opus 5.5] Uniform in [0, 1).」
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, r: std::ops::Range<f32>) -> f32 {
        r.start + (r.end - r.start) * self.unit()
    }
    fn index(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
    fn vec(&mut self, r: f32) -> Vec3 {
        Vec3::new(self.range(-r..r), self.range(-r..r), self.range(-r..r))
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(start))]
pub fn run() {
    #[cfg(target_arch = "wasm32")]
    console_log(&format!("sinterklaas {COMMIT} built {BUILT}"));
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Pakjesavond".to_string(),
                canvas: Some("#scene".to_owned()),
                fit_canvas_to_parent: true,
                prevent_default_event_handling: true,
                ..default()
            }),
            ..default()
        }))
        .add_plugins(PhysicsPlugins::default())
        .insert_resource(Gravity(Vec3::NEG_Y * GRAVITY))
        .insert_resource(ClearColor(Color::srgb(0.04, 0.04, 0.1)))
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.8, 0.8, 1.0),
            brightness: 300.0,
            ..default()
        })
        .insert_resource(Game::default())
        .add_systems(Startup, setup)
        .add_systems(Update, (steer, lay_path, hits, follow_camera).chain())
        .add_systems(Update, (flames, shards, rebirth, flutter))
        .run();
}

// ---------------------------------------------------------------- components

/// Everything one run puts in the world, taken away when the next starts.
#[derive(Component)]
struct OfRun;

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Wall;

/// The road's surface: what you can jump off.
#[derive(Component)]
struct Road;

/// Upward speed a jump gives, metres per second.
const JUMP: f32 = 11.0;

#[derive(Component)]
struct Package;

#[derive(Component)]
struct Burning;

#[derive(Component)]
struct Flame {
    velocity: Vec3,
    life: f32,
}

/// A piece flying after an explosion.
#[derive(Component)]
struct Shard {
    life: f32,
}

/// One straight stretch of road: where it starts, which way is down it, how steep.
struct Segment {
    start: Vec3,
    down: Vec3,
    slope: f32,
}

impl Segment {
    fn middle(&self) -> Vec3 {
        self.start + self.down * TILE / 2.0
    }
    /// Down the road, level.
    fn ahead(&self) -> Vec3 {
        Vec3::new(self.down.x, 0.0, self.down.z).normalize_or(Vec3::NEG_Z)
    }
}

#[derive(Resource)]
struct Game {
    dead: bool,
    dead_for: f32,
    /// Where the next tile starts.
    laid_end: Vec3,
    /// Road laid so far, along its surface.
    laid: f32,
    tiles: u32,
    next_wall: f32,
    segments: Vec<Segment>,
    /// Where this run's bends fall.
    bends: f32,
}

impl Default for Game {
    fn default() -> Self {
        Game {
            dead: false,
            dead_for: 0.0,
            laid_end: Vec3::new(0.0, 0.0, 10.0),
            laid: 0.0,
            tiles: 0,
            next_wall: 120.0,
            segments: Vec::new(),
            bends: -1.0,
        }
    }
}

impl Game {
    /// The stretch of road nearest to `p`.
    fn nearest(&self, p: Vec3) -> Option<&Segment> {
        self.segments.iter().min_by(|a, b| a.middle().distance_squared(p).total_cmp(&b.middle().distance_squared(p)))
    }
}

// ---------------------------------------------------------------- packing

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Packing {
    Cardboard,
    GiftPaper,
    BubbleWrap,
    Straw,
    WoodCrate,
    Tin,
}

impl Packing {
    const ALL: [Packing; 6] = [
        Packing::Cardboard,
        Packing::GiftPaper,
        Packing::GiftPaper,
        Packing::BubbleWrap,
        Packing::Straw,
        Packing::WoodCrate,
    ];

    /// How it grips the road: (friction, bounciness).
    fn feel(self) -> (f32, f32) {
        match self {
            Packing::Cardboard => (0.8, 0.1),
            Packing::GiftPaper => (0.5, 0.15),
            Packing::BubbleWrap => (0.6, 0.6),
            Packing::Straw => (1.0, 0.05),
            Packing::WoodCrate => (0.7, 0.1),
            Packing::Tin => (0.3, 0.35),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Box,
    Drum,
}

// ---------------------------------------------------------------- patterns

/// Cheap integer hash to [0, 1), for grain and fibres.
fn hash(x: u32, y: u32, salt: u32) -> f32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ salt.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    (h ^ (h >> 16)) as f32 / u32::MAX as f32
}

fn rgba(c: Color) -> [u8; 4] {
    let s = c.to_srgba();
    [
        (s.red.clamp(0.0, 1.0) * 255.0) as u8,
        (s.green.clamp(0.0, 1.0) * 255.0) as u8,
        (s.blue.clamp(0.0, 1.0) * 255.0) as u8,
        (s.alpha.clamp(0.0, 1.0) * 255.0) as u8,
    ]
}

fn shade(c: [u8; 4], k: f32) -> [u8; 4] {
    let f = |v: u8| (v as f32 * k).clamp(0.0, 255.0) as u8;
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

fn paint(images: &mut Assets<Image>, f: impl Fn(u32, u32) -> [u8; 4]) -> Handle<Image> {
    let mut data = Vec::with_capacity((TEX * TEX * 4) as usize);
    for y in 0..TEX {
        for x in 0..TEX {
            data.extend_from_slice(&f(x, y));
        }
    }
    let mut image = Image::new(
        Extent3d { width: TEX, height: TEX, depth_or_array_layers: 1 },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::nearest();
    images.add(image)
}

/// Gift paper: one of six patterns in two colours.
fn gift_paper(images: &mut Assets<Image>, pattern: usize, bg: Color, fg: Color) -> Handle<Image> {
    let (b, f) = (rgba(bg), rgba(fg));
    paint(images, move |x, y| {
        let on = match pattern {
            // Diagonal stripes.
            0 => (x + y) / 6 % 2 == 0,
            // Polka dots.
            1 => {
                let (dx, dy) = ((x % 16) as i32 - 8, (y % 16) as i32 - 8);
                dx * dx + dy * dy < 20
            }
            // Checks.
            2 => (x / 8 + y / 8) % 2 == 0,
            // Zigzag.
            3 => {
                let tri = (x % 16).abs_diff(8);
                (y + tri) / 5 % 3 == 0
            }
            // Diamonds.
            4 => (x % 16).abs_diff(8) + (y % 16).abs_diff(8) < 6,
            // Tartan: crossing bands.
            _ => (x % 16 < 4) || (y % 16 < 4),
        };
        let mut c = if on { f } else { b };
        if pattern == 5 && (x % 16 < 4) && (y % 16 < 4) {
            c = shade(f, 0.7);
        }
        c
    })
}

fn cardboard(images: &mut Assets<Image>) -> Handle<Image> {
    let base = rgba(Color::srgb(0.62, 0.45, 0.27));
    let tape = rgba(Color::srgb(0.8, 0.68, 0.46));
    paint(images, move |x, y| {
        if (27..37).contains(&x) {
            shade(tape, 0.95 + 0.1 * hash(x, y, 2))
        } else {
            shade(base, 0.9 + 0.2 * hash(x / 3, y, 1))
        }
    })
}

fn wood(images: &mut Assets<Image>) -> Handle<Image> {
    let base = rgba(Color::srgb(0.5, 0.32, 0.16));
    paint(images, move |x, y| {
        let plank = y / 16;
        if y % 16 == 0 {
            return shade(base, 0.35);
        }
        if (x == 4 || x == 59) && y % 16 == 8 {
            return [40, 40, 45, 255];
        }
        let grain = (x as f32 * 0.35 + plank as f32 * 7.0 + (y as f32 * 0.9).sin() * 2.0).sin() * 0.12 + 0.9;
        shade(base, grain + 0.08 * hash(x, plank, 3))
    })
}

fn straw(images: &mut Assets<Image>) -> Handle<Image> {
    let base = rgba(Color::srgb(0.9, 0.78, 0.38));
    paint(images, move |x, y| {
        // Short strands: a hash per 6-pixel run picks light or dark.
        let strand = hash(x / 6, y, 4);
        let k = if strand > 0.7 {
            0.7
        } else if strand < 0.2 {
            1.15
        } else {
            1.0
        };
        shade(base, k)
    })
}

fn bubble_wrap(images: &mut Assets<Image>) -> Handle<Image> {
    paint(images, |x, y| {
        let (dx, dy) = ((x % 10) as i32 - 5, (y % 10) as i32 - 5);
        let d = dx * dx + dy * dy;
        if d < 3 {
            [255, 255, 255, 240]
        } else if d < 14 {
            [200, 230, 255, 170]
        } else {
            [180, 215, 245, 90]
        }
    })
}

fn tin(images: &mut Assets<Image>) -> Handle<Image> {
    let red = rgba(Color::srgb(0.7, 0.1, 0.12));
    let gold = rgba(Color::srgb(0.95, 0.75, 0.25));
    paint(images, move |x, y| {
        let rim = !(6..58).contains(&y) || y == 9 || y == 54;
        let lattice = (6..58).contains(&y) && (x % 12).abs_diff(6) + ((y - 6) % 12).abs_diff(6) == 4;
        if rim || lattice { gold } else { red }
    })
}

fn bricks(images: &mut Assets<Image>) -> Handle<Image> {
    let brick = rgba(Color::srgb(0.6, 0.18, 0.12));
    paint(images, move |x, y| {
        let row = y / 8;
        let offset = if row % 2 == 0 { 0 } else { 8 };
        if y % 8 == 0 || (x + offset) % 16 == 0 {
            [200, 195, 185, 255]
        } else {
            shade(brick, 0.85 + 0.3 * hash((x + offset) / 16, row, 5))
        }
    })
}

fn road(images: &mut Assets<Image>) -> Handle<Image> {
    let stone = rgba(Color::srgb(0.32, 0.3, 0.33));
    paint(images, move |x, y| {
        // Cobbles, with a line down the middle.
        if (31..33).contains(&x) && y % 16 < 9 {
            return [235, 225, 200, 255];
        }
        let row = y / 8;
        let offset = if row % 2 == 0 { 0 } else { 4 };
        if y % 8 == 0 || (x + offset) % 8 == 0 {
            shade(stone, 0.55)
        } else {
            shade(stone, 0.85 + 0.35 * hash((x + offset) / 8, row, 7))
        }
    })
}

// ---------------------------------------------------------------- kit

#[derive(Resource)]
struct Kit {
    cube: Handle<Mesh>,
    drum: Handle<Mesh>,
    flame_mats: [Handle<StandardMaterial>; 2],
    gift: Vec<Handle<Image>>,
    cardboard: Handle<Image>,
    wood: Handle<Image>,
    straw: Handle<Image>,
    bubble: Handle<Image>,
    tin: Handle<Image>,
    road: Handle<StandardMaterial>,
    wall: Handle<StandardMaterial>,
    tile: Handle<Mesh>,
    rail: Handle<Mesh>,
    player_mat: Handle<StandardMaterial>,
    player_ribbon: Handle<StandardMaterial>,
}

/// A ribbon piece that flutters around its resting rotation.
#[derive(Component)]
struct Flutter {
    rest: Quat,
    axis: Vec3,
    amp: f32,
    speed: f32,
    phase: f32,
}

/// Bands around the package and a bow on top with two loops and two tails.
/// Children of a unit mesh, so they follow the package's own scale and tumble.
fn add_ribbon(
    parent: &mut ChildSpawnerCommands,
    kit: &Kit,
    shape: Shape,
    mat: &Handle<StandardMaterial>,
    amp: f32,
    rng: &mut Dice,
) {
    match shape {
        Shape::Box => {
            parent.spawn((
                Mesh3d(kit.cube.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_scale(Vec3::new(1.03, 1.03, 0.16)),
            ));
            parent.spawn((
                Mesh3d(kit.cube.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_scale(Vec3::new(0.16, 1.03, 1.03)),
            ));
        }
        Shape::Drum => {
            parent.spawn((
                Mesh3d(kit.drum.clone()),
                MeshMaterial3d(mat.clone()),
                Transform::from_scale(Vec3::new(1.04, 0.16, 1.04)),
            ));
        }
    }
    let phase = rng.range(0.0..std::f32::consts::TAU);
    let speed = rng.range(5.0..8.0);
    // (offset, rest rotation, scale, flutter axis, phase shift)
    let pieces = [
        (Vec3::new(-0.2, 0.62, 0.0), Quat::from_rotation_z(0.6), Vec3::new(0.4, 0.26, 0.1), Vec3::Z, 0.0),
        (Vec3::new(0.2, 0.62, 0.0), Quat::from_rotation_z(-0.6), Vec3::new(0.4, 0.26, 0.1), Vec3::Z, std::f32::consts::PI),
        (Vec3::new(-0.12, 0.52, 0.22), Quat::from_rotation_x(1.1) * Quat::from_rotation_z(0.3), Vec3::new(0.1, 0.4, 0.03), Vec3::X, 0.8),
        (Vec3::new(0.12, 0.52, 0.22), Quat::from_rotation_x(1.1) * Quat::from_rotation_z(-0.3), Vec3::new(0.1, 0.4, 0.03), Vec3::X, 2.3),
    ];
    for (offset, rest, scale, axis, shift) in pieces {
        parent.spawn((
            Flutter { rest, axis, amp, speed, phase: phase + shift },
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(mat.clone()),
            Transform { translation: offset, rotation: rest, scale },
        ));
    }
    // The knot.
    parent.spawn((
        Mesh3d(kit.cube.clone()),
        MeshMaterial3d(mat.clone()),
        Transform::from_xyz(0.0, 0.56, 0.0).with_scale(Vec3::new(0.18, 0.14, 0.18)),
    ));
}

fn flutter(time: Res<Time>, mut q: Query<(&Flutter, &mut Transform)>) {
    let t = time.elapsed_secs();
    for (f, mut tr) in &mut q {
        let wobble = (t * f.speed + f.phase).sin() + 0.4 * (t * f.speed * 2.3 + f.phase).sin();
        tr.rotation = f.rest * Quat::from_axis_angle(f.axis, f.amp * wobble);
    }
}

/// A package as a rigid body: its own packing, shape, pattern, weight and grip.
fn spawn_package(
    commands: &mut Commands,
    materials: &mut Assets<StandardMaterial>,
    kit: &Kit,
    rng: &mut Dice,
    at: Vec3,
    rotation: Quat,
) -> Entity {
    let packing = if rng.chance(0.12) { Packing::Tin } else { Packing::ALL[rng.index(Packing::ALL.len())] };
    let shape = match packing {
        Packing::Tin => Shape::Drum,
        Packing::GiftPaper if rng.chance(0.3) => Shape::Drum,
        _ => Shape::Box,
    };
    let k = rng.range(0.7..1.3);
    let dims = match shape {
        Shape::Box => Vec3::new(k * rng.range(0.6..1.5), k * rng.range(0.4..1.2), k * rng.range(0.6..1.5)),
        Shape::Drum => {
            let r = k * rng.range(0.7..1.0);
            Vec3::new(r, k * rng.range(0.5..1.2), r)
        }
    };
    let (texture, roughness, metallic, alpha_mode) = match packing {
        Packing::GiftPaper => (kit.gift[rng.index(kit.gift.len())].clone(), 0.4, 0.0, AlphaMode::Opaque),
        Packing::Cardboard => (kit.cardboard.clone(), 0.95, 0.0, AlphaMode::Opaque),
        Packing::WoodCrate => (kit.wood.clone(), 0.8, 0.0, AlphaMode::Opaque),
        Packing::Straw => (kit.straw.clone(), 1.0, 0.0, AlphaMode::Opaque),
        Packing::BubbleWrap => (kit.bubble.clone(), 0.05, 0.0, AlphaMode::Blend),
        Packing::Tin => (kit.tin.clone(), 0.25, 0.85, AlphaMode::Opaque),
    };
    let material = materials.add(StandardMaterial {
        base_color_texture: Some(texture),
        perceptual_roughness: roughness,
        metallic,
        alpha_mode,
        ..default()
    });
    let ribbon = materials.add(StandardMaterial {
        base_color: Color::hsl(rng.range(0.0..360.0), 0.85, 0.6),
        metallic: 0.5,
        perceptual_roughness: 0.3,
        ..default()
    });
    // Unit mesh and unit collider: the transform's scale sizes both.
    let (mesh, collider) = match shape {
        Shape::Box => (kit.cube.clone(), Collider::cuboid(1.0, 1.0, 1.0)),
        Shape::Drum => (kit.drum.clone(), Collider::cylinder(0.5, 1.0)),
    };
    let (friction, bounce) = packing.feel();
    commands
        .spawn((
            OfRun,
            Package,
            RigidBody::Dynamic,
            collider,
            Friction::new(friction),
            Restitution::new(bounce),
            // Packages lose speed to the air and the road more than you do.
            LinearDamping(0.35),
            AngularDamping(0.4),
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_translation(at).with_rotation(rotation).with_scale(dims),
        ))
        .with_children(|p| {
            // Crates and straw bales go without a bow.
            if !matches!(packing, Packing::WoodCrate | Packing::Straw) {
                add_ribbon(p, kit, shape, &ribbon, 0.3, rng);
            }
        })
        .id()
}

fn spawn_player(commands: &mut Commands, kit: &Kit, rng: &mut Dice) {
    commands
        .spawn((
            OfRun,
            Player,
            RigidBody::Dynamic,
            Collider::cuboid(1.0, 1.0, 1.0),
            Friction::new(0.35),
            Restitution::new(0.0),
            // Eight times as dense as the packages: you plough through them.
            ColliderDensity(8.0),
            // At 50 m/s you move further per step than a rail is thick: sweep
            // the path between steps so you cannot pass through one.
            SweptCcd::default(),
            LinearDamping(0.02),
            AngularDamping(0.1),
            ConstantForce::default(),
            CollidingEntities::default(),
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.player_mat.clone()),
            Transform::from_xyz(0.0, PLAYER_SIZE, 4.0).with_scale(Vec3::splat(PLAYER_SIZE)),
        ))
        .with_children(|p| add_ribbon(p, kit, Shape::Box, &kit.player_ribbon, 0.6, rng));
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let mut rng = Dice::new();

    let mut gift = Vec::new();
    for i in 0..12 {
        let hue = rng.range(0.0..360.0);
        let bg = Color::hsl(hue, 0.7, 0.45);
        let fg = match rng.index(3) {
            0 => Color::hsl((hue + 180.0) % 360.0, 0.8, 0.6),
            1 => Color::srgb(0.98, 0.95, 0.9),
            _ => Color::srgb(0.95, 0.78, 0.3),
        };
        gift.push(gift_paper(&mut images, i % 6, bg, fg));
    }
    let player_tex = gift_paper(&mut images, 1, Color::srgb(0.75, 0.05, 0.1), Color::srgb(0.98, 0.85, 0.35));
    let road_tex = road(&mut images);
    let brick_tex = bricks(&mut images);

    let kit = Kit {
        cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        drum: meshes.add(Cylinder::new(0.5, 1.0)),
        flame_mats: [
            materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.55, 0.1),
                emissive: LinearRgba::rgb(12.0, 4.0, 0.5),
                unlit: true,
                ..default()
            }),
            materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.85, 0.2),
                emissive: LinearRgba::rgb(14.0, 9.0, 1.0),
                unlit: true,
                ..default()
            }),
        ],
        gift,
        cardboard: cardboard(&mut images),
        wood: wood(&mut images),
        straw: straw(&mut images),
        bubble: bubble_wrap(&mut images),
        tin: tin(&mut images),
        road: materials.add(StandardMaterial {
            base_color_texture: Some(road_tex),
            perceptual_roughness: 0.9,
            uv_transform: bevy::math::Affine2::from_scale(Vec2::new(3.0, 5.0)),
            ..default()
        }),
        wall: materials.add(StandardMaterial {
            base_color_texture: Some(brick_tex),
            perceptual_roughness: 0.9,
            ..default()
        }),
        // Tiles overlap a little so there is no seam to catch on.
        tile: meshes.add(Cuboid::new(HALF_WIDTH * 2.0, 0.5, TILE + OVERLAP)),
        rail: meshes.add(Cuboid::new(0.5, 1.6, TILE + OVERLAP)),
        player_mat: materials.add(StandardMaterial {
            base_color_texture: Some(player_tex),
            perceptual_roughness: 0.4,
            ..default()
        }),
        player_ribbon: materials.add(StandardMaterial {
            base_color: Color::srgb(0.95, 0.85, 0.2),
            metallic: 0.6,
            perceptual_roughness: 0.3,
            ..default()
        }),
    };

    commands.spawn((
        DirectionalLight { illuminance: 7000.0, shadow_maps_enabled: false, ..default() },
        Transform::from_xyz(6.0, 20.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((Camera3d::default(), Transform::from_xyz(0.0, 7.0, 16.0).looking_at(Vec3::new(0.0, 0.0, 0.0), Vec3::Y)));

    spawn_player(&mut commands, &kit, &mut rng);
    commands.insert_resource(kit);
    commands.insert_resource(rng);
}

// ---------------------------------------------------------------- the run

/// Left and right push you across the road; space jumps off it; gravity does the rest.
fn steer(
    keys: Res<ButtonInput<KeyCode>>,
    game: Res<Game>,
    mut player: Query<(&Transform, &mut ConstantForce, &ComputedMass, &mut LinearVelocity, &CollidingEntities), With<Player>>,
    road: Query<(), With<Road>>,
) {
    let Ok((at, mut force, mass, mut velocity, touching)) = player.single_mut() else { return };
    // Across and along the road where you are, not the world's axes: the road bends.
    let ahead = game.nearest(at.translation).map(Segment::ahead).unwrap_or(Vec3::NEG_Z);
    let right = ahead.cross(Vec3::Y);
    if keys.just_pressed(KeyCode::Space) && touching.iter().any(|&e| road.contains(e)) {
        velocity.0.y = velocity.0.y.max(0.0) + JUMP;
    }
    let mut x = 0.0;
    if keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) {
        x -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) {
        x += 1.0;
    }
    // W pushes you on down the road, S leans back against it.
    let mut z = 0.0;
    if keys.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]) {
        z += 1.0;
    }
    if keys.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]) {
        z -= 1.0;
    }
    force.0 = (right * x * STEER + ahead * z * PUSH) * mass.value();
}

/// One tile of road, its rails, the walls on it and the packages rolling down it.
fn lay_tile(commands: &mut Commands, game: &mut Game, kit: &Kit, materials: &mut Assets<StandardMaterial>, rng: &mut Dice) {
    if game.bends < 0.0 {
        game.bends = rng.range(0.0..std::f32::consts::TAU);
    }
    // The road gets steeper the further it goes, and winds left and right,
    // starting out straight.
    let t = game.tiles as f32;
    let slope = (0.2 + t * 0.004).min(0.65);
    let heading = (t / 8.0).min(1.0) * (0.55 * (t * 0.09 + game.bends).sin() + 0.35 * (t * 0.031 + game.bends * 2.0).sin());
    let rotation = Quat::from_rotation_y(heading) * Quat::from_rotation_x(-slope.atan());
    let down = rotation * Vec3::NEG_Z;
    let right = rotation * Vec3::X;
    let up = rotation * Vec3::Y;
    let start = game.laid_end;
    let at = |along: f32, x: f32, h: f32| start + down * along + right * x + up * h;

    commands.spawn((
        OfRun,
        Road,
        RigidBody::Static,
        Collider::cuboid(HALF_WIDTH * 2.0, 0.5, TILE + OVERLAP),
        Friction::new(0.6),
        Mesh3d(kit.tile.clone()),
        MeshMaterial3d(kit.road.clone()),
        Transform::from_translation(at(TILE / 2.0, 0.0, -0.25)).with_rotation(rotation),
    ));
    for side in [-1.0, 1.0] {
        commands.spawn((
            OfRun,
            Mesh3d(kit.rail.clone()),
            MeshMaterial3d(kit.wall.clone()),
            Transform::from_translation(at(TILE / 2.0, side * (HALF_WIDTH + 0.25), 0.8)).with_rotation(rotation),
        ));
        // What actually holds you in: much taller and thicker than the bricks you
        // see, reaching outward from the road's edge, so nothing gets over or through.
        commands.spawn((
            OfRun,
            RigidBody::Static,
            Collider::cuboid(4.5, 8.0, TILE + OVERLAP),
            Friction::new(0.2),
            Transform::from_translation(at(TILE / 2.0, side * (HALF_WIDTH + 2.25), 0.8)).with_rotation(rotation),
        ));
    }
    // Walls come closer together the further you get.
    while game.next_wall < game.laid + TILE {
        let along = game.next_wall - game.laid;
        // Some walls stand square across the road; others are set at an angle,
        // so you glide along them and get turned aside.
        let angled = rng.chance(0.4);
        let half = if angled { rng.range(2.0..4.0) } else { rng.range(1.2..3.2) };
        let turn = if angled { rng.range(0.6..0.95) * if rng.chance(0.5) { 1.0 } else { -1.0 } } else { 0.0 };
        let reach = half * turn.cos() + 0.4;
        let x = rng.range(-HALF_WIDTH + reach..HALF_WIDTH - reach);
        commands.spawn((
            OfRun,
            Wall,
            RigidBody::Static,
            Collider::cuboid(1.0, 1.0, 1.0),
            Friction::new(0.1),
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.wall.clone()),
            Transform::from_translation(at(along, x, 0.9))
                .with_rotation(rotation * Quat::from_rotation_y(turn))
                .with_scale(Vec3::new(half * 2.0, 1.8, 0.7)),
        ));
        game.next_wall += (45.0 - game.next_wall * 0.01).max(10.0) * rng.range(0.8..1.3);
    }
    // Packages already tumbling down; more of them burn further on.
    if game.tiles > 1 {
        for _ in 0..rng.index(3) {
            let along = rng.range(2.0..TILE - 2.0);
            let x = rng.range(-HALF_WIDTH + 1.2..HALF_WIDTH - 1.2);
            let spin = Quat::from_rotation_y(rng.range(0.0..std::f32::consts::TAU));
            let e = spawn_package(commands, materials, kit, rng, at(along, x, 1.2), rotation * spin);
            if rng.chance((0.06 + game.laid * 0.0003).min(0.35)) {
                commands.entity(e).insert(Burning).with_child((
                    PointLight { color: Color::srgb(1.0, 0.5, 0.15), intensity: 300_000.0, range: 7.0, ..default() },
                    Transform::from_xyz(0.0, 1.0, 0.0),
                ));
            }
        }
    }
    game.segments.push(Segment { start, down, slope });
    game.laid_end = at(TILE, 0.0, 0.0);
    game.laid += TILE;
    game.tiles += 1;
}

/// Lays road ahead of you; takes away what you have left behind.
fn lay_path(
    mut commands: Commands,
    mut game: ResMut<Game>,
    kit: Res<Kit>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut rng: ResMut<Dice>,
    player: Query<&Transform, With<Player>>,
    things: Query<(Entity, &Transform), (With<OfRun>, Without<Player>)>,
) {
    let Ok(me) = player.single() else { return };
    let me = me.translation;
    while game.laid_end.distance(me) < AHEAD {
        lay_tile(&mut commands, &mut game, &kit, &mut materials, &mut rng);
    }
    let ahead = game.nearest(me).map(Segment::ahead).unwrap_or(Vec3::NEG_Z);
    let behind = |p: Vec3| (p - me).dot(ahead) < -BEHIND;
    for (e, t) in &things {
        if behind(t.translation) {
            commands.entity(e).despawn();
        }
    }
    game.segments.retain(|seg| !behind(seg.start + seg.down * TILE));
}

/// Speed into a wall's face, metres per second, that breaks you.
const SMASH: f32 = 8.0;

/// Other packages you just bump into. Hitting a wall's face hard, touching a burning
/// package, or falling off the road, and you explode. Scraping along a wall is fine.
fn hits(
    mut commands: Commands,
    mut game: ResMut<Game>,
    kit: Res<Kit>,
    mut rng: ResMut<Dice>,
    player: Query<(Entity, &Transform, &LinearVelocity, &CollidingEntities), With<Player>>,
    walls: Query<&Transform, (With<Wall>, Without<Player>)>,
    burning: Query<(), With<Burning>>,
    // Your velocity the frame before: by the time a contact shows up here, the
    // solver has already stopped you.
    mut before: Local<Vec3>,
    time: Res<Time>,
    mut travelled: Local<f32>,
) {
    let Ok((me, at, velocity, touching)) = player.single() else { return };
    // Only progress down the road counts.
    let ahead = game.nearest(at.translation).map(Segment::ahead).unwrap_or(Vec3::NEG_Z);
    *travelled += velocity.0.dot(ahead).max(0.0) * time.delta_secs();
    DISTANCE.store(*travelled as u32, std::sync::atomic::Ordering::Relaxed);
    let fell = game
        .nearest(at.translation)
        .is_some_and(|seg| at.translation.y < seg.start.y - seg.slope * TILE - 6.0);
    let smashed = touching.iter().any(|&e| {
        walls.get(e).is_ok_and(|wall| {
            // The face that looks back up the road.
            let face = wall.rotation * Vec3::Z;
            -before.dot(face) > SMASH
        })
    });
    let burnt = touching.iter().any(|&e| burning.contains(e));
    let impact = *before;
    *before = velocity.0;
    if !(fell || smashed || burnt) {
        return;
    }
    let cause = if fell { "fell" } else if smashed { "smashed" } else { "burnt" };
    let road = game.nearest(at.translation).map(|s| s.start).unwrap_or_default();
    let line = format!(
        "died {cause} after {:.0} m at {:.1?} speed {:.1} (frame before {:.1?}) nearest road start {:.1?}",
        *travelled,
        at.translation,
        velocity.0.length(),
        impact,
        road
    );
    #[cfg(target_arch = "wasm32")]
    console_log(&line);
    #[cfg(not(target_arch = "wasm32"))]
    info!("{line}");
    *before = Vec3::ZERO;
    *travelled = 0.0;
    DEAD.store(true, std::sync::atomic::Ordering::Relaxed);
    game.dead = true;
    game.dead_for = 0.0;
    commands.entity(me).despawn();
    let v = velocity.0;
    for _ in 0..16 {
        let size = rng.range(0.2..0.45);
        commands.spawn((
            OfRun,
            Shard { life: REBIRTH + rng.range(0.0..1.0) },
            RigidBody::Dynamic,
            Collider::cuboid(1.0, 1.0, 1.0),
            Restitution::new(0.4),
            LinearVelocity(v * 0.6 + rng.vec(7.0) + Vec3::Y * rng.range(4.0..9.0)),
            AngularVelocity(rng.vec(12.0)),
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.player_mat.clone()),
            Transform::from_translation(at.translation + rng.vec(0.4)).with_scale(Vec3::splat(size)),
        ));
    }
}

/// Behind you and above, looking down the road, pulled back as you speed up.
fn follow_camera(
    time: Res<Time>,
    game: Res<Game>,
    player: Query<(&Transform, &LinearVelocity), (With<Player>, Without<Camera3d>)>,
    mut cam: Query<&mut Transform, With<Camera3d>>,
    mut focus: Local<Vec3>,
    mut facing: Local<Vec3>,
) {
    let Ok(mut c) = cam.single_mut() else { return };
    let k = |rate: f32| 1.0 - (-rate * time.delta_secs()).exp();
    if *facing == Vec3::ZERO {
        *facing = Vec3::NEG_Z;
    }
    if let Ok((p, v)) = player.single() {
        *focus = p.translation;
        // Turn with the road, gently.
        let ahead = game.nearest(p.translation).map(Segment::ahead).unwrap_or(Vec3::NEG_Z);
        *facing = facing.lerp(ahead, k(2.5)).normalize_or(Vec3::NEG_Z);
        let speed = v.0.length();
        let target = p.translation - *facing * (10.0 + speed * 0.12) + Vec3::Y * (5.0 + speed * 0.05);
        c.translation = c.translation.lerp(target, k(5.0));
    }
    let look = *focus + *facing * 10.0 - Vec3::Y * 2.0;
    c.look_at(look, Vec3::Y);
}

/// Burning packages throw up flames.
fn flames(
    mut commands: Commands,
    time: Res<Time>,
    kit: Res<Kit>,
    mut rng: ResMut<Dice>,
    burning: Query<&Transform, With<Burning>>,
    mut q: Query<(Entity, &mut Flame, &mut Transform), Without<Burning>>,
) {
    let dt = time.delta_secs();
    for t in &burning {
        if rng.chance(18.0 * dt) {
            let spot = t.translation + Vec3::new(rng.range(-0.4..0.4) * t.scale.x, t.scale.y * 0.5, rng.range(-0.4..0.4) * t.scale.z);
            commands.spawn((
                OfRun,
                Flame {
                    velocity: Vec3::new(rng.range(-0.4..0.4), rng.range(1.5..3.0), rng.range(-0.4..0.4)),
                    life: rng.range(0.3..0.7),
                },
                Mesh3d(kit.cube.clone()),
                MeshMaterial3d(kit.flame_mats[rng.index(2)].clone()),
                Transform::from_translation(spot).with_scale(Vec3::splat(rng.range(0.15..0.35))),
            ));
        }
    }
    for (e, mut f, mut t) in &mut q {
        f.life -= dt;
        t.translation += f.velocity * dt;
        t.scale *= 1.0 - 1.5 * dt;
        t.rotate_y(5.0 * dt);
        if f.life <= 0.0 {
            commands.entity(e).despawn();
        }
    }
}

fn shards(time: Res<Time>, mut commands: Commands, mut q: Query<(Entity, &mut Shard)>) {
    for (e, mut s) in &mut q {
        s.life -= time.delta_secs();
        if s.life <= 0.0 {
            commands.entity(e).despawn();
        }
    }
}

/// After a moment in pieces, a new run, from the top.
fn rebirth(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut commands: Commands,
    mut game: ResMut<Game>,
    kit: Res<Kit>,
    mut rng: ResMut<Dice>,
    of_run: Query<Entity, With<OfRun>>,
) {
    if !game.dead {
        return;
    }
    game.dead_for += time.delta_secs();
    if game.dead_for < REBIRTH && !keys.just_pressed(KeyCode::KeyR) {
        return;
    }
    *game = Game::default();
    DEAD.store(false, std::sync::atomic::Ordering::Relaxed);
    for e in &of_run {
        commands.entity(e).despawn();
    }
    spawn_player(&mut commands, &kit, &mut rng);
}
