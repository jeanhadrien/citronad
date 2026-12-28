//! The letters the player's keyboard prints, for the key names on screen.
//! Default keys are positions, first named by their QWERTY letter; this renames
//! them where the system tells the layout (Windows, Chromium). Elsewhere each
//! letter is learned at its first press ([`learn`]).

use bevy::ecs::system::NonSendMarker;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use client_core::settings::{Binding, InputCode, KeyBindings};

/// Rename the keys that still have their QWERTY name. Runs when the bindings
/// change, for a reset to the defaults. On the main thread: Windows keeps a
/// layout per thread.
pub fn name_keys(mut bindings: ResMut<KeyBindings>, _main: NonSendMarker) {
    let wrong: Vec<(KeyCode, String)> = bindings
        .bound()
        .filter_map(|binding| {
            let InputCode::Key(code) = binding.code else {
                return None;
            };
            let letter = printed(code).filter(|letter| letter.chars().all(char::is_alphabetic))?;
            let default = *binding == Binding::from_code(code);
            (default && letter != binding.label).then_some((code, letter))
        })
        .collect();
    for (code, letter) in wrong {
        bindings.rename(code, &letter);
    }
}

/// Name the bound letter keys as the keyboard prints them, from what each press
/// types: a layout the system could not tell us still shows right.
pub fn learn(
    mut presses: MessageReader<KeyboardInput>,
    held: Res<ButtonInput<KeyCode>>,
    mut bindings: ResMut<KeyBindings>,
) {
    // Alt types other characters than the printed one.
    let alt = held.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    for press in presses.read().filter(|_| !alt) {
        let Key::Character(typed) = &press.logical_key else {
            continue;
        };
        let letter = typed.to_uppercase();
        if letter.chars().count() == 1
            && letter.chars().all(char::is_alphabetic)
            && bindings.misnames(press.key_code, &letter)
        {
            bindings.rename(press.key_code, &letter);
        }
    }
}

#[cfg(windows)]
fn printed(code: KeyCode) -> Option<String> {
    use KeyCode::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK, MapVirtualKeyW,
    };
    /// The letter rows and the scan code of their first key.
    const ROWS: [(u32, &[KeyCode]); 3] = [
        (
            0x10,
            &[KeyQ, KeyW, KeyE, KeyR, KeyT, KeyY, KeyU, KeyI, KeyO, KeyP],
        ),
        (
            0x1E,
            &[
                KeyA, KeyS, KeyD, KeyF, KeyG, KeyH, KeyJ, KeyK, KeyL, Semicolon,
            ],
        ),
        (0x2C, &[KeyZ, KeyX, KeyC, KeyV, KeyB, KeyN, KeyM]),
    ];
    let scan = ROWS.iter().find_map(|(first, row)| {
        let column = row.iter().position(|key| *key == code)?;
        Some(first + column as u32)
    })?;
    // SAFETY: plain values in and out; 0 means no translation.
    let typed = unsafe { MapVirtualKeyW(MapVirtualKeyW(scan, MAPVK_VSC_TO_VK), MAPVK_VK_TO_CHAR) };
    // A dead key has the top bit set, which is no `char`.
    let letter = char::from_u32(typed).filter(|c| *c != '\0')?;
    Some(letter.to_uppercase().to_string())
}

#[cfg(target_family = "wasm")]
fn printed(code: KeyCode) -> Option<String> {
    let layout = client_core::platform::keyboard_layout()?;
    let keys: std::collections::HashMap<String, String> = serde_json::from_str(&layout).ok()?;
    Some(keys.get(&format!("{code:?}"))?.to_uppercase())
}

#[cfg(not(any(windows, target_family = "wasm")))]
fn printed(_: KeyCode) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::input::ButtonState;
    use client_core::settings::KeyAction;

    #[test]
    fn a_press_teaches_the_letter_its_key_prints() {
        let mut world = World::new();
        world.init_resource::<Messages<KeyboardInput>>();
        world.init_resource::<ButtonInput<KeyCode>>();
        world.init_resource::<KeyBindings>();
        let mut typed = |text: &str| {
            world.resource_mut::<Messages<KeyboardInput>>().clear();
            world.write_message(KeyboardInput {
                key_code: KeyCode::KeyA,
                logical_key: Key::Character(text.into()),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            world.run_system_once(learn).unwrap();
            let bindings = world.resource::<KeyBindings>();
            bindings.first_label(KeyAction::Left).unwrap().to_owned()
        };
        assert_eq!(typed("1"), "A", "not a letter");
        assert_eq!(typed("q"), "Q");
    }
}
