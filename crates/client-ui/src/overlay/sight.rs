//! What a player on foot sees over the first-person view
//! (`docs/specs/gameplay/soldier.md`): a crosshair at the centre and, where
//! the room has the raygun, its state at the bottom centre: ready, reloading
//! (with the time left) or empty. Values come from the local soldier's
//! replicated state; nothing is re-derived.
//!
//! The nodes are spawned once; each frame only their text, color, width and
//! visibility change.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use shared::{Arena, SimParams, SoldierState, TickRate};

use crate::shell::{OverlayLayer, ink};
use crate::widgets::set_visible;
use client_core::play::{FirstPerson, GameView, MenuState, room_physics};
use client_core::theme::{Rgb, Theme};

/// What the raygun can do now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Raygun {
    Ready,
    /// Seconds left before it may fire again (GUN-9).
    Reloading(f32),
    /// No ammo left for this life on foot (GUN-6).
    Empty,
}

impl Raygun {
    /// The raygun of a soldier in `state`, its reload counted at `hz`.
    pub fn of(state: &SoldierState, hz: f64) -> Self {
        if state.ammo == 0 {
            Self::Empty
        } else if state.reload > 0 {
            Self::Reloading((f64::from(state.reload) / hz.max(1.0)) as f32)
        } else {
            Self::Ready
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Ready => "READY".to_owned(),
            Self::Reloading(secs) => format!("RELOAD {secs:.1}s"),
            Self::Empty => "EMPTY".to_owned(),
        }
    }

    /// How full the reload gauge is: whole when ready, filling while it
    /// reloads over `duration_secs`, empty when out.
    pub fn charge(self, duration_secs: f32) -> f32 {
        match self {
            Self::Ready => 1.0,
            Self::Reloading(left) if duration_secs > 0.0 => {
                (1.0 - left / duration_secs).clamp(0.0, 1.0)
            }
            Self::Reloading(_) | Self::Empty => 0.0,
        }
    }

    fn color(self, theme: &Theme) -> Rgb {
        match self {
            Self::Ready => theme.accent,
            Self::Reloading(_) => theme.warn,
            Self::Empty => theme.danger,
        }
    }
}

#[derive(Component)]
struct CrosshairRoot;

#[derive(Component)]
struct RaygunRoot;

#[derive(Component)]
struct RaygunFill;

#[derive(Component)]
struct RaygunText;

/// Spawn the crosshair and the raygun strip once, hidden.
fn spawn_sight(
    mut commands: Commands,
    layers: Query<Entity, With<OverlayLayer>>,
    existing: Query<(), Or<(With<CrosshairRoot>, With<RaygunRoot>)>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    if !existing.is_empty() {
        return;
    }
    commands.entity(layer).with_children(|root| {
        root.spawn((
            CrosshairRoot,
            Node::default(),
            ClassList::new("sight-center"),
            Visibility::Hidden,
            Pickable::IGNORE,
        ))
        .with_children(|center| {
            center
                .spawn((Node::default(), ClassList::new("crosshair")))
                .with_children(|cross| {
                    for tick in ["cross-n", "cross-s", "cross-w", "cross-e", "cross-dot"] {
                        cross.spawn((
                            Node::default(),
                            ClassList::new(&format!("cross-tick {tick}")),
                        ));
                    }
                });
        });

        root.spawn((
            RaygunRoot,
            Node::default(),
            ClassList::new("hud-bottom-center"),
            Visibility::Hidden,
            Pickable::IGNORE,
        ))
        .with_children(|wrap| {
            wrap.spawn((Node::default(), ClassList::new("hud-strip")))
                .with_children(|strip| {
                    strip.spawn((Text::new("RAY"), ClassList::new("muted bold")));
                    strip
                        .spawn((Node::default(), ClassList::new("gauge-track")))
                        .with_children(|track| {
                            track.spawn((
                                RaygunFill,
                                Node {
                                    height: Val::Percent(100.0),
                                    ..default()
                                },
                                BackgroundColor::default(),
                                ClassList::new("gauge-bar"),
                            ));
                        });
                    strip.spawn((RaygunText, Text::new(""), ClassList::new("bold")));
                });
        });
    });
}

/// Show the crosshair while the local soldier lives, and the raygun's state
/// where the room has one (GUN-2: none, crosshair only).
#[allow(clippy::too_many_arguments)]
fn draw_sight(
    mut commands: Commands,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    first_person: Option<Res<FirstPerson>>,
    rate: Option<Res<TickRate>>,
    arena: Query<&SimParams, With<Arena>>,
    soldiers: Query<&SoldierState>,
    mut crosshair: Query<&mut Visibility, (With<CrosshairRoot>, Without<RaygunRoot>)>,
    mut raygun_root: Query<&mut Visibility, (With<RaygunRoot>, Without<CrosshairRoot>)>,
    mut fill: Query<(&mut Node, &mut BackgroundColor), With<RaygunFill>>,
    mut text: Query<(Entity, &mut Text), With<RaygunText>>,
    mut inked: Local<Option<Rgb>>,
) {
    let state = first_person
        .and_then(|view| view.soldier)
        .and_then(|soldier| soldiers.get(soldier).ok());
    let shown = view.live() && !menu.open && state.is_some();
    for mut vis in &mut crosshair {
        set_visible(&mut vis, shown);
    }
    let physics = room_physics(&arena);
    let armed = shown && physics.raygun;
    for mut vis in &mut raygun_root {
        set_visible(&mut vis, armed);
    }
    let Some(state) = state.filter(|_| armed) else {
        return;
    };
    let hz = rate.map_or(shared::TICK_HZ, |rate| rate.hz());
    let raygun = Raygun::of(state, hz);
    let color = raygun.color(&theme);
    for (mut node, mut background) in &mut fill {
        let width = Val::Percent(raygun.charge(physics.reload_duration_secs) * 100.0);
        if node.width != width {
            node.width = width;
        }
        background.set_if_neq(BackgroundColor(Color::srgb_u8(color.0, color.1, color.2)));
    }
    let label = raygun.label();
    for (entity, mut text) in &mut text {
        if text.0 != label {
            text.0 = label.clone();
        }
        if *inked != Some(color) {
            commands.entity(entity).insert(ink(color, 1.0));
        }
    }
    *inked = Some(color);
}

pub fn add_sight(app: &mut App) {
    app.add_systems(Update, (spawn_sight, draw_sight).chain());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_raygun_reads_ready_reloading_and_empty() {
        let ready = SoldierState::armed(1);
        assert_eq!(Raygun::of(&ready, 120.0), Raygun::Ready);
        let reloading = SoldierState {
            reload: 60,
            ..ready
        };
        assert_eq!(Raygun::of(&reloading, 120.0), Raygun::Reloading(0.5));
        assert_eq!(Raygun::Reloading(0.5).label(), "RELOAD 0.5s");
        assert_eq!(Raygun::of(&SoldierState::armed(0), 120.0), Raygun::Empty);
    }

    #[test]
    fn the_gauge_fills_as_the_reload_runs_out() {
        assert_eq!(Raygun::Ready.charge(5.0), 1.0);
        assert_eq!(Raygun::Reloading(5.0).charge(5.0), 0.0);
        assert!((Raygun::Reloading(1.0).charge(4.0) - 0.75).abs() < 1e-6);
        assert_eq!(Raygun::Empty.charge(5.0), 0.0);
        assert_eq!(Raygun::Reloading(1.0).charge(0.0), 0.0);
    }
}
