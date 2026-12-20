//! Shared `bevy_ui` + `bevy_flair` primitives and widgets used across the menu,
//! global notices, and in-game overlays.
//!
//! Styling lives in `crates/client/assets/ui/app.css`; these helpers attach the
//! semantic CSS classes and caller-provided interaction markers.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::FocusPolicy;
use bevy_flair::prelude::ClassList;

use crate::icons::Icon;
use crate::shell::UiFonts;

/// Clickable / hoverable UI button marker. Requires [`Hovered`] so
/// `bevy_flair` drives CSS `:hover`, plus [`Node`] and [`FocusPolicy::Block`].
#[derive(Component, Default)]
#[require(Node, Hovered, FocusPolicy::Block)]
pub struct UiButton;

/// Toggle a node's visibility in place without triggering unnecessary change
/// detection.
pub fn set_visible(vis: &mut Mut<Visibility>, visible: bool) {
    vis.set_if_neq(if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
}

/// Spawn a layout container (`Node::default()` + `ClassList::new(class)`) and
/// populate its children.
#[inline]
pub fn spawn_box(
    parent: &mut ChildSpawnerCommands,
    class: &str,
    children: impl FnOnce(&mut ChildSpawnerCommands),
) {
    parent
        .spawn((Node::default(), ClassList::new(class)))
        .with_children(children);
}

/// Spawn a Lucide icon glyph styled with `class`.
pub fn spawn_icon(parent: &mut ChildSpawnerCommands, icon: Icon, class: &str, fonts: &UiFonts) {
    parent.spawn((
        Text::new(icon.as_str()),
        TextFont {
            font: FontSource::Handle(fonts.icons.clone()),
            ..default()
        },
        ClassList::new(class),
    ));
}

/// Spawn an icon-only button carrying caller-defined action/marker component `A`.
pub fn spawn_icon_button<A: Component>(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    icon_class: &str,
    btn_class: &str,
    marker: A,
    fonts: &UiFonts,
) {
    parent
        .spawn((UiButton, Node::default(), ClassList::new(btn_class), marker))
        .with_children(|b| {
            spawn_icon(b, icon, icon_class, fonts);
        });
}

/// Spawn a text-only button carrying caller-defined action/marker component `A`.
pub fn spawn_text_button<A: Component>(
    parent: &mut ChildSpawnerCommands,
    label: impl Into<String>,
    class: &str,
    marker: A,
) {
    parent
        .spawn((UiButton, Node::default(), ClassList::new(class), marker))
        .with_children(|b| {
            b.spawn(Text::new(label));
        });
}

/// Spawn a button with a leading small icon and text label.
pub fn spawn_button<A: Component>(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    label: &str,
    class: &str,
    marker: A,
    fonts: &UiFonts,
) {
    parent
        .spawn((UiButton, Node::default(), ClassList::new(class), marker))
        .with_children(|b| {
            spawn_icon(b, icon, "icon-sm", fonts);
            b.spawn(Text::new(label));
        });
}

/// Spawn a card header with a leading accent icon, title, and optional right badge.
pub fn spawn_card_header(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    title: &str,
    badge: &str,
    fonts: &UiFonts,
) {
    spawn_box(parent, "card-header", |hdr| {
        spawn_box(hdr, "card-title", |t| {
            spawn_icon(t, icon, "icon-sm text-accent", fonts);
            t.spawn(Text::new(title));
        });
        if !badge.is_empty() {
            hdr.spawn((Text::new(badge), ClassList::new("muted")));
        }
    });
}

/// Spawn a selectable list row with a trailing check icon when active.
pub fn spawn_selectable_row<A: Component>(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    selected: bool,
    marker: A,
    fonts: &UiFonts,
) {
    parent
        .spawn((
            UiButton,
            Node::default(),
            ClassList::new(if selected {
                "row-item selected"
            } else {
                "row-item"
            }),
            marker,
        ))
        .with_children(|r| {
            r.spawn(Text::new(label));
            if selected {
                spawn_icon(r, Icon::Check, "icon-sm text-accent", fonts);
            }
        });
}

/// Spawn a clickable setting row showing a label on the left and its value on
/// the right.
pub fn spawn_toggle_row<A: Component>(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    enabled: bool,
    marker: A,
) {
    parent
        .spawn((
            UiButton,
            Node::default(),
            ClassList::new(if enabled {
                "row-item"
            } else {
                "row-item disabled"
            }),
            marker,
        ))
        .with_children(|r| {
            r.spawn(Text::new(label));
            r.spawn((Text::new(value), ClassList::new("text-accent bold")));
        });
}

/// Spawn a continuous click-and-drag slider row (`slider-hit` carries `marker`).
pub fn spawn_slider_row<S: Component>(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    fraction: f32,
    dragging: bool,
    marker: S,
) {
    let pct = fraction.clamp(0.0, 1.0) * 100.0;
    let hit_class = if dragging {
        "slider-hit dragging"
    } else {
        "slider-hit"
    };
    parent
        .spawn((
            Node::default(),
            Hovered::default(),
            ClassList::new("row-item"),
        ))
        .with_children(|r| {
            r.spawn(Text::new(label));
            spawn_box(r, "slider-control", |ctl| {
                ctl.spawn((
                    marker,
                    Hovered::default(),
                    Node::default(),
                    ClassList::new(hit_class),
                ))
                .with_children(|hit| {
                    spawn_box(hit, "slider-track", |track| {
                        track.spawn((
                            Node {
                                width: Val::Percent(pct),
                                ..default()
                            },
                            ClassList::new("slider-fill"),
                        ));
                        track.spawn((
                            Node {
                                left: Val::Percent(pct),
                                ..default()
                            },
                            ClassList::new("slider-thumb"),
                        ));
                    });
                });
                ctl.spawn((Text::new(value), ClassList::new("bold slider-value")));
            });
        });
}

/// Spawn a discrete `< value >` stepper row for small ordered option lists.
pub fn spawn_stepper_row<A: Component>(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    dec: A,
    inc: A,
    fonts: &UiFonts,
) {
    parent
        .spawn((
            Node::default(),
            Hovered::default(),
            ClassList::new("row-item"),
        ))
        .with_children(|r| {
            r.spawn(Text::new(label));
            spawn_box(r, "brand-group", |ctl| {
                spawn_icon_button(ctl, Icon::ChevronLeft, "icon-sm", "icon-btn", dec, fonts);
                ctl.spawn((Text::new(value), ClassList::new("bold")));
                spawn_icon_button(ctl, Icon::ChevronRight, "icon-sm", "icon-btn", inc, fonts);
            });
        });
}
