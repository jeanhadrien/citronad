//! The replay viewer's session: a saved replay takes the network's place in
//! this world, next to the local game. It owns the playhead, writes the shown
//! tick as components (`citronad_replay::Playback`) and as drawn poses, and
//! plays the one-off events that normal playback crosses. Nothing is
//! simulated. [`close`] puts the world back as [`open`] found it.
//!
//! Input is [`ViewerCommand`]; the UI reads [`Viewer`], everything else
//! `client_core::play::ReplayView`.

use std::path::PathBuf;
use std::sync::LazyLock;

use bevy::math::DVec2;
use bevy::prelude::*;
use citronad_replay::{
    Compare, Cursor, Event, Frame, Kind, Playback, PlayerKey, PlayerState, Replay, RiderState,
    Steer, kill_line, shot_fired,
};
use client_core::play::{
    KillNotice, LocalSession, MenuState, PlayMode, Rendered, RenderedSoldier, ReplayGhosts,
    ReplayView, ShotSeen, StopLocalGame,
};
use client_core::settings::PlayerName;
use shared::polyline::interpolate_trail;
use shared::{Aim, SimParams, Trail};
use tracing::info;

use crate::chat::{ChatLog, ChatParams, push_kill};
use crate::connection::{ConnectionPhase, Session};

mod netdebug;

pub use netdebug::{DebugParams, NetDebug};

/// The playback speeds, slowest first.
pub const SPEEDS: [f64; 7] = [0.1, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
const NORMAL: usize = 3;

/// Left or Right while playing jumps this far.
const SKIP_SECS: f64 = 5.0;
/// While playing, "previous event" skips one this close behind the playhead.
const PREVIOUS_GRACE_SECS: f64 = 1.0;
/// How long a turn stays lit on the rider card (a turn is one tick).
const TURN_LIT_SECS: f64 = 0.15;
/// Most a single frame advances the playhead: a hitch does not skip ahead.
const MAX_FRAME_SECS: f64 = 0.25;

/// The viewer's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct ViewerParams {
    #[reflect(@1.0..=30.0)]
    pub skip_secs: f64,
    #[reflect(@0.0..=5.0)]
    pub previous_grace_secs: f64,
    #[reflect(@0.0..=1.0)]
    pub turn_lit_secs: f64,
    #[reflect(@0.02..=1.0)]
    pub max_frame_secs: f64,
}

impl Default for ViewerParams {
    fn default() -> Self {
        Self {
            skip_secs: SKIP_SECS,
            previous_grace_secs: PREVIOUS_GRACE_SECS,
            turn_lit_secs: TURN_LIT_SECS,
            max_frame_secs: MAX_FRAME_SECS,
        }
    }
}

/// What the player asks of the open replay.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerCommand {
    /// Play or pause; at the last tick, play again from the first.
    TogglePlay,
    Seek(u32),
    /// One tick while paused, [`ViewerParams::skip_secs`] while playing.
    Nudge(i32),
    /// One step through [`SPEEDS`].
    Speed(i32),
    /// The next (positive) or previous marker of the timeline.
    Event(i32),
    /// The next or previous rider to follow.
    Follow(i32),
    Pov(Pov),
    /// Show or hide netcode debugging.
    Debug,
    /// Switch netcode debugging between "same moment" and "same tick".
    DebugView,
    /// The next (positive) or previous netcode problem.
    Problem(i32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pov {
    #[default]
    Server,
    A,
    B,
}

impl Pov {
    pub const CLIENTS: [Self; 2] = [Self::A, Self::B];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Server => "Server",
            Self::A => "A",
            Self::B => "B",
        }
    }

    fn slot(self) -> Option<usize> {
        match self {
            Self::Server => None,
            Self::A => Some(0),
            Self::B => Some(1),
        }
    }
}

/// The open replay. Present exactly while one is.
#[derive(Resource)]
pub struct Viewer {
    replay: Replay,
    clients: Option<[Option<(Replay, PlayerKey)>; 2]>,
    pov: Pov,
    truth_at: Cursor,
    picture: Picture,
    position: u32,
    /// Share of the way to the next tick.
    fraction: f64,
    playing: bool,
    speed: usize,
    server_follow: Option<PlayerKey>,
    jumped: bool,
    /// Each death's color, by marker index.
    deaths: Vec<(u32, u32)>,
}

struct Picture {
    playback: Playback,
    /// On the tick after the shown one, to draw between the two.
    ahead: Cursor,
    /// Walks the ticks playback crosses.
    scan: Cursor,
    /// The followed rider's last left and right turn.
    turns: [Option<u32>; 2],
    /// The playhead the drawn poses were built for.
    shown: Option<(u32, Option<u32>, f64)>,
}

impl Picture {
    fn new(replay: Replay) -> Self {
        Self {
            playback: Playback::new(replay),
            ahead: Cursor::default(),
            scan: Cursor::default(),
            turns: [None; 2],
            shown: None,
        }
    }
}

impl Viewer {
    fn new(replay: Replay, name: &str) -> Self {
        let mut at = replay.cursor();
        let deaths = replay
            .markers()
            .iter()
            .map(|marker| marker.index)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .flat_map(|index| {
                at.seek(&replay, index);
                at.events()
                    .iter()
                    .filter_map(|event| match event {
                        Event::Kill { color, .. } => Some((index, *color)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let follow = first_followed(replay.cursor().frame(), name);
        Self {
            picture: Picture::new(replay.clone()),
            replay,
            clients: None,
            pov: Pov::Server,
            truth_at: Cursor::default(),
            position: 0,
            fraction: 0.0,
            playing: true,
            speed: NORMAL,
            server_follow: follow,
            jumped: true,
            deaths,
        }
    }

    pub fn replay(&self) -> &Replay {
        &self.replay
    }

    pub fn scenario(&self) -> bool {
        self.clients.is_some()
    }

    pub fn pov(&self) -> Pov {
        self.pov
    }

    pub fn has_pov(&self, pov: Pov) -> bool {
        pov == Pov::Server || self.client(pov).is_some()
    }

    pub fn pov_available(&self) -> bool {
        self.pov == Pov::Server || self.picture.shown.is_some()
    }

    /// The client's estimate of server time when it recorded the displayed picture.
    pub fn pov_clock(&self) -> Option<u32> {
        if self.pov == Pov::Server || !self.pov_available() {
            return None;
        }
        self.picture
            .playback
            .cursor()
            .net()
            .iter()
            .find_map(|entry| {
                if let citronad_replay::NetEntry::Clock { server_tick, .. } = entry {
                    Some(*server_tick)
                } else {
                    None
                }
            })
    }

    fn client(&self, pov: Pov) -> Option<&(Replay, PlayerKey)> {
        self.clients.as_ref()?[pov.slot()?].as_ref()
    }

    fn follow_key(&self) -> Option<PlayerKey> {
        if self.pov == Pov::Server {
            self.server_follow
        } else {
            self.client(self.pov).map(|(_, key)| *key)
        }
    }

    fn select_pov(&mut self, world: &mut World, pov: Pov) {
        if self.pov == pov || !self.has_pov(pov) {
            return;
        }
        let replay = self
            .client(pov)
            .map_or(&self.replay, |(replay, _)| replay)
            .clone();
        self.picture.playback.clear(world);
        self.picture = Picture::new(replay);
        self.pov = pov;
        self.jumped = true;
    }

    /// The playhead, in `0..len`.
    pub fn position(&self) -> u32 {
        self.position
    }

    pub fn len(&self) -> u32 {
        self.replay().len()
    }

    pub fn is_empty(&self) -> bool {
        self.replay().is_empty()
    }

    fn last(&self) -> u32 {
        self.len().saturating_sub(1)
    }

    pub fn tick_hz(&self) -> f64 {
        let hz = self.replay().summary().tick_hz;
        if hz.is_finite() && hz > 0.0 {
            hz
        } else {
            shared::TICK_HZ
        }
    }

    /// The recorded tick number on the playback timeline.
    pub fn tick(&self) -> u32 {
        if self.pov == Pov::Server {
            self.picture.playback.cursor().tick()
        } else {
            self.truth_at.tick()
        }
    }

    /// The state shown.
    pub fn frame(&self) -> &Frame {
        static EMPTY: LazyLock<Frame> = LazyLock::new(Frame::default);
        if self.pov_available() {
            self.picture.playback.cursor().frame()
        } else {
            &EMPTY
        }
    }

    fn truth_frame(&self) -> &Frame {
        if self.pov == Pov::Server {
            self.frame()
        } else {
            self.truth_at.frame()
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn speed(&self) -> f64 {
        SPEEDS[self.speed]
    }

    pub fn followed(&self) -> Option<(PlayerKey, &PlayerState)> {
        let key = self.follow_key()?;
        Some((key, self.frame().players.get(&key)?))
    }

    /// `(index, packed RGB)` of every death.
    pub fn deaths(&self) -> &[(u32, u32)] {
        &self.deaths
    }

    /// Whether the followed rider turned left or right just now.
    pub fn turned(&self, params: &ViewerParams) -> [bool; 2] {
        let lit = (params.turn_lit_secs * self.tick_hz()) as u32;
        let Some((index, _, _)) = self.picture.shown else {
            return [false; 2];
        };
        self.picture
            .turns
            .map(|at| at.is_some_and(|at| index.saturating_sub(at) <= lit))
    }

    fn seek(&mut self, position: u32) {
        self.position = position.min(self.last());
        self.fraction = 0.0;
        self.jumped = true;
    }

    fn event(&mut self, direction: i32, params: &ViewerParams) {
        let grace = if self.playing {
            (params.previous_grace_secs * self.tick_hz()) as u32
        } else {
            0
        };
        let markers = self.replay().markers();
        let to = if direction > 0 {
            markers.iter().find(|m| m.index > self.position)
        } else {
            let before = self.position.saturating_sub(grace);
            markers.iter().rfind(|m| m.index < before)
        };
        if let Some(index) = to.map(|m| m.index) {
            self.seek(index);
        }
    }

    fn step_follow(&mut self, direction: i32) {
        if self.pov != Pov::Server {
            return;
        }
        let riders: Vec<PlayerKey> = self
            .frame()
            .players
            .iter()
            .filter(|(_, player)| player.rider.is_some())
            .map(|(&key, _)| key)
            .collect();
        if riders.is_empty() {
            return;
        }
        let at = self
            .server_follow
            .and_then(|key| riders.iter().position(|&k| k == key));
        let next = at.map_or(0, |at| {
            (at as i64 + i64::from(direction)).rem_euclid(riders.len() as i64) as usize
        });
        self.server_follow = Some(riders[next]);
        // The card's turns are the new rider's.
        self.picture.turns = [None; 2];
    }

    fn apply(&mut self, world: &mut World, command: ViewerCommand, params: &ViewerParams) {
        match command {
            ViewerCommand::TogglePlay => {
                if !self.playing && self.position == self.last() {
                    self.seek(0);
                }
                self.playing = !self.playing;
            }
            ViewerCommand::Seek(position) => self.seek(position),
            ViewerCommand::Nudge(direction) => {
                let ticks = if self.playing {
                    (params.skip_secs * self.tick_hz()) as i64
                } else {
                    1
                };
                let to = i64::from(self.position) + i64::from(direction.signum()) * ticks;
                self.seek(to.clamp(0, i64::from(self.last())) as u32);
            }
            ViewerCommand::Speed(step) => {
                self.speed = (self.speed as i32 + step).clamp(0, SPEEDS.len() as i32 - 1) as usize;
            }
            ViewerCommand::Event(direction) => self.event(direction, params),
            ViewerCommand::Follow(direction) => self.step_follow(direction),
            ViewerCommand::Pov(pov) => self.select_pov(world, pov),
            // Netcode debugging's (`netdebug`).
            ViewerCommand::Debug | ViewerCommand::DebugView | ViewerCommand::Problem(_) => {}
        }
    }

    /// Move the playhead by `seconds` of real time.
    fn advance(&mut self, seconds: f64) {
        let to = f64::from(self.position) + self.fraction + seconds * self.tick_hz() * self.speed();
        if to >= f64::from(self.last()) {
            self.position = self.last();
            self.fraction = 0.0;
            self.playing = false;
        } else {
            self.position = to as u32;
            self.fraction = to.fract();
        }
    }

    /// The events crossed since the last frame: none after a jump.
    fn cross(&mut self, index: u32, params: &ViewerParams) -> Vec<Event> {
        let mut events = Vec::new();
        let follow = self.follow_key();
        let lit = (params.turn_lit_secs * self.tick_hz()) as u32;
        let picture = &mut self.picture;
        let first = if self.jumped {
            picture.turns = [None; 2];
            index.saturating_sub(lit)
        } else {
            picture.shown.map_or(index, |(previous, ..)| previous + 1)
        };
        for index in first..=index {
            picture.scan.seek(picture.playback.replay(), index);
            let input = follow.and_then(|key| {
                picture
                    .scan
                    .frame()
                    .players
                    .get(&key)?
                    .rider
                    .as_ref()?
                    .input
            });
            match input.map(|input| input.turn) {
                Some(Steer::Left | Steer::LeftFor(_)) => picture.turns[0] = Some(index),
                Some(Steer::Right | Steer::RightFor(_)) => picture.turns[1] = Some(index),
                _ => {}
            }
            if !self.jumped {
                events.extend_from_slice(picture.scan.events());
            }
        }
        events
    }
}

/// The recorder's own player if it is there, else the first human rider.
fn first_followed(frame: &Frame, name: &str) -> Option<PlayerKey> {
    let riders = || frame.players.iter().filter(|(_, p)| p.rider.is_some());
    riders()
        .find(|(_, p)| p.info.name == name)
        .or_else(|| riders().find(|(_, p)| !p.info.id.starts_with("bot")))
        .or_else(|| riders().next())
        .map(|(&key, _)| key)
}

/// Show `replay` in this world, playing from its first tick. `client` is the
/// match's client track file when `replay` is its truth track: netcode
/// debugging reads it when first asked for. Refused during a game or a connection, and while another replay
/// is open.
pub fn open(world: &mut World, replay: Replay, client: Option<PathBuf>) -> Result<(), String> {
    ensure_idle(world)?;
    let debug = NetDebug::new(&replay, client);
    let viewer = make_viewer(world, replay);
    enter(world, viewer, debug);
    Ok(())
}

/// Open a scenario on its server timeline, with optional client tracks for
/// riders A and B, in that order. Invalid companions are skipped and reported.
pub fn open_scenario(
    world: &mut World,
    truth: Replay,
    clients: [Option<Replay>; 2],
) -> Result<Vec<String>, String> {
    ensure_idle(world)?;
    if truth.summary().kind != Kind::Truth {
        return Err("A scenario needs a server truth track.".to_owned());
    }
    let mut warnings = Vec::new();
    let mut comparisons = [None, None];
    let mut clients = clients.into_iter();
    let views = std::array::from_fn(|slot| {
        let pov = Pov::CLIENTS[slot];
        let client = clients.next().flatten()?;
        match scenario_client(&truth, &client, pov.label()) {
            Ok((compare, key)) => {
                comparisons[slot] = Some(Box::new(compare));
                Some((client, key))
            }
            Err(why) => {
                warnings.push(format!("Client {}: {why}", pov.label()));
                None
            }
        }
    });
    let mut viewer = make_viewer(world, truth);
    viewer.clients = Some(views);
    enter(world, viewer, NetDebug::scenario(comparisons));
    Ok(warnings)
}

fn scenario_client(
    truth: &Replay,
    client: &Replay,
    name: &str,
) -> Result<(Compare, PlayerKey), &'static str> {
    if client.summary().kind != Kind::Client {
        return Err("This file is not a client track.");
    }
    if client.summary().match_id != truth.summary().match_id {
        return Err("The client track is of another match.");
    }
    if client.summary().tick_hz != truth.summary().tick_hz {
        return Err("The client track has a different tick rate.");
    }
    let compare = Compare::new(client.clone(), Some(truth))?;
    let (key, own) = compare
        .client_own()
        .ok_or("The client track has no recorded own rider.")?;
    let wrong_rider = "The recorded own rider does not match the scenario rider.";
    if own.name != name || own.id.is_empty() {
        return Err(wrong_rider);
    }
    let key_on_server = compare.own().ok_or(wrong_rider)?;
    let mut cursor = truth.cursor();
    let matched = (0..truth.len()).any(|index| {
        cursor.seek(truth, index);
        cursor
            .frame()
            .players
            .get(&key_on_server)
            .is_some_and(|p| p.rider.is_some() && p.info.id == own.id && p.info.name == name)
    });
    if !matched {
        return Err(wrong_rider);
    }
    Ok((compare, key))
}

fn ensure_idle(world: &World) -> Result<(), String> {
    let connected = world
        .get_resource::<Session>()
        .is_some_and(|session| session.phase() != ConnectionPhase::Offline);
    if connected || world.contains_resource::<LocalSession>() || world.contains_resource::<Viewer>()
    {
        return Err("Leave the current game before opening a replay.".to_owned());
    }
    Ok(())
}

fn make_viewer(world: &World, replay: Replay) -> Viewer {
    let name = world
        .get_resource::<PlayerName>()
        .map_or("", |name| name.0.as_str());
    Viewer::new(replay, name)
}

fn enter(world: &mut World, viewer: Viewer, debug: NetDebug) {
    info!(ticks = viewer.len(), "Replay opened");
    world.insert_resource(debug);
    world.insert_resource(viewer);
    world.insert_resource(ReplayView::default());
    clear_feed(world);
    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Replay);
    }
}

/// Close the open replay, if any.
pub fn close(world: &mut World) {
    let Some(mut viewer) = world.remove_resource::<Viewer>() else {
        return;
    };
    viewer.picture.playback.clear(world);
    world.remove_resource::<NetDebug>();
    world.resource_mut::<ReplayGhosts>().0.clear();
    world.remove_resource::<ReplayView>();
    clear_feed(world);
    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Idle);
    }
    info!("Replay closed");
}

fn clear_feed(world: &mut World) {
    if let Some(mut log) = world.get_resource_mut::<ChatLog>() {
        log.0.clear();
    }
}

/// What a connection starting (or the menu's leave) ends: the replay too.
fn on_stop(_: On<StopLocalGame>, mut commands: Commands) {
    commands.queue(close);
}

/// One frame of the open replay.
fn drive(world: &mut World) {
    let commands: Vec<ViewerCommand> = world
        .resource_mut::<Messages<ViewerCommand>>()
        .drain()
        .collect();
    let params = world.resource::<ViewerParams>().clone();
    let seconds = world.resource::<Time<Real>>().delta_secs_f64();
    let menu_open = world.get_resource::<MenuState>().is_some_and(|m| m.open)
        && world
            .get_resource::<State<PlayMode>>()
            .is_some_and(|mode| *mode.get() == PlayMode::Replay);
    world.resource_scope(|world, mut viewer: Mut<Viewer>| {
        for command in commands {
            viewer.apply(world, command, &params);
            netdebug::apply(world, &mut viewer, command);
        }
        // The menu over a replay pauses it.
        if menu_open {
            viewer.playing = false;
        }
        if viewer.playing && !viewer.jumped {
            viewer.advance(seconds.min(params.max_frame_secs));
        }
        let events = show_at_playhead(world, &mut viewer, &params);
        netdebug::update(world, &viewer);
        play(world, &events, viewer.jumped);
        let view = ReplayView {
            follow: viewer
                .follow_key()
                .and_then(|key| viewer.picture.playback.rider(key)),
            jumped: viewer.jumped,
            quiet: !viewer.playing || viewer.speed != NORMAL,
        };
        world.insert_resource(view);
        viewer.jumped = false;
    });
}

fn show_at_playhead(world: &mut World, viewer: &mut Viewer, params: &ViewerParams) -> Vec<Event> {
    let position = viewer.position;
    let fraction = viewer.fraction;
    let at = if viewer.pov == Pov::Server {
        Some((position, Some(position + 1), fraction))
    } else {
        viewer.truth_at.seek(&viewer.replay, position);
        world
            .resource::<NetDebug>()
            .compare()
            .ok()
            .and_then(|compare| {
                let tick = viewer.truth_at.tick();
                let index = compare.client_record(tick)?;
                let next = compare
                    .client_record(tick.wrapping_add(1))
                    .filter(|&next| next == index + 1);
                Some((index, next, if next.is_some() { fraction } else { 0.0 }))
            })
    };
    let Some((index, next, fraction)) = at else {
        if viewer.picture.shown.take().is_some() {
            viewer.picture.playback.clear(world);
            viewer.jumped = true;
        }
        return Vec::new();
    };
    viewer.jumped |= viewer.picture.shown.is_none();
    let events = viewer.cross(index, params);
    if viewer.jumped || viewer.picture.shown != at {
        show(world, &mut viewer.picture, index, next, fraction);
        viewer.picture.shown = at;
    }
    events
}

/// The shown tick as components, and every pawn where it is drawn: between
/// this tick and the next.
fn show(world: &mut World, picture: &mut Picture, index: u32, next: Option<u32>, fraction: f64) {
    picture.playback.show(world, index);
    let ahead = next.map(|next| {
        picture.ahead.seek(picture.playback.replay(), next);
        picture.ahead.frame()
    });
    let frame = picture.playback.cursor().frame();
    let cap = frame
        .arena
        .as_ref()
        .map_or(SimParams::DEFAULT.trail_max_length, |a| {
            a.sim.trail_max_length
        });
    for (&key, player) in &frame.players {
        let next = ahead.and_then(|frame| frame.players.get(&key));
        if let (Some(rider), Some(entity)) = (&player.rider, picture.playback.rider(key)) {
            // Only within one life: a death or a placement is not a move.
            let next = next
                .and_then(|p| p.rider.as_ref())
                .filter(|n| rider.alive && n.alive && n.generation == rider.generation);
            let points = |rider: &RiderState| {
                let corners = rider.trail.iter().map(|&[x, y]| DVec2::new(x, y));
                Trail(corners.collect()).points_f32(DVec2::new(rider.x, rider.y), cap)
            };
            let trail = match next.filter(|_| fraction > 0.0) {
                Some(next) => interpolate_trail(&points(rider), &points(next), fraction as f32),
                None => points(rider),
            };
            let drawn = Rendered {
                head: trail
                    .last()
                    .copied()
                    .unwrap_or_else(|| DVec2::new(rider.x, rider.y).as_vec2()),
                trail,
            };
            world.entity_mut(entity).insert(drawn);
        }
        if let (Some(soldier), Some(entity)) = (&player.soldier, picture.playback.soldier(key)) {
            let next = next
                .and_then(|p| p.soldier.as_ref())
                .filter(|n| soldier.alive && n.alive)
                .unwrap_or(soldier);
            let position =
                DVec2::new(soldier.x, soldier.y).lerp(DVec2::new(next.x, next.y), fraction);
            let aim = Aim {
                yaw: soldier.yaw,
                pitch: soldier.pitch,
            };
            world.entity_mut(entity).insert(RenderedSoldier {
                position: position.as_vec2(),
                yaw: aim.yaw_radians() as f32,
            });
        }
    }
}

/// Kill lines and shots, as a session or a local game would raise them.
fn play(world: &mut World, events: &[Event], jumped: bool) {
    if jumped {
        clear_feed(world);
        return;
    }
    let at = world.resource::<Time<Real>>().elapsed_secs_f64();
    let cap = world
        .get_resource::<ChatParams>()
        .map_or_else(|| ChatParams::default().log_cap, |p| p.log_cap);
    for event in events {
        if let Some(line) = kill_line(event) {
            if let Some(mut log) = world.get_resource_mut::<ChatLog>() {
                push_kill(&mut log, &line, at, cap);
            }
            world.write_message(KillNotice(line));
        }
        if let Some(shot) = shot_fired(event) {
            world.write_message(ShotSeen(shot));
        }
    }
}

pub(crate) fn add_viewer(app: &mut App) {
    app.init_resource::<ViewerParams>();
    app.init_resource::<DebugParams>();
    app.init_resource::<ReplayGhosts>();
    app.add_message::<ViewerCommand>();
    app.add_message::<KillNotice>();
    app.add_message::<ShotSeen>();
    app.add_observer(on_stop);
    app.add_systems(PreUpdate, drive.run_if(resource_exists::<Viewer>));
}
