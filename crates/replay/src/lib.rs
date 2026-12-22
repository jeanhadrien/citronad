//! Replays: what a match looked like, tick by tick, in a file of its own
//! types (a protocol change does not break old files).
//!
//! - [`Writer`] turns one [`Frame`] per tick into a file; [`Replay`] reads it.
//! - [`Capture`] reads a [`Frame`] from a world; [`TruthRecorder`] records the
//!   matches of whoever runs the real sim.
//! - [`Playback`] puts a tick of a replay into a world, as components.
//! - [`Compare`] reads a match's two tracks side by side (netcode debugging).
//!
//! No disk, no network, no clock: the runner brings the bytes, the match id
//! and the date.

mod bounds;
mod capture;
mod change;
mod compare;
mod convert;
mod file;
mod frame;
mod playback;
mod reader;
mod truth;
mod writer;

pub use bounds::{END_TAIL_SECS, MatchBounds, MatchSignal};
pub use capture::{Capture, Knowledge};
pub use compare::{
    At, Compare, Ghost, GhostKind, Lane, LaneKind, Problem, ProblemKind, Sample, View,
};
pub use convert::{
    kill_event, kill_line, phase, received_entry, replayed_entry, shot_event, shot_fired, verdict,
};
pub use file::{
    Error, FORMAT_VERSION, Kind, MAX_FILE_BYTES, MAX_REPLAY_BYTES, RiderSummary, Summary,
    read_summary,
};
pub use frame::*;
pub use playback::{DriveUnknown, Playback, ReplayEntity};
pub use reader::{Cursor, Marker, MarkerKind, Replay};
pub use truth::{MatchStamp, TruthRecorder};
pub use writer::Writer;
