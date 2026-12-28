//! A scripted rider's moves: a scene rider's `script`, one action per tick,
//! counted from its placement. An experience's scripted riders play it, and so do
//! the lab's scripted riders; a bot never needs one for its turns.
//!
//! The clock is [`DriveTick`], the tick the bots decide on: a runner (or a
//! director, per attempt) resets it, so a script and a bot share placement
//! tick 0. Inputs are one-shot: a tick without a move holds, or a lingering
//! turn would spin the rider.

use std::collections::BTreeMap;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::*;
use scene::Action;
use shared::{ActionState, PlayerInput, Turn};

use crate::GameSet;
use crate::bot::{BotDrive, DriveTick};

/// A rider's moves, by tick from placement ([`DriveTick`]).
#[derive(Component, Clone, Debug, Default)]
pub struct Script(pub BTreeMap<u32, Action>);

impl Script {
    /// The action due on `tick`, if any.
    pub fn at(&self, tick: u32) -> Option<Action> {
        self.0.get(&tick).copied()
    }

    /// Whether the script holds the brake on `tick`.
    pub fn brakes(&self, tick: u32) -> bool {
        self.0
            .range(..=tick)
            .rev()
            .find_map(|(_, action)| match action {
                Action::Brake => Some(true),
                Action::Release | Action::Respawn => Some(false),
                Action::Left | Action::Right => None,
            })
            .unwrap_or(false)
    }
}

/// Play the scripts: each scripted rider's turn due this tick, else hold, and
/// its brake.
/// Reads [`DriveTick`] before the bots' drive moves it on.
pub fn script_input(
    tick: Res<DriveTick>,
    mut riders: Query<(&Script, &mut ActionState<PlayerInput>)>,
) {
    for (script, mut input) in &mut riders {
        input.0 = PlayerInput {
            brake: script.brakes(tick.0),
            ..PlayerInput::from(match script.at(tick.0) {
                Some(Action::Left) => Turn::Left,
                Some(Action::Right) => Turn::Right,
                _ => Turn::None,
            })
        };
    }
}

/// Marks an app whose scripts are played, so a second call does nothing.
#[derive(Resource)]
struct ScriptsAdded;

/// Put [`script_input`] in `Input`, before the bots' [`BotDrive`] (so before
/// `simulate_riders`), and the clock it reads. The runner has configured the
/// sets ([`crate::configure_sets`]). Idempotent.
pub fn add_script_systems(app: &mut App) {
    if app.world().contains_resource::<ScriptsAdded>() {
        return;
    }
    app.insert_resource(ScriptsAdded);
    app.init_resource::<DriveTick>();
    app.add_systems(
        FixedUpdate,
        script_input.in_set(GameSet::Input).before(BotDrive),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_is_due_on_its_tick_only_and_the_rider_holds_between() {
        let mut world = World::new();
        world.insert_resource(DriveTick(0));
        let script = Script(BTreeMap::from([(2, Action::Left), (4, Action::Right)]));
        let rider = world
            .spawn((script, ActionState::<PlayerInput>::default()))
            .id();
        let mut schedule = Schedule::default();
        schedule.add_systems(script_input);
        let mut seen = Vec::new();
        for tick in 0..6 {
            world.resource_mut::<DriveTick>().0 = tick;
            schedule.run(&mut world);
            seen.push(world.get::<ActionState<PlayerInput>>(rider).unwrap().0.turn);
        }
        use Turn::{Left, None as Hold, Right};
        assert_eq!(seen, [Hold, Hold, Left, Hold, Right, Hold]);
    }

    #[test]
    fn a_brake_is_held_through_turns_until_released() {
        let script = Script(BTreeMap::from([
            (1, Action::Brake),
            (2, Action::Left),
            (4, Action::Release),
        ]));
        let held: Vec<bool> = (0..6).map(|tick| script.brakes(tick)).collect();
        assert_eq!(held, [false, true, true, true, false, false]);
    }
}
