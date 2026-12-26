//! The local soldier's input (`docs/specs/gameplay/soldier.md`): the mouse
//! aims, the walk keys walk relative to the aim, the fire binding fires.
//!
//! [`follow_soldier`] (PreUpdate) keeps [`FirstPerson`] in step every frame:
//! which soldier is mine and alive, whether the game has the input, and the
//! aim, turned by the mouse at frame rate. The fixed-tick writers copy the
//! held walk and the aim into the soldier's `ActionState` (online
//! [`write_soldier_input`], with Lightyear's input buffering; a local game
//! `local::input`), as the rider's keys are. A shot is one-shot: online a
//! `FireShot` message, locally a `ShotOrders` entry, never a `PlayerInput`
//! field.
//!
//! While the soldier lives the keys are its own: the rider is dead and waits
//! (`keyboard::buffer_keyboard_input` drops the turn and brake presses), so
//! turn keys bound to letters of the walk keys do not also spectate or
//! respawn.

use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::prelude::*;
use client_core::play::{ChatState, FirstPerson, LocalSoldier, MenuState, ShotSeen};
use client_core::settings::{AimSettings, KeyAction, KeyBindings, RebindState};
use lightyear::prelude::input::native::{InputMarker, NativeBuffer};
use lightyear::prelude::{Client, Connected, MessageReceiver, MessageSender, Rollback};
use shared::protocol::{FireShot, ShotChannel, ShotFired};
use shared::{
    ActionState, Aim, Arena, Footing, PlayerInput, ShotOrders, SimParams, SoldierState, Walk,
};

/// Radians the view turns per pixel of mouse motion.
const MOUSE_SENSITIVITY: f32 = 0.0025;
/// The most the view looks up or down, in degrees (90 is straight up, where
/// the view's frame folds).
const PITCH_LIMIT_DEG: f32 = 89.0;

/// The aim's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct AimParams {
    #[reflect(@0.0001..=0.02)]
    pub mouse_sensitivity: f32,
    /// At most 89: at 90 the view's frame folds.
    #[reflect(@0.0..=89.0)]
    pub pitch_limit_deg: f32,
}

impl Default for AimParams {
    fn default() -> Self {
        Self {
            mouse_sensitivity: MOUSE_SENSITIVITY,
            pitch_limit_deg: PITCH_LIMIT_DEG,
        }
    }
}

/// What the fixed ticks give the local soldier: the walk held this frame,
/// already turned into the world by the aim.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoldierHold {
    pub walk: Walk,
}

/// The world-space walk for `forward` and `right` (each -1, 0 or 1) seen
/// from `yaw` (radians counterclockwise from +X): full speed in the wished
/// direction, diagonals included.
pub fn walk_toward(forward: f32, right: f32, yaw: f32) -> Walk {
    let (sin, cos) = yaw.sin_cos();
    let ahead = Vec2::new(cos, sin);
    // Z up: the right of a heading is a quarter turn clockwise.
    let side = Vec2::new(sin, -cos);
    let wish = (ahead * forward + side * right).clamp_length_max(1.0);
    let axis = |value: f32| (value * Walk::FULL as f32).round().clamp(-127.0, 127.0) as i8;
    Walk {
        x: axis(wish.x),
        y: axis(wish.y),
    }
}

/// `-1`, `0` or `1` from the held keys of two actions.
fn axis(
    keys: &ButtonInput<KeyCode>,
    bindings: &KeyBindings,
    plus: KeyAction,
    minus: KeyAction,
) -> f32 {
    f32::from(i8::from(bindings.pressed(plus, keys)))
        - f32::from(i8::from(bindings.pressed(minus, keys)))
}

/// The aim the view's yaw and pitch are, as the sim reads it.
pub fn aim_of(view: &FirstPerson) -> Aim {
    Aim::from_radians(view.yaw, view.pitch)
}

/// Keep [`FirstPerson`] and [`SoldierHold`] in step with the local soldier,
/// and fire on the fire binding. In `ClientInputSet`, before the rider's keys
/// (`buffer_keyboard_input` reads whether a soldier lives).
///
/// A new soldier looks where its footing does (its rider's heading). The
/// mouse turns the view only while the game has the input and the cursor is
/// captured ([`FirstPerson::aiming`]). A click fires when the room has the
/// raygun and the replicated state says the soldier may (GUN-2, GUN-3): the
/// server decides the shot, this only keeps clicks the server would drop off
/// the wire. Online it is a `FireShot`, locally a shot order of the tick.
#[allow(clippy::too_many_arguments)]
pub fn follow_soldier(
    (params, aim_settings, bindings): (Res<AimParams>, Res<AimSettings>, Res<KeyBindings>),
    menu: Res<MenuState>,
    chat: Res<ChatState>,
    rebind: Option<Res<RebindState>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    buttons: Option<Res<ButtonInput<MouseButton>>>,
    motion: Option<Res<AccumulatedMouseMotion>>,
    arena: Query<&SimParams, With<Arena>>,
    soldiers: Query<(Entity, &SoldierState, &Footing), With<LocalSoldier>>,
    mut view: ResMut<FirstPerson>,
    mut hold: ResMut<SoldierHold>,
    mut orders: Option<ResMut<ShotOrders>>,
    mut senders: Query<&mut MessageSender<FireShot>, (With<Client>, With<Connected>)>,
) {
    let soldier = soldiers.iter().find(|(_, state, _)| state.alive);
    let soldier_entity = soldier.map(|(entity, ..)| entity);
    if view.soldier != soldier_entity {
        if let Some((_, _, footing)) = soldier {
            view.yaw = footing.aim.yaw_radians() as f32;
            view.pitch = footing.aim.pitch_radians() as f32;
        }
        view.soldier = soldier_entity;
    }
    let captured = menu.captures_input()
        || chat.captures_input()
        || rebind.is_some_and(|rebind| rebind.capturing.is_some());
    let engaged = soldier.is_some() && !captured;
    if view.engaged != engaged {
        view.engaged = engaged;
    }

    if view.aiming()
        && let Some(motion) = motion
        && motion.delta != Vec2::ZERO
    {
        let limit = params.pitch_limit_deg.to_radians();
        // Right turns clockwise (the yaw falls), up looks up.
        let delta = motion.delta * params.mouse_sensitivity * aim_settings.sensitivity;
        let down = if aim_settings.invert_y {
            -delta.y
        } else {
            delta.y
        };
        view.yaw = (view.yaw - delta.x).rem_euclid(std::f32::consts::TAU);
        view.pitch = (view.pitch - down).clamp(-limit, limit);
    }

    let walk = match keys.as_deref().filter(|_| engaged) {
        Some(keys) => walk_toward(
            axis(keys, &bindings, KeyAction::Forward, KeyAction::Back),
            axis(
                keys,
                &bindings,
                KeyAction::StrafeRight,
                KeyAction::StrafeLeft,
            ),
            view.yaw,
        ),
        None => Walk::default(),
    };
    if hold.walk != walk {
        hold.walk = walk;
    }

    let Some((entity, state, _)) = soldier else {
        return;
    };
    let fired = buttons
        .is_some_and(|buttons| buttons.any_just_pressed(bindings.buttons(KeyAction::Fire)))
        || keys.is_some_and(|keys| bindings.just_pressed(KeyAction::Fire, &keys));
    let raygun = arena
        .single()
        .map_or(SimParams::DEFAULT.raygun, |p| p.raygun);
    if !(view.aiming() && fired && raygun && state.may_fire()) {
        return;
    }
    let aim = aim_of(&view);
    match orders.as_mut() {
        Some(orders) => orders.0.push((entity, aim)),
        None => {
            for mut sender in &mut senders {
                sender.send::<ShotChannel>(FireShot { aim });
            }
        }
    }
}

/// This tick's walk and aim of the local soldier (prediction). Skipped
/// during rollback, which replays Lightyear's recorded inputs.
pub fn write_soldier_input(
    rollback: Option<Res<Rollback>>,
    view: Res<FirstPerson>,
    hold: Res<SoldierHold>,
    mut soldiers: Query<
        &mut ActionState<PlayerInput>,
        (
            With<LocalSoldier>,
            With<InputMarker<PlayerInput>>,
            With<NativeBuffer<PlayerInput>>,
        ),
    >,
) {
    if rollback.is_some() {
        return;
    }
    for mut action in &mut soldiers {
        apply(&mut action, &view, &hold);
    }
}

/// Copy the held walk and the view's aim into a soldier's input. The aim
/// stays where it was left while the soldier is not engaged.
pub fn apply(action: &mut ActionState<PlayerInput>, view: &FirstPerson, hold: &SoldierHold) {
    let input = PlayerInput {
        walk: hold.walk,
        aim: aim_of(view),
        ..action.0
    };
    if action.0 != input {
        action.0 = input;
    }
}

/// The server's tracers, for render.
pub fn receive_shots(
    mut clients: Query<&mut MessageReceiver<ShotFired>, (With<Client>, With<Connected>)>,
    mut seen: MessageWriter<ShotSeen>,
) {
    for mut receiver in &mut clients {
        for shot in receiver.receive() {
            seen.write(ShotSeen(shot));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn the_walk_turns_with_the_view_and_a_diagonal_is_no_faster() {
        // Facing +X, forward is +X and right is -Y.
        assert_eq!(walk_toward(1.0, 0.0, 0.0), Walk { x: 127, y: 0 });
        assert_eq!(walk_toward(0.0, 1.0, 0.0), Walk { x: 0, y: -127 });
        // Facing +Y, right is +X.
        assert_eq!(walk_toward(0.0, 1.0, FRAC_PI_2), Walk { x: 127, y: 0 });
        let diagonal = walk_toward(1.0, 1.0, 0.0);
        let length = Vec2::new(f32::from(diagonal.x), f32::from(diagonal.y)).length();
        assert!((length - Walk::FULL as f32).abs() < 1.0, "{diagonal:?}");
        assert_eq!(walk_toward(0.0, 0.0, 1.0), Walk::default());
    }

    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<AimParams>();
        world.init_resource::<AimSettings>();
        world.init_resource::<KeyBindings>();
        world.insert_resource(MenuState {
            open: false,
            block_this_frame: false,
            screen: client_core::play::MenuScreen::Main,
        });
        world.init_resource::<ChatState>();
        world.init_resource::<FirstPerson>();
        world.init_resource::<SoldierHold>();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<ButtonInput<MouseButton>>();
        world.init_resource::<AccumulatedMouseMotion>();
        world.init_resource::<ShotOrders>();
        world
    }

    fn soldier(world: &mut World, aim: Aim, state: SoldierState) -> Entity {
        world
            .spawn((
                LocalSoldier,
                Footing {
                    position: Default::default(),
                    aim,
                },
                state,
            ))
            .id()
    }

    #[test]
    fn a_new_soldier_looks_along_its_footing_and_the_mouse_turns_it() {
        let mut world = world();
        let entity = soldier(&mut world, Aim::along(Vec2::Y), SoldierState::armed(1));
        world.run_system_once(follow_soldier).unwrap();
        let view = *world.resource::<FirstPerson>();
        assert_eq!(view.soldier, Some(entity));
        assert!(view.engaged);
        assert!((view.yaw - FRAC_PI_2).abs() < 1e-4);
        // The mouse to the right turns clockwise, up looks up.
        world.resource_mut::<AccumulatedMouseMotion>().delta = Vec2::new(100.0, -40.0);
        world.run_system_once(follow_soldier).unwrap();
        let params = AimParams::default();
        let view = *world.resource::<FirstPerson>();
        assert!((view.yaw - (FRAC_PI_2 - 100.0 * params.mouse_sensitivity)).abs() < 1e-4);
        assert!((view.pitch - 40.0 * params.mouse_sensitivity).abs() < 1e-4);
        // A free cursor does not aim.
        world.resource_mut::<FirstPerson>().pointer_free = true;
        world.run_system_once(follow_soldier).unwrap();
        assert_eq!(world.resource::<FirstPerson>().yaw, view.yaw);
    }

    #[test]
    fn a_click_fires_only_when_the_soldier_may_and_the_game_has_the_input() {
        let mut world = world();
        let entity = soldier(&mut world, Aim::default(), SoldierState::armed(1));
        world
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        world.run_system_once(follow_soldier).unwrap();
        assert_eq!(
            world.resource::<ShotOrders>().0,
            vec![(entity, Aim::default())]
        );
        world.resource_mut::<ShotOrders>().0.clear();
        // Out of ammo: nothing leaves (GUN-3).
        world.entity_mut(entity).insert(SoldierState::armed(0));
        world.run_system_once(follow_soldier).unwrap();
        assert!(world.resource::<ShotOrders>().0.is_empty());
        // The menu has the input: no shot, no walk.
        world.entity_mut(entity).insert(SoldierState::armed(1));
        world.resource_mut::<MenuState>().open = true;
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyW);
        world.run_system_once(follow_soldier).unwrap();
        assert!(world.resource::<ShotOrders>().0.is_empty());
        assert!(!world.resource::<FirstPerson>().engaged);
        assert_eq!(world.resource::<SoldierHold>().walk, Walk::default());
    }

    #[test]
    fn a_fallen_soldier_ends_the_first_person_view() {
        let mut world = world();
        let entity = soldier(&mut world, Aim::default(), SoldierState::armed(1));
        world.run_system_once(follow_soldier).unwrap();
        assert!(world.resource::<FirstPerson>().active());
        world.entity_mut(entity).insert(SoldierState::default());
        world.run_system_once(follow_soldier).unwrap();
        let view = world.resource::<FirstPerson>();
        assert!(!view.active() && !view.engaged);
    }
}
