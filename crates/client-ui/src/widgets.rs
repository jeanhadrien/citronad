//! Shared `bevy_ui` + `bevy_flair` primitives and widgets used across the menu,
//! global notices, and in-game overlays.
//!
//! Styling lives in `crates/client/assets/ui/app.css`; these helpers attach the
//! semantic CSS classes and caller-provided interaction markers.

use bevy::ecs::lifecycle::HookContext;
use bevy::ecs::world::DeferredWorld;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::{FocusPolicy, InteractionDisabled};
use bevy::ui_widgets::{ControlOrientation, Scrollbar, ScrollbarThumb};
use bevy_flair::prelude::{ClassList, Styled};

use crate::icons::Icon;
use crate::shell::UiFonts;
use crate::tooltip::Tooltip;

/// Clickable / hoverable UI button marker. Requires [`Hovered`] so
/// `bevy_flair` drives CSS `:hover`, plus [`Node`] and [`FocusPolicy::Block`].
#[derive(Component, Default)]
#[require(Node, Hovered, FocusPolicy::Block)]
pub struct UiButton;

/// Whether a button or clickable row can act now: the one value its look
/// (CSS `:disabled`), its clickability and the reason it shows come from.
/// Inserting it keeps [`InteractionDisabled`] in step; a control without it is
/// ready. Change it by inserting a new one.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
#[component(immutable, on_insert = sync_disabled)]
pub enum ControlState {
    #[default]
    Ready,
    /// Waiting for something; the label replaces the control's own.
    Busy(String),
    /// Cannot act, with the reason to tell the player unless it is obvious or
    /// written next to the control.
    Disabled(Option<String>),
}

impl ControlState {
    /// Ready when `ready`, else disabled because of `reason`.
    pub fn ready_if(ready: bool, reason: &str) -> Self {
        if ready {
            Self::Ready
        } else {
            Self::Disabled(Some(reason.to_owned()))
        }
    }

    pub fn label<'a>(&'a self, ready: &'a str) -> &'a str {
        match self {
            Self::Busy(label) => label,
            _ => ready,
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Disabled(reason) => reason.as_deref(),
            _ => None,
        }
    }
}

fn sync_disabled(mut world: DeferredWorld, context: HookContext) {
    let ready = world.get::<ControlState>(context.entity) == Some(&ControlState::Ready);
    let mut commands = world.commands();
    let mut entity = commands.entity(context.entity);
    if ready {
        entity.remove::<InteractionDisabled>();
    } else {
        entity.insert(InteractionDisabled);
    }
}

/// Toggle a node's visibility in place without triggering unnecessary change
/// detection.
pub fn set_visible(vis: &mut Mut<Visibility>, visible: bool) {
    vis.set_if_neq(if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
}

/// Spawn a vertically scrollable viewport beside a draggable
/// [`bevy::ui_widgets::Scrollbar`]. `viewport_marker` attaches caller-defined
/// scroll identity (for example `Scroll`).
pub fn spawn_scroll_pane<M: Bundle>(
    parent: &mut ChildSpawnerCommands,
    scroll_y: f32,
    viewport_marker: M,
    children: impl FnOnce(&mut ChildSpawnerCommands),
) {
    spawn_box(parent, "scroll-pane", |pane| {
        let viewport = pane
            .spawn((
                Node::default(),
                ClassList::new("scroll-viewport"),
                ScrollPosition(Vec2::new(0.0, scroll_y)),
                viewport_marker,
            ))
            .with_children(children)
            .id();
        pane.spawn((
            Node::default(),
            FocusPolicy::Block,
            ClassList::new("scrollbar-track"),
            Scrollbar::new(viewport, ControlOrientation::Vertical, 28.0),
        ))
        .with_children(|track| {
            // `ScrollbarThumb` has no `Node`, so Flair does not attach `Styled`
            // automatically; opt in so `app.css` themes the thumb.
            track.spawn((
                ScrollbarThumb::default(),
                Hovered::default(),
                Styled::Inherited,
                ClassList::new("scrollbar-thumb"),
            ));
        });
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

/// Spawn an icon-only button carrying caller-defined action/marker component
/// `A`. `label` says what it does, as its tooltip.
pub fn spawn_icon_button<A: Bundle>(
    parent: &mut ChildSpawnerCommands,
    icon: Icon,
    icon_class: &str,
    btn_class: &str,
    label: &str,
    marker: A,
    fonts: &UiFonts,
) {
    parent
        .spawn((
            UiButton,
            Node::default(),
            ClassList::new(btn_class),
            Tooltip(label.to_owned()),
            marker,
        ))
        .with_children(|b| {
            spawn_icon(b, icon, icon_class, fonts);
        });
}

/// Spawn a text-only button carrying caller-defined action/marker component `A`.
pub fn spawn_text_button<A: Bundle>(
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
pub fn spawn_button<A: Bundle>(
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

/// Say what a fetched list cannot show by its rows: it is loading, its last
/// fetch failed (the rows of the one before stay), or it is empty. Never
/// "empty" while loading or after a failure.
pub fn spawn_list_state(
    parent: &mut ChildSpawnerCommands,
    has_rows: bool,
    loading: bool,
    error: Option<&str>,
    empty: &str,
) {
    let (text, class) = match error {
        _ if loading => match has_rows {
            true => return,
            false => ("Loading...", "muted"),
        },
        Some(error) => (error, "banner-error"),
        None if has_rows => return,
        None => (empty, "muted"),
    };
    parent.spawn((Text::new(text), ClassList::new(class)));
}

/// Spawn a selectable list row with a trailing check icon when active.
pub fn spawn_selectable_row<A: Bundle>(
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
pub fn spawn_toggle_row<A: Bundle>(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    value: &str,
    marker: A,
) {
    parent
        .spawn((
            UiButton,
            Node::default(),
            ClassList::new("row-item"),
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
pub fn spawn_stepper_row<A: Bundle>(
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
                spawn_icon_button(
                    ctl,
                    Icon::ChevronLeft,
                    "icon-sm",
                    "icon-btn",
                    "Decrease",
                    dec,
                    fonts,
                );
                ctl.spawn((Text::new(value), ClassList::new("bold")));
                spawn_icon_button(
                    ctl,
                    Icon::ChevronRight,
                    "icon-sm",
                    "icon-btn",
                    "Increase",
                    inc,
                    fonts,
                );
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_ready_control_is_left_enabled() {
        let mut world = World::new();
        let button = world.spawn(ControlState::Busy("WAIT".into())).id();
        world.flush();
        assert!(world.get::<InteractionDisabled>(button).is_some());
        for (state, disabled) in [
            (ControlState::Ready, false),
            (ControlState::Disabled(None), true),
        ] {
            world.entity_mut(button).insert(state);
            world.flush();
            assert_eq!(world.get::<InteractionDisabled>(button).is_some(), disabled);
        }
    }
}
