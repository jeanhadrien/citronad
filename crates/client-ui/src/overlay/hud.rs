//! Rubber, brake and speed gauges (bottom-center strip) and status badge
//! (top-left), rendered via `bevy_ui` + `bevy_flair`.
//!
//! Values come from the local predicted rider; the gauges show only while
//! Playing, menu closed, local rider alive. The brake gauge only in a room with
//! a brake (`docs/specs/gameplay/brake.md` BRK-14, BRK-24).
//!
//! The nodes are spawned once; each frame only their width, text, color and
//! visibility change.

use bevy::prelude::*;
use bevy_flair::prelude::ClassList;
use game::tutorial::{Phase, TutorialStatus};
use shared::{Arena, Drive, Life, Rider, SimParams, SpeedMult};

use crate::shell::{OverlayLayer, ink};
use crate::widgets::set_visible;
use client_core::play::{GameView, LocalRider, MenuState, PlayThresholds};
pub use client_core::play::{room_physics, rubber_fraction};
use client_core::settings::AudioSettings;
use client_core::theme::{Rgb, Theme};
use client_session::sim::NetSim;

/// The `SPD` number is re-read this often (about 4 Hz): a live value would
/// change every frame.
const SPEED_REFRESH_SECS: f64 = 0.25;

/// The HUD's numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct HudParams {
    #[reflect(@0.02..=2.0)]
    pub speed_refresh_secs: f64,
}

impl Default for HudParams {
    fn default() -> Self {
        HudParams {
            speed_refresh_secs: SPEED_REFRESH_SECS,
        }
    }
}

pub fn hud_visible(live: bool, menu_open: bool, alive: Option<bool>) -> bool {
    live && !menu_open && alive.is_some_and(|a| a)
}

pub fn rubber_percent(fraction: f32) -> u32 {
    (fraction * 100.0).round() as u32
}

/// A room whose brake strength is zero has no brake, hence no gauge.
pub fn has_brake(physics: &SimParams) -> bool {
    physics.brake_decel_per_sec != 0.0
}

/// The badge's text: whether the network is being simulated (loudly, so it is
/// never mistaken for real conditions) and whether the sound is muted. Empty
/// when there is nothing to say.
pub fn badge_text(sim: Option<&str>, muted: bool) -> String {
    let mut parts: Vec<&str> = sim.into_iter().collect();
    if muted {
        parts.push("MUTED");
    }
    parts.join("  ·  ")
}

#[derive(Component)]
struct HudRoot;

#[derive(Component)]
struct BadgeRoot;

#[derive(Component)]
struct BadgeText;

/// One part of the gauge strip the HUD updates.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The whole rubber gauge.
    Rubber,
    RubberFill,
    RubberText,
    /// The whole brake gauge, hidden in a room without a brake.
    Brake,
    BrakeFill,
    BrakeText,
    SpeedText,
}

fn rgb_color(c: Rgb) -> Color {
    Color::srgb_u8(c.0, c.1, c.2)
}

/// Spawn the badge and the gauge strip once, hidden, under the overlay layer.
fn spawn_hud(
    mut commands: Commands,
    layers: Query<Entity, With<OverlayLayer>>,
    existing: Query<(), Or<(With<HudRoot>, With<BadgeRoot>)>>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    if !existing.is_empty() {
        return;
    }
    commands.entity(layer).with_children(|root| {
        root.spawn((
            BadgeRoot,
            Node::default(),
            ClassList::new("hud-top-left"),
            Visibility::Hidden,
            Pickable::IGNORE,
        ))
        .with_children(|badge| {
            badge.spawn((BadgeText, Text::new(""), ClassList::new("text-warn bold")));
        });

        root.spawn((
            HudRoot,
            Node::default(),
            ClassList::new("hud-bottom-center"),
            Visibility::Hidden,
            Pickable::IGNORE,
        ))
        .with_children(|wrap| {
            wrap.spawn((Node::default(), ClassList::new("hud-strip")))
                .with_children(|strip| {
                    // `fill_class` sets the fill's color, or none for one the
                    // HUD colors itself (`BackgroundColor` is not inherited:
                    // `bevy_flair` leaves it alone without a rule).
                    let gauge = |strip: &mut ChildSpawnerCommands,
                                 fill: Part,
                                 text: Part,
                                 fill_class: &str| {
                        strip
                            .spawn((Node::default(), ClassList::new("gauge-track")))
                            .with_children(|track| {
                                track.spawn((
                                    fill,
                                    Node {
                                        height: Val::Percent(100.0),
                                        ..default()
                                    },
                                    BackgroundColor::default(),
                                    ClassList::new(fill_class),
                                ));
                            });
                        strip.spawn((text, Text::new("")));
                    };
                    strip
                        .spawn((Part::Rubber, Node::default(), ClassList::new("hud-group")))
                        .with_children(|rubber| {
                            rubber.spawn((Text::new("RUB"), ClassList::new("muted bold")));
                            gauge(rubber, Part::RubberFill, Part::RubberText, "gauge-bar");
                        });
                    strip
                        .spawn((Part::Brake, Node::default(), ClassList::new("hud-group")))
                        .with_children(|brake| {
                            brake.spawn((Text::new("BRK"), ClassList::new("muted bold")));
                            gauge(
                                brake,
                                Part::BrakeFill,
                                Part::BrakeText,
                                "gauge-bar gauge-fill",
                            );
                        });
                    strip.spawn((Text::new("SPD"), ClassList::new("muted bold")));
                    strip.spawn((
                        Part::SpeedText,
                        Text::new(""),
                        ClassList::new("text-accent bold"),
                    ));
                });
        });
    });
}

fn draw_status_badge(
    view: GameView,
    menu: Res<MenuState>,
    sim: Option<Res<NetSim>>,
    audio: Option<Res<AudioSettings>>,
    mut root: Query<&mut Visibility, With<BadgeRoot>>,
    mut text: Query<&mut Text, With<BadgeText>>,
) {
    let shown = view.live() && !menu.open;
    let label = sim.map(|sim| sim.label());
    let line = badge_text(label.as_deref(), audio.is_some_and(|a| a.muted));
    let visible = shown && !line.is_empty();
    for mut vis in &mut root {
        set_visible(&mut vis, visible);
    }
    if visible {
        for mut text in &mut text {
            if text.0 != line {
                text.0 = line.clone();
            }
        }
    }
}

fn draw_hud(
    mut commands: Commands,
    view: GameView,
    menu: Res<MenuState>,
    theme: Res<Theme>,
    params: Res<HudParams>,
    thresholds: Res<PlayThresholds>,
    arena: Query<&SimParams, With<Arena>>,
    players: Query<(&Drive, &SpeedMult, &Life), (With<Rider>, With<LocalRider>)>,
    time: Res<Time<Real>>,
    mut root: Query<&mut Visibility, (With<HudRoot>, Without<Part>)>,
    mut parts: Query<(
        Entity,
        &Part,
        &mut Node,
        Option<&mut Text>,
        Option<&mut BackgroundColor>,
    )>,
    mut readout: Local<(f64, f32)>,
    mut inked: Local<Option<Rgb>>,
) {
    let local = players.iter().next();
    let visible = hud_visible(view.live(), menu.open, local.map(|(.., life)| life.alive));
    for mut vis in &mut root {
        set_visible(&mut vis, visible);
    }
    let Some((drive, speed, _)) = local.filter(|_| visible) else {
        return;
    };
    let physics = room_physics(&arena);
    let rub_frac = rubber_fraction(drive.rubber, physics.base_rubber).clamp(0.0, 1.0);
    let rub_rgb = theme.rubber_color(
        rub_frac,
        thresholds.rubber_red_max,
        thresholds.rubber_amber_max,
    );
    let rub_color = rgb_color(rub_rgb);
    // The number's color goes through the style, and only when it changes.
    let reink = *inked != Some(rub_rgb);
    *inked = Some(rub_rgb);
    let brake = has_brake(&physics);
    let brake_level = drive.brake_tank.clamp(0.0, 1.0);
    let now = time.elapsed_secs_f64();
    if now - readout.0 >= params.speed_refresh_secs {
        *readout = (now, speed.0);
    }

    for (entity, part, mut node, text, background) in &mut parts {
        let (width, label) = match part {
            Part::Rubber => (None, None),
            Part::RubberFill => (Some(rub_frac), None),
            Part::RubberText => (None, Some(format!("{}%", rubber_percent(rub_frac)))),
            Part::Brake => {
                let display = if brake { Display::Flex } else { Display::None };
                if node.display != display {
                    node.display = display;
                }
                (None, None)
            }
            Part::BrakeFill => (Some(brake_level), None),
            Part::BrakeText => (None, Some(format!("{}%", rubber_percent(brake_level)))),
            Part::SpeedText => (None, Some(format!("{:.1}x", readout.1))),
        };
        if let Some(fraction) = width {
            let width = Val::Percent(fraction * 100.0);
            if node.width != width {
                node.width = width;
            }
        }
        if let (Some(label), Some(mut text)) = (label, text)
            && text.0 != label
        {
            text.0 = label;
        }
        // The rubber gauge and its number take the rubber band's color.
        if matches!(part, Part::RubberFill)
            && let Some(mut background) = background
        {
            background.set_if_neq(BackgroundColor(rub_color));
        }
        if matches!(part, Part::RubberText) && reink {
            commands.entity(entity).insert(ink(rub_rgb, 1.0));
        }
    }
}

/// Point at the rubber gauge while the tutorial freezes the ride to explain it.
fn point_at_rubber(
    tutorial: Option<Res<TutorialStatus>>,
    mut parts: Query<(&Part, &mut ClassList)>,
) {
    const POINTED: &str = "hud-pointed";
    let pointed = tutorial.is_some_and(|t| t.phase == Phase::Paused);
    for (part, mut classes) in &mut parts {
        if *part == Part::Rubber && pointed != classes.contains(POINTED) {
            if pointed {
                classes.add(POINTED);
            } else {
                classes.remove(POINTED);
            }
        }
    }
}

pub fn add_hud(app: &mut App) {
    app.init_resource::<HudParams>();
    app.init_resource::<PlayThresholds>();
    app.add_systems(
        Update,
        (spawn_hud, (draw_status_badge, draw_hud, point_at_rubber)).chain(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rubber_math_matches_old_meters() {
        assert_eq!(rubber_fraction(60.0, 120.0), 0.5);
        // A room with another cap scales by it.
        assert_eq!(rubber_fraction(60.0, 240.0), 0.25);
        assert_eq!(rubber_percent(0.5), 50);
        assert_eq!(rubber_percent(1.0), 100);
    }

    #[test]
    fn hud_shows_only_while_playing_with_live_rider() {
        assert!(hud_visible(true, false, Some(true)));
        assert!(!hud_visible(true, true, Some(true)));
        assert!(!hud_visible(true, false, Some(false)));
        assert!(!hud_visible(true, false, None));
        assert!(!hud_visible(false, false, Some(true)));
    }

    #[test]
    fn a_room_without_brake_strength_has_no_brake_gauge() {
        let mut physics = SimParams::DEFAULT;
        physics.brake_decel_per_sec = 0.0;
        assert!(!has_brake(&physics));
        physics.brake_decel_per_sec = 1.0;
        assert!(has_brake(&physics));
    }

    #[test]
    fn the_badge_says_simulated_network_and_mute() {
        assert_eq!(badge_text(None, false), "");
        assert_eq!(badge_text(None, true), "MUTED");
        assert_eq!(badge_text(Some("SIM 80ms"), true), "SIM 80ms  ·  MUTED");
    }
}
