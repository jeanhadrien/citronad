//! Headless client for network tests: the production network, connection,
//! input and prediction systems (`citronad_client_session`), with scripted
//! `KeyboardInput` events instead of a window.

use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyCode, KeyboardInput, NativeKey};
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use cc::play::{FirstPerson, LocalSoldier, MenuState, ShotSeen};
use citronad_client_core as cc;
use citronad_client_session as tc;
use glam::Vec2;
use lightyear::prelude::input::native::InputMarker;
use lightyear::prelude::*;
use shared::protocol::{
    ChatChannel, ChatSend, FireShot, ShotChannel, ShotFired, TurnBatch, TurnChannel,
};
use shared::{
    ActionState, Arena, ArenaSize, Life, NetParams, PawnOf, Player, PlayerId, PlayerInput, Pose,
    Profile, Rider, SimParams, Turn,
};
use tc::connection::{ConnectionPhase, Session};
use tc::input::{PendingInput, TurnAckState};

use crate::{Impairment, install_conditioner};

/// Default bindings: both of these are bound by `KeyBindings::default()`.
pub const LEFT: KeyCode = KeyCode::ArrowLeft;
pub const RIGHT: KeyCode = KeyCode::ArrowRight;

/// The predicted rider at the end of one fixed tick (last execution wins, so
/// after a rollback this is the replayed value).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClientTick {
    pub position: glam::DVec2,
    pub direction: Vec2,
    pub executed: PlayerInput,
}

/// Prediction history of the local rider.
#[derive(Resource, Default)]
pub struct ClientTrace {
    pub history: BTreeMap<u32, ClientTick>,
    /// Input of each tick the first time it ran outside a rollback: the turns
    /// the player actually "pressed" on the predicted timeline.
    pub first_input: BTreeMap<u32, PlayerInput>,
    /// Ticks re-simulated by rollbacks, and those whose input differed from
    /// the original run (must stay empty).
    pub replayed_ticks: u32,
    pub replay_input_mismatches: Vec<u32>,
    /// Non-rollback executions of a tick that already ran (timeline jumps).
    pub reexecuted_ticks: Vec<u32>,
    /// Tick deltas of the timeline resyncs Lightyear applied.
    pub resyncs: Vec<i32>,
    /// Wall-clock time when each non-rollback turn ran on the local timeline.
    pub turn_times: Vec<(u32, Instant)>,
}

impl ClientTrace {
    /// Renumber everything recorded so far by `delta` ticks, as Lightyear does
    /// to its own prediction and input histories on a timeline resync.
    fn shift_ticks(&mut self, delta: i32) {
        fn shifted<T>(map: &mut BTreeMap<u32, T>, delta: i32) {
            *map = std::mem::take(map)
                .into_iter()
                .map(|(tick, value)| (tick.saturating_add_signed(delta), value))
                .collect();
        }
        shifted(&mut self.history, delta);
        shifted(&mut self.first_input, delta);
        for (tick, _) in &mut self.turn_times {
            *tick = tick.saturating_add_signed(delta);
        }
        self.resyncs.push(delta);
    }
}

/// The room values the client's sim read, each distinct set once, in order of
/// first use: a value the server never had (the `#[require]` default before
/// replication wrote the real one) would show up here.
#[derive(Resource, Default)]
pub struct ArenaSeen(pub Vec<(SimParams, ArenaSize, NetParams)>);

fn record_arena_values(
    arena: Query<(&SimParams, &ArenaSize, &NetParams), With<Arena>>,
    mut seen: ResMut<ArenaSeen>,
) {
    let Ok((sim, size, net)) = arena.single() else {
        return;
    };
    let values = (*sim, *size, *net);
    if seen.0.last() != Some(&values) {
        seen.0.push(values);
    }
}

/// A scripted physical press: injected once the client timeline reaches `tick`.
#[derive(Clone, Copy, Debug)]
struct ScriptedPress {
    tick: u32,
    key: KeyCode,
}

/// The mode sounds this client was asked to play.
#[derive(Resource, Default)]
pub struct CuesSeen(pub Vec<shared::ModeCue>);

fn record_cues(mut cues: MessageReader<shared::ModeCue>, mut seen: ResMut<CuesSeen>) {
    seen.0.extend(cues.read());
}

pub struct TestClient {
    pub app: App,
    script: VecDeque<ScriptedPress>,
    /// Client tick at each injection.
    pub injected_at: Vec<u32>,
    frames: u64,
}

impl TestClient {
    pub fn new(impairment: Impairment) -> Self {
        Self::build(None, impairment)
    }

    /// A client running at `hz` ticks per second (its hello says so).
    pub fn at_rate(hz: f64, impairment: Impairment) -> Self {
        Self::build(Some(hz), impairment)
    }

    fn build(hz: Option<f64>, impairment: Impairment) -> Self {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        if let Some(hz) = hz {
            app.insert_resource(shared::TickRate::new(hz).expect("a tick rate"));
        }
        app.add_plugins(bevy::state::app::StatesPlugin);
        app.add_plugins(bevy::input::InputPlugin);
        tc::add_network(&mut app);
        app.init_resource::<Session>();
        app.init_resource::<MenuState>();
        app.init_resource::<cc::settings::KeyBindings>();
        app.init_resource::<cc::settings::RebindState>();
        // The real client's lifecycle wiring, minus the menu's screens (it
        // still closes over a game and opens when it leaves).
        tc::connection::add_lifecycle_systems(&mut app);
        cc::play::add_menu_follow(&mut app);
        app.add_systems(
            PreUpdate,
            tc::chat::chat_controls
                .after(tc::connection::monitor_connection)
                .before(tc::input::buffer_keyboard_input),
        );
        tc::add_input_and_prediction(&mut app);
        app.init_resource::<ClientTrace>();
        app.init_resource::<ArenaSeen>();
        app.init_resource::<ShotsSeen>();
        app.init_resource::<CuesSeen>();
        app.add_systems(Update, record_cues);
        app.add_systems(Update, record_shots);
        // After the sim, before Lightyear puts the newest delayed input back.
        app.add_systems(
            FixedPostUpdate,
            record_client_tick
                .before(lightyear::prelude::client::input::InputSystems::RestoreInputs),
        );
        // First in the tick, where the sim reads them.
        app.add_systems(FixedFirst, record_arena_values);
        app.add_observer(follow_timeline_resync);
        install_conditioner(&mut app, impairment);
        app.finish();
        app.cleanup();
        Self {
            app,
            script: VecDeque::new(),
            injected_at: Vec::new(),
            frames: 0,
        }
    }

    /// Like [`TestClient::new`], plus the client-side network simulation the
    /// real client enables with `CITRONAD_SIM_LATENCY_MS` (on top of `impairment`).
    pub fn with_sim(impairment: Impairment, sim: tc::sim::NetSim) -> Self {
        let mut client = Self::new(impairment);
        sim.install(&mut client.app);
        client
    }

    /// Start the production connect flow towards `127.0.0.1:port` as "Player".
    pub fn connect(&mut self, port: u16) {
        self.connect_as(port, "Player");
    }

    /// Start the production connect flow, asking for `name`.
    pub fn connect_as(&mut self, port: u16, name: &'static str) {
        self.connect_to(std::net::SocketAddr::from(([127, 0, 0, 1], port)), name);
    }

    /// [`TestClient::connect_as`] towards a server anywhere.
    pub fn connect_to(&mut self, address: std::net::SocketAddr, name: &'static str) {
        self.app
            .world_mut()
            .run_system_once(
                move |mut session: ResMut<Session>,
                      time: Res<Time<Real>>,
                      mut commands: Commands| {
                    session.connect(address, name, time.elapsed_secs_f64(), &mut commands);
                },
            )
            .expect("connect system runs");
    }

    /// Like [`TestClient::connect_as`], but over WebTransport to
    /// `127.0.0.1:web_port`, trusting the server certificate with `cert_hash`
    /// (lowercase hex SHA-256, no colons: what a browser would be given).
    pub fn connect_web_as(&mut self, web_port: u16, cert_hash: &str, name: &'static str) {
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], web_port));
        let certificate_digest = cert_hash.to_owned();
        self.app
            .world_mut()
            .run_system_once(
                move |mut session: ResMut<Session>,
                      time: Res<Time<Real>>,
                      mut commands: Commands| {
                    // `RawClient` becomes `Connected` when `Linked` is added and
                    // reads `LocalAddr` at that moment; the WebTransport link
                    // only learns its address afterwards, so seed a placeholder.
                    let io = (
                        client::WebTransportClientIo {
                            certificate_digest: certificate_digest.clone(),
                            target: None,
                        },
                        Link::default().with_mtu(LinkMtu::new(shared::protocol::WEB_MTU)),
                        LocalAddr(std::net::SocketAddr::from(([0, 0, 0, 0], 0))),
                        PeerAddr(address),
                    );
                    session.connect_with(address, io, name, time.elapsed_secs_f64(), &mut commands);
                },
            )
            .expect("connect system runs");
    }

    pub fn session(&self) -> &Session {
        self.app.world().resource::<Session>()
    }

    /// Protocol version the next hello will advertise (fake a stale build).
    pub fn set_protocol(&mut self, protocol: u32) {
        self.app.world_mut().resource_mut::<Session>().protocol = protocol;
    }

    /// Names of every rider this client knows (its own and replicated others).
    pub fn rider_names(&mut self) -> Vec<String> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&Profile, With<Player>>();
        let mut names: Vec<String> = query.iter(world).map(|p| p.name.clone()).collect();
        names.sort();
        names
    }

    /// Measured round-trip time of the client link, as Lightyear estimates it.
    pub fn link_rtt(&mut self) -> std::time::Duration {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&Link, With<Client>>();
        query
            .iter(world)
            .next()
            .map_or(std::time::Duration::ZERO, |link| link.stats.rtt)
    }

    /// Start the production disconnect flow.
    pub fn disconnect(&mut self) {
        self.app
            .world_mut()
            .resource_mut::<Session>()
            .disconnect("test disconnect");
    }

    pub fn phase(&self) -> ConnectionPhase {
        self.app.world().resource::<Session>().phase()
    }

    pub fn is_playing(&self) -> bool {
        self.phase() == ConnectionPhase::Playing
    }

    /// The client's current simulation tick (the prediction timeline).
    pub fn tick(&self) -> u32 {
        self.app.world().resource::<LocalTimeline>().tick().0
    }

    /// Number of render frames (`update` calls) this client has executed.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Input delay in ticks currently chosen by Lightyear's timeline sync.
    pub fn input_delay(&self) -> u16 {
        self.app
            .world()
            .get_resource::<LocalTimelineSync>()
            .map_or(0, LocalTimelineSync::input_delay)
    }

    pub fn trace(&self) -> &ClientTrace {
        self.app.world().resource::<ClientTrace>()
    }

    /// Turn commands the client has sent so far.
    pub fn turns_sent(&self) -> u64 {
        self.app.world().resource::<tc::input::TurnSeq>().0
    }

    /// Turn commands still being repeated because the server has not reported
    /// them decided.
    pub fn turns_unacked(&self) -> usize {
        self.app.world().resource::<tc::input::TurnOutbox>().len()
    }

    /// Stamps of the commands still being repeated, oldest first.
    pub fn outbox_stamps(&self) -> Vec<u32> {
        self.app
            .world()
            .resource::<tc::input::TurnOutbox>()
            .stamps()
            .collect()
    }

    /// Cheat: put a hand-made batch on the wire next to the real ones (what
    /// a modified client flooding the server would do).
    pub fn send_raw_turn_batch(&mut self, batch: TurnBatch) {
        let world = self.app.world_mut();
        let mut senders = world.query_filtered::<&mut MessageSender<TurnBatch>, With<Client>>();
        for mut sender in senders.iter_mut(world) {
            sender.send::<TurnChannel>(batch.clone());
        }
    }

    pub fn pending_presses(&self) -> usize {
        self.app.world().resource::<PendingInput>().0.len()
    }

    pub fn last_ack(&self) -> &TurnAckState {
        self.app.world().resource::<TurnAckState>()
    }

    pub fn rollbacks(&self) -> u32 {
        self.app
            .world()
            .get_resource::<PredictionMetrics>()
            .map_or(0, |m| m.rollbacks)
    }

    /// How this client classifies each rider it knows, sorted by name.
    pub fn rider_roles(&mut self) -> Vec<RiderRole> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<(
            &PawnOf,
            Has<Predicted>,
            Has<Controlled>,
            Has<Interpolated>,
        ), With<Rider>>();
        let mut roles: Vec<RiderRole> = query
            .iter(world)
            .map(|(of, predicted, controlled, interpolated)| RiderRole {
                name: world
                    .get::<Profile>(of.0)
                    .map(|profile| profile.name.clone())
                    .unwrap_or_default(),
                predicted,
                controlled,
                interpolated,
            })
            .collect();
        roles.sort_by(|a, b| a.name.cmp(&b.name));
        roles
    }

    /// Replicated id of the local rider's player, once both exist.
    pub fn player_id(&mut self) -> Option<String> {
        let world = self.app.world_mut();
        let mut query =
            world.query_filtered::<&PawnOf, (With<Rider>, With<Predicted>, With<Controlled>)>();
        let player = query.iter(world).next()?.0;
        world.get::<PlayerId>(player).map(|id| id.0.clone())
    }

    /// Every rider this client knows, with its player's id.
    fn rider_ids(&mut self) -> Vec<(Entity, String)> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<(Entity, &PawnOf), With<Rider>>();
        query
            .iter(world)
            .filter_map(|(rider, of)| Some((rider, world.get::<PlayerId>(of.0)?.0.clone())))
            .collect()
    }

    /// This client's current `Trail` corners for the rider `player_id`: the
    /// predicted value for its own rider, the interpolated one for others.
    pub fn trail_of(&mut self, player_id: &str) -> Option<shared::Trail> {
        let rider = self.rider_entity(player_id)?;
        self.app.world().get::<shared::Trail>(rider).cloned()
    }

    /// Riders whose `Trail` diffs reached this client but wait in Lightyear's
    /// `HistoryDiffReceiver` for a base they cannot find. Empty on a settled link.
    pub fn stuck_trail_diffs(&mut self) -> Vec<String> {
        let riders = self.rider_ids();
        let world = self.app.world();
        let Some(storage) = world.get_resource::<bevy_replicon::prelude::ReplicationStorage>()
        else {
            return Vec::new();
        };
        riders
            .into_iter()
            .filter(|(rider, _)| {
                storage
                    .get::<HistoryDiffReceiver<shared::Trail>>(*rider)
                    .is_some_and(HistoryDiffReceiver::has_pending_diffs)
            })
            .map(|(_, id)| id)
            .collect()
    }

    /// The last server tick Lightyear's rollback check consumed, if any.
    pub fn rollback_watermark(&self) -> Option<u32> {
        self.app
            .world()
            .resource::<StateRollbackMetadata>()
            .last_processed_confirmed_tick()
            .map(|tick| tick.0)
    }

    /// This client's entity for the rider `player_id`.
    pub fn rider_entity(&mut self, player_id: &str) -> Option<Entity> {
        self.rider_ids()
            .into_iter()
            .find(|(_, id)| id == player_id)
            .map(|(rider, _)| rider)
    }

    /// How many ticks the newest confirmed pose of the opponent `player_id` is
    /// ahead of the interpolation timeline. Positive: there is a snapshot to
    /// slide towards; otherwise the drawn rider holds still.
    pub fn snapshot_lead(&mut self, player_id: &str) -> Option<f32> {
        let rider = self.rider_entity(player_id)?;
        let world = self.app.world();
        let history = world.get::<ConfirmedHistory<Pose>>(rider)?;
        let newest = history.get_nth_tick(history.len().checked_sub(1)?)?;
        let timeline = world.resource::<InterpolationTimeline>();
        Some((newest - timeline.tick()) as f32 - timeline.overstep().to_f32())
    }

    /// Opponent `player_id`'s rendered trail polyline on this frame, computed
    /// with the renderer's own [`shared::interpolated_points`] rule.
    pub fn interpolated_points(&mut self, player_id: &str) -> Option<Vec<Vec2>> {
        let rider = self.rider_entity(player_id)?;
        let cap = {
            let world = self.app.world_mut();
            let mut arena = world.query_filtered::<&SimParams, With<Arena>>();
            arena
                .iter(world)
                .next()
                .map_or(shared::TRAIL_MAX_LENGTH, |sim| sim.trail_max_length)
        };
        let world = self.app.world();
        let heads = world.get::<ConfirmedHistory<Pose>>(rider)?;
        let trails = world.get::<ConfirmedHistory<shared::Trail>>(rider)?;
        let timeline = world.get_resource::<InterpolationTimeline>()?;
        shared::interpolated_points(
            heads,
            trails,
            timeline.tick(),
            timeline.overstep().to_f32(),
            cap,
        )
    }

    /// What the rider `player_id` grinds as this client sees it: predicted
    /// for its own rider, replicated for the others.
    pub fn grinding_of(&mut self, player_id: &str) -> Option<shared::Grinding> {
        let rider = self.rider_entity(player_id)?;
        self.app.world().get::<shared::Grinding>(rider).copied()
    }

    /// The rider `player_id`'s [`shared::Drive`] as this client sees it. Only the
    /// owner's server value reaches a client, so a remote rider reads the
    /// default.
    pub fn drive_of(&mut self, player_id: &str) -> Option<shared::Drive> {
        let rider = self.rider_entity(player_id)?;
        self.app.world().get::<shared::Drive>(rider).copied()
    }

    /// The rider `player_id`'s [`shared::SpeedMult`] as this client sees it:
    /// predicted for its own rider, replicated for the others.
    pub fn speed_of(&mut self, player_id: &str) -> Option<shared::SpeedMult> {
        let rider = self.rider_entity(player_id)?;
        self.app.world().get::<shared::SpeedMult>(rider).copied()
    }

    pub fn rider_alive(&mut self) -> bool {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&Life, (With<Predicted>, With<Controlled>)>();
        query.iter(world).next().is_some_and(|life| life.alive)
    }

    /// The local rider's predicted head, once it exists.
    pub fn rider_position(&mut self) -> Option<glam::DVec2> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&Pose, (With<Predicted>, With<Controlled>)>();
        query.iter(world).next().map(|p| p.position)
    }

    /// Every distinct set of room values this client's sim ran with, in order.
    pub fn arena_seen(&self) -> &[(SimParams, ArenaSize, NetParams)] {
        &self.app.world().resource::<ArenaSeen>().0
    }

    /// The arena's wall segments as this client has them.
    pub fn walls(&mut self) -> Vec<[f32; 4]> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&shared::WallSegments, With<shared::Arena>>();
        query
            .iter(world)
            .next()
            .map(|w| w.0.clone())
            .unwrap_or_default()
    }

    pub fn rider_generation(&mut self) -> Option<u128> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&Life, (With<Predicted>, With<Controlled>)>();
        query
            .iter(world)
            .next()
            .and_then(|life| life.generation)
            .map(|generation| generation.0)
    }

    /// The match status this client has received, once replicated.
    pub fn match_status(&mut self) -> Option<shared::MatchStatus> {
        let world = self.app.world_mut();
        let mut query = world.query::<&shared::MatchStatus>();
        query.iter(world).next().cloned()
    }

    /// The scripted mode's HUD this client has received.
    pub fn mode_hud(&mut self) -> Option<shared::ModeHud> {
        let world = self.app.world_mut();
        let mut query = world.query::<&shared::ModeHud>();
        query.iter(world).next().cloned()
    }

    pub fn cues(&self) -> &[shared::ModeCue] {
        &self.app.world().resource::<CuesSeen>().0
    }

    /// The zones this client has received with their conquest levels, from
    /// left to right.
    pub fn zones(&mut self) -> Vec<(shared::Zone, shared::ZoneMeter)> {
        let world = self.app.world_mut();
        let mut query = world.query::<(&shared::Zone, &shared::ZoneMeter)>();
        let mut zones: Vec<_> = query.iter(world).map(|(z, m)| (*z, *m)).collect();
        let x = |zone: &shared::Zone| match zone.shape {
            shared::ZoneShape::Circle { center, .. } => center.x,
            shared::ZoneShape::Rect { a, b } => a.x.min(b.x),
        };
        zones.sort_by(|a, b| x(&a.0).total_cmp(&x(&b.0)));
        zones
    }

    /// The teams this client has received, once replicated.
    pub fn teams(&mut self) -> Option<shared::Teams> {
        let world = self.app.world_mut();
        let mut query = world.query::<&shared::Teams>();
        query.iter(world).next().cloned()
    }

    /// The room's latest announcement as this client has it.
    pub fn announcement(&mut self) -> Option<shared::Announcement> {
        let world = self.app.world_mut();
        let mut query = world.query::<&shared::Announcement>();
        query.iter(world).next().cloned()
    }

    /// The scores this client sees, by rider name, sorted by name.
    pub fn scores(&mut self) -> Vec<(String, shared::Score)> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<(&Profile, &shared::Standing), With<Player>>();
        let mut scores: Vec<_> = query
            .iter(world)
            .map(|(profile, standing)| (profile.name.clone(), standing.score))
            .collect();
        scores.sort_by(|a, b| a.0.cmp(&b.0));
        scores
    }

    /// The server's last answer to this client's respawn request.
    pub fn respawn_outcome(&self) -> Option<shared::protocol::RespawnOutcome> {
        self.app.world().resource::<tc::input::RespawnUi>().outcome
    }

    /// Queue a press for when the client timeline reaches `tick`.
    pub fn schedule(&mut self, tick: u32, key: KeyCode) {
        self.script.push_back(ScriptedPress { tick, key });
    }

    pub fn scripted_remaining(&self) -> usize {
        self.script.len()
    }

    /// Inject one physical key tap right now: down, then up in the same frame,
    /// so a brake key (the respawn key) never stays held.
    pub fn press(&mut self, key: KeyCode) {
        self.injected_at.push(self.tick());
        for state in [ButtonState::Pressed, ButtonState::Released] {
            self.app.world_mut().write_message(KeyboardInput {
                key_code: key,
                logical_key: Key::Unidentified(NativeKey::Unidentified),
                state,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
        }
    }

    /// One physical key press of the chat box: `logical_key` plus the text it
    /// would type, if any.
    fn press_chat_key(&mut self, logical_key: Key, text: Option<&str>) {
        // The chat binding is a physical key: Enter carries its code.
        let key_code = match logical_key {
            Key::Enter => KeyCode::Enter,
            _ => KeyCode::Unidentified(bevy::input::keyboard::NativeKeyCode::Unidentified),
        };
        self.app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: text.map(Into::into),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }

    /// Type `text` into the chat box like a player: Enter, the characters one
    /// key press at a time, Enter. Each press gets its own frame.
    pub fn say(&mut self, text: &str) {
        self.press_chat_key(Key::Enter, None);
        self.app.update();
        for c in text.chars() {
            let typed = c.to_string();
            self.press_chat_key(Key::Character(typed.as_str().into()), Some(&typed));
            self.app.update();
        }
        self.press_chat_key(Key::Enter, None);
        self.app.update();
    }

    /// Player chat lines received so far as `name: text`, oldest first.
    pub fn chat_lines(&self) -> Vec<String> {
        self.app
            .world()
            .resource::<tc::chat::ChatLog>()
            .0
            .iter()
            .filter(|entry| !entry.system)
            .map(|entry| format!("{}: {}", entry.name, entry.text))
            .collect()
    }

    /// Kill-feed lines received so far, oldest first.
    pub fn kill_lines(&self) -> Vec<String> {
        self.app
            .world()
            .resource::<tc::chat::ChatLog>()
            .0
            .iter()
            .filter(|entry| entry.system)
            .map(|entry| entry.text.clone())
            .collect()
    }

    /// Sender color of each chat line received so far, oldest first.
    pub fn chat_colors(&self) -> Vec<u32> {
        self.app
            .world()
            .resource::<tc::chat::ChatLog>()
            .0
            .iter()
            .filter(|entry| !entry.system)
            .map(|entry| entry.color)
            .collect()
    }

    /// Choose the rider look, as the menu does. Before connecting it is sent
    /// with the hello; afterwards it is a live change.
    pub fn set_look(&mut self, color: u32) {
        self.app
            .world_mut()
            .insert_resource(tc::look::Look { color });
    }

    /// Color of the rider named `name` as this client sees it (its own
    /// predicted rider or a replicated copy).
    pub fn look_of(&mut self, name: &str) -> Option<u32> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<&Profile, With<Player>>();
        query
            .iter(world)
            .find(|profile| profile.name == name)
            .map(|profile| profile.color.0)
    }

    /// Color of the player of this client's own predicted, controlled rider
    /// (the one the renderer draws for the local player).
    pub fn own_look(&mut self) -> Option<u32> {
        let world = self.app.world_mut();
        let mut query =
            world.query_filtered::<&PawnOf, (With<Rider>, With<Predicted>, With<Controlled>)>();
        let player = query.iter(world).next()?.0;
        let profile = world.get::<Profile>(player)?;
        Some(profile.color.0)
    }

    /// Cheat: put a hand-made chat message on the wire (what a modified client
    /// would send).
    pub fn send_raw_chat(&mut self, text: &str) {
        let world = self.app.world_mut();
        let mut senders = world.query_filtered::<&mut MessageSender<ChatSend>, With<Client>>();
        for mut sender in senders.iter_mut(world) {
            sender.send::<ChatChannel>(ChatSend { text: text.into() });
        }
    }

    /// Cheat: put a hand-made `FireShot` on the wire (what a modified client
    /// would send, whether it stands on foot or not).
    pub fn send_raw_fire(&mut self, aim: shared::Aim) {
        let world = self.app.world_mut();
        let mut senders = world.query_filtered::<&mut MessageSender<FireShot>, With<Client>>();
        for mut sender in senders.iter_mut(world) {
            sender.send::<ShotChannel>(FireShot { aim });
        }
    }

    /// Hold a key down until [`TestClient::release`] (a walk key).
    pub fn hold(&mut self, key: KeyCode) {
        self.key_event(key, ButtonState::Pressed);
    }

    pub fn release(&mut self, key: KeyCode) {
        self.key_event(key, ButtonState::Released);
    }

    fn key_event(&mut self, key: KeyCode, state: ButtonState) {
        self.app.world_mut().write_message(KeyboardInput {
            key_code: key,
            logical_key: Key::Unidentified(NativeKey::Unidentified),
            state,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }

    /// One left click, down and up in the same frame (a soldier fires).
    pub fn click(&mut self) {
        for state in [ButtonState::Pressed, ButtonState::Released] {
            self.app.world_mut().write_message(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window: Entity::PLACEHOLDER,
            });
        }
    }

    /// The first-person view as the session keeps it.
    pub fn first_person(&self) -> FirstPerson {
        *self.app.world().resource::<FirstPerson>()
    }

    /// Turn the first-person view, as the mouse would.
    pub fn look(&mut self, yaw: f32, pitch: f32) {
        let mut view = self.app.world_mut().resource_mut::<FirstPerson>();
        view.yaw = yaw;
        view.pitch = pitch;
    }

    /// The local soldier as this client predicts it, alive or fallen.
    pub fn own_soldier(&mut self) -> Option<(shared::Footing, shared::SoldierState)> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<(&shared::Footing, &shared::SoldierState), (
            With<LocalSoldier>,
            With<Predicted>,
            With<Controlled>,
        )>();
        query.iter(world).next().map(|(f, s)| (*f, *s))
    }

    /// How this client classifies each soldier it knows, sorted by name.
    pub fn soldier_roles(&mut self) -> Vec<RiderRole> {
        let world = self.app.world_mut();
        let mut query = world.query_filtered::<(
            &shared::SoldierOf,
            Has<Predicted>,
            Has<Controlled>,
            Has<Interpolated>,
        ), With<shared::Soldier>>();
        let mut roles: Vec<RiderRole> = query
            .iter(world)
            .map(|(of, predicted, controlled, interpolated)| RiderRole {
                name: world
                    .get::<Profile>(of.0)
                    .map(|profile| profile.name.clone())
                    .unwrap_or_default(),
                predicted,
                controlled,
                interpolated,
            })
            .collect();
        roles.sort_by(|a, b| a.name.cmp(&b.name));
        roles
    }

    /// Every shot this client was told of (its tracers), oldest first.
    pub fn shots_seen(&self) -> &[ShotFired] {
        &self.app.world().resource::<ShotsSeen>().0
    }

    /// Set the performance overlay level, as F3 or Settings do (`Full`
    /// subscribes to the server's figures).
    pub fn set_overlay(&mut self, level: cc::settings::OverlayLevel) {
        self.app.world_mut().insert_resource(level);
    }

    /// The server figures the overlay would show, if any.
    pub fn server_figures(&self) -> Option<shared::protocol::ServerFigures> {
        self.app
            .world()
            .resource::<tc::stats::RemoteServerStats>()
            .latest
    }

    /// `ServerFigures` messages that reached this client so far, shown or not.
    pub fn figure_arrivals(&self) -> u32 {
        self.app
            .world()
            .resource::<tc::stats::RemoteServerStats>()
            .arrivals
    }

    /// Open or close the in-game menu (which swallows turn keys).
    pub fn set_menu_open(&mut self, open: bool) {
        self.app.world_mut().resource_mut::<MenuState>().open = open;
    }

    /// Force a rollback to `tick` on the next frame.
    pub fn force_rollback(&mut self, tick: u32) {
        self.app
            .world_mut()
            .resource_mut::<StateRollbackMetadata>()
            .request_forced_rollback(Tick(tick));
    }

    /// Relabel the client timeline by `delta` ticks, exactly as a Lightyear
    /// resync does (the same `LocalTimelineShift` the sync system triggers). Lightyear's
    /// own histories and the turn outbox follow; nothing is re-simulated. The
    /// presses still scripted are renumbered too: the player does not press
    /// at a different moment because the tick labels moved.
    pub fn force_resync(&mut self, delta: i32) {
        for press in &mut self.script {
            press.tick = press.tick.saturating_add_signed(delta);
        }
        let world = self.app.world_mut();
        world.trigger(LocalTimelineShift { delta });
    }

    /// Cheat: write a native Lightyear input for the next fixed tick without
    /// sending a turn command (what a modified client could do).
    pub fn plant_native_input(&mut self, input: PlayerInput) {
        self.app
            .world_mut()
            .insert_resource(PlantedInput(Some(input)));
        if !self.app.world().contains_resource::<PlantInstalled>() {
            self.app.world_mut().insert_resource(PlantInstalled);
            self.app.add_systems(
                FixedPreUpdate,
                plant_input
                    .after(tc::input::read_keyboard)
                    .before(lightyear::prelude::client::input::InputSystems::BufferClientInputs),
            );
        }
    }

    /// Inject due scripted presses, then run one frame.
    pub fn update(&mut self) {
        let tick = self.tick();
        while self.script.front().is_some_and(|press| press.tick <= tick) {
            let press = self.script.pop_front().expect("front exists");
            self.press(press.key);
        }
        self.app.update();
        self.frames += 1;
    }
}

/// The shots behind [`TestClient::shots_seen`].
#[derive(Resource, Default)]
struct ShotsSeen(Vec<ShotFired>);

fn record_shots(mut seen: MessageReader<ShotSeen>, mut shots: ResMut<ShotsSeen>) {
    shots.0.extend(seen.read().map(|shot| shot.0));
}

#[derive(Resource)]
struct PlantInstalled;

#[derive(Resource)]
struct PlantedInput(Option<PlayerInput>);

/// Overwrite the local rider's `ActionState` once, after the real writer.
fn plant_input(
    mut planted: ResMut<PlantedInput>,
    mut riders: Query<&mut ActionState<PlayerInput>, With<InputMarker<PlayerInput>>>,
) {
    if let Some(input) = planted.0.take() {
        for mut action in &mut riders {
            action.0 = input;
        }
    }
}

/// A `LocalTimelineShift` moves the client's tick counter (initially, and again when the
/// sync error exceeds `max_error_margin`, e.g. after a lost-ping streak). No
/// simulation step is re-run or rewound: the rider just continues, but its
/// next ticks carry numbers already used. Lightyear relabels its histories with
/// `update_ticks(delta)` (`lightyear_prediction::predicted_history`), so the
/// trace must follow or those fresh ticks look like double executions.
fn follow_timeline_resync(event: On<LocalTimelineShift>, mut trace: ResMut<ClientTrace>) {
    trace.shift_ticks(event.delta);
}

fn record_client_tick(
    timeline: Res<LocalTimeline>,
    rollback: Option<Res<Rollback>>,
    riders: Query<(&Pose, &ActionState<PlayerInput>), (With<Predicted>, With<Controlled>)>,
    mut trace: ResMut<ClientTrace>,
) {
    let tick = timeline.tick().0;
    let in_rollback = rollback.is_some();
    for (pose, action) in &riders {
        trace.history.insert(
            tick,
            ClientTick {
                position: pose.position,
                direction: pose.heading,
                executed: action.0,
            },
        );
        if in_rollback {
            trace.replayed_ticks += 1;
            let original = trace.first_input.get(&tick).copied();
            if original.is_some_and(|input| input != action.0) {
                trace.replay_input_mismatches.push(tick);
            }
        } else if trace.first_input.insert(tick, action.0).is_some() {
            trace.reexecuted_ticks.push(tick);
        } else if action.0.turn != Turn::None {
            trace.turn_times.push((tick, Instant::now()));
        }
    }
}

/// `(tick, input)` of every turn in a first-run input map, in tick order.
pub fn turns_of(inputs: &BTreeMap<u32, PlayerInput>) -> Vec<(u32, PlayerInput)> {
    inputs
        .iter()
        .filter(|(_, input)| input.turn != Turn::None)
        .map(|(tick, input)| (*tick, *input))
        .collect()
}

/// Which of Lightyear's per-client markers a replicated rider carries on a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiderRole {
    pub name: String,
    pub predicted: bool,
    pub controlled: bool,
    pub interpolated: bool,
}
