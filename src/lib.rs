//! Pakjesavond: you are a package rolling down an endless path, with other packages.
//!
//! The path slopes down forever and you keep getting faster. Roll into a package
//! and it joins the trail behind you; every stretch of road, another one drops in.
//! The trail is your score. A wall, or a package on fire, and you explode.
//!
//! No text: the trail is the score.

#![allow(clippy::type_complexity, clippy::too_many_arguments)]

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::WindowPlugin;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// Drop per metre of path.
const SLOPE: f32 = 0.3;
const HALF_WIDTH: f32 = 6.0;
const TILE: f32 = 20.0;
/// How far ahead the path is laid, and how far behind it is taken away.
const AHEAD: f32 = 160.0;
const BEHIND: f32 = 30.0;
const START_SPEED: f32 = 12.0;
const MAX_SPEED: f32 = 50.0;
/// Metres per bonus package.
const BONUS_EVERY: f32 = 40.0;
/// Seconds in pieces before the next run.
const REBIRTH: f32 = 2.5;
const PLAYER_SIZE: f32 = 1.2;
const TEX: u32 = 64;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = Math, js_name = random)]
    fn js_random() -> f64;
    #[wasm_bindgen(js_namespace = console, js_name = log)]
    fn web_sys_log(s: &str);
}

#[cfg(target_arch = "wasm32")]
fn seed() -> u64 {
    (js_random() * u64::MAX as f64) as u64
}

#[cfg(not(target_arch = "wasm32"))]
fn seed() -> u64 {
    0x9E37_79B9_7F4A_7C15
}

/// Randomness: seeded once from the browser's Math.random, xorshift after.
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
    /// Uniform in [0, 1).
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
}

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

/// Which build is running: `commit built`.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn build() -> String {
    format!("{COMMIT} {BUILT}")
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(start))]
pub fn run() {
    #[cfg(target_arch = "wasm32")]
    web_sys_log(&format!("sinterklaas {COMMIT} built {BUILT}"));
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
        .insert_resource(ClearColor(Color::srgb(0.04, 0.04, 0.1)))
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.8, 0.8, 1.0),
            brightness: 300.0,
            ..default()
        })
        .insert_resource(Game::default())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                roll,
                lay_path,
                rollers,
                trail,
                falling,
                hits,
                bonus,
                place,
                follow_camera,
            )
                .chain(),
        )
        .add_systems(Update, (flames, shards, rebirth, flutter))
        .run();
}

// ---------------------------------------------------------------- the path

/// Down the path, in world space, per metre.
fn along() -> Vec3 {
    Vec3::new(0.0, -SLOPE, -1.0)
}

/// Up from the path's surface.
fn up() -> Vec3 {
    Vec3::new(0.0, 1.0, -SLOPE).normalize()
}

/// The path's tilt: turns +Y onto `up()`.
fn tilt() -> Quat {
    Quat::from_rotation_x(-SLOPE.atan())
}

/// `x` across the path, `s` metres down it, `h` above it.
fn world(x: f32, s: f32, h: f32) -> Vec3 {
    Vec3::X * x + along() * s + up() * h
}

/// Where a thing is on the path.
#[derive(Component, Clone, Copy)]
struct PathPos {
    x: f32,
    s: f32,
    h: f32,
}

/// How far a thing has rolled, in radians.
#[derive(Component, Default)]
struct Spin(f32);

/// Everything one run puts on the path, taken away when the next starts.
#[derive(Component)]
struct OfRun;

#[derive(Component)]
struct Wall {
    half: f32,
}

#[derive(Component)]
struct Roller {
    speed: f32,
}

#[derive(Component)]
struct InTrail;

#[derive(Component)]
struct Falling {
    v: f32,
}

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
    velocity: Vec3,
    turn: Vec3,
    life: f32,
}

#[derive(Component)]
struct Player;

#[derive(Resource)]
struct Game {
    s: f32,
    x: f32,
    speed: f32,
    dead: bool,
    dead_for: f32,
    trail: Vec<Entity>,
    next_tile: f32,
    next_wall: f32,
    next_roller: f32,
    next_bonus: f32,
}

impl Default for Game {
    fn default() -> Self {
        Game {
            s: 0.0,
            x: 0.0,
            speed: START_SPEED,
            dead: false,
            dead_for: 0.0,
            trail: Vec::new(),
            next_tile: -BEHIND,
            next_wall: 45.0,
            next_roller: 15.0,
            next_bonus: BONUS_EVERY,
        }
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Box,
    Drum,
}

#[derive(Component)]
struct Package {
    dims: Vec3,
}

impl Package {
    fn radius(&self) -> f32 {
        self.dims.x.max(self.dims.z) * 0.5
    }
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
/// Children of a unit mesh, so they follow the package's own scale and roll.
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

/// A package with its own packing, shape, pattern and ribbon, at `pos` on the path.
fn spawn_package(
    commands: &mut Commands,
    materials: &mut Assets<StandardMaterial>,
    kit: &Kit,
    rng: &mut Dice,
    x: f32,
    s: f32,
    lift: f32,
) -> (Entity, Vec3) {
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
    let mesh = match shape {
        Shape::Box => kit.cube.clone(),
        Shape::Drum => kit.drum.clone(),
    };
    let pos = PathPos { x, s, h: dims.y / 2.0 + lift };
    let e = commands
        .spawn((
            OfRun,
            Package { dims },
            pos,
            Spin(rng.range(0.0..std::f32::consts::TAU)),
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_translation(world(pos.x, pos.s, pos.h)).with_scale(dims),
        ))
        .with_children(|p| {
            // Crates and straw bales go without a bow.
            if !matches!(packing, Packing::WoodCrate | Packing::Straw) {
                add_ribbon(p, kit, shape, &ribbon, 0.3, rng);
            }
        })
        .id();
    (e, dims)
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
    let tile_len = TILE * along().length();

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
        tile: meshes.add(Cuboid::new(HALF_WIDTH * 2.0, 0.5, tile_len)),
        rail: meshes.add(Cuboid::new(0.5, 0.9, tile_len)),
        player_mat: materials.add(StandardMaterial {
            base_color_texture: Some(player_tex),
            perceptual_roughness: 0.4,
            ..default()
        }),
    };

    commands.spawn((
        DirectionalLight { illuminance: 7000.0, shadow_maps_enabled: false, ..default() },
        Transform::from_xyz(6.0, 20.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((Camera3d::default(), Transform::from_translation(world(0.0, -10.0, 6.0)).looking_at(Vec3::ZERO, Vec3::Y)));

    // You: a red and gold polka-dot package.
    let ribbon = materials.add(StandardMaterial {
        base_color: Color::srgb(0.95, 0.85, 0.2),
        metallic: 0.6,
        perceptual_roughness: 0.3,
        ..default()
    });
    commands
        .spawn((
            Player,
            PathPos { x: 0.0, s: 0.0, h: PLAYER_SIZE / 2.0 },
            Spin(0.0),
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.player_mat.clone()),
            Transform::from_scale(Vec3::splat(PLAYER_SIZE)),
            Visibility::Visible,
        ))
        .with_children(|p| add_ribbon(p, &kit, Shape::Box, &ribbon, 0.6, &mut rng));

    commands.insert_resource(kit);
    commands.insert_resource(rng);
}

// ---------------------------------------------------------------- the run

/// You roll on, faster the further you get; left and right steer.
fn roll(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut game: ResMut<Game>,
    mut player: Query<(&mut PathPos, &mut Spin), With<Player>>,
) {
    if game.dead {
        return;
    }
    let dt = time.delta_secs();
    game.speed = (START_SPEED + game.s * 0.025).min(MAX_SPEED);
    game.s += game.speed * dt;
    let mut steer = 0.0;
    if keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) {
        steer -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) {
        steer += 1.0;
    }
    let edge = HALF_WIDTH - PLAYER_SIZE / 2.0;
    game.x = (game.x + steer * (9.0 + game.speed * 0.25) * dt).clamp(-edge, edge);
    let Ok((mut pos, mut spin)) = player.single_mut() else { return };
    pos.s = game.s;
    pos.x = game.x;
    spin.0 += game.speed * dt / (PLAYER_SIZE / 2.0);
}

/// Lays road, walls and rolling packages ahead; takes them away behind.
fn lay_path(
    mut commands: Commands,
    mut game: ResMut<Game>,
    kit: Res<Kit>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut rng: ResMut<Dice>,
    things: Query<(Entity, &PathPos), (With<OfRun>, Without<InTrail>, Without<Shard>)>,
) {
    if game.dead {
        return;
    }
    let horizon = game.s + AHEAD;
    while game.next_tile < horizon {
        let mid = game.next_tile + TILE / 2.0;
        commands.spawn((
            OfRun,
            PathPos { x: 0.0, s: mid, h: -0.25 },
            Mesh3d(kit.tile.clone()),
            MeshMaterial3d(kit.road.clone()),
            Transform::default(),
        ));
        for side in [-1.0, 1.0] {
            commands.spawn((
                OfRun,
                PathPos { x: side * (HALF_WIDTH + 0.25), s: mid, h: 0.45 },
                Mesh3d(kit.rail.clone()),
                MeshMaterial3d(kit.wall.clone()),
                Transform::default(),
            ));
        }
        game.next_tile += TILE;
    }
    // Walls come closer together the further you get.
    while game.next_wall < horizon {
        let s = game.next_wall;
        let half = rng.range(1.2..3.2);
        let x = rng.range(-HALF_WIDTH + half..HALF_WIDTH - half);
        commands.spawn((
            OfRun,
            Wall { half },
            PathPos { x, s, h: 0.9 },
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.wall.clone()),
            Transform::from_scale(Vec3::new(half * 2.0, 1.8, 0.7)),
        ));
        game.next_wall += (32.0 - s * 0.012).max(7.0) * rng.range(0.7..1.3);
    }
    // Packages rolling down with you, slower than you; more of them burn further on.
    while game.next_roller < horizon {
        let s = game.next_roller;
        let x = rng.range(-HALF_WIDTH + 1.0..HALF_WIDTH - 1.0);
        let (e, _) = spawn_package(&mut commands, &mut materials, &kit, &mut rng, x, s, 0.0);
        commands.entity(e).insert(Roller { speed: START_SPEED * rng.range(0.3..0.75) + s * 0.01 });
        if rng.chance((0.08 + s * 0.0003).min(0.35)) {
            commands.entity(e).insert(Burning).with_child((
                PointLight { color: Color::srgb(1.0, 0.5, 0.15), intensity: 300_000.0, range: 7.0, ..default() },
                Transform::from_xyz(0.0, 1.0, 0.0),
            ));
        }
        game.next_roller += rng.range(4.0..11.0);
    }
    for (e, pos) in &things {
        if pos.s < game.s - BEHIND {
            commands.entity(e).despawn();
        }
    }
}

fn rollers(time: Res<Time>, mut q: Query<(&Roller, &Package, &mut PathPos, &mut Spin)>) {
    let dt = time.delta_secs();
    for (r, p, mut pos, mut spin) in &mut q {
        pos.s += r.speed * dt;
        spin.0 += r.speed * dt / (p.dims.y / 2.0).max(0.2);
    }
}

/// Your trail: each package follows the one in front of it.
fn trail(time: Res<Time>, game: Res<Game>, mut q: Query<(&Package, &mut PathPos, &mut Spin), With<InTrail>>) {
    if game.dead {
        return;
    }
    let dt = time.delta_secs();
    let (mut lead_x, mut lead_s, mut lead_r) = (game.x, game.s, PLAYER_SIZE / 2.0);
    for &e in &game.trail {
        let Ok((p, mut pos, mut spin)) = q.get_mut(e) else { continue };
        pos.s = lead_s - (lead_r + p.radius() + 0.3);
        pos.x += (lead_x - pos.x) * (1.0 - (-8.0 * dt).exp());
        spin.0 += game.speed * dt / (p.dims.y / 2.0).max(0.2);
        (lead_x, lead_s, lead_r) = (pos.x, pos.s, p.radius());
    }
}

fn falling(time: Res<Time>, mut commands: Commands, mut q: Query<(Entity, &Package, &mut PathPos, &mut Falling)>) {
    let dt = time.delta_secs();
    for (e, p, mut pos, mut f) in &mut q {
        f.v -= 30.0 * dt;
        pos.h += f.v * dt;
        let rest = p.dims.y / 2.0;
        if pos.h <= rest {
            pos.h = rest;
            commands.entity(e).remove::<Falling>();
        }
    }
}

/// Roll into a package and it joins your trail. Roll into a wall or a fire and you explode.
fn hits(
    mut commands: Commands,
    mut game: ResMut<Game>,
    kit: Res<Kit>,
    mut rng: ResMut<Dice>,
    mut player: Query<(&PathPos, &mut Visibility), With<Player>>,
    walls: Query<(&PathPos, &Wall)>,
    rollers: Query<(Entity, &PathPos, &Package, Has<Burning>), With<Roller>>,
    trail: Query<(&PathPos, &Transform), With<InTrail>>,
) {
    if game.dead {
        return;
    }
    let Ok((me, mut visibility)) = player.single_mut() else { return };
    let r = PLAYER_SIZE / 2.0;
    let mut explode = walls
        .iter()
        .any(|(w, wall)| (w.s - me.s).abs() < r + 0.35 && (w.x - me.x).abs() < r + wall.half);
    for (e, pos, p, burning) in &rollers {
        if (pos.s - me.s).abs() < r + p.radius() && (pos.x - me.x).abs() < r + p.radius() {
            if burning {
                explode = true;
            } else {
                commands.entity(e).remove::<Roller>().insert(InTrail);
                game.trail.push(e);
            }
        }
    }
    if !explode {
        return;
    }
    game.dead = true;
    game.dead_for = 0.0;
    *visibility = Visibility::Hidden;
    let at = world(me.x, me.s, me.h);
    let forward = along().normalize() * game.speed * 0.5;
    for _ in 0..14 {
        let v = Vec3::new(rng.range(-6.0..6.0), rng.range(4.0..12.0), rng.range(-6.0..6.0)) + forward;
        commands.spawn((
            OfRun,
            Shard { velocity: v, turn: Vec3::new(rng.range(-9.0..9.0), rng.range(-9.0..9.0), 0.0), life: REBIRTH },
            Mesh3d(kit.cube.clone()),
            MeshMaterial3d(kit.player_mat.clone()),
            Transform::from_translation(at).with_scale(Vec3::splat(rng.range(0.2..0.45))),
        ));
    }
    // The trail bursts apart with you.
    for e in std::mem::take(&mut game.trail) {
        let Ok((pos, _)) = trail.get(e) else { continue };
        let away = Vec3::new(pos.x - me.x, 0.0, 0.0).normalize_or_zero() * 6.0;
        let v = away + Vec3::new(rng.range(-4.0..4.0), rng.range(6.0..14.0), rng.range(-4.0..4.0)) + forward;
        commands.entity(e).remove::<(InTrail, PathPos)>().insert(Shard {
            velocity: v,
            turn: Vec3::new(rng.range(-6.0..6.0), rng.range(-6.0..6.0), rng.range(-6.0..6.0)),
            life: REBIRTH,
        });
    }
}

/// Every stretch of road, another package drops in at the end of your trail.
fn bonus(
    mut commands: Commands,
    mut game: ResMut<Game>,
    kit: Res<Kit>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut rng: ResMut<Dice>,
) {
    if game.dead || game.s < game.next_bonus {
        return;
    }
    game.next_bonus += BONUS_EVERY;
    let (x, s) = (game.x, game.s - 2.0 - game.trail.len() as f32 * 1.4);
    let (e, _) = spawn_package(&mut commands, &mut materials, &kit, &mut rng, x, s, 9.0);
    commands.entity(e).insert((InTrail, Falling { v: 0.0 }));
    game.trail.push(e);
}

/// Puts everything on the path where its path position says, rolled by its spin.
fn place(mut q: Query<(&PathPos, &mut Transform, Option<&Spin>)>) {
    let t = tilt();
    for (pos, mut tr, spin) in &mut q {
        tr.translation = world(pos.x, pos.s, pos.h);
        tr.rotation = match spin {
            Some(spin) => t * Quat::from_rotation_x(-spin.0),
            None => t,
        };
    }
}

fn follow_camera(time: Res<Time>, game: Res<Game>, mut cam: Query<&mut Transform, With<Camera3d>>) {
    let Ok(mut c) = cam.single_mut() else { return };
    // Pulls back a little as you speed up.
    let back = 9.0 + game.speed * 0.08;
    let target = world(game.x * 0.6, game.s - back, 5.0 + game.speed * 0.04);
    let k = 1.0 - (-5.0 * time.delta_secs()).exp();
    c.translation = c.translation.lerp(target, k);
    c.look_at(world(game.x * 0.8, game.s + 10.0, 0.0), Vec3::Y);
}

/// Burning packages throw up flames.
fn flames(
    mut commands: Commands,
    time: Res<Time>,
    kit: Res<Kit>,
    mut rng: ResMut<Dice>,
    burning: Query<(&Transform, &Package), With<Burning>>,
    mut q: Query<(Entity, &mut Flame, &mut Transform), Without<Burning>>,
) {
    let dt = time.delta_secs();
    for (t, p) in &burning {
        if rng.chance(18.0 * dt) {
            let spot = t.translation + Vec3::new(rng.range(-0.4..0.4) * p.dims.x, p.dims.y * 0.5, rng.range(-0.4..0.4) * p.dims.z);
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

fn shards(time: Res<Time>, mut commands: Commands, mut q: Query<(Entity, &mut Shard, &mut Transform)>) {
    let dt = time.delta_secs();
    for (e, mut s, mut t) in &mut q {
        s.velocity.y -= 25.0 * dt;
        t.translation += s.velocity * dt;
        t.rotate(Quat::from_euler(EulerRot::XYZ, s.turn.x * dt, s.turn.y * dt, s.turn.z * dt));
        s.life -= dt;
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
    mut player: Query<(&mut PathPos, &mut Spin, &mut Visibility), With<Player>>,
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
    for e in &of_run {
        commands.entity(e).despawn();
    }
    if let Ok((mut pos, mut spin, mut visibility)) = player.single_mut() {
        *pos = PathPos { x: 0.0, s: 0.0, h: PLAYER_SIZE / 2.0 };
        spin.0 = 0.0;
        *visibility = Visibility::Visible;
    }
}
