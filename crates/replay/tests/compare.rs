//! Which entry each timeline shows at a playhead, on two tracks written by
//! hand: the client simulates 4 ticks behind the server, draws the opponent 6
//! behind and has its states 3 behind. A rider's `x` is the tick it is at, so
//! a ghost shows which state it took.

// Test crate: unwraps are fine here.
#![allow(clippy::unwrap_used)]

use citronad_replay::{
    At, Compare, Drive, Frame, Ghost, GhostKind, Input, Kind, LaneKind, NetEntry, PlayerInfo,
    PlayerKey, PlayerState, ProblemKind, Replay, RiderState, Summary, TurnRefusal, Verdict, View,
    Writer,
};

const ME: PlayerKey = PlayerKey(0);
const FOE: PlayerKey = PlayerKey(1);
const HOLD: u32 = 5;
const RECORDS: u32 = 40;
/// The record whose rollback re-simulated the ticks before it.
const ROLLBACK_AT: u32 = 10;
/// The record from which the client numbers its ticks 2 earlier.
const RESYNC_AT: u32 = 20;

/// The client's tick at record `i`.
fn tick(i: u32) -> u32 {
    if i < RESYNC_AT { 100 + i } else { 98 + i }
}

fn server(i: u32) -> u32 {
    104 + i
}

fn frame(mine: (f64, f64), foe: f64) -> Frame {
    let player = |name: &str, (x, y): (f64, f64), own: bool| PlayerState {
        info: PlayerInfo {
            id: name.to_owned(),
            name: name.to_owned(),
            ..PlayerInfo::default()
        },
        rider: Some(RiderState {
            x,
            y,
            alive: true,
            drive: own.then(Drive::default),
            trail: vec![[0.0, y]],
            ..RiderState::default()
        }),
        ..PlayerState::default()
    };
    let mut frame = Frame::default();
    frame.players.insert(ME, player("human-1", mine, true));
    frame
        .players
        .insert(FOE, player("bot-1", (foe, 50.0), false));
    frame
}

fn finish(writer: Writer, kind: Kind) -> Replay {
    Replay::open(writer.finish(Summary {
        match_id: 7,
        kind,
        tick_hz: 60.0,
        ..Summary::default()
    }))
    .unwrap()
}

/// The server's track of ticks 100 to 150; it ran turn 0 one tick late.
fn truth() -> Replay {
    let mut writer = Writer::new(60.0);
    for t in 100..=150u32 {
        let net = if t == 117 {
            vec![NetEntry::ServerTurn {
                player: ME,
                seq: 0,
                verdict: Verdict::Applied { server_tick: 117 },
            }]
        } else {
            Vec::new()
        };
        let at = f64::from(t);
        writer.push(t, u64::from(t), frame((at, 0.0), at), Vec::new(), net);
    }
    finish(writer, Kind::Truth)
}

fn client() -> Replay {
    let mut writer = Writer::new(60.0);
    for i in 0..RECORDS {
        let mut net = Vec::new();
        // The rollback moves the already predicted ticks 107 to 109 by 1.
        if i == ROLLBACK_AT {
            for t in 107..=109 {
                net.push(NetEntry::Replayed {
                    tick: t,
                    x: f64::from(t),
                    y: 1.0,
                    heading: 0,
                    alive: true,
                    drive: None,
                    input: Input::default(),
                });
            }
            net.push(NetEntry::Rollback { from: 107, to: 109 });
        }
        if i == RESYNC_AT {
            net.push(NetEntry::Resync { delta: -2 });
        }
        if i == 5 {
            net.push(NetEntry::TurnSent {
                seq: 0,
                tick: 116,
                left: true,
            });
            net.push(NetEntry::TurnSent {
                seq: 1,
                tick: 130,
                left: false,
            });
        }
        if i == 30 {
            net.push(NetEntry::TurnVerdict {
                seq: 1,
                verdict: Verdict::Rejected(TurnRefusal::TooLate),
            });
        }
        let arrived = server(i) - 3;
        net.push(NetEntry::Received {
            tick: arrived,
            player: FOE,
            x: f64::from(arrived),
            y: 50.0,
            heading: 0,
            alive: true,
        });
        net.push(NetEntry::Clock {
            server_tick: server(i),
            interpolation_tick: server(i) - 6,
            overstep: 0.0,
        });
        let mine = (f64::from(tick(i)), 0.0);
        let foe = f64::from(server(i) - 6);
        writer.push(tick(i), u64::from(i), frame(mine, foe), Vec::new(), net);
    }
    finish(writer, Kind::Client)
}

fn both() -> Compare {
    Compare::new(client(), Some(&truth())).unwrap()
}

fn ghost(ghosts: &[Ghost], kind: GhostKind) -> Option<(u32, f32, f32)> {
    ghosts
        .iter()
        .find(|g| g.kind == kind)
        .map(|g| (g.tick, g.head.x, g.head.y))
}

#[test]
fn a_moment_shows_what_each_side_had_then() {
    let sample = both().sample(At::Server(108), View::Moment, HOLD);
    // Record 4: the server is at 108.
    let lane = |kind| {
        let lane = sample.lane(kind);
        (lane.tick.unwrap(), lane.offset.unwrap())
    };
    assert_eq!(lane(LaneKind::Server), (108, 0.0));
    assert_eq!(lane(LaneKind::Predicted), (104, -4.0));
    assert_eq!(lane(LaneKind::Drawn), (102, -6.0));
    assert_eq!(lane(LaneKind::Received), (105, -3.0));
    let ghosts = &sample.ghosts;
    assert_eq!(ghost(ghosts, GhostKind::Predicted), Some((104, 104.0, 0.0)));
    assert_eq!(ghost(ghosts, GhostKind::Drawn), Some((102, 102.0, 50.0)));
    assert_eq!(ghost(ghosts, GhostKind::Received), Some((105, 105.0, 50.0)));
    assert_eq!(ghost(ghosts, GhostKind::Replaced), None);
    // A ghost's trail ends at its head.
    for g in ghosts {
        assert_eq!(g.trail.last(), Some(&g.head));
    }
}

#[test]
fn a_rollback_shows_before_and_after_for_a_while() {
    let mut compare = both();
    let at = |i| At::Server(server(i));
    let before = compare.sample(at(ROLLBACK_AT - 1), View::Moment, HOLD);
    assert_eq!(ghost(&before.ghosts, GhostKind::Replaced), None);
    let held = compare.sample(at(ROLLBACK_AT + HOLD), View::Moment, HOLD);
    let replaced = ghost(&held.ghosts, GhostKind::Replaced);
    let corrected = ghost(&held.ghosts, GhostKind::Corrected);
    assert_eq!(replaced, Some((109, 109.0, 0.0)));
    assert_eq!(corrected, Some((109, 109.0, 1.0)));
    let after = compare.sample(at(ROLLBACK_AT + HOLD + 1), View::Moment, HOLD);
    assert_eq!(ghost(&after.ghosts, GhostKind::Replaced), None);
    let tick_view = compare.sample(At::Server(108), View::Tick, HOLD);
    assert_eq!(
        ghost(&tick_view.ghosts, GhostKind::Predicted),
        Some((108, 108.0, 1.0))
    );
    assert_eq!(
        ghost(&tick_view.ghosts, GhostKind::Replaced),
        Some((108, 108.0, 0.0))
    );
}

#[test]
fn a_tick_shows_every_side_at_that_tick() {
    let sample = both().sample(At::Server(125), View::Tick, HOLD);
    for kind in LaneKind::ALL {
        assert_eq!(sample.lane(kind).tick, Some(125), "{kind:?}");
    }
    // Received 3 ticks after the server ran it, drawn 6 after, predicted
    // (renumbered: record 27) 6 after.
    assert_eq!(sample.lane(LaneKind::Received).offset, Some(3.0));
    assert_eq!(sample.lane(LaneKind::Drawn).offset, Some(6.0));
    assert_eq!(sample.lane(LaneKind::Predicted).offset, Some(6.0));
    for g in &sample.ghosts {
        assert_eq!(g.head.x, 125.0, "{:?}", g.kind);
    }
}

#[test]
fn a_resync_leaves_the_later_of_two_ticks_of_one_number() {
    // Ticks 118 and 119 are simulated before and after the renumbering.
    let mut compare = both();
    let sample = compare.sample(At::Server(server(RESYNC_AT)), View::Moment, HOLD);
    assert_eq!(sample.lane(LaneKind::Predicted).tick, Some(118));
    assert_eq!(sample.lane(LaneKind::Predicted).offset, Some(-6.0));
}

#[test]
fn nothing_is_shown_outside_the_client_track() {
    let mut compare = both();
    for tick in [101, 150] {
        let sample = compare.sample(At::Server(tick), View::Moment, HOLD);
        assert_eq!(sample.lane(LaneKind::Server).tick, Some(tick));
        assert_eq!(sample.lane(LaneKind::Predicted).tick, None);
        assert_eq!(sample.lane(LaneKind::Received).tick, None);
        assert!(sample.ghosts.is_empty());
    }
}

#[test]
fn problems_are_listed_in_the_order_they_happened() {
    let compare = both();
    let kinds: Vec<_> = compare.problems().iter().map(|p| p.kind).collect();
    // The server's list wins over what the client heard (turn 1).
    assert!(
        matches!(
            kinds[..],
            [
                ProblemKind::Rollback {
                    from: 107,
                    to: 109,
                    ..
                },
                ProblemKind::LateTurn {
                    seq: 0,
                    stamped: 116,
                    applied: 117
                },
                ProblemKind::Resync { delta: -2 },
            ]
        ),
        "{kinds:?}"
    );
}

#[test]
fn a_client_track_alone_has_no_server_riders() {
    let mut compare = Compare::new(client(), None).unwrap();
    assert!(!compare.has_truth());
    let sample = compare.sample(At::Record(4), View::Moment, HOLD);
    assert_eq!(sample.lane(LaneKind::Server).tick, Some(108));
    assert_eq!(sample.lane(LaneKind::Predicted).tick, Some(104));
    // Only the verdicts the client heard.
    assert!(
        compare
            .problems()
            .iter()
            .any(|p| matches!(p.kind, ProblemKind::RejectedTurn { seq: 1, .. }))
    );
}
