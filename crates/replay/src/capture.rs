//! Reading the state of a tick from a world, as a [`Frame`]. Players are
//! keyed by their `PlayerId`, so a client whose entities change keeps one
//! player.

use std::collections::HashMap;

use bevy_ecs::prelude::*;
use shared::{
    ActionState, Announcement, Arena, ArenaSize, Braking, Drive, FogRules, Footing, Grinding,
    IsColliding, Life, MatchStatus, NetParams, OnFoot, Pawn, Player, PlayerId, PlayerInput, Pose,
    Profile, SimParams, SoldierState, SpeedMult, Teams, Trail, TurnInterval, WallSegments, Zone,
    ZoneMeter, ZoneStyle,
};

use crate::convert;
use crate::frame::*;

/// What the recording runner knows of a pawn beyond what everyone sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Knowledge {
    /// It runs or predicts this pawn: its `Drive` and input are real.
    Full,
    /// Someone else's pawn on a predicting client: they read as unknown.
    Seen,
}

/// Keys of one recording.
#[derive(Default)]
pub struct Capture {
    by_id: HashMap<String, PlayerKey>,
    /// This tick's players by their entity and by their pawns'.
    by_entity: HashMap<Entity, PlayerKey>,
    zones: HashMap<Entity, u16>,
    next_zone: u16,
}

impl Capture {
    /// The player behind `entity` (a player or one of its pawns) at the last
    /// [`Self::frame`].
    pub fn key_of(&self, entity: Entity) -> Option<PlayerKey> {
        self.by_entity.get(&entity).copied()
    }

    /// The key of the `PlayerId` label `id`.
    pub fn key_of_id(&self, id: &str) -> Option<PlayerKey> {
        self.by_id.get(id).copied()
    }

    /// Learn this tick's players and pawns, before [`Self::frame`] or an
    /// event needs them.
    pub fn index(&mut self, world: &mut World) {
        self.by_entity.clear();
        let mut query = world.query_filtered::<
            (Entity, &PlayerId, Option<&Pawn>, Option<&OnFoot>),
            With<Player>,
        >();
        for (entity, id, pawn, on_foot) in query.iter(world) {
            let key = match self.by_id.get(&id.0) {
                Some(&key) => key,
                None => {
                    let Ok(next) = u16::try_from(self.by_id.len()) else {
                        continue;
                    };
                    self.by_id.insert(id.0.clone(), PlayerKey(next));
                    PlayerKey(next)
                }
            };
            self.by_entity.insert(entity, key);
            if let Some(pawn) = pawn {
                self.by_entity.insert(pawn.get(), key);
            }
            if let Some(soldier) = on_foot {
                self.by_entity.insert(soldier.get(), key);
            }
        }
    }

    /// The world's state now. `knowledge` says, per pawn, what is real here.
    pub fn frame(
        &mut self,
        world: &mut World,
        knowledge: impl Fn(&World, Entity) -> Knowledge,
    ) -> Frame {
        self.index(world);
        let mut frame = Frame::default();
        let mut players = world.query_filtered::<Entity, (With<Player>, With<PlayerId>)>();
        for entity in players.iter(world).collect::<Vec<_>>() {
            let Some(&key) = self.by_entity.get(&entity) else {
                continue;
            };
            let player = world.entity(entity);
            let (Some(id), Some(profile)) = (player.get::<PlayerId>(), player.get::<Profile>())
            else {
                continue;
            };
            let state = PlayerState {
                info: convert::info(id, profile),
                standing: player
                    .get::<shared::Standing>()
                    .map(convert::standing)
                    .unwrap_or_default(),
                rider: player
                    .get::<Pawn>()
                    .and_then(|pawn| self.rider(world, pawn.get(), &knowledge)),
                soldier: player
                    .get::<OnFoot>()
                    .and_then(|soldier| soldier_frame(world, soldier.get(), &knowledge)),
            };
            frame.players.insert(key, state);
        }
        self.room(world, &mut frame);
        frame
    }

    fn rider(
        &self,
        world: &World,
        entity: Entity,
        knowledge: &impl Fn(&World, Entity) -> Knowledge,
    ) -> Option<RiderState> {
        let rider = world.get_entity(entity).ok()?;
        let pose = rider.get::<Pose>()?;
        let life = rider.get::<Life>()?;
        let full = knowledge(world, entity) == Knowledge::Full;
        let contact = |contact: shared::Contact<Entity>| match contact {
            shared::Contact::Wall => Some(Contact::Wall),
            shared::Contact::Trail(rider) => self.key_of(rider).map(Contact::Trail),
        };
        let grinding = rider.get::<Grinding>().copied().unwrap_or_default();
        Some(RiderState {
            x: pose.position.x,
            y: pose.position.y,
            heading: convert::heading(pose.heading),
            alive: life.alive,
            generation: life.generation.map(|g| g.0),
            drive: rider.get::<Drive>().filter(|_| full).map(convert::drive),
            speed: rider.get::<SpeedMult>().map_or(0.0, |s| s.0),
            grinding: [
                grinding.left.and_then(contact),
                grinding.right.and_then(contact),
            ],
            braking: rider.get::<Braking>().is_some_and(|b| b.0),
            colliding: full && rider.get::<IsColliding>().is_some_and(|c| c.0),
            trail: rider
                .get::<Trail>()
                .map(|trail| trail.0.iter().map(|c| [c.x, c.y]).collect())
                .unwrap_or_default(),
            input: rider
                .get::<ActionState<PlayerInput>>()
                .filter(|_| full)
                .map(|action| convert::input(&action.0)),
        })
    }

    fn room(&mut self, world: &mut World, frame: &mut Frame) {
        let mut arenas = world.query_filtered::<(
            &ArenaSize,
            &WallSegments,
            &SimParams,
            &NetParams,
            &TurnInterval,
        ), With<Arena>>();
        frame.arena = arenas
            .iter(world)
            .next()
            .map(|(size, walls, sim, net, turn)| ArenaState {
                width: size.width,
                height: size.height,
                walls: walls.0.clone(),
                sim: convert::physics(sim),
                net: convert::net(net),
                turn_interval: turn.0,
            });
        let mut statuses = world.query::<(
            &MatchStatus,
            Option<&Announcement>,
            Option<&Teams>,
            Option<&FogRules>,
        )>();
        if let Some((status, announcement, teams, fog)) = statuses.iter(world).next() {
            frame.status = Some(convert::status(status));
            frame.announcement = announcement.map(convert::announcement);
            frame.teams = teams.map(|teams| teams.0.iter().map(convert::team).collect());
            frame.fog = fog.map(convert::fog);
        }
        let mut zones = world.query::<(Entity, &Zone, &ZoneMeter, &ZoneStyle)>();
        for (entity, zone, meter, style) in zones.iter(world) {
            let key = *self.zones.entry(entity).or_insert_with(|| {
                let key = self.next_zone;
                self.next_zone = self.next_zone.wrapping_add(1);
                key
            });
            let owner = match zone.owner {
                shared::ZoneOwner::Neutral => Owner::Neutral,
                shared::ZoneOwner::Team(team) => Owner::Team(team.0),
                shared::ZoneOwner::Rider(player) => self
                    .by_entity
                    .get(&player)
                    .map_or(Owner::Neutral, |&key| Owner::Rider(key)),
            };
            frame
                .zones
                .insert(key, convert::zone(zone, owner, meter, style));
        }
    }
}

fn soldier_frame(
    world: &World,
    entity: Entity,
    knowledge: &impl Fn(&World, Entity) -> Knowledge,
) -> Option<SoldierFrame> {
    let soldier = world.get_entity(entity).ok()?;
    let footing = soldier.get::<Footing>()?;
    let state = soldier.get::<SoldierState>()?;
    let full = knowledge(world, entity) == Knowledge::Full;
    Some(SoldierFrame {
        x: footing.position.x,
        y: footing.position.y,
        yaw: footing.aim.yaw,
        pitch: footing.aim.pitch,
        alive: state.alive,
        ammo: state.ammo,
        reload: state.reload,
        input: soldier
            .get::<ActionState<PlayerInput>>()
            .filter(|_| full)
            .map(|action| convert::input(&action.0)),
    })
}
