//! Match overlay: the round bar (mode, round counter and clock), the banner of
//! the phases that interrupt play (countdown, round winner, match result) and
//! the room's announcements. Everything shown is what the server said
//! (`docs/specs/gameplay/match.md` UI-1..4, RULE-4).

use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Margin, Rect};
use ratatui::text::Line;
use shared::{Announcement, MatchPhase, MatchStatus};

use client_core::play::{GameView, MenuState, TutorialView};
use client_core::theme::{Rgb, Theme};
use client_tui::fx::{Effects, Slot};
use client_tui::widgets::{backed, panel, stack, text};
use client_tui::{Tui, TuiDrawSet};

/// Banner row: below the round bar, above the centered scoreboard of the end
/// screen.
const BANNER_TOP: u16 = 4;
/// Narrowest banner, in cells.
const BANNER_MIN_WIDTH: u16 = 40;
/// Announcement row: below the tallest banner.
const ANNOUNCE_TOP: u16 = 10;
/// How long an announcement stays up, in seconds.
const ANNOUNCE_SECS: f64 = 3.0;

/// The in-game panels' numbers (round banner, announcement, scoreboard), as a
/// resource so the workbench can edit them. Widths and rows are cells.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct PanelParams {
    #[reflect(@0.0..=20.0)]
    pub banner_top: u16,
    #[reflect(@10.0..=100.0)]
    pub banner_min_width: u16,
    #[reflect(@0.0..=40.0)]
    pub announce_top: u16,
    #[reflect(@0.5..=15.0)]
    pub announce_secs: f64,
    #[reflect(@6.0..=40.0)]
    pub scoreboard_name_max: u16,
    #[reflect(@1.0..=20.0)]
    pub kills_w: u16,
    #[reflect(@1.0..=20.0)]
    pub deaths_w: u16,
    #[reflect(@1.0..=20.0)]
    pub wins_w: u16,
    #[reflect(@1.0..=20.0)]
    pub points_w: u16,
    #[reflect(@1.0..=20.0)]
    pub ping_w: u16,
    #[reflect(@0.0..=8.0)]
    pub gap: u16,
}

impl Default for PanelParams {
    fn default() -> Self {
        PanelParams {
            banner_top: BANNER_TOP,
            banner_min_width: BANNER_MIN_WIDTH,
            announce_top: ANNOUNCE_TOP,
            announce_secs: ANNOUNCE_SECS,
            scoreboard_name_max: super::scoreboard::SCOREBOARD_NAME_MAX,
            kills_w: super::scoreboard::KILLS_W,
            deaths_w: super::scoreboard::DEATHS_W,
            wins_w: super::scoreboard::WINS_W,
            points_w: super::scoreboard::POINTS_W,
            ping_w: super::scoreboard::PING_W,
            gap: super::scoreboard::GAP,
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
    // Before a round, `status.round` is the upcoming one.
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

pub fn draw_round(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    params: Res<PanelParams>,
    status: Option<Single<&MatchStatus>>,
    announcement: Option<Single<&Announcement>>,
    tutorial: TutorialView,
    time: Res<Time<Real>>,
    mut fx: ResMut<Effects>,
    mut last: Local<Option<String>>,
    mut toast: Local<Toast>,
) {
    // Followed even while hidden, so a message from before is not news later.
    let announcement = announcement.as_deref().copied();
    let up = toast.shows(announcement, time.elapsed_secs_f64(), params.announce_secs);
    // A tutorial has no rounds: its own panel takes the top of the screen.
    if !view.live() || menu.open || tutorial.active() {
        return;
    }
    let Some(status) = status else {
        return;
    };
    let area = draw_match(&mut tui.buf, &theme, &status, &params);
    // The title alone: the countdown under it must not restart the effect.
    let shown = banner(&status).map(|(title, _)| title);
    if let Some(area) = area
        && shown != *last
    {
        fx.start(Slot::Banner, area);
    }
    *last = shown;
    if up && let Some(message) = announcement {
        draw_announcement(&mut tui.buf, message, &params);
    }
}

/// The room's message on its own row, in its color.
fn draw_announcement(buf: &mut Buffer, message: &Announcement, params: &PanelParams) {
    let area = buf.area.inner(Margin::new(1, 0));
    let row = Rect::new(area.x, params.announce_top, area.width, 1).intersection(buf.area);
    let line = backed(vec![text(
        message.text.clone(),
        Rgb::from_u32(message.color),
    )]);
    stack(buf, row, Alignment::Center, false, vec![line]);
}

/// The round bar and, between rounds, the banner box (its area).
fn draw_match(
    buf: &mut Buffer,
    theme: &Theme,
    status: &MatchStatus,
    params: &PanelParams,
) -> Option<Rect> {
    let area = buf.area.inner(Margin::new(1, 1));
    let head = header(status);
    if !head.is_empty() {
        let line = backed(vec![text(head, theme.body)]);
        stack(buf, area, Alignment::Center, false, vec![line]);
    }
    let (title, under) = banner(status)?;
    let mut lines: Vec<Line<'static>> = vec![Line::from(text(title, theme.accent))];
    lines.extend(under.into_iter().map(|l| Line::from(text(l, theme.body))));
    let wide = lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 4;
    let w = wide.max(params.banner_min_width).min(area.width);
    let box_area = Rect::new(
        area.x + (area.width - w) / 2,
        params.banner_top,
        w,
        lines.len() as u16 + 2,
    )
    .intersection(buf.area);
    let inner = panel(buf, box_area, theme);
    stack(buf, inner, Alignment::Center, false, lines);
    Some(box_area)
}

pub fn add_round(app: &mut App) {
    app.init_resource::<PanelParams>();
    app.add_systems(Update, draw_round.in_set(TuiDrawSet::Round));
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

    #[test]
    fn the_bar_is_centred_and_the_banner_is_boxed_below_it() {
        use client_tui::widgets::row_text;
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 24));
        draw_match(
            &mut buf,
            &theme,
            &status(5, MatchPhase::WindDown, Some("Ann")),
            &PanelParams::default(),
        );
        assert_eq!(row_text(&buf, 1).trim(), "ROUND 2 / 5   1:12");
        assert_eq!(buf[(40, BANNER_TOP)].symbol(), "\u{2500}");
        assert!(row_text(&buf, BANNER_TOP + 1).contains("ROUND 2 WON BY ANN"));
        assert!(row_text(&buf, BANNER_TOP + 2).contains("Round ends in 72"));

        // No banner while playing.
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 24));
        draw_match(
            &mut buf,
            &theme,
            &status(5, MatchPhase::Playing, None),
            &PanelParams::default(),
        );
        assert_eq!(row_text(&buf, BANNER_TOP).trim(), "");
    }
}
