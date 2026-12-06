//! Player-facing settings: key bindings (turns and brake) and the player name.
//! Persisted by `crate::config`.
//!
//! Defaults: left on Q/S/D/ArrowLeft, right on K/L/M/ArrowRight, brake on
//! Space. Rules (`docs/specs/gameplay/brake.md` BRK-18..20): min 1 key per list, max 5
//! per list, no key in two places, Escape never binds (it cancels capture
//! instead). The one exception: a file saved before the brake existed loads an
//! empty brake list when Space is already a turn key.

use bevy::input::keyboard::Key;
use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use shared::protocol::clean_name;

pub const MAX_KEYS_PER_ACTION: usize = 5;

/// What a bound key does: one key list per action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Left,
    Right,
    Brake,
}

impl KeyAction {
    pub const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Brake];
}

/// One turn binding: `code` is the physical match identity, `label` is the
/// layout-aware glyph shown on settings chips. Matching, capture identity,
/// and validation only ever look at `code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub code: KeyCode,
    pub label: String,
}

/// The name typed in the menu, as the player wrote it. Sanitized when sent;
/// the server may still adjust it (see `Session::name` for the final one).
/// Never left blank: a blank name is replaced by a random one.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct PlayerName(pub String);

impl Default for PlayerName {
    fn default() -> Self {
        Self(random_name())
    }
}

impl PlayerName {
    /// Nothing would be left of it once sanitized.
    pub fn is_blank(&self) -> bool {
        clean_name(&self.0).is_none()
    }
}

const NAME_ADJECTIVES: [&str; 36] = [
    // Fruity.
    "Mango", "Citrus", "Lime", "Kiwi", "Peach", "Cherry", "Melon", "Papaya", "Guava", "Lychee",
    "Yuzu", "Plum", // Retro.
    "Neon", "Pixel", "Turbo", "Laser", "Chrome", "Disco", "Synth", "Vector", "Arcade", "Retro",
    "Cyber", "Cobalt", // Aero.
    "Aero", "Aqua", "Glassy", "Bubble", "Frost", "Sky", "Crystal", "Glossy", "Breezy", "Azure",
    "Lagoon", "Vapor",
];
const NAME_NOUNS: [&str; 7] = [
    "Rider", "User", "Human", "Player", "Pilot", "Racer", "Biker",
];

/// A random name: adjective, noun and one digit (`NeonRider7`).
pub fn random_name() -> String {
    let adjective = NAME_ADJECTIVES[rand::random_range(0..NAME_ADJECTIVES.len())];
    let noun = NAME_NOUNS[rand::random_range(0..NAME_NOUNS.len())];
    format!("{adjective}{noun}{}", rand::random_range(0..10))
}

impl Binding {
    pub fn new(code: KeyCode, label: impl Into<String>) -> Self {
        Self {
            code,
            label: label.into(),
        }
    }

    /// QWERTY positional name for defaults and fallback.
    pub fn from_code(code: KeyCode) -> Self {
        let label = physical_label(code);
        Self::new(code, label)
    }

    /// Capture-time constructor: match on `code`, display the logical glyph.
    pub fn from_capture(code: KeyCode, logical: &Key) -> Self {
        let label = label_for(code, logical);
        Self::new(code, label)
    }
}

/// The player's key lists: turn left, turn right, brake.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct TurnBindings {
    pub left: Vec<Binding>,
    pub right: Vec<Binding>,
    pub brake: Vec<Binding>,
}

/// The default brake key (BRK-19).
pub const DEFAULT_BRAKE_KEY: KeyCode = KeyCode::Space;

impl Default for TurnBindings {
    fn default() -> Self {
        // QWERTY positional names by convention; matching is physical anyway.
        let list = |codes: &[KeyCode]| codes.iter().copied().map(Binding::from_code).collect();
        Self {
            left: list(&[
                KeyCode::KeyQ,
                KeyCode::KeyS,
                KeyCode::KeyD,
                KeyCode::ArrowLeft,
            ]),
            right: list(&[
                KeyCode::KeyK,
                KeyCode::KeyL,
                KeyCode::KeyM,
                KeyCode::ArrowRight,
            ]),
            brake: list(&[DEFAULT_BRAKE_KEY]),
        }
    }
}

impl TurnBindings {
    /// Turn keys saved before the brake existed: the default brake list, or
    /// none when its key already turns (BRK-20).
    pub fn without_brake(left: Vec<Binding>, right: Vec<Binding>) -> Self {
        let taken = left
            .iter()
            .chain(&right)
            .any(|b| b.code == DEFAULT_BRAKE_KEY);
        Self {
            left,
            right,
            brake: if taken {
                Vec::new()
            } else {
                Self::default().brake
            },
        }
    }

    pub fn keys(&self, action: KeyAction) -> &[Binding] {
        match action {
            KeyAction::Left => &self.left,
            KeyAction::Right => &self.right,
            KeyAction::Brake => &self.brake,
        }
    }

    fn keys_mut(&mut self, action: KeyAction) -> &mut Vec<Binding> {
        match action {
            KeyAction::Left => &mut self.left,
            KeyAction::Right => &mut self.right,
            KeyAction::Brake => &mut self.brake,
        }
    }

    /// What `key` is bound to, if anything (a key is in one list at most).
    pub fn action(&self, key: KeyCode) -> Option<KeyAction> {
        KeyAction::ALL
            .into_iter()
            .find(|action| self.keys(*action).iter().any(|b| b.code == key))
    }

    pub fn is_left(&self, key: KeyCode) -> bool {
        self.action(key) == Some(KeyAction::Left)
    }

    pub fn is_right(&self, key: KeyCode) -> bool {
        self.action(key) == Some(KeyAction::Right)
    }

    pub fn is_brake(&self, key: KeyCode) -> bool {
        self.action(key) == Some(KeyAction::Brake)
    }

    /// Whether the lists form a legal binding set (same rules the settings
    /// screen enforces), used to vet a hand-edited config file. An empty brake
    /// list passes: an old file can load one (see [`Self::without_brake`]).
    pub fn is_valid(&self) -> bool {
        let mut seen: Vec<KeyCode> = Vec::new();
        for action in KeyAction::ALL {
            let keys = self.keys(action);
            let empty_ok = action == KeyAction::Brake;
            if (keys.is_empty() && !empty_ok) || keys.len() > MAX_KEYS_PER_ACTION {
                return false;
            }
            for binding in keys {
                if binding.code == KeyCode::Escape || seen.contains(&binding.code) {
                    return false;
                }
                seen.push(binding.code);
            }
        }
        true
    }

    /// Restore the defaults and drop any in-progress capture state held elsewhere.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn add_key(
        &mut self,
        action: KeyAction,
        code: KeyCode,
        logical: &Key,
    ) -> Result<(), &'static str> {
        validate_add_key(self, action, code)?;
        self.keys_mut(action)
            .push(Binding::from_capture(code, logical));
        Ok(())
    }

    pub fn remove_key(&mut self, action: KeyAction, index: usize) -> Result<(), &'static str> {
        validate_remove_key(self.keys(action), index)?;
        self.keys_mut(action).remove(index);
        Ok(())
    }

    pub fn rebind_key(
        &mut self,
        action: KeyAction,
        index: usize,
        code: KeyCode,
        logical: &Key,
    ) -> Result<(), &'static str> {
        validate_rebind_key(self, action, index, code)?;
        self.keys_mut(action)[index] = Binding::from_capture(code, logical);
        Ok(())
    }

    /// Apply a captured key: `index == len` appends a new binding, otherwise it
    /// replaces the binding at `index`. Used by the keyboard system when a
    /// rebind capture completes.
    pub fn apply_capture(
        &mut self,
        action: KeyAction,
        index: usize,
        code: KeyCode,
        logical: &Key,
    ) -> Result<(), &'static str> {
        if index < self.keys(action).len() {
            self.rebind_key(action, index, code, logical)
        } else if index == self.keys(action).len() {
            self.add_key(action, code, logical)
        } else {
            Err("Nothing to rebind")
        }
    }
}

// Pure validation so the rules are unit-testable without Bevy resources.
// Compares physical `code` fields only; labels never affect matching.
pub fn validate_add_key(
    bindings: &TurnBindings,
    action: KeyAction,
    key: KeyCode,
) -> Result<(), &'static str> {
    if key == KeyCode::Escape {
        return Err("Escape cannot be bound");
    }
    if bindings.action(key).is_some() {
        return Err("Key is already bound");
    }
    if bindings.keys(action).len() >= MAX_KEYS_PER_ACTION {
        return Err("Maximum 5 keys per action");
    }
    Ok(())
}

pub fn validate_rebind_key(
    bindings: &TurnBindings,
    action: KeyAction,
    index: usize,
    key: KeyCode,
) -> Result<(), &'static str> {
    if key == KeyCode::Escape {
        return Err("Escape cannot be bound");
    }
    let Some(current) = bindings.keys(action).get(index) else {
        return Err("Nothing to rebind");
    };
    if current.code == key {
        return Ok(());
    }
    if bindings.action(key).is_some() {
        return Err("Key is already bound");
    }
    Ok(())
}

pub fn validate_remove_key(keys: &[Binding], index: usize) -> Result<(), &'static str> {
    if keys.len() <= 1 {
        return Err("Each action needs at least one key");
    }
    if index >= keys.len() {
        return Err("Nothing to remove");
    }
    Ok(())
}

/// In-progress rebind capture plus the latest settings error for the UI.
/// `capturing` holds `(action, index)` where `index == len` means "append new".
#[derive(Resource, Default)]
pub struct RebindState {
    pub capturing: Option<(KeyAction, usize)>,
    pub error: Option<String>,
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

/// Player toggle for all effects (reduced-motion option).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FxSettings {
    pub enabled: bool,
}

impl Default for FxSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// The player's camera choice (Settings, saved).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraSettings {
    /// The view turns so the followed rider's heading points up.
    pub rotate: bool,
}

impl Default for CameraSettings {
    fn default() -> Self {
        Self { rotate: true }
    }
}

/// How much the performance overlay shows. Ordered from least to most; F3 walks
/// [`Self::ALL`] in order. A richer level goes at the end of `ALL`.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayLevel {
    #[default]
    Off,
    /// One number: frames per second.
    Fps,
    /// Frame and network figures.
    Net,
    /// `Net`, plus the server's figures and a frame-time and ping graph.
    Full,
}

impl OverlayLevel {
    pub const ALL: [Self; 4] = [Self::Off, Self::Fps, Self::Net, Self::Full];

    /// The next level, wrapping back to `Off`.
    pub fn next(self) -> Self {
        let index = Self::ALL
            .iter()
            .position(|&level| level == self)
            .unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fps => "FPS",
            Self::Net => "Network",
            Self::Full => "Full",
        }
    }
}

/// Default player volumes, 0 to 1 on the sliders.
const MASTER_VOLUME: f32 = 0.8;
const MUSIC_VOLUME: f32 = 0.6;
const EFFECTS_VOLUME: f32 = 0.8;
const ENGINES_VOLUME: f32 = 0.7;
const INTERFACE_VOLUME: f32 = 0.6;

/// The player's volumes and mute, saved with the preferences.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub master: f32,
    pub music: f32,
    pub effects: f32,
    pub engines: f32,
    pub interface: f32,
    pub muted: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            master: MASTER_VOLUME,
            music: MUSIC_VOLUME,
            effects: EFFECTS_VOLUME,
            engines: ENGINES_VOLUME,
            interface: INTERFACE_VOLUME,
            muted: false,
        }
    }
}

/// One volume slider of the Audio screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fader {
    Master,
    Music,
    Effects,
    Engines,
    Interface,
}

impl Fader {
    pub const ALL: [Self; 5] = [
        Self::Master,
        Self::Music,
        Self::Effects,
        Self::Engines,
        Self::Interface,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Master => "Master volume",
            Self::Music => "Music",
            Self::Effects => "Effects",
            Self::Engines => "Engines",
            Self::Interface => "Interface",
        }
    }
}

impl AudioSettings {
    pub fn level(&self, fader: Fader) -> f32 {
        match fader {
            Fader::Master => self.master,
            Fader::Music => self.music,
            Fader::Effects => self.effects,
            Fader::Engines => self.engines,
            Fader::Interface => self.interface,
        }
    }

    pub fn set_level(&mut self, fader: Fader, level: f32) {
        match fader {
            Fader::Master => self.master = level,
            Fader::Music => self.music = level,
            Fader::Effects => self.effects = level,
            Fader::Engines => self.engines = level,
            Fader::Interface => self.interface = level,
        }
    }

    /// Every level in 0..=1; one that is not a number takes its default (the
    /// file is a trust boundary).
    pub fn clamped(mut self) -> Self {
        let default = Self::default();
        for fader in Fader::ALL {
            let level = self.level(fader);
            let level = if level.is_finite() {
                level.clamp(0.0, 1.0)
            } else {
                default.level(fader)
            };
            self.set_level(fader, level);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_random_name_is_sent_as_is() {
        for adjective in NAME_ADJECTIVES {
            for noun in NAME_NOUNS {
                let longest = format!("{adjective}{noun}9");
                assert_eq!(shared::protocol::sanitize_name(&longest), longest);
            }
        }
    }

    fn codes(bindings: &[Binding]) -> Vec<KeyCode> {
        bindings.iter().map(|b| b.code).collect()
    }

    #[test]
    fn defaults_match_js_client() {
        let bindings = TurnBindings::default();
        assert_eq!(
            codes(bindings.keys(KeyAction::Left)),
            vec![
                KeyCode::KeyQ,
                KeyCode::KeyS,
                KeyCode::KeyD,
                KeyCode::ArrowLeft
            ]
        );
        assert_eq!(
            codes(bindings.keys(KeyAction::Right)),
            vec![
                KeyCode::KeyK,
                KeyCode::KeyL,
                KeyCode::KeyM,
                KeyCode::ArrowRight
            ]
        );
        // Defaults show QWERTY positional names.
        assert_eq!(
            bindings
                .keys(KeyAction::Left)
                .iter()
                .map(key_label)
                .collect::<Vec<_>>(),
            vec!["Q", "S", "D", "←"]
        );
        assert_eq!(
            bindings
                .keys(KeyAction::Right)
                .iter()
                .map(key_label)
                .collect::<Vec<_>>(),
            vec!["K", "L", "M", "→"]
        );
        assert_eq!(codes(bindings.keys(KeyAction::Brake)), vec![KeyCode::Space]);
    }

    fn unidentified() -> Key {
        Key::Unidentified(bevy::input::keyboard::NativeKey::Unidentified)
    }

    #[test]
    fn duplicates_within_and_across_sides_rejected() {
        let mut bindings = TurnBindings::default();
        assert!(
            bindings
                .add_key(KeyAction::Left, KeyCode::KeyQ, &unidentified())
                .is_err()
        );
        assert!(
            bindings
                .add_key(KeyAction::Left, KeyCode::KeyK, &unidentified())
                .is_err()
        );
        assert!(
            bindings
                .rebind_key(KeyAction::Right, 0, KeyCode::KeyS, &unidentified())
                .is_err()
        );
        // Rebinding to the same key already in the slot is a no-op success.
        assert!(
            bindings
                .rebind_key(KeyAction::Left, 0, KeyCode::KeyQ, &unidentified())
                .is_ok()
        );
    }

    #[test]
    fn a_key_is_never_both_a_brake_key_and_a_turn_key() {
        let mut bindings = TurnBindings::default();
        let brake = bindings.brake[0].code;
        for action in [KeyAction::Left, KeyAction::Right] {
            assert!(bindings.add_key(action, brake, &unidentified()).is_err());
            assert!(
                bindings
                    .rebind_key(action, 0, brake, &unidentified())
                    .is_err()
            );
        }
        let turn = bindings.left[0].code;
        assert!(
            bindings
                .add_key(KeyAction::Brake, turn, &unidentified())
                .is_err()
        );
        assert!(
            bindings
                .rebind_key(KeyAction::Brake, 0, turn, &unidentified())
                .is_err()
        );
        // The brake list follows the turn lists' rules: one key at least.
        assert!(bindings.remove_key(KeyAction::Brake, 0).is_err());
        let mut both = TurnBindings::default();
        both.left.push(both.brake[0].clone());
        assert!(!both.is_valid());
    }

    #[test]
    fn duplicates_are_code_based_labels_ignored() {
        let mut bindings = TurnBindings::default();
        // Physical KeyQ already bound as "Q"; capturing it as AZERTY "A" is
        // still the same physical key, so it stays rejected.
        assert!(
            bindings
                .add_key(KeyAction::Right, KeyCode::KeyQ, &Key::Character("a".into()))
                .is_err()
        );
        assert!(
            bindings
                .rebind_key(
                    KeyAction::Right,
                    0,
                    KeyCode::KeyS,
                    &Key::Character("s".into())
                )
                .is_err()
        );
    }

    #[test]
    fn escape_never_binds() {
        let mut bindings = TurnBindings::default();
        assert!(
            bindings
                .add_key(KeyAction::Left, KeyCode::Escape, &unidentified())
                .is_err()
        );
        assert!(
            bindings
                .rebind_key(KeyAction::Right, 0, KeyCode::Escape, &unidentified())
                .is_err()
        );
        assert!(
            bindings
                .apply_capture(KeyAction::Left, 0, KeyCode::Escape, &unidentified())
                .is_err()
        );
    }

    #[test]
    fn min_one_and_max_five_per_side() {
        let mut bindings = TurnBindings::default();
        // Fill left to the cap: Q S D Left + one more.
        assert!(
            bindings
                .add_key(KeyAction::Left, KeyCode::KeyT, &unidentified())
                .is_ok()
        );
        assert_eq!(
            bindings.add_key(KeyAction::Left, KeyCode::KeyG, &unidentified()),
            Err("Maximum 5 keys per action")
        );
        // Drain left down to one key; removal below 1 is blocked.
        for _ in 0..4 {
            assert!(bindings.remove_key(KeyAction::Left, 0).is_ok());
        }
        assert_eq!(bindings.left.len(), 1);
        assert_eq!(
            bindings.remove_key(KeyAction::Left, 0),
            Err("Each action needs at least one key")
        );
    }

    #[test]
    fn capture_appends_at_len_and_rebinds_below_len() {
        let mut bindings = TurnBindings::default();
        let len = bindings.left.len();
        assert!(
            bindings
                .apply_capture(KeyAction::Left, len, KeyCode::KeyT, &unidentified())
                .is_ok()
        );
        assert_eq!(bindings.left[len].code, KeyCode::KeyT);
        assert!(
            bindings
                .apply_capture(KeyAction::Left, 0, KeyCode::KeyG, &unidentified())
                .is_ok()
        );
        assert_eq!(bindings.left[0].code, KeyCode::KeyG);
        assert!(
            bindings
                .apply_capture(KeyAction::Left, len + 5, KeyCode::KeyH, &unidentified())
                .is_err()
        );
    }

    #[test]
    fn capture_stores_layout_glyph_but_matches_physical_code() {
        let mut bindings = TurnBindings::default();
        // AZERTY: physical KeyQ produces logical "a".
        bindings
            .apply_capture(
                KeyAction::Left,
                0,
                KeyCode::KeyQ,
                &Key::Character("a".into()),
            )
            .unwrap();
        assert_eq!(bindings.left[0].code, KeyCode::KeyQ);
        assert_eq!(key_label(&bindings.left[0]), "A");
        assert!(bindings.is_left(KeyCode::KeyQ));
    }

    #[test]
    fn label_for_uses_glyph_with_physical_fallback() {
        // Layout glyph, lower- and upper-case both normalize.
        assert_eq!(label_for(KeyCode::KeyQ, &Key::Character("a".into())), "A");
        assert_eq!(label_for(KeyCode::KeyQ, &Key::Character("Q".into())), "Q");
        // Multi-char logicals fall back to the physical name.
        assert_eq!(
            label_for(KeyCode::KeyQ, &Key::Character("Enter".into())),
            "Q"
        );
        // Non-character keys fall back to the physical name.
        assert_eq!(label_for(KeyCode::KeyQ, &unidentified()), "Q");
        assert_eq!(label_for(KeyCode::KeyQ, &Key::Dead(None)), "Q");
        // Special keys keep fixed labels regardless of logical.
        assert_eq!(
            label_for(KeyCode::ArrowLeft, &Key::Character("a".into())),
            "←"
        );
        assert_eq!(
            label_for(KeyCode::ArrowRight, &Key::Character("m".into())),
            "→"
        );
        assert_eq!(
            label_for(KeyCode::Space, &Key::Character(" ".into())),
            "Space"
        );
    }

    #[test]
    fn reset_restores_defaults() {
        let mut bindings = TurnBindings::default();
        bindings.remove_key(KeyAction::Left, 0).unwrap();
        bindings.reset();
        assert_eq!(bindings, TurnBindings::default());
    }
}
