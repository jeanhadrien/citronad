//! Fixed simulation rate, lightcycle physics, arena defaults.
//!
//! Mirrors the JS `GameClock` and gameplay tuning constants.

pub const TICK_HZ: f64 = 120.0;
pub const TICK_SECS: f32 = 1.0 / 120.0;
pub const TICK_MS: f32 = 1000.0 / 120.0;

// `TICK_SECS` and `TICK_MS` stay separate literals (rewriting them as
// expressions could shift their last bit and invalidate every golden), so
// this pins them to `TICK_HZ`.
const _: () = {
    let secs = TICK_SECS as f64 - 1.0 / TICK_HZ;
    let millis = TICK_MS as f64 - 1000.0 / TICK_HZ;
    assert!(
        secs < 1e-9 && secs > -1e-9,
        "TICK_SECS disagrees with TICK_HZ"
    );
    assert!(
        millis < 1e-6 && millis > -1e-6,
        "TICK_MS disagrees with TICK_HZ"
    );
};

pub const BASE_SPEED: f32 = 200.0;
pub const BASE_RUBBER: f32 = 120.0;
/// Width of the rubber zone in front of a rider. The zone a step would widen
/// (`step / RUBBER_APPROACH`, widest at the speed cap) stays below it, so this
/// is the width at every speed.
pub const SLOW_DOWN_DISTANCE: f32 = 30.0;
/// Wall left behind a rider: 10 s of base-speed riding, 1.3x the arena width.
/// Long enough that 2-8 riders keep cutting each other off.
pub const TRAIL_MAX_LENGTH: f32 = 2000.0;
pub const ROTATION_ANGLE: f32 = core::f32::consts::FRAC_PI_2;

/// Arena rectangle (the bots' grids follow its size): 7.5 s across the width
/// at base speed, 2.5 s at the cap.
pub const ARENA_WIDTH: f32 = 1500.0;
pub const ARENA_HEIGHT: f32 = 1100.0;

// --- Speed: grinding is the only way to go faster -------------------------
//
// Armagetron-style inertia: cruise speed `c` (x BASE_SPEED) follows
// `dc = GRIND_ACCEL * grind + (1 - c) * rate` per tick, where `grind` is the
// sum of both side strengths (0..=2) and `rate` pulls `c` back to 1.0
// (`SPEED_DECAY` above, `SPEED_RECOVER` below). The terminal speed is
// `1 + GRIND_ACCEL / SPEED_DECAY * grind`, clamped to `MAX_SPEED_MULT`.

/// Hard ceiling on cruise speed (x BASE_SPEED). Rubber is scaled so a rider
/// stuck at the cap still outlives the turn late window.
pub const MAX_SPEED_MULT: f32 = 3.0;
/// A side obstacle nearer than this pays the full grind strength (1), one at
/// or beyond it nothing: no falloff (0.05 s of base travel).
pub const GRIND_RANGE: f32 = 10.0;
/// Boundary walls pay this fraction of the grind strength a trail would at
/// the same distance, so one side at contact tops out at
/// `1 + GRIND_ACCEL_PER_SEC / SPEED_DECAY_PER_SEC * ARENA_WALL_GRIND`.
pub const ARENA_WALL_GRIND: f32 = 1.0;
/// Own trail only grinds from this many segments behind the head: the excluded
/// legs are the active one and a fresh U-turn's short outbound leg; the
/// approach leg a double-tap U-turn rides back beside does pay.
pub const OWN_GRIND_MIN_FROM_HEAD: usize = 2;
/// Cruise speed gained per second per unit of grind (touching one trail = 1).
pub const GRIND_ACCEL_PER_SEC: f32 = 0.9;
/// Rate (per second) the cruise speed's excess over 1.0 fades.
pub const SPEED_DECAY_PER_SEC: f32 = 0.8;
/// Rate (per second) a cruise speed below 1.0 (turn penalty) recovers.
pub const SPEED_RECOVER_PER_SEC: f32 = 5.0;
pub const GRIND_ACCEL: f32 = GRIND_ACCEL_PER_SEC * TICK_SECS;
pub const SPEED_DECAY: f32 = SPEED_DECAY_PER_SEC * TICK_SECS;
pub const SPEED_RECOVER: f32 = SPEED_RECOVER_PER_SEC * TICK_SECS;
/// Cruise speed is multiplied by this on every executed turn.
pub const TURN_SPEED_FACTOR: f32 = 0.98;
/// Floor of the turn penalty, so spamming turns cannot stall a rider.
pub const MIN_SPEED_MULT: f32 = 0.3;
/// Default shortest time between two executed turns of one rider. A room may
/// set another; riders carry it in ticks (`TurnInterval::from_secs`, rounded
/// up, so it holds whatever `TICK_HZ` is).
pub const MIN_TURN_INTERVAL_SECS: f64 = 0.03;

// --- Rubber: a scarce panic buffer ----------------------------------------

/// In the rubber zone the rider closes this fraction of the remaining gap
/// per tick (Armagetron's `1 - e^(-40 dt)`, as a literal: no `exp` in the sim).
/// The zone is as wide as the step that could not be taken without it
/// (`step / RUBBER_APPROACH`), at least `SLOW_DOWN_DISTANCE`.
pub const RUBBER_APPROACH: f32 = 0.28;
/// Rubber lost per unit of distance not travelled, at base speed; scaled by
/// `2 / (1 + cruise)` so faster riders pay less per unit but still die sooner:
/// ~28 ticks at base, ~18 at the cap, both after contact.
pub const RUBBER_COST: f32 = 1.8;
/// Rubber regained per second is `(rubber + RUBBER_REGEN_FLOOR) * this`,
/// always (also while grinding): proportional to what is left, so a burned
/// rider recovers slowly and a barely scratched one is topped up fast.
pub const RUBBER_REGEN_PER_SEC: f32 = 0.3;
/// Keeps a near-empty rider recovering at all (regen is proportional to
/// `rubber + floor`): 8 rubber is about 1.5 ticks of drain at the wall.
pub const RUBBER_REGEN_FLOOR: f32 = 8.0;
pub const RUBBER_REGEN: f32 = RUBBER_REGEN_PER_SEC * TICK_SECS;

// --- Contact tolerances (physics.rs) ----------------------------------------

/// Slack, in units, for ray/segment contact and collinearity tests.
pub const CONTACT_EPSILON: f32 = 0.0001;
/// How far short of another rider's new trail a crossing stops a rider. It
/// must stay well outside `ray_hit`'s `CONTACT_EPSILON` bands, or a turn from
/// there would read as collinear with that trail and could never escape.
pub const STOP_MARGIN: f32 = 10.0 * CONTACT_EPSILON;
