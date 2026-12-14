//! RIDER tab: live 3D look preview, color presets, HSV sliders, and chassis shapes.

use bevy::color::{Hsva, Srgba};
use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use shared::RiderShape;

use super::action_btn;
use super::state::{
    Ctx, LookPreviewSlot, MenuButtonAction, MenuSlider, MenuUiState, SliderTarget, UiAction,
};
use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::widgets::{UiButton, spawn_box, spawn_card_header, spawn_slider_row};

const COLOR_PRESETS: [u32; 9] = [
    0x00_FF_CC, 0xFF_F4_4F, 0xFF_3C_78, 0x38_B6_FF, 0xA2_59_FF, 0xFF_8A_00, 0x52_FF_00, 0xFF_FF_FF,
    0xFF_3C_28,
];

pub(super) fn spawn_rider_tab(
    parent: &mut ChildSpawnerCommands,
    ui: &mut MenuUiState,
    ctx: &Ctx,
    fonts: &UiFonts,
) {
    let hsv = sync_hsv(&mut ui.hsv, ctx.look.color);
    spawn_box(parent, "stage-container", |row| {
        // Left: Large 3D Preview
        spawn_box(row, "stage-column col-master", |col| {
            spawn_box(col, "card", |card| {
                spawn_card_header(
                    card,
                    Icon::User,
                    "3D PREVIEW",
                    ctx.look.shape.label(),
                    fonts,
                );
                card.spawn((
                    LookPreviewSlot,
                    Node::default(),
                    ClassList::new("preview-slot-large"),
                ));
                action_btn(
                    card,
                    Icon::Shuffle,
                    "RANDOMIZE",
                    "btn",
                    UiAction::RandomizeLook,
                    true,
                    fonts,
                );
            });
        });

        // Right: Color Swatches, HSV sliders, Shapes
        spawn_box(row, "stage-column col-detail", |col| {
            spawn_box(col, "card card-accent-top", |card| {
                spawn_card_header(card, Icon::Palette, "RIDER LOOK", "", fonts);
                card.spawn((Text::new("COLOR PRESETS"), ClassList::new("muted")));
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
                            MenuButtonAction::enabled(UiAction::SetLookColor(hex)),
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

                card.spawn((Text::new("CHASSIS SHAPE"), ClassList::new("muted")));
                spawn_box(card, "swatch-row", |shapes| {
                    for shape in RiderShape::ALL {
                        let active = ctx.look.shape == shape;
                        action_btn(
                            shapes,
                            Icon::Shield,
                            shape.label(),
                            if active { "btn btn-primary" } else { "btn" },
                            UiAction::SetLookShape(shape),
                            true,
                            fonts,
                        );
                    }
                });
            });
        });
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
