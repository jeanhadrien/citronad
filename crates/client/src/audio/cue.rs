//! Game moments to sound cues. Cue systems read drawn state and messages and
//! write [`Cue`]s; they never touch seedling, so they run on a plain `World`.

use bevy::prelude::*;

use super::{AudioSet, Bus};
use crate::menu::UiSound;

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
}

impl Sfx {
    pub const ALL: [Sfx; 38] = [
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
        }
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

pub(super) fn add_cues(app: &mut App) {
    app.add_message::<Cue>()
        .add_systems(Update, ui_cues.in_set(AudioSet::Cues));
}

pub(super) fn ui_cues(mut ui: MessageReader<UiSound>, mut cues: MessageWriter<Cue>) {
    for sound in ui.read() {
        cues.write(Cue::play(match sound {
            UiSound::Move => Sfx::UiMove,
        }));
    }
}
