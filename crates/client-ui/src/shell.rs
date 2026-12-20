//! `bevy_ui` + `bevy_flair` shell foundation: UI camera, fonts, stylesheet,
//! root theme class syncing (`Grid '82` / `Arcade`), and `UiScale` syncing.

use bevy::prelude::*;
use bevy_flair::prelude::*;
use client_core::theme::{Rgb, Theme, ThemeId};
use client_core::ui::{InterfaceScale, UiCamera};

/// A text color set from code (a rider's, a team's, a fading line's).
/// `bevy_flair` owns `TextColor`: it is an inherited CSS property, so a
/// `TextColor` inserted by hand is overwritten by the parent's color once the
/// styles are computed. An inline style takes part in the cascade instead.
pub fn ink(color: Rgb, alpha: f32) -> InlineStyle {
    let Rgb(r, g, b) = color;
    InlineStyle::new(&format!(
        "color: rgba({r}, {g}, {b}, {:.3})",
        alpha.clamp(0.0, 1.0)
    ))
}

/// Loaded UI font handles (`JetBrains Mono` + `Lucide` icon font).
#[derive(Resource, Clone)]
pub struct UiFonts {
    pub mono: Handle<Font>,
    pub mono_bold: Handle<Font>,
    pub icons: Handle<Font>,
}

/// Root entity that carries the `bevy_flair` stylesheet and active theme class
/// (`.theme-grid82` or `.theme-arcade`). All UI layers mount as children of
/// this root so CSS custom properties cascade cleanly.
#[derive(Component)]
pub struct UiRoot;

/// Container inside [`UiRoot`] for in-game overlays (HUD, chat, scoreboard,
/// round, death, tutorial, name tags).
#[derive(Component)]
pub struct OverlayLayer;

/// Container inside [`UiRoot`] for the Arena Command menu (renders above
/// overlays).
#[derive(Component)]
pub struct MenuLayer;

/// Paint order of [`NoticeLayer`]: above every `GlobalZIndex` the menu uses.
pub(crate) const NOTICE_Z: i32 = 100;

/// Container inside [`UiRoot`] for global alert modals and corner toasts
/// (renders above both overlays and the menu).
#[derive(Component)]
pub struct NoticeLayer;

/// Install the `bevy_ui` + `bevy_flair` shell plugin, camera, and root layers.
pub fn add_ui_shell(app: &mut App) {
    app.add_plugins(FlairPlugin);
    app.init_resource::<InterfaceScale>();
    app.add_systems(Startup, setup_ui_shell);
    app.add_systems(
        Update,
        (attach_default_ui_camera, sync_theme_class, sync_ui_scale),
    );
}

fn setup_ui_shell(mut commands: Commands, assets: Res<AssetServer>, theme: Res<Theme>) {
    let mono: Handle<Font> = assets.load("fonts/JetBrainsMono-Regular.ttf");
    let mono_bold: Handle<Font> = assets.load("fonts/JetBrainsMono-Bold.ttf");
    let icons: Handle<Font> = assets.load("fonts/lucide.ttf");
    let stylesheet: Handle<StyleSheet> = assets.load("ui/app.css");

    commands.insert_resource(UiFonts {
        mono,
        mono_bold,
        icons,
    });

    let theme_class = theme_class_name(theme.id);
    commands
        .spawn((
            UiRoot,
            Node::default(),
            Styled::new(stylesheet),
            ClassList::new(&format!("ui-root {theme_class}")),
            Pickable::IGNORE,
        ))
        .with_children(|root| {
            root.spawn((
                OverlayLayer,
                Node::default(),
                ClassList::new("layer-full"),
                Pickable::IGNORE,
            ));
            root.spawn((
                MenuLayer,
                Node::default(),
                ClassList::new("layer-full"),
                Pickable::IGNORE,
            ));
            root.spawn((
                NoticeLayer,
                Node::default(),
                ClassList::new("layer-full"),
                Pickable::IGNORE,
                // Above anything the menu lifts out of its layer (the HOST
                // tab's open list).
                GlobalZIndex(NOTICE_Z),
            ));
        });
}

/// Render `bevy_ui` directly on the main 3D world camera (`order: 0`, so UI
/// sits above the 3D arena and below `LookPreview` at order 2 and `egui` at
/// order 3) without spawning an extra `Camera2d`.
fn attach_default_ui_camera(
    mut commands: Commands,
    world_cam: Query<
        Entity,
        (
            With<Camera3d>,
            Without<UiCamera>,
            Without<IsDefaultUiCamera>,
        ),
    >,
) {
    for entity in &world_cam {
        commands.entity(entity).insert(IsDefaultUiCamera);
    }
}

fn theme_class_name(id: ThemeId) -> &'static str {
    match id {
        ThemeId::Grid82 => "theme-grid82",
        ThemeId::Arcade => "theme-arcade",
    }
}

fn sync_theme_class(theme: Res<Theme>, mut roots: Query<&mut ClassList, With<UiRoot>>) {
    if !theme.is_changed() {
        return;
    }
    let want = theme_class_name(theme.id);
    for mut classes in &mut roots {
        classes.remove("theme-grid82");
        classes.remove("theme-arcade");
        classes.add(want);
    }
}

fn sync_ui_scale(scale: Res<InterfaceScale>, mut ui_scale: ResMut<UiScale>) {
    if !scale.is_changed() {
        return;
    }
    ui_scale.0 = scale.factor();
}
