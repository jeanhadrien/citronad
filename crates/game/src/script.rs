//! A scripted rider's moves: a scene rider's `script`, one action per tick,
//! counted from its placement. The tutorial's scene riders play it, and so do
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
use shared::{ActionState, PlayerInput};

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
}

/// Play the scripts: each scripted rider's turn due this tick, else hold.
/// Reads [`DriveTick`] before the bots' drive moves it on.
pub fn script_input(
    tick: Res<DriveTick>,
    mut riders: Query<(&Script, &mut ActionState<PlayerInput>)>,
) {
    for (script, mut input) in &mut riders {
        input.0 = match script.at(tick.0) {
            Some(Action::Left) => PlayerInput::TurnLeft,
            Some(Action::Right) => PlayerInput::TurnRight,
            _ => PlayerInput::None,
        };
    }
}

/// Put [`script_input`] in `Input`, before the bots' [`BotDrive`] (so before
/// `simulate_players`), and the clock it reads. The runner has configured the
/// sets ([`crate::configure_sets`]).
pub fn add_script_systems(app: &mut App) {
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
            seen.push(world.get::<ActionState<PlayerInput>>(rider).unwrap().0);
        }
        use PlayerInput::{None as Hold, TurnLeft, TurnRight};
        assert_eq!(seen, [Hold, Hold, TurnLeft, Hold, TurnRight, Hold]);
    }
}
