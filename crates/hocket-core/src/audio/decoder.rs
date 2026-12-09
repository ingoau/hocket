//! Symphonia decoding: opening sources, sample-accurate seeking, encoder
//! padding trims, and the per-source decode thread that fills a PCM queue
//! the engine drains.
//!
//! Gapless trimming: for MP3, Symphonia's decoder applies the LAME
//! delay/padding itself when its `gapless` option is set (it adds the
//! 529-sample decoder delay and honours the trims per packet). For AAC in MP4, Symphonia does not
//! read `iTunSMPB`, so the priming/padding is parsed here
//! ([`crate::audio::padding::parse_itunsmpb`]) and applied as frame trims.
//! Lossless formats carry exact frame counts and need nothing.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use symphonia::core::codecs::audio::well_known::{CODEC_ID_AAC, CODEC_ID_MP3};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions, CODEC_ID_NULL_AUDIO};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::{Hint, Probe};
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::{MetadataOptions, RawValue};
use symphonia::core::packet::Packet;
use symphonia::core::units::{Time, TimeBase};

use crate::audio::padding::{
    find_lame_header, parse_itunsmpb, parse_mp4_edit_list, LameInfo, Trim,
};

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("io: {0}")]
    Io(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("no audio track")]
    NoAudio,
    #[error("decode: {0}")]
    Decode(String),
    #[error("seek: {0}")]
    Seek(String),
}

impl From<std::io::Error> for DecodeError {
    fn from(e: std::io::Error) -> Self {
        DecodeError::Io(e.to_string())
    }
}

impl From<SymError> for DecodeError {
    fn from(e: SymError) -> Self {
        match e {
            SymError::IoError(io) => DecodeError::Io(io.to_string()),
            SymError::Unsupported(s) => DecodeError::Unsupported(s.to_string()),
            SymError::SeekError(k) => DecodeError::Seek(format!("{k:?}")),
            other => DecodeError::Decode(other.to_string()),
        }
    }
}

/// PCM format of a decoded stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub sample_rate: u32,
    pub channels: usize,
}

/// An opened, probed source ready to decode.
pub struct Opened {
    pub format: Box<dyn FormatReader>,
    pub decoder: Box<dyn AudioDecoder>,
    pub track_id: u32,
    pub spec: Spec,
    pub time_base: TimeBase,
    /// Total frames after trimming, when the container knows.
    pub duration_frames: Option<u64>,
    /// Trims this module applies itself (AAC); zero when Symphonia handles
    /// gapless (MP3) or there is nothing to trim.
    pub trim: Trim,
    /// LAME header of an MP3, for its ReplayGain fields.
    pub lame: Option<LameInfo>,
    /// Whether the decoder trims the packets' delay/padding (gapless MP3).
    gapless: bool,
    /// Raw frame index of presentation frame 0: the encoder delay when it
    /// is played (gapless off), else 0.
    origin: u64,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened")
            .field("track_id", &self.track_id)
            .field("spec", &self.spec)
            .field("trim", &self.trim)
            .finish()
    }
}

/// Open a local file.
pub fn open_file(path: &Path) -> Result<Opened, DecodeError> {
    let file = std::fs::File::open(path)?;
    let hint = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_string);
    open_media_source(Box::new(file), hint.as_deref(), None, true)
}

/// Open any seekable [`MediaSource`]. `extension` / `mime_type` hint the
/// probe; `gapless` enables padding trims.
pub fn open_media_source(
    mut source: Box<dyn MediaSource>,
    extension: Option<&str>,
    mime_type: Option<&str>,
    gapless: bool,
) -> Result<Opened, DecodeError> {
    // Peek the head for an MP3 LAME tag (or an MP4 edit list) before
    // Symphonia consumes it.
    let mut edit_list = None;
    let lame = if source.is_seekable() {
        let mut head = vec![0u8; 16 * 1024];
        let mut read = 0;
        while read < head.len() {
            match std::io::Read::read(&mut source, &mut head[read..]) {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
        std::io::Seek::seek(&mut source, std::io::SeekFrom::Start(0))?;
        edit_list = parse_mp4_edit_list(&head[..read]);
        find_lame_header(&head[..read])
    } else {
        None
    };
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(ext);
    }
    if let Some(mime) = mime_type {
        hint.mime_type(mime);
    }
    let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
    let mut format = probe().probe(
        &hint,
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;
    let track = format
        .tracks()
        .iter()
        .find(|t| {
            matches!(&t.codec_params, Some(CodecParameters::Audio(p)) if p.codec != CODEC_ID_NULL_AUDIO)
        })
        .ok_or(DecodeError::NoAudio)?;
    let track_id = track.id;
    let Some(CodecParameters::Audio(params)) = track.codec_params.clone() else {
        return Err(DecodeError::NoAudio);
    };
    let sample_rate = params
        .sample_rate
        .ok_or_else(|| DecodeError::Unsupported("unknown sample rate".into()))?;
    let channels = params.channels.as_ref().map(|c| c.count()).unwrap_or(2);
    let time_base = track
        .time_base
        .or_else(|| TimeBase::try_from_recip(sample_rate))
        .ok_or_else(|| DecodeError::Unsupported("zero sample rate".into()))?;
    let (delay, padding) = (track.delay, track.padding);
    // Symphonia timestamps the encoder delay (MP3, Ogg, CAF) before
    // presentation 0; it is played when the decoder doesn't trim it.
    let origin = if gapless {
        0
    } else {
        u64::from(delay.unwrap_or(0))
    };
    // Symphonia counts only the playable frames.
    let raw_frames = track.num_frames.map(|n| {
        if gapless {
            n
        } else {
            n + u64::from(delay.unwrap_or(0)) + u64::from(padding.unwrap_or(0))
        }
    });
    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default().gapless(gapless))?;
    // AAC priming/padding from iTunSMPB.
    let mut trim = Trim::default();
    let mut elst_frames: Option<u64> = None;
    if gapless && params.codec == CODEC_ID_AAC {
        let mut meta = format.metadata();
        meta.skip_to_latest();
        if let Some(rev) = meta.current() {
            for tag in &rev.media.tags {
                if tag.raw.key.to_ascii_lowercase().ends_with("itunsmpb") {
                    if let RawValue::String(s) = &tag.raw.value {
                        if let Some(p) = parse_itunsmpb(s) {
                            trim = p.trim_for_aac();
                        }
                    }
                }
            }
        }
        // Without the tag, an MP4 edit list (YouTube's AAC) says where the
        // presentation starts and how long it lasts.
        if trim == Trim::default() {
            if let Some(e) = edit_list {
                let (skip, frames) = e.frames(sample_rate);
                trim.skip_start = skip;
                elst_frames = frames;
            }
        }
        // Without either, trim at least the codec's known priming.
        if trim == Trim::default() {
            if let Some(d) = delay {
                trim.skip_start = d;
            }
        }
    }
    let duration_frames = elst_frames.or_else(|| {
        raw_frames.map(|n| {
            n.saturating_sub(u64::from(trim.skip_start))
                .saturating_sub(u64::from(trim.skip_end))
        })
    });
    let _ = CODEC_ID_MP3; // MP3 trims are Symphonia's job (see module docs).
    Ok(Opened {
        format,
        decoder,
        track_id,
        spec: Spec {
            sample_rate,
            channels,
        },
        time_base,
        duration_frames,
        trim,
        lame,
        gapless,
        origin,
    })
}

/// Symphonia's default probe without its trailing-tag readers (ID3v1,
/// APE): with those, every open of a seekable source first seeks to its end,
/// for a stream an extra range request before the first byte plays.
/// Leading ID3v2 tags are read as before.
fn probe() -> &'static Probe {
    use symphonia::default::{formats, meta};
    static PROBE: std::sync::LazyLock<Probe> = std::sync::LazyLock::new(|| {
        let mut probe = Probe::new();
        probe.register_format::<formats::AdtsReader<'_>>();
        probe.register_format::<formats::CafReader<'_>>();
        probe.register_format::<formats::FlacReader<'_>>();
        probe.register_format::<formats::IsoMp4Reader<'_>>();
        probe.register_format::<formats::MpaReader<'_>>();
        probe.register_format::<formats::AiffReader<'_>>();
        probe.register_format::<formats::WavReader<'_>>();
        probe.register_format::<formats::OggReader<'_>>();
        probe.register_format::<formats::MkvReader<'_>>();
        probe.register_metadata::<meta::Id3v2Reader<'_>>();
        probe
    });
    &PROBE
}

/// `ticks` of `tb` (a timestamp or a duration) as frames at `rate`, rounded.
fn ts_to_frames(tb: TimeBase, ticks: i64, rate: u32) -> i64 {
    let num = i128::from(ticks) * i128::from(tb.numer.get()) * i128::from(rate);
    let den = i128::from(tb.denom.get());
    ((num + num.signum() * den / 2) / den) as i64
}

/// The time of signed presentation frame `frame` at `rate`, rounded down
/// (an accurate seek then lands at or before it).
fn frames_to_time(frame: i64, rate: u32) -> Time {
    let nanos = (i128::from(frame) * 1_000_000_000).div_euclid(i128::from(rate));
    Time::try_from_nanos_i128(nanos).unwrap_or(Time::ZERO)
}

/// Decode a whole file, handing interleaved `f32` chunks to `sink`.
pub fn decode_file(path: &Path, mut sink: impl FnMut(Spec, &[f32])) -> Result<Spec, DecodeError> {
    let mut opened = open_file(path)?;
    let mut reader = PcmReader::new(&mut opened, 0)?;
    let spec = opened.spec;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = reader.next_chunk(&mut opened, &mut buf)?;
        if n == 0 {
            break;
        }
        sink(spec, &buf);
    }
    Ok(spec)
}

/// Pulls trimmed, sample-accurate PCM out of an [`Opened`] source.
struct PcmReader {
    /// Interleaved samples of the last decoded packet.
    samples: Vec<f32>,
    /// Whether a packet has been read since opening.
    started: bool,
    /// Raw stream frame index of the next decoded frame.
    raw_pos: u64,
    /// The raw frame a seek aims at.
    target: u64,
    /// Take `raw_pos` from the next packet's timestamp (after a seek).
    resync: bool,
    /// Frames still to drop for sample-accurate seeking.
    skip: u64,
    raw_end: Option<u64>,
    eof: bool,
}

impl PcmReader {
    /// Position `frame` is in trimmed frames.
    fn new(opened: &mut Opened, frame: u64) -> Result<Self, DecodeError> {
        let mut r = Self {
            samples: Vec::new(),
            started: false,
            raw_pos: 0,
            target: 0,
            resync: true,
            skip: 0,
            raw_end: None,
            eof: false,
        };
        r.raw_end = opened
            .duration_frames
            .map(|d| d + u64::from(opened.trim.skip_start));
        r.seek(opened, frame)?;
        Ok(r)
    }

    fn seek(&mut self, opened: &mut Opened, frame: u64) -> Result<(), DecodeError> {
        let rate = opened.spec.sample_rate;
        let raw_target = frame + u64::from(opened.trim.skip_start);
        self.eof = false;
        self.target = raw_target;
        // Where the next packet starts is read off its timestamp.
        self.resync = true;
        // Symphonia's timeline: presentation frame 0 is raw frame `origin`.
        let at = |raw: u64| frames_to_time(raw as i64 - opened.origin as i64, rate);
        if raw_target == 0 && !self.started {
            // Fresh start: no seek needed.
            return Ok(());
        }
        match opened.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: at(raw_target),
                track_id: Some(opened.track_id),
            },
        ) {
            Ok(_) => opened.decoder.reset(),
            Err(SymError::SeekError(k)) => {
                // Unseekable (unknown length): restart and skip forward.
                tracing::debug!(target: "hocket::audio::decoder", kind = ?k, "accurate seek unsupported, decoding forward");
                opened.format.seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time: at(0),
                        track_id: Some(opened.track_id),
                    },
                )?;
                opened.decoder.reset();
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    /// Where `packet`'s decoded frames start, as a raw frame index.
    fn packet_start(opened: &Opened, packet: &Packet) -> u64 {
        let rate = opened.spec.sample_rate;
        let mut pts = ts_to_frames(opened.time_base, packet.pts.get(), rate);
        if opened.gapless {
            // The decoder drops the trimmed head itself.
            pts += ts_to_frames(opened.time_base, packet.trim_start.get() as i64, rate);
        }
        (pts + opened.origin as i64).max(0) as u64
    }

    /// Append the next chunk of interleaved frames to `out`; returns frames
    /// appended, 0 at end of stream.
    fn next_chunk(
        &mut self,
        opened: &mut Opened,
        out: &mut Vec<f32>,
    ) -> Result<usize, DecodeError> {
        loop {
            if self.eof {
                return Ok(0);
            }
            let packet = match opened.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.eof = true;
                    return Ok(0);
                }
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    self.eof = true;
                    return Ok(0);
                }
                Err(SymError::ResetRequired) => {
                    opened.decoder.reset();
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id != opened.track_id {
                continue;
            }
            self.started = true;
            let decoded = match opened.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymError::DecodeError(msg)) => {
                    tracing::debug!(target: "hocket::audio::decoder", msg, "skipping corrupt packet");
                    continue;
                }
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    self.eof = true;
                    return Ok(0);
                }
                Err(e) => return Err(e.into()),
            };
            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }
            let channels = decoded.spec().channels().count();
            decoded.copy_to_vec_interleaved(&mut self.samples);
            // After a seek, and wherever the decoder trimmed a packet's head
            // (gapless), the packet's timestamp says where its frames start.
            if self.resync || (opened.gapless && !packet.trim_start.is_zero()) {
                self.raw_pos = Self::packet_start(opened, &packet);
                self.skip = self.target.saturating_sub(self.raw_pos);
                self.resync = false;
            }
            let mut samples = &self.samples[..];
            let mut start_frame = self.raw_pos;
            self.raw_pos += frames as u64;
            // Sample-accurate seek: drop what precedes the target.
            if self.skip > 0 {
                let drop = (self.skip as usize).min(frames);
                samples = &samples[drop * channels..];
                self.skip -= drop as u64;
                start_frame += drop as u64;
                if samples.is_empty() {
                    continue;
                }
            }
            // End trim.
            if let Some(end) = self.raw_end {
                let n = samples.len() / channels;
                if start_frame >= end {
                    self.eof = true;
                    return Ok(0);
                }
                let keep = ((end - start_frame) as usize).min(n);
                samples = &samples[..keep * channels];
                if keep < n {
                    self.eof = true;
                }
            }
            if samples.is_empty() {
                continue;
            }
            out.extend_from_slice(samples);
            return Ok(samples.len() / channels);
        }
    }
}

/// How long the decode thread sleeps on the command channel while its
/// queue is full or finished.
const IDLE_POLL: Duration = Duration::from_millis(10);

/// What the decode thread is told.
enum Cmd {
    /// Seek to a trimmed frame; bumps the queue generation so stale samples
    /// are discarded.
    Seek {
        frame: u64,
        generation: u32,
    },
    Stop,
}

struct QueueState {
    samples: VecDeque<f32>,
    /// Source frame index of the first sample in `samples`.
    head_frame: u64,
    generation: u32,
    eof: bool,
    error: Option<DecodeError>,
}

/// Bounded PCM queue between a decode thread and the engine.
pub struct PcmQueue {
    state: Mutex<QueueState>,
    channels: usize,
    capacity_samples: usize,
}

impl PcmQueue {
    fn new(channels: usize, capacity_frames: usize) -> Self {
        Self {
            state: Mutex::new(QueueState {
                samples: VecDeque::new(),
                head_frame: 0,
                generation: 0,
                eof: false,
                error: None,
            }),
            channels,
            capacity_samples: capacity_frames.max(1) * channels,
        }
    }

    /// Frames buffered.
    pub fn buffered_frames(&self) -> usize {
        self.state.lock().samples.len() / self.channels
    }

    pub fn capacity_frames(&self) -> usize {
        self.capacity_samples / self.channels
    }

    pub fn is_eof(&self) -> bool {
        let st = self.state.lock();
        st.eof && st.samples.is_empty()
    }

    /// Decoder finished (successfully) and everything has been consumed, or
    /// it failed.
    pub fn error(&self) -> Option<DecodeError> {
        self.state.lock().error.clone()
    }

    /// Source frame index of the next frame [`Self::pop`] returns.
    pub fn head_frame(&self) -> u64 {
        self.state.lock().head_frame
    }

    /// Consumer: take up to `frames` frames into `out`. Returns frames taken
    /// and the source frame index of the first one.
    pub fn pop(&self, frames: usize, out: &mut Vec<f32>) -> (usize, u64) {
        let mut st = self.state.lock();
        let n = (frames * self.channels).min(st.samples.len());
        let n = n - n % self.channels;
        let start = st.head_frame;
        out.extend(st.samples.drain(..n));
        let taken = n / self.channels;
        st.head_frame += taken as u64;
        (taken, start)
    }
}

/// Handle to a running decode thread. Dropping it stops the thread.
pub struct DecodeHandle {
    cmd: Sender<Cmd>,
    pub queue: Arc<PcmQueue>,
    pub spec: Spec,
    pub duration_frames: Option<u64>,
    generation: Mutex<u32>,
    thread: Option<thread::JoinHandle<Opened>>,
}

impl std::fmt::Debug for DecodeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodeHandle")
            .field("spec", &self.spec)
            .field("duration_frames", &self.duration_frames)
            .finish()
    }
}

impl DecodeHandle {
    /// Start decoding `opened` from `start_frame` on its own thread into a
    /// queue of `capacity_frames`.
    pub fn spawn(
        mut opened: Opened,
        start_frame: u64,
        capacity_frames: usize,
        name: &str,
    ) -> Result<Self, DecodeError> {
        let spec = opened.spec;
        let duration_frames = opened.duration_frames;
        let queue = Arc::new(PcmQueue::new(spec.channels, capacity_frames));
        let (tx, rx) = mpsc::channel();
        let q = queue.clone();
        let mut reader = PcmReader::new(&mut opened, start_frame)?;
        {
            let mut st = queue.state.lock();
            st.head_frame = start_frame;
        }
        let thread = thread::Builder::new()
            .name(format!("hocket-decode-{name}"))
            .spawn(move || {
                run_decoder(&mut opened, &mut reader, &q, &rx);
                opened
            })
            .map_err(|e| DecodeError::Io(e.to_string()))?;
        Ok(Self {
            cmd: tx,
            queue,
            spec,
            duration_frames,
            generation: Mutex::new(0),
            thread: Some(thread),
        })
    }

    /// Reposition. Buffered samples are discarded; the queue reports the
    /// new `head_frame` once the decoder has repositioned.
    pub fn seek(&self, frame: u64) {
        let mut g = self.generation.lock();
        *g = g.wrapping_add(1);
        {
            let mut st = self.queue.state.lock();
            st.generation = *g;
            st.samples.clear();
            st.eof = false;
            st.error = None;
            st.head_frame = frame;
        }
        let _ = self.cmd.send(Cmd::Seek {
            frame,
            generation: *g,
        });
    }

    /// Stop the thread and get the source back (for reuse).
    pub fn into_opened(mut self) -> Option<Opened> {
        let _ = self.cmd.send(Cmd::Stop);
        self.thread.take().and_then(|t| t.join().ok())
    }
}

impl Drop for DecodeHandle {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run_decoder(opened: &mut Opened, reader: &mut PcmReader, q: &Arc<PcmQueue>, rx: &Receiver<Cmd>) {
    let mut generation = 0u32;
    let mut chunk = Vec::new();
    let apply_seek = |reader: &mut PcmReader, opened: &mut Opened, frame: u64, g: u32| {
        if let Err(e) = reader.seek(opened, frame) {
            let mut st = q.state.lock();
            if st.generation == g {
                st.error = Some(e);
                st.eof = true;
            }
        }
    };
    loop {
        // Commands first, never blocking.
        match rx.try_recv() {
            Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => return,
            Ok(Cmd::Seek {
                frame,
                generation: g,
            }) => {
                generation = g;
                apply_seek(reader, opened, frame, g);
                continue;
            }
            Err(TryRecvError::Empty) => {}
        }
        let idle = {
            let st = q.state.lock();
            st.generation != generation || st.samples.len() >= q.capacity_samples || st.eof
        };
        if idle {
            // Full, finished, or a seek is pending: block on the command
            // channel briefly so stops and seeks are picked up promptly and
            // the consumer's drains are noticed within one poll.
            match rx.recv_timeout(IDLE_POLL) {
                Ok(Cmd::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(Cmd::Seek {
                    frame,
                    generation: g,
                }) => {
                    generation = g;
                    apply_seek(reader, opened, frame, g);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            continue;
        }
        chunk.clear();
        match reader.next_chunk(opened, &mut chunk) {
            Ok(0) => {
                let mut st = q.state.lock();
                if st.generation == generation {
                    st.eof = true;
                }
            }
            Ok(_) => {
                let mut st = q.state.lock();
                if st.generation == generation {
                    st.samples.extend(chunk.iter().copied());
                }
            }
            Err(e) => {
                tracing::warn!(target: "hocket::audio::decoder", error = %e, "decode failed");
                let mut st = q.state.lock();
                if st.generation == generation {
                    st.error = Some(e);
                    st.eof = true;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// Write a 16-bit PCM WAV with a 440 Hz tone in L and a ramp in R.
    pub(crate) fn write_test_wav(path: &Path, rate: u32, frames: u32) {
        let mut f = std::fs::File::create(path).unwrap();
        let data_len = frames * 4;
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data_len).to_le_bytes()).unwrap();
        f.write_all(b"WAVEfmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&rate.to_le_bytes()).unwrap();
        f.write_all(&(rate * 4).to_le_bytes()).unwrap();
        f.write_all(&4u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_len.to_le_bytes()).unwrap();
        let mut body = Vec::with_capacity(data_len as usize);
        for i in 0..frames {
            let l = (0.5
                * (2.0 * std::f64::consts::PI * 440.0 * f64::from(i) / f64::from(rate)).sin()
                * 32767.0) as i16;
            let r = ((i % 1000) as i16 - 500) * 60;
            body.extend_from_slice(&l.to_le_bytes());
            body.extend_from_slice(&r.to_le_bytes());
        }
        f.write_all(&body).unwrap();
    }

    #[test]
    fn decodes_a_generated_wav_to_pcm() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tone.wav");
        write_test_wav(&p, 44_100, 44_100);
        let mut pcm = Vec::new();
        let spec = decode_file(&p, |_, chunk| pcm.extend_from_slice(chunk)).unwrap();
        assert_eq!(
            spec,
            Spec {
                sample_rate: 44_100,
                channels: 2
            }
        );
        assert_eq!(pcm.len(), 44_100 * 2);
        let peak = pcm.iter().step_by(2).fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.01, "{peak}");
        // Right channel ramp: frame 100 → (100-500)*60/32768.
        assert!((pcm[100 * 2 + 1] - (-400.0 * 60.0 / 32768.0)).abs() < 1e-3);
    }

    #[test]
    fn seeking_is_sample_accurate_on_pcm() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tone.wav");
        write_test_wav(&p, 48_000, 96_000);
        let mut opened = open_file(&p).unwrap();
        assert_eq!(opened.duration_frames, Some(96_000));
        let mut reader = PcmReader::new(&mut opened, 12_345).unwrap();
        let mut out = Vec::new();
        reader.next_chunk(&mut opened, &mut out).unwrap();
        // Right channel at frame 12345: (12345 % 1000 - 500) * 60.
        let expected = f32::from(((12_345 % 1000) as i16 - 500) * 60) / 32768.0;
        assert!((out[1] - expected).abs() < 1e-4, "{} vs {expected}", out[1]);
        assert_eq!(reader.raw_pos - (out.len() / 2) as u64, 12_345);
    }

    #[test]
    fn decode_thread_streams_through_the_queue_and_seeks() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tone.wav");
        write_test_wav(&p, 48_000, 48_000);
        let opened = open_file(&p).unwrap();
        let handle = DecodeHandle::spawn(opened, 0, 4096, "test").unwrap();
        let mut total = 0usize;
        let mut buf = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while total < 48_000 {
            buf.clear();
            let (n, start) = handle.queue.pop(1024, &mut buf);
            if n == 0 {
                assert!(handle.queue.error().is_none());
                assert!(std::time::Instant::now() < deadline, "timed out at {total}");
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            assert_eq!(start as usize, total);
            total += n;
        }
        assert_eq!(total, 48_000);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !handle.queue.is_eof() {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        // Seek back and read again.
        handle.seek(1000);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            buf.clear();
            let (n, start) = handle.queue.pop(256, &mut buf);
            if n > 0 {
                assert_eq!(start, 1000);
                let expected = f32::from(((1000 % 1000) as i16 - 500) * 60) / 32768.0;
                assert!((buf[1] - expected).abs() < 1e-4);
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "seek never produced data"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let opened = handle.into_opened();
        assert!(opened.is_some());
    }

    #[test]
    fn unreadable_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nope.wav");
        assert!(matches!(open_file(&p), Err(DecodeError::Io(_))));
        std::fs::write(&p, b"not audio at all, just text").unwrap();
        assert!(open_file(&p).is_err());
    }
}
