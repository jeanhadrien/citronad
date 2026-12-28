//! Key bindings: one key list per [`KeyAction`], in three groups.
//!
//! An input is unique within its group, and a general one conflicts with every
//! group; riding and on foot may share keys (the dead rider's keys stand aside
//! while the soldier lives). Max 5 per list. Escape and F10 never bind (Escape
//! cancels a capture). Mouse buttons bind on-foot actions only. Turn and brake
//! rules: `docs/specs/gameplay/brake.md` BRK-18..20.

use bevy::input::keyboard::Key;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::warn;

pub const MAX_KEYS_PER_ACTION: usize = 5;

/// The default brake key (BRK-19).
pub const DEFAULT_BRAKE_KEY: KeyCode = KeyCode::Space;

/// Never bindable: Escape is the menu's, F10 the workbench's.
const RESERVED_KEYS: [KeyCode; 2] = [KeyCode::Escape, KeyCode::F10];

/// The replay viewer's fixed keys (`client-ui` `overlay/replay.rs`). The
/// general actions that also act during a replay cannot take them.
pub const VIEWER_KEYS: [KeyCode; 13] = [
    KeyCode::Space,
    KeyCode::ArrowLeft,
    KeyCode::ArrowRight,
    KeyCode::ArrowUp,
    KeyCode::ArrowDown,
    KeyCode::KeyQ,
    KeyCode::KeyE,
    KeyCode::KeyV,
    KeyCode::KeyB,
    KeyCode::KeyN,
    KeyCode::F4,
    KeyCode::BracketLeft,
    KeyCode::BracketRight,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyGroup {
    Riding,
    OnFoot,
    General,
}

impl KeyGroup {
    fn conflicts(self, other: Self) -> bool {
        self == other || self == Self::General || other == Self::General
    }
}

/// What a bound key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyAction {
    Left,
    Right,
    Brake,
    Forward,
    Back,
    StrafeLeft,
    StrafeRight,
    Fire,
    Chat,
    Scoreboard,
    Mute,
    Overlay,
}

impl KeyAction {
    pub const ALL: [Self; 12] = [
        Self::Left,
        Self::Right,
        Self::Brake,
        Self::Forward,
        Self::Back,
        Self::StrafeLeft,
        Self::StrafeRight,
        Self::Fire,
        Self::Chat,
        Self::Scoreboard,
        Self::Mute,
        Self::Overlay,
    ];

    pub fn group(self) -> KeyGroup {
        match self {
            Self::Left | Self::Right | Self::Brake => KeyGroup::Riding,
            Self::Forward | Self::Back | Self::StrafeLeft | Self::StrafeRight | Self::Fire => {
                KeyGroup::OnFoot
            }
            Self::Chat | Self::Scoreboard | Self::Mute | Self::Overlay => KeyGroup::General,
        }
    }

    /// The name in the saved file: never rename one.
    pub fn id(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Brake => "brake",
            Self::Forward => "forward",
            Self::Back => "back",
            Self::StrafeLeft => "strafe_left",
            Self::StrafeRight => "strafe_right",
            Self::Fire => "fire",
            Self::Chat => "chat",
            Self::Scoreboard => "scoreboard",
            Self::Mute => "mute",
            Self::Overlay => "overlay",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Turn Left",
            Self::Right => "Turn Right",
            Self::Brake => "Brake",
            Self::Forward => "Walk Forward",
            Self::Back => "Walk Back",
            Self::StrafeLeft => "Walk Left",
            Self::StrafeRight => "Walk Right",
            Self::Fire => "Fire",
            Self::Chat => "Chat",
            Self::Scoreboard => "Scoreboard (hold)",
            Self::Mute => "Mute",
            Self::Overlay => "Perf Overlay",
        }
    }

    fn defaults(self) -> Vec<Binding> {
        use KeyCode::*;
        let keys: &[KeyCode] = match self {
            // Three home-row keys per hand: QSD JKL on AZERTY, ASD JKL on QWERTY.
            Self::Left => &[KeyA, KeyS, KeyD, ArrowLeft],
            Self::Right => &[KeyJ, KeyK, KeyL, ArrowRight],
            Self::Brake => &[DEFAULT_BRAKE_KEY],
            // Physical positions, so an AZERTY player walks with ZQSD.
            Self::Forward => &[KeyW, ArrowUp],
            Self::Back => &[KeyS, ArrowDown],
            Self::StrafeLeft => &[KeyA, ArrowLeft],
            Self::StrafeRight => &[KeyD, ArrowRight],
            Self::Fire => return vec![Binding::mouse(MouseButton::Left)],
            Self::Chat => &[Enter, NumpadEnter],
            Self::Scoreboard => &[Tab],
            Self::Mute => &[F8],
            Self::Overlay => &[F3],
        };
        keys.iter().copied().map(Binding::from_code).collect()
    }
}

/// A physical key or mouse button. A key is saved as before (`"KeyQ"`), a
/// button as `{"mouse":"Left"}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum InputCode {
    Key(KeyCode),
    Mouse { mouse: MouseButton },
}

impl From<KeyCode> for InputCode {
    fn from(code: KeyCode) -> Self {
        Self::Key(code)
    }
}

/// One binding: `code` is the physical match identity, `label` is the
/// layout-aware glyph shown on settings chips. Matching, capture identity,
/// and validation only ever look at `code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub code: InputCode,
    pub label: String,
}

impl Binding {
    pub fn new(code: impl Into<InputCode>, label: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            label: label.into(),
        }
    }

    /// QWERTY positional name for defaults and fallback.
    pub fn from_code(code: KeyCode) -> Self {
        Self::new(code, physical_label(code))
    }

    /// Capture-time constructor: match on `code`, display the logical glyph.
    pub fn from_capture(code: KeyCode, logical: &Key) -> Self {
        Self::new(code, label_for(code, logical))
    }

    pub fn mouse(button: MouseButton) -> Self {
        let label = match button {
            MouseButton::Left => "LMB".into(),
            MouseButton::Right => "RMB".into(),
            MouseButton::Middle => "MMB".into(),
            MouseButton::Back => "Mouse 4".into(),
            MouseButton::Forward => "Mouse 5".into(),
            MouseButton::Other(n) => format!("Mouse {n}"),
        };
        Self::new(InputCode::Mouse { mouse: button }, label)
    }
}

/// The player's key lists, one per [`KeyAction`].
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct KeyBindings {
    lists: [Vec<Binding>; KeyAction::ALL.len()],
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            lists: KeyAction::ALL.map(KeyAction::defaults),
        }
    }
}

impl KeyBindings {
    fn empty() -> Self {
        Self {
            lists: KeyAction::ALL.map(|_| Vec::new()),
        }
    }

    pub fn keys(&self, action: KeyAction) -> &[Binding] {
        &self.lists[action as usize]
    }

    fn keys_mut(&mut self, action: KeyAction) -> &mut Vec<Binding> {
        &mut self.lists[action as usize]
    }

    /// The keyboard keys of an action.
    pub fn codes(&self, action: KeyAction) -> impl Iterator<Item = KeyCode> + '_ {
        self.keys(action).iter().filter_map(|b| match b.code {
            InputCode::Key(code) => Some(code),
            InputCode::Mouse { .. } => None,
        })
    }

    /// The mouse buttons of an action.
    pub fn buttons(&self, action: KeyAction) -> impl Iterator<Item = MouseButton> + '_ {
        self.keys(action).iter().filter_map(|b| match b.code {
            InputCode::Mouse { mouse } => Some(mouse),
            InputCode::Key(_) => None,
        })
    }

    pub fn is(&self, action: KeyAction, key: KeyCode) -> bool {
        self.codes(action).any(|code| code == key)
    }

    pub fn pressed(&self, action: KeyAction, keys: &ButtonInput<KeyCode>) -> bool {
        keys.any_pressed(self.codes(action))
    }

    pub fn just_pressed(&self, action: KeyAction, keys: &ButtonInput<KeyCode>) -> bool {
        keys.any_just_pressed(self.codes(action))
    }

    /// The first key of an action as shown in on-screen text, if it has one.
    pub fn first_label(&self, action: KeyAction) -> Option<&str> {
        self.keys(action).first().map(key_label)
    }

    /// Every bound key, by position.
    pub fn bound(&self) -> impl Iterator<Item = &Binding> {
        self.lists.iter().flatten()
    }

    /// Whether a binding of `code` shows something else than `label`.
    pub fn misnames(&self, code: KeyCode, label: &str) -> bool {
        self.bound()
            .any(|b| b.code == code.into() && b.label != label)
    }

    /// Show `label` on every binding of `code`: a default is named by its
    /// QWERTY letter until the player's keyboard says better.
    pub fn rename(&mut self, code: KeyCode, label: &str) {
        for binding in self.lists.iter_mut().flatten() {
            if binding.code == code.into() {
                label.clone_into(&mut binding.label);
            }
        }
    }

    /// What `key` does while riding, if anything (one list at most).
    pub fn riding_action(&self, key: KeyCode) -> Option<KeyAction> {
        KeyAction::ALL
            .into_iter()
            .find(|a| a.group() == KeyGroup::Riding && self.is(*a, key))
    }

    /// The action whose list already keeps `code` from `action`, itself
    /// included.
    fn holder(&self, action: KeyAction, code: InputCode) -> Option<KeyAction> {
        KeyAction::ALL.into_iter().find(|other| {
            other.group().conflicts(action.group())
                && self.keys(*other).iter().any(|b| b.code == code)
        })
    }

    /// Whether `code` may join `action`'s list, its length aside.
    fn allowed(&self, action: KeyAction, code: InputCode) -> Result<(), &'static str> {
        match code {
            InputCode::Key(KeyCode::Escape) => return Err("Escape cannot be bound"),
            InputCode::Key(key) if RESERVED_KEYS.contains(&key) => {
                return Err("That key is reserved");
            }
            InputCode::Key(KeyCode::ShiftLeft | KeyCode::ShiftRight)
                if action == KeyAction::Overlay =>
            {
                return Err("Shift copies diagnostics with the overlay key");
            }
            InputCode::Key(key)
                if matches!(
                    action,
                    KeyAction::Scoreboard | KeyAction::Mute | KeyAction::Overlay
                ) && VIEWER_KEYS.contains(&key) =>
            {
                return Err("That key controls the replay viewer");
            }
            InputCode::Mouse { .. } if action.group() != KeyGroup::OnFoot => {
                return Err("Only on-foot actions take mouse buttons");
            }
            _ => {}
        }
        if self.holder(action, code).is_some() {
            return Err("Key is already bound");
        }
        Ok(())
    }

    /// Add `binding` if the rules allow it.
    fn push(&mut self, action: KeyAction, binding: Binding) -> Result<(), &'static str> {
        self.allowed(action, binding.code)?;
        if self.keys(action).len() >= MAX_KEYS_PER_ACTION {
            return Err("Maximum 5 keys per action");
        }
        self.keys_mut(action).push(binding);
        Ok(())
    }

    /// Fill `action` with its defaults, leaving out what is taken. `false` if
    /// something was left out.
    fn push_defaults(&mut self, action: KeyAction) -> bool {
        let mut all = true;
        for binding in action.defaults() {
            all &= self.push(action, binding).is_ok();
        }
        all
    }

    /// Build from a saved file, which is a trust boundary. The player's saved
    /// keys come first: a key the rules refuse is dropped, never the rest, and
    /// an action the file does not hold gets its default keys minus the taken
    /// ones (BRK-20). A turn list left empty gets the same.
    pub fn from_saved(mut saved: impl FnMut(KeyAction) -> Option<Vec<Binding>>) -> Self {
        let saved = KeyAction::ALL.map(&mut saved);
        let mut out = Self::empty();
        for (action, list) in KeyAction::ALL.into_iter().zip(&saved) {
            for binding in list.iter().flatten() {
                if let Err(error) = out.push(action, binding.clone()) {
                    warn!(action = action.id(), key = %binding.label, error, "Saved key dropped");
                }
            }
        }
        for (action, list) in KeyAction::ALL.into_iter().zip(&saved) {
            let turn = matches!(action, KeyAction::Left | KeyAction::Right);
            if list.is_none() || (turn && out.keys(action).is_empty()) {
                out.push_defaults(action);
            }
        }
        out
    }

    /// Restore the default keys of some groups, leaving the other groups as
    /// they are: a default one of those holds is left out, and `false` says so.
    pub fn reset(&mut self, groups: &[KeyGroup]) -> bool {
        let actions = KeyAction::ALL.map(|a| groups.contains(&a.group()).then_some(a));
        for action in actions.into_iter().flatten() {
            self.keys_mut(action).clear();
        }
        let mut all = true;
        for action in actions.into_iter().flatten() {
            all &= self.push_defaults(action);
        }
        all
    }

    pub fn add_key(
        &mut self,
        action: KeyAction,
        code: KeyCode,
        logical: &Key,
    ) -> Result<(), &'static str> {
        self.push(action, Binding::from_capture(code, logical))
    }

    pub fn remove_key(&mut self, action: KeyAction, index: usize) -> Result<(), &'static str> {
        let len = self.keys(action).len();
        if len <= 1 {
            return Err("Each action needs at least one key");
        }
        if index >= len {
            return Err("Nothing to remove");
        }
        self.keys_mut(action).remove(index);
        Ok(())
    }

    /// Apply a captured input: `index == len` appends, otherwise it replaces
    /// the binding at `index`.
    pub fn apply_capture(
        &mut self,
        action: KeyAction,
        index: usize,
        binding: Binding,
    ) -> Result<(), &'static str> {
        match self.keys(action).get(index) {
            Some(current) if current.code == binding.code => Ok(()),
            Some(_) => {
                self.allowed(action, binding.code)?;
                self.keys_mut(action)[index] = binding;
                Ok(())
            }
            None if index == self.keys(action).len() => self.push(action, binding),
            None => Err("Nothing to rebind"),
        }
    }
}

/// In-progress rebind capture plus the latest settings error for the UI.
/// `capturing` holds `(action, index)` where `index == len` means "append new".
#[derive(Resource, Default)]
pub struct RebindState {
    pub capturing: Option<(KeyAction, usize)>,
    pub error: Option<String>,
    /// A menu text field has the keyboard: typed keys are not shortcuts.
    pub text_field: bool,
}

impl RebindState {
    /// The next key belongs to a capture or a text field.
    pub fn keys_taken(&self) -> bool {
        self.capturing.is_some() || self.text_field
    }
}

// Stored layout-aware label for a bound key (what chips show).
pub fn key_label(binding: &Binding) -> &str {
    &binding.label
}

// QWERTY positional name for a physical code (defaults + fallback).
pub fn physical_label(code: KeyCode) -> String {
    match code {
        KeyCode::ArrowLeft => "←".into(),
        KeyCode::ArrowRight => "→".into(),
        KeyCode::ArrowUp => "↑".into(),
        KeyCode::ArrowDown => "↓".into(),
        KeyCode::Space => "Space".into(),
        KeyCode::Escape => "Esc".into(),
        KeyCode::Enter => "Enter".into(),
        KeyCode::NumpadEnter => "NumEnter".into(),
        _ => {
            let name = format!("{code:?}");
            name.strip_prefix("Key")
                .or_else(|| name.strip_prefix("Digit"))
                .unwrap_or(&name)
                .to_owned()
        }
    }
}

/// Display label for a capture: the logical glyph when it is a single
/// character (uppercased, so AZERTY physical KeyQ + "a" shows "A"), else the
/// physical name. Special keys keep fixed labels.
pub fn label_for(code: KeyCode, logical: &Key) -> String {
    match code {
        KeyCode::ArrowLeft
        | KeyCode::ArrowRight
        | KeyCode::ArrowUp
        | KeyCode::ArrowDown
        | KeyCode::Space
        | KeyCode::Escape
        | KeyCode::Enter
        | KeyCode::NumpadEnter => return physical_label(code),
        _ => {}
    }
    if let Key::Character(s) = logical
        && s.chars().count() == 1
    {
        return s.to_uppercase();
    }
    physical_label(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyAction::*;

    fn unidentified() -> Key {
        Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified)
    }

    fn key(code: KeyCode) -> Binding {
        Binding::from_code(code)
    }

    fn codes(bindings: &KeyBindings, action: KeyAction) -> Vec<KeyCode> {
        bindings.codes(action).collect()
    }

    #[test]
    fn default_turn_keys_are_three_per_hand_on_the_home_row() {
        use KeyCode::*;
        let bindings = KeyBindings::default();
        assert_eq!(codes(&bindings, Left), [KeyA, KeyS, KeyD, ArrowLeft]);
        assert_eq!(codes(&bindings, Right), [KeyJ, KeyK, KeyL, ArrowRight]);
        assert_eq!(codes(&bindings, Brake), [Space]);
    }

    #[test]
    fn a_key_is_renamed_in_every_list_that_holds_it() {
        let mut bindings = KeyBindings::default();
        assert!(bindings.misnames(KeyCode::KeyA, "Q"));
        bindings.rename(KeyCode::KeyA, "Q");
        assert!(!bindings.misnames(KeyCode::KeyA, "Q"));
        assert_eq!(bindings.first_label(Left), Some("Q"));
        assert_eq!(bindings.first_label(StrafeLeft), Some("Q"));
        assert!(bindings.is(Left, KeyCode::KeyA), "the key itself stays");
        assert!(!bindings.misnames(KeyCode::KeyZ, "W"), "not bound");
    }

    #[test]
    fn the_defaults_break_no_rule() {
        let defaults = KeyBindings::default();
        let loaded = KeyBindings::from_saved(|a| Some(defaults.keys(a).to_vec()));
        assert_eq!(loaded, defaults);
    }

    #[test]
    fn a_key_is_unique_in_its_group_and_general_keys_conflict_with_all() {
        let mut bindings = KeyBindings::default();
        let none = unidentified();
        // Within riding.
        assert!(bindings.add_key(Right, KeyCode::KeyA, &none).is_err());
        assert!(bindings.add_key(Brake, KeyCode::KeyK, &none).is_err());
        // Riding and on foot share.
        assert!(bindings.add_key(StrafeLeft, KeyCode::KeyJ, &none).is_ok());
        // A general key is taken from both, and takes from both.
        assert!(bindings.add_key(Left, KeyCode::Tab, &none).is_err());
        assert!(bindings.add_key(Forward, KeyCode::F8, &none).is_err());
        assert!(bindings.add_key(Chat, KeyCode::KeyW, &none).is_err());
        assert!(bindings.add_key(Chat, KeyCode::KeyK, &none).is_err());
        assert!(bindings.add_key(Chat, KeyCode::KeyT, &none).is_ok());
    }

    #[test]
    fn fixed_keys_and_stray_mouse_buttons_are_refused() {
        let mut bindings = KeyBindings::default();
        let none = unidentified();
        for reserved in RESERVED_KEYS {
            assert!(bindings.add_key(Chat, reserved, &none).is_err());
            assert!(bindings.apply_capture(Left, 0, key(reserved)).is_err());
        }
        assert!(
            bindings
                .add_key(Overlay, KeyCode::ShiftLeft, &none)
                .is_err()
        );
        assert!(bindings.add_key(Mute, KeyCode::KeyV, &none).is_err());
        assert!(bindings.add_key(Chat, KeyCode::KeyV, &none).is_ok());
        let right = Binding::mouse(MouseButton::Right);
        assert!(bindings.apply_capture(Left, 0, right.clone()).is_err());
        assert!(bindings.apply_capture(Fire, 1, right).is_ok());
    }

    #[test]
    fn min_one_and_max_five_per_list() {
        let mut bindings = KeyBindings::default();
        assert!(
            bindings
                .add_key(Left, KeyCode::KeyT, &unidentified())
                .is_ok()
        );
        assert_eq!(
            bindings.add_key(Left, KeyCode::KeyG, &unidentified()),
            Err("Maximum 5 keys per action")
        );
        for _ in 0..4 {
            assert!(bindings.remove_key(Left, 0).is_ok());
        }
        assert!(bindings.remove_key(Left, 0).is_err());
    }

    #[test]
    fn capture_appends_at_len_and_rebinds_below_len() {
        let mut bindings = KeyBindings::default();
        let len = bindings.keys(Left).len();
        assert!(
            bindings
                .apply_capture(Left, len, key(KeyCode::KeyT))
                .is_ok()
        );
        assert!(bindings.apply_capture(Left, 0, key(KeyCode::KeyG)).is_ok());
        assert_eq!(codes(&bindings, Left)[0], KeyCode::KeyG);
        assert_eq!(codes(&bindings, Left)[len], KeyCode::KeyT);
        assert!(
            bindings
                .apply_capture(Left, len + 5, key(KeyCode::KeyH))
                .is_err()
        );
    }

    /// A file that only holds turn and brake keys.
    fn riding_file(left: Vec<Binding>, brake: Option<Vec<Binding>>) -> KeyBindings {
        let defaults = KeyBindings::default();
        KeyBindings::from_saved(|action| match action {
            Left => Some(left.clone()),
            Right => Some(defaults.keys(Right).to_vec()),
            Brake => brake.clone(),
            _ => None,
        })
    }

    #[test]
    fn saved_keys_win_over_the_defaults_of_new_actions() {
        let saved = vec![
            key(KeyCode::Tab),
            key(KeyCode::Enter),
            key(KeyCode::KeyW),
            key(DEFAULT_BRAKE_KEY),
        ];
        let loaded = riding_file(saved.clone(), None);
        assert_eq!(loaded.keys(Left), saved, "nothing saved is lost");
        assert!(loaded.keys(Brake).is_empty());
        assert!(loaded.keys(Scoreboard).is_empty());
        assert_eq!(codes(&loaded, Chat), [KeyCode::NumpadEnter]);
        // Riding and on foot share: W stays the walk's too.
        assert_eq!(
            codes(&loaded, Forward),
            codes(&KeyBindings::default(), Forward)
        );
    }

    #[test]
    fn a_saved_key_that_is_no_longer_allowed_is_dropped_alone() {
        let loaded = riding_file(vec![key(KeyCode::F10), key(KeyCode::KeyT)], None);
        assert_eq!(codes(&loaded, Left), [KeyCode::KeyT]);
        let loaded = riding_file(vec![key(KeyCode::F10)], None);
        assert_eq!(codes(&loaded, Left), codes(&KeyBindings::default(), Left));
    }

    #[test]
    fn a_reset_leaves_the_other_groups_their_keys() {
        let mut bindings = KeyBindings::default();
        bindings
            .apply_capture(Scoreboard, 0, key(KeyCode::KeyT))
            .unwrap();
        bindings
            .apply_capture(Forward, 0, key(KeyCode::Tab))
            .unwrap();
        assert!(!bindings.reset(&[KeyGroup::Riding, KeyGroup::General]));
        assert_eq!(codes(&bindings, Forward)[0], KeyCode::Tab);
        assert!(bindings.keys(Scoreboard).is_empty());
        assert!(bindings.reset(&[KeyGroup::OnFoot]));
        assert!(bindings.reset(&[KeyGroup::Riding, KeyGroup::General]));
        assert_eq!(bindings, KeyBindings::default());
    }

    #[test]
    fn mouse_and_key_codes_round_trip_and_old_keys_still_read() {
        for binding in [Binding::mouse(MouseButton::Left), key(KeyCode::KeyQ)] {
            let text = serde_json::to_string(&binding).unwrap();
            assert_eq!(serde_json::from_str::<Binding>(&text).unwrap(), binding);
        }
        let old: Binding = serde_json::from_str(r#"{"code":"KeyQ","label":"A"}"#).unwrap();
        assert_eq!(old.code, InputCode::Key(KeyCode::KeyQ));
    }

    #[test]
    fn label_for_uses_glyph_with_physical_fallback() {
        // Layout glyph, lower- and upper-case both normalize.
        assert_eq!(label_for(KeyCode::KeyQ, &Key::Character("a".into())), "A");
        assert_eq!(label_for(KeyCode::KeyQ, &Key::Character("Q".into())), "Q");
        // Multi-char and non-character logicals fall back to the physical name.
        assert_eq!(
            label_for(KeyCode::KeyQ, &Key::Character("Enter".into())),
            "Q"
        );
        assert_eq!(label_for(KeyCode::KeyQ, &unidentified()), "Q");
        assert_eq!(label_for(KeyCode::KeyQ, &Key::Dead(None)), "Q");
        // Special keys keep fixed labels regardless of logical.
        assert_eq!(
            label_for(KeyCode::ArrowLeft, &Key::Character("a".into())),
            "←"
        );
        assert_eq!(
            label_for(KeyCode::Space, &Key::Character(" ".into())),
            "Space"
        );
    }
}
