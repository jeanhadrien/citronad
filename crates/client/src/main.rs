//! Citronad — client entry point.
//!
//! Connects to a lightyear server via UDP / raw connection, sends keyboard
//! inputs, predicts the local lightcycle, and renders the arena + players.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bevy::asset::AssetMetaCheck;
use bevy::camera::ClearColorConfig;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::schedule::{Schedules, SingleThreadedExecutor};
use bevy::log::{BoxedLayer, LogPlugin};
use bevy::prelude::*;
#[cfg(not(target_os = "macos"))]
use bevy::render::RenderApp;
use bevy::window::WindowCloseRequested;
use bevy_egui::{
    EguiGlobalSettings, EguiPlugin, EguiPreUpdateSet, EguiPrimaryContextPass, PrimaryEguiContext,
};
use citronad_client::{
    account, add_input_and_prediction, add_network, audio, browser, chat, config, connection,
    input, layout, lobby_replays, local_scan, menu, render, settings, sim, stats, telemetry,
    tutorial, ui, ui_core,
};

/// Rust and the WASI libc that Luau links must share one allocator, or they
/// hand out the same linear memory twice.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod allocator {
    use std::alloc::{GlobalAlloc, Layout};
    use std::ffi::c_void;

    struct LibcAllocator;

    unsafe extern "C" {
        fn posix_memalign(ptr: *mut *mut c_void, align: usize, size: usize) -> i32;
        fn free(ptr: *mut c_void);
        fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
    }

    /// What libc `realloc` keeps: a larger alignment moves by hand.
    const REALLOC_ALIGN: usize = 8;

    // SAFETY: `posix_memalign` returns memory of the asked size and alignment,
    // and `free` releases exactly those pointers.
    unsafe impl GlobalAlloc for LibcAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let mut ptr = std::ptr::null_mut();
            let align = layout.align().max(size_of::<usize>());
            if unsafe { posix_memalign(&mut ptr, align, layout.size()) } != 0 {
                return std::ptr::null_mut();
            }
            ptr.cast()
        }

        unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
            unsafe { free(ptr.cast()) };
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            if layout.align() <= REALLOC_ALIGN {
                return unsafe { realloc(ptr.cast(), new_size).cast() };
            }
            // SAFETY: the caller gives a `new_size` valid for this alignment.
            let next = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
            let moved = unsafe { self.alloc(next) };
            if !moved.is_null() {
                unsafe {
                    std::ptr::copy_nonoverlapping(ptr, moved, layout.size().min(new_size));
                    self.dealloc(ptr, layout);
                }
            }
            moved
        }
    }

    #[global_allocator]
    static ALLOCATOR: LibcAllocator = LibcAllocator;
}

/// The telemetry log layer, waiting for `LogPlugin` to pick it up.
#[derive(Resource)]
struct PendingLogLayer(BoxedLayer);

fn take_log_layer(app: &mut App) -> Option<BoxedLayer> {
    Some(app.world_mut().remove_resource::<PendingLogLayer>()?.0)
}

fn main() {
    let mut app = App::new();

    // Telemetry before logging: its layer joins the subscriber `LogPlugin`
    // installs. Off, nothing is installed at all.
    let export = telemetry::start();
    if let Some(layer) = export.log_layer() {
        app.insert_resource(PendingLogLayer(layer));
    }

    // Benchmark mode (`crates/perf`'s `client-frame`): no vsync, a set size.
    #[cfg(not(target_family = "wasm"))]
    let bench = citronad_client::bench::Bench::from_env();
    let window = primary_window();
    #[cfg(not(target_family = "wasm"))]
    let window = match &bench {
        Some(bench) => bench.window(window),
        None => window,
    };

    // Closing the window goes through the same clean quit as the menu button,
    // so the server gets the leave before the process exits.
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(window),
                close_when_requested: false,
                ..default()
            })
            .set(LogPlugin {
                custom_layer: take_log_layer,
                ..default()
            })
            // No `.meta` files: in the browser each would be a 404 fetch.
            .set(AssetPlugin {
                #[cfg(not(target_family = "wasm"))]
                file_path: citronad_client::platform::asset_file_path(),
                meta_check: AssetMetaCheck::Never,
                ..default()
            }),
    );
    // After `LogPlugin`, so the outcome is logged.
    #[cfg(not(target_family = "wasm"))]
    citronad_client::priority::raise();
    #[cfg(not(target_family = "wasm"))]
    app.add_systems(Startup, citronad_client::display::set_window_icon);
    // Only the browser build can fail at run time what it linked.
    #[cfg(target_family = "wasm")]
    match script::smoke_test().and_then(|out| script::load_mode("tutorial", None).map(|_| out)) {
        Ok(out) => info!("luau smoke test: {out}"),
        Err(error) => warn!(%error, "luau smoke test failed"),
    }
    // The first camera would otherwise get egui, under the grid.
    // Absorb: a click or key egui takes (workbench, debug panel) must not also
    // reach the menu and the turns. Input systems run after
    // `EguiPreUpdateSet::ProcessInput` for it to apply.
    app.insert_resource(EguiGlobalSettings {
        auto_create_primary_context: false,
        enable_absorb_bevy_input_system: true,
        ..default()
    });
    app.add_plugins(EguiPlugin::default());
    app.add_systems(Startup, spawn_egui_camera);
    add_network(&mut app);

    // Saved preferences (name, key bindings, manager URL); never fatal.
    let (mut preferences, saved) = config::Preferences::load();
    let (name, name_rolled) = saved.name();
    app.insert_resource(name);
    app.insert_resource(saved.bindings());
    app.insert_resource(saved.theme());
    app.insert_resource(saved.aim());
    app.insert_resource(saved.display());
    app.insert_resource(saved.camera());
    app.insert_resource(saved.interface_scale());
    app.insert_resource(saved.overlay());
    app.insert_resource(saved.audio());
    app.insert_resource(saved.session());
    let (look, look_rolled) = saved.look();
    if name_rolled || look_rolled {
        // First launch (or an unreadable part): keep the roll across launches.
        preferences.mark_dirty();
    }
    app.insert_resource(look);
    app.insert_resource(browser::ManagerConfig::from_env_and_saved(
        saved.manager_url.clone(),
    ));
    // After `DefaultPlugins` (the panic hook chains to Bevy's) and the name
    // and lobby (the scrub removes both from log text).
    telemetry::add_telemetry(&mut app, export.clone(), saved.telemetry());
    app.insert_resource(account::Accounts(saved.accounts.clone()));
    app.insert_resource(preferences);
    app.add_systems(Last, config::persist_preferences);
    app.add_systems(
        PreUpdate,
        (
            layout::learn,
            layout::name_keys.run_if(resource_changed::<settings::KeyBindings>),
        ),
    );

    // Opt-in dev helpers: simulated network conditions and auto-join.
    if let Some(net_sim) = sim::NetSim::from_env() {
        net_sim.install(&mut app);
    }
    if let Some(auto) = connection::AutoConnect::from_env() {
        app.insert_resource(auto);
    }
    // Opt-in dev helper: open a replay file at start (`CITRONAD_OPEN_REPLAY`).
    #[cfg(not(target_family = "wasm"))]
    app.add_systems(Startup, open_replay_from_env);
    // A quit requested this frame must be seen before auto-connect can start a
    // new session.
    app.add_systems(Update, connection::auto_connect);
    app.add_systems(
        Update,
        request_quit_on_window_close.before(connection::auto_connect),
    );
    app.add_systems(
        Update,
        connection::quit_when_ready.after(connection::finish_disconnect),
    );

    app.init_resource::<connection::Session>();
    app.init_resource::<menu::MenuState>();
    app.init_resource::<browser::BrowserState>();
    app.init_resource::<local_scan::LocalServers>();
    app.init_resource::<local_scan::ScanParams>();
    #[cfg(not(target_family = "wasm"))]
    citronad_client::host::add_host(&mut app);
    tutorial::add_tutorial(&mut app);
    app.init_resource::<account::RankedJoin>();
    app.init_resource::<account::Standing>();
    app.init_resource::<account::AccountParams>();
    app.init_resource::<lobby_replays::ReplayDownloads>();
    app.add_systems(Startup, account::initial_standing);
    app.add_systems(
        PreUpdate,
        (
            account::poll_ranked_join,
            account::poll_standing,
            lobby_replays::poll_replay_downloads,
        ),
    );
    app.add_systems(PreUpdate, local_scan::scan_local_servers);
    app.add_systems(Startup, browser::initial_refresh);
    app.add_systems(PreUpdate, browser::poll_browser_fetch);
    app.init_resource::<settings::RebindState>();
    connection::add_lifecycle_systems(&mut app);
    app.add_systems(
        PreUpdate,
        (
            menu::menu_controls,
            // After the menu so Escape cancels an open chat box first.
            chat::chat_controls,
        )
            .chain()
            .after(connection::monitor_connection)
            .after(EguiPreUpdateSet::ProcessInput)
            .before(input::buffer_keyboard_input),
    );
    // Frame and network figures (FPS from Bevy's frame-time diagnostic) and
    // the F3 overlay that shows them.
    stats::add_stats(&mut app);
    ui::add_perf(&mut app);
    app.configure_sets(
        PreUpdate,
        input::ClientInputSet.after(EguiPreUpdateSet::ProcessInput),
    );
    // Before the rebind capture, like the overlay key below.
    app.configure_sets(
        PreUpdate,
        audio::MuteKeySet
            .after(EguiPreUpdateSet::ProcessInput)
            .before(input::buffer_keyboard_input),
    );
    app.add_systems(
        PreUpdate,
        // Before the rebind capture: the key pressed while capturing is bound,
        // and must not also cycle once the capture has closed.
        ui::cycle_overlay
            .after(EguiPreUpdateSet::ProcessInput)
            .before(input::buffer_keyboard_input),
    );
    // Native `bevy_ui` + `bevy_flair` shell (on the world camera, order 0)
    // draws the Arena Command menu, HUD, round bar, tutorial panel,
    // scoreboard, death panel, chat and projected rider name tags; only the
    // debug panel, F3 overlay and workbench use egui (camera order 3).
    ui::add_ui_shell(&mut app);
    app.insert_resource(ui::HostRoomsDir(config::host_rooms_dir()));
    ui::add_hud(&mut app);
    ui::add_round(&mut app);
    ui::add_scoreboard(&mut app);
    ui::add_death(&mut app);
    ui::add_sight(&mut app);
    ui::add_name_tags(&mut app);
    ui::add_replay_hud(&mut app);
    chat::add_chat(&mut app);
    menu::add_menu(&mut app);
    ui::add_notices(&mut app);
    render::add_look_preview(&mut app);
    app.add_systems(
        EguiPrimaryContextPass,
        (ui::netdebug_ui, ui::debug_panel_ui, ui::perf_overlay_ui).chain(),
    );
    #[cfg(feature = "workbench")]
    {
        citronad_client::add_client_workbench(&mut app);
        app.configure_sets(
            EguiPrimaryContextPass,
            citronad_client::workbench::WorkbenchUiSet.after(ui::perf_overlay_ui),
        );
    }

    // Input: buffer key presses every frame, consume per fixed tick.
    if let Some(dir) = config::replay_dir() {
        app.insert_resource(client_core::replays::ReplayStore::new(dir));
    }
    add_input_and_prediction(&mut app);
    // A local game (tutorial, practice): `game` in this world, off until started.
    citronad_client::local::add_local(&mut app);

    app.insert_resource(render::DebugOverlay::from_env());
    render::camera::add_camera(&mut app);
    render::add_spectate(&mut app);
    render::arena::add_arena(&mut app);
    app.add_systems(Update, render::apply_world_theme);
    render::player::add_rider_look(&mut app);
    render::debug::add_debug_draw(&mut app);
    render::add_smoothing(&mut app);
    render::add_soldiers(&mut app);
    render::add_ghosts(&mut app);
    render::add_fx(&mut app);
    // The mouse is the soldier's while it is engaged: in `Update`, after the
    // `PreUpdate` input that decides it, before the window applies the cursor.
    app.add_systems(Update, citronad_client::cursor::capture_cursor);
    render::add_fog(&mut app);
    render::trail::add_trail(&mut app);
    render::light::add_light(&mut app);
    app.add_systems(
        Update,
        (
            render::draw_bot_debug,
            // A trail's head bends into its body as placed this frame.
            render::sync_trails.after(render::sync_riders),
            render::sync_riders,
            render::follow_player,
            // The tags follow this frame's camera and drawn heads.
            ui::nametags::sync_name_tags.after(render::follow_player),
        )
            .in_set(render::RenderSet::Draw),
    );
    audio::add_audio(&mut app);
    app.configure_sets(Update, audio::AudioSet::Cues.after(render::RenderSet::Draw));

    // The benchmark keeps its own window: uncapped and without vsync whatever
    // the player saved.
    #[cfg(not(target_family = "wasm"))]
    {
        citronad_client::display::add_framepace(&mut app);
        match bench {
            Some(bench) => citronad_client::bench::add(&mut app, bench),
            None => citronad_client::display::add_display(&mut app),
        }
    }

    // Run every schedule single-threaded on both Main and RenderApp: the
    // client has hundreds of microsecond-scale systems where cross-thread
    // wake latency outweighs parallelism, while pipelined rendering still
    // runs Main and RenderApp concurrently on two threads.
    use_single_threaded_schedules(&mut app);

    app.run();

    // Native: the window closed and the session is torn down; send the last
    // figures. (A browser never gets here: it flushes on page hide.)
    if cfg!(not(target_family = "wasm")) {
        export.flush_final();
    }
}

/// The browser build draws into the page's `#bevy` canvas, sized to its parent,
/// and swallows arrow/space defaults (page scroll) so they reach the game.
fn primary_window() -> Window {
    #[cfg(target_family = "wasm")]
    {
        Window {
            canvas: Some("#bevy".into()),
            fit_canvas_to_parent: true,
            prevent_default_event_handling: true,
            ..default()
        }
    }
    #[cfg(not(target_family = "wasm"))]
    {
        citronad_client::display::primary_window()
    }
}

/// Order-3 egui camera above the UI so the debug panel, F3 overlay and
/// workbench stay on top. `Msaa::Off` gives it a separate `main_texture_a`
/// from the `Msaa::Sample4` world camera (so `Core2d` never resolves over
/// `bevy_ui`), and `ClearColorConfig::Custom(Color::NONE)` clears that
/// `Msaa::Off` texture to transparent each frame before `egui_pass` draws and
/// `upscaling` alpha-blends onto the swapchain.
fn spawn_egui_camera(mut commands: Commands) {
    commands.spawn((
        ui_core::UiCamera,
        Camera2d,
        Msaa::Off,
        Camera {
            order: 3,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        RenderLayers::none(),
        PrimaryEguiContext,
    ));
}

/// Switch every registered schedule in `app` and (off macOS) its `RenderApp` to
/// [`SingleThreadedExecutor`].
///
/// On macOS, `RenderApp` keeps Bevy's multi-threaded executor so `create_surfaces`
/// (`NonSendMarker`) is dispatched to the main thread (`raw-window-metal` panics
/// if `NSView` is touched on the pipelined render thread).
fn use_single_threaded_schedules(app: &mut App) {
    for (_, schedule) in app.world_mut().resource_mut::<Schedules>().iter_mut() {
        schedule.set_executor(SingleThreadedExecutor::new());
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        for (_, schedule) in render_app
            .world_mut()
            .resource_mut::<Schedules>()
            .iter_mut()
        {
            schedule.set_executor(SingleThreadedExecutor::new());
        }
    }
}

/// `CITRONAD_OPEN_REPLAY=<file>`: show that replay once the app is up.
#[cfg(not(target_family = "wasm"))]
fn open_replay_from_env(mut commands: Commands) {
    let Some(path) = std::env::var_os("CITRONAD_OPEN_REPLAY") else {
        return;
    };
    commands.queue(move |world: &mut World| {
        match client_session::replay_file::ReplayFile::read(path.as_ref())
            .map_err(|e| e.to_string())
            .and_then(|file| file.open(world))
        {
            Ok(warnings) => {
                for message in warnings {
                    warn!("{message}");
                }
            }
            Err(error) => warn!(%error, "CITRONAD_OPEN_REPLAY not opened"),
        }
    });
}

/// Window close button: leave the server cleanly, then exit.
fn request_quit_on_window_close(
    mut closes: MessageReader<WindowCloseRequested>,
    mut session: ResMut<connection::Session>,
    time: Res<Time<Real>>,
) {
    if closes.read().count() > 0 {
        session.request_quit(time.elapsed_secs_f64());
    }
}
