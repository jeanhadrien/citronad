//! The menu's text fields: Bevy's `TextInput` (`EditableText`) bound to menu
//! state (player name, host file name and TOML, online room name and
//! password).
//!
//! A field owns its text while the player types: [`pull_fields`] copies each
//! edit into the state right after Bevy applies it, and the menu tree is not
//! rebuilt for it (the edited values stay out of `state_hash`), so focus,
//! caret, selection and scroll survive. Code that changes the state instead
//! (a preset picked, a file loaded, a name reset) reaches the field through
//! [`push_fields`].

use std::borrow::Cow;

use bevy::clipboard::Clipboard;
use bevy::ecs::system::SystemParam;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input_focus::tab_navigation::TabIndex;
use bevy::input_focus::{AutoFocus, FocusedInput, InputFocus};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{
    EditableText, EditableTextFilter, FontCx, LayoutCx, TextCursorStyle, TextEdit,
    TextReadWriteMode,
};
use bevy::ui_widgets::TextInput;
use bevy_flair::prelude::ClassList;
use client_core::play::MenuState;
use client_core::settings::PlayerName;
use client_core::theme::Theme;
use shared::protocol::MAX_NAME_CHARS;

use super::host_configs::HostConfigStore;
use super::state::MenuUiState;

/// Maximum characters of a saved host config's file name.
const MAX_FILE_NAME_CHARS: usize = 32;
/// Maximum characters of an online room's name.
const MAX_ROOM_NAME_CHARS: usize = 32;
/// Maximum characters of an online room's password.
const MAX_PASSWORD_CHARS: usize = 64;
/// Shown for each character of a hidden password.
const MASK: char = '•';

/// Which menu value a text field edits.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum TextField {
    PlayerName,
    HostFileName,
    HostToml,
    RoomName,
    RoomPassword,
}

impl TextField {
    fn max_chars(self) -> Option<usize> {
        match self {
            Self::PlayerName => Some(MAX_NAME_CHARS),
            Self::HostFileName => Some(MAX_FILE_NAME_CHARS),
            Self::HostToml => None,
            Self::RoomName => Some(MAX_ROOM_NAME_CHARS),
            Self::RoomPassword => Some(MAX_PASSWORD_CHARS),
        }
    }

    pub(super) fn multiline(self) -> bool {
        self == Self::HostToml
    }

    /// What the field shows for the current state.
    fn display<'a>(
        self,
        name: &'a PlayerName,
        host: &'a HostConfigStore,
        ui: &'a MenuUiState,
    ) -> Cow<'a, str> {
        match self {
            Self::PlayerName => Cow::Borrowed(&name.0),
            Self::HostFileName => Cow::Borrowed(&host.save_name),
            Self::HostToml => Cow::Borrowed(&host.editor_text),
            Self::RoomName => Cow::Borrowed(&ui.online.room_name),
            Self::RoomPassword if ui.online.show_password => Cow::Borrowed(&ui.online.password),
            Self::RoomPassword => Cow::Owned(mask(ui.online.password.chars().count())),
        }
    }

    /// Whether the field shows `MASK` in place of its characters.
    fn masked(self, ui: &MenuUiState) -> bool {
        self == Self::RoomPassword && !ui.online.show_password
    }
}

fn mask(chars: usize) -> String {
    std::iter::repeat_n(MASK, chars).collect()
}

/// Spawn a text field: one `TextInput` node styled by `class` (its own
/// padding and border; `:focus` while edited).
pub(super) fn spawn_text_field(
    parent: &mut ChildSpawnerCommands,
    field: TextField,
    class: &str,
    read_only: bool,
    state: (&PlayerName, &HostConfigStore, &MenuUiState),
    theme: &Theme,
) {
    let (name, host, ui) = state;
    let mut text = EditableText::new(field.display(name, host, ui));
    text.max_characters = field.max_chars();
    text.allow_newlines = field.multiline();
    if field.multiline() {
        text.visible_lines = None;
    }
    let accent = theme.accent;
    let accent = Color::srgb_u8(accent.0, accent.1, accent.2);
    let masked = field.masked(ui);
    let mut entity = parent.spawn((
        field,
        TextInput,
        text,
        TabIndex(0),
        Node::default(),
        // `TextInput` does not require it: without it `:hover` never matches.
        Hovered::default(),
        ClassList::new(class),
        TextCursorStyle {
            color: accent,
            selection_color: accent.with_alpha(0.35),
            unfocused_selection_color: Color::NONE,
            ..default()
        },
        // Printable characters only (a hidden password also refuses the
        // mask glyph itself, so every `MASK` it holds is a hidden character).
        EditableTextFilter::new(move |c| {
            (field.multiline() && (c == '\n' || c == '\t'))
                || !(c.is_control() || (masked && c == MASK))
        }),
    ));
    if field.multiline() {
        entity.insert(TextLayout::no_wrap());
    }
    if read_only {
        entity.insert(TextReadWriteMode::ReadOnly);
    }
    if ui.restore_focus == Some(field) {
        entity.insert(AutoFocus);
    }
}

/// The menu text field that has the keyboard, if any.
#[derive(SystemParam)]
pub struct FieldFocus<'w, 's> {
    focus: ResMut<'w, InputFocus>,
    fields: Query<'w, 's, &'static TextField>,
}

impl FieldFocus<'_, '_> {
    pub(super) fn focused(&self) -> Option<TextField> {
        self.focus
            .get()
            .and_then(|e| self.fields.get(e).ok())
            .copied()
    }

    /// End the edit in progress: the field keeps its text (INPUT-7).
    pub(super) fn blur(&mut self) -> bool {
        let editing = self.focused().is_some();
        if editing {
            self.focus.clear();
        }
        editing
    }
}

/// Escape that ends an edit belongs to the edit (INPUT-12, INPUT-13): the
/// field blurs itself and lets the key bubble, so the menu is told to skip it.
/// (When `menu_controls` runs first, it blurs the field itself.)
pub(super) fn on_field_escape(
    ev: On<FocusedInput<KeyboardInput>>,
    fields: Query<(), With<TextField>>,
    mut menu: ResMut<MenuState>,
) {
    let target = ev.original_event_target();
    if ev.event_target() == target
        && ev.input.state.is_pressed()
        && ev.input.logical_key == Key::Escape
        && fields.contains(target)
    {
        menu.block_this_frame = true;
    }
}

/// Copy the fields' edits into the menu state, right after Bevy applies them.
/// A hidden password's new characters are recorded, then masked in place
/// before the frame is drawn.
#[allow(clippy::too_many_arguments)]
pub(super) fn pull_fields(
    mut fields: Query<(&TextField, &mut EditableText), Changed<EditableText>>,
    mut name: ResMut<PlayerName>,
    mut host: ResMut<HostConfigStore>,
    mut ui: ResMut<MenuUiState>,
    mut font_cx: ResMut<FontCx>,
    mut layout_cx: ResMut<LayoutCx>,
    mut clipboard: ResMut<Clipboard>,
) {
    for (&field, mut text) in &mut fields {
        if text.is_composing() || text.pending_paste.is_some() {
            continue;
        }
        if field.masked(&ui) {
            let cursor = {
                let raw = text.editor.raw_text();
                let at = text.editor.raw_selection().focus().index().min(raw.len());
                raw[..at].chars().count()
            };
            let shown = text.value().to_string();
            let Some((password, typed)) = unmask_edit(&ui.online.password, &shown, cursor) else {
                continue;
            };
            if password != ui.online.password {
                ui.online.password = password;
            }
            if typed > 0 {
                for _ in 0..typed {
                    text.queue_edit(TextEdit::Left(true));
                }
                text.queue_edit(TextEdit::Insert(mask(typed).into()));
                text.apply_pending_edits(
                    &mut font_cx.context,
                    &mut layout_cx.0,
                    &mut clipboard,
                    |_| true,
                );
            }
            continue;
        }
        let current = text.value();
        match field {
            TextField::PlayerName if current != name.0.as_str() => {
                name.0 = current.to_string();
            }
            TextField::HostFileName if current != host.save_name.as_str() => {
                host.save_name = current.to_string();
            }
            TextField::HostToml if current != host.editor_text.as_str() => {
                host.set_editor_text(current.to_string());
            }
            TextField::RoomName if current != ui.online.room_name.as_str() => {
                ui.online.room_name = current.to_string();
            }
            TextField::RoomPassword if current != ui.online.password.as_str() => {
                ui.online.password = current.to_string();
            }
            _ => {}
        }
    }
}

/// Show state changed by code (not by typing in the field) in the fields.
pub(super) fn push_fields(
    mut fields: Query<(&TextField, &mut EditableText)>,
    name: Res<PlayerName>,
    host: Res<HostConfigStore>,
    ui: Res<MenuUiState>,
) {
    for (&field, mut text) in &mut fields {
        if text.is_composing() || text.pending_paste.is_some() {
            continue;
        }
        let want = field.display(&name, &host, &ui);
        if text.value() != &*want {
            text.editor.set_text(&want);
            text.pending_edits.clear();
            text.queue_edit(TextEdit::TextEnd(false));
        }
    }
}

/// Turn a hidden password's field text back into the password. `shown` is
/// the field after an edit: `MASK` for the characters it held, plain text for
/// what was just typed or pasted (one run); `cursor` is the caret's character
/// index after the edit. Returns the new password and how many characters
/// were typed (they end at the caret, still to mask).
fn unmask_edit(password: &str, shown: &str, cursor: usize) -> Option<(String, usize)> {
    let old: Vec<char> = password.chars().collect();
    let new: Vec<char> = shown.chars().collect();
    let typed_at = new.iter().position(|&c| c != MASK);
    let typed: Vec<char> = new.iter().copied().filter(|&c| c != MASK).collect();
    // The typed run must be one block, ending at the caret.
    let start = match typed_at {
        Some(at) if new[at..at + typed.len()].iter().all(|&c| c != MASK) => at,
        Some(_) => return None,
        None => cursor,
    };
    if typed_at.is_some() && start + typed.len() != cursor {
        return None;
    }
    let removed = (old.len() + typed.len()).checked_sub(new.len())?;
    if start + removed > old.len() {
        return None;
    }
    let mut out: String = old[..start].iter().collect();
    out.extend(&typed);
    out.extend(&old[start + removed..]);
    Some((out, typed.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_password_edits_map_back_to_the_password() {
        // Typed at the end.
        assert_eq!(unmask_edit("ab", "••c", 3), Some(("abc".into(), 1)));
        // Typed in the middle.
        assert_eq!(unmask_edit("ab", "•xy•", 3), Some(("axyb".into(), 2)));
        // Backspace after the second character: the caret is where it went.
        assert_eq!(unmask_edit("abc", "••", 1), Some(("ac".into(), 0)));
        // Delete key at the start.
        assert_eq!(unmask_edit("abc", "••", 0), Some(("bc".into(), 0)));
        // A selection of two replaced by a paste.
        assert_eq!(unmask_edit("abcd", "•XYZ•", 4), Some(("aXYZd".into(), 3)));
        // Everything selected and deleted.
        assert_eq!(unmask_edit("abcd", "", 0), Some((String::new(), 0)));
        // Caret moves only: nothing changes.
        assert_eq!(unmask_edit("abcd", "••••", 2), Some(("abcd".into(), 0)));
        // Not one block at the caret: refused rather than guessed.
        assert_eq!(unmask_edit("ab", "x••y", 4), None);
    }
}
