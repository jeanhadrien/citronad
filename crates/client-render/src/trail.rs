//! The trail material: the rider's color lit by the scene, a little see-through,
//! a lighter top and diagonal stripes on the sides, fading and whitening toward
//! the emitter (`UV_1`, `trail_head`) (`trail.wesl`). A
//! `StandardMaterial` extended with the numbers of [`TrailParams`]; one
//! instance per trail.

use bevy::asset::embedded_asset;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;

use super::wall;

/// How opaque a trail is (1 draws it opaque, not blended).
pub const OPACITY: f32 = 0.9;
/// How far the top goes from the rider's color toward white (0 to 1).
pub const TOP_LIGHTEN: f32 = 0.41;
/// The same for the stripes.
pub const STRIPE_LIGHTEN: f32 = 0.16;
/// Distance between two stripes along the trail, in world units.
pub const STRIPE_PERIOD: f32 = 50.0;
/// The lit fraction of a stripe period (0 to 1).
pub const STRIPE_DUTY: f32 = 0.008;
/// How far a stripe leans from vertical, in degrees.
pub const STRIPE_ANGLE_DEG: f32 = 37.0;
/// Camera distance where the stripes are gone; they fade from half of it.
pub const STRIPE_FADE_DIST: f32 = 3000.0;
/// How much a trail fades out toward its emitter (`trail_head`): its opacity
/// is scaled by `1 - head_fade * r^2`, `r` 1 on the head. Blended trails only.
pub const HEAD_FADE: f32 = 1.0;
/// How much a trail turns white toward its emitter: `head_glow * r^2`.
pub const HEAD_GLOW: f32 = 1.0;

/// The trail look's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct TrailParams {
    #[reflect(@0.0..=1.0)]
    pub opacity: f32,
    #[reflect(@0.0..=1.0)]
    pub top_lighten: f32,
    #[reflect(@0.0..=1.0)]
    pub stripe_lighten: f32,
    #[reflect(@1.0..=100.0)]
    pub stripe_period: f32,
    #[reflect(@0.0..=1.0)]
    pub stripe_duty: f32,
    #[reflect(@-80.0..=80.0)]
    pub stripe_angle_deg: f32,
    #[reflect(@50.0..=3000.0)]
    pub stripe_fade_dist: f32,
    #[reflect(@0.0..=1.0)]
    pub head_fade: f32,
    #[reflect(@0.0..=2.0)]
    pub head_glow: f32,
}

impl Default for TrailParams {
    fn default() -> Self {
        TrailParams {
            opacity: OPACITY,
            top_lighten: TOP_LIGHTEN,
            stripe_lighten: STRIPE_LIGHTEN,
            stripe_period: STRIPE_PERIOD,
            stripe_duty: STRIPE_DUTY,
            stripe_angle_deg: STRIPE_ANGLE_DEG,
            stripe_fade_dist: STRIPE_FADE_DIST,
            head_fade: HEAD_FADE,
            head_glow: HEAD_GLOW,
        }
    }
}

/// What `trail.wesl` reads: `Vec4`s (WebGL2 wants 16-byte multiples).
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, PartialEq)]
pub struct TrailExt {
    /// Top lighten, stripe lighten, stripe fade distance, stripe duty.
    #[uniform(100)]
    look: Vec4,
    /// Stripe period, length shift per unit of height.
    #[uniform(100)]
    stripe: Vec4,
    /// Head fade, head glow.
    #[uniform(100)]
    head: Vec4,
}

impl MaterialExtension for TrailExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://citronad_client_render/trail.wesl".into()
    }

    // shortcut: a blended trail writes depth so trails occlude each other by
    // geometry, but whether one shows through another depends on draw order,
    // upgrade to a depth-only pre-pass for an exact nearest-surface blend.
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        _: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if let Some(depth) = descriptor.depth_stencil.as_mut() {
            depth.depth_write_enabled = Some(true);
        }
        Ok(())
    }
}

pub type TrailMaterial = ExtendedMaterial<StandardMaterial, TrailExt>;

/// Register [`TrailParams`], the material, and its pipelines.
pub fn add_trail(app: &mut App) {
    embedded_asset!(app, "trail.wesl");
    app.add_plugins(MaterialPlugin::<TrailMaterial>::default());
    app.init_resource::<TrailParams>();
    app.add_systems(Startup, warm_pipelines);
}

/// The material of a trail of `color` (the base color's alpha is the opacity).
pub fn material(color: Color, p: &TrailParams) -> TrailMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: color.with_alpha(p.opacity),
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            alpha_mode: if p.opacity < 1.0 {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
            ..default()
        },
        extension: TrailExt {
            look: Vec4::new(
                p.top_lighten,
                p.stripe_lighten,
                p.stripe_fade_dist,
                p.stripe_duty,
            ),
            stripe: Vec4::new(
                p.stripe_period,
                p.stripe_angle_deg.to_radians().tan(),
                0.0,
                0.0,
            ),
            head: Vec4::new(p.head_fade, p.head_glow, 0.0, 0.0),
        },
    }
}

/// Bring a trail's material to `color` and the params, touching it only when
/// it differs.
pub fn restyle(
    materials: &mut Assets<TrailMaterial>,
    handle: &Handle<TrailMaterial>,
    color: Color,
    p: &TrailParams,
) {
    let want = material(color, p);
    let same = materials.get(handle).is_some_and(|m| {
        m.base.base_color == want.base.base_color
            && m.base.alpha_mode == want.base.alpha_mode
            && m.extension == want.extension
    });
    if !same && let Some(mut m) = materials.get_mut(handle) {
        *m = want;
    }
}

/// One drawn entity per alpha mode a trail can take, so the main camera
/// specializes both pipelines in the first frames, not when the first trail
/// (or an opacity edit) needs them.
fn warm_pipelines(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TrailMaterial>>,
    params: Res<TrailParams>,
) {
    for opacity in [0.5, 1.0] {
        let p = TrailParams {
            opacity,
            ..params.clone()
        };
        commands.spawn((
            Mesh3d(meshes.add(wall::empty_mesh())),
            MeshMaterial3d(materials.add(material(Color::BLACK, &p))),
        ));
    }
}
