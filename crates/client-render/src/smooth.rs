//! Render state, kept apart from simulation state.
//!
//! The sim ticks at 120 Hz in `FixedUpdate`, frames land anywhere between
//! ticks. Nothing here touches sim components: each rider gets a [`Rendered`]
//! pose (head + trail polyline) that the draw systems and the camera read.
//!
//! * Own rider: the head is interpolated between the last two ticks (one tick
//!   of visual delay, no extrapolation). A rollback correction does not jump:
//!   the drawn head lags behind the corrected sim head along the trail (by
//!   exactly the correction: predicted vs corrected head at the same tick) and
//!   catches up within about 100 ms. Anything that is not a plain correction
//!   (respawn, death, first sight) snaps; a timeline resync only drops the lag.
//! * Opponents: the replicated `Trail` holds corners only and `Pose` steps
//!   tick to tick, so the trail is rebuilt from the two confirmed snapshots
//!   around the interpolation time and its head slides between them
//!   (`shared::polyline::interpolate_trail`); the body is drawn from its head.
//! * Local game: the human is the own rider (no rollback, so no lag); every
//!   other rider is `Stepped`: the head lerped between its last two ticks with
//!   the fixed overstep (`TickLerp`, the own rider's lerp), the trail as simulated.

use bevy::math::DVec2;
use bevy::prelude::*;
pub use client_core::play::Rendered;
use client_core::play::{LocalRider, PlayMode};
use lightyear::prelude::{
    ConfirmedHistory, InterpolationSystems, InterpolationTimeline, LocalTimelineShift,
    NetworkTimeline, RollbackSystems, Tick, interpolation_fraction,
};
use shared::polyline::{arc_to_end, interpolate_trail, truncate_back};
use shared::{Arena, Life, LifeGeneration, Pose, Rider, SimParams, Trail};

/// Time constant of the rollback-correction catch-up (4x it is about 100 ms).
const LAG_DECAY_SECS: f32 = 0.025;
/// Below this the remaining lag is dropped.
const LAG_EPSILON: f32 = 0.05;
/// Safety net: never trail the sim head by more than a few ticks of travel.
const MAX_LAG: f32 = 40.0;
/// How far from a trail a predicted head may be and still count as "on" it.
const ON_TRAIL_TOLERANCE: f32 = 2.0;
/// A respawn farther than this from the old head is a teleport (camera eases).
const TELEPORT_DISTANCE: f32 = 50.0;

/// The render smoothing's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct SmoothParams {
    #[reflect(@0.001..=0.5)]
    pub lag_decay_secs: f32,
    #[reflect(@0.0..=1.0)]
    pub lag_epsilon: f32,
    #[reflect(@0.0..=200.0)]
    pub max_lag: f32,
    #[reflect(@0.0..=10.0)]
    pub on_trail_tolerance: f32,
    #[reflect(@0.0..=400.0)]
    pub teleport_distance: f32,
}

impl Default for SmoothParams {
    fn default() -> Self {
        SmoothParams {
            lag_decay_secs: LAG_DECAY_SECS,
            lag_epsilon: LAG_EPSILON,
            max_lag: MAX_LAG,
            on_trail_tolerance: ON_TRAIL_TOLERANCE,
            teleport_distance: TELEPORT_DISTANCE,
        }
    }
}

/// Ordering: render state is built after the fixed loop, before anything draws.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum RenderSet {
    State,
    Draw,
}

// `LocalRider` alone marks mine: a predicted rider online, the human of a local
// game (which has no `Predicted`).
type LocalPlayer = (With<Rider>, With<LocalRider>);
type OtherPlayer = (With<Rider>, Without<LocalRider>);
type SteppedPlayer = OtherPlayer;

/// The sim trail as is, with the rider at `head` (snaps, opponents' fallback).
/// Fills the existing buffer.
fn snap_rendered(rendered: &mut Rendered, trail: &Trail, head: DVec2, cap: f32) {
    rendered.head = head.as_vec2();
    trail.points_f32_into(head, cap, &mut rendered.trail);
}

/// The head of a rider the fixed ticks step in this world: its position at the
/// start and end of the last tick, drawn at the fixed clock's overstep between
/// them (one tick of visual delay, no extrapolation). Shared by the own rider
/// and by riders a local game steps.
#[derive(Clone, Copy)]
pub(crate) struct TickLerp {
    tick_start: Vec2,
    prev: Vec2,
    curr: Vec2,
}

impl TickLerp {
    pub(crate) fn at(position: Vec2) -> Self {
        Self {
            tick_start: position,
            prev: position,
            curr: position,
        }
    }

    /// Before a tick: where the rider stands.
    pub(crate) fn begin_tick(&mut self, position: Vec2) {
        self.tick_start = position;
    }

    /// After a tick: the tick that just ran is `prev` to `position`.
    pub(crate) fn end_tick(&mut self, position: Vec2) {
        self.prev = self.tick_start;
        self.curr = position;
    }

    /// The head `fraction` (0 to 1) of the way through the last tick.
    pub(crate) fn head(&self, fraction: f32) -> Vec2 {
        self.prev.lerp(self.curr, fraction)
    }
}

/// A rider that is not mine but is stepped in this world (a local game): no
/// replicated history to interpolate, so it is drawn between its last two
/// ticks like the own rider, without the rollback correction.
///
/// The life is the generation when the rider has one (humans) and its
/// alive flag: a local game's bots carry no generation (nothing on a wire
/// names their lives), so for them a death or a respawn is the alive flag
/// changing.
#[derive(Component)]
pub struct Stepped {
    tick: TickLerp,
    life: (Option<LifeGeneration>, bool),
}

/// Smoothing state of the locally controlled rider.
#[derive(Component)]
pub struct OwnRider {
    tick: TickLerp,
    /// Arc length the drawn head trails the sim head by.
    lag: f32,
    /// Sim head (`tick.curr`) as predicted just before a rollback started.
    predicted_before_rollback: Vec2,
    life: (Option<LifeGeneration>, bool),
    teleported: bool,
}

impl OwnRider {
    fn new(position: Vec2, life: (Option<LifeGeneration>, bool)) -> Self {
        Self {
            tick: TickLerp::at(position),
            lag: 0.0,
            predicted_before_rollback: position,
            life,
            teleported: false,
        }
    }

    /// True on the frame the rider was placed somewhere new (respawn).
    pub(super) fn teleported(&self) -> bool {
        self.teleported
    }
}

/// How far the corrected head moved ahead of where the head was predicted at
/// the same tick, measured along the corrected trail. `None` when the
/// predicted head is no longer on the trail or sits ahead of it: snap.
/// The trail cap of the round: the replicated `SimParams` of the arena (it
/// changes only while every trail is empty), the compiled default before the
/// arena has arrived.
fn trail_cap(arena: &Query<&SimParams, With<Arena>>) -> f32 {
    arena
        .single()
        .map_or(SimParams::DEFAULT.trail_max_length, |p| p.trail_max_length)
}

fn correction_lag(corrected_trail: &[Vec2], predicted: Vec2, p: &SmoothParams) -> Option<f32> {
    arc_to_end(corrected_trail, predicted, p.on_trail_tolerance)
        .map(|arc| if arc < p.lag_epsilon { 0.0 } else { arc })
}

/// Frame-rate independent decay of the correction lag.
fn decay_lag(lag: f32, dt: f32, p: &SmoothParams) -> f32 {
    let lag = lag * (-dt / p.lag_decay_secs).exp();
    if lag < p.lag_epsilon { 0.0 } else { lag }
}

/// Move the last point of the sim trail in `trail` to `head`, then cut `lag`
/// off the end. Returns the drawn head.
fn draw_head(trail: &mut Vec<Vec2>, head: Vec2, lag: f32) -> Vec2 {
    match trail.last_mut() {
        Some(last) => *last = head,
        None => trail.push(head),
    }
    truncate_back(trail, lag);
    trail.last().copied().unwrap_or(head)
}

pub fn add_smoothing(app: &mut App) {
    app.init_resource::<SmoothParams>();
    app.configure_sets(Update, RenderSet::State.before(RenderSet::Draw));
    app.add_systems(FixedPreUpdate, remember_tick_start);
    // Rollback re-runs FixedMain too, so its last tick leaves prev/curr on the
    // corrected path and no tick needs skipping. Both rollback systems only
    // run during a rollback: one reads the predicted head before the state is
    // reset, the other compares it with the corrected head afterwards.
    app.add_systems(FixedPostUpdate, record_tick);
    app.add_systems(
        PreUpdate,
        (
            // Once per frame, before this frame's corrections are added.
            decay_lags.before(RollbackSystems::Check),
            capture_predicted_head.in_set(RollbackSystems::RemoveDisable),
            measure_correction.in_set(RollbackSystems::EndRollback),
        ),
    );
    app.add_observer(drop_lag_on_resync);
    // Others: interpolated from the replicated history online, stepped
    // between ticks in a local game.
    let local = in_state(PlayMode::Local);
    // A replay writes `Rendered` itself (`client_session::viewer`).
    let replay = in_state(PlayMode::Replay);
    app.add_systems(
        Update,
        (
            update_own_riders,
            update_other_riders
                .after(InterpolationSystems::Interpolate)
                .run_if(not(local.clone().or_else(replay))),
            update_stepped_riders.run_if(local),
        )
            .in_set(RenderSet::State),
    );
}

fn remember_tick_start(
    mut own: Query<(&Pose, &mut OwnRider)>,
    mut stepped: Query<(&Pose, &mut Stepped)>,
) {
    for (pose, mut own) in &mut own {
        own.tick.begin_tick(pose.pos_f32());
    }
    for (pose, mut stepped) in &mut stepped {
        stepped.tick.begin_tick(pose.pos_f32());
    }
}

fn record_tick(mut own: Query<(&Pose, &mut OwnRider)>, mut stepped: Query<(&Pose, &mut Stepped)>) {
    for (pose, mut own) in &mut own {
        own.tick.end_tick(pose.pos_f32());
    }
    for (pose, mut stepped) in &mut stepped {
        stepped.tick.end_tick(pose.pos_f32());
    }
}

fn decay_lags(time: Res<Time>, params: Res<SmoothParams>, mut riders: Query<&mut OwnRider>) {
    for mut own in &mut riders {
        own.lag = decay_lag(own.lag, time.delta_secs(), &params);
    }
}

fn capture_predicted_head(mut riders: Query<&mut OwnRider>) {
    for mut own in &mut riders {
        own.predicted_before_rollback = own.tick.curr;
    }
}

/// Runs after the re-simulation: `curr` is now the corrected head of the same
/// tick the prediction had reached, so the difference is the correction alone.
fn measure_correction(
    params: Res<SmoothParams>,
    arena: Query<&SimParams, With<Arena>>,
    mut riders: Query<(&Trail, &Pose, &mut OwnRider)>,
) {
    let cap = trail_cap(&arena);
    for (trail, pose, mut own) in &mut riders {
        let corrected = trail.points_f32(pose.position, cap);
        own.lag = match correction_lag(&corrected, own.predicted_before_rollback, &params) {
            Some(correction) => (own.lag + correction).min(params.max_lag),
            None => 0.0,
        };
    }
}

/// A timeline resync only renumbers ticks; positions stay valid, so the
/// pending correction is dropped and nothing else changes.
fn drop_lag_on_resync(_: On<LocalTimelineShift>, mut riders: Query<&mut OwnRider>) {
    for mut own in &mut riders {
        own.lag = 0.0;
    }
}

fn update_own_riders(
    mut commands: Commands,
    fixed: Res<Time<Fixed>>,
    params: Res<SmoothParams>,
    arena: Query<&SimParams, With<Arena>>,
    mut riders: Query<
        (
            Entity,
            &Pose,
            &Trail,
            &Life,
            Option<&mut OwnRider>,
            Option<&mut Rendered>,
        ),
        LocalPlayer,
    >,
) {
    let cap = trail_cap(&arena);
    for (entity, pose, trail, life, own, rendered) in &mut riders {
        let (position, alive) = (pose.position, life.alive);
        let life = (life.generation, alive);
        let (Some(mut own), Some(mut rendered)) = (own, rendered) else {
            let mut first = Rendered::default();
            snap_rendered(&mut first, trail, position, cap);
            commands
                .entity(entity)
                .insert((OwnRider::new(pose.pos_f32(), life), first));
            continue;
        };

        let teleported = life.0 != own.life.0
            && rendered.head.distance(pose.pos_f32()) > params.teleport_distance;
        // Still on its anchor: just placed, maybe in the same frame as a retire.
        if own.life != life || !alive || trail.0 == [position] {
            *own = OwnRider::new(pose.pos_f32(), life);
            own.teleported = teleported;
            snap_rendered(&mut rendered, trail, position, cap);
            continue;
        }
        own.teleported = false;

        let head = own.tick.head(fixed.overstep_fraction());
        trail.points_f32_into(position, cap, &mut rendered.trail);
        rendered.head = draw_head(&mut rendered.trail, head, own.lag);
    }
}

/// Riders of a local game other than mine: the head between their last two
/// ticks, the trail as the sim has it. A new life (respawn, death) snaps.
fn update_stepped_riders(
    mut commands: Commands,
    fixed: Res<Time<Fixed>>,
    arena: Query<&SimParams, With<Arena>>,
    mut riders: Query<
        (
            Entity,
            &Pose,
            &Trail,
            &Life,
            Option<&mut Stepped>,
            Option<&mut Rendered>,
        ),
        SteppedPlayer,
    >,
) {
    let cap = trail_cap(&arena);
    for (entity, pose, trail, life, stepped, rendered) in &mut riders {
        let (position, alive) = (pose.position, life.alive);
        let life = (life.generation, alive);
        let (Some(mut stepped), Some(mut rendered)) = (stepped, rendered) else {
            let mut first = Rendered::default();
            snap_rendered(&mut first, trail, position, cap);
            commands.entity(entity).insert((
                Stepped {
                    tick: TickLerp::at(pose.pos_f32()),
                    life,
                },
                first,
            ));
            continue;
        };
        // Still on its anchor: just placed, maybe in the same frame as a retire.
        if stepped.life != life || !alive || trail.0 == [position] {
            *stepped = Stepped {
                tick: TickLerp::at(pose.pos_f32()),
                life,
            };
            snap_rendered(&mut rendered, trail, position, cap);
            continue;
        }
        let head = stepped.tick.head(fixed.overstep_fraction());
        trail.points_f32_into(position, cap, &mut rendered.trail);
        rendered.head = draw_head(&mut rendered.trail, head, 0.0);
    }
}

fn update_other_riders(
    mut commands: Commands,
    timeline: Option<Res<InterpolationTimeline>>,
    arena: Query<&SimParams, With<Arena>>,
    mut riders: Query<
        (
            Entity,
            &Pose,
            &Trail,
            Option<&ConfirmedHistory<Pose>>,
            Option<&ConfirmedHistory<Trail>>,
            Option<&mut Rendered>,
        ),
        OtherPlayer,
    >,
) {
    let now = timeline.map(|timeline| (timeline.tick(), timeline.overstep().to_f32()));
    let cap = trail_cap(&arena);
    for (entity, pose, trail, heads, trails, rendered) in &mut riders {
        let interpolated = match (now, heads, trails) {
            (Some((tick, overstep)), Some(heads), Some(trails)) => {
                interpolated_points(heads, trails, tick, overstep, cap)
            }
            _ => None,
        };
        let mut fresh = None;
        let rendered = match rendered {
            Some(rendered) => rendered.into_inner(),
            None => fresh.insert(Rendered::default()),
        };
        match interpolated {
            Some(points) => {
                rendered.head = points.last().copied().unwrap_or(pose.pos_f32());
                rendered.trail = points;
            }
            None => snap_rendered(rendered, trail, pose.position, cap),
        }
        if let Some(fresh) = fresh {
            commands.entity(entity).insert(fresh);
        }
    }
}

/// An opponent's trail at the interpolation time `tick + overstep`: rebuilt
/// from the confirmed snapshots just before and after it (corners and head of
/// the same tick), the head sliding along the newer one. Mirrors Lightyear's
/// `InterpolationRegistry::sample` (crate-private): the same bracketing, no
/// extrapolation past the newest snapshot. `None` before the first snapshot.
fn interpolated_points(
    heads: &ConfirmedHistory<Pose>,
    trails: &ConfirmedHistory<Trail>,
    tick: Tick,
    overstep: f32,
    cap: f32,
) -> Option<Vec<Vec2>> {
    let points = |trail: &Trail, head: DVec2| trail.points_f32(head, cap);
    let before = (0..heads.len())
        .take_while(|&i| heads.get_nth_tick(i).is_some_and(|t| t <= tick))
        .last()?;
    let (start_tick, start_head) = heads.get_nth_present(before)?;
    let start = points(trails.get_present(start_tick)?, start_head.position);
    let end = heads
        .get_nth_present(before + 1)
        .and_then(|(end_tick, end_head)| {
            let end = points(trails.get_present(end_tick)?, end_head.position);
            Some((end_tick, end))
        });
    let Some((end_tick, end)) = end else {
        return Some(start);
    };
    let t = interpolation_fraction(start_tick, end_tick, tick, overstep).clamp(0.0, 1.0);
    Some(interpolate_trail(&start, &end, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightyear::prelude::HistoryState;
    const CAP: f32 = SimParams::DEFAULT.trail_max_length;

    fn trail() -> Vec<Vec2> {
        vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0)]
    }

    #[test]
    fn a_pose_with_a_non_finite_point_is_not_drawn() {
        let ok = Rendered {
            head: Vec2::new(100.0, 0.0),
            trail: trail(),
        };
        assert!(ok.is_finite());
        let bad_head = Rendered {
            head: Vec2::NAN,
            trail: trail(),
        };
        let bad_corner = Rendered {
            head: Vec2::ZERO,
            trail: vec![Vec2::ZERO, Vec2::new(f32::INFINITY, 0.0)],
        };
        assert!(!bad_head.is_finite() && !bad_corner.is_finite());
    }

    /// Confirmed opponent snapshots: `(tick, corners, head)`.
    fn histories(
        snapshots: &[(u32, Vec<Vec2>, Vec2)],
    ) -> (ConfirmedHistory<Pose>, ConfirmedHistory<Trail>) {
        let mut heads = ConfirmedHistory::default();
        let mut trails = ConfirmedHistory::default();
        for (tick, corners, head) in snapshots {
            heads.insert_explicit(
                Tick(*tick),
                HistoryState::Updated(Pose::new(head.as_dvec2(), Vec2::X)),
            );
            let corners = corners.iter().map(|c| c.as_dvec2()).collect();
            trails.insert_explicit(Tick(*tick), HistoryState::Updated(Trail(corners)));
        }
        (heads, trails)
    }

    #[test]
    fn opponent_head_slides_through_a_corner_between_snapshots() {
        let (heads, trails) = histories(&[
            (10, vec![Vec2::ZERO], Vec2::new(8.0, 0.0)),
            (
                11,
                vec![Vec2::ZERO, Vec2::new(10.0, 0.0)],
                Vec2::new(10.0, 4.0),
            ),
        ]);
        // 6 units travelled; half of it undone leaves the head at (10, 1).
        let points = interpolated_points(&heads, &trails, Tick(10), 0.5, CAP).unwrap();
        assert_eq!(points.len(), 3);
        assert!(points[2].distance(Vec2::new(10.0, 1.0)) < 1e-3);
        let end = interpolated_points(&heads, &trails, Tick(11), 0.0, CAP).unwrap();
        let newest = trails
            .newest_present()
            .unwrap()
            .1
            .points_f32(DVec2::new(10.0, 4.0), CAP);
        assert_eq!(end, newest);
    }

    #[test]
    fn opponent_respawn_steps_and_a_missing_end_holds() {
        let start = vec![Vec2::ZERO, Vec2::new(8.0, 0.0)];
        let (heads, trails) = histories(&[
            (10, vec![Vec2::ZERO], Vec2::new(8.0, 0.0)),
            (11, vec![Vec2::splat(500.0)], Vec2::splat(500.0)),
        ]);
        assert_eq!(
            interpolated_points(&heads, &trails, Tick(10), 0.9, CAP),
            Some(start.clone())
        );
        let (heads, trails) = histories(&[(10, vec![Vec2::ZERO], Vec2::new(8.0, 0.0))]);
        assert_eq!(
            interpolated_points(&heads, &trails, Tick(12), 0.5, CAP),
            Some(start)
        );
        assert_eq!(
            interpolated_points(&heads, &trails, Tick(9), 0.5, CAP),
            None
        );
    }

    #[test]
    fn a_tick_lerp_slides_over_the_last_tick_and_holds_before_the_first() {
        let mut lerp = TickLerp::at(Vec2::ZERO);
        assert_eq!(lerp.head(0.5), Vec2::ZERO);
        lerp.begin_tick(Vec2::ZERO);
        lerp.end_tick(Vec2::new(4.0, 0.0));
        assert_eq!(lerp.head(0.0), Vec2::ZERO);
        assert_eq!(lerp.head(0.25), Vec2::new(1.0, 0.0));
        assert_eq!(lerp.head(1.0), Vec2::new(4.0, 0.0));
        // The next tick starts where the last ended.
        lerp.begin_tick(Vec2::new(4.0, 0.0));
        lerp.end_tick(Vec2::new(4.0, 4.0));
        assert_eq!(lerp.head(0.5), Vec2::new(4.0, 2.0));
    }

    /// A local game's bot has no life generation (only humans have one):
    /// it is still drawn where the sim has it, and a respawn snaps.
    #[test]
    fn a_stepped_rider_without_a_life_generation_is_drawn_where_it_rides() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(Time::<Fixed>::default());
        let start = DVec2::new(100.0, 50.0);
        let bot = world
            .spawn((
                Rider,
                Pose::new(start, Vec2::X),
                Trail::new(start),
                Life::living(None),
            ))
            .id();
        let rendered = |world: &World| {
            let r = world.get::<Rendered>(bot).unwrap();
            (r.head, r.trail.clone())
        };

        world.run_system_once(update_stepped_riders).unwrap();
        assert_eq!(rendered(&world).0, start.as_vec2());
        // One tick of travel: the head follows, the trail reaches it.
        let moved = start + DVec2::new(5.0, 0.0);
        world.run_system_once(remember_tick_start).unwrap();
        world.get_mut::<Pose>(bot).unwrap().position = moved;
        world.run_system_once(record_tick).unwrap();
        world.run_system_once(update_stepped_riders).unwrap();
        let (head, trail) = rendered(&world);
        assert!(head.distance(start.as_vec2()) <= 5.0 + 1e-3);
        assert!(!trail.is_empty() && head != Vec2::ZERO);

        // Death, then a respawn elsewhere: drawn at the new spot at once.
        world.get_mut::<Life>(bot).unwrap().alive = false;
        world.run_system_once(update_stepped_riders).unwrap();
        world.get_mut::<Life>(bot).unwrap().alive = true;
        let spot = DVec2::new(-300.0, 200.0);
        world
            .entity_mut(bot)
            .insert((Pose::new(spot, Vec2::X), Trail::new(spot)));
        world.run_system_once(update_stepped_riders).unwrap();
        assert_eq!(rendered(&world).0, spot.as_vec2());
    }

    /// A round's retire and placement in one frame: the rider never looks
    /// dead, yet it is drawn on its spawn, not between it and its old head.
    #[test]
    fn a_placement_in_the_frame_of_a_retire_draws_the_rider_on_its_spawn() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(Time::<Fixed>::default());
        let (old, spot) = (DVec2::new(100.0, 50.0), DVec2::new(130.0, 50.0));
        let bot = world
            .spawn((
                Rider,
                Pose::new(old, Vec2::X),
                Trail::new(old - DVec2::X * 40.0),
                Life::living(None),
            ))
            .id();
        world.run_system_once(update_stepped_riders).unwrap();
        world.run_system_once(remember_tick_start).unwrap();
        world
            .entity_mut(bot)
            .insert((Pose::new(spot, Vec2::Y), Trail::new(spot)));
        world.run_system_once(record_tick).unwrap();
        world.run_system_once(update_stepped_riders).unwrap();
        let rendered = world.get::<Rendered>(bot).unwrap();
        assert_eq!(rendered.head, spot.as_vec2());
        assert!(rendered.trail.iter().all(|&p| p == rendered.head));
    }

    #[test]
    fn correction_is_the_arc_from_the_predicted_head_to_the_corrected_one() {
        let lag = correction_lag(&trail(), Vec2::new(90.0, 0.0), &SmoothParams::default()).unwrap();
        assert!((lag - 10.0).abs() < 1e-3);
    }

    #[test]
    fn rollback_without_error_draws_the_plain_interpolated_head() {
        let sim = trail();
        let predicted = sim[1];
        let lag = correction_lag(&sim, predicted, &SmoothParams::default()).unwrap();
        assert_eq!(lag, 0.0);
        let head = Vec2::new(97.5, 0.0);
        let mut out = sim.clone();
        assert_eq!(draw_head(&mut out, head, lag), head);
        assert_eq!(out, vec![sim[0], head]);
    }

    #[test]
    fn lag_cuts_the_drawn_head_back_along_the_trail() {
        let head = draw_head(&mut trail(), Vec2::new(100.0, 0.0), 10.0);
        assert!(head.distance(Vec2::new(90.0, 0.0)) < 1e-3);
    }

    #[test]
    fn sideways_or_overshooting_corrections_snap() {
        let p = SmoothParams::default();
        assert_eq!(correction_lag(&trail(), Vec2::new(90.0, 20.0), &p), None);
        assert_eq!(correction_lag(&trail(), Vec2::new(105.0, 0.0), &p), None);
    }

    #[test]
    fn lag_decays_independent_of_frame_rate() {
        let p = SmoothParams::default();
        let one_step = decay_lag(10.0, 0.032, &p);
        let two_steps = decay_lag(decay_lag(10.0, 0.016, &p), 0.016, &p);
        assert!((one_step - two_steps).abs() < 1e-3);
        assert_eq!(decay_lag(10.0, 1.0, &p), 0.0);
    }
}
