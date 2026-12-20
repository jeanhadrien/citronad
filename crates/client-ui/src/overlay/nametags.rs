//! Name tags: `bevy_ui` text placed every frame over each living rider's
//! drawn head and each living soldier, projected through the world camera.
//! The own soldier has none: the view is its eyes.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use shared::{Life, Rider, Soldier, SoldierState};

use crate::shell::{OverlayLayer, ink};
use crate::widgets::set_visible;
use client_core::play::{
    GameView, LocalSoldier, MenuState, Rendered, RenderedSoldier, RiderPlayers, shown_name,
};
use client_core::team::RiderColors;
use client_core::theme::Rgb;
use client_core::ui::UiCamera;

/// How high above the plane the tag's anchor is, in world units (over the
/// rider's roof, so the tag clears it).
const NAME_LIFT: f32 = 24.0;
/// Gap between the anchor and the bottom of the tag, in UI pixels.
const NAME_GAP: f32 = 4.0;
/// How high above the floor a soldier's tag anchor is, in world units (over
/// its head).
const SOLDIER_NAME_LIFT: f32 = 12.0;

/// The name tags' numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct NameTagParams {
    #[reflect(@0.0..=100.0)]
    pub name_lift: f32,
    #[reflect(@0.0..=40.0)]
    pub name_gap: f32,
    #[reflect(@0.0..=100.0)]
    pub soldier_name_lift: f32,
}

impl Default for NameTagParams {
    fn default() -> Self {
        Self {
            name_lift: NAME_LIFT,
            name_gap: NAME_GAP,
            soldier_name_lift: SOLDIER_NAME_LIFT,
        }
    }
}

#[derive(Component)]
pub struct NameTag {
    /// The rider or soldier it names.
    pawn: Entity,
    /// The color (packed RGB) its inline style draws it in.
    color: u32,
}

/// Where a tag goes (its top-left, in UI units) for a projected anchor, or
/// `None` when the anchor is off the viewport. `viewport` is the world
/// camera's logical size; `tag` the tag's laid-out size in UI units.
fn tag_place(anchor: Vec2, viewport: Vec2, ui_scale: f32, tag: Vec2, gap: f32) -> Option<Vec2> {
    let inside =
        anchor.x >= 0.0 && anchor.y >= 0.0 && anchor.x <= viewport.x && anchor.y <= viewport.y;
    if !inside || ui_scale <= 0.0 {
        return None;
    }
    // Viewport coordinates are logical pixels; UI units are those over `UiScale`.
    let at = anchor / ui_scale;
    Some(Vec2::new(at.x - tag.x * 0.5, at.y - gap - tag.y))
}

/// Place, show and hide one tag per living rider over its drawn head and per
/// living soldier but the own one over its body. Runs
/// after the camera has followed this frame's rider (`render::follow_player`,
/// ordered in `main.rs`), so tags neither jitter against the riders nor lag.
pub fn sync_name_tags(
    mut commands: Commands,
    view: GameView,
    menu: Res<MenuState>,
    params: Res<NameTagParams>,
    ui_scale: Res<UiScale>,
    camera: Query<(&Camera, &Transform), (With<Camera3d>, Without<UiCamera>)>,
    (colors, players): (RiderColors, RiderPlayers),
    riders: Query<(Entity, &Rendered, &Life), With<Rider>>,
    soldiers: Query<(Entity, &RenderedSoldier, &SoldierState, Has<LocalSoldier>), With<Soldier>>,
    layers: Query<Entity, With<OverlayLayer>>,
    mut tags: Query<(
        Entity,
        &mut NameTag,
        &mut Node,
        &ComputedNode,
        &mut Visibility,
        &mut Text,
    )>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    let mut by_rider: HashMap<Entity, Entity> = HashMap::new();
    for (entity, tag, ..) in &tags {
        by_rider.insert(tag.pawn, entity);
    }

    let shown = view.live() && !menu.open;
    let camera = camera.single().ok().filter(|_| shown);
    let Some((cam, cam_at)) = camera else {
        for (_, entity) in by_rider {
            if let Ok((.., mut vis, _)) = tags.get_mut(entity) {
                vis.set_if_neq(Visibility::Hidden);
            }
        }
        return;
    };
    // The camera has no parent: this frame's transform is its global one
    // (transform propagation comes later in the frame).
    let cam_global = GlobalTransform::from(*cam_at);
    let viewport = cam.logical_viewport_size().unwrap_or(Vec2::ZERO);

    // Every pawn with a player, and where its tag hangs while it is shown.
    let rider_tags = riders.iter().filter_map(|(rider, rendered, life)| {
        let anchor =
            (life.alive && rendered.is_finite()).then(|| rendered.head.extend(params.name_lift));
        Some((rider, players.of(rider)?, anchor))
    });
    let soldier_tags = soldiers.iter().filter_map(|(soldier, drawn, state, mine)| {
        let anchor = (state.alive && !mine && drawn.position.is_finite())
            .then(|| drawn.position.extend(params.soldier_name_lift));
        Some((soldier, players.soldier_of(soldier)?, anchor))
    });
    for (rider, (profile, standing), anchor) in rider_tags.chain(soldier_tags) {
        let label = shown_name(profile);
        let color = colors.of(profile, standing);
        let anchor = anchor.and_then(|world| cam.world_to_viewport(&cam_global, world).ok());

        let Some(tag_entity) = by_rider.remove(&rider) else {
            // A new tag shows from its second frame, once laid out and placed.
            commands.entity(layer).with_children(|root| {
                root.spawn((
                    NameTag { pawn: rider, color },
                    Node {
                        position_type: PositionType::Absolute,
                        ..default()
                    },
                    Visibility::Hidden,
                    Text::new(label),
                    ink(Rgb::from_u32(color), 1.0),
                    ClassList::new("name-tag"),
                    Pickable::IGNORE,
                ));
            });
            continue;
        };
        let Ok((_, mut tag, mut node, computed, mut vis, mut text)) = tags.get_mut(tag_entity)
        else {
            continue;
        };
        if text.0 != label {
            text.0 = label.to_owned();
        }
        if tag.color != color {
            tag.color = color;
            commands
                .entity(tag_entity)
                .insert(ink(Rgb::from_u32(color), 1.0));
        }
        let size = computed.size() * computed.inverse_scale_factor();
        let place = anchor.and_then(|a| tag_place(a, viewport, ui_scale.0, size, params.name_gap));
        match place {
            Some(at) => {
                node.left = Val::Px(at.x);
                node.top = Val::Px(at.y);
                set_visible(&mut vis, true);
            }
            None => set_visible(&mut vis, false),
        }
    }

    for (_, leftover) in by_rider {
        commands.entity(leftover).despawn();
    }
}

/// Register the params. The system is ordered by the app (`main.rs`): after
/// the camera follows the rider.
pub fn add_name_tags(app: &mut App) {
    app.init_resource::<NameTagParams>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_sits_centred_above_its_anchor_in_ui_units_and_hides_off_screen() {
        let viewport = Vec2::new(1280.0, 720.0);
        let tag = Vec2::new(40.0, 10.0);
        let at = |anchor, scale| tag_place(anchor, viewport, scale, tag, 4.0);
        assert_eq!(
            at(Vec2::new(640.0, 360.0), 1.0),
            Some(Vec2::new(620.0, 346.0))
        );
        // At 200% the UI has half the units: the same anchor is at half the value.
        assert_eq!(
            at(Vec2::new(640.0, 360.0), 2.0),
            Some(Vec2::new(300.0, 166.0))
        );
        assert_eq!(at(Vec2::new(-1.0, 360.0), 1.0), None);
        assert_eq!(at(Vec2::new(640.0, 721.0), 1.0), None);
    }
}
