//! BOARD tab: global ranked leaderboard and player standing.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;

use super::action_btn;
use super::state::{Ctx, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{ControlState, spawn_box, spawn_card_header, spawn_list_state};

pub(super) fn spawn_board_tab(parent: &mut ChildSpawnerCommands, ctx: &Ctx, fonts: &UiFonts) {
    spawn_box(parent, "stage-container", |row| {
        spawn_box(row, "stage-column col-detail", |col| {
            spawn_box(col, "card card-accent-top", |card| {
                let summary = ctx
                    .standing
                    .me
                    .as_ref()
                    .map_or_else(|| "Play ranked to get a rating".into(), |me| me.summary());
                spawn_card_header(card, Icon::Trophy, "LEADERBOARD", &summary, fonts);
                let refresh = if ctx.standing.loading() {
                    ControlState::Busy("LOADING...".into())
                } else {
                    ControlState::Ready
                };
                action_btn(
                    card,
                    Icon::RefreshCw,
                    "REFRESH",
                    "btn",
                    UiAction::RefreshBoard,
                    refresh,
                    fonts,
                );
                let board = &ctx.standing.board;
                spawn_list_state(
                    card,
                    !board.is_empty(),
                    ctx.standing.loading(),
                    ctx.standing.error.as_deref(),
                    "No ranked riders yet.",
                );
                let own = ctx.standing.me.as_ref().map(|me| me.id.as_str());
                for entry in board {
                    let bot = if entry.kind == "bot" { " (bot)" } else { "" };
                    // Ids, not names: names are not unique.
                    let mine = own.is_some_and(|id| !id.is_empty() && id == entry.id);
                    let class = if mine { "row-item mine" } else { "row-item" };
                    spawn_box(card, class, |r| {
                        r.spawn(Text::new(format!(
                            "#{:<3} {}{bot}",
                            entry.rank, entry.display_name
                        )));
                        r.spawn((
                            Text::new(format!("{:.0} ELO", entry.rating)),
                            ClassList::new("text-accent"),
                        ));
                    });
                }
            });
        });
    });
}
