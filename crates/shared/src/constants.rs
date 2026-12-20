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

pub const BASE_SPEED: f32 = 150.0;
pub const BASE_RUBBER: f32 = 120.0;
/// Width of the rubber zone in front of a rider (the contact flag). Where the
/// approach starts braking (about `v / k`, `physics::braking_gap`; widest at
/// the speed cap: 18 units at 120 Hz) stays below it, so this is the width at
/// every speed.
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
pub const GRIND_ACCEL_PER_SEC: f32 = 0.5;
/// Rate (per second) the cruise speed's excess over 1.0 fades.
pub const SPEED_DECAY_PER_SEC: f32 = 0.8;
/// Rate (per second) a cruise speed below 1.0 (turn penalty) recovers.
pub const SPEED_RECOVER_PER_SEC: f32 = 5.0;
pub const GRIND_ACCEL: f32 = GRIND_ACCEL_PER_SEC * TICK_SECS;
pub const SPEED_DECAY: f32 = SPEED_DECAY_PER_SEC * TICK_SECS;
pub const SPEED_RECOVER: f32 = SPEED_RECOVER_PER_SEC * TICK_SECS;
/// Cruise speed is multiplied by this on every executed turn.
pub const TURN_SPEED_FACTOR: f32 = 0.98;
/// Minimum speed: no slowdown (turn penalty, brake) takes the cruise speed
/// below it, so spamming turns cannot stall a rider. A cruise already below
/// stays where it is.
pub const MIN_SPEED_MULT: f32 = 0.3;
/// Default shortest time between two executed turns of one rider. A room may
/// set another; the room carries it in ticks (`TurnInterval::from_secs`, rounded
/// up, so it holds whatever `TICK_HZ` is).
pub const MIN_TURN_INTERVAL_SECS: f64 = 0.03;

// --- Rubber: a scarce panic buffer ----------------------------------------

/// Rate `k` (per second) of the rubber approach: a rider cruising at `v`
/// rides at full speed down to a gap of about `v / k` (5 units at base speed;
/// a tick brakes a little later, `physics::braking_gap`), then closes it at
/// `k² g² / v`, so the gap is `(v / k) / (1 + k t)`: it keeps moving towards
/// the obstacle and never reaches it (0.12 units after 1 s, 0.001 after
/// 2 min). The same at every tick rate (`physics::approach_step`).
pub const RUBBER_APPROACH_PER_SEC: f32 = 40.0;
/// `k * dt` at `TICK_HZ`, what the physics reads.
pub const RUBBER_APPROACH: f32 = RUBBER_APPROACH_PER_SEC * TICK_SECS;
/// Rubber lost per unit of distance not travelled, at base speed; scaled by
/// `2 / (1 + cruise)` so faster riders pay less per unit but still die sooner.
/// Pinned, a rider loses its whole step each tick: `BASE_RUBBER` lasts
/// `BASE_RUBBER / (RUBBER_COST * step)` ticks at base speed (40), a few more
/// with regen (about 43), and 2/3 of that at the 3.0x cap (three times the
/// step at half the price: about 28).
pub const RUBBER_COST: f32 = 1.8;
/// Rubber regained per second is `(BASE_RUBBER - rubber + RUBBER_REGEN_FLOOR) * this`,
/// once `RUBBER_REGEN_DELAY_SECS` has elapsed since the last tick with lost
/// distance (grinding included): proportional to what is missing, so a burned
/// rider bounces back quickly and small scrapes top off slowly.
pub const RUBBER_REGEN_PER_SEC: f32 = 0.3;
/// Keeps a nearly full rider finishing its recovery (regen is proportional to
/// `missing + floor`): 8 rubber is about 1.5 ticks of drain at the wall.
pub const RUBBER_REGEN_FLOOR: f32 = 8.0;
/// Seconds without losing distance before rubber starts regenerating again.
pub const RUBBER_REGEN_DELAY_SECS: f32 = 0.15;
pub const RUBBER_REGEN: f32 = RUBBER_REGEN_PER_SEC * TICK_SECS;

// --- Brake: a held slowdown paid from a tank -------------------------------
//
// While braking, the cruise speed loses `BRAKE_DECEL_PER_SEC` on top of the
// grind and the pull toward 1.0, never below `MIN_SPEED_MULT`. The brake tank
// runs from 0 (empty) to 1 (full).

/// Cruise speed (x BASE_SPEED) the brake takes off per second, the same at
/// every speed. 0 = a room without a brake.
pub const BRAKE_DECEL_PER_SEC: f32 = 3.0;
/// Share of the brake tank braking uses per second.
pub const BRAKE_DRAIN_PER_SEC: f32 = 0.5;
/// Share of the brake tank refilled per second while the brake is released.
pub const BRAKE_REFILL_PER_SEC: f32 = 0.25;

// --- On foot: a dead rider's soldier (docs/specs/gameplay/soldier.md) -----

/// Top speed of a soldier on the arena floor, units per second: a third of the
/// base speed, so a rider always outruns one and a soldier in the middle of the
/// default arena is about 10 s from a wall.
pub const WALK_SPEED: f32 = 50.0;
/// How long a soldier waits before firing again after hitting a rider.
pub const RELOAD_DURATION_SECS: f32 = 5.0;
/// Body of a soldier: it stays this far from walls and trails, a rider's head
/// this close splats it, a shot this close hits it.
pub const SOLDIER_RADIUS: f32 = 4.0;
/// Body of a rider for a shot: a ray this close to its head hits it.
pub const RIDER_RADIUS: f32 = 6.0;
/// How high walls and trails stand for a shot: a ray passing over them flies
/// on.
pub const TRAIL_HEIGHT: f32 = 10.0;
/// How high a rider's body stands for a shot (the lightcycle model's height).
pub const RIDER_HEIGHT: f32 = 10.0;
/// How high a soldier's body stands for a shot: under a trail's top.
pub const SOLDIER_HEIGHT: f32 = 8.0;
/// Height of a soldier's eye, where its view and its shots start.
pub const EYE_HEIGHT: f32 = 7.0;
