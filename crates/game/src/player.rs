//! Players as the ECS runners see them: who is a human, who is not placed yet,
//! the world's lineup for the match flow, retiring them. A player plays with
//! its rider ([`crate::rider`]); the match judges players.

use bevy_ecs::prelude::*;
use shared::{Life, Pawn, Player, Roster, Standing, TeamId};

use crate::bot::BotBrain;
use crate::draws::{JoinOrder, RiderIndex};

/// A player a person controls (the others are bots or scripted riders). Its
/// rider's `Life` carries a generation (the runner spawns it so:
/// `Life::unplaced(Some(..))`); a human with none could not be asked for a
/// respawn.
#[derive(Component)]
pub struct Human;

/// A player that is not a human: a bot, or an experience's scripted rider. Added
/// by [`crate::bot::seat`], so every non-human player carries it; a runner
/// keys non-human handling on it (the server replicates these to every
/// client) rather than on the absence of [`Human`].
#[derive(Component)]
pub struct Seated;

/// Debug guard: every new player is a [`Human`] or [`Seated`], in the bundle it
/// is spawned with (observers on `Add` run once the whole bundle is in). A
/// player that is neither would silently miss a runner's non-human handling.
/// Runners register it where they spawn players themselves; a client that
/// receives replicated players does not (they carry neither marker).
pub fn assert_player_is_classified(
    add: On<Add<Player>>,
    classified: Query<(), Or<(With<Human>, With<Seated>)>>,
) {
    debug_assert!(
        classified.contains(add.entity),
        "player {:?} is neither Human nor Seated: spawn bots through `game::bot::seat`",
        add.entity
    );
}

/// A human player whose rider has not been placed yet (placed on the next
/// fixed tick when the match allows it, else when the next round starts).
#[derive(Component)]
pub struct InitialSpawn;

/// Whether respawns happen, set by the runner from its director: a match lets
/// riders respawn by its flow; an experience places riders itself.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Respawns {
    ByMatch,
    Never,
}

/// Whether `player` is alive: its rider rides, or it is on foot (SOL-11).
pub fn is_alive(world: &World, player: Entity) -> bool {
    crate::rider::rider_of(world, player)
        .and_then(|rider| world.get::<Life>(rider))
        .is_some_and(|life| life.alive)
        || crate::soldier::on_foot(world, player)
}

/// Every player in the room, sorted so placement is stable: what the flow
/// sees of the world. A player is alive while its rider rides or its soldier
/// lives (SOL-11).
#[derive(Debug, Default)]
pub struct Players {
    /// (player, alive, human).
    pub all: Vec<(Entity, bool, bool)>,
    pub alive: Vec<Entity>,
    /// Each player's team, in the order of `all`.
    pub teams: Vec<Option<TeamId>>,
}

impl Players {
    pub fn of(world: &mut World) -> Self {
        let mut found: Vec<(Entity, Option<Entity>, bool, Option<TeamId>)> = world
            .query_filtered::<(Entity, Option<&Pawn>, Has<Human>, Option<&Standing>), With<Player>>(
            )
            .iter(world)
            .map(|(entity, pawn, human, standing)| {
                let team = standing.and_then(|s| s.team);
                (entity, pawn.map(Pawn::get), human, team)
            })
            .collect();
        found.sort_by_key(|(entity, ..)| *entity);
        let all: Vec<(Entity, bool, bool)> = found
            .iter()
            .map(|&(entity, pawn, human, _)| {
                let riding = pawn
                    .and_then(|pawn| world.get::<Life>(pawn))
                    .is_some_and(|life| life.alive);
                (
                    entity,
                    riding || crate::soldier::on_foot(world, entity),
                    human,
                )
            })
            .collect();
        let alive = all
            .iter()
            .filter(|(_, alive, _)| *alive)
            .map(|(entity, ..)| *entity)
            .collect();
        let teams = found.into_iter().map(|(.., team)| team).collect();
        Self { all, alive, teams }
    }

    /// Every player in the stable order rules are judged in: bots by seat,
    /// then humans by join order, so entity bits decide nothing in a real room.
    pub fn ordered(&self, world: &World) -> Vec<Entity> {
        let mut order: Vec<Entity> = self.all.iter().map(|&(entity, ..)| entity).collect();
        order.sort_by_key(|&entity| {
            let index = player_index(world, entity);
            (index.is_none(), index, entity)
        });
        order
    }

    /// What `shared::MatchFlow` reads of the players, without teams.
    pub fn roster(&self) -> Roster<'_> {
        let humans = |alive_only: bool| {
            self.all
                .iter()
                .filter(|(_, alive, human)| *human && (*alive || !alive_only))
                .count()
        };
        Roster {
            riders: self.all.len(),
            humans: humans(false),
            alive: &self.alive,
            humans_alive: humans(true),
            team_sizes: &[],
            teams_alive: &[],
        }
    }
}

/// The index a player's seeded draws use: a bot's seat, a human's join
/// order; `None` for a player with neither (only in bare test worlds).
pub(crate) fn player_index(world: &World, entity: Entity) -> Option<RiderIndex> {
    let player = world.get_entity(entity).ok()?;
    if let Some(bot) = player.get::<BotBrain>() {
        return Some(RiderIndex::Seat(bot.brain.slot()));
    }
    player
        .get::<JoinOrder>()
        .map(|order| RiderIndex::Admitted(order.0))
}

/// Stop the players' riders where they are: dead, trail gone, as after a
/// crash, and retire their soldiers. Used on the round's survivors, who would
/// otherwise keep riding through the break (and could die in it, which would
/// reach the ranked reports).
pub fn retire(world: &mut World, players: &[Entity]) {
    let riders: Vec<Entity> = players
        .iter()
        .filter_map(|&player| crate::rider::rider_of(world, player))
        .collect();
    crate::rider::stop(world, &riders);
    crate::soldier::retire(world, players);
}
