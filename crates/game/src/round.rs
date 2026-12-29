//! The match: one or more rounds played by the configured `MatchRules` and the
//! room's mode ([`RoomMode`]).
//!
//! Every match game runs one ([`MatchState`], from a room file's game tables).
//! The state machine is `shared::MatchFlow`; the system [`advance_match`] asks
//! the mode's director about the tick and applies what both decided to the
//! world (retiring players and placing their riders, teams, walls, zones,
//! scores);
//! [`publish_status`] mirrors the match into the [`MatchStatus`] entity.
//! Respawns ask [`MatchState::may_spawn`]. Nothing here is read by
//! `simulate_riders`; a countdown only pauses it ([`sim_running`]). Normative
//! rules: `docs/specs/gameplay/match.md`.
//!
//! Counting is the runner's: every step of the flow is a [`MatchEvent`] it can
//! read (the server's metrics).

use std::collections::{BTreeMap, BTreeSet};

use bevy_app::{App, FixedUpdate};
use bevy_ecs::message::Messages;
use bevy_ecs::prelude::*;
use shared::spawn::SpawnField;
use shared::{
    Announcement, Arena, ArenaSize, DeathLog, DeathRecord, Effect, FogRules, Life, LifeGeneration,
    MatchFlow, MatchPhase, MatchRules, MatchStatus, MatchStep, Player, Profile, Respawn, RiderFact,
    Roster, RoundCall, RoundEnd, Score, ShotLog, Side, Standing, TeamId, Teams, WallSegments,
    ZoneEvent, ZoneOwner, arena_walls, clip_text, match_winner, round_winner,
};
use tracing::{info, warn};

use crate::api::{EngineView, HumanInputView, ModeCue, ModeHud, RiderHandle};
use crate::bot::BotBrain;
use crate::director::{DirectorAction, MatchView, RoomMode, TickSnapshot};
use crate::draws::{Draw, Draws, RiderIndex};
use crate::experience::{arena_params, death_views, rider_view, zone_views};
use crate::player::{Human, InitialSpawn, Players, Respawns, is_alive, player_index, retire};
use crate::rider::{LeftPawns, PawnOwners, deaths_by_player, rider_of};
use crate::team::{self, team_of};
use crate::zone::{self, ZoneLog};
use crate::{GameSet, configure_sets};

/// What the match did this tick, for the runner to count or show.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchEvent {
    /// A new match is about to count down.
    Started,
    /// A round ended, and why.
    RoundOver { reason: RoundEnd },
    /// Every player's rider was placed for `round`; `new_match`: the first
    /// round of a match.
    Begun { round: u32, new_match: bool },
}

/// The session's current tick, from a runner that has one: with it the status
/// names the tick a countdown ends on ([`MatchStatus::unfreeze_tick`]). Set it
/// before [`advance_match`].
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionTick(pub u32);

/// Whether the sim runs: not while a match counts down (MATCH-11).
pub fn sim_running(state: Option<Res<MatchState>>) -> bool {
    state.is_none_or(|state| state.phase() != MatchPhase::Countdown)
}

/// The match as a game runs it: the shared flow, plus what only the world
/// keeps.
#[derive(Resource, Debug)]
pub struct MatchState {
    flow: MatchFlow,
    mode: RoomMode,
    /// The room's teams with their score of this match.
    teams: Teams,
    /// The players of a room with teams, oldest first.
    joined: Vec<Entity>,
    /// Name of the last round's winner; the match's in `MatchOver`.
    winner: Option<String>,
    /// Why the last round ended.
    reason: Option<String>,
    announcement: Announcement,
    unfreeze_tick: Option<u32>,
    /// Placements so far; varies the spawn seeds from round to round.
    begun: u64,
    /// The status entity, spawned on first use.
    status: Option<Entity>,
    /// Fog settings put on the status entity; `None`: no fog.
    pub fog: Option<FogRules>,
    /// Ticks per second of the session: the clock shown in seconds.
    hz: f64,
    /// The players [`advance_match`] saw this tick: the status says from them
    /// whether a human may respawn. The step changes who is alive, not who is
    /// here.
    players: Players,
    /// The mode's HUD; `None` until a director shows one.
    hud: Option<ModeHud>,
    /// The handle a scripted mode knows each player by.
    handles: BTreeMap<Entity, RiderHandle>,
    next_handle: u32,
    /// `Playing` ticks a director has seen.
    view_ticks: u64,
    /// Nothing is sent anywhere: the limits below do not apply.
    local: bool,
    /// Ticks published, the clock of the limits below.
    clock: u64,
    /// The earliest tick a changed HUD goes out again.
    hud_due: u64,
    announces: Throttle,
    cues: Throttle,
}

/// A mode writes what every client is sent: these are the most a second.
pub(crate) const HUD_PER_SEC: f64 = 10.0;
/// `(per second, at once)`.
pub(crate) const ANNOUNCE_RATE: (f64, u64) = (2.0, 4);
pub(crate) const CUE_RATE: (f64, u64) = (4.0, 6);

/// Ticks between two of `per_sec` a second.
pub(crate) fn ticks_between(per_sec: f64, hz: f64) -> u64 {
    (hz / per_sec).round().max(1.0) as u64
}

/// A token bucket in ticks: the tick at which it is full again.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Throttle(u64);

impl Throttle {
    pub(crate) fn take(&mut self, now: u64, hz: f64, (per_sec, burst): (f64, u64)) -> bool {
        let cost = ticks_between(per_sec, hz);
        let full_at = self.0.max(now) + cost;
        let allowed = full_at <= now + cost * burst;
        if allowed {
            self.0 = full_at;
        }
        allowed
    }
}

impl MatchState {
    pub fn new(rules: MatchRules) -> Self {
        Self {
            flow: MatchFlow::new(rules),
            mode: RoomMode::default(),
            teams: Teams::default(),
            joined: Vec::new(),
            winner: None,
            reason: None,
            announcement: Announcement::default(),
            unfreeze_tick: None,
            begun: 0,
            status: None,
            fog: None,
            hz: shared::TICK_HZ,
            players: Players::default(),
            hud: None,
            handles: BTreeMap::new(),
            // 0 is `RiderHandle::PLAYER`, the human of an experience.
            next_handle: 1,
            view_ticks: 0,
            local: false,
            clock: 0,
            hud_due: 0,
            announces: Throttle::default(),
            cues: Throttle::default(),
        }
    }

    /// The same match in a session running at `hz` ticks per second.
    #[must_use]
    pub fn at_rate(mut self, hz: f64) -> Self {
        self.hz = hz;
        self
    }

    /// The same match played by a room's mode. Build time: the mode lasts as
    /// long as the match state.
    #[must_use]
    pub fn with_mode(mut self, mode: RoomMode) -> Self {
        if mode.director.needs_two_riders() {
            self.flow.set_min_riders(2);
        }
        self.teams = mode.teams.clone();
        self.mode = mode;
        self
    }

    /// The room's spawn layout, used by mid-round respawns (LAYOUT-3).
    pub(crate) fn spawn_layout(&self) -> &shared::spawn::SpawnLayout {
        &self.mode.layout
    }

    /// Already playing round 1, its players' riders placed by the runner (the lab's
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

    pub fn phase(&self) -> MatchPhase {
        self.flow.phase()
    }

    /// The current round, from 1 (0 while the match waits).
    pub fn round(&self) -> u32 {
        self.flow.round()
    }

    /// Ticks per second of the session.
    pub fn hz(&self) -> f64 {
        self.hz
    }

    /// The display label of the room's mode, empty without one.
    pub fn mode_name(&self) -> &str {
        &self.mode.name
    }

    /// The room's teams and their scores; empty for a free for all.
    pub fn teams(&self) -> &Teams {
        &self.teams
    }

    /// Name of the last round's winner, if it had one.
    pub fn winner(&self) -> Option<&str> {
        self.winner.as_deref()
    }

    /// Ticks left of the current timed pause (`MatchFlow::break_ticks_left`).
    pub fn break_ticks_left(&self) -> Option<u32> {
        self.flow.break_ticks_left()
    }

    /// Play the next match by `rules` (a break between two matches).
    pub fn set_rules(&mut self, rules: MatchRules) {
        self.flow.set_rules(rules);
    }

    /// The status entity, once [`publish_status`] has spawned it.
    pub fn status_entity(&self) -> Option<Entity> {
        self.status
    }

    /// A local game sends nothing, so nothing is rate limited.
    pub(crate) fn set_local(&mut self, local: bool) {
        self.local = local;
    }

    /// The status a clients see before the first tick publishes it.
    pub(crate) fn set_status_entity(&mut self, status: Entity) {
        self.status = Some(status);
    }

    pub(crate) fn initial_status(&self) -> MatchStatus {
        self.status()
    }

    /// The tick a countdown ends on, kept through the round after it.
    pub(crate) fn unfreeze_tick(&self) -> Option<u32> {
        self.unfreeze_tick
    }

    /// Whether the round clock runs out on this tick.
    pub(crate) fn time_up(&self) -> bool {
        self.flow.time_up()
    }

    /// Whole seconds left on the clock of this phase.
    pub(crate) fn secs_left(&self) -> Option<u32> {
        self.flow.secs_left(self.hz).map(u32::from)
    }

    /// Show `hud`, already sanitized.
    pub(crate) fn show_hud(&mut self, hud: ModeHud) {
        self.hud = Some(hud);
    }

    /// Announce `text`, if the rate allows it.
    pub(crate) fn announce(&mut self, mut text: String, color: u32) {
        clip_text(&mut text, shared::MAX_HUD_TEXT);
        if self.local || self.announces.take(self.clock, self.hz, ANNOUNCE_RATE) {
            self.announcement = Announcement {
                seq: self.announcement.seq.wrapping_add(1),
                text,
                color,
            };
        }
    }

    /// Whether the rate allows a sound now; takes it if so.
    pub(crate) fn take_cue(&mut self) -> bool {
        self.local || self.cues.take(self.clock, self.hz, CUE_RATE)
    }

    /// Whether a dead rider may be placed now (see `MatchFlow::may_spawn`).
    pub fn may_spawn(&self, human: bool, players: &Players) -> bool {
        let (sizes, alive) = self.team_figures(players);
        self.flow.may_spawn(human, &roster(players, &sizes, &alive))
    }

    fn team_ids(&self) -> Vec<TeamId> {
        self.teams.0.iter().map(|team| team.id).collect()
    }

    /// The players of each team and the teams with a player alive, as the
    /// flow reads them. Where a balance still comes before the next countdown
    /// (MATCH-9), the sizes are the balanced ones: lopsided teams do not stop
    /// a match that enough players can play.
    fn team_figures(&self, riders: &Players) -> (Vec<usize>, Vec<TeamId>) {
        let ids = self.team_ids();
        if ids.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let sizes = match self.flow.phase() {
            MatchPhase::Free | MatchPhase::Break | MatchPhase::MatchOver => {
                let (each, over) = (riders.all.len() / ids.len(), riders.all.len() % ids.len());
                (0..ids.len())
                    .map(|i| each + usize::from(i < over))
                    .collect()
            }
            MatchPhase::Countdown | MatchPhase::Playing | MatchPhase::WindDown => ids
                .iter()
                .map(|&id| riders.teams.iter().filter(|t| **t == Some(id)).count())
                .collect(),
        };
        let alive = ids
            .into_iter()
            .filter(|&id| {
                riders
                    .all
                    .iter()
                    .zip(&riders.teams)
                    .any(|(&(_, alive, _), &team)| alive && team == Some(id))
            })
            .collect();
        (sizes, alive)
    }

    /// The view of the match the clients get, from the players of the tick.
    fn status(&self) -> MatchStatus {
        MatchStatus {
            mode_name: self.mode.name.clone(),
            rounds: self.flow.rules().rounds,
            round: self.flow.round(),
            phase: self.flow.phase(),
            secs_left: self.flow.secs_left(self.hz),
            winner: self.winner.clone(),
            round_end_reason: self.reason.clone(),
            unfreeze_tick: self.unfreeze_tick,
            respawn_now: self.may_spawn(true, &self.players),
        }
    }
}

fn roster<'a>(riders: &'a Players, sizes: &'a [usize], alive: &'a [TeamId]) -> Roster<'a> {
    Roster {
        team_sizes: sizes,
        teams_alive: alive,
        ..riders.roster()
    }
}

/// Run a match in `app` from build: [`add_match_systems`] and [`begin_match`].
/// The systems below each sit in their [`GameSet`]: `zone::step_zones` and
/// [`count_scores`] in `Observe`, [`advance_match`] in `Direct`,
/// [`publish_status`] then [`drain_deaths`] in `Publish`. The runner adds the
/// `DeathLog` (a client must never hold one) and its own systems.
pub fn add_match(app: &mut App, state: MatchState) {
    add_match_systems(app);
    begin_match(app.world_mut(), state);
}

/// Marks an app whose match systems are registered.
#[derive(Resource)]
struct MatchAdded;

/// The match's systems and messages, once at build: each runs only while a
/// [`MatchState`] exists, so a runner that plays matches on demand (the
/// client's practice) calls [`begin_match`] and [`end_match`] at runtime.
pub fn add_match_systems(app: &mut App) {
    if app.world().contains_resource::<MatchAdded>() {
        return;
    }
    app.insert_resource(MatchAdded);
    configure_sets(app);
    app.add_message::<MatchEvent>();
    app.add_message::<ModeCue>();
    // The countdown holds whatever the runner put in `Simulate` (MATCH-11).
    app.configure_sets(FixedUpdate, GameSet::Simulate.run_if(sim_running));
    let running = resource_exists::<MatchState>;
    app.add_systems(
        FixedUpdate,
        (
            // Both read the tick's result of `simulate_riders` (Simulate
            // comes before Observe); the logs are drained at the end of
            // Publish.
            (zone::step_zones, count_scores)
                .chain()
                .in_set(GameSet::Observe)
                .run_if(running),
            // Places riders for the next tick, after the tick's deaths are
            // judged and before the sim runs again. The soldier rules first:
            // who went on foot is alive for the director (SOL-11). A soldier
            // that rides again leaves its name in `LeftPawns`, so the
            // director still credits its kill.
            // A mode drives its match itself (`mode::advance_mode`).
            (
                crate::soldier::step_soldiers,
                advance_match.run_if(not(resource_exists::<crate::mode::ModeState>)),
            )
                .chain()
                .in_set(GameSet::Direct)
                .run_if(running),
            (publish_status, drain_deaths)
                .chain()
                .in_set(GameSet::Publish)
                .run_if(running),
        ),
    );
}

/// Start a match in `world`: the [`Respawns::ByMatch`] rule, the zone log and
/// the state. The runner has inserted the `DeathLog` (a client must never hold
/// one when it predicts), the draws and the arena.
pub fn begin_match(world: &mut World, state: MatchState) {
    world.insert_resource(Respawns::ByMatch);
    world.insert_resource(ZoneLog::default());
    world.insert_resource(LeftPawns::default());
    world.insert_resource(state);
}

/// End the match: the state, the respawn rule and the zones go. The players
/// and the status entity are the runner's to despawn.
pub fn end_match(world: &mut World) {
    zone::despawn_zones(world);
    world.remove_resource::<MatchState>();
    world.remove_resource::<ZoneLog>();
    world.remove_resource::<LeftPawns>();
    world.remove_resource::<Respawns>();
}

/// Whether a dead rider may be placed now (see [`Respawns`]).
pub fn may_spawn(world: &World, human: bool, players: &Players) -> bool {
    match world.resource::<Respawns>() {
        Respawns::ByMatch => world.resource::<MatchState>().may_spawn(human, players),
        Respawns::Never => false,
    }
}

/// Credit this tick's deaths to the players' and their teams' scores. Reads
/// the log; [`drain_deaths`] empties it at the end of the tick.
pub fn count_scores(
    deaths: Res<DeathLog>,
    mut state: Option<ResMut<MatchState>>,
    mut scores: Query<&mut Standing, With<Player>>,
    owners: PawnOwners,
) {
    if deaths.0.is_empty()
        || state
            .as_deref()
            .is_some_and(|s| s.phase() == MatchPhase::WindDown)
    {
        return;
    }
    let deaths = deaths_by_player(&deaths.0, |pawn| owners.player_of(pawn));
    let team_of = |player| scores.get(player).ok().and_then(|standing| standing.team);
    let credits: Vec<_> = Score::credits(&deaths, team_of)
        .map(|(player, credit)| (player, credit, team_of(player)))
        .collect();
    for (player, credit, team) in credits {
        if let Ok(mut standing) = scores.get_mut(player) {
            standing.score.add(credit);
        }
        if let Some(state) = state.as_deref_mut()
            && let Some(info) = state.teams.0.iter_mut().find(|t| Some(t.id) == team)
        {
            info.score.add(credit);
        }
    }
}

/// Forget the tick's deaths, shots, zone events and departed pawns: every
/// reader has run.
pub fn drain_deaths(
    mut deaths: ResMut<DeathLog>,
    zones: Option<ResMut<ZoneLog>>,
    shots: Option<ResMut<ShotLog>>,
    left: Option<ResMut<LeftPawns>>,
) {
    deaths.0.clear();
    if let Some(mut left) = left {
        left.clear();
    }
    if let Some(mut zones) = zones {
        zones.0.clear();
    }
    if let Some(mut shots) = shots {
        shots.0.clear();
    }
}

/// Tell the runner what the match did ([`MatchEvent`]); a world without the
/// message resource (a bare test world) drops it.
fn emit(world: &mut World, event: MatchEvent) {
    if let Some(mut messages) = world.get_resource_mut::<Messages<MatchEvent>>() {
        messages.write(event);
    }
}

/// Run the match one tick and apply what it decided: joiners get a team, a
/// break balances the teams, the director judges a `Playing` tick, then the
/// flow moves on. Runs after the tick's simulation and death observers.
/// Exclusive: placing riders needs every rider's fresh pose.
pub fn advance_match(world: &mut World) {
    advance_match_with(world, direct);
}

/// [`advance_match`] with who judges a `Playing` tick: `judge` applies what it
/// wants and returns its call to end the round. Returns the step the flow took.
pub(crate) fn advance_match_with(
    world: &mut World,
    judge: impl FnOnce(&mut World, &Players) -> Option<RoundCall>,
) -> MatchStep {
    update_teams(world);
    let mut riders = Players::of(world);
    let call = match world.resource::<MatchState>().phase() {
        MatchPhase::Playing => judge(world, &riders),
        _ => None,
    };
    // The director may have retired some.
    if riders.alive.iter().any(|&r| !is_alive(world, r)) {
        riders = Players::of(world);
    }
    let step = {
        let mut state = world.resource_mut::<MatchState>();
        let (sizes, alive) = state.team_figures(&riders);
        state
            .flow
            .advance_with(&roster(&riders, &sizes, &alive), call.as_ref())
    };
    match step {
        MatchStep::Idle => {}
        MatchStep::Break { new_match } => {
            world.resource_mut::<MatchState>().unfreeze_tick = None;
            if new_match {
                info!(riders = riders.all.len(), "Match: starting");
                emit(world, MatchEvent::Started);
            }
            retire(world, &riders.alive);
        }
        MatchStep::Countdown { new_match } => begin_round(world, &riders, new_match),
        // Keep `unfreeze_tick` through `Playing` so a rollback into countdown ticks stays frozen.
        MatchStep::Go => {}
        MatchStep::RoundOver { reason, winner } => {
            round_over(world, reason, winner, call);
            if world.resource::<MatchState>().rules().wind_down == 0 {
                retire(world, &riders.alive);
            }
        }
        MatchStep::MatchOver => {
            match_over(world);
            retire(world, &riders.alive);
        }
    }
    if !world.resource::<MatchState>().flow.is_running() {
        // Waiting: nothing to show, no zones, and only humans ride.
        let mut state = world.resource_mut::<MatchState>();
        state.winner = None;
        state.reason = None;
        state.unfreeze_tick = None;
        state.hud = state.hud.as_ref().map(|_| ModeHud::default());
        let bots: Vec<Entity> = riders
            .all
            .iter()
            .filter(|(_, alive, human)| *alive && !*human)
            .map(|(entity, ..)| *entity)
            .collect();
        retire(world, &bots);
        zone::despawn_zones(world);
    }
    // SOL-12: nobody stays on foot outside a round, dead soldiers included.
    if matches!(
        world.resource::<MatchState>().phase(),
        MatchPhase::Free | MatchPhase::Break | MatchPhase::MatchOver
    ) {
        crate::soldier::retire_all(world);
    }
    // Kept for `publish_status`, after the runner's break hooks have run.
    world.resource_mut::<MatchState>().players = riders;
    step
}

/// Joiners get a team; in a `Break` the teams are balanced, after whatever the
/// runner changed in the roster at that break (MATCH-9).
fn update_teams(world: &mut World) {
    let (ids, mut joined, new_match, count, phase) = {
        let mut state = world.resource_mut::<MatchState>();
        let ids = state.team_ids();
        if ids.is_empty() {
            return;
        }
        (
            ids,
            std::mem::take(&mut state.joined),
            state.flow.round() == 1,
            state.begun,
            state.flow.phase(),
        )
    };
    team::assign(world, &ids, &mut joined);
    if phase == MatchPhase::Break {
        team::balance(world, &ids, &joined, new_match, count);
    }
    world.resource_mut::<MatchState>().joined = joined;
}

/// What a director reads of one `Playing` tick, gathered in a stable order.
pub(crate) struct Facts {
    pub riders: Vec<RiderFact>,
    /// Named by players.
    pub deaths: Vec<DeathRecord>,
    pub zones: Vec<(u8, ZoneOwner, ZoneEvent)>,
    pub no_humans: bool,
}

pub(crate) fn tick_facts(world: &mut World, riders: &Players) -> Facts {
    let facts: Vec<RiderFact> = riders
        .ordered(world)
        .into_iter()
        .map(|entity| {
            let standing = world.get::<Standing>(entity);
            RiderFact {
                entity,
                team: standing.and_then(|s| s.team),
                alive: is_alive(world, entity),
                score: standing.map_or_else(Score::default, |s| s.score),
            }
        })
        .collect();
    // A pawn that left this tick (a soldier riding again) is named from the
    // record of its departure.
    let left = world.get_resource::<LeftPawns>();
    let deaths = world
        .get_resource::<DeathLog>()
        .map_or_else(Vec::new, |log| {
            deaths_by_player(&log.0, |pawn| {
                crate::rider::player_of(world, pawn)
                    .or_else(|| left.and_then(|left| left.player_of(pawn)))
            })
        });
    let zones = world
        .get_resource::<ZoneLog>()
        .map_or_else(Vec::new, |log| log.0.clone());
    Facts {
        riders: facts,
        deaths,
        zones,
        no_humans: riders.roster().humans_alive == 0
            && world.resource::<MatchState>().flow.rules().respawn == Respawn::Never,
    }
}

/// Show the director this `Playing` tick and apply its effects; returns its
/// call to end the round.
fn direct(world: &mut World, riders: &Players) -> Option<RoundCall> {
    let Facts {
        riders: facts,
        deaths,
        zones,
        no_humans,
    } = tick_facts(world, riders);
    let view = world
        .resource::<MatchState>()
        .mode
        .director
        .needs_view()
        .then(|| match_view(world, riders, &facts, &deaths));
    let actions = {
        let mut state = world.resource_mut::<MatchState>();
        let teams: Vec<(TeamId, Score)> = state.teams.0.iter().map(|t| (t.id, t.score)).collect();
        let snapshot = TickSnapshot {
            riders: &facts,
            teams: &teams,
            deaths: &deaths,
            zones: &zones,
            time_up: state.flow.time_up(),
            no_humans,
        };
        let view = view.map(|mut view| {
            view.engine.time_up = snapshot.time_up;
            view.engine.no_humans = snapshot.no_humans;
            view
        });
        state.mode.director.on_tick(&snapshot, view.as_ref())
    };
    // Each sound once a tick, however often the script asks: every one is sent
    // to every client.
    let mut cued = Vec::new();
    let mut call = None;
    for action in actions {
        match action {
            DirectorAction::EndRound(ended) => {
                call.get_or_insert(ended);
            }
            DirectorAction::Effect(Effect::Points {
                rider,
                team,
                points,
            }) => add_points(world, rider, team, points),
            DirectorAction::Effect(Effect::Retire(rider)) => retire(world, &[rider]),
            DirectorAction::Effect(Effect::Announce { text, color }) => {
                world.resource_mut::<MatchState>().announce(text, color);
            }
            DirectorAction::SetHud(hud) => {
                world.resource_mut::<MatchState>().hud = Some(hud.sanitized());
            }
            DirectorAction::PlayCue(cue) => {
                if cued.contains(&cue) {
                    continue;
                }
                cued.push(cue);
                if world.resource_mut::<MatchState>().take_cue()
                    && let Some(mut cues) = world.get_resource_mut::<Messages<ModeCue>>()
                {
                    cues.write(cue);
                }
            }
        }
    }
    call
}

/// The tick as a scripted mode reads it. Handles are given in the order of
/// `facts`, which no entity's bits decide.
pub(crate) fn match_view(
    world: &mut World,
    players: &Players,
    facts: &[RiderFact],
    deaths: &[DeathRecord],
) -> MatchView {
    let (arena_size, physics) = arena_params(world);
    let zones = zone_views(world);
    let present: BTreeSet<Entity> = facts.iter().map(|fact| fact.entity).collect();
    let (handles, tick, hz) = {
        let mut state = world.resource_mut::<MatchState>();
        state.view_ticks += 1;
        let state = &mut *state;
        // A player that left may still be named by this tick's deaths.
        state.handles.retain(|player, _| {
            present.contains(player)
                || deaths
                    .iter()
                    .any(|d| d.victim == *player || d.cause.killer() == Some(*player))
        });
        for fact in facts {
            state.handles.entry(fact.entity).or_insert_with(|| {
                let handle = RiderHandle(state.next_handle);
                state.next_handle = state.next_handle.saturating_add(1);
                handle
            });
        }
        (state.handles.clone(), state.view_ticks, state.hz)
    };
    let riders = facts
        .iter()
        .filter_map(|fact| {
            let human = players
                .all
                .iter()
                .any(|&(entity, _, human)| entity == fact.entity && human);
            rider_view(world, handles[&fact.entity], fact.entity, human, &physics)
        })
        .collect();
    let deaths = death_views(world, deaths, |player| handles.get(&player).copied());
    MatchView {
        engine: EngineView {
            tick,
            hz,
            dt: (1.0 / hz) as f32,
            arena_size,
            physics,
            paused: false,
            riders,
            human_input: HumanInputView::default(),
            deaths,
            zones,
            time_up: false,
            no_humans: false,
        },
        players: handles
            .into_iter()
            .map(|(player, handle)| (handle, player))
            .collect(),
    }
}

pub(crate) fn add_points(
    world: &mut World,
    rider: Option<Entity>,
    team: Option<TeamId>,
    points: i32,
) {
    if let Some(mut standing) = rider.and_then(|r| world.get_mut::<Standing>(r)) {
        standing.score.points = standing.score.points.saturating_add(points);
    }
    let mut state = world.resource_mut::<MatchState>();
    if let Some(info) = state.teams.0.iter_mut().find(|t| Some(t.id) == team) {
        info.score.points = info.score.points.saturating_add(points);
    }
}

/// Every side of the match with its score: the teams, else the players.
pub(crate) fn sides(world: &mut World) -> Vec<(Side, Score)> {
    let teams = &world.resource::<MatchState>().teams.0;
    if !teams.is_empty() {
        return teams.iter().map(|t| (Side::Team(t.id), t.score)).collect();
    }
    world
        .query_filtered::<(Entity, &Standing), With<Player>>()
        .iter(world)
        .map(|(entity, standing)| (Side::Rider(entity), standing.score))
        .collect()
}

fn side_name(world: &World, side: Side) -> Option<String> {
    match side {
        Side::Rider(rider) => Some(world.get::<Profile>(rider)?.name.clone()),
        Side::Team(team) => {
            let teams = &world.resource::<MatchState>().teams.0;
            Some(teams.iter().find(|t| t.id == team)?.name.clone())
        }
    }
}

/// Record a round's winner and reason.
fn round_over(world: &mut World, end: RoundEnd, winner: Option<Side>, call: Option<RoundCall>) {
    let rules = *world.resource::<MatchState>().rules();
    // A rule's draw stays a draw: the top scorer only breaks a bare time limit.
    let winner = match call {
        Some(_) => winner,
        None => round_winner(&rules, end, winner, || sides(world)),
    };
    let points = world
        .resource::<MatchState>()
        .mode
        .director
        .round_win_points();
    let new_points = match winner {
        Some(Side::Rider(rider)) => world.get_mut::<Standing>(rider).map(|mut standing| {
            standing.score.wins += 1;
            standing.score.points = standing.score.points.saturating_add(points);
            standing.score.points
        }),
        Some(Side::Team(team)) => {
            let mut state = world.resource_mut::<MatchState>();
            state.teams.0.iter_mut().find(|t| t.id == team).map(|info| {
                info.score.wins += 1;
                info.score.points = info.score.points.saturating_add(points);
                info.score.points
            })
        }
        None => None,
    };
    if let Some(total) = new_points {
        let mut state = world.resource_mut::<MatchState>();
        if state.mode.director.score_target_reached(total) {
            state.flow.end_match_after_round();
        }
    }
    let name = winner.and_then(|side| side_name(world, side));
    let reason = call.map_or_else(|| end.label().to_owned(), |call| call.reason);
    info!(winner = ?name, %reason, "Match: round over");
    emit(world, MatchEvent::RoundOver { reason: end });
    let mut state = world.resource_mut::<MatchState>();
    state.winner = name;
    state.reason = Some(reason);
}

/// The winner shown at the end of the match is the match's (RULE-5).
fn match_over(world: &mut World) {
    let sides = sides(world);
    let awards = world.resource::<MatchState>().mode.director.awards_points();
    let name = match_winner(awards, &sides).and_then(|side| side_name(world, side));
    info!(winner = ?name, "Match: over");
    world.resource_mut::<MatchState>().winner = name;
}

/// Write the arena's walls: the boundary and the room's inner walls. Only while
/// no rider is alive (LAYOUT-2): the runner after spawning the arena, then the
/// match before each countdown.
pub fn sync_walls(world: &mut World) {
    let Some(state) = world.get_resource::<MatchState>() else {
        return;
    };
    let inner = state.mode.walls.clone();
    let mut arena = world.query_filtered::<(&ArenaSize, &mut WallSegments), With<Arena>>();
    if let Ok((size, mut walls)) = arena.single_mut(world) {
        let mut next = arena_walls(size.width, size.height);
        next.extend(inner);
        walls.set_if_neq(WallSegments(next));
    }
}

/// Place every player's rider, one after the other, on a clear arena (all
/// trails are gone: the dead lost theirs and the survivors were retired),
/// humans in a new life so their previous round's commands are stale. Then the
/// zones reset.
fn begin_round(world: &mut World, riders: &Players, new_match: bool) {
    let tick = world.get_resource::<SessionTick>().copied();
    let (round, begun, layout, zones, roles) = {
        let mut state = world.resource_mut::<MatchState>();
        state.begun += 1;
        if new_match {
            state.winner = None;
            state.reason = None;
            for team in &mut state.teams.0 {
                team.score = Score::default();
            }
        }
        // The sim runs again on the tick after the countdown's last.
        let countdown = state.flow.rules().intermission.max(1);
        state.unfreeze_tick = tick.map(|t| t.0.wrapping_add(countdown).wrapping_add(1));
        state.mode.director.on_round_start();
        state.hud = state.hud.as_ref().map(|_| ModeHud::default());
        (
            state.flow.round(),
            state.begun,
            state.mode.layout.clone(),
            state.mode.zones.clone(),
            state.mode.director.zone_roles(&state.mode.zones),
        )
    };
    emit(world, MatchEvent::Begun { round, new_match });
    if let Some(mut log) = world.get_resource_mut::<ZoneLog>() {
        log.0.clear();
    }
    sync_walls(world);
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
    let order: Vec<Entity> = match seed {
        Some(_) => riders.ordered(world),
        None => riders.all.iter().map(|&(entity, ..)| entity).collect(),
    };
    // Teammates placed so far: the next formation slot of each team.
    let mut placed: Vec<TeamId> = Vec::new();
    for entity in order {
        let spot = match (seed, player_index(world, entity)) {
            (Some(seed), Some(index)) => crate::draws::draw(seed, Draw::RoundSpot, begun, index),
            _ => entity.to_bits().wrapping_add(begun),
        };
        let team = team_of(world, entity);
        let slot = placed.iter().filter(|t| Some(**t) == team).count();
        placed.extend(team);
        let pawn = rider_of(world, entity);
        let mut player = world.entity_mut(entity);
        player.remove::<InitialSpawn>();
        if new_match && let Some(mut standing) = player.get_mut::<Standing>() {
            standing.score = Score::default();
        }
        let human = player.contains::<Human>();
        let Some(pawn) = pawn else {
            warn!(
                ?entity,
                "Match: a player without a rider sits this round out"
            );
            continue;
        };
        let mut rider = world.entity_mut(pawn);
        let mut generation = rider.get::<Life>().and_then(|life| life.generation);
        if human && let Some(next) = generation.and_then(LifeGeneration::next) {
            generation = Some(next);
            if let Some(mut life) = rider.get_mut::<Life>() {
                life.generation = generation;
            }
        }
        match field.place_by(&layout, team, slot, spot) {
            Some(spawn) => {
                rider.insert(field.placed(&spawn, generation));
                // A bot starts the round with a fresh brain: no plan, no
                // target.
                // (A runner that seats bots inserts `Draws`.)
                if let Some(mut bot) = world.get_mut::<BotBrain>(entity)
                    && let Some(draws) = draws
                {
                    let seat = RiderIndex::Seat(bot.brain.slot());
                    let brain = draws.pick(Draw::RoundBrain, begun, seat);
                    bot.brain = bot.brain.reborn(brain);
                }
            }
            None => warn!(
                ?entity,
                "Match: no safe spawn, the rider sits this round out"
            ),
        }
    }
    zone::reset_zones(world, &zones, &roles);
}

/// Mirror the match into the status entity: [`MatchStatus`], [`Announcement`],
/// [`Teams`] in a room with teams, and the room's [`FogRules`] when there are
/// some; the runner adds what the network needs to it. A changing [`ModeHud`]
/// goes out [`HUD_PER_SEC`] times a second at most, the latest one; at once
/// with a new phase or an error.
pub fn publish_status(world: &mut World) {
    let mut state = world.resource_mut::<MatchState>();
    state.clock += 1;
    let (clock, mut hud_due) = (state.clock, state.hud_due);
    let hud_gap = if state.local {
        0
    } else {
        ticks_between(HUD_PER_SEC, state.hz)
    };
    let state = world.resource::<MatchState>();
    let status = state.status();
    let announcement = state.announcement.clone();
    let teams = (!state.teams.0.is_empty()).then(|| state.teams.clone());
    let fog = state.fog;
    let hud = state.hud.clone();
    let existing = state
        .status
        .filter(|&entity| world.get::<MatchStatus>(entity).is_some());
    let Some(existing) = existing else {
        let mut entity = world.spawn((status, announcement));
        if let Some(teams) = teams {
            entity.insert(teams);
        }
        if let Some(fog) = fog {
            entity.insert(fog);
        }
        if let Some(hud) = hud {
            entity.insert(hud);
        }
        let entity = entity.id();
        world.resource_mut::<MatchState>().status = Some(entity);
        return;
    };
    let mut entity = world.entity_mut(existing);
    let new_phase = entity
        .get::<MatchStatus>()
        .is_some_and(|shown| shown.phase != status.phase);
    if let Some(mut current) = entity.get_mut::<MatchStatus>() {
        current.set_if_neq(status);
    }
    if let Some(mut current) = entity.get_mut::<Announcement>() {
        current.set_if_neq(announcement);
    }
    if let Some(teams) = teams
        && let Some(mut current) = entity.get_mut::<Teams>()
    {
        current.set_if_neq(teams);
    }
    if let Some(hud) = hud {
        match entity.get_mut::<ModeHud>() {
            Some(mut current) => {
                let urgent = new_phase || hud.error.is_some();
                if (urgent || clock >= hud_due) && current.set_if_neq(hud) {
                    hud_due = clock + hud_gap;
                }
            }
            None => {
                entity.insert(hud);
            }
        }
    }
    world.resource_mut::<MatchState>().hud_due = hud_due;
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{DVec2, Vec2};
    use shared::{EndRules, Pose, Zone, ZoneMeter, ZoneState};

    const COUNTDOWN: u32 = 3;

    #[test]
    fn a_throttle_allows_a_burst_then_the_rate() {
        let mut throttle = Throttle::default();
        let rate = (2.0, 4);
        let second = shared::TICK_HZ as u64;
        let allowed = |throttle: &mut Throttle, now| {
            (0..10)
                .filter(|_| throttle.take(now, shared::TICK_HZ, rate))
                .count()
        };
        assert_eq!(allowed(&mut throttle, 0), 4);
        assert_eq!(allowed(&mut throttle, second), 2);
        assert_eq!(allowed(&mut throttle, 100 * second), 4);
    }

    fn rules(rounds: u32, limit: Option<u32>) -> MatchRules {
        MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: limit,
                last_standing: true,
                no_human_left: Some(2),
            },
            rounds,
            intermission: COUNTDOWN,
            wind_down: 0,
            final_intermission: 5,
            needs_human: true,
        }
    }

    /// An app that runs the match's tick, with an arena and `n` riders (the
    /// first is a human). Nothing moves them: `simulate_riders` is not added.
    fn app_with(state: MatchState, size: ArenaSize, n: usize) -> (App, Vec<Entity>) {
        let mut app = App::new();
        app.insert_resource(DeathLog::default());
        app.insert_resource(Draws::Seeded(1));
        add_match(&mut app, state);
        app.world_mut().spawn((
            Arena,
            size,
            WallSegments(arena_walls(size.width, size.height)),
        ));
        let riders = (0..n).map(|i| join(&mut app, i)).collect();
        (app, riders)
    }

    fn plain(rules: MatchRules, n: usize) -> (App, Vec<Entity>) {
        app_with(MatchState::new(rules), ArenaSize::default(), n)
    }

    fn preset(id: &str, n: usize) -> (App, Vec<Entity>) {
        let text = scene::room::PRESETS
            .iter()
            .find(|p| p.id == id)
            .unwrap()
            .text;
        let (config, _) = scene::room::GameConfig::parse(text, std::path::Path::new("")).unwrap();
        let state = MatchState::new(config.rules(shared::TICK_HZ, true).unwrap())
            .with_mode(RoomMode::of(&config));
        app_with(state, config.arena_size(), n)
    }

    /// A player and its rider; the player is what the match judges.
    fn join(app: &mut App, i: usize) -> Entity {
        let (player, _) = crate::rider::spawn_player(
            app.world_mut(),
            (
                Player,
                Standing::default(),
                Profile::named(format!("r{i}")),
                crate::draws::JoinOrder(i as u64),
            ),
            (i == 0).then_some(LifeGeneration(7)),
        );
        if i == 0 {
            app.world_mut().entity_mut(player).insert(Human);
        }
        player
    }

    fn rider(app: &App, player: Entity) -> Entity {
        rider_of(app.world(), player).unwrap()
    }

    fn tick(app: &mut App) {
        app.world_mut().run_schedule(FixedUpdate);
    }

    fn until(app: &mut App, phase: MatchPhase) {
        for _ in 0..10_000 {
            if app.world().resource::<MatchState>().phase() == phase {
                return;
            }
            tick(app);
        }
        panic!("never reached {phase:?}");
    }

    fn kill(app: &mut App, player: Entity) {
        let rider = rider(app, player);
        app.world_mut().get_mut::<Life>(rider).unwrap().alive = false;
    }

    fn alive(app: &App, player: Entity) -> bool {
        app.world().get::<Life>(rider(app, player)).unwrap().alive
    }

    fn move_to(app: &mut App, player: Entity, at: DVec2) {
        let rider = rider(app, player);
        app.world_mut().get_mut::<Pose>(rider).unwrap().position = at;
    }

    fn team(app: &App, rider: Entity) -> TeamId {
        team_of(app.world(), rider).unwrap()
    }

    fn status(app: &mut App) -> MatchStatus {
        app.world_mut()
            .query::<&MatchStatus>()
            .single(app.world())
            .expect("one status")
            .clone()
    }

    #[test]
    fn the_world_follows_a_round_from_placement_to_the_next_one() {
        let (mut app, riders) = plain(rules(2, None), 3);
        until(&mut app, MatchPhase::Playing);
        assert!(riders.iter().all(|&r| alive(&app, r)));
        let generation = |app: &App| {
            app.world()
                .get::<Life>(rider(app, riders[0]))
                .unwrap()
                .generation
                .unwrap()
                .0
        };
        assert_eq!(generation(&app), 8);
        let heads: Vec<Vec2> = riders
            .iter()
            .map(|&r| app.world().get::<Pose>(rider(&app, r)).unwrap().pos_f32())
            .collect();
        assert!(heads[0].distance(heads[1]) >= shared::spawn::SPAWN_CLEARANCE);

        kill(&mut app, riders[1]);
        kill(&mut app, riders[2]);
        tick(&mut app);
        let now = status(&mut app);
        assert_eq!(now.phase, MatchPhase::WindDown);
        assert_eq!(now.winner.as_deref(), Some("r0"));
        assert_eq!(
            now.round_end_reason.as_deref(),
            Some(RoundEnd::LastStanding.label())
        );
        assert_eq!(
            app.world().get::<Standing>(riders[0]).unwrap().score.wins,
            1
        );
        assert!(!alive(&app, riders[0]), "no wind-down: retired at once");

        until(&mut app, MatchPhase::Playing);
        assert_eq!(status(&mut app).round, 2);
        assert!(alive(&app, riders[1]));
        assert_eq!(generation(&app), 9);
    }

    #[test]
    fn the_countdown_holds_the_sim_and_names_the_tick_it_resumes_on() {
        #[derive(Resource, Default)]
        struct Simulated(Vec<u32>);
        let (mut app, riders) = plain(rules(2, None), 2);
        app.init_resource::<Simulated>();
        app.init_resource::<SessionTick>();
        app.add_systems(
            FixedUpdate,
            (|tick: Res<SessionTick>, mut ran: ResMut<Simulated>| ran.0.push(tick.0))
                .in_set(GameSet::Simulate),
        );
        let mut now = 100;
        let mut step = |app: &mut App| {
            now += 1;
            app.insert_resource(SessionTick(now));
            tick(app);
            now
        };
        step(&mut app);
        let placed_on = step(&mut app);
        assert_eq!(status(&mut app).phase, MatchPhase::Countdown);
        assert!(
            riders.iter().all(|&r| alive(&app, r)),
            "visible, not moving"
        );
        let resumes = status(&mut app).unfreeze_tick.unwrap();
        for _ in 0..COUNTDOWN + 1 {
            step(&mut app);
        }
        let ran = &app.world().resource::<Simulated>().0;
        let next = ran.iter().find(|&&t| t > placed_on).copied();
        assert_eq!(next, Some(resumes));
        // Kept through Playing so client rollbacks into countdown ticks stay frozen.
        assert_eq!(status(&mut app).unfreeze_tick, Some(resumes));
    }

    #[test]
    fn a_wind_down_keeps_the_survivor_riding_then_retires_it() {
        let rules = MatchRules {
            wind_down: 3,
            ..rules(2, None)
        };
        let (mut app, riders) = plain(rules, 2);
        until(&mut app, MatchPhase::Playing);
        kill(&mut app, riders[1]);
        tick(&mut app);
        assert_eq!(status(&mut app).phase, MatchPhase::WindDown);
        assert!(alive(&app, riders[0]));
        until(&mut app, MatchPhase::Break);
        assert!(!alive(&app, riders[0]));
    }

    #[test]
    fn a_rider_joining_mid_round_waits_and_is_placed_with_the_next_round() {
        let (mut app, riders) = plain(rules(3, None), 3);
        until(&mut app, MatchPhase::Playing);
        let late = join(&mut app, 3);
        app.world_mut().entity_mut(late).insert(InitialSpawn);
        tick(&mut app);
        assert!(!alive(&app, late));
        assert_eq!(status(&mut app).phase, MatchPhase::Playing);
        for &rider in &riders[1..] {
            kill(&mut app, rider);
        }
        tick(&mut app);
        until(&mut app, MatchPhase::Playing);
        assert!(alive(&app, late));
        assert!(!app.world().entity(late).contains::<InitialSpawn>());
    }

    #[test]
    fn the_round_ends_when_the_last_human_is_out_and_bots_wait_without_humans() {
        let (mut app, riders) = plain(rules(3, None), 3);
        until(&mut app, MatchPhase::Playing);
        kill(&mut app, riders[0]);
        tick(&mut app);
        assert_eq!(status(&mut app).phase, MatchPhase::Playing);
        assert!(alive(&app, riders[1]));
        tick(&mut app);
        assert_eq!(status(&mut app).phase, MatchPhase::WindDown);
        assert_eq!(status(&mut app).winner, None);

        app.world_mut().despawn(riders[0]);
        for _ in 0..10 {
            tick(&mut app);
        }
        assert_eq!(status(&mut app).phase, MatchPhase::Free);
        assert!(!alive(&app, riders[1]) && !alive(&app, riders[2]));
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
        let (mut app, riders) = plain(rules, 2);
        until(&mut app, MatchPhase::Playing);
        app.world_mut()
            .get_mut::<Standing>(riders[1])
            .unwrap()
            .score
            .kills = 2;
        until(&mut app, MatchPhase::MatchOver);
        let now = status(&mut app);
        assert_eq!(now.winner.as_deref(), Some("r1"));
        assert!(!now.respawn_now, "nobody respawns on the end screen");
    }

    #[test]
    fn teams_fill_evenly_and_move_only_the_newest_at_a_break() {
        let (mut app, riders) = preset("fortress", 6);
        until(&mut app, MatchPhase::Playing);
        let side = |app: &App, id: TeamId| -> Vec<Entity> {
            riders
                .iter()
                .copied()
                .filter(|&r| app.world().get_entity(r).is_ok() && team(app, r) == id)
                .collect()
        };
        let (blue, gold) = (side(&app, TeamId(0)), side(&app, TeamId(1)));
        assert_eq!((blue.len(), gold.len()), (3, 3));
        // The team without the human loses two riders mid-match.
        let human_team = team(&app, riders[0]);
        let (stay, leave) = if human_team == TeamId(0) {
            (blue, gold)
        } else {
            (gold, blue)
        };
        for &rider in &leave[..2] {
            app.world_mut().despawn(rider);
        }
        tick(&mut app);
        assert!(
            stay.iter().all(|&r| team(&app, r) == human_team),
            "not mid-round"
        );
        kill(&mut app, leave[2]);
        until(&mut app, MatchPhase::WindDown);
        until(&mut app, MatchPhase::Countdown);
        // 3 against 1: the newest of the three moved.
        let newest = *stay
            .iter()
            .max_by_key(|r| riders.iter().position(|x| x == *r))
            .unwrap();
        assert_ne!(team(&app, newest), human_team);
        assert!(
            stay.iter()
                .filter(|&&r| r != newest)
                .all(|&r| team(&app, r) == human_team)
        );
    }

    #[test]
    fn fortress_places_the_formation_and_a_conquest_wins_the_round() {
        let (mut app, riders) = preset("fortress", 4);
        until(&mut app, MatchPhase::Countdown);
        for &rider in &riders {
            let x = app
                .world()
                .get::<Pose>(super::rider_of(app.world(), rider).unwrap())
                .unwrap()
                .position
                .x;
            let side = if team(&app, rider) == TeamId(0) {
                -600.0
            } else {
                600.0
            };
            assert_eq!(x, side);
        }
        until(&mut app, MatchPhase::Playing);
        // A Blue rider sits in the Gold base until it falls.
        let attacker = riders
            .iter()
            .copied()
            .find(|&r| team(&app, r) == TeamId(0))
            .unwrap();
        for &rider in &riders {
            move_to(&mut app, rider, DVec2::ZERO);
        }
        move_to(&mut app, attacker, DVec2::new(500.0, 0.0));
        tick(&mut app);
        let meters = |app: &mut App| -> Vec<ZoneState> {
            let mut zones: Vec<(f32, ZoneState)> = app
                .world_mut()
                .query::<(&Zone, &ZoneMeter)>()
                .iter(app.world())
                .map(|(zone, meter)| match zone.shape {
                    shared::ZoneShape::Circle { center, .. } => (center.x, meter.state),
                    shared::ZoneShape::Rect { a, .. } => (a.x, meter.state),
                })
                .collect();
            zones.sort_by(|a, b| a.0.total_cmp(&b.0));
            zones.into_iter().map(|z| z.1).collect()
        };
        assert_eq!(meters(&mut app), [ZoneState::Idle, ZoneState::Active]);
        until(&mut app, MatchPhase::WindDown);
        let now = status(&mut app);
        assert_eq!(now.winner.as_deref(), Some("Blue"));
        assert_eq!(now.round_end_reason.as_deref(), Some("Fortress conquered"));
        let announced = app
            .world_mut()
            .query::<&Announcement>()
            .single(app.world())
            .unwrap();
        assert_eq!(announced.seq, 1);
        let teams = app
            .world_mut()
            .query::<&Teams>()
            .single(app.world())
            .unwrap();
        assert_eq!(teams.0[0].score.wins, 1);
        // The next countdown resets the zones.
        until(&mut app, MatchPhase::Countdown);
        assert_eq!(meters(&mut app), [ZoneState::Idle, ZoneState::Idle]);
    }

    #[test]
    fn leaving_the_sumo_ring_retires_a_rider_and_the_last_one_wins() {
        let (mut app, riders) = preset("sumo", 3);
        until(&mut app, MatchPhase::Playing);
        tick(&mut app);
        assert!(riders.iter().all(|&r| alive(&app, r)), "no one left yet");
        for &rider in &riders[1..] {
            move_to(&mut app, rider, DVec2::new(5000.0, 0.0));
        }
        tick(&mut app);
        assert!(!alive(&app, riders[1]) && !alive(&app, riders[2]));
        assert_eq!(
            app.world().get::<Standing>(riders[1]).unwrap().score.deaths,
            0
        );
        assert_eq!(status(&mut app).winner.as_deref(), Some("r0"));
    }
}
