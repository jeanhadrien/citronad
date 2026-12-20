//! The match physics as data: [`SimParams`] (inputs, on the arena entity) and
//! [`TickParams`] (the same inputs plus every value derived from them, what
//! the physics reads).
//!
//! `constants.rs` keeps the compiled defaults (and fingerprints them in
//! `PROTOCOL_ID`); `SimParams::DEFAULT` is built from them, so a default
//! `TickParams` is bit-identical to the compiled constants (`tests` below).

use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::constants::*;
use crate::protocol::{
    TURN_BATCH_MAX, TURN_LATE_WINDOW_TICKS, TURN_MAX_LEAD_TICKS, TURN_QUEUE_CAP, TURN_RESEND_TICKS,
};
use crate::spawn::{SPAWN_CLEARANCE, SPAWN_FORWARD_SECS, SPAWN_WALL_MARGIN};

/// Every tunable number of the match physics, in the units of
/// `constants.rs`. Lives on the arena entity (`Arena` requires it). Rates are
/// per second; `TickParams::from` turns them into per-tick values.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct SimParams {
    pub base_speed: f32,
    pub max_speed_mult: f32,
    pub min_speed_mult: f32,
    pub turn_speed_factor: f32,
    pub speed_decay_per_sec: f32,
    pub speed_recover_per_sec: f32,
    pub grind_range: f32,
    pub arena_wall_grind: f32,
    pub grind_accel_per_sec: f32,
    /// A `u32` on the wire, a `usize` at use.
    pub own_grind_min_from_head: u32,
    pub base_rubber: f32,
    pub rubber_cost: f32,
    pub rubber_regen_per_sec: f32,
    pub rubber_regen_floor: f32,
    pub rubber_regen_delay_secs: f32,
    pub rubber_approach_per_sec: f32,
    pub slow_down_distance: f32,
    pub trail_max_length: f32,
    pub spawn_clearance: f32,
    pub spawn_forward_secs: f32,
    pub spawn_wall_margin: f32,
    pub brake_decel_per_sec: f32,
    pub brake_drain_per_sec: f32,
    pub brake_refill_per_sec: f32,
    /// A human rider that dies while `Playing` goes on as a soldier (SOL-1).
    /// Read by the match rules, not by the physics.
    pub on_foot: bool,
    /// Soldiers carry a raygun (GUN-1, GUN-2).
    pub raygun: bool,
    pub walk_speed: f32,
    pub reload_duration_secs: f32,
    pub soldier_radius: f32,
    pub rider_radius: f32,
    /// What a shot meets in height: walls and trails, a rider's and a
    /// soldier's body, from the floor; and the eye a soldier sees and fires
    /// from.
    pub trail_height: f32,
    pub rider_height: f32,
    pub soldier_height: f32,
    pub eye_height: f32,
}

impl SimParams {
    /// The compiled defaults, from the named consts.
    pub const DEFAULT: Self = Self {
        base_speed: BASE_SPEED,
        max_speed_mult: MAX_SPEED_MULT,
        min_speed_mult: MIN_SPEED_MULT,
        turn_speed_factor: TURN_SPEED_FACTOR,
        speed_decay_per_sec: SPEED_DECAY_PER_SEC,
        speed_recover_per_sec: SPEED_RECOVER_PER_SEC,
        grind_range: GRIND_RANGE,
        arena_wall_grind: ARENA_WALL_GRIND,
        grind_accel_per_sec: GRIND_ACCEL_PER_SEC,
        own_grind_min_from_head: OWN_GRIND_MIN_FROM_HEAD as u32,
        base_rubber: BASE_RUBBER,
        rubber_cost: RUBBER_COST,
        rubber_regen_per_sec: RUBBER_REGEN_PER_SEC,
        rubber_regen_floor: RUBBER_REGEN_FLOOR,
        rubber_regen_delay_secs: RUBBER_REGEN_DELAY_SECS,
        rubber_approach_per_sec: RUBBER_APPROACH_PER_SEC,
        slow_down_distance: SLOW_DOWN_DISTANCE,
        trail_max_length: TRAIL_MAX_LENGTH,
        spawn_clearance: SPAWN_CLEARANCE,
        spawn_forward_secs: SPAWN_FORWARD_SECS,
        spawn_wall_margin: SPAWN_WALL_MARGIN,
        brake_decel_per_sec: BRAKE_DECEL_PER_SEC,
        brake_drain_per_sec: BRAKE_DRAIN_PER_SEC,
        brake_refill_per_sec: BRAKE_REFILL_PER_SEC,
        // A room plays on foot only when its file says so.
        on_foot: false,
        raygun: true,
        walk_speed: WALK_SPEED,
        reload_duration_secs: RELOAD_DURATION_SECS,
        soldier_radius: SOLDIER_RADIUS,
        rider_radius: RIDER_RADIUS,
        trail_height: TRAIL_HEIGHT,
        rider_height: RIDER_HEIGHT,
        soldier_height: SOLDIER_HEIGHT,
        eye_height: EYE_HEIGHT,
    };
}

impl Default for SimParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The turn timing of a room, in ticks (sub-plan S4 of the workbench). A
/// component on the arena, replicated next to [`SimParams`]. Defaults are the
/// `TURN_*` constants (the compiled defaults satisfy `resend_ticks >
/// late_window_ticks`; a room may not, the client's Match tab only hints).
/// Applied with the room at a break; the server's turn queue and the client's
/// outbox read it from the Arena. `batch_max` bounds the outbox and the
/// server's oversize check only: the wire `TurnBatch` is a plain `Vec`, so
/// there is no structural limit below it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct NetParams {
    /// How far past its intended tick a turn may still execute.
    pub late_window_ticks: u32,
    /// How far ahead of the server's tick a command may be scheduled.
    pub max_lead_ticks: i32,
    /// Buffered turns per rider.
    pub queue_cap: u32,
    /// Most commands in one batch; the client's outbox size.
    pub batch_max: u32,
    /// The client stops repeating a command this many ticks after its stamp.
    pub resend_ticks: u32,
}

/// The default late window (`TURN_LATE_WINDOW_TICKS` at 120 Hz) in seconds.
pub const TURN_LATE_WINDOW_SECS: f64 = 0.1;
/// The default resend span (`TURN_RESEND_TICKS` at 120 Hz) in seconds.
pub const TURN_RESEND_SECS: f64 = 0.4;

impl NetParams {
    /// The defaults of a session running at `hz`: the two durations are the
    /// same seconds at any rate (late window 0.1 s, resend 0.4 s), the counts
    /// and the lead stay as they are. Equal to [`NetParams::DEFAULT`] at 120.
    pub fn at(hz: f64) -> Self {
        let ticks = |secs: f64| (secs * hz).round().max(0.0) as u32;
        Self {
            late_window_ticks: ticks(TURN_LATE_WINDOW_SECS),
            resend_ticks: ticks(TURN_RESEND_SECS),
            ..Self::DEFAULT
        }
    }

    /// The compiled defaults, from the `TURN_*` constants.
    pub const DEFAULT: Self = Self {
        late_window_ticks: TURN_LATE_WINDOW_TICKS,
        max_lead_ticks: TURN_MAX_LEAD_TICKS,
        queue_cap: TURN_QUEUE_CAP as u32,
        batch_max: TURN_BATCH_MAX as u32,
        resend_ticks: TURN_RESEND_TICKS,
    };
}

impl Default for NetParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What the physics reads: the [`SimParams`] inputs the tick needs, the tick
/// length, and the values derived from them. Each derived value is written
/// with the expression and operation order of the code it replaced, so the
/// defaults are bit-identical to the compiled constants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickParams {
    pub tick_secs: f32,
    pub base_speed: f32,
    pub max_speed_mult: f32,
    pub min_speed_mult: f32,
    pub turn_speed_factor: f32,
    pub grind_range: f32,
    pub arena_wall_grind: f32,
    pub own_grind_min_from_head: usize,
    pub base_rubber: f32,
    pub rubber_cost: f32,
    pub rubber_regen_floor: f32,
    /// Ticks without lost distance before rubber starts regenerating.
    pub rubber_regen_delay_ticks: u16,
    /// `rubber_approach_per_sec * tick_secs`: the approach rate `k` times
    /// one tick (`physics::approach_step`).
    pub rubber_approach: f32,
    pub slow_down_distance: f32,
    pub trail_max_length: f32,
    pub grind_accel: f32,
    pub speed_decay: f32,
    pub speed_recover: f32,
    pub rubber_regen: f32,
    /// `base_speed * tick_secs`: one tick at base speed.
    pub base_step: f32,
    /// Bound of the grind both sides can pay at once: `2.1 * max(1, arena_wall_grind)`
    /// (2.1 by default; a wall factor above 1 raises it).
    pub max_grind: f32,
    /// `base_speed * spawn_forward_secs`.
    pub spawn_forward: f32,
    /// Cruise speed the brake takes off in one tick.
    pub brake_decel: f32,
    /// Brake tank used by one tick of braking.
    pub brake_drain: f32,
    /// Brake tank refilled by one tick with the brake released.
    pub brake_refill: f32,
    /// Soldiers may fire.
    pub raygun: bool,
    /// `walk_speed * tick_secs`: the farthest a soldier walks in one tick.
    pub walk_step: f32,
    /// Ticks a soldier waits after hitting a rider.
    pub reload_ticks: u16,
    pub soldier_radius: f32,
    pub rider_radius: f32,
    pub trail_height: f32,
    pub rider_height: f32,
    pub soldier_height: f32,
    pub eye_height: f32,
}

impl TickParams {
    /// The defaults at the compiled tick rate.
    pub const DEFAULT: Self = Self::from(&SimParams::DEFAULT, TICK_SECS);

    pub const fn from(p: &SimParams, tick_secs: f32) -> Self {
        Self {
            tick_secs,
            base_speed: p.base_speed,
            max_speed_mult: p.max_speed_mult,
            min_speed_mult: p.min_speed_mult,
            turn_speed_factor: p.turn_speed_factor,
            grind_range: p.grind_range,
            arena_wall_grind: p.arena_wall_grind,
            own_grind_min_from_head: p.own_grind_min_from_head as usize,
            base_rubber: p.base_rubber,
            rubber_cost: p.rubber_cost,
            rubber_regen_floor: p.rubber_regen_floor,
            rubber_regen_delay_ticks: secs_to_ticks(p.rubber_regen_delay_secs, tick_secs),
            rubber_approach: p.rubber_approach_per_sec * tick_secs,
            slow_down_distance: p.slow_down_distance,
            trail_max_length: p.trail_max_length,
            grind_accel: p.grind_accel_per_sec * tick_secs,
            speed_decay: p.speed_decay_per_sec * tick_secs,
            speed_recover: p.speed_recover_per_sec * tick_secs,
            rubber_regen: p.rubber_regen_per_sec * tick_secs,
            base_step: p.base_speed * tick_secs,
            max_grind: 2.1 * p.arena_wall_grind.max(1.0),
            spawn_forward: p.base_speed * p.spawn_forward_secs,
            brake_decel: p.brake_decel_per_sec * tick_secs,
            brake_drain: p.brake_drain_per_sec * tick_secs,
            brake_refill: p.brake_refill_per_sec * tick_secs,
            raygun: p.raygun,
            walk_step: p.walk_speed * tick_secs,
            reload_ticks: secs_to_ticks(p.reload_duration_secs, tick_secs),
            soldier_radius: p.soldier_radius,
            rider_radius: p.rider_radius,
            trail_height: p.trail_height,
            rider_height: p.rider_height,
            soldier_height: p.soldier_height,
            eye_height: p.eye_height,
        }
    }
}

impl Default for TickParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Convert a duration in seconds to a tick count (rounded to nearest, clamped
/// to `0..=u16::MAX`).
const fn secs_to_ticks(secs: f32, tick_secs: f32) -> u16 {
    if secs <= 0.0 || tick_secs <= 0.0 {
        return 0;
    }
    let ticks = secs / tick_secs + 0.5;
    if ticks >= u16::MAX as f32 {
        u16::MAX
    } else {
        ticks as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::SPAWN_FORWARD;

    fn same(name: &str, derived: f32, old: f32) {
        assert_eq!(derived.to_bits(), old.to_bits(), "{name}");
    }

    /// Every default `TickParams` field is its compiled constant, bit for bit.
    #[test]
    fn default_tick_params_equal_the_old_constants() {
        let t = TickParams::from(&SimParams::DEFAULT, TICK_SECS);
        assert_eq!(t, TickParams::DEFAULT);
        same("tick_secs", t.tick_secs, TICK_SECS);
        same("base_speed", t.base_speed, BASE_SPEED);
        same("max_speed_mult", t.max_speed_mult, MAX_SPEED_MULT);
        same("min_speed_mult", t.min_speed_mult, MIN_SPEED_MULT);
        same("turn_speed_factor", t.turn_speed_factor, TURN_SPEED_FACTOR);
        same("grind_range", t.grind_range, GRIND_RANGE);
        same("arena_wall_grind", t.arena_wall_grind, ARENA_WALL_GRIND);
        assert_eq!(t.own_grind_min_from_head, OWN_GRIND_MIN_FROM_HEAD);
        same("base_rubber", t.base_rubber, BASE_RUBBER);
        same("rubber_cost", t.rubber_cost, RUBBER_COST);
        same(
            "rubber_regen_floor",
            t.rubber_regen_floor,
            RUBBER_REGEN_FLOOR,
        );
        same("rubber_approach", t.rubber_approach, RUBBER_APPROACH);
        same(
            "slow_down_distance",
            t.slow_down_distance,
            SLOW_DOWN_DISTANCE,
        );
        same("trail_max_length", t.trail_max_length, TRAIL_MAX_LENGTH);
        same("grind_accel", t.grind_accel, GRIND_ACCEL);
        same("speed_decay", t.speed_decay, SPEED_DECAY);
        same("speed_recover", t.speed_recover, SPEED_RECOVER);
        same("rubber_regen", t.rubber_regen, RUBBER_REGEN);
        same("base_step", t.base_step, BASE_SPEED * TICK_SECS);
        same("max_grind", t.max_grind, 2.1);
        same("spawn_forward", t.spawn_forward, SPAWN_FORWARD);
    }

    #[test]
    fn max_grind_bounds_any_wall_factor() {
        let loud = SimParams {
            arena_wall_grind: 1.5,
            ..SimParams::DEFAULT
        };
        let t = TickParams::from(&loud, TICK_SECS);
        assert_eq!(t.max_grind, 2.1 * 1.5);
    }

    /// The turn timing defaults are the same seconds at every rate and the
    /// compiled ticks at 120.
    #[test]
    fn net_defaults_follow_the_rate_in_seconds() {
        assert_eq!(NetParams::at(TICK_HZ), NetParams::DEFAULT);
        let d = NetParams::DEFAULT;
        let slow = NetParams::at(TICK_HZ / 2.0);
        assert_eq!(slow.late_window_ticks * 2, d.late_window_ticks);
        assert_eq!(slow.resend_ticks * 2, d.resend_ticks);
        let fast = NetParams::at(TICK_HZ * 2.0);
        assert_eq!(fast.late_window_ticks, d.late_window_ticks * 2);
        assert_eq!(fast.resend_ticks, d.resend_ticks * 2);
        assert_eq!(fast.queue_cap, NetParams::DEFAULT.queue_cap);
        assert_eq!(fast.max_lead_ticks, NetParams::DEFAULT.max_lead_ticks);
        assert!(slow.resend_ticks > slow.late_window_ticks);
    }
}
