//! Render-only particles and one-shot effects, drawn as gizmos.
//!
//! Nothing here touches the simulation: effects are triggered by watching what
//! riders look like (alive or not, sliding) and are never replicated.
//!
//! * **Derez**: a rider dies, its color bursts into streaks and a ring.
//! * **Rezz**: a rider appears, a ring collapses onto it.
//! * **Sparks**: a rider grinding anything (`Grinding`: a side sensor within
//!   reach of a wall or a trail, its own included) sheds sparks.
//!
//! Effects can be switched off ([`FxSettings`]); the theme scales how many
//! particles each effect makes.

use bevy::color::Mix;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use shared::{Grinding, Life, Player, Pose, Profile, SpeedMult};

use super::player::RiderLookParams;
use super::smooth::{RenderSet, Rendered};
use crate::theme::Theme;

/// Hard cap so a pile-up of deaths can never flood the frame.
const MAX_PARTICLES: usize = 600;
/// Longest frame step effects advance by (a hidden tab resumes with a huge one).
const MAX_STEP_SECS: f32 = 0.1;
/// Fraction of velocity kept per second.
const DRAG_PER_SEC: f32 = 0.05;

/// Sparks per second while grinding at base speed; scales with the speed
/// multiplier, so a boosted rider throws more.
const SPARKS_PER_SEC: f32 = 30.0;

/// Streaks in a derez burst, before the theme's scale.
const DEREZ_STREAKS: f32 = 22.0;
/// A rider first seen with less trail than this has just spawned (as opposed
/// to one already racing when we connected): only those get a rezz ring.
const FRESH_SPAWN_TRAIL: f32 = 100.0;
const RING_RADIUS_WIDE: f32 = 155.0;

/// The world effects' numbers, as a resource so the workbench can edit them.
/// A lower `max_particles` drops the extra live particles at once.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct WorldFxParams {
    #[reflect(@0.0..=5000.0)]
    pub max_particles: usize,
    #[reflect(@0.01..=1.0)]
    pub max_step_secs: f32,
    #[reflect(@0.0..=1.0)]
    pub drag_per_sec: f32,
    #[reflect(@0.0..=200.0)]
    pub sparks_per_sec: f32,
    #[reflect(@0.0..=100.0)]
    pub derez_streaks: f32,
    #[reflect(@0.0..=500.0)]
    pub fresh_spawn_trail: f32,
    #[reflect(@0.0..=300.0)]
    pub ring_radius_wide: f32,
}

impl Default for WorldFxParams {
    fn default() -> Self {
        WorldFxParams {
            max_particles: MAX_PARTICLES,
            max_step_secs: MAX_STEP_SECS,
            drag_per_sec: DRAG_PER_SEC,
            sparks_per_sec: SPARKS_PER_SEC,
            derez_streaks: DEREZ_STREAKS,
            fresh_spawn_trail: FRESH_SPAWN_TRAIL,
            ring_radius_wide: RING_RADIUS_WIDE,
        }
    }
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

#[derive(Debug, Clone, Copy)]
enum Shape {
    /// A short line trailing behind its motion.
    Streak { len: f32 },
    /// A circle whose radius moves from `from` to `to` over its life.
    Ring { from: f32, to: f32 },
}

#[derive(Debug, Clone, Copy)]
struct Particle {
    pos: Vec2,
    vel: Vec2,
    age: f32,
    life: f32,
    color: Color,
    shape: Shape,
}

impl Particle {
    /// 0 at birth, 1 at death.
    fn progress(&self) -> f32 {
        (self.age / self.life).clamp(0.0, 1.0)
    }
}

/// Live particles plus the little state needed to spot events.
#[derive(Resource)]
pub struct Fx {
    particles: Vec<Particle>,
    /// Last seen `Life::alive` per rider, to catch deaths and spawns.
    seen: HashMap<Entity, bool>,
    rng: u32,
    /// Pool size, copied from [`WorldFxParams`] every frame.
    max_particles: usize,
}

impl Default for Fx {
    fn default() -> Self {
        Self {
            particles: Vec::new(),
            seen: HashMap::default(),
            rng: 0x9E37_79B9,
            max_particles: MAX_PARTICLES,
        }
    }
}

impl Fx {
    /// xorshift32 in [0, 1): visuals only, no need for a real RNG (or wasm entropy).
    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.random()
    }

    fn push(&mut self, particle: Particle) {
        if self.particles.len() < self.max_particles {
            self.particles.push(particle);
        }
    }

    /// The rider's color bursts outward.
    fn derez(&mut self, at: Vec2, color: Color, scale: f32, p: &WorldFxParams, radius: f32) {
        for _ in 0..(p.derez_streaks * scale).round() as u32 {
            let angle = self.range(0.0, std::f32::consts::TAU);
            let speed = self.range(120.0, 320.0);
            let len = self.range(6.0, 14.0);
            let life = self.range(0.4, 0.8);
            self.push(Particle {
                pos: at,
                vel: Vec2::from_angle(angle) * speed,
                age: 0.0,
                life,
                color,
                shape: Shape::Streak { len },
            });
        }
        self.push(Particle {
            pos: at,
            vel: Vec2::ZERO,
            age: 0.0,
            life: 0.45,
            color,
            shape: Shape::Ring {
                from: radius,
                to: p.ring_radius_wide,
            },
        });
    }

    /// A ring collapses onto the new rider.
    fn rezz(&mut self, at: Vec2, color: Color, p: &WorldFxParams, radius: f32) {
        self.push(Particle {
            pos: at,
            vel: Vec2::ZERO,
            age: 0.0,
            life: 0.35,
            color,
            shape: Shape::Ring {
                from: p.ring_radius_wide,
                to: radius,
            },
        });
    }

    /// One spark thrown backwards from a grinding rider.
    fn spark(&mut self, at: Vec2, heading: Vec2, color: Color) {
        let side = Vec2::new(-heading.y, heading.x);
        let back = self.range(60.0, 160.0);
        let sideways = self.range(-120.0, 120.0);
        let len = self.range(3.0, 7.0);
        let life = self.range(0.15, 0.35);
        self.push(Particle {
            pos: at,
            vel: -heading * back + side * sideways,
            age: 0.0,
            life,
            color: color.mix(&Color::WHITE, 0.5),
            shape: Shape::Streak { len },
        });
    }
}

/// Advance every particle by `dt` seconds and drop the expired ones.
fn step_particles(particles: &mut Vec<Particle>, dt: f32, drag_per_sec: f32) {
    let drag = drag_per_sec.powf(dt);
    for particle in particles.iter_mut() {
        particle.age += dt;
        particle.pos += particle.vel * dt;
        particle.vel *= drag;
    }
    particles.retain(|particle| particle.age < particle.life);
}

/// Spot deaths, spawns and grinding, and make the matching particles.
fn emit_fx(
    time: Res<Time>,
    settings: Res<FxSettings>,
    theme: Res<Theme>,
    params: Res<WorldFxParams>,
    look: Res<RiderLookParams>,
    riders: Query<
        (
            Entity,
            &Rendered,
            &Pose,
            &Profile,
            &Life,
            &Grinding,
            &SpeedMult,
        ),
        With<Player>,
    >,
    mut fx: ResMut<Fx>,
) {
    if fx.max_particles != params.max_particles {
        fx.max_particles = params.max_particles;
        fx.particles.truncate(params.max_particles);
    }
    let radius = look.rider_radius;
    let dt = time.delta_secs().min(params.max_step_secs);
    for (entity, rendered, pose, profile, life, grinding, speed) in &riders {
        let was_alive = fx.seen.insert(entity, life.alive);
        if !settings.enabled {
            continue;
        }
        if !rendered.is_finite() {
            continue;
        }
        let color = Color::srgb_u32(profile.color.0);
        match (was_alive, life.alive) {
            (Some(true), false) => fx.derez(rendered.head, color, theme.fx_scale, &params, radius),
            (Some(false), true) => fx.rezz(rendered.head, color, &params, radius),
            (None, true)
                if shared::polyline::length(&rendered.trail) < params.fresh_spawn_trail =>
            {
                fx.rezz(rendered.head, color, &params, radius)
            }
            _ => {}
        }
        if life.alive && grinding.any() {
            let expected = params.sparks_per_sec * speed.0 * dt * theme.fx_scale;
            let mut count = expected.floor() as u32;
            if fx.random() < expected.fract() {
                count += 1;
            }
            let heading = rendered.heading(pose.heading);
            for _ in 0..count {
                fx.spark(rendered.head, heading, color);
            }
        }
    }
    fx.seen.retain(|entity, _| riders.contains(*entity));
}

fn update_fx(time: Res<Time>, params: Res<WorldFxParams>, mut fx: ResMut<Fx>) {
    step_particles(
        &mut fx.particles,
        time.delta_secs().min(params.max_step_secs),
        params.drag_per_sec,
    );
}

fn draw_fx(fx: Res<Fx>, mut gizmos: Gizmos) {
    for particle in &fx.particles {
        let t = particle.progress();
        // Quadratic fade: bright at first, gone before the end.
        let color = particle.color.with_alpha((1.0 - t) * (1.0 - t));
        match particle.shape {
            Shape::Streak { len } => {
                let tail = -particle.vel.normalize_or_zero() * len;
                gizmos.line_2d(particle.pos, particle.pos + tail, color);
            }
            Shape::Ring { from, to } => {
                gizmos
                    .circle_2d(particle.pos, from + (to - from) * t, color)
                    .resolution(32);
            }
        }
    }
}

/// Register the effect resources and systems. Runs with the other draw
/// systems, after the render poses are up to date.
pub fn add_fx(app: &mut App) {
    app.init_resource::<Fx>();
    app.init_resource::<FxSettings>();
    app.init_resource::<WorldFxParams>();
    app.init_resource::<RiderLookParams>();
    app.add_systems(
        Update,
        (emit_fx, update_fx, draw_fx)
            .chain()
            .in_set(RenderSet::Draw),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use shared::PlayerColor;

    fn streak(life: f32) -> Particle {
        Particle {
            pos: Vec2::ZERO,
            vel: Vec2::X * 100.0,
            age: 0.0,
            life,
            color: Color::WHITE,
            shape: Shape::Streak { len: 5.0 },
        }
    }

    #[test]
    fn particles_move_slow_down_and_expire() {
        let mut particles = vec![streak(0.5), streak(0.1)];
        step_particles(&mut particles, 0.2, DRAG_PER_SEC);
        assert_eq!(particles.len(), 1, "the short-lived one expired");
        assert!(particles[0].pos.x > 0.0);
        assert!(particles[0].vel.x < 100.0);
    }

    #[test]
    fn derez_makes_streaks_and_a_ring_within_the_cap() {
        let mut fx = Fx::default();
        let p = WorldFxParams::default();
        fx.derez(
            Vec2::ZERO,
            Color::WHITE,
            1.0,
            &p,
            super::super::player::RIDER_RADIUS,
        );
        assert_eq!(fx.particles.len(), DEREZ_STREAKS as usize + 1);
        for _ in 0..100 {
            fx.derez(
                Vec2::ZERO,
                Color::WHITE,
                2.0,
                &p,
                super::super::player::RIDER_RADIUS,
            );
        }
        assert_eq!(fx.particles.len(), MAX_PARTICLES);
    }

    #[test]
    fn a_lower_cap_drops_the_extra_particles() {
        let mut world = fx_world();
        world.resource_mut::<Fx>().particles = vec![streak(1.0); 10];
        world.resource_mut::<WorldFxParams>().max_particles = 4;
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(particles(&world), 4);
    }

    fn rider(trail: Vec<Vec2>, alive: bool) -> impl Bundle {
        (
            Player,
            Rendered {
                head: Vec2::ZERO,
                trail,
            },
            Pose::default(),
            Profile {
                color: PlayerColor(0xff0000),
                ..Profile::default()
            },
            Life {
                alive,
                generation: None,
            },
            Grinding::default(),
            SpeedMult(1.0),
        )
    }

    fn fx_world() -> World {
        let mut world = World::new();
        world.init_resource::<Time>();
        world.init_resource::<Fx>();
        world.init_resource::<FxSettings>();
        world.init_resource::<Theme>();
        world.init_resource::<WorldFxParams>();
        world.init_resource::<RiderLookParams>();
        world
    }

    fn particles(world: &World) -> usize {
        world.resource::<Fx>().particles.len()
    }

    fn long_trail() -> Vec<Vec2> {
        vec![Vec2::new(-500.0, 0.0), Vec2::ZERO]
    }

    #[test]
    fn a_death_bursts_once_and_a_known_respawn_rezzes() {
        let mut world = fx_world();
        let entity = world.spawn(rider(long_trail(), true)).id();
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(particles(&world), 0, "already racing when first seen");

        world.get_mut::<Life>(entity).unwrap().alive = false;
        world.run_system_once(emit_fx).unwrap();
        let burst = particles(&world);
        assert!(burst > 1, "streaks and a ring");
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(particles(&world), burst, "only once");

        world.get_mut::<Life>(entity).unwrap().alive = true;
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(particles(&world), burst + 1, "rezz ring");
    }

    #[test]
    fn only_a_fresh_spawn_rezzes_on_first_sight() {
        let mut world = fx_world();
        world.spawn(rider(vec![Vec2::ZERO], true));
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(particles(&world), 1);
    }

    #[test]
    fn disabled_effects_stay_silent_and_do_not_burst_on_re_enable() {
        let mut world = fx_world();
        world.resource_mut::<FxSettings>().enabled = false;
        let entity = world.spawn(rider(long_trail(), true)).id();
        world.run_system_once(emit_fx).unwrap();
        world.get_mut::<Life>(entity).unwrap().alive = false;
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(particles(&world), 0);
        world.resource_mut::<FxSettings>().enabled = true;
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(particles(&world), 0, "the death was already seen");
    }

    #[test]
    fn despawned_riders_are_forgotten() {
        let mut world = fx_world();
        let entity = world.spawn(rider(long_trail(), true)).id();
        world.run_system_once(emit_fx).unwrap();
        assert_eq!(world.resource::<Fx>().seen.len(), 1);
        world.despawn(entity);
        world.run_system_once(emit_fx).unwrap();
        assert!(world.resource::<Fx>().seen.is_empty());
    }

    #[test]
    fn random_stays_in_unit_range() {
        let mut fx = Fx::default();
        for _ in 0..1000 {
            let value = fx.random();
            assert!((0.0..1.0).contains(&value));
        }
    }
}
