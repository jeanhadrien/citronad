//! Server-side bot management: what the server adds to the bots of `game::bot`.
//!
//! The ECS side of the bots lives in `game::bot` (seats, driving, the roster's
//! seats and their respawns, the debug writer, the valve); this module adds
//! the server's own parts: `load` (the rayon
//! pool behind `game::bot::BotFan`, the `BOT_VALVE` switch), `fill` (only the
//! bots the humans need, `[server] min_riders`), `debug_from_env`, and the
//! planning-time sample (`record_bot_cost`).

pub mod fill;
pub mod load;

use bevy::prelude::*;
use bots::config::BotBuild;
use shared::Player;

use game::bot::{BotBrain, BotDebugConfig, BotTickCost, bot_brain_input};
pub use load::BotThreads;

/// The bot debug gate from the process environment (`CITRONAD_BOT_DEBUG`), read
/// once at startup.
pub fn debug_from_env() -> BotDebugConfig {
    BotDebugConfig::from_map(&|key| std::env::var(key).ok())
}

/// Seat `roster` (may be empty) and drive it (`game::bot::add_drive`); with
/// `min_riders`, only the bots [`fill`] asks for. Dead bots are placed in
/// `GameSet::Spawn` after the humans' respawns (`add_core` orders
/// `handle_respawns` before `respawn_bots`), so both see each other. Call
/// after `add_core`.
pub fn add_bots(
    app: &mut App,
    roster: Vec<BotBuild>,
    min_riders: Option<u32>,
    debug: BotDebugConfig,
) {
    // The mode's systems added the drive already, with the default gate.
    app.insert_resource(debug);
    match min_riders {
        None => game::bot::add_bots(app, roster, debug),
        Some(min_riders) => {
            game::bot::add_bots(app, Vec::new(), debug);
            app.insert_resource(fill::BotFill {
                min_riders,
                builds: roster,
            });
            app.add_systems(
                FixedUpdate,
                // After a roster swap of the break, so it seats the new builds.
                fill::fill_bots
                    .in_set(game::GameSet::Break)
                    .after(crate::tuning::apply_pending),
            );
        }
    }
    add_figures(app);
}

/// `record_bot_cost`: in `Input`, after the bots wrote their
/// input (it reads what `bot_brain_input` left, before the sim runs).
fn add_figures(app: &mut App) {
    app.add_systems(
        FixedUpdate,
        record_bot_cost
            .in_set(game::GameSet::Input)
            .after(bot_brain_input),
    );
}

/// The tick's whole look-plan-emit time into `stats` (`bot_plan`), only while
/// the room has bot seats.
fn record_bot_cost(
    cost: Res<BotTickCost>,
    seats: Query<(), (With<BotBrain>, With<Player>)>,
    samples: Option<ResMut<crate::stats::Samples>>,
) {
    if let Some(mut samples) = samples
        && !seats.is_empty()
    {
        samples.bot_plan(cost.ms);
    }
}
