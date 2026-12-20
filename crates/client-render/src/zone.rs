//! Arena zones (`docs/specs/gameplay/zones.md` ZONE-20..26) and the tutorial's
//! goal area, drawn the same way: solid unlit strips on the plane. A circle is
//! a ring of separated segments turning about its center, a rectangle its
//! boundary.

use bevy::prelude::*;
use shared::{
    Player, Profile, Standing, Zone, ZoneMeter, ZoneOwner, ZoneShape, ZoneState, ZoneStyle,
};
use std::f32::consts::TAU;

use super::wall;
use client_core::play::TutorialGoal;
use client_core::team::RiderColors;
use client_core::theme::{Rgb, Theme};

/// How far a zone rises above the plane, in world units.
pub const ZONE_HEIGHT: f32 = 3.0;
/// Width of a zone's strip, in world units.
pub const ZONE_THICKNESS: f32 = 5.0;
/// The part of each ring segment's slot left open (0 to 1).
pub const ZONE_GAP: f32 = 0.35;
/// How opaque a conquered zone is.
pub const COLLAPSED_ALPHA: f32 = 0.2;
/// Height and width of a conquered zone, as a fraction of an active one.
pub const COLLAPSED_SIZE: f32 = 0.35;
/// Longest arc one straight piece of a ring covers, in radians.
const ARC_STEP: f32 = TAU / 64.0;

/// The zones' numbers, as a resource so the workbench can edit them.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct ZoneLookParams {
    #[reflect(@0.5..=40.0)]
    pub zone_height: f32,
    #[reflect(@0.5..=40.0)]
    pub zone_thickness: f32,
    #[reflect(@0.0..=0.9)]
    pub zone_gap: f32,
    #[reflect(@0.0..=1.0)]
    pub collapsed_alpha: f32,
    #[reflect(@0.05..=1.0)]
    pub collapsed_size: f32,
}

impl Default for ZoneLookParams {
    fn default() -> Self {
        ZoneLookParams {
            zone_height: ZONE_HEIGHT,
            zone_thickness: ZONE_THICKNESS,
            zone_gap: ZONE_GAP,
            collapsed_alpha: COLLAPSED_ALPHA,
            collapsed_size: COLLAPSED_SIZE,
        }
    }
}

/// Register [`ZoneLookParams`] and the zone draw.
pub fn add_zones(app: &mut App) {
    app.init_resource::<ZoneLookParams>();
    app.init_resource::<TutorialGoal>();
    app.add_systems(Update, sync_zones.in_set(super::smooth::RenderSet::Draw));
}

/// Local-only entity drawing one zone; `None` draws the tutorial's goal.
#[derive(Component)]
struct ZoneVisual {
    zone: Option<Entity>,
    /// What the mesh was built for.
    built: Option<(ZoneShape, u8, bool)>,
    /// The ring's turn so far, in radians.
    angle: f32,
}

/// What one visual should show this frame.
struct Wanted {
    shape: ZoneShape,
    segments: u8,
    /// Radians per second.
    spin: f32,
    color: Color,
    collapsed: bool,
}

/// The ring's turn rate: faster as progress nears full (ZONE-25).
fn spin_rate(style: &ZoneStyle, progress: f32) -> f32 {
    style.spin + (style.full_spin - style.spin) * progress.clamp(0.0, 1.0)
}

/// The strips of a zone: a circle's about the origin (its entity is placed on
/// the center and turned), a rectangle's in world coordinates.
fn strips(shape: ZoneShape, segments: u8, gap: f32) -> Vec<Vec<Vec2>> {
    match shape {
        ZoneShape::Circle { radius, .. } => {
            if !(radius.is_finite() && radius > 0.0) {
                return Vec::new();
            }
            let count = segments.max(1);
            let slot = TAU / f32::from(count);
            let arc = slot * (1.0 - gap.clamp(0.0, 0.9));
            let pieces = (arc / ARC_STEP).ceil().max(1.0) as u32;
            (0..count)
                .map(|i| {
                    (0..=pieces)
                        .map(|p| {
                            let at = slot * f32::from(i) + arc * p as f32 / pieces as f32;
                            Vec2::from_angle(at) * radius
                        })
                        .collect()
                })
                .collect()
        }
        ZoneShape::Rect { a, b } => {
            let (min, max) = (a.min(b), a.max(b));
            let corners = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)];
            (0..4)
                .map(|i| vec![corners[i], corners[(i + 1) % 4]])
                .collect()
        }
    }
}

fn sync_zones(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    time: Res<Time>,
    theme: Res<Theme>,
    look: Res<ZoneLookParams>,
    colors: RiderColors,
    goal: Option<Res<TutorialGoal>>,
    zones: Query<(Entity, &Zone, &ZoneMeter, &ZoneStyle)>,
    players: Query<(&Profile, Option<&Standing>), With<Player>>,
    mut visuals: Query<(
        Entity,
        &mut ZoneVisual,
        &Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        &mut Transform,
    )>,
) {
    let mut wanted = bevy::platform::collections::HashMap::new();
    for (entity, zone, meter, style) in &zones {
        // Neutral, or an owner not replicated yet (ZONE-21, ZONE-22).
        let owner = match zone.owner {
            ZoneOwner::Neutral => None,
            ZoneOwner::Team(team) => colors.team(team),
            ZoneOwner::Rider(player) => players
                .get(player)
                .ok()
                .map(|(profile, standing)| colors.of(profile, standing)),
        };
        wanted.insert(
            Some(entity),
            Wanted {
                shape: zone.shape,
                segments: style.segments,
                spin: spin_rate(style, meter.progress),
                color: owner.map_or(theme.body.bevy(), |c| Rgb::from_u32(c).bevy()),
                collapsed: meter.state == ZoneState::Collapsed,
            },
        );
    }
    if let Some(area) = goal.as_ref().and_then(|g| g.0) {
        wanted.insert(
            None,
            Wanted {
                shape: ZoneShape::Rect {
                    a: area.min,
                    b: area.max,
                },
                segments: 0,
                spin: 0.0,
                color: theme.accent.bevy(),
                collapsed: false,
            },
        );
    }

    let draw = |visual: &mut ZoneVisual, want: &Wanted, mesh: &mut Mesh| {
        let key = (want.shape, want.segments, want.collapsed);
        if visual.built == Some(key) && !look.is_changed() {
            return;
        }
        visual.built = Some(key);
        let size = if want.collapsed {
            look.collapsed_size
        } else {
            1.0
        };
        let mut boxes = wall::Boxes::default();
        for strip in strips(want.shape, want.segments, look.zone_gap) {
            boxes.polyline(
                strip,
                0.0,
                look.zone_height * size,
                look.zone_thickness * size,
            );
        }
        boxes.write(mesh);
    };
    let material = |want: &Wanted| {
        let alpha = if want.collapsed {
            look.collapsed_alpha
        } else {
            1.0
        };
        StandardMaterial {
            base_color: want.color.with_alpha(alpha),
            alpha_mode: if alpha < 1.0 {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
            unlit: true,
            ..default()
        }
    };
    let placed = |want: &Wanted, angle: f32| match want.shape {
        ZoneShape::Circle { center, .. } => Transform {
            translation: center.extend(0.0),
            rotation: Quat::from_rotation_z(angle),
            ..default()
        },
        ZoneShape::Rect { .. } => Transform::IDENTITY,
    };

    for (entity, mut visual, mesh, handle, mut transform) in &mut visuals {
        let Some(want) = wanted.remove(&visual.zone) else {
            commands.entity(entity).despawn();
            continue;
        };
        visual.angle = (visual.angle + want.spin * time.delta_secs()).rem_euclid(TAU);
        if let Some(mut mesh) = meshes.get_mut(&mesh.0) {
            draw(&mut visual, &want, &mut mesh);
        }
        let next = material(&want);
        if materials
            .get(&handle.0)
            .is_some_and(|m| m.base_color != next.base_color)
            && let Some(mut current) = materials.get_mut(&handle.0)
        {
            *current = next;
        }
        transform.set_if_neq(placed(&want, visual.angle));
    }

    for (zone, want) in wanted {
        let mut visual = ZoneVisual {
            zone,
            built: None,
            angle: 0.0,
        };
        let mut mesh = wall::empty_mesh();
        draw(&mut visual, &want, &mut mesh);
        commands.spawn((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(materials.add(material(&want))),
            placed(&want, 0.0),
            visual,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_is_separated_segments_on_the_circle_and_spins_up_with_progress() {
        let ring = strips(
            ZoneShape::Circle {
                center: Vec2::new(50.0, 0.0),
                radius: 100.0,
            },
            6,
            ZONE_GAP,
        );
        assert_eq!(ring.len(), 6);
        for pair in ring.windows(2) {
            assert!(pair[0].last().unwrap().distance(pair[1][0]) > 1.0);
        }
        assert!(
            ring.iter()
                .flatten()
                .all(|p| (p.length() - 100.0).abs() < 0.01)
        );
        let style = ZoneStyle::default();
        assert!(spin_rate(&style, 0.5) > spin_rate(&style, 0.0));
        assert!(spin_rate(&style, 1.0) > spin_rate(&style, 0.5));
    }
}
