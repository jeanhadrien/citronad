//! Test helpers: what a world holds, for the begin/end symmetry tests.

use std::collections::BTreeSet;

use bevy_ecs::prelude::*;
use bevy_ecs::resource::IsResource;

/// The type names of the resources in `world`, sorted. (Non-send resources
/// have no iterator in Bevy 0.20 and are not listed; the game inserts none.)
pub(crate) fn resource_names(world: &World) -> BTreeSet<String> {
    world
        .iter_resources()
        .map(|(_, info, _)| info.name().to_string())
        .collect()
}

/// The entities of `world` that are not resources.
pub(crate) fn entity_set(world: &mut World) -> BTreeSet<Entity> {
    world
        .query_filtered::<Entity, Without<IsResource>>()
        .iter(world)
        .collect()
}

/// Panic with the added and removed names when two resource sets differ.
#[track_caller]
pub(crate) fn assert_same_resources(before: &BTreeSet<String>, after: &BTreeSet<String>) {
    let added: Vec<_> = after.difference(before).collect();
    let removed: Vec<_> = before.difference(after).collect();
    assert!(
        added.is_empty() && removed.is_empty(),
        "resources left behind by the end: {added:#?}; resources the end removed that were there before: {removed:#?}"
    );
}
