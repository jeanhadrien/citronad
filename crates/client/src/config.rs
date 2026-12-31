//! Persisted client preferences (name, key bindings, rider look, theme,
//! interface size, mouse aim, display, performance overlay level, telemetry toggle,
//! input delay, manager URL, ranked accounts).
//!
//! A small JSON file in the platform config dir (override with
//! `CITRONAD_CONFIG_FILE`). Reading or writing it can fail for ordinary reasons
//! (first run, read-only disk, hand-edit typos): every failure is logged and
//! the game carries on with defaults / unsaved settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use shared::PlayerColor;
use shared::protocol::clean_name;

use crate::account::{Accounts, SavedAccount};
use crate::connection::{MAX_ROLLBACK_TICKS, SessionParams};
use crate::look::{Look, random_look};
use crate::settings::{
    AimSettings, AudioSettings, Binding, CameraSettings, DisplaySettings, KeyAction, KeyBindings,
    OverlayLevel, PlayerName,
};
use crate::telemetry::TelemetryChoice;
use crate::theme::{Theme, ThemeId};
use crate::ui_core::InterfaceScale;

#[cfg(not(target_family = "wasm"))]
const CONFIG_FILE_ENV: &str = "CITRONAD_CONFIG_FILE";
const APP_DIR: &str = "citronad";
const FILE_NAME: &str = "client.json";

/// Directory for user-saved hosted server room `.toml` files (`<config_dir>/citronad/rooms`).
pub fn host_rooms_dir() -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    {
        if let Ok(path) = std::env::var(CONFIG_FILE_ENV)
            && !path.is_empty()
            && let Some(parent) = Path::new(&path).parent()
        {
            return Some(parent.join("rooms"));
        }
        dirs::config_dir().map(|d| d.join(APP_DIR).join("rooms"))
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

/// Where replays are saved (`<data_dir>/citronad/replays`); next to the
/// config file when `CITRONAD_CONFIG` names one. `None` in the browser.
pub fn replay_dir() -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    {
        if let Ok(path) = std::env::var(CONFIG_FILE_ENV)
            && !path.is_empty()
            && let Some(parent) = Path::new(&path).parent()
        {
            return Some(parent.join("replays"));
        }
        dirs::data_dir().map(|d| d.join(APP_DIR).join("replays"))
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

/// The [`SessionParams`] tick counts that Settings edits.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputDelay {
    pub minimum_input_delay_ticks: u16,
    pub maximum_input_delay_before_prediction: u16,
    pub maximum_predicted_ticks: u16,
}

impl From<&SessionParams> for InputDelay {
    fn from(params: &SessionParams) -> Self {
        Self {
            minimum_input_delay_ticks: params.minimum_input_delay_ticks,
            maximum_input_delay_before_prediction: params.maximum_input_delay_before_prediction,
            maximum_predicted_ticks: params.maximum_predicted_ticks,
        }
    }
}

impl Default for InputDelay {
    fn default() -> Self {
        Self::from(&SessionParams::default())
    }
}

/// On-disk shape. Every field is optional so older or hand-trimmed files
/// still load; unknown fields are ignored.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedConfig {
    pub player_name: Option<String>,
    pub left_keys: Option<Vec<Binding>>,
    pub right_keys: Option<Vec<Binding>>,
    /// Brake keys; `None` (a file from before the brake) means the default,
    /// or none when the default key already turns.
    pub brake_keys: Option<Vec<Binding>>,
    /// The other actions' keys, by [`KeyAction::id`].
    #[serde(deserialize_with = "lenient")]
    pub action_keys: Option<BTreeMap<String, serde_json::Value>>,
    /// Mouse aim on foot; `None` means the defaults.
    #[serde(deserialize_with = "lenient")]
    pub aim: Option<AimSettings>,
    /// The desktop window; `None` means the defaults.
    #[serde(deserialize_with = "lenient")]
    pub display: Option<DisplaySettings>,
    /// Lobby manager base URL; the `MANAGER_URL` env var still wins.
    pub manager_url: Option<String>,
    /// Selected visual theme; `None` (or an unknown name) means the default.
    #[serde(deserialize_with = "lenient")]
    pub theme: Option<ThemeId>,
    /// The camera turns with the followed rider; `None` means yes.
    pub camera_rotation: Option<bool>,
    /// Interface size in eighths; `None` (or a size Settings doesn't offer)
    /// means 100%.
    #[serde(deserialize_with = "lenient")]
    pub interface_scale: Option<InterfaceScale>,
    /// Performance overlay level (F3); `None` (or a level this build does
    /// not know) means off.
    #[serde(deserialize_with = "lenient")]
    pub overlay: Option<OverlayLevel>,
    /// Telemetry on or off (Settings); `None` means on.
    pub telemetry: Option<bool>,
    /// Rider color (packed RGB); `None` means "roll one on first launch".
    #[serde(deserialize_with = "lenient")]
    pub rider_color: Option<u32>,
    /// Volumes and mute; `None` (or an unreadable block) means the defaults.
    #[serde(deserialize_with = "lenient")]
    pub audio: Option<AudioSettings>,
    /// Input delay and prediction; `None` means the defaults, so that a
    /// retuned default reaches whoever never changed them.
    #[serde(deserialize_with = "lenient")]
    pub input_delay: Option<InputDelay>,
    /// Anonymous ranked accounts, by manager base URL.
    pub accounts: BTreeMap<String, SavedAccount>,
}

/// A value this build cannot read (an unknown theme or level saved by another
/// version, a typo) reads as "not set" instead of failing the whole file, which
/// would throw away the name and key bindings too.
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let raw = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(raw.and_then(|value| serde_json::from_value(value).ok()))
}

impl SavedConfig {
    /// The mouse aim to start with (the file is a trust boundary).
    pub fn aim(&self) -> AimSettings {
        self.aim.unwrap_or_default().clamped()
    }

    /// The window settings to start with (the file is a trust boundary).
    pub fn display(&self) -> DisplaySettings {
        self.display.clone().unwrap_or_default().clamped()
    }

    /// Camera setting to start with.
    pub fn camera(&self) -> CameraSettings {
        self.camera_rotation
            .map_or_else(CameraSettings::default, |rotate| CameraSettings { rotate })
    }

    /// The interface size to start with (the file is a trust boundary).
    pub fn interface_scale(&self) -> InterfaceScale {
        self.interface_scale
            .filter(|s| InterfaceScale::ALL.contains(s))
            .unwrap_or_default()
    }

    /// Performance overlay level to start with.
    pub fn overlay(&self) -> OverlayLevel {
        self.overlay.unwrap_or_default()
    }

    /// The telemetry toggle to start with.
    pub fn telemetry(&self) -> TelemetryChoice {
        self.telemetry
            .map_or_else(TelemetryChoice::default, TelemetryChoice)
    }

    /// The volumes to start with (the file is a trust boundary).
    pub fn audio(&self) -> AudioSettings {
        self.audio.unwrap_or_default().clamped()
    }

    /// The session timings to start with (the file is a trust boundary).
    pub fn session(&self) -> SessionParams {
        let delay = self.input_delay.unwrap_or_default();
        SessionParams {
            minimum_input_delay_ticks: delay.minimum_input_delay_ticks.min(MAX_ROLLBACK_TICKS),
            maximum_input_delay_before_prediction: delay
                .maximum_input_delay_before_prediction
                .min(MAX_ROLLBACK_TICKS),
            maximum_predicted_ticks: delay.maximum_predicted_ticks.min(MAX_ROLLBACK_TICKS),
            ..default()
        }
    }

    /// The theme to start with.
    pub fn theme(&self) -> Theme {
        Theme::from_id(self.theme.unwrap_or_default())
    }

    /// The look to start with. A missing color is rolled randomly; the flag
    /// says so, so the caller can save it (a look that is not saved would
    /// change on every launch).
    pub fn look(&self) -> (Look, bool) {
        match self.rider_color {
            Some(color) => {
                let color = PlayerColor::masked(color).0;
                (Look { color }, false)
            }
            None => (random_look(), true),
        }
    }

    /// The name to start with (sanitized so a bad file cannot poison it). A
    /// missing or blank one is rolled randomly; the flag says so, like
    /// [`Self::look`].
    pub fn name(&self) -> (PlayerName, bool) {
        match self.player_name.as_deref().and_then(clean_name) {
            Some(name) => (PlayerName(name), false),
            None => (PlayerName::default(), true),
        }
    }

    /// The saved key bindings, completed with defaults
    /// ([`KeyBindings::from_saved`]).
    pub fn bindings(&self) -> KeyBindings {
        KeyBindings::from_saved(|action| match action {
            KeyAction::Left => self.left_keys.clone(),
            KeyAction::Right => self.right_keys.clone(),
            KeyAction::Brake => self.brake_keys.clone(),
            other => {
                let list = self.action_keys.as_ref()?.get(other.id())?;
                serde_json::from_value(list.clone()).ok()
            }
        })
    }
}

/// [`SavedConfig::action_keys`] of these bindings.
fn action_keys(bindings: &KeyBindings) -> BTreeMap<String, serde_json::Value> {
    KeyAction::ALL
        .into_iter()
        .filter(|a| !matches!(a, KeyAction::Left | KeyAction::Right | KeyAction::Brake))
        .map(|a| (a.id().to_owned(), serde_json::json!(bindings.keys(a))))
        .collect()
}

/// Where the config lives, if the platform has a place for it. In the browser
/// the "path" is only the `localStorage` key.
#[cfg(target_family = "wasm")]
pub fn config_path() -> Option<PathBuf> {
    Some(PathBuf::from(APP_DIR).join(FILE_NAME))
}

/// Where the config file lives, if the platform has a config dir.
#[cfg(not(target_family = "wasm"))]
pub fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(CONFIG_FILE_ENV).filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    dirs::config_dir().map(|dir| dir.join(APP_DIR).join(FILE_NAME))
}

/// Read the config from `localStorage`; missing or corrupt yields defaults.
#[cfg(target_family = "wasm")]
pub fn load_from(path: &Path) -> SavedConfig {
    let Some(text) = crate::platform::local_storage::read(&path.to_string_lossy()) else {
        return SavedConfig::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|err| {
        warn!(%err, "Saved config is corrupt; using defaults");
        SavedConfig::default()
    })
}

/// Write the config to `localStorage`.
#[cfg(target_family = "wasm")]
pub fn save_to(path: &Path, config: &SavedConfig) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(config).map_err(std::io::Error::other)?;
    crate::platform::local_storage::write(&path.to_string_lossy(), &text)
        .map_err(std::io::Error::other)
}

/// Read the config; a missing, unreadable or corrupt file yields defaults.
#[cfg(not(target_family = "wasm"))]
pub fn load_from(path: &Path) -> SavedConfig {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
            warn!(path = %path.display(), %err, "Config file is corrupt; using defaults");
            SavedConfig::default()
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => SavedConfig::default(),
        Err(err) => {
            warn!(path = %path.display(), %err, "Could not read config; using defaults");
            SavedConfig::default()
        }
    }
}

/// Write the config, creating its directory. The file is written next to its
/// destination and renamed over it, so a crash or a full disk mid-write leaves
/// the previous config intact instead of a truncated one. Errors are returned
/// for the caller to log.
#[cfg(not(target_family = "wasm"))]
pub fn save_to(path: &Path, config: &SavedConfig) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(config).map_err(std::io::Error::other)?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// How long the preferences must stay unchanged before they are written, so
/// typing a name does not hit the disk on every keystroke.
const SAVE_DEBOUNCE_SECS: f64 = 0.5;

/// Where and what to persist; the manager URL is carried through untouched.
#[derive(Resource, Debug, Clone)]
pub struct Preferences {
    path: Option<PathBuf>,
    manager_url: Option<String>,
    /// When the newest unsaved change happened (`Time<Real>` seconds).
    dirty_since: Option<f64>,
}

impl Preferences {
    /// Load the config file and return it with the handle used to save later.
    pub fn load() -> (Self, SavedConfig) {
        let path = config_path();
        let saved = path.as_deref().map(load_from).unwrap_or_default();
        match &path {
            Some(path) => info!(path = %path.display(), "Client preferences"),
            None => warn!("No config directory on this platform; settings will not persist"),
        }
        let prefs = Self {
            path,
            manager_url: saved.manager_url.clone(),
            dirty_since: None,
        };
        (prefs, saved)
    }

    /// Schedule a save for something the preference systems cannot see change
    /// (a look rolled at startup: the first run of the persist system is skipped).
    pub fn mark_dirty(&mut self) {
        self.dirty_since.get_or_insert(0.0);
    }
}

/// Save name and bindings once they have stopped changing for
/// [`SAVE_DEBOUNCE_SECS`], and immediately on app exit. The first run is
/// skipped: resources just inserted from the file count as "changed".
// Bevy injects each resource as its own parameter; the count is structural.
pub fn persist_preferences(
    mut prefs: ResMut<Preferences>,
    name: Res<PlayerName>,
    bindings: Res<KeyBindings>,
    theme: Res<Theme>,
    aim: Res<AimSettings>,
    display: Res<DisplaySettings>,
    camera: Res<CameraSettings>,
    interface: Res<InterfaceScale>,
    overlay: Res<OverlayLevel>,
    telemetry: Res<TelemetryChoice>,
    // Paired to stay within Bevy's system parameter limit.
    (audio, session): (Res<AudioSettings>, Res<SessionParams>),
    look: Res<Look>,
    accounts: Res<Accounts>,
    time: Res<Time<Real>>,
    mut exits: MessageReader<AppExit>,
    mut started: Local<bool>,
) {
    let now = time.elapsed_secs_f64();
    let exiting = exits.read().count() > 0;
    if !*started {
        *started = true;
    } else if name.is_changed()
        || bindings.is_changed()
        || theme.is_changed()
        || aim.is_changed()
        || display.is_changed()
        || camera.is_changed()
        || interface.is_changed()
        || overlay.is_changed()
        || telemetry.is_changed()
        || audio.is_changed()
        || session.is_changed()
        || look.is_changed()
        || accounts.is_changed()
    {
        prefs.dirty_since = Some(now);
    }
    let Some(since) = prefs.dirty_since else {
        return;
    };
    if !exiting && now - since < SAVE_DEBOUNCE_SECS {
        return;
    }
    prefs.dirty_since = None;
    let Some(path) = &prefs.path else {
        return;
    };
    let config = SavedConfig {
        player_name: Some(name.0.clone()),
        left_keys: Some(bindings.keys(KeyAction::Left).to_vec()),
        right_keys: Some(bindings.keys(KeyAction::Right).to_vec()),
        brake_keys: Some(bindings.keys(KeyAction::Brake).to_vec()),
        action_keys: Some(action_keys(&bindings)),
        aim: Some(*aim),
        display: Some(display.clone()),
        manager_url: prefs.manager_url.clone(),
        theme: Some(theme.id),
        camera_rotation: Some(camera.rotate),
        interface_scale: Some(*interface),
        overlay: Some(*overlay),
        telemetry: Some(telemetry.0),
        audio: Some(*audio),
        input_delay: Some(InputDelay::from(&*session)).filter(|d| *d != InputDelay::default()),
        rider_color: Some(look.color),
        accounts: accounts.0.clone(),
    };
    if let Err(err) = save_to(path, &config) {
        warn!(path = %path.display(), %err, "Could not save preferences");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("citronad-config-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("nested").join(FILE_NAME)
    }

    #[test]
    fn round_trips_name_bindings_and_manager_url() {
        let path = temp_file("roundtrip");
        let mut bindings = KeyBindings::default();
        bindings.remove_key(KeyAction::Left, 0).unwrap();
        bindings.remove_key(KeyAction::Forward, 0).unwrap();
        let config = SavedConfig {
            player_name: Some("Neo".into()),
            left_keys: Some(bindings.keys(KeyAction::Left).to_vec()),
            right_keys: Some(bindings.keys(KeyAction::Right).to_vec()),
            brake_keys: Some(bindings.keys(KeyAction::Brake).to_vec()),
            action_keys: Some(action_keys(&bindings)),
            aim: Some(AimSettings {
                sensitivity: 2.0,
                invert_y: true,
            }),
            display: Some(DisplaySettings {
                fullscreen: true,
                fps_cap: Some(120),
                ..default()
            }),
            manager_url: Some("http://lobby.example:3001".into()),
            theme: Some(ThemeId::Grid82),
            camera_rotation: Some(true),
            interface_scale: Some(InterfaceScale(12)),
            overlay: Some(OverlayLevel::Net),
            telemetry: Some(true),
            audio: Some(AudioSettings {
                music: 0.25,
                muted: true,
                ..default()
            }),
            input_delay: Some(InputDelay {
                minimum_input_delay_ticks: 2,
                maximum_input_delay_before_prediction: 4,
                maximum_predicted_ticks: 20,
            }),
            rider_color: Some(0x12_34AB),
            accounts: BTreeMap::from([(
                "http://lobby.example:3001".into(),
                SavedAccount {
                    id: "u1".into(),
                    credential: "u1.secret".into(),
                },
            )]),
        };
        save_to(&path, &config).unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded, config);
        assert_eq!(loaded.name().0.0, "Neo");
        assert_eq!(loaded.bindings(), bindings);
        assert_eq!(loaded.aim(), config.aim.unwrap());
        assert_eq!(loaded.display(), config.display());
        assert_eq!(loaded.overlay(), OverlayLevel::Net);
        assert_eq!(loaded.interface_scale(), InterfaceScale(12));
        assert_eq!(loaded.telemetry(), TelemetryChoice(true));
        assert_eq!(loaded.audio(), config.audio.unwrap());
        assert_eq!(
            InputDelay::from(&loaded.session()),
            config.input_delay.unwrap()
        );
        assert_eq!(SavedConfig::default().telemetry(), TelemetryChoice(false));
        let (look, rolled) = loaded.look();
        assert!(!rolled, "a complete saved look is never re-rolled");
        assert_eq!(look.color, 0x12_34AB);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_file_from_before_the_rebinding_keeps_its_keys() {
        // The shape an earlier build wrote, with a turn key on Tab.
        let text = r#"{ "player_name": "Neo", "effects": false,
            "left_keys": [{"code":"Tab","label":"Tab"}],
            "right_keys": [{"code":"KeyK","label":"K"}],
            "brake_keys": [{"code":"KeyB","label":"B"}],
            "accounts": {"http://x": {"id":"u1","credential":"u1.secret"}} }"#;
        let config: SavedConfig = serde_json::from_str(text).unwrap();
        assert_eq!(config.name().0.0, "Neo");
        assert_eq!(config.accounts.len(), 1);
        let bindings = config.bindings();
        let codes = |a| bindings.codes(a).collect::<Vec<_>>();
        assert_eq!(codes(KeyAction::Left), [KeyCode::Tab]);
        assert_eq!(codes(KeyAction::Brake), [KeyCode::KeyB]);
        assert!(codes(KeyAction::Scoreboard).is_empty());
        assert_eq!(
            bindings.keys(KeyAction::Fire),
            KeyBindings::default().keys(KeyAction::Fire)
        );
    }

    #[test]
    fn an_unreadable_new_block_keeps_the_rest_of_the_file() {
        let text = r#"{ "player_name": "Neo", "display": "big", "aim": 3,
            "action_keys": {"chat": "nope", "mute": []} }"#;
        let config: SavedConfig = serde_json::from_str(text).unwrap();
        assert_eq!(config.name().0.0, "Neo");
        assert_eq!(config.display(), DisplaySettings::default());
        assert_eq!(config.aim(), AimSettings::default());
        let bindings = config.bindings();
        assert_eq!(
            bindings.keys(KeyAction::Chat),
            KeyBindings::default().keys(KeyAction::Chat)
        );
        assert!(
            bindings.keys(KeyAction::Mute).is_empty(),
            "removed stays so"
        );
    }

    #[test]
    fn an_unknown_theme_keeps_the_rest_of_the_file() {
        let text = r#"{ "player_name": "Neo", "theme": "FromTheFuture" }"#;
        let config: SavedConfig = serde_json::from_str(text).unwrap();
        assert_eq!(config.theme, None);
        assert_eq!(config.theme().id, ThemeId::default());
        assert_eq!(config.name().0.0, "Neo");
    }

    #[test]
    fn a_field_it_does_not_know_or_a_bad_color_does_not_lose_the_file() {
        let text = r#"{ "player_name": "Neo", "some_unknown_field": "x", "rider_color": -4 }"#;
        let config: SavedConfig = serde_json::from_str(text).unwrap();
        assert_eq!(config.rider_color, None);
        assert_eq!(config.name().0.0, "Neo");
        let (_, rolled) = config.look();
        assert!(rolled);
    }

    #[test]
    fn a_missing_or_blank_name_is_rolled() {
        for player_name in [None, Some(" \u{200B} ".to_owned())] {
            let (name, rolled) = SavedConfig {
                player_name,
                ..Default::default()
            }
            .name();
            assert!(rolled);
            assert!(!name.is_blank());
        }
        let (_, rolled) = SavedConfig {
            player_name: Some("Neo".into()),
            ..Default::default()
        }
        .name();
        assert!(!rolled);
    }

    #[test]
    fn a_saved_color_is_masked_to_what_the_wire_carries() {
        let wide = SavedConfig {
            rider_color: Some(0xFF12_3456),
            ..Default::default()
        };
        assert_eq!(wide.look(), (Look { color: 0x12_3456 }, false));
    }

    #[test]
    fn a_rolled_look_is_saved_even_though_the_first_run_is_skipped() {
        let path = temp_file("rolled");
        let mut world = persist_world(path.clone());
        world.resource_mut::<Preferences>().mark_dirty();
        let mut schedule = Schedule::default();
        schedule.add_systems(persist_preferences);
        frame(&mut world, &mut schedule, 1);
        assert!(!path.exists(), "still debounced");
        frame(&mut world, &mut schedule, 600);
        let saved = load_from(&path);
        assert_eq!(saved.rider_color, Some(Look::default().color));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn changing_the_look_saves_it() {
        let path = temp_file("look-change");
        let mut world = persist_world(path.clone());
        let mut schedule = Schedule::default();
        schedule.add_systems(persist_preferences);
        frame(&mut world, &mut schedule, 1);
        world.resource_mut::<Look>().color = 0x12_34AB;
        frame(&mut world, &mut schedule, 100);
        frame(&mut world, &mut schedule, 600);
        assert_eq!(load_from(&path).rider_color, Some(0x12_34AB));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn changing_the_overlay_level_saves_it() {
        let path = temp_file("overlay-change");
        let mut world = persist_world(path.clone());
        let mut schedule = Schedule::default();
        schedule.add_systems(persist_preferences);
        frame(&mut world, &mut schedule, 1);
        *world.resource_mut::<OverlayLevel>() = OverlayLevel::Fps;
        frame(&mut world, &mut schedule, 100);
        frame(&mut world, &mut schedule, 600);
        let saved = load_from(&path);
        assert_eq!(saved.overlay, Some(OverlayLevel::Fps));
        assert_eq!(saved.overlay(), OverlayLevel::Fps);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn an_overlay_level_from_a_newer_build_reads_as_off() {
        let text = r#"{ "player_name": "Neo", "overlay": "Everything" }"#;
        let config: SavedConfig = serde_json::from_str(text).unwrap();
        assert_eq!(config.overlay, None);
        assert_eq!(config.overlay(), OverlayLevel::Off);
        assert_eq!(config.name().0.0, "Neo");
        // An older file without the field: off.
        let config: SavedConfig = serde_json::from_str(r#"{ "player_name": "Neo" }"#).unwrap();
        assert_eq!(config.overlay(), OverlayLevel::Off);
    }

    #[test]
    fn audio_settings_survive_old_files_garbage_and_partial_blocks() {
        let old: SavedConfig = serde_json::from_str(r#"{ "player_name": "Neo" }"#).unwrap();
        assert_eq!(old.audio(), AudioSettings::default());
        let garbage: SavedConfig =
            serde_json::from_str(r#"{ "player_name": "Neo", "audio": "loud" }"#).unwrap();
        assert_eq!(garbage.audio, None);
        assert_eq!(garbage.name().0.0, "Neo");
        let partial: SavedConfig =
            serde_json::from_str(r#"{ "audio": { "music": 7.0, "muted": true } }"#).unwrap();
        let audio = partial.audio();
        assert_eq!((audio.music, audio.muted), (1.0, true));
        assert_eq!(audio.master, AudioSettings::default().master);
    }

    #[test]
    fn an_interface_size_settings_does_not_offer_reads_as_the_default() {
        for raw in [
            r#"{ "interface_scale": 5 }"#,
            r#"{ "interface_scale": "big" }"#,
        ] {
            let config: SavedConfig = serde_json::from_str(raw).unwrap();
            assert_eq!(config.interface_scale(), InterfaceScale::default());
        }
    }

    #[test]
    fn changing_the_volume_saves_it() {
        let path = temp_file("audio-change");
        let mut world = persist_world(path.clone());
        let mut schedule = Schedule::default();
        schedule.add_systems(persist_preferences);
        frame(&mut world, &mut schedule, 1);
        world.resource_mut::<AudioSettings>().muted = true;
        frame(&mut world, &mut schedule, 100);
        frame(&mut world, &mut schedule, 600);
        assert!(load_from(&path).audio().muted);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn input_delay_is_bounded_and_saved_only_off_the_defaults() {
        let wild: SavedConfig =
            serde_json::from_str(r#"{ "input_delay": { "maximum_predicted_ticks": 60000 } }"#)
                .unwrap();
        assert_eq!(
            wild.session(),
            SessionParams {
                maximum_predicted_ticks: MAX_ROLLBACK_TICKS,
                ..default()
            }
        );

        let path = temp_file("input-delay");
        let mut world = persist_world(path.clone());
        let mut schedule = Schedule::default();
        schedule.add_systems(persist_preferences);
        frame(&mut world, &mut schedule, 1);
        world
            .resource_mut::<SessionParams>()
            .minimum_input_delay_ticks += 1;
        frame(&mut world, &mut schedule, 100);
        frame(&mut world, &mut schedule, 600);
        assert_eq!(
            load_from(&path).session(),
            *world.resource::<SessionParams>()
        );
        *world.resource_mut::<SessionParams>() = SessionParams::default();
        frame(&mut world, &mut schedule, 100);
        frame(&mut world, &mut schedule, 600);
        assert_eq!(load_from(&path).input_delay, None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn saving_replaces_the_file_atomically_and_leaves_no_temp_file() {
        let path = temp_file("atomic");
        let first = SavedConfig {
            player_name: Some("One".into()),
            ..Default::default()
        };
        let second = SavedConfig {
            player_name: Some("Two".into()),
            ..Default::default()
        };
        save_to(&path, &first).unwrap();
        save_to(&path, &second).unwrap();
        assert_eq!(load_from(&path), second);
        let entries: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from(FILE_NAME)]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    fn persist_world(path: PathBuf) -> World {
        let mut world = World::new();
        world.init_resource::<Time<Real>>();
        world.init_resource::<Messages<AppExit>>();
        world.init_resource::<KeyBindings>();
        world.insert_resource(PlayerName("Neo".into()));
        world.init_resource::<Theme>();
        world.init_resource::<AimSettings>();
        world.init_resource::<DisplaySettings>();
        world.init_resource::<CameraSettings>();
        world.init_resource::<InterfaceScale>();
        world.init_resource::<OverlayLevel>();
        world.init_resource::<TelemetryChoice>();
        world.init_resource::<AudioSettings>();
        world.init_resource::<SessionParams>();
        world.init_resource::<Look>();
        world.init_resource::<Accounts>();
        world.insert_resource(Preferences {
            path: Some(path),
            manager_url: None,
            dirty_since: None,
        });
        world
    }

    /// Run the system once with a persistent `Local` (the real one runs every
    /// frame); a schedule keeps its state between runs.
    fn frame(world: &mut World, schedule: &mut Schedule, advance_ms: u64) {
        world
            .resource_mut::<Time<Real>>()
            .advance_by(std::time::Duration::from_millis(advance_ms));
        schedule.run(world);
        world.clear_trackers();
    }

    #[test]
    fn typing_is_saved_once_after_the_debounce_and_on_exit() {
        let path = temp_file("debounce");
        let mut world = persist_world(path.clone());
        let mut schedule = Schedule::default();
        schedule.add_systems(persist_preferences);
        frame(&mut world, &mut schedule, 1); // first run is skipped
        assert!(!path.exists());
        for letter in ["N", "Ne", "Neo2"] {
            world.resource_mut::<PlayerName>().0 = letter.into();
            frame(&mut world, &mut schedule, 100);
            assert!(!path.exists(), "no write while typing");
        }
        frame(&mut world, &mut schedule, 600);
        assert_eq!(load_from(&path).player_name.as_deref(), Some("Neo2"));
        std::fs::remove_file(&path).unwrap();
        frame(&mut world, &mut schedule, 600);
        assert!(!path.exists(), "nothing new to save");
        // A change right before exit is flushed without waiting.
        world.resource_mut::<PlayerName>().0 = "Last".into();
        world.write_message(AppExit::Success);
        frame(&mut world, &mut schedule, 1);
        assert_eq!(load_from(&path).player_name.as_deref(), Some("Last"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn missing_corrupt_or_illegal_files_fall_back_to_defaults() {
        let path = temp_file("bad");
        assert_eq!(load_from(&path), SavedConfig::default());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load_from(&path), SavedConfig::default());
        // Parses, but binds Escape: that key is dropped, the rest kept.
        let escape = Binding::from_code(KeyCode::Escape);
        let config = SavedConfig {
            player_name: Some("  Trin\u{7}ity  ".into()),
            left_keys: Some(vec![escape]),
            ..Default::default()
        };
        assert_eq!(config.bindings(), KeyBindings::default());
        assert_eq!(config.name().0.0, "Trinity");
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn unwritable_location_reports_an_error_instead_of_panicking() {
        // A path whose parent is a regular file can never be created.
        let file = temp_file("blocked");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "x").unwrap();
        assert!(save_to(&file.join("client.json"), &SavedConfig::default()).is_err());
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }
}
