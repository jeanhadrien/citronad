//! Follow camera: setup + per-frame tracking, with an optional rotation that
//! puts the followed rider's heading at the top of the screen. While the local
//! player is an alive soldier the view is first-person instead (soldier.md
//! SOL-2): from its eye along the aim, eased in and out of the follow view.

use std::f32::consts::{PI, TAU};

use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;
use shared::{Arena, Life, Pose, Rider, SimParams, SpeedMult};

use super::smooth::{OwnRider, Rendered};
use super::spectate::Spectator;
use client_core::play::{FirstPerson, LocalSoldier, RenderedSoldier, ReplayView};
use client_core::ui::UiCamera;

/// World units visible vertically at the focus point at low speed (`SPEED_MIN`).
const VIEW_HEIGHT: f32 = 150.0;
/// World units visible vertically at the focus point at high speed (`SPEED_MAX`).
const VIEW_HEIGHT_MAX: f32 = 650.0;
/// Angle of the view from straight down at low speed, in degrees (0 = top-down).
const PITCH_DEG: f32 = 35.0;
/// Angle of the view from straight down at high speed, in degrees.
const PITCH_MAX_DEG: f32 = 60.0;
/// Absolute world speed at or below which the low-speed camera view applies.
const SPEED_MIN: f32 = 45.0;
/// Absolute world speed at or above which the high-speed camera view applies.
const SPEED_MAX: f32 = 450.0;
/// Time constant of the camera's speed smoothing (height and pitch).
const SPEED_SMOOTH_SECS: f32 = 0.5;
/// Vertical field of view, in degrees.
const FOV_DEG: f32 = 75.0;
/// Far plane: the tilted view sees past the arena's edge, and the camera
/// stands about a view height away.
const CAMERA_FAR: f32 = 20_000.0;
/// Duration of the camera glide after the rider respawns somewhere else, or
/// after the followed rider changes (spectating).
const RESPAWN_EASE_SECS: f32 = 0.2;
/// How long the camera position takes to settle on the rider (0 = locked to it).
const FOLLOW_SMOOTH_SECS: f32 = 1.0;
/// World units the camera aims ahead of the rider along the view's direction
/// (the chord of `ROTATE_WINDOW`, which does not jump on a turn). It offsets
/// the lag on a straight (speed x smooth time); the leash caps what is left,
/// so a lead past `FOLLOW_MAX_OFFSET` plus that lag changes nothing.
const FOLLOW_LEAD: f32 = 0.0;
/// The camera never lags farther than this behind the rider (a quarter of the
/// view height).
const FOLLOW_MAX_OFFSET: f32 = 0.0;
/// Time constant of the rotation toward the heading (about 3x it to settle).
const ROTATE_SMOOTH_SECS: f32 = 0.42;
/// Fastest the view may turn, in degrees per second.
const ROTATE_MAX_DEG_PER_SEC: f32 = 9999.0;
/// How much trail behind the head sets the view's direction, in world units:
/// the straight line from that far back to the head is "the way the rider is
/// going", so a run of quick turns averages out instead of whipping the view.
const ROTATE_WINDOW: f32 = 0.0;
/// Share of the rider's own heading mixed into the chord (0 = chord only), so
/// the nose stays roughly up.
const ROTATE_HEADING_MIX: f32 = 1.0;
/// How long a rider must stay dead before the camera moves on to a living one
/// (a predicted death can still be revoked, and the crash is worth a look).
const SPECTATE_DELAY_SECS: f32 = 2.0;
/// How long the view takes to move into a soldier's eyes and back out.
const FPS_EASE_SECS: f32 = 0.3;

/// The camera's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct CameraParams {
    #[reflect(@100.0..=2000.0)]
    pub view_height: f32,
    #[reflect(@100.0..=2000.0)]
    pub view_height_max: f32,
    #[reflect(@0.0..=80.0)]
    pub pitch_deg: f32,
    #[reflect(@0.0..=80.0)]
    pub pitch_max_deg: f32,
    #[reflect(@0.0..=600.0)]
    pub speed_min: f32,
    #[reflect(@0.0..=1200.0)]
    pub speed_max: f32,
    #[reflect(@0.0..=2.0)]
    pub speed_smooth_secs: f32,
    #[reflect(@20.0..=100.0)]
    pub fov_deg: f32,
    #[reflect(@0.0..=2.0)]
    pub respawn_ease_secs: f32,
    #[reflect(@0.0..=1.0)]
    pub rotate_smooth_secs: f32,
    #[reflect(@0.0..=360.0)]
    pub rotate_max_deg_per_sec: f32,
    #[reflect(@0.0..=1000.0)]
    pub rotate_window: f32,
    #[reflect(@0.0..=1.0)]
    pub rotate_heading_mix: f32,
    #[reflect(@0.0..=1.0)]
    pub follow_smooth_secs: f32,
    #[reflect(@0.0..=400.0)]
    pub follow_lead: f32,
    #[reflect(@0.0..=600.0)]
    pub follow_max_offset: f32,
    #[reflect(@0.0..=3.0)]
    pub spectate_delay_secs: f32,
    #[reflect(@0.0..=2.0)]
    pub fps_ease_secs: f32,
}

impl Default for CameraParams {
    fn default() -> Self {
        CameraParams {
            view_height: VIEW_HEIGHT,
            view_height_max: VIEW_HEIGHT_MAX,
            pitch_deg: PITCH_DEG,
            pitch_max_deg: PITCH_MAX_DEG,
            speed_min: SPEED_MIN,
            speed_max: SPEED_MAX,
            speed_smooth_secs: SPEED_SMOOTH_SECS,
            fov_deg: FOV_DEG,
            respawn_ease_secs: RESPAWN_EASE_SECS,
            rotate_smooth_secs: ROTATE_SMOOTH_SECS,
            rotate_max_deg_per_sec: ROTATE_MAX_DEG_PER_SEC,
            rotate_window: ROTATE_WINDOW,
            rotate_heading_mix: ROTATE_HEADING_MIX,
            follow_smooth_secs: FOLLOW_SMOOTH_SECS,
            follow_lead: FOLLOW_LEAD,
            follow_max_offset: FOLLOW_MAX_OFFSET,
            spectate_delay_secs: SPECTATE_DELAY_SECS,
            fps_ease_secs: FPS_EASE_SECS,
        }
    }
}

pub use client_core::settings::CameraSettings;

/// Live camera view height (after speed scaling), read by world overlays so
/// gizmo widths and the fog quad track the zoom.
#[derive(Resource, Clone, Copy, Debug)]
pub struct LiveViewHeight(pub f32);

impl Default for LiveViewHeight {
    fn default() -> Self {
        Self(VIEW_HEIGHT)
    }
}

impl CameraParams {
    /// Distance from the focus at which `view_height` fills the screen.
    fn distance_for(&self, view_height: f32) -> f32 {
        view_height / (2.0 * (self.fov_deg.to_radians() / 2.0).tan())
    }

    /// `(view_height, pitch_deg)` for an absolute world `speed`.
    pub(crate) fn view_for_speed(&self, speed: f32) -> (f32, f32) {
        let span = self.speed_max - self.speed_min;
        let t = if span > 0.0 {
            ((speed - self.speed_min) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let view_height = self.view_height + (self.view_height_max - self.view_height) * t;
        let pitch_deg = self.pitch_deg + (self.pitch_max_deg - self.pitch_deg) * t;
        (view_height, pitch_deg)
    }

    /// The camera's place for a view centred on `focus`, turned by `angle`,
    /// with an explicit `view_height` and `pitch_deg`.
    /// Its up is the view's screen-up on the plane, so pitch 0 stays valid.
    pub(crate) fn place_view(
        &self,
        focus: Vec2,
        angle: f32,
        view_height: f32,
        pitch_deg: f32,
    ) -> Transform {
        let up = Vec3::new(-angle.sin(), angle.cos(), 0.0);
        let pitch = pitch_deg.to_radians();
        let focus = focus.extend(0.0);
        let eye =
            focus + (Vec3::Z * pitch.cos() - up * pitch.sin()) * self.distance_for(view_height);
        Transform::from_translation(eye).looking_at(focus, up)
    }

    /// The camera's place at the base `view_height` and `pitch_deg`.
    pub(crate) fn place(&self, focus: Vec2, angle: f32) -> Transform {
        self.place_view(focus, angle, self.view_height, self.pitch_deg)
    }
}

pub use client_core::play::{CameraAngle, CameraFocus};

/// Register [`CameraParams`], the camera spawn and the projection update.
pub fn add_camera(app: &mut App) {
    app.init_resource::<CameraParams>();
    app.init_resource::<FirstPerson>();
    app.init_resource::<LiveViewHeight>();
    app.init_resource::<CameraSettings>();
    app.init_resource::<CameraFocus>();
    app.init_resource::<CameraAngle>();
    app.add_systems(Startup, setup_camera);
    app.add_systems(Update, apply_camera_params);
}

/// Spawn the perspective follow camera, Z up, looking at the origin.
pub fn setup_camera(mut commands: Commands, params: Res<CameraParams>) {
    commands.spawn((
        Camera3d::default(),
        projection(&params),
        // Exact theme and rider colors: no tone curve.
        Tonemapping::None,
        params.place(Vec2::ZERO, 0.0),
    ));
}

pub(crate) fn projection(params: &CameraParams) -> Projection {
    Projection::Perspective(PerspectiveProjection {
        fov: params.fov_deg.to_radians(),
        far: CAMERA_FAR,
        ..default()
    })
}

/// A changed [`CameraParams`] rewrites the projection of every world camera
/// (the distance follows in `follow_player`, every frame).
pub fn apply_camera_params(
    params: Res<CameraParams>,
    mut cameras: Query<&mut Projection, (With<Camera3d>, Without<UiCamera>)>,
) {
    if !params.is_changed() {
        return;
    }
    for mut camera in &mut cameras {
        *camera = projection(&params);
    }
}

/// What the camera chases this frame.
#[derive(Clone, Copy)]
struct Chase {
    /// The rider, led by `follow_lead`.
    aim: Vec2,
    /// The drawn head, where the leash is anchored.
    head: Vec2,
    /// The rider's velocity.
    vel: Vec2,
    /// Absolute world speed the camera scales height and pitch against.
    speed: f32,
}

/// The camera position and speed: a critically damped spring chasing the aim
/// (corners of the rider's path become curves, because position and velocity
/// both ease), plus an exponentially smoothed speed for height and pitch.
/// A glide is an offset on top that fades out: the spring and speed smoother
/// run underneath from the first frame, so the glide ends at their current
/// state.
#[derive(Default)]
pub struct Follow {
    /// Who the camera followed last frame.
    focus: Option<Entity>,
    pos: Vec2,
    vel: Vec2,
    /// The aim of the last frame.
    aim: Vec2,
    /// Smoothed world speed of the followed rider.
    speed: f32,
    glide_from: Vec2,
    speed_glide_from: f32,
    /// Share of the glide still to go, from 1 down to 0.
    glide_left: f32,
    /// The followed rider was dead last frame.
    was_dead: bool,
}

impl Follow {
    /// Put the spring where it would have settled behind `to`, at its speed.
    fn snap(&mut self, to: Chase, params: &CameraParams) {
        self.pos = to.aim - to.vel * params.follow_smooth_secs.max(0.0);
        self.vel = to.vel;
        self.aim = to.aim;
        self.speed = to.speed;
        self.glide_from = Vec2::ZERO;
        self.speed_glide_from = 0.0;
        self.glide_left = 0.0;
        self.leash(to, params);
    }

    /// Snap to `to`, and ease what is shown over from `shown` and the current
    /// displayed speed.
    fn glide(&mut self, shown: Vec2, to: Chase, params: &CameraParams) {
        let shown_speed = self.speed + self.speed_glide_from * smoothstep(self.glide_left);
        self.snap(to, params);
        self.glide_from = shown - self.pos;
        self.speed_glide_from = shown_speed - self.speed;
        self.glide_left = 1.0;
    }

    /// One frame of the spring and speed smoother, solved exactly for an aim
    /// that moved at a constant speed over the frame: the same path at any
    /// frame rate, and stable for any smooth time. On a straight it settles
    /// speed x smooth time behind the aim.
    fn step(&mut self, to: Chase, dt: f32, params: &CameraParams) {
        if dt <= 0.0 {
            return;
        }
        let smooth = params.follow_smooth_secs.max(0.0);
        let omega = 2.0 / smooth;
        let aim_vel = (to.aim - self.aim) / dt;
        let rest = -aim_vel * smooth;
        let decay = (-omega * dt).exp();
        if decay == 0.0 {
            // No smoothing, or so little that it has settled within the frame.
            self.pos = to.aim + rest;
            self.vel = aim_vel;
        } else {
            let off = self.pos - self.aim - rest;
            let drift = self.vel - aim_vel;
            let pull = (drift + off * omega) * dt;
            self.pos = to.aim + rest + (off + pull) * decay;
            self.vel = aim_vel + (drift - pull * omega) * decay;
        }
        self.aim = to.aim;
        self.speed = approach_scalar(self.speed, to.speed, dt, params.speed_smooth_secs);
        self.leash(to, params);
    }

    /// Never farther from the rider than `follow_max_offset`; held there, the
    /// spring keeps the rider's speed and loses only what pulls it farther.
    fn leash(&mut self, to: Chase, params: &CameraParams) {
        let off = self.pos - to.head;
        let max = params.follow_max_offset.max(0.0);
        if off.length_squared() > max * max
            && let Some(out) = off.try_normalize()
        {
            self.pos = to.head + out * max;
            self.vel -= out * (self.vel - to.vel).dot(out).max(0.0);
        }
    }

    /// Where the camera is shown and what speed it displays, `dt` further into
    /// the glide if one runs.
    fn advance(&mut self, dt: f32, params: &CameraParams) -> (Vec2, f32) {
        self.glide_left = if params.respawn_ease_secs > 0.0 {
            (self.glide_left - dt / params.respawn_ease_secs).max(0.0)
        } else {
            0.0
        };
        let ease = smoothstep(self.glide_left);
        (
            self.pos + self.glide_from * ease,
            self.speed + self.speed_glide_from * ease,
        )
    }
}

/// `value` moved toward `target` exponentially with time constant `smooth_secs`.
fn approach_scalar(value: f32, target: f32, dt: f32, smooth_secs: f32) -> f32 {
    if smooth_secs <= 0.0 {
        target
    } else {
        value + (target - value) * (1.0 - (-dt / smooth_secs).exp())
    }
}

/// Camera roll that puts `heading` at the top of the screen.
fn roll_for(heading: Vec2) -> f32 {
    (-heading.x).atan2(heading.y)
}

/// The direction the view should treat as forward: the chord from `window`
/// units of arc back along `trail` (head last) to the head, blended with the
/// rider's own `heading` by `mix`. A staircase of alternating turns gives its
/// diagonal; a single turn rotates the chord gradually while the corner leaves
/// the window. A trail with no length falls back to `heading`.
fn view_heading(trail: &[Vec2], heading: Vec2, window: f32, mix: f32) -> Vec2 {
    let Some(&head) = trail.last() else {
        return heading;
    };
    let mut left = window.max(0.0);
    let mut back = head;
    for pair in trail.windows(2).rev() {
        let (from, to) = (pair[0], pair[1]);
        let len = from.distance(to);
        if len >= left {
            back = to.lerp(from, if len > 0.0 { left / len } else { 0.0 });
            break;
        }
        left -= len;
        back = from;
    }
    let chord = (head - back).try_normalize().unwrap_or(heading);
    let mix = mix.clamp(0.0, 1.0);
    (chord * (1.0 - mix) + heading * mix)
        .try_normalize()
        .unwrap_or(heading)
}

/// `angle` moved toward `target` along the shortest arc: exponential with
/// time constant `smooth_secs`, never faster than `max_rate` (radians/second).
fn approach_angle(angle: f32, target: f32, dt: f32, smooth_secs: f32, max_rate: f32) -> f32 {
    let diff = (target - angle + PI).rem_euclid(TAU) - PI;
    let step = if smooth_secs <= 0.0 {
        diff
    } else {
        diff * (1.0 - (-dt / smooth_secs).exp())
    };
    let cap = max_rate.max(0.0) * dt;
    (angle + step.clamp(-cap, cap) + PI).rem_euclid(TAU) - PI
}

type Followable = (
    Entity,
    &'static Rendered,
    &'static Pose,
    &'static SpeedMult,
    &'static Life,
    Option<&'static OwnRider>,
);

/// Move the camera with the followed rider's render head: the spectated rider
/// when the local one is dead and someone is being watched, else the local
/// rider. A respawn teleport and a change of followed rider glide, first sight
/// snaps, and with nobody to follow the camera is back on the origin. With
/// rotation on, the view turns to that rider's heading while it lives.
///
/// While the local soldier lives the camera is in its eyes instead (SOL-2),
/// looking where the mouse aims ([`FirstPerson`], at frame rate), and the
/// view centre is the soldier; the follow view keeps running underneath, so
/// the way back eases into where it is now.
#[allow(clippy::too_many_arguments)]
pub fn follow_player(
    time: Res<Time>,
    params: Res<CameraParams>,
    view: Res<FirstPerson>,
    soldiers: Query<&RenderedSoldier, With<LocalSoldier>>,
    mut blend: Local<FirstPersonBlend>,
    settings: Res<CameraSettings>,
    spectator: Res<Spectator>,
    mut angle: ResMut<CameraAngle>,
    mut focus: ResMut<CameraFocus>,
    mut live_view_height: ResMut<LiveViewHeight>,
    arena: Query<&SimParams, With<Arena>>,
    riders: Query<Followable, With<Rider>>,
    mut camera: Query<&mut Transform, (With<Camera3d>, Without<UiCamera>)>,
    mut follow: Local<Follow>,
    replay: Option<Res<ReplayView>>,
) {
    let jumped = replay.as_ref().is_some_and(|replay| replay.jumped);
    if jumped {
        *follow = Follow::default();
    }
    let shown = focus.0;
    let own = riders.iter().find(|(.., own)| own.is_some());
    let watched = spectator
        .target()
        .and_then(|target| riders.get(target).ok());
    let dt = time.delta_secs();

    // A replay chooses who is followed, alive or dead.
    let chosen = match replay.as_deref() {
        Some(replay) => match replay.follow.and_then(|rider| riders.get(rider).ok()) {
            Some(rider) => Some(rider),
            // Gone from the match: the view stays where it is.
            None => return,
        },
        None => watched.or(own),
    };
    // Where to turn the view; `None` holds it as it is.
    let mut forward = None;
    let (at, view_height, pitch_deg) =
        if let Some((entity, rendered, pose, speed, life, own)) = chosen {
            if !rendered.is_finite() {
                return;
            }
            let heading = view_heading(
                &rendered.trail,
                rendered.heading(pose.heading),
                params.rotate_window,
                params.rotate_heading_mix,
            );
            // The dead have no trail, so no way to face: the crash is watched as is.
            forward = life.alive.then_some(heading);
            let base_speed = arena
                .single()
                .map_or(SimParams::DEFAULT.base_speed, |sim| sim.base_speed);
            let world_speed = if life.alive {
                speed.0 * base_speed
            } else if follow.focus.is_some() {
                follow.speed
            } else {
                base_speed
            };
            // The velocity comes from the sim: the drawn head's own jumps on
            // rollback corrections, and the aim's swings with the lead.
            let chase = Chase {
                aim: rendered.head + heading * params.follow_lead,
                head: rendered.head,
                vel: pose.heading * speed.0 * base_speed,
                speed: world_speed,
            };
            // In a replay the followed rider has no `OwnRider`: its respawn is
            // the one that glides.
            let placed = replay.is_some() && follow.was_dead && life.alive;
            follow.was_dead = !life.alive;
            match follow.focus.replace(entity) {
                None => follow.snap(chase, &params),
                Some(last) if last != entity || placed || own.is_some_and(OwnRider::teleported) => {
                    follow.glide(shown, chase, &params);
                }
                Some(_) => follow.step(chase, dt, &params),
            }
            let (pos, shown_speed) = follow.advance(dt, &params);
            let (view_height, pitch_deg) = params.view_for_speed(shown_speed);
            (pos, view_height, pitch_deg)
        } else {
            *follow = Follow::default();
            (Vec2::ZERO, params.view_height, params.pitch_deg)
        };

    // The view turns to the heading when on; back to north when switched off.
    let goal = if settings.rotate {
        forward.map(roll_for)
    } else {
        Some(0.0)
    };
    if let Some(goal) = goal {
        let smooth = if jumped {
            0.0
        } else {
            params.rotate_smooth_secs
        };
        let rolled = approach_angle(
            angle.0,
            goal,
            dt,
            smooth,
            params.rotate_max_deg_per_sec.to_radians(),
        );
        if rolled != angle.0 {
            angle.0 = rolled;
        }
    }
    let soldier = view
        .soldier
        .and_then(|soldier| soldiers.get(soldier).ok())
        .map(|drawn| drawn.position)
        .filter(|position| position.is_finite());
    let at = soldier.unwrap_or(at);
    if focus.0 != at {
        focus.0 = at;
    }
    if live_view_height.0 != view_height {
        live_view_height.0 = view_height;
    }
    let followed = params.place_view(at, angle.0, view_height, pitch_deg);
    // The room's eye height, where the sim fires from: the crosshair at the
    // view's centre is where a shot goes.
    let eye_height = arena
        .single()
        .map_or(SimParams::DEFAULT.eye_height, |sim| sim.eye_height);
    let eye = soldier.map(|position| eye_view(position.extend(eye_height), view.forward()));
    let placed = blend.step(followed, eye, dt, params.fps_ease_secs);
    for mut transform in &mut camera {
        *transform = placed;
    }
}

/// The first-person view from `eye` along `forward` (unit, Z up).
fn eye_view(eye: Vec3, forward: Vec3) -> Transform {
    Transform::from_translation(eye).looking_to(forward, Vec3::Z)
}

/// The share of the first-person view in what the camera shows: it moves
/// toward 1 while a soldier lives, toward 0 otherwise, and keeps the last eye
/// to ease out of after the soldier is gone.
#[derive(Default)]
pub struct FirstPersonBlend {
    amount: f32,
    last: Option<Transform>,
}

impl FirstPersonBlend {
    /// What the camera shows: `followed` (the follow view) and `eye` (this
    /// frame's first-person view, if a soldier lives) mixed by the share,
    /// which moves `dt / ease_secs` toward its goal.
    fn step(
        &mut self,
        followed: Transform,
        eye: Option<Transform>,
        dt: f32,
        ease_secs: f32,
    ) -> Transform {
        if eye.is_some() {
            self.last = eye;
        }
        let goal = if eye.is_some() { 1.0 } else { 0.0 };
        self.amount = if ease_secs > 0.0 {
            let step = dt / ease_secs;
            if goal > self.amount {
                (self.amount + step).min(goal)
            } else {
                (self.amount - step).max(goal)
            }
        } else {
            goal
        };
        let Some(last) = self.last else {
            return followed;
        };
        if self.amount <= 0.0 {
            self.last = None;
            return followed;
        }
        let t = smoothstep(self.amount);
        Transform {
            translation: followed.translation.lerp(last.translation, t),
            rotation: followed.rotation.slerp(last.rotation, t),
            scale: followed.scale,
        }
    }
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_eases_into_the_eyes_and_back_out_to_the_follow_view() {
        let followed = Transform::from_xyz(0.0, 0.0, 100.0);
        let eye = eye_view(Vec3::new(10.0, 0.0, 7.0), Vec3::X);
        let mut blend = FirstPersonBlend::default();
        // Half way in: between the two.
        let half = blend.step(followed, Some(eye), 0.15, 0.3);
        assert!(half.translation.z < 100.0 && half.translation.z > 7.0);
        let inside = blend.step(followed, Some(eye), 1.0, 0.3);
        assert_eq!(inside.translation, eye.translation);
        assert!(inside.forward().dot(Vec3::X) > 0.999);
        // The soldier is gone: out from the last eye, back to the follow view.
        let leaving = blend.step(followed, None, 0.1, 0.3);
        assert!(leaving.translation.z > 7.0 && leaving.translation.z < 100.0);
        assert_eq!(blend.step(followed, None, 1.0, 0.3), followed);
        // No easing: at once.
        assert_eq!(blend.step(followed, Some(eye), 0.0, 0.0), eye);
    }

    #[test]
    fn heading_up_is_no_roll_and_heading_right_is_a_quarter_turn() {
        assert!(roll_for(Vec2::Y).abs() < 1e-6);
        assert!((roll_for(Vec2::X) + PI / 2.0).abs() < 1e-6);
        assert!((roll_for(Vec2::NEG_X) - PI / 2.0).abs() < 1e-6);
    }

    #[test]
    fn a_staircase_of_turns_points_along_its_diagonal_and_a_straight_trail_along_itself() {
        // Right 10, up 10, right 10, up 10: head at (20, 20).
        let stairs = [
            Vec2::ZERO,
            Vec2::new(10.0, 0.0),
            Vec2::new(10.0, 10.0),
            Vec2::new(20.0, 10.0),
            Vec2::new(20.0, 20.0),
        ];
        let diagonal = view_heading(&stairs, Vec2::Y, 1000.0, 0.0);
        assert!(
            (diagonal - Vec2::ONE.normalize()).length() < 1e-5,
            "{diagonal}"
        );
        // A short window sees only the last leg; the mix pulls toward the nose.
        let last_leg = view_heading(&stairs, Vec2::Y, 5.0, 0.0);
        assert!((last_leg - Vec2::Y).length() < 1e-5);
        let straight = [Vec2::ZERO, Vec2::new(0.0, 50.0)];
        assert!((view_heading(&straight, Vec2::Y, 30.0, 0.3) - Vec2::Y).length() < 1e-5);
        // Nothing to measure: the heading itself.
        assert_eq!(view_heading(&[], Vec2::X, 30.0, 0.0), Vec2::X);
        assert_eq!(view_heading(&[Vec2::ONE], Vec2::X, 30.0, 0.0), Vec2::X);
    }

    #[test]
    fn the_spring_settles_without_overshoot_stays_on_the_leash_and_snaps_when_off() {
        let params = CameraParams {
            follow_smooth_secs: 0.2,
            follow_max_offset: 1000.0,
            ..CameraParams::default()
        };
        let still = |at: Vec2| Chase {
            aim: at,
            head: at,
            vel: Vec2::ZERO,
            speed: 0.0,
        };
        let mut follow = Follow::default();
        follow.snap(still(Vec2::ZERO), &params);
        assert_eq!(follow.pos, Vec2::ZERO, "the first frame snaps");
        let goal = Vec2::new(100.0, 0.0);
        let mut peak = 0.0_f32;
        for _ in 0..240 {
            follow.step(still(goal), 1.0 / 60.0, &params);
            peak = peak.max(follow.pos.x);
        }
        assert!((follow.pos.x - 100.0).abs() < 0.5, "{}", follow.pos);
        assert!(peak <= 100.01, "critically damped never overshoots: {peak}");
        // The leash holds the camera near a rider that ran far ahead.
        let tight = CameraParams {
            follow_max_offset: 20.0,
            ..params.clone()
        };
        follow.step(still(Vec2::new(5000.0, 0.0)), 1.0 / 60.0, &tight);
        assert!(follow.pos.distance(Vec2::new(5000.0, 0.0)) <= 20.01);
        // Zero smoothing locks the camera on the rider.
        let locked = CameraParams {
            follow_smooth_secs: 0.0,
            ..params
        };
        follow.step(still(Vec2::new(7.0, 3.0)), 1.0 / 60.0, &locked);
        assert_eq!(follow.pos, Vec2::new(7.0, 3.0));
    }

    #[test]
    fn the_roll_takes_the_short_way_round_and_respects_the_rate_cap() {
        // From just below +PI to just above -PI is a small step, not a lap.
        let to = approach_angle(PI - 0.1, -PI + 0.1, 1.0, 0.0, 10.0);
        assert!((to - (-PI + 0.1)).abs() < 1e-5, "{to}");
        // Capped: 1 rad/s over a tenth of a second.
        let capped = approach_angle(0.0, 2.0, 0.1, 0.0, 1.0);
        assert!((capped - 0.1).abs() < 1e-6);
        // Smoothing alone moves part of the way.
        let part = approach_angle(0.0, 1.0, 0.1, 0.2, 100.0);
        assert!(part > 0.0 && part < 1.0);
    }

    #[test]
    fn speed_scales_height_and_pitch_and_clamps_to_the_band() {
        let p = CameraParams {
            view_height: 200.0,
            view_height_max: 400.0,
            pitch_deg: 30.0,
            pitch_max_deg: 60.0,
            speed_min: 100.0,
            speed_max: 300.0,
            ..CameraParams::default()
        };
        assert_eq!(p.view_for_speed(0.0), (200.0, 30.0));
        assert_eq!(p.view_for_speed(100.0), (200.0, 30.0));
        assert_eq!(p.view_for_speed(200.0), (300.0, 45.0));
        assert_eq!(p.view_for_speed(300.0), (400.0, 60.0));
        assert_eq!(p.view_for_speed(900.0), (400.0, 60.0));
        // Collapsed range falls back to the base view.
        let flat = CameraParams {
            speed_max: 100.0,
            ..p
        };
        assert_eq!(flat.view_for_speed(200.0), (200.0, 30.0));
    }

    #[test]
    fn camera_speed_snaps_smooths_and_glides_on_target_switch() {
        let params = CameraParams {
            speed_smooth_secs: 0.5,
            respawn_ease_secs: 0.2,
            ..CameraParams::default()
        };
        let at_speed = |speed: f32| Chase {
            aim: Vec2::ZERO,
            head: Vec2::ZERO,
            vel: Vec2::ZERO,
            speed,
        };
        let mut follow = Follow::default();
        follow.snap(at_speed(150.0), &params);
        assert_eq!(follow.advance(0.0, &params).1, 150.0);

        // Smoothly approaches a higher speed without overshoot.
        follow.step(at_speed(450.0), 0.1, &params);
        let mid = follow.advance(0.1, &params).1;
        assert!(mid > 150.0 && mid < 450.0, "{mid}");

        // Glide eases from the current displayed speed to the new target's speed.
        follow.glide(Vec2::ZERO, at_speed(150.0), &params);
        let start = follow.advance(0.0, &params).1;
        assert!((start - mid).abs() < 1e-4, "{start} vs {mid}");
        let halfway = follow.advance(0.1, &params).1;
        assert!(halfway < start && halfway > 150.0, "{halfway}");
        let done = follow.advance(0.2, &params).1;
        assert!((done - 150.0).abs() < 1e-4, "{done}");
    }
}
