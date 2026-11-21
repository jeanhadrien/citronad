//! Scoreboard overlay: every rider's match record (kills, deaths, round wins)
//! and humans' ping, as the server replicates them. Shown while Tab is held,
//! and on its own on the end screen of a match. Drawn into the terminal grid.

use bevy::prelude::*;
use lightyear::prelude::Predicted;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Margin};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row as TableRow, Table, Widget};
use shared::{DisplayName, MatchPhase, MatchStatus, Player, PlayerColor, RoundTrip, Score};

use super::round::PanelParams;
use crate::chat::ChatState;
use crate::connection::{ConnectionPhase, Session};
use crate::menu::MenuState;
use crate::theme::{Rgb, Theme};
use crate::tui::widgets::panel;
use crate::tui::{Tui, TuiSet};

/// Key held to show the scoreboard.
const KEY: KeyCode = KeyCode::Tab;

/// Widest name column, in cells (longer names are cut).
pub(super) const NAME_MAX: u16 = 20;
/// Fixed columns: kills, deaths, wins, ping.
pub(super) const KILLS_W: u16 = 5;
pub(super) const DEATHS_W: u16 = 6;
pub(super) const WINS_W: u16 = 4;
pub(super) const PING_W: u16 = 7;
pub(super) const GAP: u16 = 2;

/// Whether the scoreboard is up this frame; the death panel stays out of its way.
#[derive(Resource, Default)]
pub struct ScoreboardShown(pub bool);

/// One line of the scoreboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// The rider's color (packed RGB), the name is drawn in it.
    pub color: u32,
    pub score: Score,
    /// `None` for a bot.
    pub ping: Option<u16>,
    /// The local player's own rider.
    pub me: bool,
}

/// Best first: round wins, then kills, then fewest deaths, then name.
pub fn sort(rows: &mut [Row]) {
    rows.sort_by(|a, b| {
        (b.score.wins, b.score.kills, a.score.deaths, &a.name).cmp(&(
            a.score.wins,
            a.score.kills,
            b.score.deaths,
            &b.name,
        ))
    });
}

/// Up while in a game with the menu and the chat box closed, when the key is
/// held or the match is over.
pub fn visible(
    phase: ConnectionPhase,
    menu_open: bool,
    typing: bool,
    held: bool,
    status: Option<&MatchStatus>,
) -> bool {
    let over = status.is_some_and(|s| s.phase == MatchPhase::MatchOver);
    phase == ConnectionPhase::Playing && !menu_open && !typing && (held || over)
}

pub fn draw_scoreboard(
    mut tui: ResMut<Tui>,
    session: Res<Session>,
    menu: Res<MenuState>,
    chat: Res<ChatState>,
    keys: Res<ButtonInput<KeyCode>>,
    theme: Res<Theme>,
    params: Res<PanelParams>,
    status: Option<Single<&MatchStatus>>,
    riders: Query<
        (
            &DisplayName,
            Option<&PlayerColor>,
            Option<&Score>,
            Option<&RoundTrip>,
            Has<Predicted>,
        ),
        With<Player>,
    >,
    mut shown: ResMut<ScoreboardShown>,
) {
    let status = status.as_deref().copied();
    shown.0 = visible(
        session.phase(),
        menu.open,
        chat.typing,
        keys.pressed(KEY),
        status,
    );
    if !shown.0 {
        return;
    }
    let mut rows: Vec<Row> = riders
        .iter()
        .map(|(name, color, score, ping, me)| Row {
            name: name.0.clone(),
            color: color.copied().unwrap_or_default().0,
            score: score.copied().unwrap_or_default(),
            // No sample yet reads 0: show nothing, like the HUD.
            ping: ping.map(|p| p.0).filter(|ms| *ms > 0),
            me,
        })
        .collect();
    sort(&mut rows);
    let wins = status.is_some_and(|s| s.rounds > 1);
    draw_board(&mut tui.buf, &theme, &rows, wins, &params);
}

/// The boxed table, centred. Rows past the bottom of the grid are cut.
fn draw_board(buf: &mut Buffer, theme: &Theme, rows: &[Row], wins: bool, params: &PanelParams) {
    let name_w = rows
        .iter()
        .map(|r| r.name.chars().count() as u16)
        .max()
        .unwrap_or(0)
        // `max(6)` first: a name cap below 6 must not panic `clamp`.
        .max(6)
        .min(params.scoreboard_name_max.max(6));
    let mut widths = vec![name_w, params.kills_w, params.deaths_w];
    if wins {
        widths.push(params.wins_w);
    }
    widths.push(params.ping_w);
    let inner_w = widths.iter().sum::<u16>() + params.gap * (widths.len() as u16 - 1);
    let area = buf.area.centered(
        Constraint::Length(inner_w + 4),
        Constraint::Length(rows.len() as u16 + 3),
    );
    let inner = panel(buf, area, theme).inner(Margin::new(1, 0));

    let right = |s: String| Cell::from(Line::from(s).right_aligned());
    let mut head = vec![
        Cell::from("PLAYER"),
        right("KILLS".into()),
        right("DEATHS".into()),
    ];
    if wins {
        head.push(right("WINS".into()));
    }
    head.push(right("PING".into()));
    let body = rows.iter().map(|r| {
        let mut cells = vec![
            Cell::from(Span::styled(
                r.name.clone(),
                Style::new().fg(Rgb::from_u32(r.color).into()),
            )),
            right(r.score.kills.to_string()),
            right(r.score.deaths.to_string()),
        ];
        if wins {
            cells.push(right(r.score.wins.to_string()));
        }
        cells.push(right(r.ping.map_or(String::new(), |ms| format!("{ms} ms"))));
        let color = if r.me { theme.accent } else { theme.body };
        TableRow::new(cells).style(Style::new().fg(color.into()))
    });
    Table::new(body, widths.iter().map(|w| Constraint::Length(*w)))
        .column_spacing(params.gap)
        .header(TableRow::new(head).style(Style::new().fg(theme.text.into())))
        .render(inner, buf);
}

pub fn add_scoreboard(app: &mut App) {
    app.init_resource::<ScoreboardShown>();
    app.add_systems(
        Update,
        // Over the round banner of the end screen.
        draw_scoreboard
            .in_set(TuiSet::Draw)
            .after(super::round::draw_round),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, wins: u32, kills: u32, deaths: u32) -> Row {
        Row {
            name: name.to_owned(),
            color: 0x10_20_30,
            score: Score {
                kills,
                deaths,
                wins,
            },
            ping: None,
            me: false,
        }
    }

    #[test]
    fn the_board_is_a_centred_box_with_a_wins_column_only_for_several_rounds() {
        use crate::tui::widgets::row_text;
        let theme = Theme::default();
        let mut mine = row("Ann", 2, 5, 1);
        mine.ping = Some(31);
        mine.me = true;
        let rows = [mine, row("Bob", 0, 1, 4)];
        let draw = |wins| {
            let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 20));
            draw_board(&mut buf, &theme, &rows, wins, &PanelParams::default());
            buf
        };
        let buf = draw(true);
        // Header, two riders, borders: 5 rows around the middle.
        let top = (0..20)
            .find(|y| row_text(&buf, *y).contains('\u{250c}'))
            .unwrap();
        assert!((7..=8).contains(&top));
        assert!(row_text(&buf, top + 1).contains("WINS"));
        assert!(row_text(&buf, top + 2).contains("Ann"));
        assert!(row_text(&buf, top + 2).contains("31 ms"));
        assert!(row_text(&buf, top + 3).contains("Bob"));
        assert!(!row_text(&draw(false), top + 1).contains("WINS"));
        // Names in the rider's color, own row's figures in the accent colour.
        let line: Vec<char> = row_text(&buf, top + 2).chars().collect();
        let x = line.iter().position(|c| *c == 'A').unwrap() as u16;
        assert_eq!(buf[(x, top + 2)].fg, Rgb::from_u32(0x10_20_30).into());
        let x = line.iter().position(|c| *c == '5').unwrap() as u16;
        assert_eq!(buf[(x, top + 2)].fg, theme.accent.into());
    }

    #[test]
    fn rows_rank_by_wins_then_kills_then_fewest_deaths_then_name() {
        let mut rows = vec![
            row("Eve", 0, 9, 0),
            row("Bob", 1, 2, 5),
            row("Cid", 1, 2, 3),
            row("Ann", 1, 2, 3),
            row("Dan", 1, 4, 9),
        ];
        sort(&mut rows);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Dan", "Ann", "Cid", "Bob", "Eve"]);
    }

    #[test]
    fn the_board_shows_while_held_or_on_the_end_screen_but_not_over_the_menu_or_chat() {
        let over = MatchStatus {
            phase: MatchPhase::MatchOver,
            ..MatchStatus::default()
        };
        let playing = MatchStatus {
            phase: MatchPhase::Playing,
            ..MatchStatus::default()
        };
        let live = ConnectionPhase::Playing;
        assert!(visible(live, false, false, true, Some(&playing)));
        assert!(!visible(live, false, false, false, Some(&playing)));
        assert!(visible(live, false, false, false, Some(&over)));
        assert!(!visible(live, true, false, true, Some(&over)));
        assert!(!visible(live, false, true, true, Some(&playing)));
        assert!(!visible(
            ConnectionPhase::Connecting,
            false,
            false,
            true,
            None
        ));
    }
}
