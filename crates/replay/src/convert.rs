//! The game's types to the file's and back. The game's structs are taken
//! apart field by field: a new field does not compile until the file knows
//! what to do with it.

use glam::{DVec2, Vec2};
use shared::protocol as wire;

use crate::frame::*;

const HEADINGS: [Vec2; 4] = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y];

pub(crate) fn heading(heading: Vec2) -> u8 {
    if heading.x.abs() >= heading.y.abs() {
        if heading.x >= 0.0 { 0 } else { 2 }
    } else if heading.y >= 0.0 {
        1
    } else {
        3
    }
}

pub(crate) fn heading_vec(code: u8) -> Vec2 {
    HEADINGS[usize::from(code) % HEADINGS.len()]
}

pub(crate) fn info(id: &shared::PlayerId, profile: &shared::Profile) -> PlayerInfo {
    let shared::Profile { name, color, shape } = profile;
    PlayerInfo {
        id: id.0.clone(),
        name: name.clone(),
        color: color.0,
        shape: shape_in(*shape),
    }
}

pub(crate) fn profile(info: &PlayerInfo) -> shared::Profile {
    shared::Profile {
        name: info.name.clone(),
        color: shared::PlayerColor(info.color),
        shape: match info.shape {
            Shape::Circle => shared::RiderShape::Circle,
            Shape::Triangle => shared::RiderShape::Triangle,
            Shape::Square => shared::RiderShape::Square,
            Shape::Diamond => shared::RiderShape::Diamond,
            Shape::Hexagon => shared::RiderShape::Hexagon,
            Shape::Chevron => shared::RiderShape::Chevron,
        },
    }
}

fn shape_in(shape: shared::RiderShape) -> Shape {
    match shape {
        shared::RiderShape::Circle => Shape::Circle,
        shared::RiderShape::Triangle => Shape::Triangle,
        shared::RiderShape::Square => Shape::Square,
        shared::RiderShape::Diamond => Shape::Diamond,
        shared::RiderShape::Hexagon => Shape::Hexagon,
        shared::RiderShape::Chevron => Shape::Chevron,
    }
}

pub(crate) fn tally(score: shared::Score) -> Tally {
    let shared::Score {
        kills,
        deaths,
        wins,
        points,
    } = score;
    Tally {
        kills,
        deaths,
        wins,
        points,
    }
}

fn score(tally: Tally) -> shared::Score {
    shared::Score {
        kills: tally.kills,
        deaths: tally.deaths,
        wins: tally.wins,
        points: tally.points,
    }
}

pub(crate) fn standing(standing: &shared::Standing) -> Standing {
    let shared::Standing {
        score,
        team,
        round_trip,
    } = *standing;
    Standing {
        score: tally(score),
        team: team.map(|t| t.0),
        round_trip,
    }
}

pub(crate) fn standing_out(standing: Standing) -> shared::Standing {
    shared::Standing {
        score: score(standing.score),
        team: standing.team.map(shared::TeamId),
        round_trip: standing.round_trip,
    }
}

pub(crate) fn drive(drive: &shared::Drive) -> Drive {
    let shared::Drive {
        target_speed,
        rubber,
        brake_tank,
        cooldown,
        rubber_regen_cooldown,
    } = *drive;
    Drive {
        target_speed,
        rubber,
        brake_tank,
        cooldown,
        rubber_regen_cooldown,
    }
}

pub(crate) fn drive_out(drive: Drive) -> shared::Drive {
    shared::Drive {
        target_speed: drive.target_speed,
        rubber: drive.rubber,
        brake_tank: drive.brake_tank,
        cooldown: drive.cooldown,
        rubber_regen_cooldown: drive.rubber_regen_cooldown,
    }
}

pub(crate) fn input(input: &shared::PlayerInput) -> Input {
    let shared::PlayerInput {
        turn,
        brake,
        walk,
        aim,
    } = *input;
    Input {
        turn: match turn {
            shared::Turn::None => Steer::None,
            shared::Turn::Left => Steer::Left,
            shared::Turn::Right => Steer::Right,
            shared::Turn::LeftFor(g) => Steer::LeftFor(g),
            shared::Turn::RightFor(g) => Steer::RightFor(g),
        },
        brake,
        walk: (walk.x, walk.y),
        aim: (aim.yaw, aim.pitch),
    }
}

pub(crate) fn input_out(input: Input) -> shared::PlayerInput {
    shared::PlayerInput {
        turn: match input.turn {
            Steer::None => shared::Turn::None,
            Steer::Left => shared::Turn::Left,
            Steer::Right => shared::Turn::Right,
            Steer::LeftFor(g) => shared::Turn::LeftFor(g),
            Steer::RightFor(g) => shared::Turn::RightFor(g),
        },
        brake: input.brake,
        walk: shared::Walk {
            x: input.walk.0,
            y: input.walk.1,
        },
        aim: shared::Aim {
            yaw: input.aim.0,
            pitch: input.aim.1,
        },
    }
}

pub(crate) fn trail_out(trail: &[[f64; 2]]) -> shared::Trail {
    shared::Trail(trail.iter().map(|&[x, y]| DVec2::new(x, y)).collect())
}

/// The fields `Physics` and `shared::SimParams` share, both ways.
macro_rules! physics_fields {
    ($($field:ident),+ $(,)?) => {
        pub(crate) fn physics(params: &shared::SimParams) -> Physics {
            let shared::SimParams { $($field),+ } = *params;
            Physics { $($field),+ }
        }

        pub(crate) fn physics_out(params: &Physics) -> shared::SimParams {
            let Physics { $($field),+ } = *params;
            shared::SimParams { $($field),+ }
        }
    };
}

physics_fields!(
    base_speed,
    max_speed_mult,
    min_speed_mult,
    turn_speed_factor,
    speed_decay_per_sec,
    speed_recover_per_sec,
    grind_range,
    arena_wall_grind,
    grind_accel_per_sec,
    own_grind_min_from_head,
    base_rubber,
    rubber_cost,
    rubber_regen_per_sec,
    rubber_regen_floor,
    rubber_regen_delay_secs,
    rubber_approach_per_sec,
    slow_down_distance,
    trail_max_length,
    spawn_clearance,
    spawn_forward_secs,
    spawn_wall_margin,
    brake_decel_per_sec,
    brake_drain_per_sec,
    brake_refill_per_sec,
    on_foot,
    raygun,
    walk_speed,
    reload_duration_secs,
    soldier_radius,
    rider_radius,
    trail_height,
    rider_height,
    soldier_height,
    eye_height,
);

pub(crate) fn net(net: &shared::NetParams) -> Net {
    let shared::NetParams {
        late_window_ticks,
        max_lead_ticks,
        queue_cap,
        batch_max,
        resend_ticks,
    } = *net;
    Net {
        late_window_ticks,
        max_lead_ticks,
        queue_cap,
        batch_max,
        resend_ticks,
    }
}

pub(crate) fn net_out(net: &Net) -> shared::NetParams {
    shared::NetParams {
        late_window_ticks: net.late_window_ticks,
        max_lead_ticks: net.max_lead_ticks,
        queue_cap: net.queue_cap,
        batch_max: net.batch_max,
        resend_ticks: net.resend_ticks,
    }
}

pub fn phase(phase: shared::MatchPhase) -> Phase {
    match phase {
        shared::MatchPhase::Free => Phase::Free,
        shared::MatchPhase::Break => Phase::Break,
        shared::MatchPhase::Countdown => Phase::Countdown,
        shared::MatchPhase::Playing => Phase::Playing,
        shared::MatchPhase::WindDown => Phase::WindDown,
        shared::MatchPhase::MatchOver => Phase::MatchOver,
    }
}

pub(crate) fn status(status: &shared::MatchStatus) -> Status {
    let shared::MatchStatus {
        mode_name,
        rounds,
        round,
        phase: at,
        secs_left,
        winner,
        round_end_reason,
        unfreeze_tick,
        respawn_now,
    } = status;
    Status {
        mode_name: mode_name.clone(),
        rounds: *rounds,
        round: *round,
        phase: phase(*at),
        secs_left: *secs_left,
        winner: winner.clone(),
        round_end_reason: round_end_reason.clone(),
        unfreeze_tick: *unfreeze_tick,
        respawn_now: *respawn_now,
    }
}

pub(crate) fn status_out(status: &Status) -> shared::MatchStatus {
    shared::MatchStatus {
        mode_name: status.mode_name.clone(),
        rounds: status.rounds,
        round: status.round,
        phase: match status.phase {
            Phase::Free => shared::MatchPhase::Free,
            Phase::Break => shared::MatchPhase::Break,
            Phase::Countdown => shared::MatchPhase::Countdown,
            Phase::Playing => shared::MatchPhase::Playing,
            Phase::WindDown => shared::MatchPhase::WindDown,
            Phase::MatchOver => shared::MatchPhase::MatchOver,
        },
        secs_left: status.secs_left,
        winner: status.winner.clone(),
        round_end_reason: status.round_end_reason.clone(),
        unfreeze_tick: status.unfreeze_tick,
        respawn_now: status.respawn_now,
    }
}

pub(crate) fn announcement(announcement: &shared::Announcement) -> Announced {
    let shared::Announcement { seq, text, color } = announcement;
    Announced {
        seq: *seq,
        text: text.clone(),
        color: *color,
    }
}

pub(crate) fn announcement_out(announced: &Announced) -> shared::Announcement {
    shared::Announcement {
        seq: announced.seq,
        text: announced.text.clone(),
        color: announced.color,
    }
}

pub(crate) fn team(team: &shared::TeamInfo) -> Team {
    let shared::TeamInfo {
        id,
        name,
        hue,
        spread,
        score,
    } = team;
    Team {
        id: id.0,
        name: name.clone(),
        hue: *hue,
        spread: *spread,
        score: tally(*score),
    }
}

pub(crate) fn team_out(team: &Team) -> shared::TeamInfo {
    shared::TeamInfo {
        id: shared::TeamId(team.id),
        name: team.name.clone(),
        hue: team.hue,
        spread: team.spread,
        score: score(team.score),
    }
}

pub(crate) fn fog(fog: &shared::FogRules) -> Fog {
    let shared::FogRules {
        glow,
        sparks,
        cone_angle,
        cone_range,
        proximity_radius,
        glow_radius,
        sparks_radius,
        sparks_secs,
    } = *fog;
    Fog {
        glow,
        sparks,
        cone_angle,
        cone_range,
        proximity_radius,
        glow_radius,
        sparks_radius,
        sparks_secs,
    }
}

pub(crate) fn fog_out(fog: Fog) -> shared::FogRules {
    shared::FogRules {
        glow: fog.glow,
        sparks: fog.sparks,
        cone_angle: fog.cone_angle,
        cone_range: fog.cone_range,
        proximity_radius: fog.proximity_radius,
        glow_radius: fog.glow_radius,
        sparks_radius: fog.sparks_radius,
        sparks_secs: fog.sparks_secs,
    }
}

pub(crate) fn zone(
    zone: &shared::Zone,
    owner: Owner,
    meter: &shared::ZoneMeter,
    style: &shared::ZoneStyle,
) -> ZoneState {
    ZoneState {
        region: match zone.shape {
            shared::ZoneShape::Circle { center, radius } => Region::Circle {
                center: center.to_array(),
                radius,
            },
            shared::ZoneShape::Rect { a, b } => Region::Rect {
                a: a.to_array(),
                b: b.to_array(),
            },
        },
        owner,
        progress: meter.progress,
        state: match meter.state {
            shared::ZoneState::Idle => Capturing::Idle,
            shared::ZoneState::Active => Capturing::Active,
            shared::ZoneState::Contested => Capturing::Contested,
            shared::ZoneState::Collapsed => Capturing::Collapsed,
        },
        segments: style.segments,
        spin: style.spin,
        full_spin: style.full_spin,
    }
}

pub(crate) fn zone_shape(region: Region) -> shared::ZoneShape {
    match region {
        Region::Circle { center, radius } => shared::ZoneShape::Circle {
            center: center.into(),
            radius,
        },
        Region::Rect { a, b } => shared::ZoneShape::Rect {
            a: a.into(),
            b: b.into(),
        },
    }
}

pub(crate) fn capturing(state: Capturing) -> shared::ZoneState {
    match state {
        Capturing::Idle => shared::ZoneState::Idle,
        Capturing::Active => shared::ZoneState::Active,
        Capturing::Contested => shared::ZoneState::Contested,
        Capturing::Collapsed => shared::ZoneState::Collapsed,
    }
}

pub(crate) fn cause(cause: &wire::KillCause) -> Cause {
    let owned = |killer: &str, color: &u32| (killer.to_owned(), *color);
    match cause {
        wire::KillCause::Wall => Cause::Wall,
        wire::KillCause::OwnTrail => Cause::OwnTrail,
        wire::KillCause::Trail { killer, color } => {
            let (killer, color) = owned(killer, color);
            Cause::Trail { killer, color }
        }
        wire::KillCause::Shot { killer, color } => {
            let (killer, color) = owned(killer, color);
            Cause::Shot { killer, color }
        }
        wire::KillCause::Splat { killer, color } => {
            let (killer, color) = owned(killer, color);
            Cause::Splat { killer, color }
        }
    }
}

pub(crate) fn cause_out(cause: &Cause) -> wire::KillCause {
    match cause.clone() {
        Cause::Wall => wire::KillCause::Wall,
        Cause::OwnTrail => wire::KillCause::OwnTrail,
        Cause::Trail { killer, color } => wire::KillCause::Trail { killer, color },
        Cause::Shot { killer, color } => wire::KillCause::Shot { killer, color },
        Cause::Splat { killer, color } => wire::KillCause::Splat { killer, color },
    }
}

/// The feed's line of a kill event; `None` for another event.
pub fn kill_line(event: &Event) -> Option<wire::KillLine> {
    let Event::Kill {
        name,
        color,
        cause: of,
        ..
    } = event
    else {
        return None;
    };
    Some(wire::KillLine {
        victim: name.clone(),
        victim_color: *color,
        cause: cause_out(of),
    })
}

/// The kill event of a feed line, with the players' keys when known.
pub fn kill_event(
    line: &wire::KillLine,
    victim: Option<PlayerKey>,
    killer: Option<PlayerKey>,
) -> Event {
    Event::Kill {
        victim,
        killer,
        name: line.victim.clone(),
        color: line.victim_color,
        cause: cause(&line.cause),
    }
}

/// The event of a shot.
pub fn shot_event(shot: &wire::ShotFired) -> Event {
    Event::Shot {
        origin: shot.origin.to_array(),
        end: shot.end.to_array(),
        color: shot.color,
        hit: match shot.hit {
            wire::ShotHitKind::Nothing => Hit::Nothing,
            wire::ShotHitKind::Floor => Hit::Floor,
            wire::ShotHitKind::Wall => Hit::Wall,
            wire::ShotHitKind::Trail => Hit::Trail,
            wire::ShotHitKind::Rider => Hit::Rider,
            wire::ShotHitKind::Soldier => Hit::Soldier,
        },
    }
}

/// The shot of a shot event, as tracers take it; `None` for another event.
pub fn shot_fired(event: &Event) -> Option<wire::ShotFired> {
    let Event::Shot {
        origin,
        end,
        color,
        hit,
    } = *event
    else {
        return None;
    };
    Some(wire::ShotFired {
        origin: origin.into(),
        end: end.into(),
        color,
        hit: match hit {
            Hit::Nothing => wire::ShotHitKind::Nothing,
            Hit::Floor => wire::ShotHitKind::Floor,
            Hit::Wall => wire::ShotHitKind::Wall,
            Hit::Trail => wire::ShotHitKind::Trail,
            Hit::Rider => wire::ShotHitKind::Rider,
            Hit::Soldier => wire::ShotHitKind::Soldier,
        },
    })
}

/// The client's verdict on a turn, as the file says it.
pub fn verdict(outcome: wire::TurnOutcome) -> Verdict {
    use wire::TurnRejectReason as Reason;
    match outcome {
        wire::TurnOutcome::Applied { server_tick } => Verdict::Applied { server_tick },
        wire::TurnOutcome::Rejected { reason } => Verdict::Rejected(match reason {
            Reason::StaleLife => TurnRefusal::StaleLife,
            Reason::NotAlive => TurnRefusal::NotAlive,
            Reason::QueueFull => TurnRefusal::QueueFull,
            Reason::TooFarAhead => TurnRefusal::TooFarAhead,
            Reason::TooLate => TurnRefusal::TooLate,
            Reason::NotEligible => TurnRefusal::NotEligible,
            Reason::TooSoon => TurnRefusal::TooSoon,
        }),
    }
}

/// The entry of a re-simulated tick of the own rider.
pub fn replayed_entry(
    tick: u32,
    pose: &shared::Pose,
    life: &shared::Life,
    own: Option<&shared::Drive>,
    held: &shared::PlayerInput,
) -> NetEntry {
    NetEntry::Replayed {
        tick,
        x: pose.position.x,
        y: pose.position.y,
        heading: heading(pose.heading),
        alive: life.alive,
        drive: own.map(drive),
        input: input(held),
    }
}

/// The entry of a rider's state as the server sent it.
pub fn received_entry(tick: u32, player: PlayerKey, pose: &shared::Pose, alive: bool) -> NetEntry {
    NetEntry::Received {
        tick,
        player,
        x: pose.position.x,
        y: pose.position.y,
        heading: heading(pose.heading),
        alive,
    }
}
