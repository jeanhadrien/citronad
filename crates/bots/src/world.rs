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
    Arena, ArenaSize, Drive, Life, PawnOf, Pose, Rider, SimParams, SpeedMult, Standing, TICK_SECS,
    TeamId, TickParams, Trail, TurnInterval, WallSegments, Zone, ZoneBehavior,
};

use crate::zones::{ZoneBrief, ZoneRole};

#[derive(Clone, Debug)]
pub struct RiderSnapshot {
    /// Entity bits (of the rider).
    pub id: u64,
    /// Its player's team (`Standing::team`); `None` in a room without teams.
    pub team: Option<TeamId>,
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
    /// Ticks before this rider may turn again (`Drive::cooldown`); 0 = ready.
    pub cooldown: u16,
    /// Shortest gap between two of its turns, in ticks (`TurnInterval`).
    pub interval: u16,
}

impl RiderSnapshot {
    /// Whether `other` rides for the same team. Without teams nobody does.
    pub fn allied(&self, other: &Self) -> bool {
        self.team.is_some() && self.team == other.team
    }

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
            rubber_regen_cooldown: 0,
            cooldown: self.cooldown,
            interval: self.interval,
            // The forecast never brakes, so the tank is never read.
            brake_tank: shared::Drive::FULL_TANK,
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
    /// The room's zones, in the room's order.
    pub zones: Vec<ZoneBrief>,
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
            zones: Vec::new(),
            obstacles: OnceLock::new(),
        }
    }

    /// The same snapshot with the room's zones.
    #[must_use]
    pub fn with_zones(mut self, zones: Vec<ZoneBrief>) -> Self {
        self.zones = zones;
        self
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

/// Set by a runner that only knows one rider's [`Drive`]: a networked client
/// receives it for its own rider alone, the others carry the default. The
/// builder then forecasts every other rider from its replicated [`SpeedMult`]
/// and a full rubber instead of those defaults. Absent: every `Drive` is real.
#[derive(Resource, Clone, Copy, Debug)]
pub struct OwnDriveOnly(pub Entity);

/// Builds a snapshot from the live ECS. Reads `Pose/Trail/Life/Drive/SpeedMult`
/// of the riders and `WallSegments/SimParams/ArenaSize/TurnInterval` of the
/// arena; the target multiplier is required so forecasting matches the sim's
/// step exactly.
#[derive(SystemParam)]
pub struct WorldSnapshotBuilder<'w, 's> {
    /// The session's tick rate; the compiled one when absent (lab, tests).
    rate: Option<Res<'w, shared::TickRate>>,
    own_drive: Option<Res<'w, OwnDriveOnly>>,
    arena: Query<
        'w,
        's,
        (
            &'static WallSegments,
            &'static SimParams,
            &'static ArenaSize,
            &'static TurnInterval,
        ),
        With<Arena>,
    >,
    riders: Query<
        'w,
        's,
        (
            Entity,
            &'static Pose,
            &'static Trail,
            &'static Life,
            &'static Drive,
            &'static SpeedMult,
            Option<&'static PawnOf>,
        ),
        With<Rider>,
    >,
    /// The players' standings: a rider's team.
    standings: Query<'w, 's, &'static Standing>,
    zones: Query<'w, 's, (&'static Zone, &'static ZoneBehavior, &'static ZoneRole)>,
}

impl WorldSnapshotBuilder<'_, '_> {
    pub fn build(&self, tick: u32) -> WorldSnapshot {
        let arena = self.arena.iter().next();
        let walls = Arc::new(arena.map(|(w, ..)| w.0.clone()).unwrap_or_default());
        let secs = self
            .rate
            .as_deref()
            .map_or(TICK_SECS, |rate| rate.tick_secs());
        let mut zones: Vec<ZoneBrief> = self
            .zones
            .iter()
            .map(|(zone, behavior, &role)| {
                let (shrink, min_radius) = match *behavior {
                    ZoneBehavior::Shrink { rate, min_radius } => (rate * secs, min_radius),
                    _ => (0.0, 0.0),
                };
                ZoneBrief {
                    shape: zone.shape,
                    shrink,
                    min_radius,
                    owner: zone.owner,
                    role,
                }
            })
            .collect();
        zones.sort_by_key(|zone| zone.role.index);
        let physics = arena.map_or(TickParams::DEFAULT, |(_, params, ..)| {
            TickParams::from(params, secs)
        });
        let size = arena.map_or_else(ArenaSize::default, |(_, _, size, _)| *size);
        let interval = arena.map_or(TurnInterval::default().0, |(.., interval)| interval.0);
        let riders = self
            .riders
            .iter()
            .map(|(entity, pose, trail, life, drive, speed, player)| {
                let standing = player.and_then(|player| self.standings.get(player.0).ok());
                let known = self.own_drive.as_ref().is_none_or(|own| own.0 == entity);
                // Unknown `Drive`: cruise at the speed it shows, with full
                // rubber and a turn ready.
                let (rubber, target_speed_mult, cooldown) = if known {
                    (drive.rubber, drive.target_speed, drive.cooldown)
                } else {
                    (physics.base_rubber, speed.0, 0)
                };
                RiderSnapshot {
                    id: entity.to_bits(),
                    team: standing.and_then(|standing| standing.team),
                    pos: pose.position,
                    dir: pose.heading,
                    trail: trail.clone(),
                    alive: life.alive,
                    rubber,
                    speed_mult: speed.0,
                    target_speed_mult,
                    cooldown,
                    interval,
                }
            })
            .collect();
        WorldSnapshot::new(walls, riders, tick)
            .with_params(physics, size)
            .with_zones(zones)
    }
}
