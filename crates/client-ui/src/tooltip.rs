//! Tooltips: after a short hover, a control says why it cannot act, or what it
//! does when it shows only an icon.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::LineBreak;
use bevy::ui::OverrideClip;
use bevy::ui_widgets::popover::{Popover, PopoverAlign, PopoverPlacement, PopoverSide};
use bevy_flair::prelude::ClassList;

use crate::widgets::ControlState;

/// How long the pointer rests on a control before its tooltip shows.
const DELAY_SECS: f32 = 0.4;
/// Gap between a control and its tooltip.
const GAP_PX: f32 = 6.0;
/// How close to the window's edge a tooltip goes.
const WINDOW_MARGIN_PX: f32 = 8.0;
/// Paint order: above the menu and its open list, below notices.
const TOOLTIP_Z: i32 = 50;
const _: () = assert!(TOOLTIP_Z < crate::shell::NOTICE_Z);

/// What a control that shows only an icon does.
#[derive(Component)]
pub struct Tooltip(pub String);

/// The control's [`ControlState`] reason is already written next to it.
#[derive(Component)]
pub struct ReasonWritten;

/// The control under the pointer and its tooltip, once it shows.
#[derive(Default)]
pub(crate) struct Hover {
    control: Option<Entity>,
    text: String,
    secs: f32,
    shown: Option<Entity>,
}

type Controls<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Hovered,
        Option<&'static ControlState>,
        Option<&'static Tooltip>,
    ),
    Without<ReasonWritten>,
>;

pub(crate) fn show_tooltips(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut hover: Local<Hover>,
    controls: Controls,
) {
    let target = controls.iter().find_map(|(entity, hovered, state, label)| {
        let text = state
            .and_then(ControlState::reason)
            .or_else(|| label.map(|label| label.0.as_str()))?;
        hovered.get().then_some((entity, text))
    });
    let same =
        target.is_some_and(|(entity, text)| hover.control == Some(entity) && hover.text == text);
    if !same {
        if let Some(shown) = hover.shown.take() {
            // A rebuild may have taken it already.
            commands.entity(shown).try_despawn();
        }
        hover.control = target.map(|(entity, _)| entity);
        hover.text = target.map_or_else(String::new, |(_, text)| text.to_owned());
        hover.secs = 0.0;
        return;
    }
    let Some(control) = hover.control else {
        return;
    };
    hover.secs += time.delta_secs();
    if hover.shown.is_some() || hover.secs < DELAY_SECS {
        return;
    }
    let place = |side| PopoverPlacement {
        side,
        align: PopoverAlign::Center,
        gap: GAP_PX,
    };
    let tooltip = commands
        .spawn((
            ChildOf(control),
            Node::default(),
            ClassList::new("tooltip"),
            Popover {
                positions: vec![place(PopoverSide::Bottom), place(PopoverSide::Top)],
                window_margin: WINDOW_MARGIN_PX,
            },
            GlobalZIndex(TOOLTIP_Z),
            // The stage clips what overflows it.
            OverrideClip,
            Pickable::IGNORE,
            children![(
                Text::new(hover.text.clone()),
                TextLayout::linebreak(LineBreak::NoWrap),
                Pickable::IGNORE,
            )],
        ))
        .id();
    hover.shown = Some(tooltip);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn frame(app: &mut App) -> Vec<String> {
        app.world_mut()
            .resource_mut::<Time<Real>>()
            .advance_by(Duration::from_secs_f32(DELAY_SECS));
        app.update();
        let mut texts = app.world_mut().query::<&Text>();
        texts.iter(app.world()).map(|t| t.0.clone()).collect()
    }

    #[test]
    fn a_tooltip_waits_prefers_the_reason_and_leaves_with_the_pointer() {
        let mut app = App::new();
        app.init_resource::<Time<Real>>()
            .add_systems(Update, show_tooltips);
        let control = app
            .world_mut()
            .spawn((Hovered(true), Tooltip("Delete".into())))
            .id();
        assert!(frame(&mut app).is_empty(), "not at once");
        assert_eq!(frame(&mut app), ["Delete"]);

        app.world_mut()
            .entity_mut(control)
            .insert(ControlState::Disabled(Some("Why".into())));
        frame(&mut app);
        assert_eq!(frame(&mut app), ["Why"]);

        app.world_mut().entity_mut(control).insert(Hovered(false));
        assert!(frame(&mut app).is_empty());
    }
}
