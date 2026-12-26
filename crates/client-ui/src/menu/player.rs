//! The player page: bike preview, name, color and ranking.

use bevy::color::{Hsva, Srgba};
use bevy::prelude::*;
use bevy::text::LineBreak;
use bevy_flair::prelude::ClassList;
use client_core::settings::PlayerName;
use client_lobby::account::Me;

use super::action_btn;
use super::fields::{TextField, spawn_text_field};
use super::state::{
    Activity, Ctx, LookPreviewSlot, MenuButtonAction, MenuSlider, MenuUiState, SliderTarget,
    UiAction,
};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{
    ControlState, UiButton, spawn_box, spawn_card_header, spawn_icon, spawn_slider_row,
};

const COLOR_PRESETS: [u32; 9] = [
    0x00_FF_CC, 0xFF_F4_4F, 0xFF_3C_78, 0x38_B6_FF, 0xA2_59_FF, 0xFF_8A_00, 0x52_FF_00, 0xFF_FF_FF,
    0xFF_3C_28,
];
/// The player tab's label while the name field holds no usable name.
const BLANK_NAME_LABEL: &str = "UNNAMED";

/// The label of the player page's tab, kept on the name as it is typed.
#[derive(Component)]
pub(super) struct PlayerTabLabel;

fn tab_label(name: &PlayerName) -> &str {
    if name.is_blank() {
        BLANK_NAME_LABEL
    } else {
        &name.0
    }
}

/// The player page's tab: like the other tabs, but labelled with the name.
pub(super) fn spawn_tab(
    parent: &mut ChildSpawnerCommands,
    class: &str,
    action: UiAction,
    name: &PlayerName,
    fonts: &UiFonts,
) {
    parent
        .spawn((
            UiButton,
            Node::default(),
            ClassList::new(class),
            MenuButtonAction(action),
        ))
        .with_children(|tab| {
            spawn_icon(tab, Icon::User, "icon-sm", fonts);
            tab.spawn((
                PlayerTabLabel,
                Text::new(tab_label(name)),
                TextLayout::linebreak(LineBreak::NoWrap),
            ));
        });
}

/// Typing a name does not rebuild the menu (`state_hash`): the tab follows it
/// in place.
pub(super) fn update_tab_label(
    name: Res<PlayerName>,
    mut labels: Query<&mut Text, With<PlayerTabLabel>>,
) {
    let label = tab_label(&name);
    for mut text in &mut labels {
        if text.0 != label {
            label.clone_into(&mut text.0);
        }
    }
}

pub(super) fn spawn_player_tab(
    parent: &mut ChildSpawnerCommands,
    activity: Activity,
    ui: &mut MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let hsv = sync_hsv(&mut ui.hsv, ctx.look.color);
    let idle = activity.idle();
    spawn_box(parent, "stage-container", |row| {
        spawn_box(row, "stage-column col-master", |col| {
            spawn_box(col, "card", |card| {
                spawn_card_header(card, Icon::User, "BIKE", "", fonts);
                // Transparent slot the look preview's camera draws into.
                card.spawn((
                    LookPreviewSlot,
                    Node::default(),
                    ClassList::new("preview-slot"),
                ));
            });
            spawn_ranking(col, ctx.standing.me.as_ref(), fonts);
        });

        spawn_box(row, "stage-column col-detail", |col| {
            spawn_box(col, "card card-accent-top", |card| {
                spawn_card_header(card, Icon::User, "PLAYER NAME", "", fonts);
                // MAIN-26: read-only (dimmed) while busy.
                spawn_text_field(
                    card,
                    TextField::PlayerName,
                    if idle {
                        "text-input"
                    } else {
                        "text-input read-only"
                    },
                    !idle,
                    (&ctx.name, &ctx.host_store, ui),
                    &ctx.theme,
                );
                if !idle {
                    card.spawn((
                        Text::new("Locked during a match, a connection or the queue."),
                        ClassList::new("muted hint"),
                    ));
                }
            });

            spawn_box(col, "card", |card| {
                spawn_card_header(card, Icon::Palette, "COLOR", "", fonts);
                spawn_box(card, "swatch-row", |sw| {
                    for &hex in &COLOR_PRESETS {
                        let [r, g, b] = [16, 8, 0].map(|s| ((hex >> s) & 0xFF) as u8);
                        let cls = if ctx.look.color == hex {
                            "swatch selected"
                        } else {
                            "swatch"
                        };
                        sw.spawn((
                            UiButton,
                            Node::default(),
                            BackgroundColor(Color::srgb_u8(r, g, b)),
                            ClassList::new(cls),
                            MenuButtonAction(UiAction::SetLookColor(hex)),
                        ));
                    }
                });

                let channels = [
                    (0u8, "Hue", format!("{:.0}°", hsv.hue), hsv.hue / 360.0),
                    (
                        1u8,
                        "Saturation",
                        format!("{:.0}%", hsv.saturation * 100.0),
                        hsv.saturation,
                    ),
                    (
                        2u8,
                        "Brightness",
                        format!("{:.0}%", hsv.value * 100.0),
                        hsv.value,
                    ),
                ];
                for (ch, label, val, frac) in channels {
                    let target = SliderTarget::Hsv(ch);
                    spawn_slider_row(
                        card,
                        label,
                        &val,
                        frac,
                        ui.active_slider == Some(target),
                        MenuSlider(target),
                    );
                }
                action_btn(
                    card,
                    Icon::Shuffle,
                    "RANDOMIZE",
                    "btn",
                    UiAction::RandomizeLook,
                    ControlState::Ready,
                    fonts,
                );
            });
        });
    });
}

/// What `/api/me` says of the player.
fn spawn_ranking(parent: &mut ChildSpawnerCommands, me: Option<&Me>, fonts: &UiFonts) {
    spawn_box(parent, "card card-live-top", |card| {
        spawn_card_header(card, Icon::Trophy, "RANKING", "", fonts);
        let Some(me) = me else {
            card.spawn((
                Text::new("Play ranked to get a rating"),
                ClassList::new("muted"),
            ));
            return;
        };
        let rank = me
            .rank
            .map_or_else(|| "unranked".into(), |rank| format!("#{rank}"));
        for (label, value) in [
            ("Rating", format!("{:.0}", me.rating)),
            ("Rank", rank),
            ("Rated events", me.rated_events.to_string()),
        ] {
            spawn_box(card, "row-item", |r| {
                r.spawn(Text::new(label));
                r.spawn((Text::new(value), ClassList::new("text-accent bold")));
            });
        }
    });
}

pub(super) fn pack_hsv(hsv: Hsva) -> u32 {
    let [r, g, b, _] = Srgba::from(hsv).to_u8_array();
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

pub(super) fn sync_hsv(kept: &mut Option<Hsva>, color: u32) -> Hsva {
    match kept {
        Some(hsv) if pack_hsv(*hsv) == color => *hsv,
        _ => {
            let [r, g, b] = [16, 8, 0].map(|shift| (color >> shift & 0xFF) as u8);
            *kept.insert(Hsva::from(Srgba::rgb_u8(r, g, b)))
        }
    }
}
