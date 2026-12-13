//! Match overlay: the round bar (mode, round counter and clock), the banner of
//! the phases that interrupt play (countdown, round winner, match result) and
//! the room's announcements (`docs/specs/gameplay/match.md` UI-1..4, RULE-4).

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use shared::{Announcement, MatchPhase, MatchStatus};

use crate::shell::{OverlayLayer, ink};
use client_core::play::{GameView, MenuState, TutorialView};
use client_core::theme::Rgb;

/// How long an announcement stays up, in seconds.
const ANNOUNCE_SECS: f64 = 3.0;

/// The in-game panels' numbers (announcement, scoreboard), as a resource so
/// the workbench can edit them. Sizes and places are the stylesheet's
/// (`assets/ui/app.css`).
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct PanelParams {
    #[reflect(@0.5..=15.0)]
    pub announce_secs: f64,
    /// Longest name on the scoreboard, in characters (longer names are cut).
    #[reflect(@6.0..=40.0)]
    pub scoreboard_name_max: u16,
}

impl Default for PanelParams {
    fn default() -> Self {
        PanelParams {
            announce_secs: ANNOUNCE_SECS,
            scoreboard_name_max: super::scoreboard::SCOREBOARD_NAME_MAX,
        }
    }
}

/// The top bar: "FORTRESS   ROUND 2 / 5   1:12", without the counter for a
/// single-round match, "WAITING FOR PLAYERS" while no match runs.
pub fn header(status: &MatchStatus) -> String {
    let mode = (!status.mode_name.is_empty()).then(|| status.mode_name.to_uppercase());
    let rest = if status.phase == MatchPhase::Free {
        [Some("WAITING FOR PLAYERS".to_owned()), None]
    } else {
        let round = (status.rounds > 1)
            .then(|| format!("ROUND {} / {}", status.round.max(1), status.rounds));
        let clock = status
            .secs_left
            .map(|secs| format!("{}:{:02}", secs / 60, secs % 60));
        [round, clock]
    };
    std::iter::once(mode)
        .chain(rest)
        .flatten()
        .collect::<Vec<_>>()
        .join("   ")
}

/// Banner title and the lines under it for the phases that interrupt play,
/// `None` while a round is being played or no match runs.
pub fn banner(status: &MatchStatus) -> Option<(String, Vec<String>)> {
    let secs = |text: &str| status.secs_left.map(|s| format!("{text} {s}"));
    let reason = status.round_end_reason.clone();
    let first = status.round <= 1;
    let (title, lines) = match status.phase {
        MatchPhase::Free | MatchPhase::Playing => return None,
        MatchPhase::Break | MatchPhase::Countdown if first => {
            let title = if status.rounds > 1 {
                format!("MATCH STARTS - {} ROUNDS", status.rounds)
            } else {
                "MATCH STARTS".to_owned()
            };
            (title, [None, secs("Starting in")])
        }
        MatchPhase::Break | MatchPhase::Countdown => (
            round_result(status, status.round - 1),
            [reason, secs("Next round in")],
        ),
        MatchPhase::WindDown => (
            round_result(status, status.round),
            [reason, secs("Round ends in")],
        ),
        MatchPhase::MatchOver => (match_result(status), [reason, secs("New match in")]),
    };
    Some((title, lines.into_iter().flatten().collect()))
}

fn round_result(status: &MatchStatus, round: u32) -> String {
    match &status.winner {
        Some(name) => format!("ROUND {round} WON BY {}", name.to_uppercase()),
        None => format!("ROUND {round} - DRAW"),
    }
}

fn match_result(status: &MatchStatus) -> String {
    match &status.winner {
        Some(name) => format!("MATCH WON BY {}", name.to_uppercase()),
        None => "MATCH OVER - DRAW".to_owned(),
    }
}

/// The announcement last seen, and until when it shows.
#[derive(Default)]
pub struct Toast {
    seq: Option<u32>,
    until: f64,
}

impl Toast {
    /// Whether `latest` shows at `now`: for `secs` from the frame its number
    /// changed. What was already there on first sight is old news.
    pub fn shows(&mut self, latest: Option<&Announcement>, now: f64, secs: f64) -> bool {
        let Some(latest) = latest else {
            *self = Toast::default();
            return false;
        };
        if self.seq.is_some_and(|seen| seen != latest.seq) && latest.seq != 0 {
            self.until = now + secs;
        }
        self.seq = Some(latest.seq);
        now < self.until
    }
}

#[derive(Component)]
struct RoundRoot;

#[derive(PartialEq, Eq)]
struct RoundView {
    head: String,
    ban: Option<(String, Vec<String>)>,
    note: Option<(String, u32)>,
}

fn draw_round(
    mut commands: Commands,
    view: GameView,
    menu: Res<MenuState>,
    params: Res<PanelParams>,
    status: Option<Single<&MatchStatus>>,
    announcement: Option<Single<&Announcement>>,
    tutorial: TutorialView,
    time: Res<Time<Real>>,
    layers: Query<Entity, With<OverlayLayer>>,
    existing: Query<Entity, With<RoundRoot>>,
    mut toast: Local<Toast>,
    mut last: Local<Option<RoundView>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let announcement = announcement.as_deref().copied();
    let up = toast.shows(announcement, time.elapsed_secs_f64(), params.announce_secs);
    let visible = view.live() && !menu.open && !tutorial.active();
    let status = status.as_deref().copied();

    let next = RoundView {
        head: status.filter(|_| visible).map(header).unwrap_or_default(),
        ban: status.filter(|_| visible).and_then(banner),
        note: if visible && up {
            announcement.map(|m| (m.text.clone(), m.color))
        } else {
            None
        },
    };
    if last.as_ref() == Some(&next) {
        return;
    }

    for e in &existing {
        commands.entity(e).despawn();
    }
    let empty = next.head.is_empty() && next.ban.is_none() && next.note.is_none();
    let view = last.insert(next);
    if empty {
        return;
    }

    commands.entity(layer).with_children(|root| {
        root.spawn((
            RoundRoot,
            Node::default(),
            ClassList::new("round-banner"),
            Pickable::IGNORE,
        ))
        .with_children(|col| {
            if !view.head.is_empty() {
                col.spawn((Node::default(), ClassList::new("hud-strip")))
                    .with_children(|bar| {
                        bar.spawn((
                            Text::new(view.head.clone()),
                            ClassList::new("text-accent bold"),
                        ));
                    });
            }
            if let Some((title, lines)) = &view.ban {
                col.spawn((Node::default(), ClassList::new("card card-accent-top")))
                    .with_children(|card| {
                        card.spawn((Text::new(title.clone()), ClassList::new("text-accent bold")));
                        for l in lines {
                            card.spawn((Text::new(l.clone()), ClassList::new("muted")));
                        }
                    });
            }
            if let Some((text, hex)) = &view.note {
                let c = Rgb::from_u32(*hex);
                col.spawn((Text::new(text.clone()), ink(c, 1.0), ClassList::new("bold")));
            }
        });
    });
}

pub fn add_round(app: &mut App) {
    app.init_resource::<PanelParams>();
    app.add_systems(Update, draw_round);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(rounds: u32, phase: MatchPhase, winner: Option<&str>) -> MatchStatus {
        MatchStatus {
            rounds,
            round: 2,
            phase,
            secs_left: Some(72),
            winner: winner.map(str::to_owned),
            ..MatchStatus::default()
        }
    }

    #[test]
    fn the_bar_names_the_mode_and_counts_rounds_only_for_several() {
        let named = MatchStatus {
            mode_name: "Sumo".into(),
            ..status(5, MatchPhase::Playing, None)
        };
        assert_eq!(header(&named), "SUMO   ROUND 2 / 5   1:12");
        assert_eq!(header(&status(1, MatchPhase::Playing, None)), "1:12");
        assert_eq!(
            header(&status(1, MatchPhase::Free, None)),
            "WAITING FOR PLAYERS"
        );
    }

    #[test]
    fn banners_name_the_winner_or_the_draw_and_the_reason() {
        assert_eq!(banner(&status(5, MatchPhase::Playing, None)), None);
        assert_eq!(banner(&status(5, MatchPhase::Free, None)), None);
        let ended = MatchStatus {
            round_end_reason: Some("Time up".into()),
            ..status(5, MatchPhase::WindDown, Some("Ann"))
        };
        let (title, under) = banner(&ended).unwrap();
        assert_eq!(title, "ROUND 2 WON BY ANN");
        assert_eq!(under, ["Time up", "Round ends in 72"]);
        // The countdown of round 2 still tells how round 1 went.
        let (title, under) = banner(&status(5, MatchPhase::Countdown, None)).unwrap();
        assert_eq!(title, "ROUND 1 - DRAW");
        assert_eq!(under, ["Next round in 72"]);
        let (title, _) = banner(&status(5, MatchPhase::MatchOver, Some("Gold"))).unwrap();
        assert_eq!(title, "MATCH WON BY GOLD");
        let first = MatchStatus {
            round: 1,
            ..status(1, MatchPhase::Countdown, None)
        };
        assert_eq!(banner(&first).unwrap().0, "MATCH STARTS");
    }

    #[test]
    fn an_announcement_shows_once_per_new_number_for_its_time() {
        let message = |seq| Announcement {
            seq,
            ..Announcement::default()
        };
        let mut toast = Toast::default();
        // There on arrival: old.
        assert!(!toast.shows(Some(&message(4)), 0.0, 3.0));
        assert!(toast.shows(Some(&message(5)), 1.0, 3.0));
        assert!(toast.shows(Some(&message(5)), 3.9, 3.0));
        assert!(!toast.shows(Some(&message(5)), 4.0, 3.0));
        assert!(toast.shows(Some(&message(6)), 5.0, 3.0));
        assert!(!toast.shows(None, 5.1, 3.0));
    }
}
