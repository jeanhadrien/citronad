//! The workbench: live tuning of the game's numbers (`plans/workbench.md`).
//! Desktop only, behind the cargo feature `workbench`; the web build never
//! enables it.
//!
//! A params resource (an ordinary `Resource + Reflect + Default`, owned by the
//! module whose consts it holds) is put on the panel with
//! [`Workbench::expose`]. The panel (F10) edits it through reflection, resets
//! a field or a tab to `T::default()`, and exports what differs from the
//! default as `file: CONST old -> new` lines. Nothing is clamped or checked:
//! a slider range is only a hint.
//!
//! Tabs: every exposed resource belongs to a tab ([`Workbench::expose_in`]);
//! the plain [`Workbench::expose`] uses [`CLIENT_TAB`]. Later phases add the
//! Match, Bots and Session tabs by exposing into their own tab name from
//! their own `add_*` function, called from [`add_workbench`].
//!
//! Registration is [`add_workbench`] (the one call from `main.rs`). It never
//! draws into the terminal grid.

mod panel;
pub mod value;

use bevy::ecs::component::Mutable;
use bevy::prelude::*;
use bevy::reflect::structs::Struct;
use bevy::reflect::{GetTypeRegistration, Reflect, TypePath};
use bevy_egui::EguiPrimaryContextPass;

use crate::chat::ChatState;
use crate::render;
use crate::settings::RebindState;
use crate::tui::fx::FxParams;
use crate::tui::grid::GridParams;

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

type Getter = fn(&World) -> Option<&dyn Reflect>;
type GetterMut = fn(&mut World) -> Option<&mut dyn Reflect>;

/// One exposed resource.
pub struct Entry {
    /// Source file the consts live in, as printed by the export.
    pub file: &'static str,
    /// Short type name, the panel heading.
    pub title: &'static str,
    pub fields: Vec<Field>,
    /// `T::default()`: what reset goes back to and the export compares with.
    pub default: Box<dyn Reflect>,
    get: Getter,
    get_mut: GetterMut,
}

impl Entry {
    fn new<T: Exposable>(file: &'static str, fields: &[Field]) -> Self {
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
        app.register_type::<T>();
        app.init_resource::<T>();
        let entry = Entry::new::<T>(file, fields);
        let mut bench = app
            .world_mut()
            .get_resource_or_insert_with(Workbench::default);
        let at = match bench.tabs.iter().position(|t| t.name == tab) {
            Some(at) => at,
            None => {
                bench.tabs.push(Tab {
                    name: tab,
                    entries: Vec::new(),
                });
                bench.tabs.len() - 1
            }
        };
        bench.tabs[at].entries.push(entry);
    }

    /// The changed fields of every exposed resource, one `file: CONST old ->
    /// new` per line; empty when nothing differs from the defaults.
    pub fn export(&self, world: &World) -> String {
        let mut lines = Vec::new();
        for tab in &self.tabs {
            for entry in &tab.entries {
                if let Some(now) = entry.current(world) {
                    lines.extend(value::export_entry(now.as_partial_reflect(), entry));
                }
            }
        }
        lines.join("\n")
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

    #[test]
    fn the_shipped_params_start_at_their_defaults() {
        let mut app = App::new();
        add_workbench(&mut app);
        let bench = app.world().resource::<Workbench>();
        assert_eq!(bench.tabs[0].entries.len(), 2);
        assert_eq!(bench.export(app.world()), "");
    }
}
