use std::sync::{Arc, Mutex};

use bevy_ecs::system::RunSystemOnce;
use bevy_math::{DVec2, Vec2};
use shared::{
    MatchStatus, Pose, Profile, SimParams, TICK_HZ, TeamId, TeamInfo, Teams, Zone, ZoneBehavior,
    ZoneMeter, ZoneOwner, ZoneShape, ZoneState,
};

use super::*;
use crate::api::{
    Action, ArenaOverrides, Heading, HudBar, MatchOverrides, MatchSetup, ModeOverrides, ModeSetup,
    PhysicsOverrides, RoundOverrides,
};
use crate::testing;

/// What the test tells the controller to do on its next tick, and what the
/// controller saw.
#[derive(Debug, Default)]
struct Shared {
    next: Vec<ModeCommand>,
    spawns: Vec<SpawnRiderSpec>,
    seen: Vec<ModeView>,
    match_starts: u32,
    round_starts: u32,
    resets: u32,
}

#[derive(Debug)]
struct Mock(Arc<Mutex<Shared>>);

impl ModeController for Mock {
    fn on_match_start(&mut self) {
        self.0.lock().unwrap().match_starts += 1;
    }

    fn on_round_start(&mut self) {
        self.0.lock().unwrap().round_starts += 1;
    }

    fn on_reset(&mut self) {
        self.0.lock().unwrap().resets += 1;
    }

    fn on_tick(&mut self, api: &mut ModeApi) {
        let mut shared = self.0.lock().unwrap();
        shared.seen.push(api.view().clone());
        for command in shared.next.drain(..) {
            api.push(command);
        }
        for spec in shared.spawns.drain(..) {
            api.spawn_rider(spec);
        }
    }
}

struct Run {
    app: App,
    shared: Arc<Mutex<Shared>>,
}

const START: Vec2 = Vec2::new(0.0, 0.0);
const COUNTDOWN_SECS: f64 = 0.05;

impl Run {
    fn new() -> Self {
        let mut app = App::new();
        app.insert_resource(shared::SimulationRole::Server);
        app.insert_resource(DeathLog::default());
        app.insert_resource(Draws::Seeded(1));
        add_mode_systems(&mut app);
        app.add_systems(
            FixedUpdate,
            shared::simulate_riders.in_set(GameSet::Simulate),
        );
        let shared = Arc::new(Mutex::new(Shared::default()));
        Self { app, shared }
    }

    fn join(&mut self, order: u64, human: bool) -> Entity {
        let (player, _) = crate::rider::spawn_player(
            self.app.world_mut(),
            (
                Player,
                Standing::default(),
                Profile::named(format!("r{order}")),
                JoinOrder(order),
            ),
            human.then_some(LifeGeneration(7)),
        );
        let mut entity = self.app.world_mut().entity_mut(player);
        if human {
            entity.insert((Human, InitialSpawn));
        } else {
            entity.insert(crate::player::Seated);
        }
        player
    }

    fn begin(&mut self, setup: &ModeSetup) -> Entity {
        let mock = Box::new(Mock(self.shared.clone()));
        let setup = setup.validate(TICK_HZ).unwrap();
        begin_mode(self.app.world_mut(), setup, mock, TICK_HZ, true, None)
    }

    fn tick(&mut self) {
        self.app.world_mut().run_schedule(FixedUpdate);
    }

    fn send(&mut self, commands: Vec<ModeCommand>) {
        self.shared.lock().unwrap().next = commands;
        self.tick();
    }

    fn seen(&self) -> ModeView {
        self.shared.lock().unwrap().seen.last().unwrap().clone()
    }

    fn status(&self) -> WorldStatus {
        let entity = self.app.world().resource::<ModeState>().status;
        self.app.world().get::<WorldStatus>(entity).unwrap().clone()
    }

    fn get<C: Component + Clone>(&self) -> Option<C> {
        let entity = self.app.world().resource::<ModeState>().status;
        self.app.world().get::<C>(entity).cloned()
    }

    fn phase(&self) -> MatchPhase {
        self.app.world().resource::<MatchState>().phase()
    }

    fn until(&mut self, phase: MatchPhase) {
        for _ in 0..10_000 {
            if self.phase() == phase {
                return;
            }
            self.tick();
        }
        panic!("never reached {phase:?}");
    }

    fn press(&mut self, player: Entity, turn: Turn, brake: bool) {
        let pawn = rider_of(self.app.world(), player).unwrap();
        self.app
            .world_mut()
            .entity_mut(pawn)
            .insert(ActionState(PlayerInput {
                turn,
                brake,
                ..PlayerInput::default()
            }));
    }

    fn score(&self, player: Entity) -> Score {
        self.app.world().get::<Standing>(player).unwrap().score
    }

    /// Put `player`'s rider at `at`.
    fn teleport(&mut self, player: Entity, at: Vec2) {
        let pawn = rider_of(self.app.world(), player).unwrap();
        self.app.world_mut().get_mut::<Pose>(pawn).unwrap().position =
            DVec2::new(f64::from(at.x), f64::from(at.y));
    }
}

fn two_teams() -> Teams {
    Teams(
        (0..2)
            .map(|id| TeamInfo {
                id: TeamId(id),
                name: format!("team{id}"),
                ..TeamInfo::default()
            })
            .collect(),
    )
}

fn match_setup(config: MatchSetup) -> ModeSetup {
    ModeSetup {
        name: "match".into(),
        match_config: Some(MatchSetup {
            intermission_secs: COUNTDOWN_SECS,
            end_screen_secs: COUNTDOWN_SECS,
            ..config
        }),
        ..ModeSetup::default()
    }
}

fn circle(center: Vec2, owner: ZoneOwner) -> Zone {
    Zone {
        shape: ZoneShape::Circle {
            center,
            radius: 20.0,
        },
        owner,
    }
}

#[test]
fn a_mode_leaves_the_world_as_before_it_began() {
    let mut with_match = match_setup(MatchSetup::default());
    with_match.zones = vec![ZoneSpec::new(
        circle(START, ZoneOwner::Neutral),
        ZoneBehavior::Trigger,
    )];
    let mut freeform = with_match.clone();
    freeform.match_config = None;
    for setup in [freeform, with_match] {
        let mut run = Run::new();
        run.join(0, true);
        {
            let mut commands = run.app.world_mut().commands();
            crate::arena::spawn_arena(
                &mut commands,
                ArenaSize::default(),
                SimParams::DEFAULT,
                NetParams::DEFAULT,
                Default::default(),
            );
        }
        run.app.world_mut().flush();
        for _ in 0..2 {
            run.tick();
        }
        let resources = testing::resource_names(run.app.world());
        let entities = testing::entity_set(run.app.world_mut());

        let status = run.begin(&setup);
        if setup.match_config.is_none() {
            let mut bot = SpawnRiderSpec::new(
                "rival",
                SpawnKind::Scripted {
                    script: BTreeMap::new(),
                },
            );
            bot.at = Some((Vec2::new(0.0, 300.0), Heading::PosX));
            run.shared.lock().unwrap().spawns.push(bot);
        }
        for _ in 0..20 {
            run.tick();
        }
        end_mode(run.app.world_mut());
        for _ in 0..2 {
            run.tick();
        }

        testing::assert_same_resources(&resources, &testing::resource_names(run.app.world()));
        // Only the status entity is new, and it is the runner's to despawn.
        let left: Vec<Entity> = testing::entity_set(run.app.world_mut())
            .difference(&entities)
            .copied()
            .collect();
        assert_eq!(left, [status]);
        assert!(run.app.world().get::<WorldStatus>(status).is_none());
    }
}

#[test]
fn a_freeform_mode_pauses_gates_walls_reads_every_human_and_finishes() {
    let mut run = Run::new();
    let human = run.join(0, true);
    let other = run.join(1, true);
    let status = run.begin(&ModeSetup::default());
    assert!(run.get::<MatchStatus>().is_none());

    let mut spec = SpawnRiderSpec::new("you", SpawnKind::Human { target: None });
    spec.at = Some((START, Heading::PosX));
    run.shared.lock().unwrap().spawns.push(spec);
    run.send(vec![ModeCommand::SetPaused(true)]);
    assert!(run.status().paused);
    assert!(run.status().frozen(0));

    // A held brake is one press, and each human's is its own.
    run.press(human, Turn::None, true);
    run.tick();
    let view = run.seen();
    assert_eq!(view.inputs.len(), 2);
    assert!(view.player_input().unwrap().brake_pressed);
    run.press(other, Turn::None, true);
    run.tick();
    let view = run.seen();
    assert!(!view.player_input().unwrap().brake_pressed);
    assert_eq!(view.inputs.values().filter(|i| i.brake_pressed).count(), 1);
    assert_eq!(view.player().unwrap().position, START);

    // The turn that ends the pause is ridden, one tick late.
    run.press(human, Turn::LeftFor(8), false);
    run.send(vec![ModeCommand::SetPaused(false)]);
    assert!(!run.status().paused);
    run.press(human, Turn::None, false);
    run.tick();
    run.tick();
    assert_eq!(run.seen().player().unwrap().heading, Vec2::Y);

    let wall = [-500.0, -200.0, 500.0, -200.0];
    let walls = |world: &mut World| {
        world
            .query::<&WallSegments>()
            .single(world)
            .unwrap()
            .0
            .clone()
    };
    run.send(vec![ModeCommand::SetWalls(vec![wall])]);
    assert_ne!(walls(run.app.world_mut()).last(), Some(&wall));
    run.send(vec![
        ModeCommand::RetireAll,
        ModeCommand::SetWalls(vec![wall]),
    ]);
    assert_eq!(walls(run.app.world_mut()).last(), Some(&wall));

    let hud = ModeHud {
        objective: Some("done".into()),
        ..ModeHud::default()
    };
    run.send(vec![
        ModeCommand::SetHud(Box::new(hud.clone())),
        ModeCommand::Finish,
    ]);
    let asked = run.shared.lock().unwrap().seen.len();
    run.tick();
    assert_eq!(run.shared.lock().unwrap().seen.len(), asked);
    assert!(run.status().finished);
    assert_eq!(run.app.world().get::<ModeHud>(status), Some(&hud));
}

#[test]
fn a_freeform_mode_shows_sounds_sees_deaths_and_rides_its_scripts() {
    let mut run = Run::new();
    run.join(0, true);
    run.begin(&ModeSetup::default());
    let mut human = SpawnRiderSpec::new("you", SpawnKind::Human { target: None });
    human.at = Some((START, Heading::PosX));
    let mut rival = SpawnRiderSpec::new(
        "rival",
        SpawnKind::Scripted {
            script: BTreeMap::from([(2, Action::Left)]),
        },
    );
    rival.at = Some((Vec2::new(0.0, 300.0), Heading::PosX));
    rival.trail = vec![Vec2::new(-200.0, 300.0)];
    run.shared.lock().unwrap().spawns.extend([human, rival]);
    let physics = SimParams {
        base_speed: SimParams::DEFAULT.base_speed * 2.0,
        ..SimParams::DEFAULT
    };
    run.send(vec![
        ModeCommand::SetPhysics(Box::new(physics)),
        ModeCommand::SetHud(Box::new(ModeHud {
            bars: vec![HudBar {
                label: "x".into(),
                fraction: 7.0,
            }],
            ..ModeHud::default()
        })),
        ModeCommand::PlayCue(ModeCue::Pass),
    ]);
    let cues = run
        .app
        .world_mut()
        .run_system_once(|mut cues: MessageReader<ModeCue>| {
            cues.read().copied().collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(cues, [ModeCue::Pass]);
    assert_eq!(run.get::<ModeHud>().unwrap().bars[0].fraction, 1.0);

    // The player crashes into the arena's edge.
    let death = (0..100_000)
        .find_map(|_| {
            run.tick();
            run.seen()
                .deaths
                .iter()
                .find(|d| d.victim == RiderHandle::PLAYER)
                .cloned()
        })
        .unwrap();
    assert!(death.is_wall && death.killer.is_none() && !death.is_self);
    let view = run.seen();
    assert_eq!(view.physics, physics);
    assert_eq!(view.player().unwrap().deaths, 1);
    assert_eq!(view.rider_by_name("rival").unwrap().heading, Vec2::Y);
}

#[test]
fn a_freeform_mode_clears_its_riders_when_the_humans_leave() {
    let mut run = Run::new();
    let human = run.join(0, true);
    run.begin(&ModeSetup::default());
    let rival = SpawnRiderSpec::new(
        "rival",
        SpawnKind::Scripted {
            script: BTreeMap::new(),
        },
    );
    run.shared.lock().unwrap().spawns.push(rival);
    run.tick();
    run.tick();
    assert!(run.seen().rider_by_name("rival").is_some());
    run.app.world_mut().despawn(human);
    run.tick();
    let view = run.seen();
    assert!(view.no_humans && view.riders.is_empty());
}

#[test]
fn a_script_places_any_human_and_the_first_one_left_by_default() {
    let mut run = Run::new();
    let first = run.join(0, true);
    run.join(1, true);
    run.begin(&ModeSetup::default());
    run.tick();
    let handles: Vec<RiderHandle> = run.seen().riders.iter().map(|r| r.handle).collect();
    let [one, two] = handles[..] else {
        panic!("two humans: {handles:?}");
    };
    let place = |target, y| {
        let mut spec = SpawnRiderSpec::new("you", SpawnKind::Human { target });
        spec.at = Some((Vec2::new(0.0, y), Heading::PosX));
        spec
    };
    let alive = |run: &Run, handle| run.seen().rider(handle).is_some_and(|r| r.alive);
    run.shared.lock().unwrap().spawns = vec![place(Some(one), 0.0), place(Some(two), 200.0)];
    run.tick();
    run.tick();
    assert!(alive(&run, one) && alive(&run, two));

    run.send(vec![ModeCommand::RetireRider(two)]);
    run.app.world_mut().despawn(first);
    run.shared.lock().unwrap().spawns = vec![place(None, 0.0)];
    run.tick();
    run.tick();
    assert!(alive(&run, two));
}

#[test]
fn a_freeform_mode_starts_over_once_its_players_left_it_finished_or_online() {
    for (is_local, finish, resets) in [(true, false, 0), (true, true, 1), (false, false, 1)] {
        let mut run = Run::new();
        let human = run.join(0, true);
        let mock = Box::new(Mock(run.shared.clone()));
        let setup = ModeSetup::default().validate(TICK_HZ).unwrap();
        begin_mode(run.app.world_mut(), setup, mock, TICK_HZ, is_local, None);
        run.tick();
        if finish {
            run.send(vec![ModeCommand::Finish]);
        }
        run.app.world_mut().despawn(human);
        run.tick();
        assert_eq!(run.shared.lock().unwrap().resets, resets);
        assert!(!run.status().finished);
        let asked = run.shared.lock().unwrap().seen.len();
        run.join(1, true);
        run.tick();
        assert_eq!(run.shared.lock().unwrap().seen.len(), asked + 1);
    }
}

#[test]
fn the_turn_that_ends_a_pause_is_ridden_through_the_turn_cooldown() {
    let mut run = Run::new();
    let human = run.join(0, true);
    let mut setup = ModeSetup::default();
    setup.arena.turn_interval_secs = 0.5;
    run.begin(&setup);
    let mut spec = SpawnRiderSpec::new("you", SpawnKind::Human { target: None });
    spec.at = Some((START, Heading::PosX));
    run.shared.lock().unwrap().spawns.push(spec);
    run.tick();
    run.press(human, Turn::LeftFor(8), false);
    run.tick();
    run.press(human, Turn::None, false);
    run.tick();
    assert_eq!(run.seen().player().unwrap().heading, Vec2::Y);
    run.send(vec![ModeCommand::SetPaused(true)]);
    run.press(human, Turn::LeftFor(8), false);
    run.send(vec![ModeCommand::SetPaused(false)]);
    run.press(human, Turn::None, false);
    run.tick();
    run.tick();
    assert_eq!(run.seen().player().unwrap().heading, Vec2::NEG_X);
}

#[test]
fn an_online_mode_cannot_flood_its_clients_with_announcements() {
    let mut run = Run::new();
    run.join(0, true);
    let mock = Box::new(Mock(run.shared.clone()));
    let setup = ModeSetup::default().validate(TICK_HZ).unwrap();
    begin_mode(run.app.world_mut(), setup, mock, TICK_HZ, false, None);
    let announce = ModeCommand::Announce {
        text: "spam".into(),
        color: 0,
    };
    run.send(vec![announce; ANNOUNCE_RATE.1 as usize + 10]);
    let shown = run.get::<Announcement>().unwrap();
    assert_eq!(u64::from(shown.seq), ANNOUNCE_RATE.1);
}

#[test]
fn a_headless_freeform_mode_ticks_with_nobody() {
    let mut run = Run::new();
    run.begin(&ModeSetup::default());
    run.tick();
    assert!(run.shared.lock().unwrap().seen.is_empty());
    run.app
        .world_mut()
        .resource_mut::<ModeState>()
        .run_headless();
    run.tick();
    assert!(run.seen().no_humans);
}

#[test]
fn a_match_counts_down_and_tells_the_mode() {
    let mut run = Run::new();
    run.join(0, true);
    run.join(1, false);
    run.begin(&match_setup(MatchSetup {
        rounds: 2,
        ..MatchSetup::default()
    }));
    run.app.insert_resource(round::SessionTick(100));
    run.until(MatchPhase::Countdown);
    run.tick();
    let status = run.status();
    let shown = run.get::<MatchStatus>().unwrap();
    assert!(status.paused && status.unfreeze_tick.is_some());
    assert_eq!(status.unfreeze_tick, shown.unfreeze_tick);
    assert_eq!(status.mode_name, shown.mode_name);
    {
        let seen = run.shared.lock().unwrap();
        assert_eq!((seen.match_starts, seen.round_starts), (1, 1));
        assert!(seen.seen.is_empty(), "no tick before Playing");
    }
    run.until(MatchPhase::Playing);
    run.tick();
    assert!(!run.status().paused);
    assert_eq!(run.seen().match_view.unwrap().round, 1);

    run.send(vec![ModeCommand::EndRound {
        winner: None,
        reason: None,
        end_match: false,
    }]);
    run.until(MatchPhase::Countdown);
    run.tick();
    let seen = run.shared.lock().unwrap();
    assert_eq!((seen.match_starts, seen.round_starts), (1, 2));
}

#[test]
fn a_match_scores_refuses_what_is_its_own_and_draws_on_two_winners() {
    let mut run = Run::new();
    let a = run.join(0, true);
    let b = run.join(1, false);
    run.begin(&match_setup(MatchSetup {
        rounds: 3,
        teams: two_teams(),
        awards_points: true,
        ..MatchSetup::default()
    }));
    run.until(MatchPhase::Playing);
    run.tick();
    let view = run.seen();
    let [first, second] = [view.riders[0].handle, view.riders[1].handle];
    let mine = view.player().unwrap().clone();
    let team = mine.team.unwrap();

    run.send(vec![
        ModeCommand::AddScore {
            handle: mine.handle,
            delta: 3,
        },
        ModeCommand::AddTeamScore { team, delta: 2 },
        ModeCommand::SetPaused(true),
        ModeCommand::SpawnRider {
            handle: RiderHandle(99),
            spec: SpawnRiderSpec::new("x", SpawnKind::Human { target: None }),
        },
        ModeCommand::RetireAll,
        ModeCommand::Finish,
        ModeCommand::SetPhysics(Box::new(SimParams {
            base_speed: SimParams::DEFAULT.base_speed * 2.0,
            ..SimParams::DEFAULT
        })),
    ]);
    let physics = *run
        .app
        .world_mut()
        .query::<&SimParams>()
        .single(run.app.world())
        .unwrap();
    assert_eq!(physics, SimParams::DEFAULT);
    assert_eq!(run.score(a).points, 3);
    let teams = run.app.world().resource::<MatchState>().teams().clone();
    assert_eq!(teams.0[usize::from(team)].score.points, 5);
    run.tick();
    assert_eq!(run.phase(), MatchPhase::Playing);
    assert!(!run.status().paused && !run.status().finished);
    assert_eq!(run.seen().riders.iter().filter(|r| r.alive).count(), 2);

    let end = |winner| ModeCommand::EndRound {
        winner: Some(RoundWinner::Rider(winner)),
        reason: None,
        end_match: false,
    };
    run.send(vec![end(first), end(second)]);
    let matched = run.app.world().resource::<MatchState>();
    assert_eq!(matched.winner(), None);
    assert_eq!(run.score(a).wins + run.score(b).wins, 0);
}

#[test]
fn a_score_target_ends_the_match() {
    let mut run = Run::new();
    run.join(0, true);
    run.join(1, false);
    run.begin(&match_setup(MatchSetup {
        rounds: 5,
        score_target: Some(10),
        awards_points: true,
        ..MatchSetup::default()
    }));
    run.until(MatchPhase::Playing);
    run.tick();
    let mine = run.seen().player().unwrap().clone();
    run.send(vec![ModeCommand::AddScore {
        handle: mine.handle,
        delta: 10,
    }]);
    run.tick();
    let matched = run.app.world().resource::<MatchState>();
    assert_eq!(matched.winner(), Some(mine.name.as_str()));
    run.until(MatchPhase::MatchOver);
    assert_eq!(run.app.world().resource::<MatchState>().round(), 1);
}

#[test]
fn zone_events_reach_the_mode_and_roles_land_on_the_zones() {
    let ring = Vec2::new(600.0, 600.0);
    let base = Vec2::new(-600.0, -600.0);
    let mut setup = match_setup(MatchSetup {
        rounds: 2,
        teams: two_teams(),
        ..MatchSetup::default()
    });
    let mut edge = ZoneSpec::new(circle(ring, ZoneOwner::Neutral), ZoneBehavior::Trigger);
    edge.role.lethal_edge = true;
    edge.role.destination = true;
    let conquest = ZoneBehavior::Conquest {
        attack_rate: 1000.0,
        defend_rate: 0.0,
        idle_regen_rate: 0.0,
        max_rate: None,
        shrink_with_progress: false,
        min_radius: 0.0,
    };
    // A base for each team: the seed deals the teams.
    let bases = [base, Vec2::new(600.0, -600.0)];
    setup.zones = vec![edge];
    setup.zones.extend((0..2).map(|team| {
        let owner = ZoneOwner::Team(TeamId(team));
        ZoneSpec::new(circle(bases[usize::from(team)], owner), conquest)
    }));
    let mut run = Run::new();
    let a = run.join(0, true);
    run.join(1, false);
    run.begin(&setup);
    run.until(MatchPhase::Playing);

    let world = run.app.world_mut();
    let mut roles: Vec<ZoneRole> = world.query::<&ZoneRole>().iter(world).copied().collect();
    roles.sort_by_key(|role| role.index);
    let flags: Vec<_> = roles
        .iter()
        .map(|r| (r.index, r.lethal_edge, r.destination, r.base))
        .collect();
    assert_eq!(
        flags,
        [
            (0, true, true, false),
            (1, false, false, true),
            (2, false, false, true)
        ]
    );

    let kinds = |run: &Run| -> Vec<(u32, ZoneEventKind)> {
        let view = run.seen();
        view.zone_events
            .iter()
            .map(|e| (e.zone.0, e.kind))
            .collect()
    };
    run.tick();
    let team = run.seen().player().unwrap().team;
    let enemy = 1 - team.unwrap();
    run.teleport(a, ring);
    run.tick();
    assert_eq!(kinds(&run), [(0, ZoneEventKind::Entered)]);
    run.teleport(a, START);
    run.tick();
    assert_eq!(kinds(&run), [(0, ZoneEventKind::Exited)]);
    run.teleport(a, bases[usize::from(enemy)]);
    run.tick();
    let view = run.seen();
    let taken = view
        .zone_events
        .iter()
        .find(|e| e.kind == ZoneEventKind::Conquered)
        .unwrap();
    assert_eq!(
        (taken.zone.0, taken.team, taken.rider),
        (u32::from(enemy) + 1, team, None)
    );
    let world = run.app.world_mut();
    assert!(
        world
            .query::<&ZoneMeter>()
            .iter(world)
            .any(|meter| meter.state == ZoneState::Collapsed)
    );
}

#[test]
fn overrides_change_only_what_they_set() {
    let mut setup = match_setup(MatchSetup {
        rounds: 5,
        ..MatchSetup::default()
    });
    setup.arena.size = ArenaSize {
        width: 1200.0,
        height: 1200.0,
    };
    setup.arena.physics.base_speed = 200.0;
    let before = setup.clone();
    setup.apply_overrides(&ModeOverrides::default());
    assert_eq!(setup, before);

    setup.apply_overrides(&ModeOverrides {
        match_overrides: Some(MatchOverrides {
            rounds: Some(10),
            ..MatchOverrides::default()
        }),
        physics_overrides: Some(PhysicsOverrides {
            base_speed: Some(300.0),
            ..PhysicsOverrides::default()
        }),
        round_overrides: Some(RoundOverrides::default()),
        arena_overrides: Some(ArenaOverrides::default()),
        bots_overrides: None,
    });
    let mut expected = before;
    expected.match_config.as_mut().unwrap().rounds = 10;
    expected.arena.physics.base_speed = 300.0;
    assert_eq!(setup, expected);
}

#[test]
fn a_setup_no_session_could_run_is_refused() {
    let refused = |config: MatchSetup| match_setup(config).validate(TICK_HZ).is_err();
    assert!(!refused(MatchSetup::default()));
    assert!(refused(MatchSetup {
        rounds: 0,
        ..MatchSetup::default()
    }));
    assert!(refused(MatchSetup {
        last_standing: true,
        respawn_anytime: true,
        ..MatchSetup::default()
    }));
    assert!(refused(MatchSetup {
        teams: Teams(vec![TeamInfo::default()]),
        ..MatchSetup::default()
    }));
    for secs in [0.0, -1.0, 1.5, f64::NAN] {
        let mut setup = ModeSetup::default();
        setup.arena.turn_interval_secs = secs;
        assert!(setup.validate(TICK_HZ).is_err(), "{secs}");
    }
}
