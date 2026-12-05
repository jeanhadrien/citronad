//! Game moments to sound cues. Cue systems read drawn state and messages and
//! write [`Cue`]s; they never touch seedling, so they run on a plain `World`.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use game::tutorial::{Phase, TutorialStatus};
use shared::protocol::{KillCause, RespawnOutcome};
use shared::{Arena, Drive, Life, MatchPhase, MatchStatus, Player, Profile, SimParams, SpeedMult};

use super::bank::{Bank, Music, Tiers};
use super::music::MusicDirector;
use super::{AudioSet, AudioSettings, Bus, Fader};
use crate::chat::{ChatLog, KillNotice};
use crate::connection::{ConnectionPhase, Session};
use crate::input::{RespawnUi, TurnPlayed};
use crate::menu::{MenuScreen, MenuState, UiSound};
use crate::play::{GameView, LocalRider};
use crate::render::fog::FogScene;
use crate::render::fx::WorldFxParams;
use crate::render::hud::{HudParams, room_physics, rubber_fraction};
use crate::render::smooth::Rendered;
use crate::render::spectate::Spectator;
use crate::settings::RebindState;
use crate::tutorial::TutorialView;

/// The closed list of sound moments. Each has an `[event.<name>]` table in the
/// bank; its bus is design, so it is fixed here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
pub enum Sfx {
    OwnDeath,
    Death,
    OwnRezz,
    Rezz,
    Tier,
    Turn,
    Alarm,
    Countdown,
    LastSeconds,
    Feed,
    Refused,
    Spectate,
    UiMove,
    UiConfirm,
    UiBack,
    UiToggle,
    UiError,
    MenuOpen,
    MenuClose,
    Chat,
    Join,
    Leave,
    Connect,
    Lost,
    TutorialTick,
    TutorialPass,
    TutorialFail,
    TutorialDone,
    Riser,
    Go,
    RoundWin,
    RoundLose,
    RoundDraw,
    FinalRound,
    Duel,
    MatchWin,
    MatchOver,
    Kill,
    /// The engines slider's sample: the engine loop, once.
    EnginePreview,
}

impl Sfx {
    pub const ALL: [Sfx; 39] = [
        Sfx::OwnDeath,
        Sfx::Death,
        Sfx::OwnRezz,
        Sfx::Rezz,
        Sfx::Tier,
        Sfx::Turn,
        Sfx::Alarm,
        Sfx::Countdown,
        Sfx::LastSeconds,
        Sfx::Feed,
        Sfx::Refused,
        Sfx::Spectate,
        Sfx::UiMove,
        Sfx::UiConfirm,
        Sfx::UiBack,
        Sfx::UiToggle,
        Sfx::UiError,
        Sfx::MenuOpen,
        Sfx::MenuClose,
        Sfx::Chat,
        Sfx::Join,
        Sfx::Leave,
        Sfx::Connect,
        Sfx::Lost,
        Sfx::TutorialTick,
        Sfx::TutorialPass,
        Sfx::TutorialFail,
        Sfx::TutorialDone,
        Sfx::Riser,
        Sfx::Go,
        Sfx::RoundWin,
        Sfx::RoundLose,
        Sfx::RoundDraw,
        Sfx::FinalRound,
        Sfx::Duel,
        Sfx::MatchWin,
        Sfx::MatchOver,
        Sfx::Kill,
        Sfx::EnginePreview,
    ];

    /// The `[event.<name>]` key.
    pub fn name(self) -> &'static str {
        match self {
            Sfx::OwnDeath => "own_death",
            Sfx::Death => "death",
            Sfx::OwnRezz => "own_rezz",
            Sfx::Rezz => "rezz",
            Sfx::Tier => "tier",
            Sfx::Turn => "turn",
            Sfx::Alarm => "alarm",
            Sfx::Countdown => "countdown",
            Sfx::LastSeconds => "last_seconds",
            Sfx::Feed => "feed",
            Sfx::Refused => "refused",
            Sfx::Spectate => "spectate",
            Sfx::UiMove => "ui_move",
            Sfx::UiConfirm => "ui_confirm",
            Sfx::UiBack => "ui_back",
            Sfx::UiToggle => "ui_toggle",
            Sfx::UiError => "ui_error",
            Sfx::MenuOpen => "menu_open",
            Sfx::MenuClose => "menu_close",
            Sfx::Chat => "chat",
            Sfx::Join => "join",
            Sfx::Leave => "leave",
            Sfx::Connect => "connect",
            Sfx::Lost => "lost",
            Sfx::TutorialTick => "tutorial_tick",
            Sfx::TutorialPass => "tutorial_pass",
            Sfx::TutorialFail => "tutorial_fail",
            Sfx::TutorialDone => "tutorial_done",
            Sfx::Riser => "riser",
            Sfx::Go => "go",
            Sfx::RoundWin => "round_win",
            Sfx::RoundLose => "round_lose",
            Sfx::RoundDraw => "round_draw",
            Sfx::FinalRound => "final_round",
            Sfx::Duel => "duel",
            Sfx::MatchWin => "match_win",
            Sfx::MatchOver => "match_over",
            Sfx::Kill => "kill",
            Sfx::EnginePreview => "engine_preview",
        }
    }

    pub fn bus(self) -> Bus {
        use Sfx::*;
        match self {
            OwnDeath | Death | OwnRezz | Rezz | Tier | Turn | Alarm | Countdown | LastSeconds => {
                Bus::Effects
            }
            Feed | Refused | Spectate | UiMove | UiConfirm | UiBack | UiToggle | UiError
            | MenuOpen | MenuClose | Chat | Join | Leave | Connect | Lost | TutorialTick
            | TutorialPass | TutorialFail | TutorialDone => Bus::Interface,
            Riser | Go | RoundWin | RoundLose | RoundDraw | FinalRound | Duel | MatchWin
            | MatchOver | Kill => Bus::Music,
            EnginePreview => Bus::Engines,
        }
    }

    /// Stingers that wait for the next beat of the music. GO and the final
    /// round land on the round start; the riser is timed to end on it.
    pub fn on_beat(self) -> bool {
        use Sfx::*;
        matches!(
            self,
            RoundWin | RoundLose | RoundDraw | Duel | MatchWin | MatchOver | Kill
        )
    }
}

/// A request to the one-shot player. `at` is a world position (positional), else centered.
#[derive(Message, Clone, Debug, PartialEq)]
pub enum Cue {
    Play {
        sfx: Sfx,
        at: Option<Vec2>,
        pitch: f32,
    },
    /// Cut every playing `sfx` (a death the prediction took back).
    Stop(Sfx),
}

impl Cue {
    /// `sfx` centered, at its bank pitch.
    pub fn play(sfx: Sfx) -> Self {
        Cue::Play {
            sfx,
            at: None,
            pitch: 1.0,
        }
    }
}

/// The last cues and when they were asked (`Time<Real>` seconds), for the
/// workbench's log.
#[cfg(feature = "workbench")]
#[derive(Resource, Default)]
pub struct CueLog(pub std::collections::VecDeque<(f64, Cue)>);

#[cfg(feature = "workbench")]
fn log_cues(mut cues: MessageReader<Cue>, time: Res<Time<Real>>, mut log: ResMut<CueLog>) {
    const CUE_LOG_LEN: usize = 50;
    for cue in cues.read() {
        if log.0.len() == CUE_LOG_LEN {
            log.0.pop_front();
        }
        log.0.push_back((time.elapsed_secs_f64(), cue.clone()));
    }
}

pub(super) fn add_cues(app: &mut App) {
    #[cfg(feature = "workbench")]
    app.init_resource::<CueLog>()
        .add_systems(Update, log_cues.in_set(AudioSet::Play));
    app.add_message::<Cue>().add_systems(
        Update,
        (
            ui_cues,
            fader_preview,
            life_cues,
            tier_cues,
            alarm_cues,
            turn_cues,
            kill_cues,
            match_cues,
            menu_cues,
            rebind_cues,
            chat_cues,
            session_cues,
            respawn_cues,
            spectate_cues,
            tutorial_cues,
        )
            .in_set(AudioSet::Cues),
    );
}

/// The match as last seen. Stingers come from its changes, so a frame that
/// repeats it plays nothing, and `MatchStatus` is replicated, never
/// predicted: a rollback cannot replay one.
#[derive(Default)]
struct MatchEdges {
    last: Option<(u32, MatchPhase, Option<u16>)>,
    /// Most riders alive at once this round.
    peak: usize,
    /// This round came down to two riders.
    duel: bool,
}

impl MatchEdges {
    /// The stingers of `status` after the last one seen. `me`: the own
    /// rider's name; `alive`: riders alive.
    fn step(
        &mut self,
        status: &MatchStatus,
        me: Option<&str>,
        alive: usize,
        music: &Music,
    ) -> Vec<Sfx> {
        use MatchPhase::*;
        let riser_at = (music.riser_secs > 0.0).then(|| music.riser_secs.ceil() as u16);
        let won = status.winner.as_deref().is_some_and(|w| Some(w) == me);
        let key = (status.round, status.phase, status.secs_left);
        let Some(was) = self.last.replace(key) else {
            // Joined under way: nothing for what already happened.
            self.peak = alive;
            return Vec::new();
        };
        let mut out = Vec::new();
        if (was.0, was.1) != (key.0, key.1) {
            self.peak = 0;
            self.duel = false;
            match status.phase {
                Playing => {
                    out.push(Sfx::Go);
                    if status.rounds > 1 && status.round == status.rounds {
                        out.push(Sfx::FinalRound);
                    }
                }
                Intermission => out.push(match status.winner {
                    None => Sfx::RoundDraw,
                    Some(_) if won => Sfx::RoundWin,
                    Some(_) => Sfx::RoundLose,
                }),
                // No match winner is replicated: the match ends on the final
                // round's result, as the banner shows it.
                MatchOver => out.push(if won { Sfx::MatchWin } else { Sfx::MatchOver }),
                Free | Starting => {}
            }
        }
        let counting = matches!(status.phase, Starting | Intermission | MatchOver);
        if counting && was != key && riser_at.is_some() && status.secs_left == riser_at {
            out.push(Sfx::Riser);
        }
        let secs = status.secs_left.unwrap_or(0);
        if was != key {
            match status.phase {
                Starting | Intermission | MatchOver
                    if (1..=music.countdown_secs).contains(&secs) =>
                {
                    out.push(Sfx::Countdown);
                }
                Playing if (1..=music.last_secs).contains(&secs) => out.push(Sfx::LastSeconds),
                _ => {}
            }
        }
        if status.phase == Playing {
            self.peak = self.peak.max(alive);
            // shortcut: an own death the server takes back can latch it early;
            // count the own rider only once spectating if that is ever heard.
            if !self.duel && self.peak > 2 && alive == 2 {
                self.duel = true;
                out.push(Sfx::Duel);
            }
        }
        out
    }
}

/// Round and match stingers, and the duel the music director reads. None in
/// the tutorial (its match status is a constant).
fn match_cues(
    bank: Res<Bank>,
    tutorial: TutorialView,
    status: Query<&MatchStatus>,
    riders: Query<(&Life, Option<&Profile>, Has<LocalRider>), With<Player>>,
    mut edges: Local<MatchEdges>,
    mut director: ResMut<MusicDirector>,
    mut cues: MessageWriter<Cue>,
) {
    let (Ok(status), false) = (status.single(), tutorial.active()) else {
        *edges = MatchEdges::default();
        director.duel = false;
        return;
    };
    let name = riders
        .iter()
        .find(|(.., own)| *own)
        .and_then(|(_, profile, _)| profile)
        .map(|p| p.name.as_str());
    let alive = riders.iter().filter(|(life, ..)| life.alive).count();
    let music = &bank.music;
    for sfx in edges.step(status, name, alive, music) {
        let mut pitch = 1.0;
        if sfx == Sfx::Countdown {
            let step = music.countdown_secs - status.secs_left.unwrap_or(0);
            pitch = semitones(music.countdown_semitones * i32::from(step));
        }
        cues.write(Cue::Play {
            sfx,
            at: None,
            pitch,
        });
    }
    if director.duel != edges.duel {
        director.duel = edges.duel;
    }
}

/// What a rider's life did since the last frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Death,
    Rezz,
    /// Alive again in the same life: the prediction took a death back.
    Undo,
}

/// Each rider's life as last drawn, keyed by entity like `render/fx.rs`.
/// Edges come from one frame to the next, so the ticks a rollback re-runs
/// within a frame never reach them.
#[derive(Default)]
struct LifeEdges(HashMap<Entity, Life>);

impl LifeEdges {
    /// `fresh`: a short trail, so a rider first seen alive has just spawned
    /// (not one already racing when it came into view).
    fn step(&mut self, rider: Entity, life: Life, fresh: bool) -> Option<Edge> {
        let Some(was) = self.0.insert(rider, life) else {
            return (life.alive && fresh).then_some(Edge::Rezz);
        };
        match (was.alive, life.alive) {
            (true, false) => Some(Edge::Death),
            (false, true) if life.generation.is_some() && life.generation == was.generation => {
                Some(Edge::Undo)
            }
            (false, true) => Some(Edge::Rezz),
            (true, true) if life.generation != was.generation => Some(Edge::Rezz),
            _ => None,
        }
    }
}

/// How long an own death taken back waits before its derez is cut. Dead again
/// within it, it is the same death re-predicted a few ticks later, and the
/// derez plays on. Short, so a real undo is still cut within the 50 ms of the
/// design.
const UNDO_GRACE_SECS: f64 = 0.03;

/// The own rider's derez: when an undo cuts it, unless the rider dies again first.
#[derive(Default)]
struct OwnDerez {
    cut_at: Option<f64>,
}

impl OwnDerez {
    fn step(&mut self, edge: Option<Edge>, now: f64) -> Option<Cue> {
        match edge {
            Some(Edge::Death) => self
                .cut_at
                .take()
                .is_none()
                .then(|| Cue::play(Sfx::OwnDeath)),
            Some(Edge::Undo) => {
                self.cut_at = Some(now + UNDO_GRACE_SECS);
                None
            }
            Some(Edge::Rezz) => {
                self.cut_at = None;
                Some(Cue::play(Sfx::OwnRezz))
            }
            None => self
                .cut_at
                .take_if(|at| now >= *at)
                .map(|_| Cue::Stop(Sfx::OwnDeath)),
        }
    }
}

/// How long after its kill line a drawn death still matches it: longer than
/// the interpolation delay of the other riders.
const KILL_LINE_SECS: f64 = 1.0;

/// Deaths and respawns from the drawn lives. Own sounds are centered; the
/// others are placed at their head, and only heard when the fog shows them.
/// A round's survivors are retired (dead, trail gone) on the same tick as
/// the round's last crash and the break: outside a round, only a death with
/// a kill line derezzes.
fn life_cues(
    time: Res<Time<Real>>,
    fx: Res<WorldFxParams>,
    fog: Option<Res<FogScene>>,
    status: Query<&MatchStatus>,
    mut notices: MessageReader<KillNotice>,
    riders: Query<(Entity, &Rendered, &Life, Option<&Profile>, Has<LocalRider>), With<Player>>,
    mut lives: Local<LifeEdges>,
    mut own: Local<OwnDerez>,
    mut victims: Local<Vec<(String, f64)>>,
    mut cues: MessageWriter<Cue>,
) {
    let now = time.elapsed_secs_f64();
    victims.retain(|(_, at)| now - at < KILL_LINE_SECS);
    victims.extend(
        notices
            .read()
            .map(|KillNotice(line)| (line.victim.clone(), now)),
    );
    // Not in free play: an own predicted crash comes before its kill line, and
    // bots are retired there only as the last human leaves.
    let round_off = status
        .single()
        .is_ok_and(|s| !matches!(s.phase, MatchPhase::Free | MatchPhase::Playing));
    let mut own_edge = None;
    for (rider, rendered, life, profile, mine) in &riders {
        let fresh = !lives.0.contains_key(&rider)
            && shared::polyline::length(&rendered.trail) < fx.fresh_spawn_trail;
        let mut edge = lives.step(rider, *life, fresh);
        // shortcut: an own death the prediction missed counts only if its kill
        // line comes in the same frame or before; hold the edge a few frames
        // if a final crash is ever heard silent.
        let killed = || profile.is_some_and(|p| victims.iter().any(|(v, _)| *v == p.name));
        if edge == Some(Edge::Death) && round_off && !killed() {
            edge = None;
        }
        if mine {
            own_edge = edge;
            continue;
        }
        let sfx = match edge {
            Some(Edge::Death) => Sfx::Death,
            Some(Edge::Rezz) => Sfx::Rezz,
            _ => continue,
        };
        if rendered.is_finite() && fog.as_ref().is_none_or(|fog| fog.sees(rider)) {
            cues.write(Cue::Play {
                sfx,
                at: Some(rendered.head),
                pitch: 1.0,
            });
        }
    }
    if let Some(cue) = own.step(own_edge, now) {
        cues.write(cue);
    }
    lives.0.retain(|rider, _| riders.contains(*rider));
}

/// How many of the ascending `marks` the speed has passed: one more when it
/// reaches the next mark, one less only `hysteresis` below the last, so a
/// rollback's small correction around a mark changes nothing.
fn tier(level: usize, speed: f32, tiers: &Tiers) -> usize {
    let mut level = level.min(tiers.marks.len());
    while tiers.marks.get(level).is_some_and(|&mark| speed >= mark) {
        level += 1;
    }
    while level > 0 && speed < tiers.marks[level - 1] - tiers.hysteresis {
        level -= 1;
    }
    level
}

/// The own rider whooshes when its speed passes a tier upward.
fn tier_cues(
    bank: Res<Bank>,
    own: Query<(Entity, &SpeedMult, &Life), (With<Player>, With<LocalRider>)>,
    mut was: Local<Option<(Entity, usize)>>,
    mut cues: MessageWriter<Cue>,
) {
    let Ok((rider, speed, life)) = own.single() else {
        *was = None;
        return;
    };
    let before = was.filter(|w| w.0 == rider).map(|w| w.1);
    let level = tier(before.unwrap_or(0), speed.0, &bank.tiers);
    if life.alive && before.is_some_and(|before| level > before) {
        cues.write(Cue::play(Sfx::Tier));
    }
    *was = Some((rider, level));
}

/// Seconds between low-rubber beeps at `fraction` of full rubber: from the
/// first rate at the HUD's red band to the second at empty; `None` above it.
fn alarm_gap(fraction: f32, red_max: f32, rate_hz: [f32; 2]) -> Option<f64> {
    if fraction > red_max {
        return None;
    }
    let drained = if red_max > 0.0 {
        1.0 - fraction / red_max
    } else {
        1.0
    };
    let rate = rate_hz[0] + (rate_hz[1] - rate_hz[0]) * drained;
    (rate > 0.0).then(|| 1.0 / f64::from(rate))
}

/// The own rider beeps while riding under the red band. The next beep keeps
/// its time across a short climb out of the band, so rollback jitter on the
/// edge never beeps twice.
fn alarm_cues(
    time: Res<Time<Real>>,
    bank: Res<Bank>,
    hud: Res<HudParams>,
    view: GameView,
    arena: Query<&SimParams, With<Arena>>,
    own: Query<(&Drive, &Life), (With<Player>, With<LocalRider>)>,
    mut next: Local<f64>,
    mut cues: MessageWriter<Cue>,
) {
    let riding = view.live() && !view.paused();
    let Some(gap) = own
        .single()
        .ok()
        .filter(|(_, life)| life.alive && riding)
        .and_then(|(drive, _)| {
            let fraction = rubber_fraction(drive.rubber, room_physics(&arena).base_rubber);
            alarm_gap(fraction, hud.rubber_red_max, bank.alarm.rate_hz)
        })
    else {
        return;
    };
    let now = time.elapsed_secs_f64();
    if now >= *next {
        cues.write(Cue::play(Sfx::Alarm));
        *next = now + gap;
    }
}

/// Seconds between slider previews, so a drag is not a burst of sounds.
const PREVIEW_GAP_SECS: f64 = 0.25;

/// A volume moved on the open Audio screen plays a sample of its bus.
fn fader_preview(
    audio: Res<AudioSettings>,
    menu: Res<MenuState>,
    time: Res<Time<Real>>,
    mut seen: Local<Option<AudioSettings>>,
    mut last: Local<f64>,
    mut cues: MessageWriter<Cue>,
) {
    let before = seen.replace(*audio);
    let now = time.elapsed_secs_f64();
    let (true, Some(before)) = (menu.open && menu.screen == MenuScreen::Audio, before) else {
        return;
    };
    if now - *last < PREVIEW_GAP_SECS {
        return;
    }
    let Some(fader) = Fader::ALL
        .into_iter()
        .find(|&f| audio.level(f) != before.level(f))
    else {
        return;
    };
    *last = now;
    cues.write(Cue::play(match fader {
        Fader::Master | Fader::Interface => Sfx::UiMove,
        Fader::Music => Sfx::Go,
        Fader::Effects => Sfx::Death,
        Fader::Engines => Sfx::EnginePreview,
    }));
}

/// The own turn clicks once per accepted press: `TurnPlayed` comes from the key
/// queue, never from a rollback replay.
fn turn_cues(mut played: MessageReader<TurnPlayed>, mut cues: MessageWriter<Cue>) {
    for _ in played.read() {
        cues.write(Cue::play(Sfx::Turn));
    }
}

/// Semitones to a pitch ratio.
fn semitones(n: i32) -> f32 {
    2f32.powf(n as f32 / 12.0)
}

/// Every kill line ticks (no position: the feed shows riders the fog hides). A
/// kill by the own rider also chimes, one scale step higher per kill since it
/// was last dead (every round starts with the riders retired).
fn kill_cues(
    mut notices: MessageReader<KillNotice>,
    bank: Res<Bank>,
    own: Query<(&Profile, &Life), With<LocalRider>>,
    mut streak: Local<usize>,
    mut cues: MessageWriter<Cue>,
) {
    let own = own.single().ok();
    if own.is_none_or(|(_, life)| !life.alive) {
        *streak = 0;
    }
    for KillNotice(line) in notices.read() {
        cues.write(Cue::play(Sfx::Feed));
        let KillCause::Trail { killer, .. } = &line.cause else {
            continue;
        };
        if own.is_some_and(|(me, _)| &me.name == killer) {
            let scale = &bank.music.kill_scale;
            let step = scale.get((*streak).min(scale.len().saturating_sub(1)));
            *streak += 1;
            cues.write(Cue::Play {
                sfx: Sfx::Kill,
                at: None,
                pitch: semitones(step.copied().unwrap_or(0)),
            });
        }
    }
}

pub(super) fn ui_cues(mut ui: MessageReader<UiSound>, mut cues: MessageWriter<Cue>) {
    for sound in ui.read() {
        cues.write(Cue::play(match sound {
            UiSound::Move => Sfx::UiMove,
            UiSound::Confirm => Sfx::UiConfirm,
            UiSound::Back => Sfx::UiBack,
            UiSound::Toggle => Sfx::UiToggle,
        }));
    }
}

/// The menu opening or closing over a game that stays live (a game starting
/// or ending closes it without a sound).
fn menu_cues(
    menu: Res<MenuState>,
    view: GameView,
    mut was: Local<Option<bool>>,
    mut cues: MessageWriter<Cue>,
) {
    let open = view.live().then_some(menu.open);
    if let (Some(before), Some(open)) = (std::mem::replace(&mut *was, open), open)
        && before != open
    {
        cues.write(Cue::play(if open { Sfx::MenuOpen } else { Sfx::MenuClose }));
    }
}

/// A rebind error shows: the key was refused.
fn rebind_cues(
    rebind: Res<RebindState>,
    mut shown: Local<Option<String>>,
    mut cues: MessageWriter<Cue>,
) {
    if *shown != rebind.error {
        shown.clone_from(&rebind.error);
        if rebind.error.is_some() {
            cues.write(Cue::play(Sfx::UiError));
        }
    }
}

/// A line from a player (not the kill feed) arrived.
fn chat_cues(log: Res<ChatLog>, mut seen: Local<f64>, mut cues: MessageWriter<Cue>) {
    if log.0.iter().any(|e| !e.system && e.at > *seen) {
        cues.write(Cue::play(Sfx::Chat));
    }
    if let Some(last) = log.0.back() {
        *seen = seen.max(last.at);
    }
}

/// Seconds after a session starts in which arriving riders are not "joins":
/// the room's riders all appear then.
const JOIN_QUIET_SECS: f64 = 2.0;

/// Online session edges (connected, lost) and riders joining or leaving it.
fn session_cues(
    session: Res<Session>,
    time: Res<Time<Real>>,
    joined: Query<(), Added<Player>>,
    mut left: RemovedComponents<Player>,
    mut was: Local<ConnectionPhase>,
    mut since: Local<f64>,
    mut cues: MessageWriter<Cue>,
) {
    let (now, phase) = (time.elapsed_secs_f64(), session.phase());
    let before = std::mem::replace(&mut *was, phase);
    let playing = phase == ConnectionPhase::Playing;
    if playing && before != phase {
        *since = now;
        cues.write(Cue::play(Sfx::Connect));
    } else if before == ConnectionPhase::Playing && !playing && session.lost() {
        cues.write(Cue::play(Sfx::Lost));
    }
    let (joins, leaves) = (joined.iter().count(), left.read().count());
    if playing && now - *since >= JOIN_QUIET_SECS {
        if joins > 0 {
            cues.write(Cue::play(Sfx::Join));
        }
        if leaves > 0 {
            cues.write(Cue::play(Sfx::Leave));
        }
    }
}

/// The server or the local game refused a respawn request.
fn respawn_cues(respawn: Res<RespawnUi>, mut cues: MessageWriter<Cue>) {
    if respawn.is_changed()
        && respawn
            .outcome
            .is_some_and(|outcome| outcome != RespawnOutcome::Accepted)
    {
        cues.write(Cue::play(Sfx::Refused));
    }
}

/// The spectator switched to another rider.
fn spectate_cues(
    spectator: Res<Spectator>,
    mut watched: Local<Option<Entity>>,
    mut cues: MessageWriter<Cue>,
) {
    let target = spectator.target().filter(|_| spectator.active());
    let before = std::mem::replace(&mut *watched, target);
    if before.is_some() && target.is_some() && before != target {
        cues.write(Cue::play(Sfx::Spectate));
    }
}

/// The tutorial as last seen: its countdown seconds and its results.
#[derive(Default)]
struct TutorialEdges(Option<(usize, u32, Phase, u32)>);

impl TutorialEdges {
    fn step(&mut self, status: &TutorialStatus) -> Option<Sfx> {
        let secs = match status.phase {
            Phase::Countdown => status.ticks_left.div_ceil(shared::TICK_HZ as u32),
            _ => 0,
        };
        let key = (status.step, status.attempt, status.phase, secs);
        let was = self.0.replace(key)?;
        if was == key {
            return None;
        }
        match status.phase {
            Phase::Countdown => Some(Sfx::TutorialTick),
            Phase::Passed => Some(Sfx::TutorialPass),
            Phase::Failed => Some(Sfx::TutorialFail),
            Phase::Done => Some(Sfx::TutorialDone),
            Phase::Waiting | Phase::Playing => None,
        }
    }
}

fn tutorial_cues(
    status: Option<Res<TutorialStatus>>,
    mut edges: Local<TutorialEdges>,
    mut cues: MessageWriter<Cue>,
) {
    let Some(status) = status else {
        *edges = TutorialEdges::default();
        return;
    };
    if let Some(sfx) = edges.step(&status) {
        cues.write(Cue::play(sfx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatEntry;
    use shared::LifeGeneration;
    use shared::protocol::KillLine;

    const FRAME: f64 = 1.0 / 60.0;

    fn life(generation: u128, alive: bool) -> Life {
        Life {
            alive,
            generation: Some(LifeGeneration(generation)),
        }
    }

    /// The own cues of drawn lives, one per frame from `start` (seconds).
    fn own_cues(start: f64, lives: &[Life]) -> Vec<(f64, Cue)> {
        let rider = Entity::from_raw_u32(1).unwrap();
        let (mut edges, mut derez) = (LifeEdges::default(), OwnDerez::default());
        let mut cues = Vec::new();
        for (i, &life) in lives.iter().enumerate() {
            let now = start + i as f64 * FRAME;
            let edge = edges.step(rider, life, false);
            cues.extend(derez.step(edge, now).map(|cue| (now, cue)));
        }
        cues
    }

    fn cues_of(run: &[(f64, Cue)]) -> Vec<Cue> {
        run.iter().map(|(_, cue)| cue.clone()).collect()
    }

    /// Frames for the undo grace to run out, plus one.
    fn grace_frames() -> usize {
        (UNDO_GRACE_SECS / FRAME).ceil() as usize + 1
    }

    #[test]
    fn an_own_death_derezzes_once_however_many_frames_it_lasts() {
        let run = own_cues(
            0.0,
            &[
                life(1, true),
                life(1, false),
                life(1, false),
                life(1, false),
            ],
        );
        assert_eq!(cues_of(&run), [Cue::play(Sfx::OwnDeath)]);
    }

    #[test]
    fn an_undone_death_is_cut_after_the_grace_and_does_not_rezz() {
        let mut lives = vec![life(1, true), life(1, false)];
        lives.extend(vec![life(1, true); grace_frames() + 2]);
        let run = own_cues(0.0, &lives);
        assert_eq!(
            cues_of(&run),
            [Cue::play(Sfx::OwnDeath), Cue::Stop(Sfx::OwnDeath)]
        );
        let undone = 2.0 * FRAME;
        let cut = run[1].0 - undone;
        assert!(
            (UNDO_GRACE_SECS..UNDO_GRACE_SECS + FRAME).contains(&cut),
            "{cut}"
        );
    }

    #[test]
    fn a_death_re_predicted_after_an_undo_keeps_its_derez() {
        // Dead, taken back by a rollback, dead again a frame later.
        let mut lives = vec![life(1, true), life(1, false), life(1, true), life(1, false)];
        lives.extend(vec![life(1, false); grace_frames() + 2]);
        assert_eq!(cues_of(&own_cues(0.0, &lives)), [Cue::play(Sfx::OwnDeath)]);
    }

    #[test]
    fn a_new_life_rezzes() {
        let run = own_cues(0.0, &[life(1, true), life(1, false), life(2, true)]);
        assert_eq!(
            cues_of(&run),
            [Cue::play(Sfx::OwnDeath), Cue::play(Sfx::OwnRezz)]
        );
    }

    #[test]
    fn others_rezz_only_when_fresh_on_first_sight_and_die_once() {
        let (racing, spawned) = (
            Entity::from_raw_u32(1).unwrap(),
            Entity::from_raw_u32(2).unwrap(),
        );
        let mut edges = LifeEdges::default();
        assert_eq!(
            edges.step(
                racing,
                Life {
                    alive: true,
                    generation: None
                },
                false
            ),
            None
        );
        assert_eq!(
            edges.step(
                spawned,
                Life {
                    alive: true,
                    generation: None
                },
                true
            ),
            Some(Edge::Rezz)
        );
        assert_eq!(
            edges.step(
                racing,
                Life {
                    alive: false,
                    generation: None
                },
                false
            ),
            Some(Edge::Death)
        );
        assert_eq!(
            edges.step(
                racing,
                Life {
                    alive: false,
                    generation: None
                },
                false
            ),
            None
        );
        // A bot has no generation: alive again is a respawn.
        assert_eq!(
            edges.step(
                racing,
                Life {
                    alive: true,
                    generation: None
                },
                true
            ),
            Some(Edge::Rezz)
        );
    }

    fn life_app() -> App {
        let mut app = App::new();
        app.add_message::<Cue>()
            .add_message::<KillNotice>()
            .init_resource::<Time<Real>>()
            .init_resource::<WorldFxParams>()
            .add_systems(Update, life_cues);
        app
    }

    fn racing(head: Vec2) -> Rendered {
        Rendered {
            head,
            trail: vec![head - Vec2::X * 1000.0, head],
        }
    }

    #[test]
    fn a_round_end_derezzes_its_last_crash_but_not_the_retired_survivors() {
        let mut app = life_app();
        let game = app
            .world_mut()
            .spawn(status(1, MatchPhase::Playing, 30, None))
            .id();
        let rider = |name: &str| {
            (
                Player,
                racing(Vec2::ZERO),
                Life::living(None),
                Profile::named(name),
            )
        };
        let own = (rider("me"), LocalRider);
        let own = app.world_mut().spawn(own).id();
        let crasher = app.world_mut().spawn(rider("ann")).id();
        let survivor = app.world_mut().spawn(rider("bob")).id();
        assert_eq!(drain(&mut app), []);

        // One server tick: ann crashes, the round ends, you and bob are retired.
        let world = app.world_mut();
        let over = status(1, MatchPhase::Intermission, 5, Some("me"));
        world.entity_mut(game).insert(over);
        for rider in [own, crasher, survivor] {
            world.get_mut::<Life>(rider).unwrap().alive = false;
        }
        world.write_message(KillNotice(KillLine {
            victim: "ann".into(),
            victim_color: 0,
            cause: KillCause::Wall,
        }));
        assert_eq!(
            drain(&mut app),
            [Cue::Play {
                sfx: Sfx::Death,
                at: Some(Vec2::ZERO),
                pitch: 1.0
            }]
        );
    }

    #[test]
    fn others_are_placed_at_their_head_and_the_own_rider_is_centered() {
        let mut app = life_app();
        let other_head = Vec2::new(300.0, -40.0);
        let own = (
            Player,
            LocalRider,
            racing(Vec2::ZERO),
            Life::living(Some(LifeGeneration(1))),
        );
        let own = app.world_mut().spawn(own).id();
        let other = (Player, racing(other_head), Life::living(None));
        let other = app.world_mut().spawn(other).id();
        app.update();
        for rider in [own, other] {
            app.world_mut().get_mut::<Life>(rider).unwrap().alive = false;
        }
        app.update();

        let cues: Vec<Cue> = app
            .world_mut()
            .resource_mut::<Messages<Cue>>()
            .drain()
            .collect();
        assert_eq!(cues.len(), 2, "{cues:?}");
        assert!(cues.contains(&Cue::play(Sfx::OwnDeath)));
        assert!(cues.contains(&Cue::Play {
            sfx: Sfx::Death,
            at: Some(other_head),
            pitch: 1.0
        }));
    }

    fn kill_app(scale: Vec<i32>) -> App {
        let mut app = App::new();
        let mut bank = Bank::default();
        bank.music.kill_scale = scale;
        app.insert_resource(bank)
            .add_message::<KillNotice>()
            .add_message::<Cue>()
            .add_systems(Update, kill_cues);
        app.world_mut()
            .spawn((LocalRider, Profile::named("me"), Life::living(None)));
        app
    }

    fn notice(app: &mut App, killer: &str) {
        let cause = KillCause::Trail {
            killer: killer.into(),
            color: 0,
        };
        app.world_mut().write_message(KillNotice(KillLine {
            victim: "v".into(),
            victim_color: 0,
            cause,
        }));
    }

    fn drain(app: &mut App) -> Vec<Cue> {
        app.update();
        app.world_mut()
            .resource_mut::<Messages<Cue>>()
            .drain()
            .collect()
    }

    #[test]
    fn every_kill_line_ticks_and_only_the_own_kills_chime_higher_each_time() {
        let mut app = kill_app(vec![0, 12]);
        notice(&mut app, "other");
        assert_eq!(drain(&mut app), [Cue::play(Sfx::Feed)]);

        notice(&mut app, "me");
        notice(&mut app, "me");
        notice(&mut app, "me");
        let pitches: Vec<f32> = drain(&mut app)
            .into_iter()
            .filter_map(|cue| match cue {
                Cue::Play {
                    sfx: Sfx::Kill,
                    pitch,
                    ..
                } => Some(pitch),
                _ => None,
            })
            .collect();
        assert_eq!(pitches, [1.0, 2.0, 2.0], "the scale tops out");
    }

    #[test]
    fn the_kill_streak_starts_again_after_the_own_rider_was_dead() {
        let mut app = kill_app(vec![0, 12]);
        let chimes = |app: &mut App| {
            notice(app, "me");
            drain(app).contains(&Cue::play(Sfx::Kill))
        };
        assert!(chimes(&mut app), "the first kill at the root");
        assert!(!chimes(&mut app), "the second one higher");
        // Dead or retired at a round end, then riding again.
        let mut own = app
            .world_mut()
            .query_filtered::<&mut Life, With<LocalRider>>();
        own.single_mut(app.world_mut()).unwrap().alive = false;
        app.update();
        own.single_mut(app.world_mut()).unwrap().alive = true;
        assert!(chimes(&mut app));
    }

    #[test]
    fn a_wall_death_ticks_but_never_chimes() {
        let mut app = kill_app(vec![0]);
        app.world_mut().write_message(KillNotice(KillLine {
            victim: "me".into(),
            victim_color: 0,
            cause: KillCause::Wall,
        }));
        assert_eq!(drain(&mut app), [Cue::play(Sfx::Feed)]);
    }

    fn status(round: u32, phase: MatchPhase, secs_left: u16, winner: Option<&str>) -> MatchStatus {
        MatchStatus {
            rounds: 3,
            round,
            phase,
            secs_left: Some(secs_left),
            winner: winner.map(str::to_owned),
            respawn_now: false,
        }
    }

    /// A riser of 3 s, the last 3 s of a break and 5 s of a round tick.
    fn music() -> Music {
        Music {
            riser_secs: 3.0,
            countdown_secs: 3,
            last_secs: 5,
            ..default()
        }
    }

    #[test]
    fn each_stinger_plays_once_per_change_of_the_match() {
        use MatchPhase::*;
        let music = music();
        let mut edges = MatchEdges::default();
        let mut step = |s: &MatchStatus, alive: usize| edges.step(s, Some("me"), alive, &music);
        let none: Vec<Sfx> = Vec::new();
        assert_eq!(step(&status(1, Starting, 5, None), 0), none, "first sight");
        assert_eq!(step(&status(1, Starting, 4, None), 0), none);
        assert_eq!(
            step(&status(1, Starting, 3, None), 0),
            [Sfx::Riser, Sfx::Countdown]
        );
        assert_eq!(step(&status(1, Starting, 3, None), 0), none);
        assert_eq!(step(&status(1, Playing, 90, None), 4), [Sfx::Go]);
        assert_eq!(step(&status(1, Playing, 90, None), 4), none);
        assert_eq!(step(&status(1, Playing, 80, None), 3), none);
        assert_eq!(step(&status(1, Playing, 70, None), 2), [Sfx::Duel]);
        // A death taken back and predicted again: still one duel.
        assert_eq!(step(&status(1, Playing, 70, None), 3), none);
        assert_eq!(step(&status(1, Playing, 69, None), 2), none);
        let won = status(1, Intermission, 5, Some("me"));
        assert_eq!(step(&won, 0), [Sfx::RoundWin]);
        assert_eq!(step(&won, 0), none);
        let lost = status(2, Intermission, 5, Some("ann"));
        assert_eq!(step(&status(2, Playing, 90, None), 2), [Sfx::Go]);
        assert_eq!(
            step(&status(2, Playing, 90, None), 2),
            none,
            "never more than two"
        );
        assert_eq!(step(&lost, 0), [Sfx::RoundLose]);
        assert_eq!(
            step(&status(3, Playing, 90, None), 3),
            [Sfx::Go, Sfx::FinalRound]
        );
        assert_eq!(step(&status(3, Intermission, 5, None), 0), [Sfx::RoundDraw]);
        assert_eq!(
            step(&status(3, MatchOver, 5, Some("me")), 0),
            [Sfx::MatchWin],
            "the final round taken"
        );
        assert_eq!(
            step(&status(3, MatchOver, 3, Some("me")), 0),
            [Sfx::Riser, Sfx::Countdown]
        );
        assert_eq!(step(&status(1, Playing, 90, None), 3), [Sfx::Go]);
        assert_eq!(
            step(&status(1, MatchOver, 5, Some("ann")), 0),
            [Sfx::MatchOver]
        );
    }

    #[test]
    fn the_break_ticks_its_last_seconds_and_a_round_its_own_once_each() {
        use MatchPhase::*;
        let music = music();
        let mut edges = MatchEdges::default();
        let mut run = |phase, secs: &[u16]| {
            secs.iter()
                .flat_map(|&s| {
                    // Each second shows for two frames.
                    let status = status(1, phase, s, None);
                    [(); 2].map(|_| edges.step(&status, None, 0, &music))
                })
                .flatten()
                .filter(|&sfx| sfx != Sfx::Riser)
                .collect::<Vec<_>>()
        };
        let ticks = |n| vec![Sfx::Countdown; n];
        assert_eq!(
            run(Starting, &[5, 4, 3, 2, 1]),
            ticks(usize::from(music.countdown_secs))
        );
        assert_eq!(run(Playing, &[90, 6, 5, 4, 3, 2, 1]), {
            let mut want = vec![Sfx::Go];
            want.extend(vec![Sfx::LastSeconds; usize::from(music.last_secs)]);
            want
        });
        assert_eq!(run(Intermission, &[5, 3]), [Sfx::RoundDraw, Sfx::Countdown]);
    }

    fn tutorial_status(phase: Phase, ticks_left: u32) -> TutorialStatus {
        TutorialStatus {
            attempt: 1,
            phase,
            ticks_left,
            ..TutorialStatus::default()
        }
    }

    #[test]
    fn the_tutorial_ticks_each_countdown_second_and_sounds_each_result_once() {
        let hz = shared::TICK_HZ as u32;
        let mut edges = TutorialEdges::default();
        let mut sounds = Vec::new();
        for (phase, ticks) in [
            (Phase::Waiting, 0),
            (Phase::Countdown, 2 * hz),
            (Phase::Countdown, 2 * hz - 1),
            (Phase::Countdown, hz),
            (Phase::Playing, 600),
            (Phase::Passed, 60),
            (Phase::Passed, 59),
            (Phase::Failed, 60),
            (Phase::Done, 0),
        ] {
            sounds.extend(edges.step(&tutorial_status(phase, ticks)));
        }
        assert_eq!(
            sounds,
            [
                Sfx::TutorialTick,
                Sfx::TutorialTick,
                Sfx::TutorialPass,
                Sfx::TutorialFail,
                Sfx::TutorialDone
            ]
        );
    }

    #[test]
    fn menu_rebind_chat_and_respawn_cues_fire_once_per_change() {
        let mut app = App::new();
        app.add_message::<Cue>()
            .init_resource::<Session>()
            .init_resource::<MenuState>()
            .init_resource::<RebindState>()
            .init_resource::<ChatLog>()
            .init_resource::<RespawnUi>()
            .add_systems(Update, (menu_cues, rebind_cues, chat_cues, respawn_cues));
        let line = |system, at| ChatEntry {
            name: "a".into(),
            text: "hi".into(),
            color: 0,
            at,
            system,
        };
        // The menu over no game is silent; over a live game it opens and closes.
        assert_eq!(drain(&mut app), []);
        app.world_mut()
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        assert_eq!(drain(&mut app), [], "first sight of the game");
        app.world_mut().resource_mut::<MenuState>().open = false;
        assert_eq!(drain(&mut app), [Cue::play(Sfx::MenuClose)]);
        assert_eq!(drain(&mut app), []);
        app.world_mut().resource_mut::<MenuState>().open = true;
        assert_eq!(drain(&mut app), [Cue::play(Sfx::MenuOpen)]);

        app.world_mut().resource_mut::<RebindState>().error = Some("taken".into());
        assert_eq!(drain(&mut app), [Cue::play(Sfx::UiError)]);
        assert_eq!(drain(&mut app), []);
        app.world_mut().resource_mut::<RebindState>().error = None;
        assert_eq!(drain(&mut app), []);

        // The kill feed is a system line: not a chat sound.
        let mut log = app.world_mut().resource_mut::<ChatLog>();
        log.0.push_back(line(true, 1.0));
        assert_eq!(drain(&mut app), []);
        let mut log = app.world_mut().resource_mut::<ChatLog>();
        log.0.push_back(line(false, 2.0));
        assert_eq!(drain(&mut app), [Cue::play(Sfx::Chat)]);
        assert_eq!(drain(&mut app), []);

        app.world_mut().resource_mut::<RespawnUi>().outcome = Some(RespawnOutcome::Accepted);
        assert_eq!(drain(&mut app), []);
        app.world_mut().resource_mut::<RespawnUi>().outcome = Some(RespawnOutcome::NoSafeSpace);
        assert_eq!(drain(&mut app), [Cue::play(Sfx::Refused)]);
        assert_eq!(drain(&mut app), []);
    }

    #[test]
    fn a_session_connects_once_and_riders_join_only_after_the_quiet_start() {
        let mut app = App::new();
        app.add_message::<Cue>()
            .init_resource::<Session>()
            .init_resource::<Time<Real>>()
            .add_systems(Update, session_cues);
        let step = |app: &mut App, secs: f64| {
            let mut time = app.world_mut().resource_mut::<Time<Real>>();
            time.advance_by(std::time::Duration::from_secs_f64(secs));
            drain(app)
        };
        app.world_mut().spawn(Player);
        assert_eq!(step(&mut app, 1.0), []);
        app.world_mut()
            .resource_mut::<Session>()
            .force_phase(ConnectionPhase::Playing);
        assert_eq!(step(&mut app, 0.1), [Cue::play(Sfx::Connect)]);
        assert_eq!(step(&mut app, 0.1), [], "a repeat frame is silent");
        app.world_mut().spawn(Player);
        assert_eq!(step(&mut app, 0.1), [], "the room's riders arrive at once");
        app.world_mut().spawn(Player);
        assert_eq!(step(&mut app, 2.0), [Cue::play(Sfx::Join)]);
    }

    #[test]
    fn joining_a_match_under_way_plays_no_stinger() {
        let mut edges = MatchEdges::default();
        let duel = status(1, MatchPhase::Playing, 70, None);
        assert!(edges.step(&duel, Some("me"), 2, &music()).is_empty());
        assert!(edges.step(&duel, Some("me"), 2, &music()).is_empty());
        assert!(!edges.duel, "it never had more than two in sight");
    }

    #[test]
    fn a_tier_whooshes_once_through_rollback_jitter_and_again_once_re_armed() {
        let tiers = Tiers {
            marks: vec![2.0, 2.8],
            hysteresis: 0.1,
        };
        let (mark, h) = (tiers.marks[0], tiers.hysteresis);
        let speeds = [1.0, mark, mark - h / 2.0, mark, mark - h * 2.0, mark];
        let mut level = 0;
        let mut whooshes = 0;
        for speed in speeds {
            let next = tier(level, speed, &tiers);
            whooshes += usize::from(next > level);
            level = next;
        }
        assert_eq!(whooshes, 2);
        assert_eq!(tier(0, tiers.marks[1], &tiers), 2, "both marks at once");
    }
}
