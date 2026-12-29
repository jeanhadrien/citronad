//! The replay viewer's session: a saved replay takes the network's place in
//! this world, next to the local game. It owns the playhead, writes the shown
//! tick as components (`citronad_replay::Playback`) and as drawn poses, and
//! plays the one-off events that normal playback crosses. Nothing is
//! simulated. [`close`] puts the world back as [`open`] found it.
//!
//! Input is [`ViewerCommand`]; the UI reads [`Viewer`], everything else
//! `client_core::play::ReplayView`.

use std::path::PathBuf;

use bevy::math::DVec2;
use bevy::prelude::*;
use citronad_replay::{
    Cursor, Event, Frame, Playback, PlayerKey, PlayerState, Replay, RiderState, Steer, kill_line,
    shot_fired,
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
    /// Show or hide netcode debugging.
    Debug,
    /// Switch netcode debugging between "same moment" and "same tick".
    DebugView,
    /// The next (positive) or previous netcode problem.
    Problem(i32),
}

/// The open replay. Present exactly while one is.
#[derive(Resource)]
pub struct Viewer {
    playback: Playback,
    position: u32,
    /// Share of the way to the next tick.
    fraction: f64,
    playing: bool,
    speed: usize,
    follow: Option<PlayerKey>,
    /// On the tick after the shown one, to draw between the two.
    ahead: Cursor,
    /// Walks the ticks playback crosses.
    scan: Cursor,
    /// The last tick whose events are past.
    fired: u32,
    /// The followed rider's last left and right turn.
    turns: [Option<u32>; 2],
    jumped: bool,
    /// The playhead the drawn poses were built for.
    shown: Option<(u32, f64)>,
    /// Each death's color, by marker index.
    deaths: Vec<(u32, u32)>,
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
            ahead: replay.cursor(),
            scan: replay.cursor(),
            playback: Playback::new(replay),
            position: 0,
            fraction: 0.0,
            playing: true,
            speed: NORMAL,
            follow,
            fired: 0,
            turns: [None; 2],
            jumped: true,
            shown: None,
            deaths,
        }
    }

    pub fn replay(&self) -> &Replay {
        self.playback.replay()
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

    /// The recorded tick number shown.
    pub fn tick(&self) -> u32 {
        self.playback.cursor().tick()
    }

    /// The state shown.
    pub fn frame(&self) -> &Frame {
        self.playback.cursor().frame()
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn speed(&self) -> f64 {
        SPEEDS[self.speed]
    }

    pub fn followed(&self) -> Option<(PlayerKey, &PlayerState)> {
        let key = self.follow?;
        Some((key, self.frame().players.get(&key)?))
    }

    /// `(index, packed RGB)` of every death.
    pub fn deaths(&self) -> &[(u32, u32)] {
        &self.deaths
    }

    /// Whether the followed rider turned left or right just now.
    pub fn turned(&self, params: &ViewerParams) -> [bool; 2] {
        let lit = (params.turn_lit_secs * self.tick_hz()) as u32;
        self.turns
            .map(|at| at.is_some_and(|at| self.position.saturating_sub(at) <= lit))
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
            .follow
            .and_then(|key| riders.iter().position(|&k| k == key));
        let next = at.map_or(0, |at| {
            (at as i64 + i64::from(direction)).rem_euclid(riders.len() as i64) as usize
        });
        self.follow = Some(riders[next]);
        // The card's turns are the new rider's.
        self.turns = [None; 2];
    }

    fn apply(&mut self, command: ViewerCommand, params: &ViewerParams) {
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

    fn note_turn(&mut self, index: u32) {
        let input = self
            .follow
            .and_then(|key| self.scan.frame().players.get(&key))
            .and_then(|player| player.rider.as_ref()?.input);
        match input.map(|input| input.turn) {
            Some(Steer::Left | Steer::LeftFor(_)) => self.turns[0] = Some(index),
            Some(Steer::Right | Steer::RightFor(_)) => self.turns[1] = Some(index),
            _ => {}
        }
    }

    /// The events crossed since the last frame: none after a jump.
    fn cross(&mut self, params: &ViewerParams) -> Vec<Event> {
        let mut events = Vec::new();
        let first = if self.jumped {
            self.turns = [None; 2];
            self.position
                .saturating_sub((params.turn_lit_secs * self.tick_hz()) as u32)
        } else {
            self.fired + 1
        };
        for index in first..=self.position {
            self.scan.seek(self.playback.replay(), index);
            self.note_turn(index);
            if !self.jumped {
                events.extend_from_slice(self.scan.events());
            }
        }
        self.fired = self.position;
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
    let connected = world
        .get_resource::<Session>()
        .is_some_and(|session| session.phase() != ConnectionPhase::Offline);
    if connected || world.contains_resource::<LocalSession>() || world.contains_resource::<Viewer>()
    {
        return Err("Leave the current game before opening a replay.".to_owned());
    }
    let name = world
        .get_resource::<PlayerName>()
        .map_or_else(String::new, |name| name.0.clone());
    info!(ticks = replay.len(), "Replay opened");
    world.insert_resource(NetDebug::new(&replay, client));
    world.insert_resource(Viewer::new(replay, &name));
    world.insert_resource(ReplayView::default());
    clear_feed(world);
    if let Some(mut next) = world.get_resource_mut::<NextState<PlayMode>>() {
        next.set(PlayMode::Replay);
    }
    Ok(())
}

/// Close the open replay, if any.
pub fn close(world: &mut World) {
    let Some(mut viewer) = world.remove_resource::<Viewer>() else {
        return;
    };
    viewer.playback.clear(world);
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
            viewer.apply(command, &params);
            netdebug::apply(world, &mut viewer, command);
        }
        // The menu over a replay pauses it.
        if menu_open {
            viewer.playing = false;
        }
        if viewer.playing && !viewer.jumped {
            viewer.advance(seconds.min(params.max_frame_secs));
        }
        let events = viewer.cross(&params);
        // A still playhead has nothing to rebuild.
        let at = (viewer.position, viewer.fraction);
        if viewer.jumped || viewer.shown != Some(at) {
            show(world, &mut viewer);
            viewer.shown = Some(at);
        }
        netdebug::update(world, &viewer);
        play(world, &events, viewer.jumped);
        let view = ReplayView {
            follow: viewer.follow.and_then(|key| viewer.playback.rider(key)),
            jumped: viewer.jumped,
            quiet: !viewer.playing || viewer.speed != NORMAL,
        };
        world.insert_resource(view);
        viewer.jumped = false;
    });
}

/// The shown tick as components, and every pawn where it is drawn: between
/// this tick and the next.
fn show(world: &mut World, viewer: &mut Viewer) {
    viewer.playback.show(world, viewer.position);
    viewer
        .ahead
        .seek(viewer.playback.replay(), viewer.position + 1);
    let fraction = viewer.fraction;
    let frame = viewer.playback.cursor().frame();
    let cap = frame
        .arena
        .as_ref()
        .map_or(SimParams::DEFAULT.trail_max_length, |a| {
            a.sim.trail_max_length
        });
    for (&key, player) in &frame.players {
        let next = viewer.ahead.frame().players.get(&key);
        if let (Some(rider), Some(entity)) = (&player.rider, viewer.playback.rider(key)) {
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
        if let (Some(soldier), Some(entity)) = (&player.soldier, viewer.playback.soldier(key)) {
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
