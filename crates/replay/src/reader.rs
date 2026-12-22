//! Reading a file. [`Replay::open`] checks every chunk once, so nothing fails
//! later; a [`Cursor`] then gives the state of any tick.

use std::ops::Range;

use crate::change::apply;
use crate::file::*;
use crate::frame::*;

struct Chunk {
    first: u32,
    records: u32,
    raw_len: u32,
    stored: Range<usize>,
}

/// A replay in memory: the file's bytes and where its chunks are. Ticks are
/// named by their index, `0..len()`.
pub struct Replay {
    bytes: Vec<u8>,
    chunks: Vec<Chunk>,
    summary: Summary,
    markers: Vec<Marker>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerKind {
    RoundStart(u32),
    RoundEnd(u32),
    Death(Option<PlayerKey>),
}

/// A place of interest on the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marker {
    pub index: u32,
    pub kind: MarkerKind,
}

fn take<'a>(bytes: &'a [u8], at: &mut usize, len: usize) -> Result<&'a [u8], Error> {
    let end = at.checked_add(len).ok_or(Error::Corrupt("cut short"))?;
    let slice = bytes.get(*at..end).ok_or(Error::Corrupt("cut short"))?;
    *at = end;
    Ok(slice)
}

fn take_u32(bytes: &[u8], at: &mut usize) -> Result<u32, Error> {
    let slice = take(bytes, at, 4)?;
    let four = slice.try_into().map_err(|_| Error::Corrupt("cut short"))?;
    Ok(u32::from_le_bytes(four))
}

fn decode(bytes: &[u8], chunk: &Chunk) -> Result<Vec<StoredRecord>, Error> {
    let stored = bytes
        .get(chunk.stored.clone())
        .ok_or(Error::Corrupt("cut short"))?;
    let raw = lz4_flex::block::decompress(stored, chunk.raw_len as usize)
        .map_err(|_| Error::Corrupt("chunk"))?;
    if raw.len() != chunk.raw_len as usize {
        return Err(Error::Corrupt("chunk length"));
    }
    let mut rest = raw.as_slice();
    let mut records = Vec::with_capacity(chunk.records as usize);
    for _ in 0..chunk.records {
        let (record, tail) =
            postcard::take_from_bytes(rest).map_err(|_| Error::Corrupt("record"))?;
        records.push(record);
        rest = tail;
    }
    if !rest.is_empty() {
        return Err(Error::Corrupt("bytes after the last record"));
    }
    Ok(records)
}

impl Replay {
    pub fn open(bytes: Vec<u8>) -> Result<Self, Error> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(Error::Corrupt("file too large"));
        }
        let summary = read_summary(bytes.as_slice())?;
        let mut at = 6;
        let header = take_u32(&bytes, &mut at)? as usize;
        take(&bytes, &mut at, header)?;
        let mut chunks = Vec::new();
        let mut first = 0u32;
        while at < bytes.len() {
            let records = take_u32(&bytes, &mut at)?;
            let raw_len = take_u32(&bytes, &mut at)?;
            let len = take_u32(&bytes, &mut at)? as usize;
            if records == 0 || records > MAX_CHUNK_RECORDS {
                return Err(Error::Corrupt("record count"));
            }
            if raw_len as usize > MAX_CHUNK_RAW_BYTES {
                return Err(Error::Corrupt("chunk too large"));
            }
            let start = at;
            take(&bytes, &mut at, len)?;
            chunks.push(Chunk {
                first,
                records,
                raw_len,
                stored: start..at,
            });
            first = first
                .checked_add(records)
                .ok_or(Error::Corrupt("record count"))?;
        }
        if first == 0 || first != summary.ticks {
            return Err(Error::Corrupt("tick count"));
        }
        let mut markers = Vec::new();
        let mut before: Option<(u32, Phase)> = None;
        for chunk in &chunks {
            let mut frame = Frame::default();
            for (offset, record) in decode(&bytes, chunk)?.iter().enumerate() {
                let index = chunk.first + offset as u32;
                for change in &record.changes {
                    apply(&mut frame, change).map_err(Error::Corrupt)?;
                }
                let now = frame.status.as_ref().map(|s| (s.round, s.phase));
                if let Some((round, phase)) = now
                    && before != now
                {
                    if phase == Phase::Playing {
                        markers.push(Marker {
                            index,
                            kind: MarkerKind::RoundStart(round),
                        });
                    } else if before.is_some_and(|(_, p)| p == Phase::Playing) {
                        markers.push(Marker {
                            index,
                            kind: MarkerKind::RoundEnd(round),
                        });
                    }
                }
                before = now;
                for event in &record.events {
                    if let Event::Kill { victim, .. } = event {
                        markers.push(Marker {
                            index,
                            kind: MarkerKind::Death(*victim),
                        });
                    }
                }
            }
        }
        Ok(Self {
            bytes,
            chunks,
            summary,
            markers,
        })
    }

    pub fn summary(&self) -> &Summary {
        &self.summary
    }

    pub fn len(&self) -> u32 {
        self.summary.ticks
    }

    /// Never: [`Self::open`] refuses a file without a tick.
    pub fn is_empty(&self) -> bool {
        self.summary.ticks == 0
    }

    /// Round starts and ends and deaths, in order.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// The whole file, as written.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// A cursor on the first tick.
    pub fn cursor(&self) -> Cursor {
        let mut cursor = Cursor::default();
        cursor.seek(self, 0);
        cursor
    }
}

/// A position in a replay with the state of that tick. Moving forward in a
/// chunk applies deltas; anything else restarts from the chunk's keyframe.
#[derive(Default)]
pub struct Cursor {
    chunk: Option<usize>,
    records: Vec<StoredRecord>,
    offset: usize,
    index: u32,
    frame: Frame,
}

impl Cursor {
    /// Go to `index` (the last tick when past the end).
    pub fn seek(&mut self, replay: &Replay, index: u32) {
        let index = index.min(replay.len().saturating_sub(1));
        let chunk = replay
            .chunks
            .partition_point(|c| c.first <= index)
            .saturating_sub(1);
        let Some(info) = replay.chunks.get(chunk) else {
            return;
        };
        let offset = (index - info.first) as usize;
        let restart = self.chunk != Some(chunk) || offset < self.offset;
        if self.chunk != Some(chunk) {
            // `open` decoded every chunk already.
            self.records = decode(&replay.bytes, info).unwrap_or_default();
            self.chunk = Some(chunk);
        }
        let from = if restart {
            self.frame = Frame::default();
            0
        } else {
            self.offset + 1
        };
        for record in self.records.iter().take(offset + 1).skip(from) {
            for change in &record.changes {
                // Checked by `open` too.
                let _ = apply(&mut self.frame, change);
            }
        }
        self.offset = offset;
        self.index = index;
    }

    pub fn index(&self) -> u32 {
        self.index
    }

    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    fn record(&self) -> Option<&StoredRecord> {
        self.records.get(self.offset)
    }

    /// The recording runner's tick number.
    pub fn tick(&self) -> u32 {
        self.record().map_or(0, |r| r.tick)
    }

    /// Microseconds since the recording began.
    pub fn at(&self) -> u64 {
        self.record().map_or(0, |r| r.at)
    }

    /// What happened once, on this tick.
    pub fn events(&self) -> &[Event] {
        self.record().map_or(&[], |r| &r.events)
    }

    /// The netcode entries of this record (client files).
    pub fn net(&self) -> &[NetEntry] {
        self.record().map_or(&[], |r| &r.net)
    }
}

