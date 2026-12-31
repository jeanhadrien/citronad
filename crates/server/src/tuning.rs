//! Live tuning of a room: the match physics, the arena, the turn timing, the
//! turn interval, the match rules and the fog, changed while the server runs.
//!
//! A source of values ([`TuningSource`]) proposes a [`MatchTuning`]; the server
//! applies it in a `Break` ([`apply_pending`], in `GameSet::Break`, after
//! `game::round::advance_match`), when every rider is retired and no trail
//! exists, if the countdown that follows lasts at least [`TUNING_HOLD_SECS`].
//! Nothing is applied in any other phase. Match rules wait for the break that
//! opens a match (a match is never played by two rule sets).
//! Nothing here checks a value: it applies what it is given. The file checks of
//! `config.rs` guard files only.
//!
//! Only one source exists now, [`TuningSource::Cell`]: a cell shared with
//! whoever proposes (the client that hosts the server, later). A watched file
//! adds a variant and its poll, nothing else.

use std::sync::{Arc, Mutex, MutexGuard};

use bevy::prelude::*;
use bevy::reflect::structs::Struct;
use shared::match_rules::RESPAWN_DELAY_TICKS;
use shared::{
    Arena, ArenaSize, EndRules, FogRules, MatchPhase, MatchRules, NetParams, Respawn, SimParams,
    TICK_HZ, TurnInterval,
};

use scene::room::{secs_of, ticks_of};

use game::round::MatchState;

/// Shortest countdown after which a change applies: the clients
/// must receive the new values before any rider is alive, which is longer than
/// a rollback (60 ticks at 120 Hz).
pub const TUNING_HOLD_SECS: f64 = 0.5;

/// [`TUNING_HOLD_SECS`] in ticks of `hz`.
pub fn hold_ticks(hz: f64) -> u32 {
    ticks_of(TUNING_HOLD_SECS, hz)
}

/// The tick rate of the room this world runs.
pub(crate) fn rate_of(world: &World) -> f64 {
    world
        .get_resource::<shared::TickRate>()
        .map_or(TICK_HZ, |rate| rate.hz())
}
/// Notes kept, newest last.
const NOTES_MAX: usize = 16;
/// An arena side from which the server warns about the bots' cost.
const BIG_ARENA_SIDE: f32 = 10_000.0;

/// The match rules in the units a person edits (seconds), unchecked.
/// `MatchRules` is the same data in ticks. `needs_human` is always true: a
/// match always needs a human.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct MatchRulesDraft {
    pub rounds: u32,
    /// Round length; 0 for no time limit.
    pub round_secs: f64,
    /// Whether a dead rider comes back during the round (`respawn = "anytime"`).
    pub respawn_anytime: bool,
    /// Wait before a bot respawns in a round with respawns.
    pub respawn_delay_secs: f64,
    pub last_standing: bool,
    pub end_without_humans: bool,
    pub end_without_humans_secs: f64,
    /// The countdown before each round.
    pub intermission_secs: f64,
    /// Riding on after a round is decided.
    pub wind_down_secs: f64,
    pub end_screen_secs: f64,
}

impl MatchRulesDraft {
    /// The rules in seconds, at `hz` ticks per second.
    pub fn from_rules(rules: &MatchRules, hz: f64) -> Self {
        Self {
            rounds: rules.rounds,
            round_secs: rules.end.time_limit.map_or(0.0, |ticks| secs_of(ticks, hz)),
            respawn_anytime: matches!(rules.respawn, Respawn::After(_)),
            respawn_delay_secs: secs_of(rules.respawn.delay().unwrap_or(RESPAWN_DELAY_TICKS), hz),
            last_standing: rules.end.last_standing,
            end_without_humans: rules.end.no_human_left.is_some(),
            end_without_humans_secs: rules
                .end
                .no_human_left
                .map_or(scene::room::NO_HUMAN_DELAY_SECS.into(), |ticks| {
                    secs_of(ticks, hz)
                }),
            intermission_secs: secs_of(rules.intermission, hz),
            wind_down_secs: secs_of(rules.wind_down, hz),
            end_screen_secs: secs_of(rules.final_intermission, hz),
        }
    }

    /// The rules in ticks of `hz`.
    pub fn to_rules(&self, hz: f64) -> MatchRules {
        MatchRules {
            respawn: if self.respawn_anytime {
                Respawn::After(ticks_of(self.respawn_delay_secs, hz))
            } else {
                Respawn::Never
            },
            end: EndRules {
                time_limit: (self.round_secs > 0.0).then(|| ticks_of(self.round_secs, hz)),
                last_standing: self.last_standing,
                no_human_left: self
                    .end_without_humans
                    .then(|| ticks_of(self.end_without_humans_secs, hz)),
            },
            rounds: self.rounds,
            intermission: ticks_of(self.intermission_secs, hz),
            wind_down: ticks_of(self.wind_down_secs, hz),
            final_intermission: ticks_of(self.end_screen_secs, hz),
            needs_human: true,
        }
    }
}

/// Everything a break can change.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchTuning {
    pub physics: SimParams,
    pub arena: ArenaSize,
    /// The room's minimum turn interval, seconds (`TurnInterval::from_secs`).
    pub turn_interval_secs: f64,
    /// Applied at the break that opens the next match.
    pub rules: MatchRulesDraft,
    /// `None`: no fog.
    pub fog: Option<FogRules>,
    pub net: NetParams,
}

impl Default for MatchTuning {
    /// The compiled defaults, with the default match rules and no fog.
    fn default() -> Self {
        Self {
            physics: SimParams::DEFAULT,
            arena: ArenaSize::default(),
            turn_interval_secs: shared::MIN_TURN_INTERVAL_SECS,
            rules: MatchRulesDraft::from_rules(&MatchRules::default(), TICK_HZ),
            fog: None,
            net: NetParams::DEFAULT,
        }
    }
}

/// What the cell holds: what was asked, what plays, and what to tell the
/// person.
#[derive(Clone, Debug)]
pub struct TuningState {
    /// Proposed, not fully applied yet.
    pub pending: Option<MatchTuning>,
    /// Roster text proposed, not applied yet (`roster::apply_roster`).
    pub pending_roster: Option<String>,
    /// What plays now.
    pub applied: MatchTuning,
    /// The text of the roster that plays now (the builtin string or the
    /// config's file); empty in a room without bots.
    pub roster: String,
    /// Warnings and waits for the person: guards that fired, a break too
    /// short to apply in. Newest last, no repeats.
    pub notes: Vec<String>,
    /// Counts proposals, so the server notices a new one without comparing
    /// values (which may be NaN).
    proposals: u64,
}

impl TuningState {
    pub fn new(applied: MatchTuning) -> Self {
        Self {
            pending: None,
            pending_roster: None,
            applied,
            roster: String::new(),
            notes: Vec::new(),
            proposals: 0,
        }
    }

    /// Ask for `tuning` at the next break. Never refuses.
    pub fn propose(&mut self, tuning: MatchTuning) {
        self.pending = Some(tuning);
        self.proposals += 1;
    }

    /// Ask for the roster `text` at the next break. Never refuses: text that
    /// does not parse is a note when the break comes.
    pub fn propose_roster(&mut self, text: String) {
        self.pending_roster = Some(text);
    }

    /// Record a note unless it is already there.
    pub fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.notes.contains(&text) {
            if self.notes.len() >= NOTES_MAX {
                self.notes.remove(0);
            }
            self.notes.push(text);
        }
    }
}

pub type TuningCell = Arc<Mutex<TuningState>>;

pub fn lock(cell: &TuningCell) -> MutexGuard<'_, TuningState> {
    cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where proposals come from.
#[derive(Clone)]
pub enum TuningSource {
    /// A cell the proposer holds a clone of.
    Cell(TuningCell),
}

impl TuningSource {
    /// A new cell whose `applied` is `initial`.
    pub fn cell(initial: MatchTuning) -> Self {
        Self::Cell(Arc::new(Mutex::new(TuningState::new(initial))))
    }

    pub fn state(&self) -> TuningCell {
        match self {
            Self::Cell(cell) => Arc::clone(cell),
        }
    }
}

/// Values a room starts with instead of its config's: put on the app before
/// `add_game` (a restarted room carries the workbench's values over). Taken as
/// written, no file checks.
#[derive(Resource, Clone, Debug)]
pub struct InitialTuning(pub MatchTuning);

/// The room's source of tuning, a resource of every match server.
#[derive(Resource, Clone)]
pub struct Tuning(pub TuningSource);

/// The proposal the server is applying, copied out of the source by
/// [`poll_tuning`].
#[derive(Resource, Default)]
pub struct Pending {
    tuning: Option<MatchTuning>,
    /// The proposal serial `tuning` came from.
    seen: u64,
    /// The physics, arena, timing and fog of `tuning` are in the world.
    parts_done: bool,
}

/// Copy a new proposal out of the source. Runs before `advance_match`.
pub fn poll_tuning(tuning: Res<Tuning>, mut pending: ResMut<Pending>) {
    let TuningSource::Cell(cell) = &tuning.0;
    let state = lock(cell);
    if state.proposals != pending.seen {
        pending.seen = state.proposals;
        pending.tuning = state.pending.clone();
        pending.parts_done = false;
    }
}

/// `key old -> new` for every field of two reflected structs that differs.
fn changed_keys<T: Struct>(prefix: &str, old: &T, new: &T, out: &mut Vec<String>) {
    for i in 0..old.field_len() {
        let (Some(a), Some(b), Some(name)) = (old.field_at(i), new.field_at(i), old.name_at(i))
        else {
            continue;
        };
        let same = a.reflect_partial_eq(b).unwrap_or(false)
            // NaN against NaN is no change.
            || format!("{a:?}") == format!("{b:?}");
        if !same {
            out.push(format!("{prefix}.{name} {a:?} -> {b:?}"));
        }
    }
}

/// Guards that need a person to know: what the new values will do to the
/// server, the bots or the spawn search. Nothing is refused.
fn guard_notes(tuning: &MatchTuning, notes: &mut Vec<String>) {
    let clearance = tuning.physics.spawn_clearance;
    if clearance.is_nan() || clearance <= 0.0 {
        notes.push(format!(
            "spawn_clearance {clearance} is not above 0: the spawn search falls back to a coarse grid"
        ));
    }
    let ArenaSize { width, height } = tuning.arena;
    let positive = |side: f32| side.is_finite() && side > 0.0;
    if !(positive(width) && positive(height)) {
        notes.push(format!(
            "arena {width} x {height} is not a positive size: riders cannot be placed"
        ));
        return;
    }
    let (grid, _) = bots::space::Grid::for_arena(tuning.arena);
    info!(
        width,
        height,
        cells = grid.cells(),
        estimated_mb = grid.cells() as f64 * bots::space::BYTES_PER_CELL as f64 / 1.0e6,
        "Tuning: the bots' grid for the arena (per bot thread)"
    );
    if width.max(height) > BIG_ARENA_SIDE {
        warn!(width, height, "Tuning: an arena this big slows the bots");
        notes.push(format!(
            "arena {width} x {height}: the bots' grids grow with the area and may fall behind"
        ));
    }
}

/// The tuning applied at a break, written into the world. Returns the keys
/// that changed.
fn apply_parts(world: &mut World, tuning: &MatchTuning) -> Vec<String> {
    let mut changes = Vec::new();
    let mut reset_bots = false;
    {
        let mut arena =
            world.query_filtered::<(&mut SimParams, &mut ArenaSize, &mut NetParams), With<Arena>>();
        if let Ok((mut sim, mut size, mut net)) = arena.single_mut(world) {
            let before = changes.len();
            changed_keys("physics", &*sim, &tuning.physics, &mut changes);
            if changes.len() > before {
                *sim = tuning.physics;
                reset_bots = true;
            }
            let before = changes.len();
            changed_keys("net", &*net, &tuning.net, &mut changes);
            if changes.len() > before {
                *net = tuning.net;
            }
            if *size != tuning.arena {
                changes.push(format!(
                    "arena {} x {} -> {} x {}",
                    size.width, size.height, tuning.arena.width, tuning.arena.height
                ));
                *size = tuning.arena;
                reset_bots = true;
            }
        } else {
            warn!("Tuning: no arena to tune");
        }
    }

    // The boundary follows the size; the room's inner walls stay.
    game::round::sync_walls(world);

    // The room's turn rule lives on the Arena, replicated with it.
    let hz = rate_of(world);
    let interval = TurnInterval::from_secs(tuning.turn_interval_secs, hz);
    if let Ok(mut current) = world
        .query_filtered::<&mut TurnInterval, With<Arena>>()
        .single_mut(world)
        && *current != interval
    {
        changes.push(format!(
            "turn interval {} -> {} ticks",
            current.0, interval.0
        ));
        *current = interval;
    }

    let (status, fog) = {
        let state = world.resource::<MatchState>();
        (state.status_entity(), state.fog)
    };
    if format!("{fog:?}") != format!("{:?}", tuning.fog) {
        changes.push(format!("fog {:?} -> {:?}", fog, tuning.fog));
        world.resource_mut::<MatchState>().fog = tuning.fog;
        if let Some(entity) = status.filter(|e| world.get_entity(*e).is_ok()) {
            match tuning.fog {
                Some(rules) => {
                    world.entity_mut(entity).insert(rules);
                }
                None => {
                    world.entity_mut(entity).remove::<FogRules>();
                }
            }
        }
    }

    if reset_bots && let Some(mut memory) = world.get_resource_mut::<game::bot::BotMemory>() {
        // Rings, geometry and the trail cap are of the old values; every
        // trail is empty anyway.
        *memory = game::bot::BotMemory::default();
    }
    changes
}

/// Apply a pending proposal in a `Break` (MATCH-9). Runs in `GameSet::Break`,
/// after the tick's `advance_match` (every rider is retired by then) and before
/// the next tick's countdown places them.
pub(crate) fn apply_pending(world: &mut World) {
    // A mode without a match has no break to apply in.
    if !world.contains_resource::<MatchState>() {
        if world
            .get_resource::<Pending>()
            .is_some_and(|p| p.tuning.is_some())
        {
            let cell = world.resource::<Tuning>().0.state();
            lock(&cell).note("pending: the mode plays no match, so nothing can apply");
        }
        return;
    }
    crate::roster::apply_roster(world);
    let Some(mut pending) = world.remove_resource::<Pending>() else {
        return;
    };
    let (phase, round) = {
        let state = world.resource::<MatchState>();
        (state.phase(), state.round())
    };
    let Some(tuning) = pending
        .tuning
        .clone()
        .filter(|_| phase == MatchPhase::Break)
    else {
        world.insert_resource(pending);
        return;
    };
    let cell = world.resource::<Tuning>().0.state();
    let hz = rate_of(world);
    let hold = hold_ticks(hz);

    // The rules wait for the break that opens a match.
    let rules = tuning.rules.to_rules(hz);
    if round == 1 && rules != *world.resource::<MatchState>().rules() {
        info!(?rules, "Tuning applied: match rules");
        world.resource_mut::<MatchState>().set_rules(rules);
        lock(&cell).applied.rules = tuning.rules;
    }

    if !pending.parts_done {
        // The countdown that follows is the time the clients have.
        if world.resource::<MatchState>().rules().intermission < hold {
            lock(&cell).note(format!(
                "pending: breaks shorter than {:.1} s, so nothing can apply",
                secs_of(hold, hz)
            ));
        } else {
            let mut notes = Vec::new();
            guard_notes(&tuning, &mut notes);
            let changes = apply_parts(world, &tuning);
            if changes.is_empty() {
                debug!("Tuning: nothing changed in the physics, arena, timing or fog");
            } else {
                info!(changes = %changes.join(", "), "Tuning applied");
            }
            let mut state = lock(&cell);
            for note in notes {
                state.note(note);
            }
            state
                .notes
                .retain(|n| !n.starts_with("pending: breaks shorter"));
            state.applied = MatchTuning {
                rules: state.applied.rules,
                ..tuning.clone()
            };
            pending.parts_done = true;
        }
    }

    if pending.parts_done && rules == *world.resource::<MatchState>().rules() {
        pending.tuning = None;
        let mut state = lock(&cell);
        state.applied.rules = tuning.rules;
        // A newer proposal stays.
        if state.proposals == pending.seen {
            state.pending = None;
        }
    }
    world.insert_resource(pending);
}

/// Put `source` in `app`: the `Tuning` and `Pending` resources and the poll.
/// For a match director.
pub fn install(app: &mut App, source: TuningSource) {
    app.insert_resource(Tuning(source));
    app.init_resource::<Pending>();
    game::configure_sets(app);
    app.add_systems(
        FixedUpdate,
        // Reads the source, then the break applies it (`Break` is after
        // `advance_match` of `Direct`, which is after `simulate_riders`).
        (poll_tuning, apply_pending)
            .chain()
            .in_set(game::GameSet::Break),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::{WallSegments, arena_walls};

    /// The hold at the compiled rate, which the test rooms run at.
    const TUNING_HOLD_TICKS: u32 = 60;

    #[test]
    fn rules_round_trip_through_their_draft() {
        let rules = MatchRules {
            respawn: Respawn::After(240),
            end: EndRules {
                time_limit: Some(90 * 120),
                last_standing: false,
                no_human_left: Some(480),
            },
            rounds: 5,
            intermission: 360,
            wind_down: 240,
            final_intermission: 960,
            needs_human: true,
        };
        assert_eq!(
            MatchRulesDraft::from_rules(&rules, TICK_HZ).to_rules(TICK_HZ),
            rules
        );
        let never = MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: None,
                last_standing: true,
                no_human_left: None,
            },
            ..rules
        };
        assert_eq!(
            MatchRulesDraft::from_rules(&never, TICK_HZ).to_rules(TICK_HZ),
            never
        );
    }

    #[test]
    fn a_draft_with_nonsense_seconds_still_converts() {
        let mut draft = MatchRulesDraft::from_rules(&MatchRules::default(), TICK_HZ);
        draft.round_secs = f64::NAN;
        draft.intermission_secs = -3.0;
        draft.end_screen_secs = f64::INFINITY;
        let rules = draft.to_rules(TICK_HZ);
        assert_eq!(rules.end.time_limit, None);
        assert_eq!(rules.intermission, 0);
        assert_eq!(rules.final_intermission, u32::MAX);
    }

    #[test]
    fn changed_keys_name_the_fields_that_differ() {
        let new = SimParams {
            base_speed: 720.0,
            grind_range: f32::NAN,
            ..SimParams::DEFAULT
        };
        let mut keys = Vec::new();
        changed_keys("physics", &SimParams::DEFAULT, &new, &mut keys);
        assert_eq!(keys.len(), 2, "{keys:?}");
        let old = format!("physics.base_speed {}", SimParams::DEFAULT.base_speed);
        assert!(keys[0].starts_with(&old), "{keys:?}");
        let mut again = Vec::new();
        changed_keys("physics", &new, &new, &mut again);
        assert!(again.is_empty());
    }

    use game::player::{Human, Respawns};
    use game::round::advance_match;
    use shared::{Life, LifeGeneration, Player, Profile, Standing};

    const BREAK: u32 = 100;

    fn rules(rounds: u32, intermission: u32) -> MatchRules {
        MatchRules {
            respawn: Respawn::Never,
            end: EndRules {
                time_limit: None,
                last_standing: true,
                no_human_left: Some(2),
            },
            rounds,
            intermission,
            wind_down: 0,
            final_intermission: intermission,
            needs_human: true,
        }
    }

    fn base(rules: &MatchRules) -> MatchTuning {
        MatchTuning {
            physics: SimParams::DEFAULT,
            arena: ArenaSize::default(),
            turn_interval_secs: shared::MIN_TURN_INTERVAL_SECS,
            rules: MatchRulesDraft::from_rules(rules, TICK_HZ),
            fog: None,
            net: NetParams::DEFAULT,
        }
    }

    /// A tuned variant of the default: faster, shorter trails, a smaller arena.
    fn tuned(rules: &MatchRules) -> MatchTuning {
        MatchTuning {
            physics: SimParams {
                base_speed: 720.0,
                trail_max_length: 600.0,
                ..SimParams::DEFAULT
            },
            arena: ArenaSize {
                width: 1200.0,
                height: 800.0,
            },
            turn_interval_secs: 0.1,
            net: NetParams {
                late_window_ticks: 6,
                ..NetParams::DEFAULT
            },
            ..base(rules)
        }
    }

    struct Room {
        world: World,
        /// The players, the human first.
        riders: Vec<Entity>,
        cell: TuningCell,
    }

    fn room(rules: MatchRules) -> Room {
        let mut world = World::new();
        world.insert_resource(Respawns::ByMatch);
        world.insert_resource(MatchState::new(rules));
        world.insert_resource(game::draws::Draws::Entropy(rand::random));
        world.spawn((
            Arena,
            WallSegments(arena_walls(shared::ARENA_WIDTH, shared::ARENA_HEIGHT)),
        ));
        let source = TuningSource::cell(base(&rules));
        let cell = source.state();
        world.insert_resource(Tuning(source));
        world.init_resource::<Pending>();
        let riders = (0..3)
            .map(|i| {
                let player = (Player, Standing::default(), Profile::named(format!("r{i}")));
                let generation = (i == 0).then_some(LifeGeneration(1));
                let (player, _) = game::rider::spawn_player(&mut world, player, generation);
                if i == 0 {
                    world.entity_mut(player).insert(Human);
                }
                player
            })
            .collect();
        Room {
            world,
            riders,
            cell,
        }
    }

    impl Room {
        fn tick(&mut self, n: u32) {
            for _ in 0..n {
                self.world.run_system_cached(poll_tuning).unwrap();
                advance_match(&mut self.world);
                apply_pending(&mut self.world);
            }
        }

        /// Through the break and the countdown into round 1.
        fn start(&mut self) {
            self.tick(BREAK + 2);
            assert_eq!(self.phase(), MatchPhase::Playing);
        }

        fn phase(&self) -> MatchPhase {
            self.world.resource::<MatchState>().phase()
        }

        /// The rider of `player`.
        fn rider(&self, player: Entity) -> Entity {
            game::rider::rider_of(&self.world, player).unwrap()
        }

        /// Everybody but the human dies: the round is over this tick.
        fn end_round(&mut self) {
            for &player in &self.riders[1..] {
                let rider = self.rider(player);
                self.world.get_mut::<Life>(rider).unwrap().alive = false;
            }
            self.tick(1);
        }

        fn params(&mut self) -> (SimParams, ArenaSize, NetParams) {
            let (sim, size, net) = self
                .world
                .query_filtered::<(&SimParams, &ArenaSize, &NetParams), With<Arena>>()
                .single(&self.world)
                .unwrap();
            (*sim, *size, *net)
        }

        fn propose(&self, tuning: MatchTuning) {
            lock(&self.cell).propose(tuning);
        }
    }

    #[test]
    fn a_proposal_lands_in_the_break_before_its_countdown() {
        let rules = rules(3, BREAK);
        let mut room = room(rules);
        room.start();
        room.propose(tuned(&rules));
        room.tick(30);
        room.end_round();
        assert_eq!(room.phase(), MatchPhase::WindDown);
        assert_eq!(room.params().0, SimParams::DEFAULT, "not before the break");
        room.tick(1);
        assert_eq!(room.phase(), MatchPhase::Break);
        let want = tuned(&rules);
        assert_eq!(room.params(), (want.physics, want.arena, want.net));
        let walls = room
            .world
            .query_filtered::<&WallSegments, With<Arena>>()
            .single(&room.world)
            .unwrap()
            .0
            .clone();
        assert_eq!(walls, arena_walls(1200.0, 800.0));
        // The turn interval is the arena's.
        let interval = room
            .world
            .query_filtered::<&TurnInterval, With<Arena>>()
            .single(&room.world)
            .unwrap();
        assert_eq!(interval.0, 12);
        {
            let state = lock(&room.cell);
            assert_eq!(state.applied.physics, want.physics);
            assert!(state.pending.is_none());
        }
        // The round that follows is placed inside the new arena.
        room.tick(BREAK + 1);
        assert_eq!(room.phase(), MatchPhase::Playing);
        for &player in &room.riders {
            let head = room
                .world
                .get::<shared::Pose>(room.rider(player))
                .unwrap()
                .position;
            assert!(head.x.abs() < 600.0 && head.y.abs() < 400.0, "{head}");
        }
    }

    #[test]
    fn a_proposal_during_a_countdown_waits_for_the_next_break() {
        let rules = rules(3, BREAK);
        let mut room = room(rules);
        room.start();
        room.end_round();
        room.tick(2);
        assert_eq!(room.phase(), MatchPhase::Countdown);
        room.propose(tuned(&rules));
        room.tick(BREAK);
        assert_eq!(room.phase(), MatchPhase::Playing);
        assert_eq!(room.params().0, SimParams::DEFAULT);
        room.end_round();
        room.tick(1);
        assert_eq!(room.params().0, tuned(&rules).physics);
    }

    #[test]
    fn a_countdown_shorter_than_the_hold_leaves_a_note_and_applies_nothing() {
        let rules = rules(3, TUNING_HOLD_TICKS - 10);
        let mut room = room(rules);
        room.propose(tuned(&rules));
        room.tick(TUNING_HOLD_TICKS);
        assert_eq!(room.phase(), MatchPhase::Playing);
        room.end_round();
        room.tick(TUNING_HOLD_TICKS);
        assert_eq!(room.params().0, SimParams::DEFAULT);
        let state = lock(&room.cell);
        assert!(state.pending.is_some());
        assert_eq!(state.notes.len(), 1, "{:?}", state.notes);
        assert!(state.notes[0].contains("shorter"));
    }

    #[test]
    fn match_rules_wait_for_the_next_match_and_free_applies_nothing() {
        let rules = rules(2, BREAK);
        let mut room = room(rules);
        let mut want = tuned(&rules);
        want.rules.rounds = 4;
        // Free: nothing yet, even with a proposal waiting.
        room.propose(want.clone());
        room.world.run_system_cached(poll_tuning).unwrap();
        assert_eq!(room.params().0, SimParams::DEFAULT);
        // The break of the first match applies everything, rules too.
        room.tick(1);
        assert_eq!(room.phase(), MatchPhase::Break);
        assert_eq!(room.params().0, want.physics);
        assert_eq!(room.world.resource::<MatchState>().rules().rounds, 4);

        // A later proposal changes the rules only with the next match.
        let mut later = want.clone();
        later.rules.rounds = 1;
        later.physics.base_speed = 500.0;
        room.tick(BREAK + 1);
        room.propose(later);
        room.end_round();
        room.tick(1);
        assert_eq!(room.params().0.base_speed, 500.0);
        assert_eq!(room.world.resource::<MatchState>().rules().rounds, 4);
        assert!(lock(&room.cell).pending.is_some());
        for _ in 0..3 {
            room.tick(BREAK + 1);
            room.end_round();
            room.tick(1);
        }
        assert_eq!(room.phase(), MatchPhase::MatchOver);
        assert_eq!(room.world.resource::<MatchState>().rules().rounds, 4);
        room.tick(BREAK);
        assert_eq!(room.phase(), MatchPhase::Break);
        assert_eq!(room.world.resource::<MatchState>().rules().rounds, 1);
        assert!(lock(&room.cell).pending.is_none());
    }

    #[test]
    fn fog_turns_on_and_off_at_a_break_with_its_radii() {
        let rules = rules(3, BREAK);
        let mut room = room(rules);
        room.start();
        room.end_round();
        let fog = FogRules {
            proximity_radius: 40.0,
            glow_radius: Some(10.0),
            sparks_radius: 300.0,
            sparks_secs: 0.5,
            ..FogRules::DEFAULT
        };
        room.propose(MatchTuning {
            fog: Some(fog),
            ..base(&rules)
        });
        room.tick(1);
        assert_eq!(room.world.resource::<MatchState>().fog, Some(fog));
        assert_eq!(lock(&room.cell).applied.fog, Some(fog));
        room.tick(BREAK + 1);
        room.end_round();
        room.propose(base(&rules));
        room.tick(1);
        assert_eq!(room.world.resource::<MatchState>().fog, None);
    }

    #[test]
    fn nonsense_values_are_applied_as_given_with_a_note() {
        let rules = rules(3, BREAK);
        let mut room = room(rules);
        room.start();
        let mut nonsense = base(&rules);
        nonsense.physics.rubber_approach_per_sec = 0.0;
        nonsense.physics.spawn_clearance = 0.0;
        nonsense.arena = ArenaSize {
            width: 3000.0,
            height: 10.0,
        };
        room.propose(nonsense.clone());
        room.end_round();
        room.tick(1);
        let (sim, size, _) = room.params();
        assert_eq!(sim.rubber_approach_per_sec, 0.0);
        assert_eq!(size, nonsense.arena);
        let notes = lock(&room.cell).notes.clone();
        assert!(
            notes.iter().any(|n| n.contains("spawn_clearance")),
            "{notes:?}"
        );
        assert!(!notes.iter().any(|n| n.contains("blind")), "{notes:?}");
        // The next round still begins, with nobody placed in a 10-unit arena.
        room.tick(BREAK + 1);
        assert_eq!(room.phase(), MatchPhase::Playing);
    }

    use game::bot::{BotBrain, BotRoster};

    /// The text of the builtin roster, seated in the room, in a break.
    fn roster_room() -> Room {
        let rules = rules(3, BREAK);
        let mut room = room(rules);
        let text = bots::roster::BUILTIN_TEXT;
        lock(&room.cell).roster = text.to_owned();
        // Plain players: a bare world has no Lightyear to despawn a replicated one.
        for (slot, build) in bots::roster::builtin().unwrap().into_iter().enumerate() {
            game::rider::spawn_player(
                &mut room.world,
                (
                    Player,
                    Standing::default(),
                    Profile::named(build.name.clone()),
                    BotBrain {
                        brain: bots::Brain::new(build, slot as u64 + 1, slot, shared::TICK_HZ),
                    },
                ),
                None,
            );
        }
        room.start();
        room.end_bot_round();
        room
    }

    impl Room {
        /// Everybody but the human dies: the next tick is a break.
        fn end_bot_round(&mut self) {
            let bots: Vec<Entity> = self
                .world
                .query_filtered::<Entity, With<BotBrain>>()
                .iter(&self.world)
                .collect();
            for bot in bots {
                let rider = self.rider(bot);
                self.world.get_mut::<Life>(rider).unwrap().alive = false;
            }
            self.end_round();
            assert_eq!(self.phase(), MatchPhase::WindDown);
        }

        /// (seat, name, race_horizon) of every bot, by seat.
        fn bots(&mut self) -> Vec<(usize, String, u32)> {
            let mut bots: Vec<_> = self
                .world
                .query::<&BotBrain>()
                .iter(&self.world)
                .map(|b| {
                    (
                        b.brain.slot(),
                        b.brain.build.name.clone(),
                        b.brain.build.tuning.search.race_horizon,
                    )
                })
                .collect();
            bots.sort();
            bots
        }

        fn propose_roster(&self, text: &str) {
            lock(&self.cell).propose_roster(text.to_owned());
        }
    }

    #[test]
    fn a_changed_tuning_key_reaches_the_rebuilt_brains_at_the_break() {
        let mut room = roster_room();
        let before = room.bots();
        assert_eq!(before.len(), 6);
        let seeds: Vec<u64> = room
            .world
            .query::<&BotBrain>()
            .iter(&room.world)
            .map(|b| b.brain.seed())
            .collect();
        let text = bots::roster::BUILTIN_TEXT.replace(
            "race_horizon_secs = 3.333333333",
            "race_horizon_secs = 4.625",
        );
        room.propose_roster(&text);
        room.tick(1);
        let after = room.bots();
        assert!(after.iter().all(|b| b.2 == 555), "{after:?}");
        assert_eq!(
            after.iter().map(|b| &b.1).collect::<Vec<_>>(),
            before.iter().map(|b| &b.1).collect::<Vec<_>>(),
            "same seats"
        );
        let mut kept: Vec<u64> = room
            .world
            .query::<&BotBrain>()
            .iter(&room.world)
            .map(|b| b.brain.seed())
            .collect();
        kept.sort_unstable();
        let mut seeds = seeds;
        seeds.sort_unstable();
        assert_eq!(kept, seeds, "seeds are kept");
        let state = lock(&room.cell);
        assert_eq!(state.roster, text);
        assert!(state.pending_roster.is_none());
        drop(state);
        assert_eq!(room.world.resource::<BotRoster>().0.len(), 6);
    }

    #[test]
    fn a_roster_that_does_not_parse_leaves_the_old_one_with_a_note() {
        let mut room = roster_room();
        let before = room.bots();
        room.propose_roster(
            "[tuning.room]
need_cells = \"x\"
",
        );
        room.tick(1);
        assert_eq!(room.bots(), before);
        let state = lock(&room.cell);
        assert_eq!(state.roster, bots::roster::BUILTIN_TEXT);
        assert!(state.pending_roster.is_none(), "no retry every tick");
        assert!(
            state.notes.iter().any(|n| n.starts_with("roster: ")),
            "{:?}",
            state.notes
        );
    }

    #[test]
    fn builds_added_or_removed_seat_or_unseat_bots() {
        let mut room = roster_room();
        let text = bots::roster::BUILTIN_TEXT;
        // Drop the last build: its bot is gone.
        let fewer = &text[..text.rfind("[[build]]").unwrap()];
        room.propose_roster(fewer);
        room.tick(1);
        let bots = room.bots();
        assert_eq!(bots.len(), 5);
        assert!(bots.iter().all(|b| !b.1.contains("Escher")), "{bots:?}");
        room.tick(BREAK + 1);
        room.end_bot_round();
        // Add one back under a new name: a sixth bot, dead, due at once.
        let last = &text[text.rfind("[[build]]").unwrap()..];
        let more = format!("{fewer}{}", last.replace("Escher (Artist)", "Newcomer"));
        room.propose_roster(&more);
        room.tick(1);
        let bots = room.bots();
        assert_eq!(bots.len(), 6);
        assert_eq!(bots[5].1, "Newcomer");
    }

    #[test]
    fn the_fill_seats_the_first_builds_for_the_humans_and_only_outside_a_round() {
        use crate::bot::fill::{BotFill, fill_bots};
        let mut room = room(rules(3, BREAK));
        room.world.insert_resource(BotRoster(Vec::new()));
        room.world.insert_resource(BotFill {
            min_riders: 3,
            builds: bots::roster::builtin().unwrap(),
        });
        // One human waiting: two bots, the first builds.
        fill_bots(&mut room.world);
        let names: Vec<String> = room.bots().into_iter().map(|b| b.1).collect();
        assert_eq!(names, ["Ghost (Hard)", "Atlas (Hard)"]);
        // The human leaves mid-round: the bots ride the round out.
        room.start();
        room.world.despawn(room.riders[0]);
        fill_bots(&mut room.world);
        assert_eq!(room.bots().len(), 2);
        room.tick(10);
        assert_ne!(room.phase(), MatchPhase::Playing);
        // No human: no bot.
        fill_bots(&mut room.world);
        assert!(room.bots().is_empty());
    }
}
