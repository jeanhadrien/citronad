//! The workbench: live tuning of the game's numbers.
//! Desktop only, behind the cargo feature `workbench`; the web build never
//! enables it.
//!
//! A params resource (an ordinary `Resource + Reflect + Default`, owned by the
//! module whose consts it holds) is put on the panel with
//! [`Workbench::expose`]. The panel (F10) edits it through reflection, resets
//! a field or a tab to `T::default()` (or [`Workbench::set_default`]'s value),
//! and exports what differs from the
//! default as `file: CONST old -> new` lines. Nothing is clamped or checked:
//! a slider range is only a hint.
//!
//! Tabs: every exposed resource belongs to a tab ([`Workbench::expose_in`]);
//! the plain [`Workbench::expose`] uses [`CLIENT_TAB`]. The Match and Bots tabs
//! (`match_tab`, `bots_tab`) and later the Session tab by exposing into their own tab name from
//! their own `add_*` function, called from [`add_workbench`].
//!
//! A tab may carry a [`TabHead`]: a header drawn above its entries (status,
//! hints, a button that acts on the world) that can also hide the entries, and
//! an entry may print its own export instead of `file: CONST old -> new` lines
//! ([`Workbench::expose_custom`]); the Match tab (`match_tab`) uses both.
//!
//! Registration is [`add_workbench`] (the one call from `main.rs`). It never
//! draws into the terminal grid.

mod audio_tab;
mod bots_tab;
mod match_tab;
mod panel;
mod session_tab;
pub mod value;

use bevy::ecs::component::Mutable;
use bevy::prelude::*;
use bevy::reflect::structs::Struct;
use bevy::reflect::{GetTypeRegistration, Reflect, TypePath};
use bevy_egui::{EguiPrimaryContextPass, egui};

use crate::chat::{ChatParams, ChatState};
use crate::connection::ClientNetParams;
use crate::menu::MenuParams;
use crate::render;
use crate::render::arena::ArenaLookParams;
use crate::render::camera::CameraParams;
use crate::render::debug::DebugDrawParams;
use crate::render::fog::FogViewParams;
use crate::render::fx::WorldFxParams;
use crate::render::hud::HudParams;
use crate::render::light::LightParams;
use crate::render::perf::PerfParams;
use crate::render::player::RiderLookParams;
use crate::render::round::PanelParams;
use crate::render::smooth::SmoothParams;
use crate::render::trail::TrailParams;
use crate::settings::RebindState;
use crate::tui::fx::FxParams;
use crate::tui::grid::GridParams;
use crate::tui::raster::RasterParams;

/// Key that opens and closes the panel.
pub const WORKBENCH_KEY: KeyCode = KeyCode::F10;

/// Tab of the client's own constants.
pub const CLIENT_TAB: &str = "Client";

/// One field of an exposed struct: its name, the const it came from, and an
/// optional slider range (a hint; typed values are never clamped).
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub field: &'static str,
    pub konst: &'static str,
    pub range: Option<(f64, f64)>,
}

impl Field {
    pub const fn new(field: &'static str, konst: &'static str) -> Self {
        Field {
            field,
            konst,
            range: None,
        }
    }

    /// Slider range hint.
    pub const fn range(mut self, lo: f64, hi: f64) -> Self {
        self.range = Some((lo, hi));
        self
    }
}

/// What a params resource must be to go on the panel: a mutable resource,
/// reflected as a struct, with a `Default` to reset to.
pub trait Exposable:
    Resource<Mutability = Mutable> + Reflect + Struct + Default + GetTypeRegistration + TypePath
{
}

impl<T> Exposable for T where
    T: Resource<Mutability = Mutable> + Reflect + Struct + Default + GetTypeRegistration + TypePath
{
}

/// A change to the world a tab head asks for; applied after the frame's draw.
pub type WorldAction = Box<dyn FnOnce(&mut World) + Send + Sync>;

/// A tab's header: drawn above its entries. Returns whether the entries are
/// drawn (editable) this frame.
pub type TabHead = fn(&mut egui::Ui, &World, &mut Vec<WorldAction>) -> bool;

/// Prints one entry's block of the export (empty: nothing changed).
type Exporter = fn(&World) -> String;

type Getter = fn(&World) -> Option<&dyn Reflect>;
type GetterMut = fn(&mut World) -> Option<&mut dyn Reflect>;

/// One exposed resource.
pub struct Entry {
    /// Source file the consts live in, as printed by the export.
    pub file: &'static str,
    /// Short type name, the panel heading.
    pub title: &'static str,
    pub fields: Vec<Field>,
    /// `T::default()` unless [`Workbench::set_default`] moved it: what reset
    /// goes back to and the export compares with.
    pub default: Box<dyn Reflect>,
    get: Getter,
    get_mut: GetterMut,
    /// Prints this entry's block of the export in place of the
    /// `file: CONST old -> new` lines.
    pub export: Option<Exporter>,
}

impl Entry {
    fn new<T: Exposable>(file: &'static str, fields: &[Field], export: Option<Exporter>) -> Self {
        Entry {
            file,
            title: T::type_path().rsplit("::").next().unwrap_or("?"),
            fields: fields.to_vec(),
            default: Box::new(T::default()),
            get: |w| w.get_resource::<T>().map(|r| r as &dyn Reflect),
            get_mut: |w| {
                w.get_resource_mut::<T>()
                    .map(|r| r.into_inner() as &mut dyn Reflect)
            },
            export,
        }
    }

    /// The live resource, if it is in the world.
    pub fn current<'w>(&self, world: &'w World) -> Option<&'w dyn Reflect> {
        (self.get)(world)
    }

    /// The live resource, marked changed. Only call to write.
    pub fn current_mut<'w>(&self, world: &'w mut World) -> Option<&'w mut dyn Reflect> {
        (self.get_mut)(world)
    }
}

/// A named group of exposed resources.
pub struct Tab {
    pub name: &'static str,
    pub entries: Vec<Entry>,
    pub head: Option<TabHead>,
}

/// The registry and the panel state.
#[derive(Resource, Default)]
pub struct Workbench {
    pub open: bool,
    /// Index of the shown tab.
    pub tab: usize,
    pub tabs: Vec<Tab>,
    /// The last export text, shown under the button.
    pub exported: String,
}

impl Workbench {
    /// Put `T` on the [`CLIENT_TAB`].
    pub fn expose<T: Exposable>(app: &mut App, file: &'static str, fields: &[Field]) {
        Self::expose_in::<T>(app, CLIENT_TAB, file, fields);
    }

    /// Put `T` on the tab `tab` (created on first use) and register its type
    /// (`reflect_auto_register` is off on purpose).
    pub fn expose_in<T: Exposable>(
        app: &mut App,
        tab: &'static str,
        file: &'static str,
        fields: &[Field],
    ) {
        Self::register::<T>(app, tab, file, fields, None);
    }

    /// Like [`Workbench::expose_in`], with `export` printing the entry's block
    /// of the export (an empty text means no change). A field name may be a
    /// dotted path into a nested struct.
    pub fn expose_custom<T: Exposable>(
        app: &mut App,
        tab: &'static str,
        file: &'static str,
        fields: &[Field],
        export: Exporter,
    ) {
        Self::register::<T>(app, tab, file, fields, Some(export));
    }

    /// What reset goes back to (and the panel compares with) for `T`, when it
    /// is not `T::default()` (the Audio tab: the bank file as last loaded).
    pub fn set_default<T: Exposable>(&mut self, value: T) {
        for entry in self.tabs.iter_mut().flat_map(|t| &mut t.entries) {
            if entry.default.is::<T>() {
                entry.default = Box::new(value);
                return;
            }
        }
    }

    /// Give `tab` (created on first use) a header drawn above its entries.
    pub fn head_for(app: &mut App, tab: &'static str, head: TabHead) {
        let mut bench = app
            .world_mut()
            .get_resource_or_insert_with(Workbench::default);
        let at = Self::tab_index(&mut bench, tab);
        bench.tabs[at].head = Some(head);
    }

    fn tab_index(bench: &mut Workbench, tab: &'static str) -> usize {
        match bench.tabs.iter().position(|t| t.name == tab) {
            Some(at) => at,
            None => {
                bench.tabs.push(Tab {
                    name: tab,
                    entries: Vec::new(),
                    head: None,
                });
                bench.tabs.len() - 1
            }
        }
    }

    fn register<T: Exposable>(
        app: &mut App,
        tab: &'static str,
        file: &'static str,
        fields: &[Field],
        export: Option<Exporter>,
    ) {
        app.register_type::<T>();
        app.init_resource::<T>();
        let entry = Entry::new::<T>(file, fields, export);
        let mut bench = app
            .world_mut()
            .get_resource_or_insert_with(Workbench::default);
        let at = Self::tab_index(&mut bench, tab);
        bench.tabs[at].entries.push(entry);
    }

    /// The changed fields of every exposed resource, one `file: CONST old ->
    /// new` per line, then the blocks entries print themselves (the match
    /// and room tables), a blank line apart; empty when nothing differs from
    /// the defaults.
    pub fn export(&self, world: &World) -> String {
        let mut lines = Vec::new();
        let mut blocks = Vec::new();
        for tab in &self.tabs {
            for entry in &tab.entries {
                if let Some(print) = entry.export {
                    blocks.push(print(world));
                } else if let Some(now) = entry.current(world) {
                    lines.extend(value::export_entry(now.as_partial_reflect(), entry));
                }
            }
        }
        let mut parts = vec![lines.join("\n")];
        parts.extend(blocks);
        parts.retain(|part| !part.is_empty());
        parts.join("\n\n")
    }
}

/// F10 toggles the panel, except while a key binding is being captured or the
/// chat box is open (same rule as the F3 overlay).
fn toggle_workbench(
    keys: Res<ButtonInput<KeyCode>>,
    rebind: Res<RebindState>,
    chat: Res<ChatState>,
    mut bench: ResMut<Workbench>,
) {
    if keys.just_pressed(WORKBENCH_KEY) && rebind.capturing.is_none() && !chat.captures_input() {
        bench.open = !bench.open;
    }
}

/// Everything the workbench registers: the panel, its key, and one `expose`
/// per params struct.
pub fn add_workbench(app: &mut App) {
    app.init_resource::<Workbench>();
    app.add_systems(PreUpdate, toggle_workbench.after(bevy::input::InputSystems));
    app.add_systems(
        EguiPrimaryContextPass,
        panel::workbench_ui.after(render::perf_overlay_ui),
    );
    Workbench::expose::<GridParams>(
        app,
        "tui/grid.rs",
        &[
            Field::new("min_cols", "MIN_COLS").range(20.0, 200.0),
            Field::new("min_rows", "MIN_ROWS").range(8.0, 80.0),
        ],
    );
    Workbench::expose::<FxParams>(
        app,
        "tui/fx.rs",
        &[
            Field::new("screen_coalesce_ms", "SCREEN_COALESCE_MS").range(0.0, 1000.0),
            Field::new("death_coalesce_ms", "DEATH_COALESCE_MS").range(0.0, 1000.0),
            Field::new("death_glitch_ms", "DEATH_GLITCH_MS").range(0.0, 1500.0),
            Field::new("glitch_cell_ratio", "GLITCH_CELL_RATIO").range(0.0, 1.0),
            Field::new("glitch_delay_max_ms", "GLITCH_DELAY_MAX_MS").range(1.0, 500.0),
            Field::new("glitch_action_min_ms", "GLITCH_ACTION_MIN_MS").range(0.0, 500.0),
            Field::new("glitch_action_max_ms", "GLITCH_ACTION_MAX_MS").range(1.0, 500.0),
            Field::new("rubber_fade_ms", "RUBBER_FADE_MS").range(0.0, 1500.0),
            Field::new("banner_sweep_width", "BANNER_SWEEP_WIDTH").range(0.0, 40.0),
            Field::new("banner_sweep_randomness", "BANNER_SWEEP_RANDOMNESS").range(0.0, 40.0),
            Field::new("banner_sweep_ms", "BANNER_SWEEP_MS").range(0.0, 1500.0),
            Field::new("chat_fade_ms", "CHAT_FADE_MS").range(0.0, 1500.0),
        ],
    );
    expose_client_params(app);
    match_tab::add_match_tab(app);
    bots_tab::add_bots_tab(app);
    session_tab::add_session_tab(app);
    audio_tab::add_audio_tab(app);
}

/// The rest of the client inventory.
fn expose_client_params(app: &mut App) {
    Workbench::expose::<ChatParams>(
        app,
        "chat.rs",
        &[
            Field::new("log_cap", "LOG_CAP").range(1.0, 200.0),
            Field::new("shown_while_typing", "SHOWN_WHILE_TYPING").range(1.0, 50.0),
            Field::new("shown_while_idle", "SHOWN_WHILE_IDLE").range(1.0, 50.0),
            Field::new("visible_secs", "VISIBLE_SECS").range(0.0, 30.0),
            Field::new("fade_secs", "FADE_SECS").range(0.1, 10.0),
            Field::new("width", "WIDTH").range(10.0, 120.0),
            Field::new("fade_steps", "FADE_STEPS").range(1.0, 16.0),
        ],
    );
    Workbench::expose::<HudParams>(
        app,
        "render/hud.rs",
        &[
            Field::new("ping_refresh_secs", "PING_REFRESH_SECS").range(0.05, 5.0),
            Field::new("speed_refresh_secs", "SPEED_REFRESH_SECS").range(0.02, 2.0),
            Field::new("gauge_cells", "GAUGE_CELLS").range(2.0, 24.0),
            Field::new("rubber_red_max", "RUBBER_RED_MAX").range(0.0, 1.0),
            Field::new("rubber_amber_max", "RUBBER_AMBER_MAX").range(0.0, 1.0),
        ],
    );
    Workbench::expose::<CameraParams>(
        app,
        "render/camera.rs",
        &[
            Field::new("view_height", "CAMERA_VIEW_HEIGHT").range(200.0, 2000.0),
            Field::new("pitch_deg", "CAMERA_PITCH_DEG").range(0.0, 80.0),
            Field::new("fov_deg", "CAMERA_FOV_DEG").range(20.0, 100.0),
            Field::new("respawn_ease_secs", "RESPAWN_EASE_SECS").range(0.0, 2.0),
            Field::new("rotate_smooth_secs", "ROTATE_SMOOTH_SECS").range(0.0, 1.0),
            Field::new("rotate_max_deg_per_sec", "ROTATE_MAX_DEG_PER_SEC").range(0.0, 360.0),
            Field::new("rotate_window", "ROTATE_WINDOW").range(0.0, 1000.0),
            Field::new("rotate_heading_mix", "ROTATE_HEADING_MIX").range(0.0, 1.0),
            Field::new("follow_smooth_secs", "FOLLOW_SMOOTH_SECS").range(0.0, 1.0),
            Field::new("follow_lead", "FOLLOW_LEAD").range(0.0, 400.0),
            Field::new("follow_max_offset", "FOLLOW_MAX_OFFSET").range(0.0, 600.0),
            Field::new("spectate_delay_secs", "SPECTATE_DELAY_SECS").range(0.0, 3.0),
        ],
    );
    Workbench::expose::<ArenaLookParams>(
        app,
        "render/arena.rs",
        &[
            Field::new("grid_step", "GRID_STEP").range(10.0, 400.0),
            Field::new("grid_thickness", "GRID_THICKNESS").range(0.5, 10.0),
            Field::new("wall_depth", "WALL_DEPTH").range(0.0, 200.0),
            Field::new("grid_depth_bias", "GRID_DEPTH_BIAS").range(0.0, 1.0),
        ],
    );
    Workbench::expose::<RiderLookParams>(
        app,
        "render/player.rs",
        &[
            Field::new("rider_radius", "RIDER_RADIUS").range(4.0, 60.0),
            Field::new("rider_height", "RIDER_HEIGHT").range(1.0, 60.0),
            Field::new("trail_height", "TRAIL_HEIGHT").range(0.5, 60.0),
            Field::new("trail_thickness", "TRAIL_THICKNESS").range(0.0, 20.0),
            Field::new("name_y_offset", "NAME_Y_OFFSET").range(0.0, 100.0),
            Field::new("name_cell_h", "NAME_CELL_H").range(8.0, 60.0),
            Field::new("panel_k", "K (tui/panel.rs)").range(1.0, 4.0),
        ],
    );
    Workbench::expose::<TrailParams>(
        app,
        "render/trail.rs",
        &[
            Field::new("opacity", "OPACITY").range(0.0, 1.0),
            Field::new("top_lighten", "TOP_LIGHTEN").range(0.0, 1.0),
            Field::new("stripe_lighten", "STRIPE_LIGHTEN").range(0.0, 1.0),
            Field::new("stripe_period", "STRIPE_PERIOD").range(1.0, 100.0),
            Field::new("stripe_duty", "STRIPE_DUTY").range(0.0, 1.0),
            Field::new("stripe_angle_deg", "STRIPE_ANGLE_DEG").range(-80.0, 80.0),
            Field::new("stripe_fade_dist", "STRIPE_FADE_DIST").range(50.0, 3000.0),
        ],
    );
    Workbench::expose::<LightParams>(
        app,
        "render/light.rs",
        &[
            Field::new("ambient_brightness", "AMBIENT_BRIGHTNESS").range(0.0, 2000.0),
            Field::new("top_illuminance", "TOP_ILLUMINANCE").range(0.0, 5000.0),
        ],
    );
    Workbench::expose::<SmoothParams>(
        app,
        "render/smooth.rs",
        &[
            Field::new("lag_decay_secs", "LAG_DECAY_SECS").range(0.001, 0.5),
            Field::new("lag_epsilon", "LAG_EPSILON").range(0.0, 1.0),
            Field::new("max_lag", "MAX_LAG").range(0.0, 200.0),
            Field::new("on_trail_tolerance", "ON_TRAIL_TOLERANCE").range(0.0, 10.0),
            Field::new("teleport_distance", "TELEPORT_DISTANCE").range(0.0, 400.0),
        ],
    );
    Workbench::expose::<WorldFxParams>(
        app,
        "render/fx.rs",
        &[
            Field::new("max_particles", "MAX_PARTICLES").range(0.0, 5000.0),
            Field::new("max_step_secs", "MAX_STEP_SECS").range(0.01, 1.0),
            Field::new("drag_per_sec", "DRAG_PER_SEC").range(0.0, 1.0),
            Field::new("sparks_per_sec", "SPARKS_PER_SEC").range(0.0, 200.0),
            Field::new("derez_streaks", "DEREZ_STREAKS").range(0.0, 100.0),
            Field::new("fresh_spawn_trail", "FRESH_SPAWN_TRAIL").range(0.0, 500.0),
            Field::new("ring_radius_wide", "RING_RADIUS_WIDE").range(0.0, 300.0),
        ],
    );
    Workbench::expose::<FogViewParams>(
        app,
        "render/fog.rs",
        &[
            Field::new("mask_downscale", "MASK_DOWNSCALE").range(1.0, 8.0),
            Field::new("circle_sides", "CIRCLE_SIDES").range(3.0, 128.0),
            Field::new("ghost_dim", "GHOST_DIM").range(0.0, 1.0),
        ],
    );
    Workbench::expose::<PanelParams>(
        app,
        "render/round.rs, death.rs, scoreboard.rs",
        &[
            Field::new("banner_top", "BANNER_TOP").range(0.0, 20.0),
            Field::new("banner_min_width", "BANNER_MIN_WIDTH").range(10.0, 100.0),
            Field::new("scoreboard_name_max", "NAME_MAX").range(6.0, 40.0),
            Field::new("kills_w", "KILLS_W").range(1.0, 20.0),
            Field::new("deaths_w", "DEATHS_W").range(1.0, 20.0),
            Field::new("wins_w", "WINS_W").range(1.0, 20.0),
            Field::new("ping_w", "PING_W").range(1.0, 20.0),
            Field::new("gap", "GAP").range(0.0, 8.0),
        ],
    );
    Workbench::expose::<MenuParams>(
        app,
        "menu.rs, tui/focus.rs, tui/widgets.rs",
        &[
            Field::new("narrow", "NARROW").range(30.0, 120.0),
            Field::new("wide", "WIDE").range(30.0, 120.0),
            Field::new("preview_rows", "PREVIEW_ROWS").range(1.0, 16.0),
            Field::new("preview_trail_points", "PREVIEW_TRAIL_POINTS").range(2.0, 100.0),
            Field::new("preview_trail_step", "PREVIEW_TRAIL_STEP").range(0.001, 0.2),
            Field::new("preview_view_height", "PREVIEW_VIEW_HEIGHT").range(20.0, 300.0),
            Field::new("slider_step", "SLIDER_STEP").range(0.001, 0.2),
            Field::new("bar_w", "BAR_W").range(4.0, 60.0),
            Field::new("caret_w", "CARET_W").range(0.0, 8.0),
            Field::new("label_w", "LABEL_W").range(4.0, 40.0),
            Field::new("field_w", "FIELD_W").range(4.0, 60.0),
        ],
    );
    Workbench::expose::<RasterParams>(
        app,
        "tui/raster.rs",
        &[
            Field::new("backing_alpha", "BACKING_ALPHA").range(0.0, 255.0),
            Field::new("default_fg", "DEFAULT_FG"),
        ],
    );
    Workbench::expose::<PerfParams>(
        app,
        "render/perf.rs, stats.rs",
        &[
            Field::new("text_size", "TEXT_SIZE").range(6.0, 32.0),
            Field::new("corner_margin", "CORNER_MARGIN").range(0.0, 100.0),
            Field::new("overlay_alpha", "OVERLAY_ALPHA").range(0.0, 1.0),
            Field::new("graph_width", "GRAPH_SIZE.0").range(50.0, 600.0),
            Field::new("graph_height", "GRAPH_SIZE.1").range(10.0, 200.0),
            Field::new("frame_graph_floor_ms", "FRAME_GRAPH_FLOOR_MS").range(1.0, 100.0),
            Field::new("ping_graph_floor_ms", "PING_GRAPH_FLOOR_MS").range(1.0, 300.0),
            Field::new("graph_fill_alpha", "GRAPH_FILL_ALPHA").range(0.0, 255.0),
            Field::new("hitch_ms", "HITCH_MS").range(10.0, 500.0),
            Field::new("frame_percentile", "FRAME_PERCENTILE").range(0.5, 1.0),
            Field::new("rollback_window_secs", "ROLLBACK_WINDOW_SECS").range(0.5, 30.0),
        ],
    );
    Workbench::expose::<DebugDrawParams>(
        app,
        "render/debug.rs",
        &[
            Field::new("ray_cap", "RAY_CAP").range(10.0, 1000.0),
            Field::new("duel_range", "DUEL_RANGE").range(50.0, 2000.0),
            Field::new("foe_heading_len", "FOE_HEADING_LEN").range(10.0, 500.0),
            Field::new("threat_radius", "THREAT_RADIUS").range(10.0, 300.0),
        ],
    );
    Workbench::expose::<ClientNetParams>(
        app,
        "connection.rs, local_scan.rs, look.rs, account.rs",
        &[
            Field::new("connect_timeout_secs", "CONNECT_TIMEOUT_SECS").range(1.0, 60.0),
            Field::new("quit_grace_secs", "QUIT_GRACE_SECS").range(0.0, 10.0),
            Field::new("autoconnect_retry_secs", "AUTOCONNECT_RETRY_SECS").range(0.1, 10.0),
            Field::new("scan_period_secs", "SCAN_PERIOD_SECS").range(0.2, 10.0),
            Field::new("scan_expiry_secs", "EXPIRY_SECS").range(0.5, 20.0),
            Field::new("look_send_min_secs", "LOOK_SEND_MIN_SECS").range(0.0, 2.0),
            Field::new("request_timeout_secs", "REQUEST_TIMEOUT_SECS").range(1.0, 60.0),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::reflect::TypeRegistry;

    #[derive(Resource, Reflect, Clone, Debug, PartialEq)]
    struct Inner {
        depth: u16,
        on: bool,
    }

    #[derive(Resource, Reflect, Clone, Debug, PartialEq)]
    struct Probe {
        speed: f32,
        count: usize,
        inner: Inner,
        name: String,
    }

    impl Default for Probe {
        fn default() -> Self {
            Probe {
                speed: 360.0,
                count: 3,
                inner: Inner {
                    depth: 2,
                    on: false,
                },
                name: "x".into(),
            }
        }
    }

    const FIELDS: [Field; 4] = [
        Field::new("speed", "SPEED"),
        Field::new("count", "COUNT"),
        Field::new("inner", "INNER"),
        Field::new("name", "NAME"),
    ];

    fn app() -> App {
        let mut app = App::new();
        Workbench::expose::<Probe>(&mut app, "demo.rs", &FIELDS);
        app
    }

    #[test]
    fn an_unchanged_resource_prints_nothing() {
        let app = app();
        let bench = app.world().resource::<Workbench>();
        assert_eq!(bench.export(app.world()), "");
    }

    #[test]
    fn a_changed_field_prints_old_and_new() {
        let mut app = app();
        {
            let mut probe = app.world_mut().resource_mut::<Probe>();
            probe.speed = 400.5;
            probe.inner.depth = 5;
            // Not an editable type: never exported.
            probe.name = "changed".into();
        }
        let bench = app.world().resource::<Workbench>();
        assert_eq!(
            bench.export(app.world()),
            "demo.rs: SPEED 360 -> 400.5\ndemo.rs: INNER.depth 2 -> 5"
        );
    }

    #[test]
    fn expose_registers_the_type_and_puts_it_on_a_tab() {
        let app = app();
        let registry = app.world().resource::<AppTypeRegistry>().read();
        assert!(registry.contains(std::any::TypeId::of::<Probe>()));
        let _: &TypeRegistry = &registry;
        let bench = app.world().resource::<Workbench>();
        assert_eq!(bench.tabs.len(), 1);
        assert_eq!(bench.tabs[0].name, CLIENT_TAB);
        assert_eq!(bench.tabs[0].entries[0].title, "Probe");
    }

    #[test]
    fn writing_and_resetting_go_through_the_paths() {
        let mut app = app();
        let path = vec!["inner".to_owned(), "depth".to_owned()];
        let world = app.world_mut();
        let entry_default;
        {
            let bench = world.resource::<Workbench>();
            entry_default = bench.tabs[0].entries[0].default.reflect_clone().unwrap();
        }
        let wrote = {
            let mut probe = world.resource_mut::<Probe>();
            let target = value::resolve_mut(probe.as_partial_reflect_mut(), &path).unwrap();
            value::Scalar::U16(9).write(target)
        };
        assert!(wrote);
        assert_eq!(world.resource::<Probe>().inner.depth, 9);
        // Reset copies the default's value back.
        let old = value::resolve(entry_default.as_partial_reflect(), &path)
            .and_then(value::Scalar::read)
            .unwrap();
        let mut probe = world.resource_mut::<Probe>();
        let target = value::resolve_mut(probe.as_partial_reflect_mut(), &path).unwrap();
        assert!(old.write(target));
        assert_eq!(world.resource::<Probe>().inner.depth, 2);
        // A type mismatch is refused, not coerced.
        let mut probe = world.resource_mut::<Probe>();
        let target = value::resolve_mut(probe.as_partial_reflect_mut(), &path).unwrap();
        assert!(!value::Scalar::F32(1.0).write(target));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn one_export_prints_client_lines_and_the_match_tables() {
        use crate::draft::MatchDraft;
        let mut app = App::new();
        add_workbench(&mut app);
        app.world_mut().resource_mut::<GridParams>().min_cols = 96;
        {
            let mut draft = app.world_mut().resource_mut::<MatchDraft>();
            draft.physics.base_speed = 400.0;
            draft.turn_interval_secs = 0.05;
        }
        let text = app.world().resource::<Workbench>().export(app.world());
        assert_eq!(
            text,
            "tui/grid.rs: MIN_COLS 80 -> 96\n\n\
             [physics]\n\
             base_speed = 400.0 # BASE_SPEED in shared/src/constants.rs\n\n\
             # add under [round]:\n\
             turn_interval_secs = 0.05 # MIN_TURN_INTERVAL_SECS in shared/src/constants.rs"
        );
        // A dotted field is a path into the nested struct, and resets there.
        let path = value::path_of("physics.base_speed");
        let draft = app.world().resource::<MatchDraft>();
        let now = value::resolve(draft.as_partial_reflect(), &path).and_then(value::Scalar::read);
        assert_eq!(now, Some(value::Scalar::F32(400.0)));
    }

    #[test]
    fn the_shipped_params_start_at_their_defaults() {
        let mut app = App::new();
        add_workbench(&mut app);
        let bench = app.world().resource::<Workbench>();
        assert_eq!(bench.tabs[1].name, match_tab::MATCH_TAB);
        assert_eq!(bench.tabs[2].name, bots_tab::BOTS_TAB);
        assert_eq!(bench.export(app.world()), "");
    }
}
