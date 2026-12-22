//! The file layout:
//!
//! ```text
//! "CTRP" | version u16 | summary length u32 | summary (postcard)
//! then chunks: records u32 | raw length u32 | stored length u32 | lz4 block
//! ```
//!
//! Integers are little endian. A chunk is about a second of records
//! (postcard, back to back), the first one a keyframe. The summary sits in
//! front so a listing reads a few hundred bytes. Every length is bounded
//! before anything is allocated: a file is untrusted input.

use std::io::Read;

use serde::{Deserialize, Serialize};

use crate::change::Change;
use crate::frame::{Event, NetEntry};

pub(crate) const MAGIC: [u8; 4] = *b"CTRP";
/// Bumped when a type of the file changes.
pub const FORMAT_VERSION: u16 = 2;
/// Format 1 is format 2 without the entries added at the end of `NetEntry`.
const OLDEST_VERSION: u16 = 1;
/// Seconds of records per chunk: the cost of a seek.
pub(crate) const KEYFRAME_SECS: f64 = 1.0;
/// Stored size past which a recording drops its oldest chunks: what bounds the
/// memory of an endless match, and a transfer.
pub const MAX_REPLAY_BYTES: usize = 32 * 1024 * 1024;
/// Largest file a reader takes.
pub const MAX_FILE_BYTES: usize = MAX_REPLAY_BYTES + 1024 * 1024;
pub(crate) const MAX_SUMMARY_BYTES: usize = 64 * 1024;
pub(crate) const MAX_CHUNK_RAW_BYTES: usize = 2 * 1024 * 1024;
/// Most records bytes, unpacked, in a whole file: what bounds the work of
/// opening one. A file may always unpack to [`RAW_FLOOR_BYTES`], and past that
/// to [`MAX_RATIO`] times its size, so a small file stays cheap.
pub(crate) const MAX_RAW_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const RAW_FLOOR_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_RATIO: usize = 16;
/// Most players, and zones, a tick holds at once.
pub(crate) const MAX_PRESENT: usize = 256;
/// Most corners of one trail.
pub(crate) const MAX_TRAIL_POINTS: usize = 16 * 1024;
/// Most trail corners moved while opening a file: a change costs as much as
/// the trail it shortens is long.
pub(crate) const MAX_APPLY_WORK: usize = 500_000_000;
pub(crate) const MAX_CHUNK_RECORDS: u32 = 4096;
/// Most riders a summary names.
pub(crate) const MAX_SUMMARY_RIDERS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Not a replay file.
    NotAReplay,
    /// A format this build does not read.
    Version(u16),
    Corrupt(&'static str),
    Io(std::io::ErrorKind),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAReplay => write!(f, "not a replay file"),
            Self::Version(v) => write!(f, "replay format {v} is not readable by this build"),
            Self::Corrupt(what) => write!(f, "corrupt replay: {what}"),
            Self::Io(kind) => write!(f, "cannot read the replay: {kind}"),
        }
    }
}

impl std::error::Error for Error {}

/// Which side wrote the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Whoever ran the real sim: complete.
    #[default]
    Truth,
    /// What an online client believed.
    Client,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiderSummary {
    pub name: String,
    pub color: u32,
}

/// What a listing shows of a file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    /// Pairs the files of one match.
    pub match_id: u64,
    pub kind: Kind,
    /// Seconds since the Unix epoch, at the start of the recording.
    pub date: u64,
    pub ticks: u32,
    pub tick_hz: f64,
    /// The room's name, or its mode's.
    pub room: String,
    pub riders: Vec<RiderSummary>,
    /// The match winner; `None` for a draw or a match not over.
    pub winner: Option<String>,
    /// The recording reached the match's end.
    pub complete: bool,
    /// The oldest ticks were dropped ([`MAX_REPLAY_BYTES`]).
    pub trimmed: bool,
    /// The recording build's version and `PROTOCOL_ID`.
    pub game_version: String,
    pub build: u32,
}

impl Summary {
    pub fn duration_secs(&self) -> f64 {
        if self.tick_hz > 0.0 {
            f64::from(self.ticks) / self.tick_hz
        } else {
            0.0
        }
    }
}

/// One tick of a file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredRecord {
    pub tick: u32,
    /// Microseconds since the recording began.
    pub at: u64,
    pub changes: Vec<Change>,
    pub events: Vec<Event>,
    pub net: Vec<NetEntry>,
}

/// Read the summary alone, from the front of a file.
pub fn read_summary(mut from: impl Read) -> Result<Summary, Error> {
    let io = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => Error::Corrupt("cut short"),
        kind => Error::Io(kind),
    };
    let mut magic = [0; 4];
    from.read_exact(&mut magic).map_err(io)?;
    if magic != MAGIC {
        return Err(Error::NotAReplay);
    }
    let mut version = [0; 2];
    from.read_exact(&mut version).map_err(io)?;
    let version = u16::from_le_bytes(version);
    if !(OLDEST_VERSION..=FORMAT_VERSION).contains(&version) {
        return Err(Error::Version(version));
    }
    let mut len = [0; 4];
    from.read_exact(&mut len).map_err(io)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_SUMMARY_BYTES {
        return Err(Error::Corrupt("summary too large"));
    }
    let mut bytes = vec![0; len];
    from.read_exact(&mut bytes).map_err(io)?;
    postcard::from_bytes(&bytes).map_err(|_| Error::Corrupt("summary"))
}
