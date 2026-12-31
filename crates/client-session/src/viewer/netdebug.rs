//! Netcode debugging over the open replay: the match's client track against
//! what is shown (`citronad_replay::Compare`), the ghosts to draw and the
//! problem the playhead is on. Nothing here is a game entity.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, TaskPool, block_on, poll_once};
use citronad_replay::{At, Compare, Kind, Lane, LaneKind, Problem, Replay, Sample, View};
use client_core::play::{ReplayGhost, ReplayGhosts};
use client_core::replays::ReplayStore;
use tracing::warn;

use super::{Pov, Viewer, ViewerCommand};

/// How long "same moment" keeps showing what a rollback replaced, in ticks.
const REPLACED_HOLD_TICKS: u32 = 60;

/// Netcode debugging's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct DebugParams {
    #[reflect(@0.0..=240.0)]
    pub replaced_hold_ticks: u32,
}

impl Default for DebugParams {
    fn default() -> Self {
        Self {
            replaced_hold_ticks: REPLACED_HOLD_TICKS,
        }
    }
}

/// Where the client track comes from.
enum Source {
    File(PathBuf),
    /// The shown file, a client one, is its own client track.
    Shown,
}

enum Track {
    None,
    /// Read the first time the drawer opens.
    Unread(Source),
    /// Off the main thread: a long match takes longer than a frame.
    Reading(Task<Result<Box<Compare>, &'static str>>),
    Read(Box<Compare>),
    Unreadable(&'static str),
    Scenario {
        clients: [Option<Box<Compare>>; 2],
        pov: Pov,
    },
}

/// Netcode debugging of the open replay. Present exactly while one is.
#[derive(Resource)]
pub struct NetDebug {
    open: bool,
    view: View,
    track: Track,
    sample: Sample,
    /// The problem last jumped to.
    selected: Option<usize>,
    /// The playhead, view, hold and selected problem `sample` was taken at.
    sampled: Option<(u32, View, u32, Option<usize>)>,
}

impl NetDebug {
    pub(super) fn new(replay: &Replay, client: Option<PathBuf>) -> Self {
        let source = client
            .map(Source::File)
            .or_else(|| (replay.summary().kind == Kind::Client).then_some(Source::Shown));
        Self::with_track(source.map_or(Track::None, Track::Unread))
    }

    pub(super) fn scenario(clients: [Option<Box<Compare>>; 2]) -> Self {
        Self::with_track(Track::Scenario {
            clients,
            pov: Pov::Server,
        })
    }

    fn with_track(track: Track) -> Self {
        Self {
            open: false,
            view: View::Moment,
            track,
            sample: Sample::default(),
            selected: None,
            sampled: None,
        }
    }

    pub fn open(&self) -> bool {
        self.open
    }

    pub fn view(&self) -> View {
        self.view
    }

    /// The two tracks side by side; else why there is nothing to compare.
    pub fn compare(&self) -> Result<&Compare, &'static str> {
        match &self.track {
            Track::Read(compare) => Ok(compare),
            Track::Scenario { clients, pov } => pov
                .slot()
                .and_then(|slot| clients[slot].as_deref())
                .ok_or("Select client A or B to compare it with the server."),
            Track::None => Err("This replay has no client track: nothing to compare."),
            Track::Unreadable(why) => Err(why),
            Track::Unread(_) | Track::Reading(_) => Err("Reading the client track..."),
        }
    }

    /// What each timeline held at the playhead.
    pub fn sample(&self) -> &Sample {
        &self.sample
    }

    /// Where the playhead is for [`Compare`].
    pub fn at(&self, viewer: &Viewer) -> At {
        match self.compare() {
            Ok(compare) if viewer.pov() != Pov::Server && self.view == View::Moment => compare
                .client_record(viewer.tick())
                .map_or(At::Server(viewer.tick()), At::Record),
            Ok(compare) if compare.has_truth() => At::Server(viewer.tick()),
            _ => At::Record(viewer.position()),
        }
    }

    /// The problem last jumped to, while the playhead is still on it.
    pub fn selected(&self, viewer: &Viewer) -> Option<(usize, Problem)> {
        let compare = self.compare().ok()?;
        let index = self.selected?;
        let problem = *compare.problems().get(index)?;
        (self.playhead_of(compare, problem) == Some(viewer.position())).then_some((index, problem))
    }

    fn playhead_of(&self, compare: &Compare, problem: Problem) -> Option<u32> {
        compare.position_of(&problem, self.view)
    }

    /// Start reading the client track, once.
    fn read(&mut self, shown: &Replay) {
        if !matches!(self.track, Track::Unread(_)) {
            return;
        }
        let Track::Unread(source) = std::mem::replace(&mut self.track, Track::None) else {
            return;
        };
        let shown = shown.clone();
        let read = async move {
            let (client, truth) = match source {
                Source::Shown => (shown, None),
                Source::File(path) => {
                    let client = ReplayStore::open(&path).map_err(|error| {
                        warn!(%error, "Replay: client track not read");
                        "The client track of this replay cannot be read."
                    })?;
                    (
                        client,
                        (shown.summary().kind == Kind::Truth).then_some(shown),
                    )
                }
            };
            Compare::new(client, truth.as_ref())
                .map(Box::new)
                .inspect_err(|why| warn!(why, "Replay: client track not comparable"))
        };
        self.track =
            Track::Reading(AsyncComputeTaskPool::get_or_init(TaskPool::default).spawn(read));
    }

    /// Take the finished read.
    fn poll(&mut self) {
        let Track::Reading(task) = &mut self.track else {
            return;
        };
        if let Some(read) = block_on(poll_once(task)) {
            self.track = match read {
                Ok(compare) => Track::Read(compare),
                Err(why) => Track::Unreadable(why),
            };
        }
    }

    /// The problem to jump to from the playhead, and its playhead.
    fn next_problem(&self, viewer: &Viewer, direction: i32) -> Option<(usize, u32)> {
        let compare = self.compare().ok()?;
        let at = |index: usize| {
            let problem = *compare.problems().get(index)?;
            Some((index, self.playhead_of(compare, problem)?))
        };
        let count = compare.problems().len();
        match (self.selected(viewer), direction > 0) {
            (Some((index, _)), true) => (index + 1..count).find_map(at),
            (Some((index, _)), false) => (0..index).rev().find_map(at),
            (None, true) => (0..count)
                .filter_map(at)
                .find(|&(_, p)| p > viewer.position()),
            (None, false) => (0..count)
                .rev()
                .filter_map(at)
                .find(|&(_, p)| p < viewer.position()),
        }
    }
}

pub(super) fn apply(world: &mut World, viewer: &mut Viewer, command: ViewerCommand) {
    let Some(mut debug) = world.get_resource_mut::<NetDebug>() else {
        return;
    };
    match command {
        ViewerCommand::Pov(_)
            if let Track::Scenario { pov, .. } = &mut debug.track
                && *pov != viewer.pov() =>
        {
            *pov = viewer.pov();
            debug.selected = None;
            debug.sampled = None;
            debug.sample = Sample::default();
        }
        ViewerCommand::Debug => {
            debug.open = !debug.open;
            if debug.open {
                debug.read(viewer.replay());
            }
        }
        ViewerCommand::DebugView if debug.open => {
            // Stay on the selected problem: its playhead differs per view.
            let selected = debug.selected(viewer);
            debug.view = match debug.view {
                View::Moment => View::Tick,
                View::Tick => View::Moment,
            };
            if let Some((_, problem)) = selected
                && let Ok(compare) = debug.compare()
                && let Some(position) = debug.playhead_of(compare, problem)
            {
                viewer.seek(position);
            }
        }
        ViewerCommand::Problem(direction) if debug.open => {
            if let Some((index, position)) = debug.next_problem(viewer, direction) {
                debug.selected = Some(index);
                viewer.seek(position);
                viewer.playing = false;
            }
        }
        _ => {}
    }
}

/// Sample the timelines at the playhead and place the ghosts.
pub(super) fn update(world: &mut World, viewer: &Viewer) {
    let hold = world.resource::<DebugParams>().replaced_hold_ticks;
    world.resource_scope(|world, mut debug: Mut<NetDebug>| {
        let debug = &mut *debug;
        if !debug.open {
            debug.sampled = None;
            world.resource_mut::<ReplayGhosts>().0.clear();
            return;
        }
        debug.poll();
        let at = debug.at(viewer);
        let focus = debug.selected(viewer).map(|(index, _)| index);
        let key = (viewer.position(), debug.view, hold, focus);
        if debug.sampled == Some(key) {
            return;
        }
        let compare = match &mut debug.track {
            Track::Read(compare) => Some(compare.as_mut()),
            Track::Scenario { clients, pov } => {
                pov.slot().and_then(|slot| clients[slot].as_deref_mut())
            }
            _ => None,
        };
        let mut ghosts = world.resource_mut::<ReplayGhosts>();
        let Some(compare) = compare else {
            ghosts.0.clear();
            return;
        };
        debug.sampled = Some(key);
        debug.sample = if debug.view == View::Moment && !viewer.pov_available() {
            let mut sample = Sample::default();
            sample.lanes[LaneKind::Server as usize] = Lane {
                tick: Some(viewer.tick()),
                offset: Some(0.0),
            };
            sample
        } else {
            compare.sample(at, debug.view, hold, focus)
        };
        // Lines to the server's riders only where ghost and rider are of one tick.
        let lines = compare.has_truth() && debug.view == View::Tick;
        let server = |key| {
            let rider = viewer.truth_frame().players.get(&key)?.rider.as_ref()?;
            (lines && rider.alive).then(|| Vec2::new(rider.x as f32, rider.y as f32))
        };
        ghosts.0 = debug
            .sample
            .ghosts
            .iter()
            .map(|ghost| ReplayGhost {
                server: server(ghost.player),
                ghost: ghost.clone(),
            })
            .collect();
    });
}
