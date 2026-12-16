//! The team coach: in a room whose teams have bases, who holds, who guards and
//! who breaches. One [`Orders`] per room, covering every team, shared by its
//! brains and remade only on an event (a death, a spawn, a base coming under
//! attack or clear of it) or on a slow cadence (`[tuning.goals]`). An attack
//! clears farther out than it starts (`alarm_clear`), so an opponent riding on
//! the line does not remake the orders tick after tick.
//!
//! Only the riders with a brain are given orders. The other teammates are
//! counted with the role their position suggests.

use glam::Vec2;
use shared::{TeamId, ZoneOwner, ZoneShape};

use crate::tuning::Goals;
use crate::world::{RiderSnapshot, WorldSnapshot};
use crate::zones::ZoneBrief;

/// What a rider does for its team.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Stays inside its own base.
    Hold,
    /// Stays near its own base and meets opponents heading for it.
    Guard,
    /// Gets into an opponents' base and stays.
    Breach,
}

/// A team's base: a circle, or the circle inside a rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Base {
    pub center: Vec2,
    pub radius: f32,
}

impl Base {
    fn of(zone: &ZoneBrief) -> Self {
        match zone.shape {
            ZoneShape::Circle { center, radius } => Self { center, radius },
            ZoneShape::Rect { a, b } => Self {
                center: (a + b) * 0.5,
                radius: (a - b).abs().min_element() * 0.5,
            },
        }
    }

    pub fn contains(&self, p: Vec2) -> bool {
        self.center.distance(p) <= self.radius
    }
}

/// The base `team` owns.
pub(crate) fn own_base(zones: &[ZoneBrief], team: TeamId) -> Option<Base> {
    zones
        .iter()
        .find(|z| z.role.base && z.owner == ZoneOwner::Team(team))
        .map(Base::of)
}

/// The opponents' base nearest to `from`.
pub(crate) fn foe_base(zones: &[ZoneBrief], team: TeamId, from: Vec2) -> Option<Base> {
    zones
        .iter()
        .filter(|z| z.role.base && matches!(z.owner, ZoneOwner::Team(t) if t != team))
        .map(Base::of)
        .min_by(|a, b| {
            from.distance_squared(a.center)
                .total_cmp(&from.distance_squared(b.center))
        })
}

/// Whether `rider` is a living opponent of `team` within `radii` base radii
/// of `base`'s centre.
fn near_base(rider: &RiderSnapshot, team: TeamId, base: Base, radii: f32) -> bool {
    rider.alive
        && rider.team.is_some_and(|t| t != team)
        && rider.pos_f32().distance(base.center) <= base.radius * radii
}

/// The living opponent nearest to `base` within `radii` base radii.
fn nearest_foe(
    world: &WorldSnapshot,
    team: TeamId,
    base: Base,
    radii: f32,
) -> Option<&RiderSnapshot> {
    world
        .riders
        .iter()
        .filter(|r| near_base(r, team, base, radii))
        .map(|r| (r.pos_f32().distance(base.center), r))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)))
        .map(|(_, r)| r)
}

/// The opponent `team`'s base is attacked by: `held` (the one it was
/// attacked by) while it stays within `alarm_clear` radii, else the nearest
/// within `alarm` radii.
pub(crate) fn threat<'a>(
    world: &'a WorldSnapshot,
    team: TeamId,
    base: Base,
    tuning: &Goals,
    held: Option<u64>,
) -> Option<&'a RiderSnapshot> {
    held.and_then(|id| world.riders.iter().find(|r| r.id == id))
        .filter(|r| near_base(r, team, base, tuning.alarm_clear))
        .or_else(|| nearest_foe(world, team, base, tuning.alarm))
}

/// Whether `team`'s base is under attack: an opponent within `alarm` radii,
/// or within `alarm_clear` radii when it already `was`.
fn attacked(world: &WorldSnapshot, team: TeamId, base: Base, tuning: &Goals, was: bool) -> bool {
    let radii = if was {
        tuning.alarm_clear
    } else {
        tuning.alarm
    };
    nearest_foe(world, team, base, radii).is_some()
}

/// A rider with a brain, the role its personality likes, and its seat's slot
/// (the order between players).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Player {
    pub id: u64,
    pub likes: Role,
    pub slot: usize,
}

/// The roles of a room, as of one tick.
#[derive(Clone, Debug)]
pub(crate) struct Orders {
    pub tick: u32,
    /// The riders alive and the teams under attack when they were given, both
    /// sorted: a change in either is an event.
    alive: Vec<u64>,
    alarms: Vec<TeamId>,
    /// By rider id, sorted.
    roles: Vec<(u64, Role)>,
}

/// The living riders' teams that own a base, each once, with their base.
fn bases(world: &WorldSnapshot) -> impl Iterator<Item = (TeamId, Base)> + '_ {
    let mut seen = [false; 256];
    world
        .riders
        .iter()
        .filter(|r| r.alive)
        .filter_map(|r| r.team)
        .filter(move |t| !std::mem::replace(&mut seen[usize::from(t.0)], true))
        .filter_map(|t| Some((t, own_base(&world.zones, t)?)))
}

impl Orders {
    pub fn role(&self, id: u64) -> Option<Role> {
        self.roles
            .binary_search_by_key(&id, |&(id, _)| id)
            .ok()
            .map(|at| self.roles[at].1)
    }

    fn alarmed(&self, team: TeamId) -> bool {
        self.alarms.binary_search_by_key(&team.0, |t| t.0).is_ok()
    }

    /// Whether nothing has happened since that calls for new orders.
    pub fn fresh(&self, world: &WorldSnapshot, tuning: &Goals) -> bool {
        let alive = world.riders.iter().filter(|r| r.alive);
        world.tick >= self.tick
            && world.tick - self.tick < tuning.cadence
            && alive.clone().count() == self.alive.len()
            && alive
                .clone()
                .all(|r| self.alive.binary_search(&r.id).is_ok())
            && bases(world).all(|(team, base)| {
                let was = self.alarmed(team);
                attacked(world, team, base, tuning, was) == was
            })
            && self
                .alarms
                .iter()
                .all(|&alarm| bases(world).any(|(team, _)| team == alarm))
    }

    /// New orders for `players`; `previous` is what they were doing.
    pub fn give(
        world: &WorldSnapshot,
        players: &[Player],
        previous: Option<&Orders>,
        tuning: &Goals,
    ) -> Self {
        let was = |team| previous.is_some_and(|p| p.alarmed(team));
        let mut alarms = Vec::new();
        let mut roles = Vec::new();
        for (team, base) in bases(world) {
            let under_attack = attacked(world, team, base, tuning, was(team));
            if under_attack {
                alarms.push(team);
            }
            assign(
                world,
                (team, base),
                under_attack,
                players,
                previous,
                tuning,
                &mut roles,
            );
        }
        alarms.sort_unstable_by_key(|t| t.0);
        roles.sort_unstable_by_key(|&(id, _)| id);
        let mut alive: Vec<u64> = world
            .riders
            .iter()
            .filter(|r| r.alive)
            .map(|r| r.id)
            .collect();
        alive.sort_unstable();
        Self {
            tick: world.tick,
            alive,
            alarms,
            roles,
        }
    }
}

const ROLES: [Role; 3] = [Role::Hold, Role::Guard, Role::Breach];

/// Give the players of `team` their roles, greedily: the best (player, role)
/// pair among the places still open, until everyone has one.
fn assign(
    world: &WorldSnapshot,
    (team, home): (TeamId, Base),
    attacked: bool,
    players: &[Player],
    previous: Option<&Orders>,
    tuning: &Goals,
    out: &mut Vec<(u64, Role)>,
) {
    let mut members: Vec<&RiderSnapshot> = world
        .riders
        .iter()
        .filter(|r| r.alive && r.team == Some(team))
        .collect();
    members.sort_unstable_by_key(|r| r.id);
    let size = members.len();
    let target = foe_base(&world.zones, team, home.center);
    // Places by role, in `ROLES` order.
    let mut open = [0usize; 3];
    open[0] = usize::from(size >= tuning.hold_from);
    open[1] = if size >= tuning.guard_from {
        1 + if attacked { tuning.alarm_guards } else { 0 }
    } else {
        0
    };
    open[1] = open[1].min(size.saturating_sub(open[0] + 1));
    open[2] = size - open[0] - open[1];
    if target.is_none() {
        open = [open[0], size - open[0], 0];
    }
    let mut free = Vec::new();
    // Teammates without a brain by id (they have no seat), then the players
    // by slot: ties go to the lower slot.
    for rider in members {
        if let Some(player) = players.iter().find(|p| p.id == rider.id) {
            free.push((rider, *player));
            continue;
        }
        let pos = rider.pos_f32();
        let away = target.is_some_and(|t| pos.distance(t.center) < pos.distance(home.center));
        let inferred = if away { 2 } else { 1 };
        if let Some(place) = [inferred, 2, 1, 0].into_iter().find(|&r| open[r] > 0) {
            open[place] -= 1;
        }
    }
    free.sort_by_key(|(rider, player)| (player.slot, rider.id));
    while !free.is_empty() {
        let mut best: Option<(f32, usize, usize)> = None;
        for (i, (rider, player)) in free.iter().enumerate() {
            let pos = rider.pos_f32();
            for (r, &role) in ROLES.iter().enumerate() {
                if open[r] == 0 {
                    continue;
                }
                let anchor = match (role, target) {
                    (Role::Breach, Some(target)) => target.center,
                    _ => home.center,
                };
                let kept = previous.and_then(|p| p.role(rider.id)) == Some(role);
                let score = if player.likes == role {
                    tuning.prefer
                } else {
                    0.0
                } + if kept { tuning.keep } else { 0.0 }
                    - pos.distance(anchor) / tuning.near;
                if best.is_none_or(|(b, ..)| score > b) {
                    best = Some((score, i, r));
                }
            }
        }
        // The places add up to the team and each member takes one at most,
        // so a player always finds one.
        let Some((_, i, r)) = best else {
            break;
        };
        open[r] -= 1;
        let (rider, _) = free.remove(i);
        out.push((rider.id, ROLES[r]));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::Vec2;
    use shared::Trail;

    use super::*;
    use crate::zones::ZoneRole;

    fn rider(id: u64, team: u8, x: f32) -> RiderSnapshot {
        RiderSnapshot {
            id,
            team: Some(TeamId(team)),
            pos: Vec2::new(x, id as f32 * 10.0).as_dvec2(),
            dir: Vec2::X,
            trail: Trail(Vec::new()),
            alive: true,
            rubber: shared::BASE_RUBBER,
            speed_mult: 1.0,
            target_speed_mult: 1.0,
            cooldown: 0,
            interval: shared::TurnInterval::default().0,
        }
    }

    fn base(team: u8, x: f32) -> ZoneBrief {
        ZoneBrief {
            shape: ZoneShape::Circle {
                center: Vec2::new(x, 0.0),
                radius: 100.0,
            },
            shrink: 0.0,
            min_radius: 0.0,
            owner: ZoneOwner::Team(TeamId(team)),
            role: ZoneRole {
                index: team,
                base: true,
                ..ZoneRole::default()
            },
        }
    }

    /// A teammate without a brain that is already over there takes a
    /// breacher's place: one fewer bot goes.
    #[test]
    fn a_teammate_without_a_brain_fills_the_role_its_position_suggests() {
        let goals = crate::roster::builtin_tuning().unwrap().at(120.0).goals;
        let breachers = |mate_at: f32| {
            let riders = (1..=4)
                .map(|id| rider(id, 0, -500.0))
                .chain([rider(5, 0, mate_at)])
                .collect();
            let world = WorldSnapshot::new(Arc::default(), riders, 0)
                .with_zones(vec![base(0, -500.0), base(1, 500.0)]);
            let players: Vec<Player> = (1..=4)
                .map(|id| Player {
                    id,
                    likes: Role::Breach,
                    slot: id as usize,
                })
                .collect();
            let orders = Orders::give(&world, &players, None, &goals);
            assert_eq!(orders.role(5), None);
            (1..=4)
                .filter(|&id| orders.role(id) == Some(Role::Breach))
                .count()
        };
        assert_eq!(breachers(400.0) + 1, breachers(-500.0));
    }

    /// An opponent between the alarm and the clearing radius raises no alarm,
    /// and does not clear one already raised: the orders do not flap.
    #[test]
    fn an_attack_clears_farther_out_than_it_starts() {
        let goals = crate::roster::builtin_tuning().unwrap().at(120.0).goals;
        let foe_at = |radii: f32| {
            let mut foe = rider(9, 1, 0.0);
            foe.pos = glam::DVec2::new(-500.0, f64::from(radii * 100.0));
            WorldSnapshot::new(Arc::default(), vec![rider(1, 0, -500.0), foe], 0)
                .with_zones(vec![base(0, -500.0), base(1, 500.0)])
        };
        let players = [Player {
            id: 1,
            likes: Role::Guard,
            slot: 0,
        }];
        let (between, beyond) = (
            (goals.alarm + goals.alarm_clear) * 0.5,
            goals.alarm_clear * 1.1,
        );
        let calm = Orders::give(&foe_at(beyond), &players, None, &goals);
        let raised = Orders::give(&foe_at(goals.alarm * 0.5), &players, None, &goals);
        assert!(!calm.alarmed(TeamId(0)) && raised.alarmed(TeamId(0)));
        assert!(calm.fresh(&foe_at(between), &goals));
        assert!(raised.fresh(&foe_at(between), &goals));
        assert!(!raised.fresh(&foe_at(beyond), &goals));
        let kept = Orders::give(&foe_at(between), &players, Some(&raised), &goals);
        assert!(kept.alarmed(TeamId(0)));
    }
}
