//! The server's side of the match. The match itself (`MatchState`,
//! `advance_match`, the status entity) lives in `game::round`; this module turns
//! what it reports ([`game::round::MatchEvent`]) and what the tick's deaths
//! were into the server's metrics. Normative rules: `docs/specs/gameplay/match.md`.

use bevy::prelude::*;
use shared::{DeathCause, DeathLog, RoundEnd};

use crate::stats::{label, metric};

use game::round::MatchEvent;

/// When the current round began, on the fixed clock (`metric::ROUND_DURATION`).
#[derive(Resource, Default)]
pub struct RoundClock(Option<f64>);

/// Count one death per record of this tick's log, by cause. Reads the log;
/// `game` drains it at the end of the tick.
pub fn count_deaths(deaths: Res<DeathLog>) {
    for death in &deaths.0 {
        let cause = match death.cause {
            DeathCause::Wall => "wall",
            DeathCause::OwnTrail => "own_trail",
            DeathCause::Trail(_) => "trail",
            DeathCause::Shot(_) => "shot",
            DeathCause::Splat(_) => "splat",
        };
        metrics::counter!(metric::DEATHS_TOTAL, label::CAUSE => cause).increment(1);
    }
}

/// Count what the match did this tick: matches begun, how rounds ended and how
/// long they were played. Runs after `advance_match`, in the same tick, so the
/// fixed clock reads what it did there.
pub fn count_match_events(
    mut events: MessageReader<MatchEvent>,
    time: Option<Res<Time<Fixed>>>,
    mut clock: ResMut<RoundClock>,
) {
    let now = time.map_or(0.0, |time| time.elapsed_secs_f64());
    for event in events.read() {
        match *event {
            MatchEvent::Started => {}
            MatchEvent::Begun { new_match, .. } => {
                if new_match {
                    metrics::counter!(metric::MATCH_TOTAL).increment(1);
                }
                clock.0 = Some(now);
            }
            MatchEvent::RoundOver { reason } => {
                let reason = match reason {
                    RoundEnd::LastStanding => "last_standing",
                    RoundEnd::TimeLimit => "time_limit",
                    RoundEnd::NoHumanLeft => "no_human_left",
                    RoundEnd::Rule => "rule",
                };
                metrics::counter!(metric::ROUND_END_TOTAL, label::REASON => reason).increment(1);
                if let Some(started) = clock.0.take() {
                    metrics::histogram!(metric::ROUND_DURATION).record(now - started);
                }
            }
        }
    }
}
