//! Arena zones in the world (`docs/specs/gameplay/zones.md`): the entities,
//! their reset at each countdown and their step on each `Playing` tick. The
//! rule itself is `shared::step_zone`.

use bevy_ecs::prelude::*;
use bots::zones::ZoneRole;
use scene::room::ZoneSetup;
use shared::{
    Life, MatchPhase, ModeAction, ModeRules, Pose, Standing, Target, Trigger, Zone, ZoneBehavior,
    ZoneEvent, ZoneMemory, ZoneMeter, ZoneOwner, ZoneRider, step_zone,
};

use crate::player::Players;
use crate::rider::rider_of;
use crate::round::MatchState;

/// A zone's place in the room's list, what a rule's `zone` names. Local.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ZoneIndex(pub u8);

/// This tick's zone events with the zone's index and owner, for the director.
/// Events and owners name players.
/// Inserted by `begin_match`; drained with the `DeathLog`.
#[derive(Resource, Debug, Default)]
pub struct ZoneLog(pub Vec<(u8, ZoneOwner, ZoneEvent)>);

/// Every player as a zone sees it, at its rider, in the stable player order:
/// zone events name players.
fn zone_riders(world: &mut World) -> Vec<ZoneRider> {
    let players = Players::of(world);
    players
        .ordered(world)
        .into_iter()
        .filter_map(|entity| {
            let rider = world.get_entity(rider_of(world, entity)?).ok()?;
            Some(ZoneRider {
                entity,
                team: world.get::<Standing>(entity).and_then(|s| s.team),
                position: rider.get::<Pose>()?.position,
                alive: rider.get::<Life>()?.alive,
            })
        })
        .collect()
}

/// The zone entities, in the room's order.
fn zone_entities(world: &mut World) -> Vec<Entity> {
    let mut zones: Vec<(ZoneIndex, Entity)> = world
        .query::<(&ZoneIndex, Entity)>()
        .iter(world)
        .map(|(index, entity)| (*index, entity))
        .collect();
    zones.sort();
    zones.into_iter().map(|(_, entity)| entity).collect()
}

pub fn despawn_zones(world: &mut World) {
    for entity in zone_entities(world) {
        world.despawn(entity);
    }
}

/// What each zone means to the bots, never by the mode's name: a lethal edge
/// and a destination by the rules' triggers and actions, a base by being a
/// team-owned conquest zone. What is not understood means nothing.
pub(crate) fn zone_roles(rules: Option<&ModeRules>, setups: &[ZoneSetup]) -> Vec<ZoneRole> {
    // Rules name zones by a `u8` index; the room file is checked for it.
    assert!(
        setups.len() <= usize::from(u8::MAX) + 1,
        "{} zones: a zone index is a u8",
        setups.len()
    );
    let rules = rules.map_or(&[][..], |rules| &rules.rules);
    (0..=u8::MAX)
        .zip(setups)
        .map(|(index, setup)| {
            let on = |zone: Option<u8>| zone.is_none_or(|zone| zone == index);
            let lethal_edge = rules.iter().any(|rule| {
                matches!(rule.on, Trigger::ZoneExited(zone) if on(zone))
                    && rule.then.contains(&ModeAction::Retire(Target::Actor))
            });
            let destination = rules.iter().any(|rule| {
                matches!(rule.on, Trigger::ZoneEntered(zone) if on(zone))
                    && rule.then.iter().any(|action| match *action {
                        ModeAction::EndRound { ref winner, .. } => *winner == Some(Target::Actor),
                        ModeAction::AddPoints { to, points } => to == Target::Actor && points > 0,
                        _ => false,
                    })
            });
            let base = matches!(setup.behavior, ZoneBehavior::Conquest { .. })
                && matches!(setup.zone.owner, ZoneOwner::Team(_));
            ZoneRole {
                index,
                lethal_edge,
                base,
                destination,
            }
        })
        .collect()
}

/// Put every zone in its initial state (ZONE-3), the riders just placed inside
/// remembered, so they do not "enter". Entities are reused while the room keeps
/// its number of zones.
pub(crate) fn reset_zones(world: &mut World, setups: &[ZoneSetup], roles: &[ZoneRole]) {
    assert_eq!(setups.len(), roles.len(), "one role per zone");
    let mut entities = zone_entities(world);
    if entities.len() != setups.len() {
        despawn_zones(world);
        entities = (0..=u8::MAX)
            .take(setups.len())
            .map(|i| world.spawn(ZoneIndex(i)).id())
            .collect();
    }
    let riders = zone_riders(world);
    for ((entity, setup), &role) in entities.into_iter().zip(setups).zip(roles) {
        init_zone(world, entity, setup, role, &riders);
    }
}

/// `entity` as the zone `setup` in its initial state.
fn init_zone(
    world: &mut World,
    entity: Entity,
    setup: &ZoneSetup,
    role: ZoneRole,
    riders: &[ZoneRider],
) {
    let (mut zone, mut meter) = (setup.zone, ZoneMeter::default());
    let mut memory = ZoneMemory::new(zone.shape);
    // A step of no time that changes nothing: it only records who is inside.
    step_zone(
        &mut zone,
        &mut meter,
        &mut memory,
        &ZoneBehavior::Trigger,
        riders,
        0.0,
    );
    world
        .entity_mut(entity)
        .insert((zone, meter, setup.style, setup.behavior, memory, role));
}

/// One more zone, after those there are; its index replaces `role`'s. `false`
/// when no index is left.
pub(crate) fn add_zone(world: &mut World, setup: &ZoneSetup, role: ZoneRole) -> bool {
    let Ok(index) = u8::try_from(zone_entities(world).len()) else {
        return false;
    };
    let riders = zone_riders(world);
    let entity = world.spawn(ZoneIndex(index)).id();
    init_zone(world, entity, setup, ZoneRole { index, ..role }, &riders);
    true
}

/// One tick of every zone, while `Playing`, after the sim moved the riders.
/// Writes only what changed: zones are replicated.
pub fn step_zones(world: &mut World) {
    let (phase, hz) = {
        let state = world.resource::<MatchState>();
        (state.phase(), state.hz())
    };
    if phase == MatchPhase::Playing {
        step_world_zones(world, hz);
    }
}

/// One tick of every zone at `hz` ticks per second, its events into the
/// [`ZoneLog`].
pub(crate) fn step_world_zones(world: &mut World, hz: f64) {
    let entities = zone_entities(world);
    if entities.is_empty() {
        return;
    }
    let riders = zone_riders(world);
    let mut log = Vec::new();
    let mut zones = world.query::<(
        &ZoneIndex,
        &mut Zone,
        &mut ZoneMeter,
        &mut ZoneMemory,
        &ZoneBehavior,
    )>();
    for entity in entities {
        let Ok((index, mut zone, mut meter, mut memory, behavior)) = zones.get_mut(world, entity)
        else {
            continue;
        };
        let (mut next, mut level) = (*zone, *meter);
        let events = step_zone(
            &mut next,
            &mut level,
            &mut memory,
            behavior,
            &riders,
            (1.0 / hz) as f32,
        );
        zone.set_if_neq(next);
        meter.set_if_neq(level);
        log.extend(events.into_iter().map(|event| (index.0, next.owner, event)));
    }
    if let Some(mut out) = world.get_resource_mut::<ZoneLog>() {
        out.0.extend(log);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use scene::room::{FORTRESS, GameConfig, SUMO};

    use super::*;

    fn roles(room: &str) -> Vec<(bool, bool, bool)> {
        let (config, _) = GameConfig::parse(room, Path::new("")).unwrap();
        zone_roles(Some(&config.mode_rules()), &config.zones())
            .iter()
            .map(|role| (role.lethal_edge, role.base, role.destination))
            .collect()
    }

    #[test]
    fn the_shipped_rooms_give_their_zones_a_meaning() {
        assert_eq!(roles(SUMO), [(true, false, false)]);
        assert_eq!(roles(FORTRESS), [(false, true, false); 2]);
    }
}
