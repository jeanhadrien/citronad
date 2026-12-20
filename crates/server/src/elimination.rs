//! Turns the sim's raw death log into rated elimination events.
//!
//! Rated ids are resolved at the death tick, before any despawn: bots use
//! their build identity, humans their verified account (`acct:<id>`). A human
//! without an account (an unranked server) has no rated id and is skipped.
//! Nothing here talks to the network; the ranked announcer drains
//! [`Eliminations`].

use bevy::prelude::*;
use shared::{
    DeathLog, Elimination, Life, PawnOf, Player, Rider, Soldier, SoldierOf, SoldierState,
    resolve_eliminations,
};

use crate::ranked::AccountId;
use game::bot::BotBrain;
use game::round::MatchState;
use shared::MatchPhase;

/// Identity the rating pool knows a rider by (`bot:<personality>:<skill>`, or a
/// human id).
pub type RatedId = String;

/// Resolved eliminations awaiting a consumer (the future manager reporter).
#[derive(Resource, Default, Debug)]
pub struct Eliminations(pub Vec<Elimination<RatedId>>);

/// Upper bound on unconsumed eliminations kept in memory.
const MAX_PENDING: usize = 1024;

type PlayerIdentities<'w, 's> =
    Query<'w, 's, (Option<&'static AccountId>, Option<&'static BotBrain>), With<Player>>;

/// The rating identity of a rider's player: its bot build, or its verified
/// account.
fn rated_id_of(account: Option<&AccountId>, bot: Option<&BotBrain>) -> Option<RatedId> {
    match (bot, account) {
        (Some(bot), _) => Some(bot.brain.build.rating_id()),
        (None, Some(account)) => Some(format!("acct:{}", account.id)),
        (None, None) => None,
    }
}

/// Resolve the sim's `DeathLog` into [`Eliminations`]. Runs in
/// `GameSet::Observe`, right after `simulate_riders`, so the alive set is the
/// end-of-tick state and nobody has been despawned yet. Only reads the log:
/// `game` drains it at the end of the tick.
pub fn resolve_deaths(
    deaths: Res<DeathLog>,
    mut out: ResMut<Eliminations>,
    riders: Query<(&PawnOf, &Life), With<Rider>>,
    soldiers: Query<(&SoldierOf, &SoldierState), With<Soldier>>,
    players: PlayerIdentities,
    state: Option<Res<MatchState>>,
) {
    // A wind-down death comes after the round was decided: it rates nothing.
    let decided = state.is_some_and(|state| state.phase() == MatchPhase::WindDown);
    if decided || deaths.0.is_empty() {
        return;
    }
    let player_id = |player: Entity| -> Option<RatedId> {
        let (account, bot) = players.get(player).ok()?;
        rated_id_of(account, bot)
    };
    // A pawn is a rider or a soldier; a player on foot is alive (SOL-11).
    let rated_id = |pawn: Entity| {
        let player = riders
            .get(pawn)
            .map(|(of, _)| of.0)
            .or_else(|_| soldiers.get(pawn).map(|(of, _)| of.0))
            .ok()?;
        player_id(player)
    };
    // Never both: a player's rider is dead while it is on foot.
    let alive: Vec<RatedId> = riders
        .iter()
        .filter(|(_, life)| life.alive)
        .map(|(of, _)| of.0)
        .chain(
            soldiers
                .iter()
                .filter(|(_, state)| state.alive)
                .map(|(of, _)| of.0),
        )
        .filter_map(player_id)
        .collect();

    out.0
        .extend(resolve_eliminations(&deaths.0, rated_id, &alive));
    // Only a ranked server drains these: keep the newest events only, never grow forever.
    let excess = out.0.len().saturating_sub(MAX_PENDING);
    out.0.drain(..excess);
}
