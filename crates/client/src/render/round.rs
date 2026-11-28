//! Match overlay: the round bar (counter and clock) and the banner of the
//! phases that interrupt play (countdown, round winner, match result). Every
//! server runs a match; a single-round one shows only its clock.

use bevy::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Margin, Rect};
use ratatui::text::Line;
use shared::{MatchPhase, MatchStatus};

use crate::menu::MenuState;
use crate::play::GameView;
use crate::theme::Theme;
use crate::tui::fx::{Effects, Slot};
use crate::tui::widgets::{backed, panel, stack, text};
use crate::tui::{Tui, TuiSet};
use crate::tutorial::TutorialView;

/// Banner row: below the round bar, above the centered scoreboard of the end
/// screen.
const BANNER_TOP: u16 = 4;
/// Narrowest banner, in cells.
const BANNER_MIN_WIDTH: u16 = 40;

/// The in-game panels' numbers (round banner, scoreboard), as a
/// resource so the workbench can edit them. Widths are cells.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct PanelParams {
    #[reflect(@0.0..=20.0)]
    pub banner_top: u16,
    #[reflect(@10.0..=100.0)]
    pub banner_min_width: u16,
    #[reflect(@6.0..=40.0)]
    pub scoreboard_name_max: u16,
    #[reflect(@1.0..=20.0)]
    pub kills_w: u16,
    #[reflect(@1.0..=20.0)]
    pub deaths_w: u16,
    #[reflect(@1.0..=20.0)]
    pub wins_w: u16,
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
            scoreboard_name_max: super::scoreboard::SCOREBOARD_NAME_MAX,
            kills_w: super::scoreboard::KILLS_W,
            deaths_w: super::scoreboard::DEATHS_W,
            wins_w: super::scoreboard::WINS_W,
            ping_w: super::scoreboard::PING_W,
            gap: super::scoreboard::GAP,
        }
    }
}

/// The top bar: "ROUND 2 / 5   1:12", only the clock for a single-round
/// match, "WAITING FOR PLAYERS" while no match runs.
pub fn header(status: &MatchStatus) -> String {
    if status.phase == MatchPhase::Free {
        return "WAITING FOR PLAYERS".to_owned();
    }
    let clock = status
        .secs_left
        .map(|secs| format!("{}:{:02}", secs / 60, secs % 60));
    let round =
        (status.rounds > 1).then(|| format!("ROUND {} / {}", status.round.max(1), status.rounds));
    [round, clock]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("   ")
}

/// Banner title and subtitle for the phases that interrupt play, `None` while
/// a round is being played or no match runs.
pub fn banner(status: &MatchStatus) -> Option<(String, String)> {
    let single = status.rounds <= 1;
    let secs = |text: &str| {
        status
            .secs_left
            .map_or(String::new(), |s| format!("{text} {s}"))
    };
    match status.phase {
        MatchPhase::Free | MatchPhase::Playing => None,
        MatchPhase::Starting if single => Some(("MATCH STARTS".to_owned(), secs("Starting in"))),
        MatchPhase::Starting => Some((
            format!("MATCH STARTS - {} ROUNDS", status.rounds),
            secs("Round 1 in"),
        )),
        MatchPhase::Intermission => Some((round_result(status), secs("Next round in"))),
        MatchPhase::MatchOver if single => Some((match_result(status), secs("New match in"))),
        MatchPhase::MatchOver => Some((
            round_result(status),
            status.secs_left.map_or("Final standings".to_owned(), |s| {
                format!("Final standings - new match in {s}")
            }),
        )),
    }
}

fn round_result(status: &MatchStatus) -> String {
    match &status.winner {
        Some(name) => format!("ROUND {} WON BY {}", status.round, name.to_uppercase()),
        None => format!("ROUND {} - NO WINNER", status.round),
    }
}

fn match_result(status: &MatchStatus) -> String {
    match &status.winner {
        Some(name) => format!("MATCH WON BY {}", name.to_uppercase()),
        None => "MATCH OVER - NO WINNER".to_owned(),
    }
}

pub fn draw_round(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    params: Res<PanelParams>,
    status: Option<Single<&MatchStatus>>,
    tutorial: TutorialView,
    mut fx: ResMut<Effects>,
    mut last: Local<Option<(String, String)>>,
) {
    // A tutorial has no rounds: its own panel takes the top of the screen.
    if !view.live() || menu.open || tutorial.active() {
        return;
    }
    let Some(status) = status else {
        return;
    };
    let area = draw_match(&mut tui.buf, &theme, &status, &params);
    let shown = banner(&status);
    if let Some(area) = area
        && shown != *last
    {
        fx.start(Slot::Banner, area);
    }
    *last = shown;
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
    let (title, subtitle) = banner(status)?;
    let mut lines: Vec<Line<'static>> = vec![Line::from(text(title, theme.accent))];
    if !subtitle.is_empty() {
        lines.push(Line::from(text(subtitle, theme.body)));
    }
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
    app.add_systems(Update, draw_round.in_set(TuiSet::Draw));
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
            respawn_now: false,
        }
    }

    #[test]
    fn the_bar_shows_the_round_counter_only_for_several_rounds() {
        assert_eq!(
            header(&status(5, MatchPhase::Playing, None)),
            "ROUND 2 / 5   1:12"
        );
        assert_eq!(header(&status(1, MatchPhase::Playing, None)), "1:12");
        let endless = MatchStatus {
            secs_left: None,
            ..status(1, MatchPhase::Playing, None)
        };
        assert_eq!(header(&endless), "");
        assert_eq!(
            header(&status(1, MatchPhase::Free, None)),
            "WAITING FOR PLAYERS"
        );
    }

    #[test]
    fn banners_name_the_winner_or_the_draw_and_only_interrupt_play() {
        assert_eq!(banner(&status(5, MatchPhase::Playing, None)), None);
        assert_eq!(banner(&status(5, MatchPhase::Free, None)), None);
        let (title, sub) = banner(&status(5, MatchPhase::Intermission, Some("Ann"))).unwrap();
        assert_eq!(title, "ROUND 2 WON BY ANN");
        assert_eq!(sub, "Next round in 72");
        let (title, _) = banner(&status(5, MatchPhase::Intermission, None)).unwrap();
        assert_eq!(title, "ROUND 2 - NO WINNER");
        let (title, sub) = banner(&status(5, MatchPhase::MatchOver, Some("Ann"))).unwrap();
        assert_eq!(title, "ROUND 2 WON BY ANN");
        assert_eq!(sub, "Final standings - new match in 72");
    }

    #[test]
    fn the_bar_is_centred_and_the_banner_is_boxed_below_it() {
        use crate::tui::widgets::row_text;
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 24));
        draw_match(
            &mut buf,
            &theme,
            &status(5, MatchPhase::Intermission, Some("Ann")),
            &PanelParams::default(),
        );
        assert_eq!(row_text(&buf, 1).trim(), "ROUND 2 / 5   1:12");
        assert_eq!(buf[(40, BANNER_TOP)].symbol(), "\u{2500}");
        assert!(row_text(&buf, BANNER_TOP + 1).contains("ROUND 2 WON BY ANN"));
        assert!(row_text(&buf, BANNER_TOP + 2).contains("Next round in 72"));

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

    #[test]
    fn a_single_round_match_ends_with_the_match_result() {
        let (title, sub) = banner(&status(1, MatchPhase::MatchOver, Some("Ann"))).unwrap();
        assert_eq!(title, "MATCH WON BY ANN");
        assert_eq!(sub, "New match in 72");
        let (title, _) = banner(&status(1, MatchPhase::MatchOver, None)).unwrap();
        assert_eq!(title, "MATCH OVER - NO WINNER");
        let (title, _) = banner(&status(1, MatchPhase::Starting, None)).unwrap();
        assert_eq!(title, "MATCH STARTS");
    }
}
