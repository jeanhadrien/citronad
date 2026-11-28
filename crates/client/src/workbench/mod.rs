//! The workbench: live tuning of the game's numbers.
//! Desktop only, behind the cargo feature `workbench`; the web build never
//! enables it.
//!
//! A params resource (an ordinary `Resource + Reflect + Default`, owned by the
//! module whose consts it holds) is put on the panel with
//! [`Workbench::expose`]: every field, named after the const in capitals that
//! is its default (`view_height` is `VIEW_HEIGHT`), with an optional slider
//! range `#[reflect(@lo..=hi)]` in `f64`. The panel (F10) edits it through
//! reflection, resets a field or a tab to `T::default()` (or
//! [`Workbench::set_default`]'s value), keeps a tab's values aside to compare
//! (A/B), filters the fields by name, exports what differs from the default,
//! and saves it: each tab writes into the file its defaults come from (a
//! client const's literal, `local.toml`, a roster, `sounds.toml`). Nothing is
//! clamped or checked: a slider range is only a hint.
//!
//! Tabs: the plain [`Workbench::expose`] uses [`CLIENT_TAB`]; the Match,
//! Session, Bots and Audio tabs (`*_tab`) expose into their own tab, with a
//! [`TabHead`] drawn above the entries (status, hints, buttons that act on the
//! world; it may hide the entries) and their own export and save
//! ([`Workbench::expose_custom`]).
//!
//! Registration is [`add_workbench`] (the one call from `main.rs`). It never
//! draws into the terminal grid.

mod audio_tab;
mod bots_tab;
mod match_tab;
mod panel;
mod session_tab;
mod source;
pub mod value;

use std::any::TypeId;
use std::borrow::Cow;
use std::ops::RangeInclusive;

use bevy::ecs::component::Mutable;
use bevy::prelude::*;
use bevy::reflect::structs::Struct;
use bevy::reflect::{GetTypeRegistration, PartialReflect, Reflect, TypePath, Typed};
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
#[derive(Clone, Debug)]
pub struct Field {
    pub field: &'static str,
    pub konst: Cow<'static, str>,
    pub range: Option<(f64, f64)>,
}

impl Field {
    pub const fn new(field: &'static str, konst: &'static str) -> Self {
        Field {
            field,
            konst: Cow::Borrowed(konst),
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
    Resource<Mutability = Mutable>
    + Reflect
    + Struct
    + Typed
    + Clone
    + Default
    + GetTypeRegistration
    + TypePath
{
}

impl<T> Exposable for T where
    T: Resource<Mutability = Mutable>
        + Reflect
        + Struct
        + Typed
        + Clone
        + Default
        + GetTypeRegistration
        + TypePath
{
}

/// A change to the world a tab head asks for; applied after the frame's draw.
pub type WorldAction = Box<dyn FnOnce(&mut World) + Send + Sync>;

/// A tab's header: drawn above its entries, given the filter (lower case,
/// may be empty). Returns whether the entries are drawn (editable) this frame.
pub type TabHead = fn(&mut egui::Ui, &World, &str, &mut Vec<WorldAction>) -> bool;

/// Prints one entry's block of the export against its default (empty:
/// nothing changed).
type Exporter = fn(&World, &dyn Reflect) -> String;

/// Writes one entry's changes into the file its defaults come from. `Ok`: all
/// written (the live values become the default), with the line to show (empty
/// when there was nothing to write); `Err`: what was not.
pub type Saver = fn(&mut World, &Entry) -> Result<String, String>;

type Getter = fn(&World) -> Option<&dyn Reflect>;
type GetterMut = fn(&mut World) -> Option<&mut dyn Reflect>;
type Cloner = fn(&World) -> Option<Box<dyn Reflect>>;

/// One exposed resource.
pub struct Entry {
    /// Source file of the resource (of its consts, for a client one), as the
    /// export prints it.
    pub file: Cow<'static, str>,
    /// Short type name, the panel heading.
    pub title: &'static str,
    pub fields: Vec<Field>,
    /// `T::default()` unless [`Workbench::set_default`] or a Save moved it:
    /// what reset goes back to and the export compares with.
    pub default: Box<dyn Reflect>,
    get: Getter,
    get_mut: GetterMut,
    clone: Cloner,
    /// Prints this entry's block of the export in place of the
    /// `file: CONST old -> new` lines.
    pub export: Option<Exporter>,
    pub save: Option<Saver>,
}

impl Entry {
    fn new<T: Exposable>(
        file: Cow<'static, str>,
        fields: Vec<Field>,
        export: Option<Exporter>,
        save: Option<Saver>,
    ) -> Self {
        Entry {
            file,
            title: T::type_path().rsplit("::").next().unwrap_or("?"),
            fields,
            default: Box::new(T::default()),
            get: |w| w.get_resource::<T>().map(|r| r as &dyn Reflect),
            get_mut: |w| {
                w.get_resource_mut::<T>()
                    .map(|r| r.into_inner() as &mut dyn Reflect)
            },
            clone: |w| {
                w.get_resource::<T>()
                    .map(|r| Box::new(r.clone()) as Box<dyn Reflect>)
            },
            export,
            save,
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

    /// A copy of the live resource.
    pub fn snapshot(&self, world: &World) -> Option<Box<dyn Reflect>> {
        (self.clone)(world)
    }
}

/// Values a tab kept aside for A/B: `(entry, field path, value)`.
pub type Stash = Vec<(usize, Vec<String>, Box<dyn PartialReflect>)>;

/// A named group of exposed resources.
pub struct Tab {
    pub name: &'static str,
    pub entries: Vec<Entry>,
    pub head: Option<TabHead>,
    /// The values kept aside ("Keep as A"); swapped with the live ones.
    pub stash: Option<Stash>,
    /// Whether the live values are B (the stash holds A).
    pub live_b: bool,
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
    /// The last Save's lines.
    pub saved: String,
    /// Shows only the fields whose name or const contains it (any case).
    pub filter: String,
}

impl Workbench {
    /// Put `T` on the [`CLIENT_TAB`]: its fields are consts of the client,
    /// saved into their literal.
    pub fn expose<T: Exposable>(app: &mut App) {
        let file = source::module_file(T::type_path());
        Self::register::<T>(
            app,
            CLIENT_TAB,
            file.into(),
            fields_of::<T>(),
            None,
            Some(save_consts),
        );
    }

    /// Put `T` on the tab `tab` (created on first use), with nothing to save.
    pub fn expose_in<T: Exposable>(
        app: &mut App,
        tab: &'static str,
        file: &'static str,
        fields: &[Field],
    ) {
        Self::register::<T>(app, tab, file.into(), fields.to_vec(), None, None);
    }

    /// Like [`Workbench::expose_in`], with `export` printing the entry's block
    /// of the export (an empty text means no change) and `save` writing it.
    /// A field name may be a dotted path into a nested struct.
    pub fn expose_custom<T: Exposable>(
        app: &mut App,
        tab: &'static str,
        file: &'static str,
        fields: &[Field],
        export: Exporter,
        save: Saver,
    ) {
        Self::register::<T>(
            app,
            tab,
            file.into(),
            fields.to_vec(),
            Some(export),
            Some(save),
        );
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
                    stash: None,
                    live_b: false,
                });
                bench.tabs.len() - 1
            }
        }
    }

    /// Register `T`'s type (`reflect_auto_register` is off on purpose) and
    /// put it on `tab`.
    fn register<T: Exposable>(
        app: &mut App,
        tab: &'static str,
        file: Cow<'static, str>,
        fields: Vec<Field>,
        export: Option<Exporter>,
        save: Option<Saver>,
    ) {
        app.register_type::<T>();
        app.init_resource::<T>();
        let entry = Entry::new::<T>(file, fields, export, save);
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
                    blocks.push(print(world, entry.default.as_ref()));
                } else if let Some(now) = entry.current(world) {
                    for c in value::changed(now.as_partial_reflect(), entry) {
                        let file = const_file(entry, &c.konst).unwrap_or(entry.file.to_string());
                        lines.push(format!("{file}: {} {} -> {}", c.konst, c.old, c.new));
                    }
                }
            }
        }
        let mut parts = vec![lines.join("\n")];
        parts.extend(blocks);
        parts.retain(|part| !part.is_empty());
        parts.join("\n\n")
    }
}

/// The fields of `T` as the Client tab shows them. A field attribute other
/// than an `f64` range is a mistake: it would be ignored, so it panics.
fn fields_of<T: Exposable>() -> Vec<Field> {
    // `Exposable` requires `Struct`, so the type info is a struct's.
    let Ok(info) = T::type_info().as_struct() else {
        return Vec::new();
    };
    info.iter()
        .map(|f| {
            for (id, _) in f.custom_attributes().iter() {
                assert!(
                    *id == TypeId::of::<RangeInclusive<f64>>(),
                    "{}.{}: a workbench range is `#[reflect(@lo..=hi)]` in f64 (20.0, not 20)",
                    T::short_type_path(),
                    f.name()
                );
            }
            Field {
                field: f.name(),
                konst: f.name().to_uppercase().into(),
                range: f
                    .get_attribute::<RangeInclusive<f64>>()
                    .map(|r| (*r.start(), *r.end())),
            }
        })
        .collect()
}

/// The file (under `client/src/`) that defines a client entry's const;
/// `None` for an entry that is not one (no Save) or a const not found.
fn const_file(entry: &Entry, konst: &str) -> Option<String> {
    entry.save?;
    let file = source::locate(&entry.file, konst).ok()?;
    let src = source::crates_dir().join("client/src");
    let rel = file.strip_prefix(src).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

/// The Client tab's Save: each changed field into its const's literal.
fn save_consts(world: &mut World, entry: &Entry) -> Result<String, String> {
    let Some(now) = entry.current(world) else {
        return Ok(String::new());
    };
    let mut edits = Vec::new();
    let mut notes = Vec::new();
    for c in value::changed(now.as_partial_reflect(), entry) {
        let Some(literal) = c.new.literal().filter(|_| c.top) else {
            notes.push(format!("{} = {}: not a const literal", c.konst, c.new));
            continue;
        };
        match source::locate(&entry.file, &c.konst) {
            Ok(file) => edits.push((file, c.konst, literal)),
            Err(e) => notes.push(e),
        }
    }
    if edits.is_empty() && notes.is_empty() {
        return Ok(String::new());
    }
    let (done, mut more) = source::write_consts(&edits);
    notes.append(&mut more);
    let line = source::summary(done, entry.title, &notes);
    if notes.is_empty() {
        Ok(line)
    } else {
        Err(line)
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
    app.add_systems(
        PreUpdate,
        toggle_workbench.after(bevy_egui::EguiPreUpdateSet::ProcessInput),
    );
    app.add_systems(
        EguiPrimaryContextPass,
        panel::workbench_ui.after(render::perf_overlay_ui),
    );
    Workbench::expose::<GridParams>(app);
    Workbench::expose::<FxParams>(app);
    Workbench::expose::<ChatParams>(app);
    Workbench::expose::<HudParams>(app);
    Workbench::expose::<CameraParams>(app);
    Workbench::expose::<ArenaLookParams>(app);
    Workbench::expose::<RiderLookParams>(app);
    Workbench::expose::<TrailParams>(app);
    Workbench::expose::<LightParams>(app);
    Workbench::expose::<SmoothParams>(app);
    Workbench::expose::<WorldFxParams>(app);
    Workbench::expose::<FogViewParams>(app);
    Workbench::expose::<PanelParams>(app);
    Workbench::expose::<MenuParams>(app);
    Workbench::expose::<RasterParams>(app);
    Workbench::expose::<PerfParams>(app);
    Workbench::expose::<DebugDrawParams>(app);
    Workbench::expose::<ClientNetParams>(app);
    match_tab::add_match_tab(app);
    bots_tab::add_bots_tab(app);
    session_tab::add_session_tab(app);
    audio_tab::add_audio_tab(app);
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
        #[reflect(@0.0..=1000.0)]
        probe_speed: f32,
        probe_count: usize,
        probe_inner: Inner,
        probe_name: String,
    }

    impl Default for Probe {
        fn default() -> Self {
            Probe {
                probe_speed: 360.0,
                probe_count: 3,
                probe_inner: Inner {
                    depth: 2,
                    on: false,
                },
                probe_name: "x".into(),
            }
        }
    }

    fn app() -> App {
        let mut app = App::new();
        Workbench::expose::<Probe>(&mut app);
        app
    }

    #[test]
    fn an_unchanged_resource_prints_nothing() {
        let app = app();
        let bench = app.world().resource::<Workbench>();
        assert_eq!(bench.export(app.world()), "");
    }

    #[test]
    fn the_fields_come_from_the_struct_with_their_const_and_range() {
        let app = app();
        let entry = &app.world().resource::<Workbench>().tabs[0].entries[0];
        let fields: Vec<(&str, &str)> = entry
            .fields
            .iter()
            .map(|f| (f.field, f.konst.as_ref()))
            .collect();
        assert_eq!(fields[0], ("probe_speed", "PROBE_SPEED"));
        assert_eq!(fields.len(), 4);
        assert_eq!(entry.fields[0].range, Some((0.0, 1000.0)));
        assert_eq!(entry.fields[1].range, None);
        assert_eq!(entry.file, "workbench/tests.rs");
    }

    #[derive(Resource, Reflect, Clone, Default)]
    struct IntRange {
        #[reflect(@0..=10)]
        n: u16,
    }

    #[test]
    #[should_panic(expected = "in f64")]
    fn an_integer_range_is_refused() {
        Workbench::expose::<IntRange>(&mut App::new());
    }

    #[test]
    fn a_changed_field_prints_old_and_new() {
        let mut app = app();
        {
            let mut probe = app.world_mut().resource_mut::<Probe>();
            probe.probe_speed = 400.5;
            probe.probe_inner.depth = 5;
            // Not an editable type: never exported.
            probe.probe_name = "changed".into();
        }
        let bench = app.world().resource::<Workbench>();
        assert_eq!(
            bench.export(app.world()),
            "workbench/tests.rs: PROBE_SPEED 360 -> 400.5\n\
             workbench/tests.rs: PROBE_INNER.depth 2 -> 5"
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
        let path = vec!["probe_inner".to_owned(), "depth".to_owned()];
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
        assert_eq!(world.resource::<Probe>().probe_inner.depth, 9);
        // Reset copies the default's value back.
        let old = value::resolve(entry_default.as_partial_reflect(), &path)
            .and_then(value::Scalar::read)
            .unwrap();
        let mut probe = world.resource_mut::<Probe>();
        let target = value::resolve_mut(probe.as_partial_reflect_mut(), &path).unwrap();
        assert!(old.write(target));
        assert_eq!(world.resource::<Probe>().probe_inner.depth, 2);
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
        // A const that lives in another file than its struct is named there.
        app.world_mut().resource_mut::<PanelParams>().kills_w = 9;
        {
            let mut draft = app.world_mut().resource_mut::<MatchDraft>();
            draft.physics.base_speed = 400.0;
            draft.turn_interval_secs = 0.05;
        }
        let text = app.world().resource::<Workbench>().export(app.world());
        let kills = crate::render::round::PanelParams::default().kills_w;
        assert_eq!(
            text,
            format!(
                "tui/grid.rs: MIN_COLS 80 -> 96\n\
                 render/scoreboard.rs: KILLS_W {kills} -> 9\n\n\
                 [physics]\n\
                 base_speed = 400.0 # BASE_SPEED in shared/src/constants.rs\n\n\
                 # add under [round]:\n\
                 turn_interval_secs = 0.05 # MIN_TURN_INTERVAL_SECS in shared/src/constants.rs"
            )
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

    #[test]
    fn every_client_const_is_found_in_the_source() {
        let mut app = App::new();
        add_workbench(&mut app);
        let bench = app.world().resource::<Workbench>();
        for entry in &bench.tabs[0].entries {
            for field in &entry.fields {
                assert!(
                    source::locate(&entry.file, &field.konst).is_ok(),
                    "{}.{}: no const {} (the const of a field is its name in capitals)",
                    entry.title,
                    field.field,
                    field.konst
                );
            }
        }
    }
}
