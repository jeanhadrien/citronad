//! Follow camera: setup + per-frame tracking, with an optional rotation that
//! puts the followed rider's heading at the top of the screen.

use std::f32::consts::{PI, TAU};

use bevy::camera::ScalingMode;
use bevy::prelude::*;
use shared::{Direction, Player};

use super::layers::{CAMERA_FAR, CAMERA_Z};
use super::smooth::{OwnRider, Rendered};
use super::spectate::Spectator;
use crate::tui::UiCamera;

/// Vertical world-units visible in the follow camera.
pub(super) const CAMERA_VIEW_HEIGHT: f32 = 800.0;
/// Duration of the camera glide after the rider respawns somewhere else, or
/// after the followed rider changes (spectating).
const RESPAWN_EASE_SECS: f32 = 0.2;
/// How long the camera position takes to settle on the rider (0 = locked to it).
const FOLLOW_SMOOTH_SECS: f32 = 0.15;
/// Spring damping of the position: 1 settles without overshoot, below 1 swings.
const FOLLOW_DAMPING: f32 = 1.0;
/// World units the camera aims ahead of the rider along its way, which cancels
/// the lag on a straight (about speed x smooth time).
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
    pub respawn_ease_secs: f32,
    pub rotate_smooth_secs: f32,
    pub rotate_max_deg_per_sec: f32,
    pub rotate_window: f32,
    pub rotate_heading_mix: f32,
    pub follow_smooth_secs: f32,
    pub follow_damping: f32,
    pub follow_lead: f32,
    pub follow_max_offset: f32,
    pub spectate_delay_secs: f32,
}

impl Default for CameraParams {
    fn default() -> Self {
        CameraParams {
            view_height: CAMERA_VIEW_HEIGHT,
            respawn_ease_secs: RESPAWN_EASE_SECS,
            rotate_smooth_secs: ROTATE_SMOOTH_SECS,
            rotate_max_deg_per_sec: ROTATE_MAX_DEG_PER_SEC,
            rotate_window: ROTATE_WINDOW,
            rotate_heading_mix: ROTATE_HEADING_MIX,
            follow_smooth_secs: FOLLOW_SMOOTH_SECS,
            follow_damping: FOLLOW_DAMPING,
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

/// The roll of the world cameras, in radians (0 = north up). Things drawn in
/// the world that must stay upright (name tags) turn against it.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraAngle(pub f32);

/// Register [`CameraParams`], the camera spawn and the projection update.
pub fn add_camera(app: &mut App) {
    app.init_resource::<CameraParams>();
    app.init_resource::<CameraSettings>();
    app.init_resource::<CameraAngle>();
    app.add_systems(Startup, setup_camera);
    app.add_systems(Update, apply_camera_params);
}

/// Spawn a 2D orthographic follow camera centred on the origin.
pub fn setup_camera(mut commands: Commands, params: Res<CameraParams>) {
    commands.spawn((
        Camera2d,
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::FixedVertical {
                viewport_height: params.view_height,
            },
            far: CAMERA_FAR,
            ..OrthographicProjection::default_2d()
        }),
        Transform::from_xyz(0.0, 0.0, CAMERA_Z),
    ));
}

/// A changed `view_height` rewrites the projection of every world camera (the
/// fog adds two more, copied from the main one).
pub fn apply_camera_params(
    params: Res<CameraParams>,
    mut cameras: Query<&mut Projection, (With<Camera2d>, Without<UiCamera>)>,
) {
    if !params.is_changed() {
        return;
    }
    for mut projection in &mut cameras {
        if let Projection::Orthographic(ortho) = &mut *projection {
            ortho.scaling_mode = ScalingMode::FixedVertical {
                viewport_height: params.view_height,
            };
        }
    }
}

/// Glide in progress after a respawn teleport or a change of followed rider,
/// and the spring the camera position rides on the rest of the time.
#[derive(Default)]
pub struct RespawnEase {
    from: Vec2,
    left: f32,
    /// Who the camera followed last frame.
    focus: Option<Entity>,
    spring: Spring,
}

/// Longest step the spring integrates in one go (stable for any stiffness the
/// workbench allows; a slow frame is split into several).
const SPRING_STEP: f32 = 1.0 / 240.0;
/// Most sub-steps in a frame (a stalled frame must not spin).
const SPRING_MAX_STEPS: u32 = 32;

/// The camera position as a damped spring chasing the aim: corners of the
/// rider's path become curves, because position and velocity both ease.
#[derive(Default)]
struct Spring {
    pos: Vec2,
    vel: Vec2,
    /// Placed on the first frame (it snaps there instead of flying in).
    seeded: bool,
}

impl Spring {
    /// One frame toward `aim`; `rider` is where the leash is anchored.
    fn follow(&mut self, aim: Vec2, rider: Vec2, dt: f32, params: &CameraParams) {
        if !self.seeded || params.follow_smooth_secs <= 0.0 || !dt.is_finite() {
            *self = Spring {
                pos: aim,
                vel: Vec2::ZERO,
                seeded: true,
            };
            return;
        }
        // Critically damped when `damping` is 1; settles in about the smooth time.
        let omega = 2.0 / params.follow_smooth_secs;
        let zeta = params.follow_damping.max(0.0);
        let steps = ((dt / SPRING_STEP).ceil() as u32).clamp(1, SPRING_MAX_STEPS);
        let h = dt / steps as f32;
        for _ in 0..steps {
            let accel = (aim - self.pos) * (omega * omega) - self.vel * (2.0 * zeta * omega);
            self.vel += accel * h;
            self.pos += self.vel * h;
        }
        // The leash: never farther from the rider than `follow_max_offset`.
        let off = self.pos - rider;
        let max = params.follow_max_offset.max(0.0);
        if off.length_squared() > max * max
            && let Some(out) = off.try_normalize()
        {
            self.pos = rider + out * max;
            self.vel -= out * self.vel.dot(out).max(0.0);
        }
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
    Option<&'static OwnRider>,
);

/// Lock the camera to the followed rider's render head (the same value the
/// body is drawn at, so it never jitters against it): the spectated rider when
/// the local one is dead and someone is being watched, else the local rider.
/// A respawn teleport and a change of followed rider are eased; death, resync
/// and first sight snap. With rotation on, the view turns to that rider's
/// heading.
pub fn follow_player(
    time: Res<Time>,
    params: Res<CameraParams>,
    settings: Res<CameraSettings>,
    spectator: Res<Spectator>,
    mut angle: ResMut<CameraAngle>,
    riders: Query<Followable, With<Player>>,
    mut camera: Query<&mut Transform, (With<Camera2d>, Without<UiCamera>)>,
    mut ease: Local<RespawnEase>,
) {
    let own = riders.iter().find(|rider| rider.3.is_some());
    let watched = spectator
        .target()
        .and_then(|target| riders.get(target).ok());
    let focus = watched.or(own);
    let (target, heading, teleported, entity) = match focus {
        Some((_, rendered, _, _)) if !rendered.is_finite() => return,
        Some((entity, rendered, direction, own)) => (
            rendered.head,
            Some(view_heading(
                &rendered.trail,
                rendered.heading(direction.0),
                params.rotate_window,
                params.rotate_heading_mix,
            )),
            own.is_some_and(OwnRider::teleported),
            Some(entity),
        ),
        None => (Vec2::ZERO, None, false, None),
    };
    // One position for every camera (fog adds more), eased from the first.
    let Some(shown) = camera.iter().next().map(|t| t.translation.truncate()) else {
        return;
    };
    let switched = ease.focus.is_some() && entity.is_some() && ease.focus != entity;
    ease.focus = entity;
    if (teleported || switched) && params.respawn_ease_secs > 0.0 {
        ease.from = shown;
        ease.left = params.respawn_ease_secs;
    }
    // The point the camera chases: the rider, a little ahead along its way.
    let aim = target + heading.unwrap_or(Vec2::ZERO) * params.follow_lead;
    let dt = time.delta_secs();
    let at = if ease.left > 0.0 {
        // A glide: the spring starts from wherever it ends.
        ease.left = (ease.left - dt).max(0.0);
        let progress = 1.0 - ease.left / params.respawn_ease_secs;
        ease.spring = Spring {
            pos: ease.from.lerp(aim, smoothstep(progress)),
            vel: Vec2::ZERO,
            seeded: true,
        };
        ease.spring.pos
    } else {
        ease.spring.follow(aim, target, dt, &params);
        ease.spring.pos
    };

    // The view turns to the heading when on; back to north when switched off.
    let goal = match (settings.rotate, heading) {
        (true, Some(heading)) => roll_for(heading),
        (true, None) => angle.0,
        (false, _) => 0.0,
    };
    let rolled = approach_angle(
        angle.0,
        goal,
        time.delta_secs(),
        params.rotate_smooth_secs,
        params.rotate_max_deg_per_sec.to_radians(),
    );
    if rolled != angle.0 {
        angle.0 = rolled;
    }
    let rotation = Quat::from_rotation_z(angle.0);
    for mut transform in &mut camera {
        transform.translation.x = at.x;
        transform.translation.y = at.y;
        transform.rotation = rotation;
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
            follow_damping: 1.0,
            follow_max_offset: 1000.0,
            ..CameraParams::default()
        };
        let mut spring = Spring::default();
        spring.follow(Vec2::ZERO, Vec2::ZERO, 1.0 / 60.0, &params);
        assert_eq!(spring.pos, Vec2::ZERO, "the first frame snaps");
        let goal = Vec2::new(100.0, 0.0);
        let mut peak = 0.0_f32;
        for _ in 0..240 {
            spring.follow(goal, goal, 1.0 / 60.0, &params);
            peak = peak.max(spring.pos.x);
        }
        assert!((spring.pos.x - 100.0).abs() < 0.5, "{}", spring.pos);
        assert!(peak <= 100.01, "critically damped never overshoots: {peak}");
        // The leash holds the camera near a rider that ran far ahead.
        let tight = CameraParams {
            follow_max_offset: 20.0,
            ..params.clone()
        };
        spring.follow(
            Vec2::new(5000.0, 0.0),
            Vec2::new(5000.0, 0.0),
            1.0 / 60.0,
            &tight,
        );
        assert!(spring.pos.distance(Vec2::new(5000.0, 0.0)) <= 20.01);
        // Zero smoothing is the old locked camera.
        let locked = CameraParams {
            follow_smooth_secs: 0.0,
            ..params
        };
        spring.follow(
            Vec2::new(7.0, 3.0),
            Vec2::new(7.0, 3.0),
            1.0 / 60.0,
            &locked,
        );
        assert_eq!(spring.pos, Vec2::new(7.0, 3.0));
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
