//! Pakjesavond: you are a package on a plane full of packages.
//! Packages are wrapped in different packing materials; some burn better than others.
//! Bump into packages to bundle them for Sinterklaas. Don't burn.

use std::sync::Mutex;

use bevy::prelude::*;
use bevy::window::WindowPlugin;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

const FIELD: f32 = 28.0; // half-size of the plane
const PACKAGE_COUNT: usize = 40;
const PLAYER_SPEED: f32 = 9.0;
const SPREAD_RADIUS: f32 = 2.6;

/// What the page shows above the scene; the page reads it through `status`.
static STATUS: Mutex<String> = Mutex::new(String::new());

/// The score, heat and help line, for the page to draw.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn status() -> String {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = Math, js_name = random)]
    fn js_random() -> f64;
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

#[cfg_attr(target_arch = "wasm32", wasm_bindgen(start))]
pub fn run() {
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
        .insert_resource(ClearColor(Color::srgb(0.05, 0.05, 0.12)))
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.8, 0.8, 1.0),
            brightness: 250.0,
            ..default()
        })
        .insert_resource(Game::default())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                move_player,
                follow_camera,
                ignite_randomly,
                spread_fire,
                burn,
                flames,
                collect,
                respawn_packages,
                hud,
                restart,
                flutter,
            ),
        )
        .run();
}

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
        Packing::BubbleWrap,
        Packing::Straw,
        Packing::WoodCrate,
        Packing::Tin,
    ];

    /// Chance per second of catching fire when a burning package is near.
    fn flammability(self) -> f32 {
        match self {
            Packing::Straw => 2.5,
            Packing::GiftPaper => 1.6,
            Packing::Cardboard => 1.0,
            Packing::BubbleWrap => 0.7,
            Packing::WoodCrate => 0.35,
            Packing::Tin => 0.0,
        }
    }

    /// Seconds a package burns before it is ash.
    fn burn_time(self) -> f32 {
        match self {
            Packing::Straw => 3.0,
            Packing::GiftPaper => 4.0,
            Packing::Cardboard => 6.0,
            Packing::BubbleWrap => 5.0,
            Packing::WoodCrate => 12.0,
            Packing::Tin => 0.0,
        }
    }

    fn points(self) -> u32 {
        match self {
            Packing::Tin => 5,
            Packing::WoodCrate => 3,
            Packing::GiftPaper => 2,
            _ => 1,
        }
    }

    fn material(self, rng: &mut Dice) -> StandardMaterial {
        match self {
            Packing::Cardboard => StandardMaterial {
                base_color: Color::srgb(0.62, 0.45, 0.27),
                perceptual_roughness: 0.95,
                ..default()
            },
            Packing::GiftPaper => StandardMaterial {
                base_color: Color::hsl(rng.range(0.0..360.0), 0.75, 0.5),
                perceptual_roughness: 0.4,
                ..default()
            },
            Packing::BubbleWrap => StandardMaterial {
                base_color: Color::srgba(0.85, 0.95, 1.0, 0.55),
                perceptual_roughness: 0.05,
                alpha_mode: AlphaMode::Blend,
                ..default()
            },
            Packing::Straw => StandardMaterial {
                base_color: Color::srgb(0.9, 0.78, 0.35),
                perceptual_roughness: 1.0,
                ..default()
            },
            Packing::WoodCrate => StandardMaterial {
                base_color: Color::srgb(0.38, 0.24, 0.12),
                perceptual_roughness: 0.8,
                ..default()
            },
            Packing::Tin => StandardMaterial {
                base_color: Color::srgb(0.75, 0.15, 0.15),
                metallic: 0.9,
                perceptual_roughness: 0.25,
                ..default()
            },
        }
    }
}

#[derive(Resource)]
struct Game {
    score: u32,
    heat: f32,
    over: bool,
    last_burnt: u32,
}

impl Default for Game {
    fn default() -> Self {
        Game { score: 0, heat: 0.0, over: false, last_burnt: 0 }
    }
}

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Package {
    packing: Packing,
    size: f32,
}

#[derive(Component)]
struct Burning {
    left: f32,
    light: Entity,
}

#[derive(Component)]
struct Flame {
    velocity: Vec3,
    life: f32,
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

/// Two bands around the box and a bow on top with two loops and two tails.
/// Children of a unit cube, so they follow the package's own scale and tumble.
fn add_ribbon(
    parent: &mut ChildSpawnerCommands,
    cube: &Handle<Mesh>,
    mat: &Handle<StandardMaterial>,
    amp: f32,
    rng: &mut Dice,
) {
    parent.spawn((
        Mesh3d(cube.clone()),
        MeshMaterial3d(mat.clone()),
        Transform::from_scale(Vec3::new(1.03, 1.03, 0.16)),
    ));
    parent.spawn((
        Mesh3d(cube.clone()),
        MeshMaterial3d(mat.clone()),
        Transform::from_scale(Vec3::new(0.16, 1.03, 1.03)),
    ));
    let phase = rng.range(0.0..std::f32::consts::TAU);
    let speed = rng.range(5.0..8.0);
    // Pieces: (offset, rest rotation, scale, flutter axis, phase shift)
    let pieces = [
        (Vec3::new(-0.2, 0.62, 0.0), Quat::from_rotation_z(0.6), Vec3::new(0.4, 0.26, 0.1), Vec3::Z, 0.0),
        (Vec3::new(0.2, 0.62, 0.0), Quat::from_rotation_z(-0.6), Vec3::new(0.4, 0.26, 0.1), Vec3::Z, std::f32::consts::PI),
        (Vec3::new(-0.12, 0.52, 0.22), Quat::from_rotation_x(1.1) * Quat::from_rotation_z(0.3), Vec3::new(0.1, 0.4, 0.03), Vec3::X, 0.8),
        (Vec3::new(0.12, 0.52, 0.22), Quat::from_rotation_x(1.1) * Quat::from_rotation_z(-0.3), Vec3::new(0.1, 0.4, 0.03), Vec3::X, 2.3),
    ];
    for (offset, rest, scale, axis, shift) in pieces {
        parent.spawn((
            Flutter { rest, axis, amp, speed, phase: phase + shift },
            Mesh3d(cube.clone()),
            MeshMaterial3d(mat.clone()),
            Transform { translation: offset, rotation: rest, scale },
        ));
    }
    // The knot.
    parent.spawn((
        Mesh3d(cube.clone()),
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

#[derive(Resource)]
struct Assets3d {
    cube: Handle<Mesh>,
    flame_mats: [Handle<StandardMaterial>; 2],
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let cube = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let flame_mats = [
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
    ];

    // The plane: a big wooden living-room floor.
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(FIELD * 2.0, FIELD * 2.0))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.32, 0.2, 0.12),
            perceptual_roughness: 0.7,
            ..default()
        })),
    ));

    commands.spawn((
        DirectionalLight { illuminance: 6000.0, shadow_maps_enabled: false, ..default() },
        Transform::from_xyz(8.0, 20.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(0.0, 14.0, 16.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    let mut rng = Dice::new();

    // You: a gift-wrapped package with a ribbon.
    let ribbon = materials.add(StandardMaterial {
        base_color: Color::srgb(0.95, 0.85, 0.2),
        metallic: 0.6,
        perceptual_roughness: 0.3,
        ..default()
    });
    commands
        .spawn((
            Player,
            Mesh3d(cube.clone()),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.8, 0.05, 0.1),
                perceptual_roughness: 0.4,
                ..default()
            })),
            Transform::from_xyz(0.0, 0.6, 0.0).with_scale(Vec3::splat(1.2)),
        ))
        .with_children(|p| add_ribbon(p, &cube, &ribbon, 0.6, &mut rng));

    for _ in 0..PACKAGE_COUNT {
        spawn_package(&mut commands, &mut materials, &cube, &mut rng);
    }

    commands.insert_resource(Assets3d { cube, flame_mats });
    commands.insert_resource(rng);
}

fn spawn_package(
    commands: &mut Commands,
    materials: &mut Assets<StandardMaterial>,
    cube: &Handle<Mesh>,
    rng: &mut Dice,
) {
    let packing = Packing::ALL[rng.index(Packing::ALL.len())];
    let size = rng.range(0.6..1.6);
    let mut pos;
    loop {
        pos = Vec3::new(
            rng.range(-FIELD + 2.0..FIELD - 2.0),
            size / 2.0,
            rng.range(-FIELD + 2.0..FIELD - 2.0),
        );
        if pos.xz().length() > 4.0 {
            break;
        }
    }
    let ribbon = materials.add(StandardMaterial {
        base_color: Color::hsl(rng.range(0.0..360.0), 0.85, 0.6),
        metallic: 0.5,
        perceptual_roughness: 0.3,
        ..default()
    });
    commands
        .spawn((
            Package { packing, size },
            Mesh3d(cube.clone()),
            MeshMaterial3d(materials.add(packing.material(rng))),
            Transform::from_translation(pos)
                .with_rotation(Quat::from_rotation_y(rng.range(0.0..std::f32::consts::TAU)))
                .with_scale(Vec3::new(size, size * rng.range(0.7..1.2), size)),
        ))
        .with_children(|p| add_ribbon(p, cube, &ribbon, 0.3, rng));
}

fn move_player(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    game: Res<Game>,
    mut player: Query<&mut Transform, With<Player>>,
) {
    if game.over {
        return;
    }
    let Ok(mut t) = player.single_mut() else { return };
    let mut dir = Vec3::ZERO;
    if keys.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]) {
        dir.z -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]) {
        dir.z += 1.0;
    }
    if keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) {
        dir.x -= 1.0;
    }
    if keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) {
        dir.x += 1.0;
    }
    if dir != Vec3::ZERO {
        let dir = dir.normalize();
        t.translation += dir * PLAYER_SPEED * time.delta_secs();
        t.translation.x = t.translation.x.clamp(-FIELD + 0.6, FIELD - 0.6);
        t.translation.z = t.translation.z.clamp(-FIELD + 0.6, FIELD - 0.6);
        // A package tumbles as it moves.
        let axis = Vec3::Y.cross(dir);
        t.rotate(Quat::from_axis_angle(axis, 4.0 * time.delta_secs()));
    }
}

fn follow_camera(
    time: Res<Time>,
    player: Query<&Transform, (With<Player>, Without<Camera3d>)>,
    mut cam: Query<&mut Transform, With<Camera3d>>,
) {
    let (Ok(p), Ok(mut c)) = (player.single(), cam.single_mut()) else { return };
    let target = p.translation + Vec3::new(0.0, 12.0, 13.0);
    let k = 1.0 - (-4.0 * time.delta_secs()).exp();
    c.translation = c.translation.lerp(target, k);
    c.look_at(p.translation, Vec3::Y);
}

fn set_on_fire(
    commands: &mut Commands,
    e: Entity,
    packing: Packing,
    materials: &mut Assets<StandardMaterial>,
    mat: &MeshMaterial3d<StandardMaterial>,
) {
    let light = commands
        .spawn((
            PointLight {
                color: Color::srgb(1.0, 0.5, 0.15),
                intensity: 400_000.0,
                range: 8.0,
                ..default()
            },
            Transform::from_xyz(0.0, 1.0, 0.0),
        ))
        .id();
    commands.entity(e).add_child(light);
    commands.entity(e).insert(Burning { left: packing.burn_time(), light });
    if let Some(mut m) = materials.get_mut(&mat.0) {
        m.emissive = LinearRgba::rgb(2.0, 0.6, 0.1);
    }
}

fn ignite_randomly(
    mut commands: Commands,
    time: Res<Time>,
    game: Res<Game>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    packages: Query<(Entity, &Package, &MeshMaterial3d<StandardMaterial>), Without<Burning>>,
    mut rng: ResMut<Dice>,
) {
    if game.over {
        return;
    }
    // Somewhere, a candle tips over: on average every ~4 seconds, faster as you score.
    let rate = 0.25 + game.score as f32 * 0.004;
    if !rng.chance(rate * time.delta_secs()) {
        return;
    }
    let candidates: Vec<_> = packages.iter().filter(|(_, p, _)| p.packing != Packing::Tin).collect();
    if candidates.is_empty() {
        return;
    }
    let (e, p, m) = candidates[rng.index(candidates.len())];
    set_on_fire(&mut commands, e, p.packing, &mut materials, m);
}

// A Bevy system takes its data as parameters; this one needs eight.
#[allow(clippy::too_many_arguments)]
fn spread_fire(
    mut commands: Commands,
    time: Res<Time>,
    mut game: ResMut<Game>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    burning: Query<&Transform, With<Burning>>,
    unburnt: Query<(Entity, &Transform, &Package, &MeshMaterial3d<StandardMaterial>), Without<Burning>>,
    player: Query<&Transform, With<Player>>,
    mut rng: ResMut<Dice>,
) {
    let dt = time.delta_secs();
    let fires: Vec<Vec3> = burning.iter().map(|t| t.translation).collect();
    for (e, t, p, m) in &unburnt {
        let near = fires
            .iter()
            .filter(|f| f.distance(t.translation) < SPREAD_RADIUS + p.size * 0.5)
            .count();
        if near > 0 && rng.chance(p.packing.flammability() * near as f32 * dt) {
            set_on_fire(&mut commands, e, p.packing, &mut materials, m);
        }
    }
    // You are a package too. Heat builds up near fires and cools off away from them.
    if game.over {
        return;
    }
    let Ok(pt) = player.single() else { return };
    let heat: f32 = fires
        .iter()
        .map(|f| (SPREAD_RADIUS + 0.8 - f.distance(pt.translation)).max(0.0))
        .sum();
    game.heat = (game.heat + heat * 30.0 * dt - 12.0 * dt).clamp(0.0, 100.0);
    if game.heat >= 100.0 {
        game.over = true;
    }
}

fn burn(
    mut commands: Commands,
    time: Res<Time>,
    mut game: ResMut<Game>,
    assets: Res<Assets3d>,
    mut burning: Query<(Entity, &mut Burning, &mut Transform, &Package)>,
    mut lights: Query<&mut PointLight>,
    mut rng: ResMut<Dice>,
) {
    let dt = time.delta_secs();
    for (e, mut b, mut t, p) in &mut burning {
        b.left -= dt;
        if let Ok(mut l) = lights.get_mut(b.light) {
            l.intensity = rng.range(250_000.0..600_000.0);
        }
        // Shrink into ash.
        let frac = (b.left / p.packing.burn_time()).clamp(0.05, 1.0);
        t.scale = Vec3::splat(p.size) * Vec3::new(frac.sqrt(), frac, frac.sqrt());
        t.translation.y = t.scale.y / 2.0;
        if rng.chance(14.0 * dt) {
            commands.spawn((
                Flame {
                    velocity: Vec3::new(rng.range(-0.4..0.4), rng.range(1.5..3.0), rng.range(-0.4..0.4)),
                    life: rng.range(0.4..0.9),
                },
                Mesh3d(assets.cube.clone()),
                MeshMaterial3d(assets.flame_mats[rng.index(2)].clone()),
                Transform::from_translation(
                    t.translation + Vec3::new(rng.range(-0.4..0.4), t.scale.y / 2.0, rng.range(-0.4..0.4)) * p.size,
                )
                .with_scale(Vec3::splat(rng.range(0.15..0.35))),
            ));
        }
        if b.left <= 0.0 {
            commands.entity(e).despawn();
            game.last_burnt += 1;
        }
    }
}

fn flames(mut commands: Commands, time: Res<Time>, mut q: Query<(Entity, &mut Flame, &mut Transform)>) {
    let dt = time.delta_secs();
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

fn collect(
    mut commands: Commands,
    mut game: ResMut<Game>,
    player: Query<&Transform, With<Player>>,
    packages: Query<(Entity, &Transform, &Package), Without<Burning>>,
) {
    if game.over {
        return;
    }
    let Ok(pt) = player.single() else { return };
    for (e, t, p) in &packages {
        if t.translation.xz().distance(pt.translation.xz()) < 0.7 + p.size * 0.5 {
            game.score += p.packing.points();
            commands.entity(e).despawn();
        }
    }
}

fn respawn_packages(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    assets: Res<Assets3d>,
    packages: Query<(), With<Package>>,
    mut rng: ResMut<Dice>,
) {
    for _ in packages.iter().count()..PACKAGE_COUNT {
        spawn_package(&mut commands, &mut materials, &assets.cube, &mut rng);
    }
}

fn hud(game: Res<Game>) {
    let bar_len = ((game.heat / 5.0) as usize).min(20);
    let bar = format!("{}{}", "#".repeat(bar_len), ".".repeat(20 - bar_len));
    let text = if game.over {
        format!(
            "You burnt up! Sinterklaas got {} points of packages ({} others turned to ash).\nPress R to be a new package.",
            game.score, game.last_burnt
        )
    } else {
        format!(
            "Packages for Sint: {}   Ash: {}\nHeat [{}]\nWASD / arrows. Tin doesn't burn. Straw really does.",
            game.score, game.last_burnt, bar
        )
    };
    if let Ok(mut s) = STATUS.lock() {
        *s = text;
    }
}

fn restart(
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
    mut game: ResMut<Game>,
    mut player: Query<&mut Transform, With<Player>>,
    burning: Query<Entity, With<Burning>>,
) {
    if !(game.over && keys.just_pressed(KeyCode::KeyR)) {
        return;
    }
    *game = Game::default();
    if let Ok(mut t) = player.single_mut() {
        *t = Transform::from_xyz(0.0, 0.6, 0.0).with_scale(Vec3::splat(1.2));
    }
    for e in &burning {
        commands.entity(e).despawn();
    }
}
