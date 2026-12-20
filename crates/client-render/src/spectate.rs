//! Spectating: a dead local rider follows a living one, and the turn keys pick
//! who. Only the camera and the HUD line read the choice; it is local state and
//! never reaches the server.

use bevy::prelude::*;
use shared::{Life, Rider};

use super::camera::CameraParams;
use super::smooth::{OwnRider, RenderSet, Rendered};
use client_core::play::{FirstPerson, SpectateSteps, SpectatorView, TutorialView};

/// Who the dead local rider is watching.
#[derive(Resource, Default, Debug)]
pub struct Spectator {
    target: Option<Entity>,
    /// Living riders that can be watched (the local one never counts).
    watchable: usize,
    /// The local rider has been dead long enough to watch someone else.
    active: bool,
    dead_secs: f32,
}

impl Spectator {
    /// The rider being watched, if any.
    pub fn target(&self) -> Option<Entity> {
        self.target
    }

    /// Whether the local rider is out and watching (or has nobody to watch).
    pub fn active(&self) -> bool {
        self.active
    }

    /// How many riders the keys can switch between.
    pub fn watchable(&self) -> usize {
        self.watchable
    }

    /// The target after `steps` presses (right is +1) among `living`, sorted;
    /// the first one when the current target is not among them.
    fn pick(current: Option<Entity>, living: &[Entity], steps: i32) -> Option<Entity> {
        if living.is_empty() {
            return None;
        }
        let at = current.and_then(|c| living.iter().position(|&e| e == c));
        let index = match at {
            Some(at) => (at as i64 + i64::from(steps)).rem_euclid(living.len() as i64) as usize,
            None => 0,
        };
        Some(living[index])
    }
}

/// Keep the choice in step with who is dead and who is alive.
pub fn update_spectator(
    time: Res<Time>,
    params: Res<CameraParams>,
    tutorial: TutorialView,
    mut steps: ResMut<SpectateSteps>,
    mut spectator: ResMut<Spectator>,
    mut view: ResMut<SpectatorView>,
    first_person: Option<Res<FirstPerson>>,
    own: Query<&Life, (With<Rider>, With<OwnRider>)>,
    others: Query<(Entity, &Life, &Rendered), (With<Rider>, Without<OwnRider>)>,
) {
    let presses = std::mem::take(&mut steps.0);
    // On foot, the player still plays (soldier.md SOL-11): nobody to watch.
    let on_foot = first_person.is_some_and(|view| view.active());
    let out = !tutorial.active() && !on_foot && own.iter().next().is_some_and(|life| !life.alive);
    if !out {
        let idle = Spectator::default();
        if spectator.active || spectator.target.is_some() || spectator.dead_secs > 0.0 {
            *spectator = idle;
        }
        let next = SpectatorView::default();
        if *view != next {
            *view = next;
        }
        return;
    }
    spectator.dead_secs += time.delta_secs();
    // A death the prediction takes back must not move the camera: wait.
    if spectator.dead_secs < params.spectate_delay_secs {
        return;
    }
    let mut living: Vec<Entity> = others
        .iter()
        .filter(|(_, life, rendered)| life.alive && rendered.is_finite())
        .map(|(entity, ..)| entity)
        .collect();
    living.sort();
    let target = Spectator::pick(spectator.target, &living, presses);
    spectator.active = true;
    spectator.watchable = living.len();
    if spectator.target != target {
        spectator.target = target;
    }
    let next = SpectatorView {
        target: spectator.target,
        active: spectator.active,
        watchable: spectator.watchable,
    };
    if *view != next {
        *view = next;
    }
}

pub fn add_spectate(app: &mut App) {
    app.init_resource::<Spectator>();
    app.init_resource::<SpectatorView>();
    app.add_systems(
        Update,
        update_spectator
            .in_set(RenderSet::Draw)
            .before(super::follow_player),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u32) -> Vec<Entity> {
        (1..=n)
            .map(Entity::from_raw_u32)
            .map(Option::unwrap)
            .collect()
    }

    #[test]
    fn the_first_living_rider_is_watched_and_the_keys_cycle_round() {
        let living = ids(3);
        assert_eq!(Spectator::pick(None, &living, 0), Some(living[0]));
        assert_eq!(
            Spectator::pick(Some(living[0]), &living, 1),
            Some(living[1])
        );
        assert_eq!(
            Spectator::pick(Some(living[0]), &living, -1),
            Some(living[2])
        );
        assert_eq!(
            Spectator::pick(Some(living[2]), &living, 1),
            Some(living[0])
        );
        assert_eq!(
            Spectator::pick(Some(living[1]), &living, 0),
            Some(living[1])
        );
    }

    #[test]
    fn a_target_that_died_hands_over_to_the_first_and_nobody_left_is_none() {
        let all = ids(3);
        let living = [all[1], all[2]];
        assert_eq!(Spectator::pick(Some(all[0]), &living, 0), Some(all[1]));
        assert_eq!(Spectator::pick(Some(all[0]), &[], 1), None);
    }
}
