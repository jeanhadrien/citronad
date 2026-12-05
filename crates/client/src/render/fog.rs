//! Fog of war (`docs/to_handle/fog.md`): cone, proximity, glow, sparks, ghosts and
//! the frozen vision of the dead.
//!
//! When the server announces `FogRules` (and this is no tutorial) the scene is
//! rebuilt around three cameras, back to front:
//!
//! * mask camera (order -2, layer [`MASK_LAYER`]): draws the visible area
//!   white on black into a half-resolution texture, from one mesh rebuilt each
//!   frame;
//! * scene camera (order -1, layer 0): the whole world;
//! * the main camera (order 0) moves to [`FOG_LAYER`] and stops clearing: it
//!   draws the fog quad and the walls over the scene. The terminal UI and egui
//!   cameras (`UiCamera`, orders 1 to 3) come after it.
//!
//! Switched off while the world is 3D (`FOG_IN_3D`): the scene below is never
//! built, a room with fog shows everything. The code is written for the old 2D
//! cameras and stays until fog is redone in 3D. Without `FogRules` none of this
//! exists.

use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::camera::visibility::{NoFrustumCulling, RenderLayers};
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::color::Mix;
use bevy::gizmos::config::{GizmoConfigGroup, GizmoConfigStore};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, Extent3d, TextureFormat};
use bevy::shader::ShaderRef;
use bevy::sprite_render::{AlphaMode2d, Material2d, Material2dPlugin};
use bevy::window::PrimaryWindow;
use shared::WallSegments;
use shared::physics::Segment;
use shared::visibility::{Vertex, clip_to_circle, visibility_polygon, visible_parts};
use shared::{
    Arena, ArenaSize, Contact, FogRules, Grinding, Life, Player, Pose, Profile, SimParams,
};

use super::arena::ArenaLookParams;
use super::camera::CameraParams;
use super::player::RiderLookParams;
use super::smooth::{OwnRider, RenderSet, Rendered};
use crate::theme::Theme;
use crate::tui::UiCamera;
use crate::tutorial::TutorialView;

/// Render layer of the mask camera and the shapes it draws.
const MASK_LAYER: usize = 1;
/// Render layer of what draws over the fog: the fog quad and the walls.
const FOG_LAYER: usize = 2;
/// The mask texture is this many times smaller than the window (soft edges).
const MASK_DOWNSCALE: u32 = 2;
/// Sides of the polygon that stands for a circle in the mask.
const CIRCLE_SIDES: u32 = 32;
/// 3D has no fog yet: the fog scene is never built.
const FOG_IN_3D: bool = false;
/// Distance of the fog quad in front of its camera.
const QUAD_DEPTH: f32 = 100.0;
/// How far a ghost's color is mixed toward the floor color.
const GHOST_DIM: f32 = 0.6;

/// The fog view's numbers, as a resource so the workbench can edit them. The
/// mask texture is resized and the mask mesh rebuilt every frame, so a change
/// shows at once.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct FogViewParams {
    #[reflect(@1.0..=8.0)]
    pub mask_downscale: u32,
    #[reflect(@3.0..=128.0)]
    pub circle_sides: u32,
    #[reflect(@0.0..=1.0)]
    pub ghost_dim: f32,
}

impl Default for FogViewParams {
    fn default() -> Self {
        FogViewParams {
            mask_downscale: MASK_DOWNSCALE,
            circle_sides: CIRCLE_SIDES,
            ghost_dim: GHOST_DIM,
        }
    }
}

/// Gizmo group that always shows: on layer 0 when fog is off, and on
/// [`FOG_LAYER`] above the fog when it is on (walls, ghosts, bot debug).
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct FogGizmos;

/// Marks everything [`fog_lifecycle`] spawned, to despawn it with the fog.
#[derive(Component)]
struct FogEntity;

#[derive(Component)]
struct FogQuad;

/// Debug builds: F3 shows the arena without fog.
#[derive(Resource, Default)]
struct FogDebugOff(bool);

/// The fog scene, present while fog is on.
#[derive(Resource)]
pub struct FogScene {
    mask: Handle<Image>,
    shapes: Handle<Mesh>,
    material: Handle<FogMaterial>,
    sparks: Sparks,
    ghosts: Ghosts,
    /// Eye and heading of the local rider when it last rode in this scene.
    pose: Option<(Vec2, Vec2)>,
    /// Riders the mask shows this frame.
    seen: HashSet<Entity>,
}

impl FogScene {
    /// Whether some of `rider` is drawn through the fog this frame (audio:
    /// sound follows the picture).
    pub fn sees(&self, rider: Entity) -> bool {
        self.seen.contains(&rider)
    }

    /// A scene that shows exactly `riders` (audio tests).
    #[cfg(test)]
    pub fn seeing(riders: impl IntoIterator<Item = Entity>) -> Self {
        Self {
            mask: default(),
            shapes: default(),
            material: default(),
            sparks: Sparks::default(),
            ghosts: Ghosts::default(),
            pose: None,
            seen: riders.into_iter().collect(),
        }
    }
}

/// The fog quad: opaque where the mask is black, with the dim grid drawn on it
/// (`fog.wgsl`).
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
struct FogMaterial {
    #[uniform(0)]
    floor: LinearRgba,
    #[uniform(1)]
    grid: LinearRgba,
    /// Arena half width, half height, grid step, line thickness.
    #[uniform(2)]
    arena: Vec4,
    #[texture(3)]
    #[sampler(4)]
    mask: Handle<Image>,
}

/// The shader's arena uniform: half width, half height, grid step, line
/// thickness.
fn arena_vec(size: ArenaSize, look: &ArenaLookParams) -> Vec4 {
    Vec4::new(
        size.width * 0.5,
        size.height * 0.5,
        look.grid_step,
        look.grid_thickness,
    )
}

impl Material2d for FogMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://citronad_client/render/fog.wgsl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }
}

pub fn add_fog(app: &mut App) {
    embedded_asset!(app, "fog.wgsl");
    app.add_plugins(Material2dPlugin::<FogMaterial>::default());
    app.init_gizmo_group::<FogGizmos>();
    app.world_mut()
        .resource_mut::<GizmoConfigStore>()
        .config_mut::<FogGizmos>()
        .0
        .render_layers = RenderLayers::from_layers(&[0, FOG_LAYER]);
    app.init_resource::<FogDebugOff>();
    app.init_resource::<FogViewParams>();
    #[cfg(debug_assertions)]
    app.add_systems(Update, toggle_debug_off);
    app.add_systems(
        Update,
        (fog_lifecycle, update_fog).chain().in_set(RenderSet::Draw),
    );
}

#[cfg(debug_assertions)]
fn toggle_debug_off(keys: Res<ButtonInput<KeyCode>>, mut off: ResMut<FogDebugOff>) {
    if keys.just_pressed(KeyCode::F3)
        && !keys.pressed(KeyCode::ShiftLeft)
        && !keys.pressed(KeyCode::ShiftRight)
    {
        off.0 = !off.0;
    }
}

/// Build the fog scene when fog turns on, tear it down when it turns off.
fn fog_lifecycle(
    mut commands: Commands,
    rules: Query<(), With<FogRules>>,
    arena: Query<&ArenaSize, With<Arena>>,
    tutorial: TutorialView,
    off: Res<FogDebugOff>,
    view: Res<FogViewParams>,
    look: Res<ArenaLookParams>,
    scene: Option<Res<FogScene>>,
    mut main: Query<
        (Entity, &mut Camera, &Projection, &Transform),
        (With<Camera3d>, Without<FogEntity>, Without<UiCamera>),
    >,
    fog: Query<Entity, With<FogEntity>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut colors: ResMut<Assets<ColorMaterial>>,
    mut materials: ResMut<Assets<FogMaterial>>,
) {
    // shortcut: no fog in 3D, so the scene is never built; revisit with fog in 3D.
    if !FOG_IN_3D {
        return;
    }
    let want = !rules.is_empty() && !tutorial.active() && !off.0;
    let Ok((cam, mut camera, projection, transform)) = main.single_mut() else {
        return;
    };
    if !want {
        if scene.is_some() {
            for entity in &fog {
                commands.entity(entity).despawn();
            }
            commands.remove_resource::<FogScene>();
            commands.entity(cam).remove::<RenderLayers>();
            camera.clear_color = ClearColorConfig::Default;
        }
        return;
    }
    if scene.is_some() {
        return;
    }

    let mask = images.add(Image::new_target_texture(
        2,
        2,
        TextureFormat::Rgba8Unorm,
        None,
    ));
    let material = materials.add(FogMaterial {
        floor: LinearRgba::BLACK,
        grid: LinearRgba::BLACK,
        arena: arena_vec(arena.single().copied().unwrap_or_default(), &look),
        mask: mask.clone(),
    });
    let mut initial = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    let mut first = Mask::new(view.circle_sides);
    first.circle(Vec2::ZERO, 1.0);
    first.apply(&mut initial);
    let shapes = meshes.add(initial);

    // The main camera keeps the top of the world stack; the world moves to a
    // camera below it.
    camera.clear_color = ClearColorConfig::None;
    commands.entity(cam).insert(RenderLayers::layer(FOG_LAYER));
    commands.entity(cam).with_child((
        FogEntity,
        FogQuad,
        Mesh2d(meshes.add(Rectangle::default())),
        MeshMaterial2d(material.clone()),
        Transform::from_xyz(0.0, 0.0, -QUAD_DEPTH),
        RenderLayers::layer(FOG_LAYER),
    ));
    commands.spawn((
        FogEntity,
        Camera2d,
        Camera {
            order: -1,
            ..default()
        },
        projection.clone(),
        *transform,
    ));
    commands.spawn((
        FogEntity,
        Camera2d,
        Camera {
            order: -2,
            clear_color: ClearColorConfig::Custom(Color::BLACK),
            ..default()
        },
        RenderTarget::Image(mask.clone().into()),
        Msaa::Off,
        projection.clone(),
        *transform,
        RenderLayers::layer(MASK_LAYER),
    ));
    commands.spawn((
        FogEntity,
        Mesh2d(shapes.clone()),
        MeshMaterial2d(colors.add(ColorMaterial::default())),
        RenderLayers::layer(MASK_LAYER),
        // The mesh is rebuilt every frame and its bounds are not.
        NoFrustumCulling,
    ));
    commands.insert_resource(FogScene {
        mask,
        shapes,
        material,
        sparks: Sparks::default(),
        ghosts: Ghosts::default(),
        pose: None,
        seen: HashSet::default(),
    });
}

/// Each frame: size the mask and the quad to the window, rebuild the visible
/// area from the local rider's pose and every trail drawn.
fn update_fog(
    time: Res<Time>,
    theme: Res<Theme>,
    view: Res<FogViewParams>,
    // A tuple: the system is at Bevy's 16-parameter limit.
    (look, rider_look): (Res<ArenaLookParams>, Res<RiderLookParams>),
    camera: Res<CameraParams>,
    window: Query<&Window, With<PrimaryWindow>>,
    rules: Query<&FogRules>,
    own: Query<(Entity, &Rendered, &Pose, &Life), (With<Player>, With<OwnRider>)>,
    riders: Query<(Entity, &Rendered, &Grinding, &Life, &Profile), With<Player>>,
    arena: Query<(&WallSegments, &ArenaSize, &SimParams), With<Arena>>,
    mut ghosts: Gizmos<FogGizmos>,
    mut quad: Query<&mut Transform, With<FogQuad>>,
    scene: Option<ResMut<FogScene>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<FogMaterial>>,
) {
    let (Some(mut scene), Ok(window), Ok(rules), Ok(mut quad_at)) =
        (scene, window.single(), rules.single(), quad.single_mut())
    else {
        return;
    };

    let size = Extent3d {
        width: (window.physical_width() / view.mask_downscale.max(1)).max(1),
        height: (window.physical_height() / view.mask_downscale.max(1)).max(1),
        depth_or_array_layers: 1,
    };
    if images
        .get(&scene.mask)
        .is_some_and(|image| image.texture_descriptor.size != size)
        && let Some(mut image) = images.get_mut(&scene.mask)
    {
        image.resize(size);
        // The material's bind group still holds the old texture: re-prepare it.
        let _ = materials.get_mut(&scene.material);
    }
    let aspect = window.width() / window.height().max(1.0);
    let scale = Vec3::new(camera.view_height * aspect, camera.view_height, 1.0);
    if quad_at.scale != scale {
        quad_at.scale = scale;
    }

    // The shader's grid is the arena's: it follows the room's size (a new
    // size replicates between rounds) and the workbench too.
    let (size, sim) = arena
        .single()
        .map_or((ArenaSize::default(), SimParams::DEFAULT), |(_, s, p)| {
            (*s, *p)
        });
    let arena_now = arena_vec(size, &look);
    let arena_moved = materials
        .get(&scene.material)
        .is_some_and(|material| material.arena != arena_now);
    if (theme.is_changed() || look.is_changed() || scene.is_added() || arena_moved)
        && let Some(mut material) = materials.get_mut(&scene.material)
    {
        material.floor = theme.background.bevy().to_linear();
        material.grid = theme.grid.bevy().to_linear();
        material.arena = arena_now;
    }

    // The dead and the waiting keep the last pose they rode with.
    let own = own.single().ok();
    let live = own.filter(|o| o.3.alive && o.1.is_finite());
    if let Some((_, rendered, pose, _)) = live {
        scene.pose = Some((rendered.head, rendered.heading(pose.heading)));
    }
    let pose = scene.pose;

    let mut segments: Vec<Segment> = Vec::new();
    // Per trail leg: ghost key and color; `None` for the own trail.
    let mut legs: Vec<Option<(GhostKey, Color)>> = Vec::new();
    for (entity, rendered, _, _, profile) in &riders {
        if !rendered.is_finite() {
            continue;
        }
        let from = segments.len();
        segments.extend(Segment::trail_legs(&rendered.trail, entity.to_bits()));
        let mine = own.is_some_and(|o| o.0 == entity);
        legs.extend(segments[from..].iter().map(|s| {
            (!mine).then(|| {
                // shortcut: the oldest leg's start moves while the tail is cut,
                // so it never keeps a ghost; upgrade if that shows.
                let key = (entity, s.a.as_vec2().to_array().map(f32::to_bits));
                (key, Color::srgb_u32(profile.color.0))
            })
        }));
    }
    let trail_legs = segments.len();
    if let Ok((walls, ..)) = arena.single() {
        segments.extend(Segment::walls(&walls.0));
    }

    let polygon = pose.map_or_else(Vec::new, |(eye, heading)| {
        visibility_polygon(eye, heading, rules.cone_angle, rules.cone_range, &segments)
    });
    let mut mask = Mask::new(view.circle_sides);
    if let Some((eye, _)) = pose {
        mask.fan(eye, polygon.iter().map(|v| v.point));
        mask.circle(eye, rules.proximity_radius);
    }
    let mut seen = seen_spans(&polygon, trail_legs);
    // The proximity circle sees every leg part inside it, trails do not block.
    if let Some((eye, _)) = pose {
        for (leg, s) in segments[..trail_legs].iter().enumerate() {
            if let Some((a, b)) =
                clip_to_circle(s.a.as_vec2(), s.b.as_vec2(), eye, rules.proximity_radius)
            {
                merge_span(seen.entry(leg).or_insert((a, a)), a, b);
            }
        }
    }
    let glow_radius = glow_radius(rules, &sim);
    if rules.glow {
        let grow = Vec2::splat(glow_radius);
        // Your own legs are lit by the whole-trail loop below.
        for (leg, &(lo, hi)) in &seen {
            if legs[*leg].is_some() {
                mask.rect(lo - grow, hi + grow);
            }
        }
        // Your whole trail lights the map, seen or not.
        if let Some((_, rendered, _, _)) = live {
            for leg in rendered.trail.windows(2) {
                mask.rect(leg[0].min(leg[1]) - grow, leg[0].max(leg[1]) + grow);
            }
        }
    }

    let mut seen_now = HashMap::default();
    for (leg, &(lo, hi)) in &seen {
        if let Some((key, color)) = legs[*leg] {
            scene.ghosts.remember(key, lo, hi, color);
            // The glow around the seen part shows the real trail too.
            seen_now.insert(key, (lo, hi));
        }
    }
    let live_keys: HashSet<GhostKey> = legs.iter().flatten().map(|l| l.0).collect();
    scene.ghosts.forget_gone(&live_keys);
    let glow = if rules.glow { glow_radius } else { 0.0 };
    scene.ghosts.draw(
        &seen_now,
        glow,
        theme.background.bevy(),
        view.ghost_dim,
        &mut ghosts,
    );

    if rules.sparks {
        let me = own.map(|o| o.0);
        scene.sparks.step(
            time.delta_secs(),
            rules.sparks_secs,
            riders
                .iter()
                .filter(|(_, r, ..)| r.is_finite())
                .map(|(e, r, grinding, life, _)| {
                    (e, r.head, life.alive && sparks_on(grinding, me))
                }),
        );
        for (at, radius) in scene.sparks.circles(rules.sparks_radius, rules.sparks_secs) {
            mask.circle(at, radius);
        }
    }
    // A head ends its own trail, which blocks the cone: it sits on the mask's
    // edge, so the drawn body (a disk) is what must touch the mask.
    scene.seen.clear();
    scene.seen.extend(
        riders
            .iter()
            .filter(|(_, r, ..)| r.is_finite() && mask.touches(r.head, rider_look.rider_radius))
            .map(|(e, ..)| e),
    );
    if let Some(mut mesh) = meshes.get_mut(&scene.shapes) {
        mask.apply(&mut mesh);
    }
}

/// The Glow rule's radius: the room's own when it names one, else the live
/// grind range, so anyone close enough to grind a seen trail is in its glow.
fn glow_radius(rules: &FogRules, sim: &SimParams) -> f32 {
    rules.glow_radius.unwrap_or(sim.grind_range)
}

/// The seen stretch of each trail leg by leg index (`min`, `max` corners),
/// merged from the pieces of the polygon. Indices from `trail_legs` on are
/// walls, which need no glow nor ghost.
fn seen_spans(polygon: &[Vertex], trail_legs: usize) -> HashMap<usize, (Vec2, Vec2)> {
    let mut spans: HashMap<usize, (Vec2, Vec2)> = HashMap::default();
    for (leg, a, b) in visible_parts(polygon).filter(|p| p.0 < trail_legs) {
        merge_span(spans.entry(leg).or_insert((a, a)), a, b);
    }
    spans
}

/// Grow `span` (`min`, `max` corners) to cover the points `a` and `b`.
// shortcut: a hull of corners is the leg's seen stretch only because every
// leg is axis-aligned (true for every line in this game), keep it so.
fn merge_span(span: &mut (Vec2, Vec2), a: Vec2, b: Vec2) {
    span.0 = span.0.min(a).min(b);
    span.1 = span.1.max(a).max(b);
}

/// A trail leg across frames: its rider and the bits of its start corner. A
/// laid leg never moves and only the head leg grows, so its start stays put;
/// a leg dropped from the trail (death, tail cut) has no key any more.
type GhostKey = (Entity, [u32; 2]);

struct Ghost {
    lo: Vec2,
    hi: Vec2,
    color: Color,
}

/// Memory: the seen stretch of every leg of other riders, as last seen.
#[derive(Default)]
struct Ghosts(HashMap<GhostKey, Ghost>);

impl Ghosts {
    /// Grow the ghost of `key` to cover the span `lo..hi` (one hull per leg).
    fn remember(&mut self, key: GhostKey, lo: Vec2, hi: Vec2, color: Color) {
        let g = self.0.entry(key).or_insert(Ghost { lo, hi, color });
        g.lo = g.lo.min(lo);
        g.hi = g.hi.max(hi);
        g.color = color;
    }

    /// Drop the ghosts of legs that are not in the trails any more.
    fn forget_gone(&mut self, live: &HashSet<GhostKey>) {
        self.0.retain(|k, _| live.contains(k));
    }

    /// Draw each ghost dimmed toward `floor`, except where the leg is seen
    /// right now (`seen_now`, plus its `glow` margin): the real trail shows there.
    // shortcut: parts revealed only by sparks or by another leg's glow still
    // get a ghost over the real trail; upgrade (ghosts masked in the fog
    // shader) if that shows.
    fn draw(
        &self,
        seen_now: &HashMap<GhostKey, (Vec2, Vec2)>,
        glow: f32,
        floor: Color,
        dim: f32,
        gizmos: &mut Gizmos<FogGizmos>,
    ) {
        for (key, g) in &self.0 {
            let color = g.color.mix(&floor, dim);
            match seen_now.get(key) {
                Some(&(lo, hi)) => {
                    let grow = Vec2::splat(glow);
                    gizmos.line_2d(g.lo, (lo - grow).max(g.lo), color);
                    gizmos.line_2d((hi + grow).min(g.hi), g.hi, color);
                }
                None => gizmos.line_2d(g.lo, g.hi, color),
            }
        }
    }
}

/// Whether a rider's grind lights Sparks for the viewer `me`: only when it
/// grinds the viewer's trail.
fn sparks_on(grinding: &Grinding, me: Option<Entity>) -> bool {
    me.is_some_and(|me| grinding.touches(Contact::Trail(me)))
}

/// Sparks circles, kept client-side: a rider that grinds your trail reveals a
/// circle around its head; when the grind ends the circle stays where it was and
/// shrinks to nothing over the rules' `sparks_secs`.
#[derive(Default)]
struct Sparks(HashMap<Entity, (Vec2, f32)>);

impl Sparks {
    /// Advance by `dt`. `riders` yields `(rider, head, grinding)`.
    fn step(&mut self, dt: f32, secs: f32, riders: impl Iterator<Item = (Entity, Vec2, bool)>) {
        for (_, (_, left)) in self.0.iter_mut() {
            *left -= dt;
        }
        for (rider, head, grinding) in riders {
            if grinding {
                self.0.insert(rider, (head, secs));
            }
        }
        self.0.retain(|_, (_, left)| *left > 0.0);
    }

    /// `(center, radius)` of every circle to reveal.
    fn circles(&self, radius: f32, secs: f32) -> impl Iterator<Item = (Vec2, f32)> + '_ {
        self.0
            .values()
            .map(move |&(at, left)| (at, radius * (left / secs).min(1.0)))
    }
}

/// Triangles of the visible area, built on the CPU and uploaded as one mesh.
struct Mask {
    pos: Vec<[f32; 3]>,
    idx: Vec<u32>,
    /// Sides of the polygon that stands for a circle.
    sides: u32,
}

impl Mask {
    fn new(sides: u32) -> Self {
        Mask {
            pos: Vec::new(),
            idx: Vec::new(),
            sides,
        }
    }

    fn vert(&mut self, p: Vec2) -> u32 {
        self.pos.push([p.x, p.y, 0.0]);
        self.pos.len() as u32 - 1
    }

    /// Triangle fan from `center` over `ring`, counter-clockwise.
    fn fan(&mut self, center: Vec2, ring: impl IntoIterator<Item = Vec2>) {
        let c = self.vert(center);
        let mut prev = None;
        for p in ring {
            let i = self.vert(p);
            if let Some(q) = prev {
                self.idx.extend([c, q, i]);
            }
            prev = Some(i);
        }
    }

    fn circle(&mut self, center: Vec2, radius: f32) {
        let sides = self.sides;
        self.fan(
            center,
            (0..=sides).map(|i| {
                center + radius * Vec2::from_angle(i as f32 / sides as f32 * std::f32::consts::TAU)
            }),
        );
    }

    fn rect(&mut self, lo: Vec2, hi: Vec2) {
        let base = self.pos.len() as u32;
        for p in [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)] {
            self.vert(p);
        }
        self.idx
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Whether a disk of `radius` at `p` touches one of the triangles.
    fn touches(&self, p: Vec2, radius: f32) -> bool {
        let at = |i: u32| Vec2::from_slice(&self.pos[i as usize]);
        self.idx.chunks_exact(3).any(|t| {
            let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
            // Most triangles are far: their box rules them out cheaply.
            let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
            if (lo - p).max(p - hi).max(Vec2::ZERO).length() > radius {
                return false;
            }
            in_triangle(p, a, b, c)
                || [(a, b), (b, c), (c, a)]
                    .into_iter()
                    .any(|(u, v)| Segment2d::new(u, v).closest_point(p).distance(p) <= radius)
        })
    }

    fn apply(mut self, mesh: &mut Mesh) {
        // A mesh with no vertices at all is not worth finding out about.
        if self.idx.is_empty() {
            self.rect(Vec2::ZERO, Vec2::ZERO);
        }
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.pos);
        mesh.insert_indices(Indices::U32(self.idx));
    }
}

/// `p` inside the triangle `a b c` or on its edge, either winding. A flat
/// triangle covers nothing (all its edge tests would pass).
fn in_triangle(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let area = (b - a).perp_dot(c - a);
    area != 0.0
        && [(a, b), (b, c), (c, a)]
            .into_iter()
            .all(|(u, v)| (v - u).perp_dot(p - u) * area >= 0.0)
}

#[cfg(test)]
mod tests {
    use super::super::player::RIDER_RADIUS;
    use super::*;

    fn vertex(x: f32, y: f32, hit: Option<usize>) -> Vertex {
        Vertex {
            point: Vec2::new(x, y),
            hit,
        }
    }

    #[test]
    fn spans_merge_pieces_of_a_leg_and_skip_walls() {
        let polygon = [
            vertex(5.0, 0.0, Some(0)),
            vertex(5.0, 10.0, Some(0)),
            vertex(5.0, 20.0, None),
            vertex(5.0, 40.0, Some(0)),
            vertex(5.0, 30.0, Some(0)),
            vertex(9.0, 30.0, Some(1)),
            vertex(9.0, 31.0, Some(1)),
        ];
        // Leg 1 is a wall: only legs below `trail_legs` count.
        let spans = seen_spans(&polygon, 1);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[&0], (Vec2::new(5.0, 0.0), Vec2::new(5.0, 40.0)));
    }

    #[test]
    fn ghosts_merge_seen_intervals_and_vanish_with_their_leg() {
        let rider = Entity::from_raw_u32(1).unwrap();
        let (a, b) = ((rider, [0, 0]), (rider, [1, 0]));
        let mut ghosts = Ghosts::default();
        let y = |lo, hi| (Vec2::new(0.0, lo), Vec2::new(0.0, hi));
        for (key, (lo, hi)) in [(a, y(10.0, 20.0)), (a, y(0.0, 5.0)), (b, y(1.0, 2.0))] {
            ghosts.remember(key, lo, hi, Color::WHITE);
        }
        let g = &ghosts.0[&a];
        assert_eq!((g.lo, g.hi), (Vec2::new(0.0, 0.0), Vec2::new(0.0, 20.0)));
        // Leg `b` left the trail (cleared or cut at the tail).
        ghosts.forget_gone(&[a].into_iter().collect());
        assert!(ghosts.0.contains_key(&a) && !ghosts.0.contains_key(&b));
    }

    #[test]
    fn sparks_hold_while_grinding_then_shrink_to_nothing() {
        let rider = Entity::from_raw_u32(1).unwrap();
        let mut sparks = Sparks::default();
        let (radius_max, secs) = (
            FogRules::DEFAULT.sparks_radius,
            FogRules::DEFAULT.sparks_secs,
        );
        sparks.step(0.5, secs, [(rider, Vec2::X, true)].into_iter());
        let (at, radius) = sparks.circles(radius_max, secs).next().unwrap();
        assert_eq!((at, radius), (Vec2::X, radius_max));
        // The grind ended and the rider moved on: the circle stays put.
        sparks.step(secs / 2.0, secs, [(rider, Vec2::Y, false)].into_iter());
        let (at, radius) = sparks.circles(radius_max, secs).next().unwrap();
        assert_eq!(at, Vec2::X);
        assert!((radius - radius_max / 2.0).abs() < 1e-3);
        sparks.step(secs, secs, [(rider, Vec2::Y, false)].into_iter());
        assert_eq!(sparks.circles(radius_max, secs).count(), 0);
    }

    #[test]
    fn the_rules_radii_replace_the_defaults() {
        let rider = Entity::from_raw_u32(1).unwrap();
        let mut sparks = Sparks::default();
        // A room with bigger, longer sparks: the circle follows its numbers.
        sparks.step(0.0, 5.0, [(rider, Vec2::X, true)].into_iter());
        sparks.step(2.5, 5.0, [(rider, Vec2::Y, false)].into_iter());
        let (_, radius) = sparks.circles(400.0, 5.0).next().unwrap();
        assert!((radius - 200.0).abs() < 1e-3);
        // `None` follows the live grind range; a value overrides it.
        let sim = SimParams {
            grind_range: 100.0,
            ..SimParams::DEFAULT
        };
        let mut rules = FogRules::DEFAULT;
        assert_eq!(glow_radius(&rules, &sim), 100.0);
        rules.glow_radius = Some(30.0);
        assert_eq!(glow_radius(&rules, &sim), 30.0);
    }

    #[test]
    fn only_grinding_the_viewers_trail_lights_sparks() {
        let me = Entity::from_raw_u32(1).unwrap();
        let other = Entity::from_raw_u32(2).unwrap();
        let left = |contact| Grinding {
            left: Some(contact),
            right: None,
        };
        assert!(sparks_on(&left(Contact::Trail(me)), Some(me)));
        // Its own trail, a third rider's, or a wall: nothing for me.
        assert!(!sparks_on(&left(Contact::Trail(other)), Some(me)));
        assert!(!sparks_on(&left(Contact::Wall), Some(me)));
        assert!(!sparks_on(&Grinding::default(), Some(me)));
        // Not riding (no own rider): no trail to grind.
        assert!(!sparks_on(&left(Contact::Trail(me)), None));
        let mixed = Grinding {
            left: Some(Contact::Wall),
            right: Some(Contact::Trail(me)),
        };
        assert!(sparks_on(&mixed, Some(me)));
    }

    #[test]
    fn a_rider_is_seen_when_its_body_touches_the_mask() {
        let r = RIDER_RADIUS;
        let mut mask = Mask::new(CIRCLE_SIDES);
        // A cone wedge to the east, a circle to the west, a rectangle north.
        mask.fan(
            Vec2::ZERO,
            [Vec2::new(300.0, -100.0), Vec2::new(300.0, 100.0)],
        );
        mask.circle(Vec2::new(-500.0, 0.0), 90.0);
        mask.rect(Vec2::new(-50.0, 400.0), Vec2::new(50.0, 450.0));
        for inside in [
            Vec2::new(200.0, 0.0),
            Vec2::new(-500.0, 80.0),
            Vec2::new(0.0, 420.0),
        ] {
            assert!(mask.touches(inside, r), "{inside}");
        }
        // Its head on the cone's far edge, or just beyond it: still drawn.
        assert!(mask.touches(Vec2::new(300.0, 0.0), r));
        assert!(mask.touches(Vec2::new(300.0 + r * 0.5, 0.0), r));
        for hidden in [
            Vec2::new(300.0 + r * 2.0, 0.0),
            Vec2::new(0.0, 200.0),
            Vec2::new(-500.0, 90.0 + r * 2.0),
            Vec2::new(0.0, 450.0 + r * 2.0),
        ] {
            assert!(!mask.touches(hidden, r), "{hidden}");
        }
    }

    #[test]
    fn a_flat_triangle_covers_nothing() {
        let mut mask = Mask::new(CIRCLE_SIDES);
        mask.fan(Vec2::ZERO, [Vec2::ZERO, Vec2::ZERO]);
        assert!(!mask.touches(Vec2::new(500.0, 500.0), RIDER_RADIUS));
    }

    #[test]
    fn mask_shapes_index_their_own_vertices() {
        let mut mask = Mask::new(CIRCLE_SIDES);
        mask.circle(Vec2::ZERO, 1.0);
        mask.rect(Vec2::ZERO, Vec2::ONE);
        assert_eq!(mask.idx.len(), CIRCLE_SIDES as usize * 3 + 6);
        assert!(mask.idx.iter().all(|&i| (i as usize) < mask.pos.len()));
    }
}
