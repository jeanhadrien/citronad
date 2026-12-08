//! Scoreboard overlay: every rider's match record (kills, deaths, round wins,
//! points) and humans' ping, as the server replicates them, grouped under
//! their team's score in a room with teams. Shown while Tab is held, and on its
//! own on the end screen of a match. Drawn into the terminal grid.

use bevy::prelude::*;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Margin};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row as TableRow, Table, Widget};
use shared::{MatchPhase, MatchStatus, Player, Profile, Score, Standing, TeamId};

use super::round::PanelParams;
use client_core::play::{ChatState, GameView, LocalRider, MenuState};
use client_core::team::RiderColors;
use client_core::theme::{Rgb, Theme};
use client_tui::widgets::panel;
use client_tui::{Tui, TuiDrawSet, rgb};

/// Key held to show the scoreboard.
const KEY: KeyCode = KeyCode::Tab;

/// Widest name column, in cells (longer names are cut).
pub(super) const SCOREBOARD_NAME_MAX: u16 = 20;
/// Fixed columns: kills, deaths, wins, points, ping.
pub(super) const KILLS_W: u16 = 5;
pub(super) const DEATHS_W: u16 = 6;
pub(super) const WINS_W: u16 = 4;
pub(super) const POINTS_W: u16 = 6;
pub(super) const PING_W: u16 = 7;
pub(super) const GAP: u16 = 2;

/// Whether the scoreboard is up this frame; the death panel stays out of its way.
#[derive(Resource, Default)]
pub struct ScoreboardShown(pub bool);

/// One line of the scoreboard: a rider, or the head of a team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// Packed RGB, the name is drawn in it.
    pub color: u32,
    pub score: Score,
    /// `None` for a bot.
    pub ping: Option<u16>,
    /// The local player's own rider.
    pub me: bool,
    pub team: Option<TeamId>,
    /// A team's own line.
    pub head: bool,
}

/// Best first: points, round wins, kills, fewest deaths, then name. A room
/// that awards no points has them all at zero.
fn rank(a: &Row, b: &Row) -> std::cmp::Ordering {
    (
        b.score.points,
        b.score.wins,
        b.score.kills,
        a.score.deaths,
        &a.name,
    )
        .cmp(&(
            a.score.points,
            a.score.wins,
            a.score.kills,
            b.score.deaths,
            &b.name,
        ))
}

/// The board's lines: the riders ranked, or the teams ranked with each team's
/// riders ranked under it. A rider of no listed team comes last.
pub fn arrange(mut teams: Vec<Row>, mut riders: Vec<Row>) -> Vec<Row> {
    riders.sort_by(rank);
    teams.sort_by(rank);
    let mut rows = Vec::with_capacity(teams.len() + riders.len());
    for head in teams {
        let team = head.team;
        rows.push(head);
        let (own, rest): (Vec<Row>, Vec<Row>) = riders.into_iter().partition(|r| r.team == team);
        rows.extend(own);
        riders = rest;
    }
    rows.extend(riders);
    rows
}

/// Up while in a game with the menu and the chat box closed, when the key is
/// held or the match is over.
pub fn visible(
    live: bool,
    menu_open: bool,
    typing: bool,
    held: bool,
    status: Option<&MatchStatus>,
) -> bool {
    let over = status.is_some_and(|s| s.phase == MatchPhase::MatchOver);
    live && !menu_open && !typing && (held || over)
}

pub fn draw_scoreboard(
    mut tui: ResMut<Tui>,
    view: GameView,
    menu: Res<MenuState>,
    chat: Res<ChatState>,
    keys: Res<ButtonInput<KeyCode>>,
    theme: Res<Theme>,
    params: Res<PanelParams>,
    status: Option<Single<&MatchStatus>>,
    colors: RiderColors,
    riders: Query<(&Profile, Option<&Standing>, Has<LocalRider>), With<Player>>,
    mut shown: ResMut<ScoreboardShown>,
) {
    let status = status.as_deref().copied();
    shown.0 = visible(
        view.live(),
        menu.open,
        chat.typing,
        keys.pressed(KEY),
        status,
    );
    if !shown.0 {
        return;
    }
    let riders: Vec<Row> = riders
        .iter()
        .map(|(profile, standing, me)| Row {
            name: profile.name.clone(),
            color: colors.of(profile, standing),
            score: standing.map(|s| s.score).unwrap_or_default(),
            // No sample yet reads 0: show nothing, like the HUD.
            ping: standing.and_then(|s| s.round_trip).filter(|ms| *ms > 0),
            me,
            team: standing.and_then(|s| s.team),
            head: false,
        })
        .collect();
    let teams = colors
        .teams()
        .iter()
        .map(|team| Row {
            name: team.name.to_uppercase(),
            color: colors.team(team.id).unwrap_or_default(),
            score: team.score,
            ping: None,
            me: false,
            team: Some(team.id),
            head: true,
        })
        .collect();
    let rows = arrange(teams, riders);
    let wins = status.is_some_and(|s| s.rounds > 1);
    draw_board(&mut tui.buf, &theme, &rows, wins, &params);
}

/// The boxed table, centred. Rows past the bottom of the grid are cut. The
/// points column shows once anybody has points.
fn draw_board(buf: &mut Buffer, theme: &Theme, rows: &[Row], wins: bool, params: &PanelParams) {
    let points = rows.iter().any(|r| r.score.points != 0);
    // Riders sit one cell in under their team's line.
    let grouped = rows.iter().any(|r| r.head);
    let label = |r: &Row| {
        if grouped && !r.head {
            format!(" {}", r.name)
        } else {
            r.name.clone()
        }
    };
    let name_w = rows
        .iter()
        .map(|r| label(r).chars().count() as u16)
        .max()
        .unwrap_or(0)
        // `max(6)` first: a name cap below 6 must not panic `clamp`.
        .max(6)
        .min(params.scoreboard_name_max.max(6));
    let mut widths = vec![name_w, params.kills_w, params.deaths_w];
    if wins {
        widths.push(params.wins_w);
    }
    if points {
        widths.push(params.points_w);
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
    if points {
        head.push(right("POINTS".into()));
    }
    head.push(right("PING".into()));
    let body = rows.iter().map(|r| {
        let mut cells = vec![
            Cell::from(Span::styled(
                label(r),
                Style::new().fg(rgb(Rgb::from_u32(r.color))),
            )),
            right(r.score.kills.to_string()),
            right(r.score.deaths.to_string()),
        ];
        if wins {
            cells.push(right(r.score.wins.to_string()));
        }
        if points {
            cells.push(right(r.score.points.to_string()));
        }
        cells.push(right(r.ping.map_or(String::new(), |ms| format!("{ms} ms"))));
        let color = if r.me {
            theme.accent
        } else if r.head {
            theme.text
        } else {
            theme.body
        };
        TableRow::new(cells).style(Style::new().fg(rgb(color)))
    });
    Table::new(body, widths.iter().map(|w| Constraint::Length(*w)))
        .column_spacing(params.gap)
        .header(TableRow::new(head).style(Style::new().fg(rgb(theme.text))))
        .render(inner, buf);
}

pub fn add_scoreboard(app: &mut App) {
    app.init_resource::<ScoreboardShown>();
    app.add_systems(
        Update,
        // Over the round banner of the end screen.
        draw_scoreboard.in_set(TuiDrawSet::Scoreboard),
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
                points: 0,
            },
            ping: None,
            me: false,
            team: None,
            head: false,
        }
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn the_board_is_a_centred_box_with_a_wins_column_only_for_several_rounds() {
        use client_tui::widgets::row_text;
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
        assert!(!row_text(&buf, top + 1).contains("POINTS"));
        assert!(row_text(&buf, top + 2).contains("Ann"));
        assert!(row_text(&buf, top + 2).contains("31 ms"));
        assert!(row_text(&buf, top + 3).contains("Bob"));
        assert!(!row_text(&draw(false), top + 1).contains("WINS"));
        // Names in the rider's color, own row's figures in the accent colour.
        let line: Vec<char> = row_text(&buf, top + 2).chars().collect();
        let x = line.iter().position(|c| *c == 'A').unwrap() as u16;
        assert_eq!(buf[(x, top + 2)].fg, rgb(Rgb::from_u32(0x10_20_30)));
        let x = line.iter().position(|c| *c == '5').unwrap() as u16;
        assert_eq!(buf[(x, top + 2)].fg, rgb(theme.accent));
    }

    #[test]
    fn rows_rank_by_points_wins_kills_fewest_deaths_then_name() {
        let mut scorer = row("Zed", 0, 0, 9);
        scorer.score.points = 3;
        let rows = arrange(
            Vec::new(),
            vec![
                row("Eve", 0, 9, 0),
                row("Bob", 1, 2, 5),
                row("Cid", 1, 2, 3),
                row("Ann", 1, 2, 3),
                row("Dan", 1, 4, 9),
                scorer,
            ],
        );
        assert_eq!(names(&rows), ["Zed", "Dan", "Ann", "Cid", "Bob", "Eve"]);
    }

    #[test]
    fn riders_are_listed_under_their_team_best_team_first() {
        let of = |mut r: Row, team, head| {
            r.team = Some(TeamId(team));
            r.head = head;
            r
        };
        let teams = vec![
            of(row("BLUE", 0, 1, 0), 0, true),
            of(row("GOLD", 2, 0, 0), 1, true),
        ];
        let riders = vec![
            of(row("Ann", 0, 9, 0), 0, false),
            of(row("Bob", 0, 1, 0), 1, false),
            of(row("Cid", 0, 4, 0), 1, false),
        ];
        let rows = arrange(teams, riders);
        assert_eq!(names(&rows), ["GOLD", "Cid", "Bob", "BLUE", "Ann"]);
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
        let live = true;
        assert!(visible(live, false, false, true, Some(&playing)));
        assert!(!visible(live, false, false, false, Some(&playing)));
        assert!(visible(live, false, false, false, Some(&over)));
        assert!(!visible(live, true, false, true, Some(&over)));
        assert!(!visible(live, false, true, true, Some(&playing)));
        assert!(!visible(false, false, false, true, None));
    }
}
