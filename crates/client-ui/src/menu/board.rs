//! BOARD tab: global ranked leaderboard and player standing.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;

use super::action_btn;
use super::state::{Ctx, UiAction};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{ControlState, spawn_box, spawn_card_header};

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
                if let Some(err) = &ctx.standing.error {
                    card.spawn((Text::new(err.clone()), ClassList::new("banner-error")));
                }
                for entry in ctx.standing.board.iter().take(15) {
                    let bot = if entry.kind == "bot" { " (bot)" } else { "" };
                    spawn_box(card, "row-item", |r| {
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
