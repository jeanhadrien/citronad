//! One tick of decisions for a set of brains: who looks, one snapshot, the
//! level of detail, the inputs. The caller owns the riders and what surrounds
//! a decision (logging, debug overlay, timing): it plugs in through the
//! `decide` closure of [`drive`], or the `observe` closure of [`drive_with`].

use std::sync::Arc;

use bevy_ecs::entity::Entity;

use crate::atlas::{Atlas, Memory};
use crate::coach::{Orders, Player};
use crate::plan::Action;
use crate::schedule::{Level, SchedulerConfig, Tier};
use crate::strategy::Map;
use crate::world::{WorldSnapshot, WorldSnapshotBuilder};
use crate::{Brain, Decision};

/// A bot in the arena, as the caller sees it.
pub struct Seat<'a> {
    pub entity: Entity,
    pub alive: bool,
    pub brain: &'a mut Brain,
}

/// A bot that looks this tick, with what it needs to decide.
pub struct Look<'a> {
    pub entity: Entity,
    pub brain: &'a mut Brain,
    pub atlas: &'a Atlas,
    /// The snapshot of `atlas`.
    pub world: &'a WorldSnapshot,
    /// The bot's rider in `world.riders`.
    pub index: usize,
    pub tier: Tier,
    pub scheduler: &'a SchedulerConfig,
    /// The highest level this look may plan at (`Run::cap`).
    pub cap: Level,
    /// Nanoseconds [`Look::act`] took, measured with `Run::clock` (0 without
    /// one, and until the look has run). Timing only.
    pub nanos: u32,
}

impl Look<'_> {
    /// The brain's decision for this tick.
    pub fn act(&mut self) -> Decision {
        self.brain
            .act_capped(self.atlas, self.index, self.tier, self.scheduler, self.cap)
    }
}

/// How the runner drives one tick, beyond the bots themselves.
pub struct Run<'a> {
    /// Fixes the level of detail; without it, it follows the number of riders
    /// alive, by each brain's tuning.
    pub pin: Option<Tier>,
    /// The highest level a look that plans anew may take (the runner's load
    /// valve; `Level::Full` = no cap). Danger is never capped.
    pub cap: Level,
    /// Runs the looks in parallel when set (see [`Fan`]); the decisions do not
    /// depend on it.
    pub fan: Option<&'a dyn Fan>,
    /// A monotonic clock in nanoseconds (the runner's, so the planner holds no
    /// wall clock): when set, each look's time lands in [`Look::nanos`]. The
    /// decisions never see it.
    pub clock: Option<fn() -> u64>,
}

impl Default for Run<'_> {
    fn default() -> Self {
        Self {
            pin: None,
            cap: Level::Full,
            fan: None,
            clock: None,
        }
    }
}

/// One look to run: what [`Fan::each`] hands to `work`.
pub struct Job<'a> {
    look: Look<'a>,
    decision: Option<Decision>,
}

/// A runner's way to run the jobs of one tick on several threads. The planner
/// reads the atlas and nothing else shared, so any order and any number of
/// threads give the same decisions; `drive_with` applies them in seat order.
pub trait Fan: Sync {
    /// Call `work` once on every job, in any order, possibly concurrently.
    fn each(&self, jobs: &mut [Job<'_>], work: &(dyn Fn(&mut Job<'_>) + Sync));
}

/// What one tick of [`drive_with`] did.
#[derive(Debug, Default)]
pub struct Outcome {
    /// One action per seat, in the order of the seats given.
    pub actions: Vec<Action>,
    /// Looks run.
    pub looked: usize,
    /// Cadence looks the work budget held back to a later tick.
    pub deferred: usize,
}

/// The looks of a tick: the atlas and the seats that look, by slot.
struct Picked {
    atlas: Atlas,
    /// (seat, rider index in the snapshot, tier), ordered by the seat's slot.
    looks: Vec<(usize, usize, Tier)>,
    deferred: usize,
}

/// Which seats look this tick, within the work budget, and the atlas they read.
fn pick(
    seats: &mut [Seat<'_>],
    memory: &mut Memory,
    builder: &WorldSnapshotBuilder<'_, '_>,
    tick: u32,
    scheduler: &SchedulerConfig,
    run: &Run<'_>,
) -> Option<Picked> {
    // Seat order by slot (then as given), so nothing depends on the order the
    // runner iterates its bots in.
    let mut order: Vec<usize> = (0..seats.len())
        .filter(|&i| seats[i].alive && seats[i].brain.wants_view(tick, scheduler))
        .collect();
    order.sort_by_key(|&i| seats[i].brain.slot);
    let budget = order
        .first()
        .map(|&i| seats[i].brain.build.tuning.budget)
        .filter(|budget| budget.on());
    let mut deferred = 0;
    if let Some(budget) = budget {
        // Looks that cannot wait (a due turn, or already held back as long as
        // allowed) are admitted first; the cadence looks take what is left.
        let must =
            |seat: &Seat<'_>| seat.brain.turn_due(tick) || seat.brain.owed() >= budget.max_defer;
        let mut spent: u32 = order
            .iter()
            .filter(|&&i| must(&seats[i]))
            .map(|&i| budget.cost(seats[i].brain.last_level()))
            .sum();
        order.retain(|&i| {
            let seat = &mut seats[i];
            if must(seat) {
                return true;
            }
            let cost = budget.cost(seat.brain.last_level());
            if spent + cost > budget.units {
                seat.brain.defer();
                deferred += 1;
                return false;
            }
            spent += cost;
            true
        });
    }
    if order.is_empty() {
        return None;
    }
    // The map's tuning is the first looking seat's, as the budget's is.
    let strategic = order
        .first()
        .map(|&i| {
            let tuning = &seats[i].brain.build.tuning;
            (tuning.strategy, tuning.zones.room_ticks)
        })
        .filter(|(strategic, _)| strategic.cadence > 0);
    let snapshot = {
        let _time = crate::kernel::Timer::start(crate::kernel::Kernel::Snapshot);
        builder.build(tick)
    };
    let mut atlas = Atlas::remember(snapshot, memory);
    if let Some((strategic, stay)) = strategic {
        refresh_strategy(seats, &mut atlas, tick, &strategic, stay);
    }
    if !atlas.world.zones.iter().any(|zone| zone.role.base) {
        // No base, no coach: orders of a room that had bases go.
        for seat in seats.iter_mut() {
            seat.brain.orders = None;
        }
    } else if let Some(&first) = order.first() {
        let goals = seats[first].brain.build.tuning.goals;
        refresh_orders(seats, &atlas.world, &goals);
    }
    let alive = atlas.world.riders.iter().filter(|r| r.alive).count();
    let looks = order
        .into_iter()
        .filter_map(|i| {
            let index = atlas.world.index_of(seats[i].entity.to_bits())?;
            let build = &seats[i].brain.build;
            let tier = run.pin.unwrap_or_else(|| {
                build
                    .tuning
                    .tiers
                    .of_load(alive, build.knobs.variety, build.weights.fights())
            });
            Some((i, index, tier))
        })
        .collect();
    Some(Picked {
        atlas,
        looks,
        deferred,
    })
}

/// Give the room its strategic map: the freshest one a brain holds while it
/// still describes the world (within the cadence, the same riders alive), else
/// one built from this tick's atlas. Every living brain keeps the map, so the
/// next tick finds it whoever looks.
fn refresh_strategy(
    seats: &mut [Seat<'_>],
    atlas: &mut Atlas,
    tick: u32,
    strategic: &crate::tuning::Strategic,
    stay: u32,
) {
    let mut alive: Vec<u64> = atlas
        .world
        .riders
        .iter()
        .filter(|r| r.alive)
        .map(|r| r.id)
        .collect();
    alive.sort_unstable();
    let held = seats
        .iter()
        .filter_map(|seat| seat.brain.strategy.as_ref())
        .max_by_key(|map| map.tick)
        .filter(|map| map.fresh(tick, &alive, strategic.cadence))
        .cloned();
    let map = held.unwrap_or_else(|| {
        let min_cruise = seats
            .first()
            .map_or(0.0, |seat| seat.brain.build.tuning.room.min_cruise);
        Arc::new(Map::build_mortal(
            tick,
            atlas.space().grid(),
            atlas.space().coarse(),
            (atlas.space().coarse_dies(), stay),
            &atlas.sources(min_cruise),
            strategic,
        ))
    });
    for seat in seats.iter_mut().filter(|seat| seat.alive) {
        if !seat
            .brain
            .strategy
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, &map))
        {
            seat.brain.strategy = Some(Arc::clone(&map));
        }
    }
    atlas.set_strategy(map);
}

/// Give the room its team orders: the newest ones a brain holds while nothing
/// has happened since, else new ones. Every living brain keeps them.
fn refresh_orders(seats: &mut [Seat<'_>], world: &WorldSnapshot, goals: &crate::tuning::Goals) {
    let held = seats
        .iter()
        .filter_map(|seat| seat.brain.orders.as_ref())
        .max_by_key(|orders| orders.tick)
        .cloned();
    let orders = match held {
        Some(orders) if orders.fresh(world, goals) => orders,
        previous => {
            let players: Vec<Player> = seats
                .iter()
                .map(|seat| Player {
                    id: seat.entity.to_bits(),
                    likes: seat.brain.build.personality.role(),
                    slot: seat.brain.slot,
                })
                .collect();
            Arc::new(Orders::give(world, &players, previous.as_deref(), goals))
        }
    };
    for seat in seats.iter_mut().filter(|seat| seat.alive) {
        seat.brain.orders = Some(Arc::clone(&orders));
    }
}

/// The seats that look, as [`Look`]s with their seat index, in the order of
/// `picked.looks`.
fn looks_of<'a>(
    seats: &'a mut [Seat<'_>],
    picked: &'a Picked,
    scheduler: &'a SchedulerConfig,
    cap: Level,
) -> Vec<(usize, Look<'a>)> {
    let mut free: Vec<Option<&'a mut Seat<'_>>> = seats.iter_mut().map(Some).collect();
    picked
        .looks
        .iter()
        .filter_map(|&(i, index, tier)| {
            let seat = free[i].take()?;
            Some((
                i,
                Look {
                    entity: seat.entity,
                    brain: &mut *seat.brain,
                    atlas: &picked.atlas,
                    world: &picked.atlas.world,
                    index,
                    tier,
                    scheduler,
                    cap,
                    nanos: 0,
                },
            ))
        })
        .collect()
}

/// Run tick `tick` for `seats`; returns one action per seat, in order.
/// `memory` is what the room's atlas kept of earlier ticks (one per room,
/// owned by the runner).
///
/// A living bot looks on its reaction cadence and whenever a planned turn is
/// due (`Brain::wants_view`); the snapshot is built once, in a tick where any
/// bot looks, together with its `Atlas` (the index and facts every look reads).
/// A bot that does not look holds straight: turns are one-shot, and
/// repeating one would spin the rider into its own trail. `pin` fixes the
/// level of detail; without it, it follows the number of riders alive, by
/// each brain's tuning. `decide` runs once per looking bot, in slot order, and must return its
/// decision, usually `look.act()`. Sequential, no cap: the lab's drive.
pub fn drive(
    seats: &mut [Seat<'_>],
    memory: &mut Memory,
    builder: &WorldSnapshotBuilder<'_, '_>,
    tick: u32,
    scheduler: &SchedulerConfig,
    pin: Option<Tier>,
    mut decide: impl FnMut(Look<'_>) -> Decision,
) -> Vec<Action> {
    let run = Run {
        pin,
        ..Run::default()
    };
    let mut actions = vec![Action::Hold; seats.len()];
    let Some(picked) = pick(seats, memory, builder, tick, scheduler, &run) else {
        return actions;
    };
    for (i, look) in looks_of(seats, &picked, scheduler, run.cap) {
        actions[i] = decide(look).action;
    }
    actions
}

/// [`drive`] for a runner that wants a load valve (`run.cap`) and parallel
/// looks (`run.fan`). Every look is `look.act()`; `observe` sees each look and
/// its decision afterwards, in slot order, whatever the threads did.
pub fn drive_with(
    seats: &mut [Seat<'_>],
    memory: &mut Memory,
    builder: &WorldSnapshotBuilder<'_, '_>,
    tick: u32,
    scheduler: &SchedulerConfig,
    run: &Run<'_>,
    mut observe: impl FnMut(&Look<'_>, &Decision),
) -> Outcome {
    let mut outcome = Outcome {
        actions: vec![Action::Hold; seats.len()],
        ..Outcome::default()
    };
    let Some(picked) = pick(seats, memory, builder, tick, scheduler, run) else {
        return outcome;
    };
    outcome.deferred = picked.deferred;
    let (at, mut jobs): (Vec<usize>, Vec<Job<'_>>) = looks_of(seats, &picked, scheduler, run.cap)
        .into_iter()
        .map(|(i, look)| {
            (
                i,
                Job {
                    look,
                    decision: None,
                },
            )
        })
        .unzip();
    outcome.looked = jobs.len();
    let clock = run.clock;
    let work = |job: &mut Job<'_>| {
        let started = clock.map(|now| now());
        job.decision = Some(job.look.act());
        if let (Some(now), Some(started)) = (clock, started) {
            job.look.nanos = u32::try_from(now().saturating_sub(started)).unwrap_or(u32::MAX);
        }
    };
    match run.fan {
        Some(fan) if jobs.len() > 1 => fan.each(&mut jobs, &work),
        _ => jobs.iter_mut().for_each(work),
    }
    for (i, job) in at.into_iter().zip(jobs) {
        // A fan that skipped a job leaves that bot holding straight.
        let Some(decision) = job.decision else {
            continue;
        };
        observe(&job.look, &decision);
        outcome.actions[i] = decision.action;
    }
    outcome
}
