//! Scoreboard overlay: every rider's match record (kills, deaths, round wins,
//! points) and humans' ping, as the server replicates them, grouped under
//! their team's score in a room with teams. Shown while its key is held, and on its
//! own on the end screen of a match.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use shared::{MatchPhase, MatchStatus, Pawn, Player, Profile, Score, Standing, TeamId};

use super::round::PanelParams;
use crate::shell::{OverlayLayer, ink};
use client_core::play::{ChatState, GameView, LocalRider, MenuState};
use client_core::settings::{KeyAction, KeyBindings};
use client_core::team::RiderColors;
use client_core::theme::Rgb;

/// Longest name shown, in characters (longer names are cut).
pub(super) const SCOREBOARD_NAME_MAX: u16 = 20;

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
    /// `None` for a bot, and for a human with no sample yet.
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

/// The board's optional columns: round wins with several rounds, points once
/// anybody has points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Columns {
    pub wins: bool,
    pub points: bool,
}

impl Columns {
    pub fn of(rows: &[Row], status: Option<&MatchStatus>) -> Self {
        Self {
            wins: status.is_some_and(|s| s.rounds > 1),
            points: rows.iter().any(|r| r.score.points != 0),
        }
    }

    /// The column titles, the name column first.
    pub fn titles(self) -> Vec<&'static str> {
        let mut titles = vec!["PLAYER", "KILLS", "DEATHS"];
        if self.wins {
            titles.push("WINS");
        }
        if self.points {
            titles.push("POINTS");
        }
        titles.push("PING");
        titles
    }

    /// A row's cells in [`Columns::titles`] order, after the name.
    pub fn cells(self, row: &Row) -> Vec<String> {
        let mut cells = vec![row.score.kills.to_string(), row.score.deaths.to_string()];
        if self.wins {
            cells.push(row.score.wins.to_string());
        }
        if self.points {
            cells.push(row.score.points.to_string());
        }
        cells.push(row.ping.map_or(String::new(), |ms| format!("{ms} ms")));
        cells
    }
}

/// `name` cut to `max` characters.
fn clipped(name: &str, max: u16) -> String {
    name.chars().take(usize::from(max.max(1))).collect()
}

#[derive(Component)]
struct ScoreboardRoot;

fn draw_scoreboard(
    mut commands: Commands,
    view: GameView,
    menu: Res<MenuState>,
    chat: Res<ChatState>,
    (keys, bindings): (Res<ButtonInput<KeyCode>>, Res<KeyBindings>),
    params: Res<PanelParams>,
    status: Option<Single<&MatchStatus>>,
    colors: RiderColors,
    players: Query<(&Profile, Option<&Standing>, Option<&Pawn>), With<Player>>,
    local: Query<(), With<LocalRider>>,
    layers: Query<Entity, With<OverlayLayer>>,
    existing: Query<Entity, With<ScoreboardRoot>>,
    mut shown: ResMut<ScoreboardShown>,
    mut last: Local<Option<(Vec<Row>, Columns, u16)>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let status = status.as_deref().copied();
    shown.0 = visible(
        view.live(),
        menu.open,
        chat.typing,
        bindings.pressed(KeyAction::Scoreboard, &keys),
        status,
    );
    if !shown.0 {
        if last.is_some() {
            *last = None;
            for e in &existing {
                commands.entity(e).despawn();
            }
        }
        return;
    }

    let player_rows: Vec<Row> = players
        .iter()
        .map(|(profile, standing, pawn)| Row {
            name: profile.name.clone(),
            color: colors.of(profile, standing),
            score: standing.map(|s| s.score).unwrap_or_default(),
            // No sample yet reads 0: show nothing, like the HUD.
            ping: standing.and_then(|s| s.round_trip).filter(|ms| *ms > 0),
            me: pawn.is_some_and(|pawn| local.contains(pawn.get())),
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
    let rows = arrange(teams, player_rows);
    let columns = Columns::of(&rows, status);
    let next = (rows, columns, params.scoreboard_name_max);
    if last.as_ref() == Some(&next) {
        return;
    }
    let (rows, columns, name_max) = next.clone();
    *last = Some(next);

    for e in &existing {
        commands.entity(e).despawn();
    }

    // Riders sit indented under their team's line.
    let grouped = rows.iter().any(|r| r.head);
    commands.entity(layer).with_children(|root| {
        root.spawn((
            ScoreboardRoot,
            Node::default(),
            ClassList::new("scoreboard-modal"),
            Pickable::IGNORE,
        ))
        .with_children(|modal| {
            modal
                .spawn((Node::default(), ClassList::new("scoreboard-card")))
                .with_children(|card| {
                    card.spawn((Text::new("SCOREBOARD"), ClassList::new("text-accent bold")));
                    let titles = columns.titles();
                    card.spawn((Node::default(), ClassList::new("score-row score-head")))
                        .with_children(|line| {
                            line.spawn((Text::new(titles[0]), ClassList::new("score-name")));
                            for title in &titles[1..] {
                                line.spawn((Node::default(), ClassList::new("score-num")))
                                    .with_children(|cell| {
                                        cell.spawn(Text::new(*title));
                                    });
                            }
                        });
                    for r in &rows {
                        let c = Rgb::from_u32(r.color);
                        let class = match (r.head, r.me) {
                            (true, _) => "score-row score-team",
                            (false, true) => "score-row score-me",
                            (false, false) => "score-row",
                        };
                        let indent = if grouped && !r.head { "  " } else { "" };
                        card.spawn((Node::default(), ClassList::new(class)))
                            .with_children(|line| {
                                line.spawn((
                                    Text::new(format!("{indent}{}", clipped(&r.name, name_max))),
                                    ink(c, 1.0),
                                    ClassList::new(if r.head {
                                        "score-name bold"
                                    } else {
                                        "score-name"
                                    }),
                                ));
                                for value in columns.cells(r) {
                                    line.spawn((Node::default(), ClassList::new("score-num")))
                                        .with_children(|cell| {
                                            cell.spawn(Text::new(value));
                                        });
                                }
                            });
                    }
                });
        });
    });
}

pub fn add_scoreboard(app: &mut App) {
    app.init_resource::<ScoreboardShown>();
    app.add_systems(Update, draw_scoreboard);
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
    fn wins_show_only_for_several_rounds_and_points_once_anybody_scores() {
        let single = MatchStatus {
            rounds: 1,
            ..MatchStatus::default()
        };
        let several = MatchStatus {
            rounds: 5,
            ..single.clone()
        };
        let mut ann = row("Ann", 2, 5, 1);
        ann.ping = Some(31);
        let rows = vec![ann.clone(), row("Bob", 0, 1, 4)];
        let one = Columns::of(&rows, Some(&single));
        assert_eq!(one.titles(), ["PLAYER", "KILLS", "DEATHS", "PING"]);
        assert_eq!(one.cells(&ann), ["5", "1", "31 ms"]);
        let many = Columns::of(&rows, Some(&several));
        assert_eq!(many.titles(), ["PLAYER", "KILLS", "DEATHS", "WINS", "PING"]);
        assert_eq!(many.cells(&rows[1]), ["1", "4", "0", ""]);
        ann.score.points = 3;
        assert!(Columns::of(&[ann], Some(&single)).points);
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
