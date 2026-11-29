//! What the client shows, whatever feeds it: the rider that is "me" and
//! whether a game is on screen.
//!
//! Two sources feed a game: an online session (Lightyear) or a local game
//! (`local`, the `game` crate running in this world). The readers below do
//! not know which.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::connection::{ConnectionPhase, Session};

/// The rider this client controls. Inserted next to `InputMarker` by
/// `attach_local_input` online and at spawn by a local game. Exactly one
/// rider carries it, so a query for "my rider" is `With<LocalRider>`.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct LocalRider;

/// What feeds the game on screen.
#[derive(States, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PlayMode {
    /// No game: the menu, or a session still being set up offline.
    #[default]
    Idle,
    /// A Lightyear session exists (connecting, synchronizing, playing,
    /// leaving); [`follow_session`] keeps it so.
    Online,
    /// The `game` crate runs in this world (`local`); [`LocalKind`] says which.
    Local,
}

/// Which local game runs. Present exactly while one does (`local::start_*`
/// inserts it, `local::stop` removes it).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalKind {
    Tutorial,
    Practice,
}

/// Whether a game is on screen: a local game, or an online session that is
/// `Playing` ([`GameView::live`]). The menu closes on entering `Game` and opens
/// on leaving it; other systems may hang their own `OnEnter`/`OnExit` on it.
#[derive(States, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OnScreen {
    #[default]
    Nothing,
    Game,
}

/// Keep [`OnScreen`] in step. Reads `LocalKind` rather than [`PlayMode`], so
/// both states change in the same transition.
pub fn follow_game(
    session: Res<Session>,
    local: Option<Res<LocalKind>>,
    shown: Res<State<OnScreen>>,
    mut next: ResMut<NextState<OnScreen>>,
) {
    let wanted = if local.is_some() || session.phase() == ConnectionPhase::Playing {
        OnScreen::Game
    } else {
        OnScreen::Nothing
    };
    if *shown.get() != wanted {
        next.set(wanted);
    }
}

/// Keep [`PlayMode`] at `Online` while a session exists and `Idle` otherwise.
/// A local game (`LocalKind` present) owns the state: only `local` writes it.
pub fn follow_session(
    session: Res<Session>,
    local: Option<Res<LocalKind>>,
    mode: Res<State<PlayMode>>,
    mut next: ResMut<NextState<PlayMode>>,
) {
    if local.is_some() {
        return;
    }
    let wanted = if session.phase() == ConnectionPhase::Offline {
        PlayMode::Idle
    } else {
        PlayMode::Online
    };
    if *mode.get() != wanted {
        next.set(wanted);
    }
}

/// The states and their followers, once (a test may add them too).
pub fn add_play_mode(app: &mut App) {
    if app.world().contains_resource::<State<PlayMode>>() {
        return;
    }
    app.init_state::<PlayMode>();
    app.init_state::<OnScreen>();
    // After the session's own PreUpdate systems; `StateTransition` runs right
    // after `PreUpdate`, so the new mode holds before the fixed ticks.
    app.add_systems(
        PreUpdate,
        (follow_session, follow_game).after(crate::connection::monitor_connection),
    );
}

/// Read-only view of the running game for the in-game UI: callers ask this
/// instead of reading `Session::phase()`.
#[derive(SystemParam)]
pub struct GameView<'w> {
    session: Res<'w, Session>,
    mode: Option<Res<'w, State<PlayMode>>>,
    time: Option<Res<'w, Time<Virtual>>>,
}

impl GameView<'_> {
    /// A game is being played and shown: a local game, or an online session
    /// that is `Playing`.
    pub fn live(&self) -> bool {
        self.local() || self.session.phase() == ConnectionPhase::Playing
    }

    /// The game on screen runs in this client (tutorial, practice).
    pub fn local(&self) -> bool {
        self.mode
            .as_ref()
            .is_some_and(|mode| *mode.get() == PlayMode::Local)
    }

    /// A local game whose clock is stopped (the menu is open). Online play
    /// never pauses.
    pub fn paused(&self) -> bool {
        self.local() && self.time.as_ref().is_some_and(|time| time.is_paused())
    }
}
