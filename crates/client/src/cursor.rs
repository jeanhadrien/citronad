//! The mouse belongs to the soldier while the game has the input
//! (`FirstPerson::engaged`, `docs/specs/gameplay/soldier.md` SOL-2): the
//! cursor is hidden and locked to the window, and given back whenever that
//! ends: back on a rider, fallen, the menu or the chat open, the window out of
//! focus, the workbench open. The debug panel and the F3 overlay only draw,
//! so they leave the mouse to the game.
//!
//! A browser grants the pointer lock only on a click and drops it on its own
//! (Escape, a tab switch) without telling the window: there the lock is asked
//! for on a click and read back from the page (`platform::pointer_locked`).
//! [`FirstPerson::pointer_free`] tells the aim whether the mouse is the
//! game's; it follows a frame later, so the click that asks for a lock never
//! fires.

use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use client_core::platform;
use client_core::play::FirstPerson;

/// How long a browser may take to grant a requested lock before the request
/// counts as refused, in seconds.
const LOCK_GRACE_SECS: f64 = 1.0;

/// Grab or release the cursor as the soldier's control comes and goes. In
/// `Update`, after the session's input has decided `engaged`. Touches the
/// cursor only when its state must change: every write asks the window
/// again.
pub fn capture_cursor(
    time: Res<Time<Real>>,
    buttons: Option<Res<ButtonInput<MouseButton>>>,
    #[cfg(all(feature = "workbench", not(target_family = "wasm")))] workbench: Option<
        Res<crate::workbench::Workbench>,
    >,
    mut view: ResMut<FirstPerson>,
    mut windows: Query<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
    mut requested: Local<Option<f64>>,
) {
    let Ok((window, mut cursor)) = windows.single_mut() else {
        return;
    };
    #[cfg(all(feature = "workbench", not(target_family = "wasm")))]
    let panel_open = workbench.is_some_and(|bench| bench.open);
    #[cfg(not(all(feature = "workbench", not(target_family = "wasm"))))]
    let panel_open = false;
    let want = view.engaged && window.focused && !panel_open;
    let grabbed = cursor.grab_mode != CursorGrabMode::None;
    let now = time.elapsed_secs_f64();
    let release = |cursor: &mut Mut<CursorOptions>| {
        if cursor.grab_mode != CursorGrabMode::None || !cursor.visible {
            cursor.grab_mode = CursorGrabMode::None;
            cursor.visible = true;
        }
    };

    let held = match platform::pointer_locked() {
        _ if !want => {
            release(&mut cursor);
            *requested = None;
            false
        }
        // A browser: the page says whether the lock holds.
        Some(true) => {
            *requested = None;
            true
        }
        Some(false) => {
            let pending = requested.is_some_and(|at| now - at < LOCK_GRACE_SECS);
            let clicked = buttons.is_some_and(|b| b.just_pressed(MouseButton::Left));
            if clicked && !pending {
                cursor.grab_mode = CursorGrabMode::Locked;
                cursor.visible = false;
                *requested = Some(now);
            } else if !pending {
                // Refused, or dropped by the browser: show the cursor again.
                release(&mut cursor);
            }
            false
        }
        // Natively a grab holds until released (Locked falls back to
        // Confined where the platform has no lock).
        None => {
            if !grabbed {
                cursor.grab_mode = CursorGrabMode::Locked;
                cursor.visible = false;
            }
            true
        }
    };
    if view.pointer_free == held {
        view.pointer_free = !held;
    }
}
