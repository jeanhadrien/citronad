//! Frames in, file out. Holds compressed chunks only, up to
//! [`MAX_REPLAY_BYTES`](crate::MAX_REPLAY_BYTES).

use std::collections::{BTreeMap, VecDeque};

use crate::change::diff;
use crate::file::*;
use crate::frame::*;

struct Chunk {
    records: u32,
    raw_len: u32,
    bytes: Vec<u8>,
}

pub struct Writer {
    previous: Frame,
    /// The open chunk, serialized.
    open: Vec<u8>,
    open_records: u32,
    chunks: VecDeque<Chunk>,
    stored: usize,
    /// Unpacked size of the closed chunks.
    raw: usize,
    max_bytes: usize,
    per_chunk: u32,
    trimmed: bool,
    riders: BTreeMap<PlayerKey, RiderSummary>,
}

impl Writer {
    pub fn new(tick_hz: f64) -> Self {
        Self::with_limit(tick_hz, MAX_REPLAY_BYTES)
    }

    pub fn with_limit(tick_hz: f64, max_bytes: usize) -> Self {
        let per_chunk = ((tick_hz * KEYFRAME_SECS) as u32).clamp(1, MAX_CHUNK_RECORDS);
        Self {
            previous: Frame::default(),
            open: Vec::new(),
            open_records: 0,
            chunks: VecDeque::new(),
            stored: 0,
            raw: 0,
            max_bytes,
            per_chunk,
            trimmed: false,
            riders: BTreeMap::new(),
        }
    }

    /// Ticks kept so far.
    pub fn len(&self) -> u32 {
        self.chunks.iter().map(|c| c.records).sum::<u32>() + self.open_records
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Record one tick. `at` is microseconds since the recording began.
    pub fn push(
        &mut self,
        tick: u32,
        at: u64,
        frame: Frame,
        events: Vec<Event>,
        net: Vec<NetEntry>,
    ) {
        for (&key, player) in &frame.players {
            if player.rider.is_some()
                && (self.riders.len() < MAX_SUMMARY_RIDERS || self.riders.contains_key(&key))
            {
                let summary = RiderSummary {
                    name: player.info.name.clone(),
                    color: player.info.color,
                };
                self.riders.insert(key, summary);
            }
        }
        let mut changes = Vec::new();
        diff(&self.previous, &frame, &mut changes);
        self.previous = frame;
        let record = StoredRecord {
            tick,
            at,
            changes,
            events,
            net,
        };
        match postcard::to_extend(&record, std::mem::take(&mut self.open)) {
            Ok(open) => {
                self.open = open;
                self.open_records += 1;
            }
            Err(error) => {
                // Serializing our own types into a Vec does not fail; if it
                // ever does, the chunk is lost and the next starts clean.
                tracing::warn!(%error, "Replay: tick not recorded");
                self.open_records = 0;
                self.previous = Frame::default();
                return;
            }
        }
        if self.open_records >= self.per_chunk || self.open.len() >= MAX_CHUNK_RAW_BYTES / 4 {
            self.close_chunk();
        }
    }

    fn close_chunk(&mut self) {
        if self.open_records == 0 {
            return;
        }
        let bytes = lz4_flex::block::compress(&self.open);
        self.stored += bytes.len();
        self.raw += self.open.len();
        self.chunks.push_back(Chunk {
            records: self.open_records,
            raw_len: self.open.len() as u32,
            bytes,
        });
        while (self.stored > self.max_bytes || self.raw > MAX_RAW_BYTES) && self.chunks.len() > 1 {
            if let Some(old) = self.chunks.pop_front() {
                self.stored -= old.bytes.len();
                self.raw -= old.raw_len as usize;
                self.trimmed = true;
            }
        }
        self.open.clear();
        self.open_records = 0;
        // The next chunk starts from nothing: a keyframe.
        self.previous = Frame::default();
    }

    /// The file. `summary` brings what the writer cannot know; the tick count,
    /// the riders and `trimmed` are filled here.
    pub fn finish(mut self, mut summary: Summary) -> Vec<u8> {
        self.close_chunk();
        summary.ticks = self.len();
        summary.trimmed = self.trimmed;
        summary.riders = self.riders.into_values().collect();
        let header = postcard::to_allocvec(&summary).unwrap_or_default();
        let mut out = Vec::with_capacity(10 + header.len() + self.stored + 12 * self.chunks.len());
        out.extend(MAGIC);
        out.extend(FORMAT_VERSION.to_le_bytes());
        out.extend((header.len() as u32).to_le_bytes());
        out.extend(header);
        for chunk in self.chunks {
            out.extend(chunk.records.to_le_bytes());
            out.extend(chunk.raw_len.to_le_bytes());
            out.extend((chunk.bytes.len() as u32).to_le_bytes());
            out.extend(chunk.bytes);
        }
        out
    }
}
