//! Follow camera: setup + per-frame tracking, with an optional rotation that
//! puts the followed rider's heading at the top of the screen.

use std::f32::consts::{PI, TAU};

use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::prelude::*;
use shared::{Arena, Direction, IsAlive, Player, SimParams, SpeedMult};

use super::smooth::{OwnRider, Rendered};
use super::spectate::Spectator;
use crate::tui::UiCamera;

/// World units visible vertically at the focus point of the follow camera.
pub(super) const CAMERA_VIEW_HEIGHT: f32 = 800.0;
/// Angle of the view from straight down, in degrees (0 = top-down).
const CAMERA_PITCH_DEG: f32 = 35.0;
/// Vertical field of view, in degrees.
const CAMERA_FOV_DEG: f32 = 45.0;
/// Far plane: the tilted view sees past the arena's edge, and the camera
/// stands about a view height away.
const CAMERA_FAR: f32 = 20_000.0;
/// Duration of the camera glide after the rider respawns somewhere else, or
/// after the followed rider changes (spectating).
const RESPAWN_EASE_SECS: f32 = 0.2;
/// How long the camera position takes to settle on the rider (0 = locked to it).
const FOLLOW_SMOOTH_SECS: f32 = 0.15;
/// World units the camera aims ahead of the rider along the view's direction
/// (the chord of `ROTATE_WINDOW`, which does not jump on a turn). It offsets
/// the lag on a straight (speed x smooth time); the leash caps what is left,
/// so a lead past `FOLLOW_MAX_OFFSET` plus that lag changes nothing.
const FOLLOW_LEAD: f32 = 0.0;
/// The camera never lags farther than this behind the rider (a quarter of the
/// view height).
const FOLLOW_MAX_OFFSET: f32 = 200.0;
/// Time constant of the rotation toward the heading (about 3x it to settle).
const ROTATE_SMOOTH_SECS: f32 = 0.42;
/// Fastest the view may turn, in degrees per second.
const ROTATE_MAX_DEG_PER_SEC: f32 = 10.0;
/// How much trail behind the head sets the view's direction, in world units:
/// the straight line from that far back to the head is "the way the rider is
/// going", so a run of quick turns averages out instead of whipping the view.
const ROTATE_WINDOW: f32 = 710.0;
/// Share of the rider's own heading mixed into the chord (0 = chord only), so
/// the nose stays roughly up.
const ROTATE_HEADING_MIX: f32 = 0.0;
/// How long a rider must stay dead before the camera moves on to a living one
/// (a predicted death can still be revoked, and the crash is worth a look).
const SPECTATE_DELAY_SECS: f32 = 2.0;

/// The camera's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct CameraParams {
    pub view_height: f32,
    pub pitch_deg: f32,
    pub fov_deg: f32,
    pub respawn_ease_secs: f32,
    pub rotate_smooth_secs: f32,
    pub rotate_max_deg_per_sec: f32,
    pub rotate_window: f32,
    pub rotate_heading_mix: f32,
    pub follow_smooth_secs: f32,
    pub follow_lead: f32,
    pub follow_max_offset: f32,
    pub spectate_delay_secs: f32,
}

impl Default for CameraParams {
    fn default() -> Self {
        CameraParams {
            view_height: CAMERA_VIEW_HEIGHT,
            pitch_deg: CAMERA_PITCH_DEG,
            fov_deg: CAMERA_FOV_DEG,
            respawn_ease_secs: RESPAWN_EASE_SECS,
            rotate_smooth_secs: ROTATE_SMOOTH_SECS,
            rotate_max_deg_per_sec: ROTATE_MAX_DEG_PER_SEC,
            rotate_window: ROTATE_WINDOW,
            rotate_heading_mix: ROTATE_HEADING_MIX,
            follow_smooth_secs: FOLLOW_SMOOTH_SECS,
            follow_lead: FOLLOW_LEAD,
            follow_max_offset: FOLLOW_MAX_OFFSET,
            spectate_delay_secs: SPECTATE_DELAY_SECS,
        }
    }
}

/// The player's camera choice (Settings, saved).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CameraSettings {
    /// The view turns so the followed rider's heading points up.
    pub rotate: bool,
}

impl CameraParams {
    /// Distance from the focus at which `view_height` fills the screen.
    fn distance(&self) -> f32 {
        self.view_height / (2.0 * (self.fov_deg.to_radians() / 2.0).tan())
    }

    /// The gizmo line width, in pixels, that keeps a line `world` units wide
    /// at any camera distance (perspective gizmos divide it by the depth).
    pub(super) fn gizmo_width(&self, world: f32, viewport_px_height: u32) -> f32 {
        world * viewport_px_height as f32 / (2.0 * (self.fov_deg.to_radians() / 2.0).tan())
    }

    /// The camera's place for a view centred on `focus`, turned by `angle`.
    /// Its up is the view's screen-up on the plane, so pitch 0 stays valid.
    fn place(&self, focus: Vec2, angle: f32) -> Transform {
        let up = Vec3::new(-angle.sin(), angle.cos(), 0.0);
        let pitch = self.pitch_deg.to_radians();
        let focus = focus.extend(0.0);
        let eye = focus + (Vec3::Z * pitch.cos() - up * pitch.sin()) * self.distance();
        Transform::from_translation(eye).looking_at(focus, up)
    }
}

/// The point of the plane the world cameras look at, eased by `follow_player`.
/// Read it for "the view centre", never a camera's transform.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraFocus(pub Vec2);

/// The roll of the world cameras, in radians (0 = north up). Things drawn in
/// the world that must stay upright (name tags) turn against it.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraAngle(pub f32);

/// Register [`CameraParams`], the camera spawn and the projection update.
pub fn add_camera(app: &mut App) {
    app.init_resource::<CameraParams>();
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

fn projection(params: &CameraParams) -> Projection {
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
}

/// The camera position: a critically damped spring chasing the aim (corners of
/// the rider's path become curves, because position and velocity both ease).
/// A glide is an offset on top that fades out: the spring runs underneath from
/// its first frame, so the glide ends at the spring's speed, whatever it is.
#[derive(Default)]
pub struct Follow {
    /// Who the camera followed last frame.
    focus: Option<Entity>,
    pos: Vec2,
    vel: Vec2,
    /// The aim of the last frame.
    aim: Vec2,
    glide_from: Vec2,
    /// Share of the glide still to go, from 1 down to 0.
    glide_left: f32,
}

impl Follow {
    /// Put the spring where it would have settled behind `to`, at its speed.
    fn snap(&mut self, to: Chase, params: &CameraParams) {
        self.pos = to.aim - to.vel * params.follow_smooth_secs.max(0.0);
        self.vel = to.vel;
        self.aim = to.aim;
        self.glide_left = 0.0;
        self.leash(to, params);
    }

    /// Snap to `to`, and ease what is shown over from `shown`.
    fn glide(&mut self, shown: Vec2, to: Chase, params: &CameraParams) {
        self.snap(to, params);
        self.glide_from = shown - self.pos;
        self.glide_left = 1.0;
    }

    /// One frame of the spring, solved exactly for an aim that moved at a
    /// constant speed over the frame: the same path at any frame rate, and
    /// stable for any smooth time. On a straight it settles speed x smooth
    /// time behind the aim.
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

    /// Where the camera is shown, `dt` further into the glide if one runs.
    fn position(&mut self, dt: f32, params: &CameraParams) -> Vec2 {
        self.glide_left = if params.respawn_ease_secs > 0.0 {
            (self.glide_left - dt / params.respawn_ease_secs).max(0.0)
        } else {
            0.0
        };
        self.pos + self.glide_from * smoothstep(self.glide_left)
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
    &'static Direction,
    &'static SpeedMult,
    &'static IsAlive,
    Option<&'static OwnRider>,
);

/// Move the camera with the followed rider's render head: the spectated rider
/// when the local one is dead and someone is being watched, else the local
/// rider. A respawn teleport and a change of followed rider glide, first sight
/// snaps, and with nobody to follow the camera is back on the origin. With
/// rotation on, the view turns to that rider's heading while it lives.
pub fn follow_player(
    time: Res<Time>,
    params: Res<CameraParams>,
    settings: Res<CameraSettings>,
    spectator: Res<Spectator>,
    mut angle: ResMut<CameraAngle>,
    mut focus: ResMut<CameraFocus>,
    arena: Query<&SimParams, With<Arena>>,
    riders: Query<Followable, With<Player>>,
    mut camera: Query<&mut Transform, (With<Camera3d>, Without<UiCamera>)>,
    mut follow: Local<Follow>,
) {
    let shown = focus.0;
    let own = riders.iter().find(|(.., own)| own.is_some());
    let watched = spectator
        .target()
        .and_then(|target| riders.get(target).ok());
    let dt = time.delta_secs();

    // Where to turn the view; `None` holds it as it is.
    let mut forward = None;
    let at = if let Some((entity, rendered, direction, speed, alive, own)) = watched.or(own) {
        if !rendered.is_finite() {
            return;
        }
        let heading = view_heading(
            &rendered.trail,
            rendered.heading(direction.0),
            params.rotate_window,
            params.rotate_heading_mix,
        );
        // The dead have no trail, so no way to face: the crash is watched as is.
        forward = alive.0.then_some(heading);
        let base_speed = arena
            .single()
            .map_or(SimParams::DEFAULT.base_speed, |sim| sim.base_speed);
        // The velocity comes from the sim: the drawn head's own jumps on
        // rollback corrections, and the aim's swings with the lead.
        let chase = Chase {
            aim: rendered.head + heading * params.follow_lead,
            head: rendered.head,
            vel: direction.0 * speed.0 * base_speed,
        };
        match follow.focus.replace(entity) {
            None => follow.snap(chase, &params),
            Some(last) if last != entity || own.is_some_and(OwnRider::teleported) => {
                follow.glide(shown, chase, &params);
            }
            Some(_) => follow.step(chase, dt, &params),
        }
        follow.position(dt, &params)
    } else {
        *follow = Follow::default();
        Vec2::ZERO
    };

    // The view turns to the heading when on; back to north when switched off.
    let goal = if settings.rotate {
        forward.map(roll_for)
    } else {
        Some(0.0)
    };
    if let Some(goal) = goal {
        let rolled = approach_angle(
            angle.0,
            goal,
            dt,
            params.rotate_smooth_secs,
            params.rotate_max_deg_per_sec.to_radians(),
        );
        if rolled != angle.0 {
            angle.0 = rolled;
        }
    }
    if focus.0 != at {
        focus.0 = at;
    }
    let placed = params.place(at, angle.0);
    for mut transform in &mut camera {
        *transform = placed;
    }
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
