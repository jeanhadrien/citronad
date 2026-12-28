//! The letters the player's keyboard prints, for the key names on screen.
//! Default keys are positions, first named by their QWERTY letter; this renames
//! them where the system tells the layout (Windows, Chromium). Elsewhere each
//! letter is learned at its first press (`input::learn_key_names`).

use bevy::ecs::system::NonSendMarker;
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
