//! The delta between two frames, as a list of changed fields. A keyframe is
//! the delta from an empty frame, so there is one encoding only.

use serde::{Deserialize, Serialize};

use crate::file::{MAX_PRESENT, MAX_TRAIL_POINTS};
use crate::frame::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Change {
    Arena(Option<Box<ArenaState>>),
    Status(Option<Box<Status>>),
    Announcement(Option<Box<Announced>>),
    Teams(Option<Vec<Team>>),
    Fog(Option<Fog>),
    /// A new player, or a new identity or look.
    Player(PlayerKey, Box<PlayerInfo>),
    PlayerGone(PlayerKey),
    Standing(PlayerKey, Standing),
    /// A rider appears (all fields default) or goes.
    Rider(PlayerKey, bool),
    X(PlayerKey, f64),
    Y(PlayerKey, f64),
    Heading(PlayerKey, u8),
    Life(PlayerKey, bool, Option<u128>),
    /// Drive becomes known or unknown.
    DriveKnown(PlayerKey, bool),
    TargetSpeed(PlayerKey, f32),
    Rubber(PlayerKey, f32),
    Tank(PlayerKey, f32),
    Cooldown(PlayerKey, u16),
    RegenCooldown(PlayerKey, u16),
    Speed(PlayerKey, f32),
    Grinding(PlayerKey, [Option<Contact>; 2]),
    Braking(PlayerKey, bool),
    Colliding(PlayerKey, bool),
    /// The oldest corners leave, then one may be added.
    TrailDiff(PlayerKey, u32, Option<[f64; 2]>),
    Trail(PlayerKey, Vec<[f64; 2]>),
    Input(PlayerKey, Option<Input>),
    Soldier(PlayerKey, bool),
    Footing(PlayerKey, f64, f64, u16, i16),
    SoldierState(PlayerKey, bool, u8, u16),
    SoldierInput(PlayerKey, Option<Input>),
    Zone(u16, Option<Box<ZoneState>>),
}

/// Floats compare by bits: a replay is exact, and a NaN must not repeat.
macro_rules! differs {
    ($a:expr, $b:expr) => {
        $a.to_bits() != $b.to_bits()
    };
}

/// The changes that turn `old` into `new`.
pub(crate) fn diff(old: &Frame, new: &Frame, out: &mut Vec<Change>) {
    if old.arena != new.arena {
        out.push(Change::Arena(new.arena.clone().map(Box::new)));
    }
    if old.status != new.status {
        out.push(Change::Status(new.status.clone().map(Box::new)));
    }
    if old.announcement != new.announcement {
        out.push(Change::Announcement(new.announcement.clone().map(Box::new)));
    }
    if old.teams != new.teams {
        out.push(Change::Teams(new.teams.clone()));
    }
    if old.fog != new.fog {
        out.push(Change::Fog(new.fog));
    }
    for key in old.players.keys() {
        if !new.players.contains_key(key) {
            out.push(Change::PlayerGone(*key));
        }
    }
    let nobody = PlayerState::default();
    for (&key, player) in &new.players {
        let was = old.players.get(&key);
        if was.is_none_or(|was| was.info != player.info) {
            out.push(Change::Player(key, Box::new(player.info.clone())));
        }
        let was = was.unwrap_or(&nobody);
        if was.standing != player.standing {
            out.push(Change::Standing(key, player.standing));
        }
        diff_rider(key, was.rider.as_ref(), player.rider.as_ref(), out);
        diff_soldier(key, was.soldier.as_ref(), player.soldier.as_ref(), out);
    }
    for key in old.zones.keys() {
        if !new.zones.contains_key(key) {
            out.push(Change::Zone(*key, None));
        }
    }
    for (&key, zone) in &new.zones {
        if old.zones.get(&key) != Some(zone) {
            out.push(Change::Zone(key, Some(Box::new(*zone))));
        }
    }
}

fn diff_rider(
    key: PlayerKey,
    old: Option<&RiderState>,
    new: Option<&RiderState>,
    out: &mut Vec<Change>,
) {
    let Some(new) = new else {
        if old.is_some() {
            out.push(Change::Rider(key, false));
        }
        return;
    };
    let fresh = RiderState::default();
    let old = old.unwrap_or_else(|| {
        out.push(Change::Rider(key, true));
        &fresh
    });
    if differs!(old.x, new.x) {
        out.push(Change::X(key, new.x));
    }
    if differs!(old.y, new.y) {
        out.push(Change::Y(key, new.y));
    }
    if old.heading != new.heading {
        out.push(Change::Heading(key, new.heading));
    }
    if (old.alive, old.generation) != (new.alive, new.generation) {
        out.push(Change::Life(key, new.alive, new.generation));
    }
    if old.drive.is_some() != new.drive.is_some() {
        out.push(Change::DriveKnown(key, new.drive.is_some()));
    }
    if let Some(drive) = new.drive {
        let was = old.drive.unwrap_or_default();
        if differs!(was.target_speed, drive.target_speed) {
            out.push(Change::TargetSpeed(key, drive.target_speed));
        }
        if differs!(was.rubber, drive.rubber) {
            out.push(Change::Rubber(key, drive.rubber));
        }
        if differs!(was.brake_tank, drive.brake_tank) {
            out.push(Change::Tank(key, drive.brake_tank));
        }
        if was.cooldown != drive.cooldown {
            out.push(Change::Cooldown(key, drive.cooldown));
        }
        if was.rubber_regen_cooldown != drive.rubber_regen_cooldown {
            out.push(Change::RegenCooldown(key, drive.rubber_regen_cooldown));
        }
    }
    if differs!(old.speed, new.speed) {
        out.push(Change::Speed(key, new.speed));
    }
    if old.grinding != new.grinding {
        out.push(Change::Grinding(key, new.grinding));
    }
    if old.braking != new.braking {
        out.push(Change::Braking(key, new.braking));
    }
    if old.colliding != new.colliding {
        out.push(Change::Colliding(key, new.colliding));
    }
    if old.trail != new.trail {
        out.push(trail_change(key, &old.trail, &new.trail));
    }
    if old.input != new.input {
        out.push(Change::Input(key, new.input));
    }
}

/// A tick drains corners at the front and adds at most one at the back; any
/// other change (a new life, a rollback) is the whole trail.
fn trail_change(key: PlayerKey, old: &[[f64; 2]], new: &[[f64; 2]]) -> Change {
    let same = |a: &[[f64; 2]], b: &[[f64; 2]]| {
        a.iter()
            .flatten()
            .map(|v| v.to_bits())
            .eq(b.iter().flatten().map(|v| v.to_bits()))
    };
    for (kept, pushed) in [(new.len().checked_sub(1), true), (Some(new.len()), false)] {
        let Some(kept) = kept else { continue };
        let Some(pruned) = old.len().checked_sub(kept) else {
            continue;
        };
        if kept > 0 && same(&old[pruned..], &new[..kept]) {
            let added = if pushed { new.last().copied() } else { None };
            return Change::TrailDiff(key, pruned as u32, added);
        }
    }
    Change::Trail(key, new.to_vec())
}

fn diff_soldier(
    key: PlayerKey,
    old: Option<&SoldierFrame>,
    new: Option<&SoldierFrame>,
    out: &mut Vec<Change>,
) {
    let Some(new) = new else {
        if old.is_some() {
            out.push(Change::Soldier(key, false));
        }
        return;
    };
    let fresh = SoldierFrame::default();
    let old = old.unwrap_or_else(|| {
        out.push(Change::Soldier(key, true));
        &fresh
    });
    if differs!(old.x, new.x)
        || differs!(old.y, new.y)
        || (old.yaw, old.pitch) != (new.yaw, new.pitch)
    {
        out.push(Change::Footing(key, new.x, new.y, new.yaw, new.pitch));
    }
    if (old.alive, old.ammo, old.reload) != (new.alive, new.ammo, new.reload) {
        out.push(Change::SoldierState(key, new.alive, new.ammo, new.reload));
    }
    if old.input != new.input {
        out.push(Change::SoldierInput(key, new.input));
    }
}

/// Apply one change. `Err` names what a corrupt file asked for.
pub(crate) fn apply(frame: &mut Frame, change: &Change) -> Result<usize, &'static str> {
    fn player(frame: &mut Frame, key: PlayerKey) -> Result<&mut PlayerState, &'static str> {
        frame.players.get_mut(&key).ok_or("unknown player")
    }
    fn rider(frame: &mut Frame, key: PlayerKey) -> Result<&mut RiderState, &'static str> {
        player(frame, key)?.rider.as_mut().ok_or("unknown rider")
    }
    fn soldier(frame: &mut Frame, key: PlayerKey) -> Result<&mut SoldierFrame, &'static str> {
        player(frame, key)?
            .soldier
            .as_mut()
            .ok_or("unknown soldier")
    }
    fn drive(frame: &mut Frame, key: PlayerKey) -> Result<&mut Drive, &'static str> {
        rider(frame, key)?.drive.as_mut().ok_or("unknown drive")
    }
    let mut work = 1;
    match change {
        Change::Arena(v) => frame.arena = v.as_deref().cloned(),
        Change::Status(v) => frame.status = v.as_deref().cloned(),
        Change::Announcement(v) => frame.announcement = v.as_deref().cloned(),
        Change::Teams(v) => frame.teams = v.clone(),
        Change::Fog(v) => frame.fog = *v,
        Change::Player(key, info) => {
            if frame.players.len() >= MAX_PRESENT && !frame.players.contains_key(key) {
                return Err("too many players");
            }
            frame.players.entry(*key).or_default().info = (**info).clone();
        }
        Change::PlayerGone(key) => {
            frame.players.remove(key);
        }
        Change::Standing(key, v) => player(frame, *key)?.standing = *v,
        Change::Rider(key, there) => {
            player(frame, *key)?.rider = there.then(RiderState::default);
        }
        Change::X(key, v) => rider(frame, *key)?.x = *v,
        Change::Y(key, v) => rider(frame, *key)?.y = *v,
        Change::Heading(key, v) => rider(frame, *key)?.heading = *v,
        Change::Life(key, alive, generation) => {
            let rider = rider(frame, *key)?;
            rider.alive = *alive;
            rider.generation = *generation;
        }
        Change::DriveKnown(key, known) => {
            rider(frame, *key)?.drive = known.then(Drive::default);
        }
        Change::TargetSpeed(key, v) => drive(frame, *key)?.target_speed = *v,
        Change::Rubber(key, v) => drive(frame, *key)?.rubber = *v,
        Change::Tank(key, v) => drive(frame, *key)?.brake_tank = *v,
        Change::Cooldown(key, v) => drive(frame, *key)?.cooldown = *v,
        Change::RegenCooldown(key, v) => drive(frame, *key)?.rubber_regen_cooldown = *v,
        Change::Speed(key, v) => rider(frame, *key)?.speed = *v,
        Change::Grinding(key, v) => rider(frame, *key)?.grinding = *v,
        Change::Braking(key, v) => rider(frame, *key)?.braking = *v,
        Change::Colliding(key, v) => rider(frame, *key)?.colliding = *v,
        Change::TrailDiff(key, pruned, pushed) => {
            let trail = &mut rider(frame, *key)?.trail;
            let pruned = *pruned as usize;
            if pruned > trail.len() {
                return Err("trail pruned past its end");
            }
            work += trail.len();
            if trail.len() - pruned >= MAX_TRAIL_POINTS {
                return Err("trail too long");
            }
            trail.drain(..pruned);
            trail.extend(*pushed);
        }
        Change::Trail(key, v) => {
            if v.len() > MAX_TRAIL_POINTS {
                return Err("trail too long");
            }
            work += v.len();
            rider(frame, *key)?.trail = v.clone();
        }
        Change::Input(key, v) => rider(frame, *key)?.input = *v,
        Change::Soldier(key, there) => {
            player(frame, *key)?.soldier = there.then(SoldierFrame::default);
        }
        Change::Footing(key, x, y, yaw, pitch) => {
            let soldier = soldier(frame, *key)?;
            (soldier.x, soldier.y, soldier.yaw, soldier.pitch) = (*x, *y, *yaw, *pitch);
        }
        Change::SoldierState(key, alive, ammo, reload) => {
            let soldier = soldier(frame, *key)?;
            (soldier.alive, soldier.ammo, soldier.reload) = (*alive, *ammo, *reload);
        }
        Change::SoldierInput(key, v) => soldier(frame, *key)?.input = *v,
        Change::Zone(key, Some(zone)) => {
            if frame.zones.len() >= MAX_PRESENT && !frame.zones.contains_key(key) {
                return Err("too many zones");
            }
            frame.zones.insert(*key, **zone);
        }
        Change::Zone(key, None) => {
            frame.zones.remove(key);
        }
    }
    Ok(work)
}
