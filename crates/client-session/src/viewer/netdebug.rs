//! Netcode debugging over the open replay: the match's client track against
//! what is shown (`citronad_replay::Compare`), the ghosts to draw and the
//! problem the playhead is on. Nothing here is a game entity.

use bevy::prelude::*;
use citronad_replay::{At, Compare, Kind, Problem, Replay, Sample, View};
use client_core::play::{ReplayGhost, ReplayGhosts};
use tracing::warn;

use super::{Viewer, ViewerCommand};

/// How long "same moment" keeps showing what a rollback replaced, in ticks.
const REPLACED_HOLD_TICKS: u32 = 60;

/// Netcode debugging's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct DebugParams {
    #[reflect(@0..=240)]
    pub replaced_hold_ticks: u32,
}

impl Default for DebugParams {
    fn default() -> Self {
        Self {
            replaced_hold_ticks: REPLACED_HOLD_TICKS,
        }
    }
}

enum Track {
    None,
    /// Read the first time the drawer opens.
    Unread(Box<Replay>),
    Read(Box<Compare>),
    Unreadable(&'static str),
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
    /// The playhead, view and hold `sample` was taken at.
    sampled: Option<(u32, View, u32)>,
}

impl NetDebug {
    pub(super) fn new(replay: &Replay, client: Option<Replay>) -> Self {
        // A client file shown on its own is its own client track.
        let client = client.or_else(|| {
            (replay.summary().kind == Kind::Client)
                .then(|| Replay::open(replay.bytes().to_vec()).ok())
                .flatten()
        });
        Self {
            open: false,
            view: View::Moment,
            track: client.map_or(Track::None, |c| Track::Unread(Box::new(c))),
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
            Track::None => Err("This replay has no client track: nothing to compare."),
            Track::Unreadable(why) => Err(why),
            Track::Unread(_) => Err("The client track is not read yet."),
        }
    }

    /// What each timeline held at the playhead.
    pub fn sample(&self) -> &Sample {
        &self.sample
    }

    /// Where the playhead is for [`Compare`].
    pub fn at(&self, viewer: &Viewer) -> At {
        match self.compare() {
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
        let tick = match self.view {
            View::Moment => problem.moment,
            View::Tick => problem.tick,
        };
        compare.index_of(tick, self.view)
    }

    fn read(&mut self, truth: &Replay) {
        if !matches!(self.track, Track::Unread(_)) {
            return;
        }
        let Track::Unread(client) = std::mem::replace(&mut self.track, Track::None) else {
            return;
        };
        let truth = (truth.summary().kind == Kind::Truth).then_some(truth);
        self.track = match Compare::new(*client, truth) {
            Ok(compare) => Track::Read(Box::new(compare)),
            Err(why) => {
                warn!(why, "Replay: client track not comparable");
                Track::Unreadable(why)
            }
        };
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
        let at = debug.at(viewer);
        let key = (viewer.position(), debug.view, hold);
        if debug.sampled == Some(key) {
            return;
        }
        debug.sampled = Some(key);
        let Track::Read(compare) = &mut debug.track else {
            return;
        };
        debug.sample = compare.sample(at, debug.view, hold);
        // Lines to the server's riders only where ghost and rider are of one tick.
        let lines = compare.has_truth() && debug.view == View::Tick;
        let server = |key| {
            let rider = viewer.frame().players.get(&key)?.rider.as_ref()?;
            (lines && rider.alive).then(|| Vec2::new(rider.x as f32, rider.y as f32))
        };
        world.resource_mut::<ReplayGhosts>().0 = debug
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
