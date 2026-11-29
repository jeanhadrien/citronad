//! Read-only world snapshot the bots plan over.
//!
//! Built once per tick in which any bot looks. Walls are shared behind an
//! `Arc`; each rider keeps its own trail. The obstacle segments are built
//! lazily and shared by every bot that looks at the snapshot (`atlas::Atlas`
//! adds the index and the room grid).

use std::sync::{Arc, OnceLock};

use bevy_ecs::prelude::*;
use bevy_ecs::system::SystemParam;
use glam::{DVec2, Vec2};
use shared::physics::Segment;
use shared::{
    Arena, ArenaSize, Direction, IsAlive, Player, Position, Rubber, SimParams, SpeedMult,
    TICK_SECS, TargetSpeedMult, TickParams, Trail, TurnCooldown, TurnInterval, WallSegments,
};

#[derive(Clone, Debug)]
pub struct RiderSnapshot {
    /// Entity bits.
    pub id: u64,
    /// Exact, as the sim has it: rollouts start from it. Planning math on
    /// the grid takes [Self::spot].
    pub pos: DVec2,
    pub dir: Vec2,
    /// Trail corners, as replicated: the head is `pos`.
    pub trail: Trail,
    pub alive: bool,
    pub rubber: f32,
    pub speed_mult: f32,
    pub target_speed_mult: f32,
    /// Ticks before this rider may turn again (`TurnCooldown`); 0 = ready.
    pub cooldown: u16,
    /// Shortest gap between two of its turns, in ticks (`TurnInterval`).
    pub interval: u16,
}

impl RiderSnapshot {
    /// The head at planning precision.
    pub fn pos_f32(&self) -> Vec2 {
        self.pos.as_vec2()
    }

    /// The kinematic state the physics steps this rider from.
    pub fn state(&self) -> shared::physics::RiderState {
        shared::physics::RiderState {
            position: self.pos,
            direction: self.dir,
            target_speed: self.target_speed_mult,
            rubber: self.rubber,
            cooldown: self.cooldown,
            interval: self.interval,
            // The forecast never brakes, so the tank is never read.
            brake_tank: shared::BrakeTank::FULL.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WorldSnapshot {
    pub walls: Arc<Vec<[f32; 4]>>,
    pub riders: Vec<RiderSnapshot>,
    pub tick: u32,
    /// The match physics of the arena (its `SimParams` at the sim's tick
    /// length): every bot module that models the physics reads it from here.
    /// (Named `physics`: `tick` is the tick number.)
    pub physics: TickParams,
    /// The arena's size.
    pub arena: ArenaSize,
    obstacles: OnceLock<Vec<Segment>>,
}

impl WorldSnapshot {
    /// A snapshot under the default physics and arena size.
    pub fn new(walls: Arc<Vec<[f32; 4]>>, riders: Vec<RiderSnapshot>, tick: u32) -> Self {
        Self {
            walls,
            riders,
            tick,
            physics: TickParams::DEFAULT,
            arena: ArenaSize::default(),
            obstacles: OnceLock::new(),
        }
    }

    /// The same snapshot under another physics and arena size.
    #[must_use]
    pub fn with_params(mut self, physics: TickParams, arena: ArenaSize) -> Self {
        self.physics = physics;
        self.arena = arena;
        self
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.riders.iter().position(|r| r.id == id)
    }

    /// Obstacle segments in the exact form `shared::physics::nearest` expects.
    /// Rider segment owners use the snapshot's rider *index*, not entity bits:
    /// `step_riders` is likewise called with the index, so self-exclusion
    /// matches.
    pub fn obstacles(&self) -> &[Segment] {
        self.obstacles.get_or_init(|| {
            let mut segments: Vec<Segment> = Segment::walls(&self.walls).collect();
            let mut points = Vec::new();
            for (i, rider) in self.riders.iter().enumerate() {
                if rider.alive {
                    rider
                        .trail
                        .points_into(rider.pos, self.physics.trail_max_length, &mut points);
                    segments.extend(Segment::trail_legs(&points, i as u64));
                }
            }
            segments
        })
    }
}

/// Builds a snapshot from the live ECS. Reads `Position/Direction/Trail/IsAlive/
/// Rubber/SpeedMult/TargetSpeedMult/TurnCooldown/TurnInterval` and `WallSegments`; the target multiplier
/// is required so forecasting matches the sim's step exactly.
#[derive(SystemParam)]
pub struct WorldSnapshotBuilder<'w, 's> {
    /// The session's tick rate; the compiled one when absent (lab, tests).
    rate: Option<Res<'w, shared::TickRate>>,
    arena: Query<
        'w,
        's,
        (
            &'static WallSegments,
            &'static SimParams,
            &'static ArenaSize,
        ),
        With<Arena>,
    >,
    riders: Query<
        'w,
        's,
        (
            Entity,
            &'static Position,
            &'static Direction,
            &'static Trail,
            &'static IsAlive,
            &'static Rubber,
            &'static SpeedMult,
            &'static TargetSpeedMult,
            &'static TurnCooldown,
            &'static TurnInterval,
        ),
        With<Player>,
    >,
}

impl WorldSnapshotBuilder<'_, '_> {
    pub fn build(&self, tick: u32) -> WorldSnapshot {
        let arena = self.arena.iter().next();
        let walls = Arc::new(arena.map(|(w, ..)| w.0.clone()).unwrap_or_default());
        let physics = arena.map_or(TickParams::DEFAULT, |(_, params, _)| {
            let secs = self
                .rate
                .as_deref()
                .map_or(TICK_SECS, |rate| rate.tick_secs());
            TickParams::from(params, secs)
        });
        let size = arena.map_or_else(ArenaSize::default, |(.., size)| *size);
        let riders = self
            .riders
            .iter()
            .map(
                |(
                    entity,
                    position,
                    direction,
                    trail,
                    alive,
                    rubber,
                    speed,
                    target,
                    cooldown,
                    interval,
                )| {
                    RiderSnapshot {
                        id: entity.to_bits(),
                        pos: position.0,
                        dir: direction.0,
                        trail: trail.clone(),
                        alive: alive.0,
                        rubber: rubber.0,
                        speed_mult: speed.0,
                        target_speed_mult: target.0,
                        cooldown: cooldown.0,
                        interval: interval.0,
                    }
                },
            )
            .collect();
        WorldSnapshot::new(walls, riders, tick).with_params(physics, size)
    }
}
