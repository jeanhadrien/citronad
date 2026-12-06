//! The music bed, streamed: a long track is never held whole in memory (a
//! sampler decodes all of it first: 838 MB for 36 minutes). Chunks of the file
//! come from [`platform::read_asset_range`] (the file natively, HTTP Range
//! requests in the browser), symphonia decodes them a packet at a time in
//! `Update`, and a resampling channel carries the frames to [`StreamNode`] on
//! the audio thread. The node feeds the music pool's bus, like the stems,
//! through [`BedVolume`], which the director sets.
//!
//! While the bed is silent (a round, Music at 0, mute) the node stops reading:
//! the channel fills, decoding and fetching stop, and the track goes on where
//! it stopped. At its end it starts again.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bevy::platform::cell::SyncCell;
use bevy::prelude::*;
use bevy_seedling::context::SampleRate;
use bevy_seedling::firewheel::channel_config::{ChannelConfig, ChannelCount};
use bevy_seedling::firewheel::node::{
    AudioNode, AudioNodeInfo, AudioNodeProcessor, ConstructProcessorContext, EmptyConfig,
    NodeError, ProcBuffers, ProcExtra, ProcInfo, ProcessStatus,
};
use bevy_seedling::prelude::*;
use fixed_resample::audioadapter_buffers::direct::SequentialSliceOfSlices;
use fixed_resample::{ResamplingChannelConfig, ResamplingCons, ResamplingProd, resampling_channel};
use symphonia::core::audio::{Audio, AudioBuffer};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use tracing::{debug, info, warn};

use super::Bus;
use super::bank::{AUDIO_DIR, Bank};
use client_core::platform::{self, AssetRange};

// Sizes of buffers and requests: structural (memory, request count, the audio
// thread's margin), not a feel to tune, so plain consts.

/// Bytes per request: about 15 s of a 133 kbps track.
const CHUNK_BYTES: u64 = 256 * 1024;
/// Fetched bytes kept ahead of the decoder.
const AHEAD_BYTES: usize = 2 * CHUNK_BYTES as usize;
/// Bytes that must have arrived past the decoder before it reads a packet
/// (unless the whole file has): more than an Ogg page (64 KiB) plus
/// symphonia's read-ahead (64 KiB), so a read never meets the end of what
/// has arrived, which symphonia would take for the end of the file.
const MIN_READ_BYTES: usize = 192 * 1024;
/// Decoded audio waiting for the audio thread: it covers a stalled frame.
const BUFFER_SECS: f64 = 4.0;
/// How far the audio thread reads behind the decoder.
const LATENCY_SECS: f64 = 1.0;
/// Audio decoded per frame at most, so a fill spreads over frames; a slow
/// frame gets twice its own length, so the decoder keeps up at any frame rate.
const DECODE_SECS_PER_FRAME: f64 = 0.25;
/// Silence that pauses the stream: longer than a volume node's smoothing, so
/// a fade to zero is heard to its end.
const PAUSE_AFTER_SECS: f64 = 0.1;
/// Room the channel must have for one more packet (a Vorbis packet is at
/// most 4096 frames; other codecs, 8192).
const PACKET_FRAMES: usize = 8192;
/// Wait before asking again for a chunk that failed.
const RETRY_SECS: f64 = 5.0;

/// The bed's volume node, between the stream and the music bus.
#[derive(Component)]
pub(super) struct BedVolume;

/// The bed being streamed, if the bank names one.
#[derive(Resource, Default)]
pub(super) struct BedStream(Option<Stream>);

pub(super) fn add_stream(app: &mut App) {
    app.register_simple_node::<StreamNode>()
        .init_resource::<BedStream>();
}

pub(super) struct Stream {
    file: String,
    /// Bytes that arrived and the decoder has not read yet.
    fetched: Arc<Mutex<VecDeque<u8>>>,
    /// Where a request in flight leaves its answer.
    answer: Arc<Mutex<Option<Result<AssetRange, String>>>>,
    in_flight: bool,
    retry_at: f64,
    /// The next byte to ask for, and the file's length once known.
    next: u64,
    total: Option<u64>,
    /// Bytes that must have arrived before the headers are read: grows when
    /// they did not fit (cover art in the comments, say).
    open_bytes: usize,
    decoding: Option<Decoding>,
    output: Option<Output>,
    /// When the bed went silent, while it is.
    silent_since: Option<f64>,
    /// A fault that only another file fixes: nothing more is tried.
    broken: bool,
}

struct Decoding {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    rate: u32,
    buffer: Option<AudioBuffer<f32>>,
}

struct Output {
    /// Only this system touches it (`SyncCell`: the producer is not `Sync`).
    channel: SyncCell<ResamplingProd<f32>>,
    paused: Arc<AtomicBool>,
    /// The stream node and its volume node.
    nodes: [Entity; 2],
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Stream {
    fn new(file: String) -> Self {
        Self {
            file,
            fetched: Arc::default(),
            answer: Arc::default(),
            in_flight: false,
            retry_at: 0.0,
            next: 0,
            total: None,
            open_bytes: MIN_READ_BYTES,
            decoding: None,
            output: None,
            silent_since: None,
            broken: false,
        }
    }

    fn path(&self) -> String {
        format!("{AUDIO_DIR}/{}", self.file)
    }

    /// Every byte of the file has been fetched.
    fn fetched_all(&self) -> bool {
        self.total.is_some_and(|total| self.next >= total)
    }

    /// At least `bytes` have arrived past the decoder, or the whole file has.
    fn arrived(&self, bytes: usize) -> bool {
        self.fetched_all() || lock(&self.fetched).len() >= bytes
    }

    /// The decoder may read: enough has arrived past it.
    fn readable(&self) -> bool {
        self.arrived(MIN_READ_BYTES)
    }

    fn receive(&mut self, now: f64) {
        let Some(answer) = lock(&self.answer).take() else {
            return;
        };
        self.in_flight = false;
        match answer {
            Ok(range) if range.bytes.is_empty() && range.total > self.next => {
                warn!(file = %self.file, "Music bed: an empty chunk; retrying");
                self.retry_at = now + RETRY_SECS;
            }
            Ok(range) => {
                self.next += range.bytes.len() as u64;
                self.total = Some(range.total);
                lock(&self.fetched).extend(range.bytes);
            }
            Err(err) => {
                warn!(file = %self.file, "Music bed: a chunk failed, retrying: {err}");
                self.retry_at = now + RETRY_SECS;
            }
        }
    }

    fn fetch(&mut self, now: f64) {
        if self.in_flight
            || now < self.retry_at
            || self.fetched_all()
            || lock(&self.fetched).len() >= AHEAD_BYTES.max(self.open_bytes)
        {
            return;
        }
        self.in_flight = true;
        let answer = Arc::clone(&self.answer);
        platform::read_asset_range(&self.path(), self.next, CHUNK_BYTES, move |result| {
            *lock(&answer) = Some(result);
        });
    }

    /// Read the headers and make the decoder.
    fn open(&mut self) -> Result<(), String> {
        let source = Fetched {
            bytes: Arc::clone(&self.fetched),
            total: self.total,
        };
        let stream = MediaSourceStream::new(Box::new(source), Default::default());
        let mut hint = Hint::new();
        if let Some(extension) = std::path::Path::new(&self.file).extension() {
            hint.with_extension(&extension.to_string_lossy());
        }
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                stream,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|err| err.to_string())?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or("no audio track")?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or("no audio codec")?;
        let rate = params.sample_rate.ok_or("no sample rate")?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|err| err.to_string())?;
        let track = track.id;
        self.decoding = Some(Decoding {
            format,
            decoder,
            track,
            rate,
            buffer: None,
        });
        Ok(())
    }

    /// The channel to the audio thread, and the stream and volume nodes into
    /// the music bus.
    fn connect(&mut self, out_rate: u32, music_bus: Entity, commands: &mut Commands) {
        let Some(decoding) = &self.decoding else {
            return;
        };
        let config = ResamplingChannelConfig {
            latency_seconds: LATENCY_SECS,
            capacity_seconds: BUFFER_SECS,
            // The decoder only pushes what fits.
            overflow_autocorrect_percent_threshold: None,
            ..default()
        };
        let (channel, feed) = resampling_channel(2, decoding.rate, out_rate, false, config);
        let paused = Arc::new(AtomicBool::new(true));
        let volume = commands
            .spawn((
                BedVolume,
                VolumeNode {
                    volume: Volume::SILENT,
                    ..default()
                },
            ))
            .id();
        commands.entity(volume).connect(music_bus);
        let node = commands
            .spawn(StreamNode {
                feed: Arc::new(Mutex::new(Some(feed))),
                paused: Arc::clone(&paused),
            })
            .id();
        commands.entity(node).connect(volume);
        self.output = Some(Output {
            channel: SyncCell::new(channel),
            paused,
            nodes: [node, volume],
        });
    }

    /// Decode what the channel has room for, within this frame's budget
    /// (`frame_secs`: the frame's length).
    fn decode(&mut self, frame_secs: f64) -> Result<(), String> {
        let mut budget = 0;
        if let Some(decoding) = &self.decoding {
            let secs = DECODE_SECS_PER_FRAME.max(2.0 * frame_secs);
            budget = (secs * f64::from(decoding.rate)) as usize;
        }
        while budget > 0 && self.readable() {
            let fetched_all = self.fetched_all();
            let (Some(decoding), Some(output)) = (&mut self.decoding, &mut self.output) else {
                return Ok(());
            };
            if output.channel.get().available_frames() < PACKET_FRAMES {
                return Ok(());
            }
            let packet = match decoding.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) if fetched_all => {
                    self.restart_track();
                    return Ok(());
                }
                // Not at the end of the file: `readable` keeps this from happening.
                Ok(None) => return Err("the file ended early".into()),
                // A last page without its end-of-stream flag ends the track too.
                Err(DecodeError::IoError(err))
                    if fetched_all && err.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    self.restart_track();
                    return Ok(());
                }
                Err(err) => return Err(err.to_string()),
            };
            if packet.track_id != decoding.track {
                continue;
            }
            let decoded = match decoding.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                // A damaged packet: skip it, as symphonium does.
                Err(DecodeError::DecodeError(err)) => {
                    debug!("Music bed: a packet skipped: {err}");
                    continue;
                }
                Err(err) => return Err(err.to_string()),
            };
            let frames = decoded.frames();
            let buffer = decoding
                .buffer
                .get_or_insert_with(|| AudioBuffer::new(decoded.spec().clone(), frames));
            if buffer.capacity() < frames {
                *buffer = AudioBuffer::new(decoded.spec().clone(), frames);
            }
            buffer.resize_uninit(frames);
            decoded.copy_to(buffer);
            let planes: Vec<&[f32]> = buffer.iter_planes().collect();
            // Mono plays on both sides; channels past two are dropped.
            let (Some(&left), right) = (planes.first(), planes.get(1)) else {
                continue;
            };
            let stereo = [left, right.copied().unwrap_or(left)];
            let input = SequentialSliceOfSlices::new(&stereo, 2, frames)
                .map_err(|err| format!("{err:?}"))?;
            output.channel.get().push(&input, None, None);
            budget = budget.saturating_sub(frames.max(1));
        }
        Ok(())
    }

    /// Back to the start of the file: fetch it again and read new headers.
    fn rewind(&mut self) {
        lock(&self.fetched).clear();
        self.next = 0;
        self.decoding = None;
    }

    fn restart_track(&mut self) {
        info!(file = %self.file, "Music bed: the track starts again");
        self.rewind();
    }

    fn stop(self, commands: &mut Commands) {
        if let Some(output) = self.output {
            for node in output.nodes {
                commands.entity(node).despawn();
            }
        }
    }
}

/// Fetch, decode and feed the bed; pause it while it cannot be heard. A new
/// bed file restarts the stream; a broken one stays silent.
pub(super) fn stream_bed(
    time: Res<Time<Real>>,
    bank: Res<Bank>,
    rate: Option<Res<SampleRate>>,
    music_bus: Query<Entity, With<SamplerPool<MusicPool>>>,
    bed: Query<&VolumeNode, With<BedVolume>>,
    buses: Query<(&Bus, &VolumeNode), Without<BedVolume>>,
    main: Query<&VolumeNode, (With<MainBus>, Without<Bus>, Without<BedVolume>)>,
    mut stream: ResMut<BedStream>,
    mut commands: Commands,
) {
    let file = &bank.music.stems.bed;
    if stream.0.as_ref().is_some_and(|s| &s.file != file) {
        if let Some(old) = stream.0.take() {
            old.stop(&mut commands);
        }
        info!("Music bed changed: the stream restarts");
    }
    if file.is_empty() {
        return;
    }
    let stream = stream.0.get_or_insert_with(|| Stream::new(file.clone()));
    if stream.broken {
        return;
    }
    let now = time.elapsed_secs_f64();
    stream.receive(now);
    stream.fetch(now);
    if stream.decoding.is_none() {
        if !stream.arrived(stream.open_bytes) {
            return;
        }
        match stream.open() {
            Ok(()) => {}
            // The headers may go past what has arrived: read them again with more.
            Err(err) if !stream.fetched_all() => {
                debug!(file = %stream.file, "Music bed: headers not read yet, fetching more: {err}");
                stream.open_bytes *= 4;
                stream.rewind();
                return;
            }
            Err(err) => {
                warn!(file = %stream.file, "Music bed not playable, the bed stays silent: {err}");
                stream.broken = true;
                return;
            }
        }
    }
    if stream.output.is_none() {
        let (Some(rate), Ok(music_bus)) = (rate, music_bus.single()) else {
            return;
        };
        stream.connect(rate.get().get(), music_bus, &mut commands);
    }
    let heard = |node: &VolumeNode| node.volume.linear() > 0.0;
    let audible = bed.iter().any(heard)
        && main.iter().all(heard)
        && buses
            .iter()
            .any(|(bus, node)| *bus == Bus::Music && heard(node));
    stream.silent_since = if audible {
        None
    } else {
        stream.silent_since.or(Some(now))
    };
    let paused = stream
        .silent_since
        .is_some_and(|since| now - since >= PAUSE_AFTER_SECS);
    if let Some(output) = &stream.output {
        output.paused.store(paused, Ordering::Relaxed);
    }
    if let Err(err) = stream.decode(time.delta_secs_f64()) {
        warn!(file = %stream.file, "Music bed failed, the bed stays silent: {err}");
        stream.broken = true;
    }
}

/// The fetched bytes as symphonia's input: reads take them off the front.
struct Fetched {
    bytes: Arc<Mutex<VecDeque<u8>>>,
    total: Option<u64>,
}

impl io::Read for Fetched {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut bytes = lock(&self.bytes);
        let n = out.len().min(bytes.len());
        for (to, from) in out.iter_mut().zip(bytes.drain(..n)) {
            *to = from;
        }
        Ok(n)
    }
}

impl io::Seek for Fetched {
    fn seek(&mut self, _: io::SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl MediaSource for Fetched {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        self.total
    }
}

/// Plays what the decoder pushed into its channel; silence while paused or
/// before the channel has audio.
#[derive(Component, Clone)]
pub(super) struct StreamNode {
    /// The channel's reading end, taken by the processor when it is built.
    feed: Arc<Mutex<Option<ResamplingCons<f32>>>>,
    paused: Arc<AtomicBool>,
}

impl AudioNode for StreamNode {
    type Configuration = EmptyConfig;

    fn info(&self, _: &EmptyConfig) -> Result<AudioNodeInfo, NodeError> {
        Ok(AudioNodeInfo::new()
            .debug_name("music_stream")
            .channel_config(ChannelConfig {
                num_inputs: ChannelCount::ZERO,
                num_outputs: ChannelCount::STEREO,
            }))
    }

    // shortcut: a processor built again (the audio stream restarted) finds the
    // feed taken and stays silent, like the rest of the game after a lost device
    // (`docs/to_handle/audio.md`); upgrade by re-opening the stream on its rebuild.
    fn construct_processor(
        &self,
        _: &EmptyConfig,
        _: ConstructProcessorContext,
    ) -> Result<impl AudioNodeProcessor, NodeError> {
        Ok(StreamProcessor {
            feed: lock(&self.feed).take(),
            paused: Arc::clone(&self.paused),
        })
    }
}

struct StreamProcessor {
    feed: Option<ResamplingCons<f32>>,
    paused: Arc<AtomicBool>,
}

impl AudioNodeProcessor for StreamProcessor {
    fn process(
        &mut self,
        info: &ProcInfo,
        buffers: ProcBuffers,
        _: &mut ProcExtra,
    ) -> ProcessStatus {
        let Some(feed) = &mut self.feed else {
            return ProcessStatus::ClearAllOutputs;
        };
        if self.paused.load(Ordering::Relaxed) {
            return ProcessStatus::ClearAllOutputs;
        }
        let [left, right] = buffers.outputs else {
            return ProcessStatus::ClearAllOutputs;
        };
        let mut channels = [&mut left[..info.frames], &mut right[..info.frames]];
        let Ok(mut out) = SequentialSliceOfSlices::new_mut(&mut channels, 2, info.frames) else {
            return ProcessStatus::ClearAllOutputs;
        };
        feed.read(&mut out, None, None, false);
        ProcessStatus::OutputsModified
    }
}
