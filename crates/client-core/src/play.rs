//! What the client shows, whatever feeds it: the rider that is "me", whether a
//! game is on screen, and the lightweight shared views, thresholds and events
//! that decouple gameplay, session, rendering, UI and audio.
//!
//! Two sources feed a game: an online session (Lightyear) or a local game
//! (`local`, the `game` crate running in this world). The readers below do
//! not know which.

use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use shared::protocol::KillLine;
use shared::{Arena, SimParams};

use crate::theme::{RUBBER_AMBER_MAX, RUBBER_RED_MAX};

/// A rider first seen with less trail than this has just spawned (as opposed
/// to one already racing when we connected): only those get a rezz ring and
/// rezz cue.
pub const FRESH_SPAWN_TRAIL: f32 = 100.0;

/// Shared visual/audio thresholds, as a resource so the workbench edits both
/// visuals (`render/hud`, `render/fx`) and audio (`audio/cue`, `audio/music`)
/// live from one place.
#[derive(Resource, Reflect, Clone, Copy, Debug, PartialEq)]
pub struct PlayThresholds {
    #[reflect(@0.0..=1.0)]
    pub rubber_red_max: f32,
    #[reflect(@0.0..=1.0)]
    pub rubber_amber_max: f32,
    #[reflect(@0.0..=500.0)]
    pub fresh_spawn_trail: f32,
}

impl Default for PlayThresholds {
    fn default() -> Self {
        Self {
            rubber_red_max: RUBBER_RED_MAX,
            rubber_amber_max: RUBBER_AMBER_MAX,
            fresh_spawn_trail: FRESH_SPAWN_TRAIL,
        }
    }
}

/// What the rest of the client needs to know about the connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionPhase {
    #[default]
    Offline,
    Connecting,
    Synchronizing,
    Playing,
    Disconnecting,
}

/// Read-only mirror of `connection::Session`, kept in step by `connection` so
/// `play`, `audio`, `look`, `stats`, `local_scan` and `chat` do not import
/// `Session`.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionSnapshot {
    pub phase: ConnectionPhase,
    /// An admitted session ended for a reason other than the player's.
    pub lost: bool,
    /// The client entity once the hello has been queued on it (any phase from
    /// `Handshaking` to `Playing`).
    pub hello_link: Option<Entity>,
}

impl SessionSnapshot {
    pub fn phase(&self) -> ConnectionPhase {
        self.phase
    }

    pub fn lost(&self) -> bool {
        self.lost
    }

    pub fn hello_link(&self) -> Option<Entity> {
        self.hello_link
    }
}

/// Triggered to end any running local game (tutorial or practice) before
/// starting an online connection or leaving from the menu.
#[derive(Event, Clone, Copy, Debug)]
pub struct StopLocalGame;

/// Ordering between session lifecycle updates and `PlayMode`/`OnScreen`
/// transitions in `PreUpdate`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaySet {
    Session,
    Mode,
}

/// The rider this client controls. Inserted next to `InputMarker` by
/// `attach_local_input` online and at spawn by a local game. Exactly one
/// rider carries it, so a query for "my rider" is `With<LocalRider>`.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct LocalRider;

/// The soldier this client controls (`docs/specs/gameplay/soldier.md`).
/// Inserted next to `InputMarker` by `attach_local_input` online and when the
/// local game's human goes on foot. At most one soldier carries it, alive or
/// fallen: "is my soldier alive" is [`FirstPerson::active`].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct LocalSoldier;

/// The first-person view of the local soldier (SOL-2). The session's input
/// writes it every frame (the aim follows the mouse at frame rate, never the
/// tick), the window glue writes [`FirstPerson::pointer_free`]; the camera,
/// the HUD and the cursor read it.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct FirstPerson {
    /// The local soldier while it lives: the view is first-person.
    pub soldier: Option<Entity>,
    /// The game has the mouse and the walk keys: a soldier lives and neither
    /// the menu nor the chat has the input.
    pub engaged: bool,
    /// The window shows a free cursor, so mouse motion and clicks are the
    /// desktop's or the page's, not the aim's. Written by the window glue; a
    /// headless client has none and leaves it `false`.
    pub pointer_free: bool,
    /// Where the view looks, in radians: yaw counterclockwise from +X, pitch
    /// up from the floor (the units of `shared::Aim`).
    pub yaw: f32,
    pub pitch: f32,
}

impl FirstPerson {
    /// The local soldier lives: the camera is first-person.
    pub fn active(&self) -> bool {
        self.soldier.is_some()
    }

    /// The mouse aims and fires: engaged, and the cursor is captured.
    pub fn aiming(&self) -> bool {
        self.engaged && !self.pointer_free
    }

    /// The unit direction of the view, Z up.
    pub fn forward(&self) -> Vec3 {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        Vec3::new(cos_yaw * cos_pitch, sin_yaw * cos_pitch, sin_pitch)
    }
}

/// Where a soldier is drawn this frame (smoothed between ticks for a soldier
/// this world steps, interpolated for the others) and which way it faces.
/// Produced by `render`, read by the draw systems and the name tags.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderedSoldier {
    pub position: Vec2,
    /// Radians counterclockwise from +X.
    pub yaw: f32,
}

/// A shot was fired, once per shot, for its tracer (online from the server's
/// `ShotFired`, local from the game's shot log). Render reads it.
#[derive(Message, Clone, Copy, Debug)]
pub struct ShotSeen(pub shared::protocol::ShotFired);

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
    /// A saved replay writes the world (`client_session::viewer`); [`ReplayView`]
    /// is present.
    Replay,
}

/// What the rest of the client reads of the open replay. Present exactly while
/// one is open (`client_session::viewer` inserts, writes and removes it).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct ReplayView {
    /// The rider the camera follows.
    pub follow: Option<Entity>,
    /// The playhead moved by a seek or a step this frame: draw the new state
    /// as it is, with no easing and no one-off effect.
    pub jumped: bool,
    /// Paused, or not at normal speed: gameplay sounds stay silent.
    pub quiet: bool,
}

impl ReplayView {
    /// Gameplay one-offs (sounds, bursts) are dropped this frame.
    pub fn hushed(view: Option<&Self>) -> bool {
        view.is_some_and(|view| view.jumped || view.quiet)
    }
}

/// Which local game runs. Present exactly while one does (`local::start_*`
/// inserts it, `local::stop` removes it).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalKind {
    Tutorial,
    Practice,
}

/// Whether a game is on screen: a local game, a replay, or an online session
/// that is `Playing` ([`GameView::live`]). The menu closes on entering `Game` and opens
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
    session: Res<SessionSnapshot>,
    local: Option<Res<LocalKind>>,
    replay: Option<Res<ReplayView>>,
    shown: Res<State<OnScreen>>,
    mut next: ResMut<NextState<OnScreen>>,
) {
    let playing = session.phase == ConnectionPhase::Playing;
    let wanted = if local.is_some() || replay.is_some() || playing {
        OnScreen::Game
    } else {
        OnScreen::Nothing
    };
    if *shown.get() != wanted {
        next.set(wanted);
    }
}

/// Keep [`PlayMode`] at `Online` while a session exists and `Idle` otherwise.
/// A local game (`LocalKind` present) or a replay (`ReplayView`) owns the
/// state: only their modules write it.
pub fn follow_session(
    session: Res<SessionSnapshot>,
    local: Option<Res<LocalKind>>,
    replay: Option<Res<ReplayView>>,
    mode: Res<State<PlayMode>>,
    mut next: ResMut<NextState<PlayMode>>,
) {
    if local.is_some() || replay.is_some() {
        return;
    }
    let wanted = if session.phase == ConnectionPhase::Offline {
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
    app.init_resource::<SessionSnapshot>();
    app.init_resource::<PlayThresholds>();
    app.init_state::<PlayMode>();
    app.init_state::<OnScreen>();
    app.configure_sets(PreUpdate, (PlaySet::Session, PlaySet::Mode).chain());
    // After the session's own PreUpdate systems; `StateTransition` runs right
    // after `PreUpdate`, so the new mode holds before the fixed ticks.
    app.add_systems(
        PreUpdate,
        (follow_session, follow_game).in_set(PlaySet::Mode),
    );
}

/// Read-only view of the running game for the in-game UI: callers ask this
/// instead of reading `Session::phase()`.
#[derive(SystemParam)]
pub struct GameView<'w> {
    session: Res<'w, SessionSnapshot>,
    mode: Option<Res<'w, State<PlayMode>>>,
    time: Option<Res<'w, Time<Virtual>>>,
    replay: Option<Res<'w, ReplayView>>,
}

impl GameView<'_> {
    /// A game is shown: a local game, a replay, or an online session that is
    /// `Playing`.
    pub fn live(&self) -> bool {
        self.local() || self.replaying() || self.session.phase == ConnectionPhase::Playing
    }

    /// A replay is on screen: nothing is being played.
    pub fn replaying(&self) -> bool {
        self.replay.is_some()
    }

    /// The game on screen runs in this client (tutorial, practice).
    pub fn local(&self) -> bool {
        self.mode
            .as_ref()
            .is_some_and(|mode| *mode.get() == PlayMode::Local)
    }

    /// A local game whose clock is stopped (the menu is open), or a replay
    /// that does not run at normal speed. Online play never pauses.
    pub fn paused(&self) -> bool {
        self.replay.as_ref().is_some_and(|replay| replay.quiet)
            || (self.local() && self.time.as_ref().is_some_and(|time| time.is_paused()))
    }
}

/// The player is in a tutorial: the match HUD (round bar, death panel) and fog
/// are hidden.
#[derive(SystemParam)]
pub struct TutorialView<'w> {
    kind: Option<Res<'w, LocalKind>>,
}

impl TutorialView<'_> {
    pub fn active(&self) -> bool {
        self.kind.as_deref() == Some(&LocalKind::Tutorial)
    }
}

/// The room's physics as HUD, debug and audio scale by it: the replicated
/// `SimParams` of the arena, the compiled defaults before it has arrived.
pub fn room_physics(arena: &Query<&SimParams, With<Arena>>) -> SimParams {
    arena.single().copied().unwrap_or_default()
}

/// Rubber fraction clamped to [0, 1] of the room's `base_rubber`.
pub fn rubber_fraction(rubber: f32, base_rubber: f32) -> f32 {
    (rubber / base_rubber).clamp(0.0, 1.0)
}

/// A rider as one client timeline had it, drawn over the replay (netcode
/// debugging). Never a game entity: camera, HUD, audio and fog ignore it.
#[derive(Clone, Debug)]
pub struct ReplayGhost {
    pub ghost: citronad_replay::Ghost,
    /// Where the server had this rider, to join the two.
    pub server: Option<Vec2>,
}

pub use citronad_replay::GhostKind;

/// How ghosts look, as a resource so the workbench can edit it. Colors are
/// sRGB; a height is how far above the plane a kind is drawn, so that ghosts
/// on one line stay apart.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct GhostParams {
    pub predicted: Vec3,
    pub replaced: Vec3,
    pub drawn: Vec3,
    pub received: Vec3,
    pub corrected: Vec3,
    #[reflect(@0.5..=12.0)]
    pub line_width: f32,
    /// Radius of a ghost's head marker, in world units.
    #[reflect(@0.5..=20.0)]
    pub head_radius: f32,
    /// Height of a ghost's trail: on the top edge of the wall it matches.
    #[reflect(@0.0..=60.0)]
    pub trail_height: f32,
    /// Height of its head marker: on the body of the rider it matches, so that
    /// a ghost at distance 0 does not float off it in perspective.
    #[reflect(@0.0..=60.0)]
    pub head_height: f32,
    /// How much of a ghost's trail is drawn behind its head, in world units.
    #[reflect(@10.0..=2000.0)]
    pub trail_length: f32,
}

impl Default for GhostParams {
    fn default() -> Self {
        Self {
            predicted: PREDICTED_RGB,
            replaced: REPLACED_RGB,
            drawn: DRAWN_RGB,
            received: RECEIVED_RGB,
            corrected: CORRECTED_RGB,
            line_width: GHOST_LINE_WIDTH,
            head_radius: GHOST_HEAD_RADIUS,
            trail_height: GHOST_TRAIL_HEIGHT,
            head_height: GHOST_HEAD_HEIGHT,
            trail_length: GHOST_TRAIL_LENGTH,
        }
    }
}

const PREDICTED_RGB: Vec3 = Vec3::new(0.2, 1.0, 0.4);
const REPLACED_RGB: Vec3 = Vec3::new(1.0, 0.2, 0.15);
const DRAWN_RGB: Vec3 = Vec3::new(1.0, 0.85, 0.1);
const RECEIVED_RGB: Vec3 = Vec3::new(1.0, 0.3, 0.95);
const CORRECTED_RGB: Vec3 = Vec3::new(0.85, 1.0, 0.9);
const GHOST_LINE_WIDTH: f32 = 3.0;
const GHOST_HEAD_RADIUS: f32 = 5.0;
const GHOST_TRAIL_HEIGHT: f32 = shared::TRAIL_HEIGHT;
const GHOST_HEAD_HEIGHT: f32 = 3.0;
const GHOST_TRAIL_LENGTH: f32 = 250.0;

impl GhostParams {
    pub fn rgb(&self, kind: GhostKind) -> Vec3 {
        match kind {
            GhostKind::Predicted => self.predicted,
            GhostKind::Replaced => self.replaced,
            GhostKind::Drawn => self.drawn,
            GhostKind::Received => self.received,
            GhostKind::Corrected => self.corrected,
        }
    }
}

/// The ghosts to draw, empty while netcode debugging is off.
#[derive(Resource, Default, Debug)]
pub struct ReplayGhosts(pub Vec<ReplayGhost>);

/// Riders the fog mask shows this frame (present while fog is on). Split out
/// of `FogScene` so `audio` reads it without depending on `render`.
#[derive(Resource, Default, Debug)]
pub struct FogVisibility {
    seen: HashSet<Entity>,
}

impl FogVisibility {
    /// Whether some of `rider` is drawn through the fog this frame (audio:
    /// sound follows the picture).
    pub fn sees(&self, rider: Entity) -> bool {
        self.seen.contains(&rider)
    }

    /// A visibility set that shows exactly `riders`.
    pub fn seeing(riders: impl IntoIterator<Item = Entity>) -> Self {
        Self {
            seen: riders.into_iter().collect(),
        }
    }

    pub fn clear(&mut self) {
        self.seen.clear();
    }

    pub fn extend(&mut self, riders: impl IntoIterator<Item = Entity>) {
        self.seen.extend(riders);
    }
}

/// What gets drawn for a rider this frame (smoothed render pose). Produced by
/// `render/smooth`, read by draw systems and audio.
#[derive(Component, Default)]
pub struct Rendered {
    pub head: Vec2,
    pub trail: Vec<Vec2>,
}

impl Rendered {
    /// Whether the pose can be drawn: a room tuned to nonsense (a zero grind
    /// offset, say) replicates NaN riders, and what is drawn from them must
    /// skip them instead of feeding NaN to the cameras and the meshes.
    pub fn is_finite(&self) -> bool {
        self.head.is_finite() && self.trail.iter().all(|p| p.is_finite())
    }

    /// Unit heading along the last non-degenerate trail segment, so the nose
    /// follows the head round a corner; `fallback` when the trail has none.
    pub fn heading(&self, fallback: Vec2) -> Vec2 {
        self.trail
            .windows(2)
            .rev()
            .find_map(|pair| (pair[1] - pair[0]).try_normalize())
            .unwrap_or(fallback)
    }
}

/// The point of the plane the world cameras look at, eased by `follow_player`.
/// Read it for "the view centre", never a camera's transform.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraFocus(pub Vec2);

/// The roll of the world cameras, in radians (0 = north up).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraAngle(pub f32);

/// Read-only view of who the dead local rider is watching (written by
/// `client-render::spectate`, read by `client-audio` and `client-ui::death`).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpectatorView {
    pub target: Option<Entity>,
    pub active: bool,
    /// Living riders the turn keys can switch between.
    pub watchable: usize,
}

/// Physical pixel rectangle `(position, size)` of the Look screen's preview
/// hole, written by `menu` and rendered by `render`.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LookPreviewViewport(pub Option<(UVec2, UVec2)>);

/// Active tutorial goal rectangle in world coordinates, written by `tutorial`
/// and drawn by `render`.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct TutorialGoal(pub Option<Rect>);

/// Which menu screen is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuScreen {
    #[default]
    Main,
    Settings,
    /// Color and shape of the player's rider.
    Look,
    /// Volumes and mute (legacy Settings sub-screen).
    Audio,
    Rooms,
    /// Desktop-only embedded server hosting (presets + local TOML configs).
    Host,
    /// Ranked standings.
    Leaderboard,
    /// The saved replays.
    Replays,
}

#[derive(Resource)]
pub struct MenuState {
    pub open: bool,
    pub block_this_frame: bool,
    pub screen: MenuScreen,
}

impl Default for MenuState {
    fn default() -> Self {
        Self {
            open: true,
            block_this_frame: true,
            screen: MenuScreen::Main,
        }
    }
}

impl MenuState {
    pub fn captures_input(&self) -> bool {
        self.open || self.block_this_frame
    }

    /// Escape with nothing to cancel: one screen back. From the main screen it
    /// closes the menu while a game is on screen (`playing`: an online match or
    /// a local game) and does nothing otherwise; a closed menu opens on the
    /// main screen.
    pub fn back(&mut self, playing: bool) {
        if !self.open {
            self.open = true;
            self.screen = MenuScreen::Main;
            return;
        }
        match self.screen {
            MenuScreen::Audio => self.screen = MenuScreen::Settings,
            MenuScreen::Settings
            | MenuScreen::Look
            | MenuScreen::Rooms
            | MenuScreen::Host
            | MenuScreen::Leaderboard
            | MenuScreen::Replays => {
                self.screen = MenuScreen::Main;
            }
            MenuScreen::Main => self.open = !playing,
        }
    }
}

pub fn begin_input_frame(mut menu: ResMut<MenuState>) {
    menu.block_this_frame = false;
}

/// A menu moment that makes a sound (`audio` turns it into a cue).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiSound {
    /// The selection moved (keys or hover).
    Move,
    /// An action row was applied.
    Confirm,
    /// One screen back, or a cancel.
    Back,
    /// A choice was picked.
    Toggle,
}

/// Whether the player is composing a chat message, and what they typed so far.
#[derive(Resource, Default)]
pub struct ChatState {
    pub typing: bool,
    pub buffer: String,
    /// A chat key was handled this frame; the turn keys must ignore it (the
    /// frame that closes the box would otherwise leak its keys into the game).
    pub swallow_this_frame: bool,
}

impl ChatState {
    pub fn captures_input(&self) -> bool {
        self.typing || self.swallow_this_frame
    }

    pub fn close(&mut self) {
        self.typing = false;
        self.buffer.clear();
    }
}

/// A kill line just entered the log, once per line (online from the server's
/// feed, local from the game's own). Audio reads it.
#[derive(Message)]
pub struct KillNotice(pub KillLine);

/// A player chat message (not a kill-feed line) just arrived. Audio reads it.
#[derive(Message, Clone, Copy, Debug)]
pub struct ChatReceived;

/// The own rider's turn just taken from the key queue, once per accepted press
/// (never from a rollback replay). Audio's click reads it.
#[derive(Message, Clone, Copy, Debug)]
pub struct TurnPlayed;

/// The server or local game refused a respawn request. Audio reads it.
#[derive(Message, Clone, Copy, Debug)]
pub struct RespawnRefused;

/// What the menu shows of the hosted server.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub enum HostView {
    #[default]
    Stopped,
    Starting,
    Running {
        port: u16,
    },
    Failed(String),
    Stopping,
}

/// What the "Host a server" button does when pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostAction {
    Start,
    Stop,
}

/// The host buttons for one [`HostView`]: caption and action of the first one
/// (`None`: disabled), the port "Join my server" dials, and a status line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPanel {
    pub caption: &'static str,
    pub action: Option<HostAction>,
    pub join_port: Option<u16>,
    pub line: Option<String>,
}

impl HostView {
    pub fn panel(&self) -> HostPanel {
        let (caption, action, join_port, line) = match self {
            Self::Stopped => ("Host a server", Some(HostAction::Start), None, None),
            Self::Starting => ("Starting server...", None, None, None),
            Self::Running { port } => (
                "Stop server",
                Some(HostAction::Stop),
                Some(*port),
                Some(format!("Hosting on port {port}")),
            ),
            Self::Failed(reason) => (
                "Host a server",
                Some(HostAction::Start),
                None,
                Some(format!("Server failed: {reason}")),
            ),
            Self::Stopping => ("Stopping server...", None, None, None),
        };
        HostPanel {
            caption,
            action,
            join_port,
            line,
        }
    }
}

/// Menu-to-host commands so `menu` does not depend on `host::HostState`.
#[derive(Message, Clone, Debug, PartialEq)]
pub enum HostCommand {
    /// `room`: a preset's or saved config's TOML text; `None` for the local-play rules.
    Start {
        hz: f64,
        room: Option<String>,
    },
    Stop,
    JoinedOwn,
}

/// Net left/right presses made while the local rider is dead (right is +1),
/// for the spectator to switch rider with. The presses still queue as turns:
/// a death the prediction takes back must not swallow them.
#[derive(Resource, Default, Debug)]
pub struct SpectateSteps(pub i32);

/// The game took the screen (online or local): the menu steps out of the way.
/// Blocks this frame so the key that started the game does not also open chat.
fn close_over_game(mut menu: ResMut<MenuState>) {
    menu.open = false;
    menu.block_this_frame = true;
}

/// The game left the screen (ended, or lost): the menu opens on Main, where
/// the status says why.
fn open_on_main(mut menu: ResMut<MenuState>) {
    menu.open = true;
    menu.screen = MenuScreen::Main;
}

/// The menu closing over a game and opening when it leaves: the part of the
/// menu a headless client (`nettest`) needs too.
pub fn add_menu_follow(app: &mut App) {
    app.add_systems(OnEnter(OnScreen::Game), close_over_game);
    app.add_systems(OnExit(OnScreen::Game), open_on_main);
}

/// Fallback label when a player's name is empty (pre-replication).
const FALLBACK_NAME: &str = "Player";

/// What every display of a rider reads of its player: name, look and
/// standing. A rider names its player ([`shared::PawnOf`]); the player may
/// arrive a little after it, and a reader then draws the defaults. A soldier
/// names its player too ([`shared::SoldierOf`]): the `soldier_*` methods.
#[derive(SystemParam)]
pub struct RiderPlayers<'w, 's> {
    riders: Query<'w, 's, &'static shared::PawnOf>,
    soldiers: Query<'w, 's, &'static shared::SoldierOf>,
    players: Query<
        'w,
        's,
        (&'static shared::Profile, Option<&'static shared::Standing>),
        With<shared::Player>,
    >,
}

impl RiderPlayers<'_, '_> {
    /// The player `rider` belongs to.
    pub fn player(&self, rider: Entity) -> Option<Entity> {
        self.riders.get(rider).ok().map(|of| of.0)
    }

    /// The profile and standing of `rider`'s player.
    pub fn of(&self, rider: Entity) -> Option<(&shared::Profile, Option<&shared::Standing>)> {
        self.players.get(self.player(rider)?).ok()
    }

    /// The profile of `rider`'s player.
    pub fn profile(&self, rider: Entity) -> Option<&shared::Profile> {
        self.of(rider).map(|(profile, _)| profile)
    }

    /// The standing of `rider`'s player.
    pub fn standing(&self, rider: Entity) -> Option<&shared::Standing> {
        self.of(rider).and_then(|(_, standing)| standing)
    }

    /// The color (packed RGB) to draw `rider` in: its player's, in its team's
    /// band; the default look while the player has not arrived.
    pub fn color(&self, colors: &crate::team::RiderColors, rider: Entity) -> u32 {
        tinted(colors, self.of(rider))
    }

    /// The profile and standing of `soldier`'s player.
    pub fn soldier_of(
        &self,
        soldier: Entity,
    ) -> Option<(&shared::Profile, Option<&shared::Standing>)> {
        let player = self.soldiers.get(soldier).ok()?.0;
        self.players.get(player).ok()
    }

    /// The color (packed RGB) to draw `soldier` in, as [`Self::color`].
    pub fn soldier_color(&self, colors: &crate::team::RiderColors, soldier: Entity) -> u32 {
        tinted(colors, self.soldier_of(soldier))
    }
}

/// A player's color in its team's band, the default look without a player.
fn tinted(
    colors: &crate::team::RiderColors,
    player: Option<(&shared::Profile, Option<&shared::Standing>)>,
) -> u32 {
    match player {
        Some((profile, standing)) => colors.of(profile, standing),
        None => colors.of(&shared::Profile::default(), None),
    }
}

/// The name to show for a player: its own, or a fallback while it has not
/// replicated.
pub fn shown_name(profile: &shared::Profile) -> &str {
    if profile.name.is_empty() {
        FALLBACK_NAME
    } else {
        profile.name.as_str()
    }
}

/// Env var gating the bot debug overlay (mirrors the server writer).
pub const BOT_DEBUG_ENV: &str = "CITRONAD_BOT_DEBUG";

/// Bot debug overlay gate, read once at startup (shared between 3D gizmos in
/// `client-render` and the egui panel in `client-ui`).
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct DebugOverlay {
    pub enabled: bool,
}

impl DebugOverlay {
    /// Read config from process environment.
    pub fn from_env() -> Self {
        Self::from_map(&crate::platform::env_var)
    }

    /// Test seam: read config from any key-value lookup.
    pub fn from_map(get: &dyn Fn(&str) -> Option<String>) -> Self {
        Self {
            enabled: get(BOT_DEBUG_ENV).is_some_and(|v| is_truthy(&v)),
        }
    }
}

/// Truthy values: `1` / `true` / `yes` (case-insensitive, padded).
pub fn is_truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes"
    )
}

/// Human label for a `MODE_*` id.
pub fn mode_name(mode: u8) -> &'static str {
    match mode {
        shared::MODE_ESCAPE => "Escape",
        shared::MODE_SURVIVAL => "Survival",
        shared::MODE_ATTACK => "Attack",
        shared::MODE_EXPLORE => "Explore",
        _ => "Unknown",
    }
}

/// What a bot is after, as the debug overlay reads it: `BREACH · inside`,
/// `GUARD · intercept Ghost`. `target` is the name of its `goal_target`.
pub fn goal_label(goal: u8, phase: u8, target: Option<&str>) -> String {
    let goal = match goal {
        shared::GOAL_FIGHT => "FIGHT",
        shared::GOAL_DRAW => "DRAW",
        shared::GOAL_HOLD => "HOLD",
        shared::GOAL_GUARD => "GUARD",
        shared::GOAL_BREACH => "BREACH",
        _ => "?",
    };
    let phase = match phase {
        shared::PHASE_APPROACH => Some("approach"),
        shared::PHASE_KEEP | shared::PHASE_CONQUER => Some("inside"),
        shared::PHASE_PATROL => Some("patrol"),
        shared::PHASE_INTERCEPT => Some("intercept"),
        shared::PHASE_DEFEND => Some("defend"),
        _ => None,
    };
    let detail: Vec<&str> = phase.into_iter().chain(target).collect();
    if detail.is_empty() {
        goal.to_owned()
    } else {
        format!("{goal} · {}", detail.join(" "))
    }
}

/// Pick the alive debug bot nearest the anchor (local rider, else camera).
/// Pure so tests skip the Bevy queries.
pub fn select_debug_bot(anchor: Vec2, bots: &[(Entity, Vec2)]) -> Option<Entity> {
    bots.iter()
        .min_by(|(_, a), (_, b)| {
            anchor
                .distance_squared(*a)
                .total_cmp(&anchor.distance_squared(*b))
        })
        .map(|(entity, _)| *entity)
}

/// The rider this client controls.
pub type LocalPawn = (With<shared::Rider>, With<LocalRider>);

/// A bot's rider with a debug snapshot.
pub type DebugBot = (With<shared::Rider>, With<shared::BotDebug>);

/// Resolve the bot-debug selection anchor: local rider, else the camera focus.
pub fn debug_anchor(locals: &Query<&Rendered, LocalPawn>, camera: CameraFocus) -> Vec2 {
    locals.iter().next().map_or(camera.0, |pos| pos.head)
}
