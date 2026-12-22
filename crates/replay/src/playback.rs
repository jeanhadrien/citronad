//! A replay takes the network's place: the state of a tick as components of a
//! world, for the renderer and the HUD. Nothing is simulated.

use std::collections::{BTreeMap, HashMap};

use bevy_ecs::component::Mutable;
use bevy_ecs::prelude::*;
use glam::DVec2;
use shared::{
    ActionState, Aim, Arena, ArenaSize, Braking, Footing, Grinding, IsColliding, Life,
    LifeGeneration, PawnOf, Player, PlayerId, PlayerInput, Pose, Rider, Soldier, SoldierOf,
    SoldierState, SpeedMult, WallSegments, Zone, ZoneMeter, ZoneStyle,
};

use crate::convert;
use crate::frame::*;
use crate::reader::{Cursor, Replay};

/// On every entity a [`Playback`] spawned.
#[derive(Component, Debug)]
pub struct ReplayEntity;

/// On a rider whose file never saw its `Drive` (an opponent, in a client
/// file): its rubber, tank and cooldown are unknown, whatever the component
/// reads.
#[derive(Component, Debug)]
pub struct DriveUnknown;

#[derive(Default)]
struct Pawns {
    player: Option<Entity>,
    rider: Option<Entity>,
    soldier: Option<Entity>,
}

/// A replay being shown in one world.
pub struct Playback {
    replay: Replay,
    cursor: Cursor,
    players: BTreeMap<PlayerKey, Pawns>,
    zones: BTreeMap<u16, Entity>,
    arena: Option<Entity>,
    status: Option<Entity>,
}

fn spawn(world: &mut World, bundle: impl Bundle) -> Entity {
    world.spawn((ReplayEntity, bundle)).id()
}

/// Write `value`, flagging a change only when it differs.
fn set<C: Component<Mutability = Mutable> + PartialEq>(world: &mut World, entity: Entity, value: C) {
    let mut entity = world.entity_mut(entity);
    match entity.get_mut::<C>() {
        Some(mut current) => {
            current.set_if_neq(value);
        }
        None => {
            entity.insert(value);
        }
    }
}

fn despawn(world: &mut World, entity: Option<Entity>) {
    if let Some(entity) = entity
        && let Ok(entity) = world.get_entity_mut(entity)
    {
        entity.despawn();
    }
}

impl Playback {
    pub fn new(replay: Replay) -> Self {
        let cursor = replay.cursor();
        Self {
            replay,
            cursor,
            players: BTreeMap::new(),
            zones: BTreeMap::new(),
            arena: None,
            status: None,
        }
    }

    pub fn replay(&self) -> &Replay {
        &self.replay
    }

    /// The tick last [`shown`](Self::show), its state, events and entries.
    pub fn cursor(&self) -> &Cursor {
        &self.cursor
    }

    /// The entities of a player in the world.
    pub fn player(&self, key: PlayerKey) -> Option<Entity> {
        self.players.get(&key)?.player
    }

    pub fn rider(&self, key: PlayerKey) -> Option<Entity> {
        self.players.get(&key)?.rider
    }

    pub fn soldier(&self, key: PlayerKey) -> Option<Entity> {
        self.players.get(&key)?.soldier
    }

    /// Put the state of tick `index` in `world`. The one-off effects of that
    /// tick are [`Cursor::events`], for the caller to play or not (a scrub
    /// does not).
    pub fn show(&mut self, world: &mut World, index: u32) {
        self.cursor.seek(&self.replay, index);
        let frame = self.cursor.frame();

        self.players.retain(|key, pawns| {
            let stays = frame.players.contains_key(key);
            if !stays {
                // Its pawns go with it (linked spawn).
                despawn(world, pawns.player);
            }
            stays
        });
        // Every rider exists before any contact names one.
        for (&key, state) in &frame.players {
            let pawns = self.players.entry(key).or_default();
            let player = *pawns
                .player
                .get_or_insert_with(|| spawn(world, (Player, PlayerId(state.info.id.clone()))));
            set(world, player, convert::profile(&state.info));
            set(world, player, convert::standing_out(state.standing));
            match (&state.rider, pawns.rider) {
                (Some(_), None) => pawns.rider = Some(spawn(world, (Rider, PawnOf(player)))),
                (None, Some(_)) => despawn(world, pawns.rider.take()),
                _ => {}
            }
            match (&state.soldier, pawns.soldier) {
                (Some(_), None) => {
                    pawns.soldier = Some(spawn(world, (Soldier, SoldierOf(player))));
                }
                (None, Some(_)) => despawn(world, pawns.soldier.take()),
                _ => {}
            }
        }
        let riders: HashMap<PlayerKey, Entity> = self
            .players
            .iter()
            .filter_map(|(&key, pawns)| Some((key, pawns.rider?)))
            .collect();
        for (key, state) in &frame.players {
            let Some(pawns) = self.players.get(key) else {
                continue;
            };
            if let (Some(rider), Some(entity)) = (&state.rider, pawns.rider) {
                show_rider(world, entity, rider, &riders);
            }
            if let (Some(soldier), Some(entity)) = (&state.soldier, pawns.soldier) {
                set(
                    world,
                    entity,
                    Footing {
                        position: DVec2::new(soldier.x, soldier.y),
                        aim: Aim {
                            yaw: soldier.yaw,
                            pitch: soldier.pitch,
                        },
                    },
                );
                set(
                    world,
                    entity,
                    SoldierState {
                        alive: soldier.alive,
                        ammo: soldier.ammo,
                        reload: soldier.reload,
                    },
                );
                show_input(world, entity, soldier.input);
            }
        }

        match &frame.arena {
            Some(arena) => {
                let entity = *self.arena.get_or_insert_with(|| spawn(world, Arena));
                set(
                    world,
                    entity,
                    ArenaSize {
                        width: arena.width,
                        height: arena.height,
                    },
                );
                set(world, entity, WallSegments(arena.walls.clone()));
                set(world, entity, convert::physics_out(&arena.sim));
                set(world, entity, convert::net_out(&arena.net));
                set(world, entity, shared::TurnInterval(arena.turn_interval));
            }
            None => despawn(world, self.arena.take()),
        }
        match &frame.status {
            Some(status) => {
                let entity = *self
                    .status
                    .get_or_insert_with(|| world.spawn(ReplayEntity).id());
                set(world, entity, convert::status_out(status));
                match &frame.announcement {
                    Some(a) => set(world, entity, convert::announcement_out(a)),
                    None => {
                        world.entity_mut(entity).remove::<shared::Announcement>();
                    }
                }
                match &frame.teams {
                    Some(teams) => set(
                        world,
                        entity,
                        shared::Teams(teams.iter().map(convert::team_out).collect()),
                    ),
                    None => {
                        world.entity_mut(entity).remove::<shared::Teams>();
                    }
                }
                match frame.fog {
                    Some(fog) => set(world, entity, convert::fog_out(fog)),
                    None => {
                        world.entity_mut(entity).remove::<shared::FogRules>();
                    }
                }
            }
            None => despawn(world, self.status.take()),
        }

        self.zones.retain(|key, entity| {
            let stays = frame.zones.contains_key(key);
            if !stays {
                despawn(world, Some(*entity));
            }
            stays
        });
        for (&key, zone) in &frame.zones {
            let owner = match zone.owner {
                Owner::Neutral => shared::ZoneOwner::Neutral,
                Owner::Team(team) => shared::ZoneOwner::Team(shared::TeamId(team)),
                Owner::Rider(player) => self
                    .players
                    .get(&player)
                    .and_then(|pawns| pawns.player)
                    .map_or(shared::ZoneOwner::Neutral, shared::ZoneOwner::Rider),
            };
            let shown = Zone {
                shape: convert::zone_shape(zone.region),
                owner,
            };
            let entity = *self
                .zones
                .entry(key)
                .or_insert_with(|| spawn(world, shown));
            set(world, entity, shown);
            set(
                world,
                entity,
                ZoneMeter {
                    progress: zone.progress,
                    state: convert::capturing(zone.state),
                },
            );
            set(
                world,
                entity,
                ZoneStyle {
                    segments: zone.segments,
                    spin: zone.spin,
                    full_spin: zone.full_spin,
                },
            );
        }
    }

    /// Despawn everything this playback spawned.
    pub fn clear(&mut self, world: &mut World) {
        for pawns in std::mem::take(&mut self.players).into_values() {
            despawn(world, pawns.player);
        }
        for entity in std::mem::take(&mut self.zones).into_values() {
            despawn(world, Some(entity));
        }
        despawn(world, self.arena.take());
        despawn(world, self.status.take());
    }
}

fn show_input(world: &mut World, entity: Entity, input: Option<crate::Input>) {
    let input = input.map(convert::input_out).unwrap_or_default();
    match world.get_mut::<ActionState<PlayerInput>>(entity) {
        Some(mut current) => current.0 = input,
        None => {
            world
                .entity_mut(entity)
                .insert(ActionState::<PlayerInput>(input));
        }
    }
}

fn show_rider(
    world: &mut World,
    entity: Entity,
    rider: &RiderState,
    riders: &HashMap<PlayerKey, Entity>,
) {
    set(
        world,
        entity,
        Pose::new(
            DVec2::new(rider.x, rider.y),
            convert::heading_vec(rider.heading),
        ),
    );
    set(
        world,
        entity,
        Life {
            alive: rider.alive,
            generation: rider.generation.map(LifeGeneration),
        },
    );
    match rider.drive {
        Some(drive) => {
            set(world, entity, convert::drive_out(drive));
            world.entity_mut(entity).remove::<DriveUnknown>();
        }
        None => {
            world.entity_mut(entity).insert(DriveUnknown);
        }
    }
    let contact = |contact: Contact| match contact {
        Contact::Wall => Some(shared::Contact::Wall),
        Contact::Trail(key) => riders.get(&key).copied().map(shared::Contact::Trail),
    };
    set(world, entity, SpeedMult(rider.speed));
    set(
        world,
        entity,
        Grinding {
            left: rider.grinding[0].and_then(contact),
            right: rider.grinding[1].and_then(contact),
        },
    );
    set(world, entity, Braking(rider.braking));
    set(world, entity, IsColliding(rider.colliding));
    set(world, entity, convert::trail_out(&rider.trail));
    show_input(world, entity, rider.input);
}
