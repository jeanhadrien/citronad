//! The match: one or more rounds played by the configured `MatchRules`.
//!
//! Every match game runs one ([`MatchState`], from the config's `[match]` and
//! `[round]`). The state machine is `shared::MatchFlow`; the system
//! [`advance_match`] applies its decisions to the world: it retires and places
//! riders and keeps the scores; [`publish_status`] mirrors the match into the
//! [`MatchStatus`] entity. Respawns ask [`MatchState::may_spawn`]. Nothing here
//! is read by `simulate_players`. Normative rules: `docs/to_handle/match-rules.md`.
//!
//! Counting is the runner's: every step of the flow is a [`MatchEvent`] it can
//! read (the server's metrics).

use bevy_app::{App, FixedUpdate};
use bevy_ecs::message::Messages;
use bevy_ecs::prelude::*;
use shared::spawn::SpawnField;
use shared::{
    DeathLog, FogRules, Life, LifeGeneration, MatchFlow, MatchRules, MatchStatus, MatchStep,
    Player, Profile, RoundEnd, Score, Standing, round_winner,
};
use tracing::{info, warn};

use crate::bot::BotBrain;
use crate::draws::{Draw, Draws, JoinOrder, RiderIndex};
use crate::rider::{Human, InitialSpawn, Respawns, Riders, retire};
use crate::{GameSet, configure_sets};

/// What the match did this tick, for the runner to count or show.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchEvent {
    /// The countdown of a match began.
    Started,
    /// A round ended, and why.
    RoundOver { reason: RoundEnd },
    /// Every rider was placed for `round`; `new_match`: the first round of a
    /// match.
    Begun { round: u32, new_match: bool },
}

/// The match as a game runs it: the shared flow, plus what only the world
/// keeps.
#[derive(Resource, Debug)]
pub struct MatchState {
    flow: MatchFlow,
    /// Name of the last round's winner.
    winner: Option<String>,
    /// Placements so far; varies the spawn seeds from round to round.
    begun: u64,
    /// The status entity, spawned on first use.
    status: Option<Entity>,
    /// Fog settings put on the status entity; `None`: no fog.
    pub fog: Option<FogRules>,
    /// Ticks per second of the session: the clock shown in seconds.
    hz: f64,
    /// The riders [`advance_match`] saw this tick: the status says from them
    /// whether a human may respawn. The step changes who is alive, not who is
    /// here.
    riders: Riders,
}

impl MatchState {
    pub fn new(rules: MatchRules) -> Self {
        Self {
            flow: MatchFlow::new(rules),
            winner: None,
            begun: 0,
            status: None,
            fog: None,
            hz: shared::TICK_HZ,
            riders: Riders::default(),
        }
    }

    /// The same match in a session running at `hz` ticks per second.
    #[must_use]
    pub fn at_rate(mut self, hz: f64) -> Self {
        self.hz = hz;
        self
    }

    /// Already playing round 1, its riders placed by the runner (the lab's
    /// scene, the unit tests of the respawn paths). Round 1 counts as begun, so
    /// round `k` of this match draws its spots as round `k` of a match that
    /// began itself.
    pub fn in_round(rules: MatchRules) -> Self {
        Self {
            flow: MatchFlow::in_round(rules),
            begun: 1,
            ..Self::new(rules)
        }
    }

    pub fn rules(&self) -> &MatchRules {
        self.flow.rules()
    }

    pub fn phase(&self) -> shared::MatchPhase {
        self.flow.phase()
    }

    /// The current round, from 1 (0 while the match waits).
    pub fn round(&self) -> u32 {
        self.flow.round()
    }

    /// Name of the last round's winner, if it had one.
    pub fn winner(&self) -> Option<&str> {
        self.winner.as_deref()
    }

    /// Ticks left of the current break (`MatchFlow::break_ticks_left`).
    pub fn break_ticks_left(&self) -> Option<u32> {
        self.flow.break_ticks_left()
    }

    /// How long the current break lasts in all, `None` outside a break.
    pub fn break_len(&self) -> Option<u32> {
        use shared::MatchPhase::{Intermission, MatchOver, Starting};
        match self.flow.phase() {
            Starting | Intermission => Some(self.flow.rules().intermission),
            MatchOver => Some(self.flow.rules().final_intermission),
            _ => None,
        }
    }

    /// Play the next match by `rules` (a break between two matches).
    pub fn set_rules(&mut self, rules: MatchRules) {
        self.flow.set_rules(rules);
    }

    /// The status entity, once [`publish_status`] has spawned it.
    pub fn status_entity(&self) -> Option<Entity> {
        self.status
    }

    /// Whether a dead rider may be placed now (see `MatchFlow::may_spawn`).
    pub fn may_spawn(&self, human: bool, riders: &Riders) -> bool {
        self.flow.may_spawn(human, &riders.roster())
    }

    /// The view of the match the clients get, from the riders of the tick.
    fn status(&self) -> MatchStatus {
        MatchStatus {
            rounds: self.flow.rules().rounds,
            round: self.flow.round(),
            phase: self.flow.phase(),
            secs_left: self.flow.secs_left(self.hz),
            winner: self.winner.clone(),
            respawn_now: self.may_spawn(true, &self.riders),
        }
    }
}

/// Run a match in `app` from build: [`add_match_systems`] and [`begin_match`].
/// The systems below each sit in their [`GameSet`]:
/// [`count_scores`] in `Observe`, [`advance_match`] in `Direct`,
/// [`publish_status`] then [`drain_deaths`] in `Publish`. The runner adds the
/// `DeathLog` (a client must never hold one) and its own systems.
pub fn add_match(app: &mut App, state: MatchState) {
    add_match_systems(app);
    begin_match(app.world_mut(), state);
}

/// The match's systems and messages, once at build: each runs only while a
/// [`MatchState`] exists, so a runner that plays matches on demand (the
/// client's practice) calls [`begin_match`] and [`end_match`] at runtime.
pub fn add_match_systems(app: &mut App) {
    configure_sets(app);
    app.add_message::<MatchEvent>();
    let running = resource_exists::<MatchState>;
    app.add_systems(
        FixedUpdate,
        (
            // Reads the tick's deaths after `simulate_players` (Simulate
            // comes before Observe); the log is drained at the end of Publish.
            count_scores.in_set(GameSet::Observe).run_if(running),
            // Places riders for the next tick, after the tick's deaths are
            // judged and before the sim runs again.
            advance_match.in_set(GameSet::Direct).run_if(running),
            (publish_status, drain_deaths)
                .chain()
                .in_set(GameSet::Publish)
                .run_if(running),
        ),
    );
}

/// Start a match in `world`: the [`Respawns::ByMatch`] rule and the state.
/// The runner has inserted the `DeathLog` (a client must never hold one when
/// it predicts), the draws and the arena.
pub fn begin_match(world: &mut World, state: MatchState) {
    world.insert_resource(Respawns::ByMatch);
    world.insert_resource(state);
}

/// End the match: the state and the respawn rule go. The riders and the status
/// entity are the runner's to despawn.
pub fn end_match(world: &mut World) {
    world.remove_resource::<MatchState>();
    world.remove_resource::<Respawns>();
}

/// Whether a dead rider may be placed now (see [`Respawns`]).
pub fn may_spawn(world: &World, human: bool, riders: &Riders) -> bool {
    match world.resource::<Respawns>() {
        Respawns::ByMatch => world.resource::<MatchState>().may_spawn(human, riders),
        Respawns::Never => false,
    }
}

/// Credit this tick's deaths to the scores. Reads the log; [`drain_deaths`]
/// empties it at the end of the tick.
pub fn count_scores(deaths: Res<DeathLog>, mut scores: Query<&mut Standing, With<Player>>) {
    for (entity, credit) in Score::credits(&deaths.0) {
        if let Ok(mut standing) = scores.get_mut(entity) {
            standing.score.add(credit);
        }
    }
}

/// Forget the tick's deaths: every reader of the `DeathLog` has run.
pub fn drain_deaths(mut deaths: ResMut<DeathLog>) {
    deaths.0.clear();
}

/// Tell the runner what the match did ([`MatchEvent`]); a world without the
/// message resource (a bare test world) drops it.
fn emit(world: &mut World, event: MatchEvent) {
    if let Some(mut messages) = world.get_resource_mut::<Messages<MatchEvent>>() {
        messages.write(event);
    }
}

/// Run the match one tick and apply what it decided. Runs after the tick's
/// simulation and death observers. Exclusive: placing riders needs every
/// rider's fresh pose.
pub fn advance_match(world: &mut World) {
    let riders = Riders::of(world);
    let step = world
        .resource_mut::<MatchState>()
        .flow
        .advance(&riders.roster());
    match step {
        MatchStep::Idle => {}
        MatchStep::Starting => {
            info!(riders = riders.all.len(), "Match: starting");
            emit(world, MatchEvent::Started);
            retire(world, &riders.alive);
        }
        MatchStep::RoundOver { reason, winner } => {
            let rules = *world.resource::<MatchState>().rules();
            let winner = round_winner(&rules, reason, winner, || scores(world));
            let name = winner.and_then(|entity| {
                world.get_mut::<Standing>(entity)?.score.wins += 1;
                Some(world.get::<Profile>(entity)?.name.clone())
            });
            info!(winner = ?name, ?reason, "Match: round over");
            emit(world, MatchEvent::RoundOver { reason });
            world.resource_mut::<MatchState>().winner = name;
            retire(world, &riders.alive);
        }
        MatchStep::Begin { new_match } => begin_round(world, &riders, new_match),
    }
    if !world.resource::<MatchState>().flow.is_running() {
        // Waiting: no winner to show, and only humans ride.
        world.resource_mut::<MatchState>().winner = None;
        let bots: Vec<Entity> = riders
            .all
            .iter()
            .filter(|(_, alive, human)| *alive && !*human)
            .map(|(entity, ..)| *entity)
            .collect();
        retire(world, &bots);
    }
    // Kept for `publish_status`, after the runner's break hooks have run.
    world.resource_mut::<MatchState>().riders = riders;
}

fn scores(world: &mut World) -> Vec<(Entity, Score)> {
    world
        .query_filtered::<(Entity, &Standing), With<Player>>()
        .iter(world)
        .map(|(entity, standing)| (entity, standing.score))
        .collect()
}

/// Place every rider, one after the other, on a clear arena (all trails are
/// gone: the dead lost theirs and the survivors were retired), humans in a new
/// life so their previous round's commands are stale.
fn begin_round(world: &mut World, riders: &Riders, new_match: bool) {
    let (round, begun) = {
        let mut state = world.resource_mut::<MatchState>();
        state.begun += 1;
        if new_match {
            state.winner = None;
        }
        (state.flow.round(), state.begun)
    };
    emit(world, MatchEvent::Begun { round, new_match });
    let Some(mut field) = SpawnField::walls(world) else {
        warn!("Match: no arena, nobody can be placed");
        return;
    };
    info!(round, riders = riders.all.len(), "Match: round starts");

    // Seeded: riders are placed in the order of their index (bots by seat,
    // then humans by join order), each with its own draw, so neither the
    // entities' bits nor their spawn order move a spot. Unseeded: entity
    // order and seeds.
    let draws = world.get_resource::<Draws>().copied();
    let seed = draws.and_then(|draws| draws.seed());
    let mut order: Vec<(Entity, Option<RiderIndex>)> = riders
        .all
        .iter()
        .map(|&(entity, ..)| (entity, rider_index(world, entity)))
        .collect();
    if seed.is_some() {
        order.sort_by_key(|&(entity, index)| (index.is_none(), index, entity));
    }
    for (entity, index) in order {
        let spot = match (seed, index) {
            (Some(seed), Some(index)) => crate::draws::draw(seed, Draw::RoundSpot, begun, index),
            _ => entity.to_bits().wrapping_add(begun),
        };
        let mut rider = world.entity_mut(entity);
        rider.remove::<InitialSpawn>();
        if new_match && let Some(mut standing) = rider.get_mut::<Standing>() {
            standing.score = Score::default();
        }
        let mut generation = rider.get::<Life>().and_then(|life| life.generation);
        if rider.contains::<Human>()
            && let Some(next) = generation.and_then(LifeGeneration::next)
        {
            generation = Some(next);
            if let Some(mut life) = rider.get_mut::<Life>() {
                life.generation = generation;
            }
        }
        match field.place(spot) {
            Some(spawn) => {
                rider.insert(field.placed(&spawn, generation));
                // A bot starts the round with a fresh brain: no plan, no
                // target, and its engagement clock back at zero.
                // (A runner that seats bots inserts `Draws`.)
                if let Some(mut bot) = rider.get_mut::<BotBrain>()
                    && let Some(draws) = draws
                {
                    let seat = RiderIndex::Seat(bot.brain.slot());
                    let brain = draws.pick(Draw::RoundBrain, begun, seat);
                    bot.brain = bot.brain.reborn_for_round(brain);
                }
            }
            None => warn!(
                ?entity,
                "Match: no safe spawn, the rider sits this round out"
            ),
        }
    }
}

/// The index a rider's seeded draws use: a bot's seat, a human's join
/// order; `None` for a rider with neither (only in bare test worlds).
fn rider_index(world: &World, entity: Entity) -> Option<RiderIndex> {
    let rider = world.get_entity(entity).ok()?;
    if let Some(bot) = rider.get::<BotBrain>() {
        return Some(RiderIndex::Seat(bot.brain.slot()));
    }
    rider
        .get::<JoinOrder>()
        .map(|order| RiderIndex::Admitted(order.0))
}

/// Mirror the match into the status entity: a plain [`MatchStatus`] (with the
/// room's [`FogRules`] when there are some); the runner adds what the network
/// needs to it.
pub fn publish_status(world: &mut World) {
    let status = world.resource::<MatchState>().status();
    let existing = world.resource::<MatchState>().status;
    match existing.and_then(|entity| world.get_mut::<MatchStatus>(entity)) {
        Some(mut current) => {
            current.set_if_neq(status);
        }
        None => {
            let fog = world.resource::<MatchState>().fog;
            let mut entity = world.spawn(status);
            if let Some(fog) = fog {
                entity.insert(fog);
            }
            let entity = entity.id();
            world.resource_mut::<MatchState>().status = Some(entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;
    use shared::{EndRules, MatchPhase, Respawn};

    fn rules(rounds: u32, limit: Option<u32>) -> MatchRules {
        MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: limit,
                last_standing: true,
                no_human_left: Some(2),
            },
            rounds,
            intermission: 3,
            final_intermission: 5,
            needs_human: true,
        }
    }

    /// A world with an arena and `n` riders (the first is a human), match
    /// state in `rules`.
    fn world_with(rules: MatchRules, n: usize) -> (World, Vec<Entity>) {
        let mut world = World::new();
        world.insert_resource(Respawns::ByMatch);
        world.insert_resource(MatchState::new(rules));
        world.init_resource::<Messages<MatchEvent>>();
        world.spawn((
            shared::Arena,
            shared::ArenaSize::default(),
            shared::WallSegments(shared::arena_walls(
                shared::ARENA_WIDTH,
                shared::ARENA_HEIGHT,
            )),
        ));
        let riders = (0..n)
            .map(|i| {
                let mut rider =
                    world.spawn((Player, Standing::default(), Profile::named(format!("r{i}"))));
                if i == 0 {
                    rider.insert((Human, Life::unplaced(Some(LifeGeneration(7)))));
                }
                rider.id()
            })
            .collect();
        (world, riders)
    }

    /// One tick of the match as a runner runs it: the step, then the status.
    fn tick(world: &mut World) {
        advance_match(world);
        publish_status(world);
    }

    fn kill(world: &mut World, rider: Entity) {
        world.get_mut::<Life>(rider).unwrap().alive = false;
    }

    fn alive(world: &World, rider: Entity) -> bool {
        world.get::<Life>(rider).unwrap().alive
    }

    fn status(world: &mut World) -> MatchStatus {
        world
            .query::<&MatchStatus>()
            .single(world)
            .expect("one status")
            .clone()
    }

    /// What the match told the runner so far.
    fn events(world: &mut World) -> Vec<MatchEvent> {
        world
            .resource::<Messages<MatchEvent>>()
            .iter_current_update_messages()
            .copied()
            .collect()
    }

    #[test]
    fn the_world_follows_a_round_from_placement_to_the_next_one() {
        let (mut world, riders) = world_with(rules(2, None), 3);
        // Countdown, then everyone is placed alive and the human is in a new life.
        for _ in 0..4 {
            tick(&mut world);
        }
        assert_eq!(status(&mut world).phase, MatchPhase::Playing);
        for &rider in &riders {
            assert!(alive(&world, rider));
        }
        assert_eq!(
            world.get::<Life>(riders[0]).unwrap().generation.unwrap().0,
            8
        );
        let heads: Vec<Vec2> = riders
            .iter()
            .map(|&r| world.get::<shared::Pose>(r).unwrap().pos_f32())
            .collect();
        assert!(heads[0].distance(heads[1]) >= shared::spawn::SPAWN_CLEARANCE);

        // r1 and r2 die: r0 wins, is retired, and its score says so.
        kill(&mut world, riders[1]);
        kill(&mut world, riders[2]);
        tick(&mut world);
        let now = status(&mut world);
        assert_eq!(now.phase, MatchPhase::Intermission);
        assert_eq!(now.winner.as_deref(), Some("r0"));
        assert_eq!(world.get::<Standing>(riders[0]).unwrap().score.wins, 1);
        assert!(!alive(&world, riders[0]));

        // After the break the second round places everybody again.
        for _ in 0..3 {
            tick(&mut world);
        }
        let now = status(&mut world);
        assert_eq!((now.phase, now.round), (MatchPhase::Playing, 2));
        assert!(alive(&world, riders[1]));
        assert_eq!(
            world.get::<Life>(riders[0]).unwrap().generation.unwrap().0,
            9
        );
    }

    #[test]
    fn the_match_tells_the_runner_when_it_starts_a_round_and_ends_it() {
        let (mut world, riders) = world_with(rules(2, None), 3);
        for _ in 0..4 {
            tick(&mut world);
        }
        let seen = events(&mut world);
        assert!(seen.contains(&MatchEvent::Started));
        assert!(seen.contains(&MatchEvent::Begun {
            round: 1,
            new_match: true
        }));
        kill(&mut world, riders[1]);
        kill(&mut world, riders[2]);
        tick(&mut world);
        assert!(events(&mut world).contains(&MatchEvent::RoundOver {
            reason: RoundEnd::LastStanding
        }));
    }

    #[test]
    fn a_rider_joining_mid_round_waits_and_is_placed_with_the_next_round() {
        let (mut world, riders) = world_with(rules(3, None), 3);
        for _ in 0..4 {
            tick(&mut world);
        }
        let late = world
            .spawn((
                Player,
                Human,
                Standing::default(),
                Life::unplaced(Some(LifeGeneration(1))),
                InitialSpawn,
                Profile::named("late"),
            ))
            .id();
        tick(&mut world);
        // Dead and counted for nothing: the round goes on.
        assert!(!alive(&world, late));
        assert_eq!(status(&mut world).phase, MatchPhase::Playing);
        kill(&mut world, riders[1]);
        kill(&mut world, riders[2]);
        for _ in 0..4 {
            tick(&mut world);
        }
        assert!(alive(&world, late));
        assert!(!world.entity(late).contains::<InitialSpawn>());
    }

    #[test]
    fn the_round_ends_when_the_last_human_is_out_and_bots_wait_without_humans() {
        let (mut world, riders) = world_with(rules(3, None), 3);
        for _ in 0..4 {
            tick(&mut world);
        }
        // The human dies; two bots still ride: the round is over after the delay.
        kill(&mut world, riders[0]);
        tick(&mut world);
        assert_eq!(status(&mut world).phase, MatchPhase::Playing);
        assert!(alive(&world, riders[1]));
        tick(&mut world);
        let now = status(&mut world);
        assert_eq!(now.phase, MatchPhase::Intermission);
        assert_eq!(now.winner, None);

        // The human leaves: the match is dropped and the bots stay off.
        world.despawn(riders[0]);
        for _ in 0..10 {
            tick(&mut world);
        }
        assert_eq!(status(&mut world).phase, MatchPhase::Free);
        assert!(!alive(&world, riders[1]) && !alive(&world, riders[2]));
    }

    #[test]
    fn a_round_out_of_time_goes_to_the_top_scorer() {
        let rules = MatchRules {
            respawn: Respawn::After(10),
            end: EndRules {
                time_limit: Some(5),
                ..EndRules::default()
            },
            ..rules(1, None)
        };
        let (mut world, riders) = world_with(rules, 2);
        for _ in 0..4 {
            tick(&mut world);
        }
        world.get_mut::<Standing>(riders[1]).unwrap().score.kills = 2;
        for _ in 0..5 {
            tick(&mut world);
        }
        let now = status(&mut world);
        assert_eq!(now.phase, MatchPhase::MatchOver);
        assert_eq!(now.winner.as_deref(), Some("r1"));
        assert!(!now.respawn_now, "nobody respawns on the end screen");
    }
}
