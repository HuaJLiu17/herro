//! Bounded native capture. CPAL callbacks only convert samples and write atomics.
//!
//! The CPAL stream is created/dropped on one owner thread. A single-producer,
//! single-consumer atomic ring keeps the real-time callback independent of the
//! application, disk, inference, locks and UI. Normal audio never reaches disk.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const SAMPLE_RATE: u32 = 16_000;
pub const MAX_SECONDS: usize = 600;
pub const PREROLL_SECONDS: f64 = 0.6;
const MAX_SAMPLES: usize = MAX_SECONDS * SAMPLE_RATE as usize;
const PREROLL_SAMPLES: usize = 9_600;
const CALLBACK_RING_SAMPLES: usize = 1_048_576;

pub use herro_core::speech::speech_seconds;

/// Safe SPSC ring. Exactly one callback produces and one owner thread consumes.
struct SampleRing {
    samples: Box<[AtomicU32]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    overflow: AtomicBool,
    failed: AtomicBool,
}

impl SampleRing {
    fn new(capacity: usize) -> Self {
        Self {
            samples: (0..capacity).map(|_| AtomicU32::new(0)).collect(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            overflow: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        }
    }

    fn push(&self, sample: f32) {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= self.samples.len() {
            self.overflow.store(true, Ordering::Release);
            return;
        }
        self.samples[head % self.samples.len()].store(sample.to_bits(), Ordering::Relaxed);
        self.head.store(head.wrapping_add(1), Ordering::Release);
    }

    fn pop(&self) -> Option<f32> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        let sample =
            f32::from_bits(self.samples[tail % self.samples.len()].load(Ordering::Relaxed));
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(sample)
    }
}

#[derive(Default)]
struct Shared {
    capture_requested: AtomicBool,
    active: AtomicBool,
    warm: AtomicBool,
    level: AtomicU32,
    peak: AtomicU32,
}

enum Command {
    Start(String, Option<PathBuf>, mpsc::Sender<Result<(), String>>),
    Stop(mpsc::Sender<Result<(Vec<f32>, u32), String>>),
    Close(mpsc::Sender<()>),
    Warm(f64),
    Warning(mpsc::Sender<Option<String>>),
    Shutdown,
}

/// Application-owned handle; the CPAL stream itself never leaves its owner.
pub struct Recorder {
    commands: SyncSender<Command>,
    shared: Arc<Shared>,
    owner: Option<JoinHandle<()>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        let (commands, receiver) = mpsc::sync_channel(16);
        let shared = Arc::new(Shared::default());
        let owner_shared = Arc::clone(&shared);
        let owner = thread::Builder::new()
            .name("herro-audio-owner".into())
            .spawn(move || AudioOwner::new(owner_shared).run(receiver));
        // If OS thread creation fails, every operation returns a disconnected
        // owner error. Construction cannot accidentally open a microphone.
        Self {
            commands,
            shared,
            owner: owner.ok(),
        }
    }

    pub fn start(&mut self, microphone: &str) -> Result<(), String> {
        let fake = std::env::var_os("HERRO_FAKE_AUDIO").map(PathBuf::from);
        self.start_inner(microphone, fake)
    }

    /// Explicit deterministic input for tests/diagnostics, never an implicit
    /// fallback after a microphone error.
    pub fn start_file(&mut self, path: &Path) -> Result<(), String> {
        self.start_inner("", Some(path.to_path_buf()))
    }

    fn start_inner(&mut self, microphone: &str, fake: Option<PathBuf>) -> Result<(), String> {
        let (reply, result) = mpsc::channel();
        self.shared.capture_requested.store(true, Ordering::Release);
        if self
            .commands
            .send(Command::Start(microphone.to_owned(), fake, reply))
            .is_err()
        {
            self.shared
                .capture_requested
                .store(false, Ordering::Release);
            return Err("microphone owner thread is unavailable".to_owned());
        }
        match result.recv_timeout(Duration::from_secs(15)) {
            Ok(result) => {
                if result.is_err() {
                    self.shared
                        .capture_requested
                        .store(false, Ordering::Release);
                }
                result
            }
            Err(_) => {
                // A stalled driver must not start recording later after the
                // application has already reported opening as failed.
                self.shared
                    .capture_requested
                    .store(false, Ordering::Release);
                let (reply, _) = mpsc::channel();
                let _ = self.commands.try_send(Command::Close(reply));
                Err("microphone did not finish opening within 15 seconds".to_owned())
            }
        }
    }

    pub fn stop(&mut self) -> Result<(Vec<f32>, u32), String> {
        self.shared
            .capture_requested
            .store(false, Ordering::Release);
        let (reply, result) = mpsc::channel();
        self.commands
            .send(Command::Stop(reply))
            .map_err(|_| "microphone owner thread is unavailable".to_owned())?;
        result
            .recv_timeout(Duration::from_secs(15))
            .map_err(|_| "microphone did not finish stopping within 15 seconds".to_owned())?
    }

    pub fn cancel(&mut self) {
        let _ = self.stop();
    }

    pub fn close(&mut self) {
        self.shared
            .capture_requested
            .store(false, Ordering::Release);
        let (reply, result) = mpsc::channel();
        if self.commands.send(Command::Close(reply)).is_ok() {
            let _ = result.recv_timeout(Duration::from_secs(2));
        }
    }

    pub fn set_warm_seconds(&mut self, seconds: f64) {
        let seconds = if seconds.is_finite() {
            seconds.clamp(0.0, 600.0)
        } else {
            0.0
        };
        let _ = self.commands.send(Command::Warm(seconds));
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    pub fn peak(&self) -> f32 {
        f32::from_bits(self.shared.peak.load(Ordering::Relaxed))
    }

    pub fn active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    pub fn warm(&self) -> bool {
        self.shared.warm.load(Ordering::Acquire)
    }

    pub fn samplerate(&self) -> u32 {
        SAMPLE_RATE
    }

    pub fn warning(&self) -> Option<String> {
        let (reply, result) = mpsc::channel();
        self.commands.send(Command::Warning(reply)).ok()?;
        result.recv_timeout(Duration::from_secs(1)).ok().flatten()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shared
            .capture_requested
            .store(false, Ordering::Release);
        let _ = self.commands.send(Command::Shutdown);
        if let Some(owner) = self.owner.take() {
            // Hardware calls can stall inside a driver. Do not block process
            // shutdown forever waiting for one; ownership still stays local.
            if owner.is_finished() {
                let _ = owner.join();
            }
        }
    }
}

struct AudioOwner {
    shared: Arc<Shared>,
    stream: Option<Stream>,
    ring: Option<Arc<SampleRing>>,
    resampler: LinearResampler,
    microphone: String,
    audio: Vec<f32>,
    preroll: VecDeque<f32>,
    recording: bool,
    fake: bool,
    warm_seconds: f64,
    close_at: Option<Instant>,
    failure: Option<String>,
    warning: Option<String>,
}

impl AudioOwner {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            stream: None,
            ring: None,
            resampler: LinearResampler::new(SAMPLE_RATE),
            microphone: String::new(),
            audio: Vec::new(),
            // No device is open at construction. Allocate the pre-roll only
            // when opening capture, still on this non-real-time owner thread.
            preroll: VecDeque::new(),
            recording: false,
            fake: false,
            warm_seconds: 0.0,
            close_at: None,
            failure: None,
            warning: None,
        }
    }

    fn run(mut self, receiver: Receiver<Command>) {
        loop {
            self.drain();
            if !self.recording && self.close_at.is_some_and(|at| Instant::now() >= at) {
                self.close_stream();
            }
            // A closed recorder has nothing to drain or time out. Block until
            // the next command instead of scheduling a 5 ms polling timeout.
            // Real/warm streams retain the same bounded drain cadence.
            let command = if self.stream.is_some() {
                receiver.recv_timeout(Duration::from_millis(5))
            } else {
                receiver
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            };
            match command {
                Ok(Command::Start(name, fake, reply)) => {
                    let _ = reply.send(self.start(name, fake));
                }
                Ok(Command::Stop(reply)) => {
                    self.drain();
                    let _ = reply.send(self.stop());
                }
                Ok(Command::Close(reply)) => {
                    self.close_stream();
                    let _ = reply.send(());
                }
                Ok(Command::Warm(seconds)) => {
                    self.warm_seconds = seconds;
                    if seconds == 0.0 && !self.recording {
                        self.close_stream();
                    }
                }
                Ok(Command::Warning(reply)) => {
                    let _ = reply.send(self.warning.clone());
                }
                Ok(Command::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.close_stream();
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn start(&mut self, microphone: String, fake: Option<PathBuf>) -> Result<(), String> {
        if self.recording {
            return Err("microphone is already recording".into());
        }
        self.failure = None;
        self.warning = None;
        self.shared.peak.store(0, Ordering::Relaxed);
        if let Some(path) = fake {
            self.close_stream();
            let (samples, rate) = read_wav(&path)?;
            let mut converter = LinearResampler::new(rate);
            let mut normalized = Vec::with_capacity(
                ((samples.len() as u64 * SAMPLE_RATE as u64) / rate as u64) as usize + 1,
            );
            for sample in samples {
                converter.feed(sample, |value| normalized.push(value));
            }
            if normalized.len() > MAX_SAMPLES {
                return Err("test recording exceeds the 600-second capture limit".into());
            }
            let rms = rms(&normalized);
            self.shared.level.store(rms.to_bits(), Ordering::Relaxed);
            self.shared.peak.store(rms.to_bits(), Ordering::Relaxed);
            self.audio = normalized;
            self.fake = true;
        } else {
            let healthy = self.ring.as_ref().is_none_or(|ring| {
                !ring.failed.load(Ordering::Acquire) && !ring.overflow.load(Ordering::Acquire)
            });
            if self.stream.is_some() && (!healthy || self.microphone != microphone) {
                self.close_stream();
            }
            if self.stream.is_none() {
                self.open(&microphone)?;
            }
            self.drain();
            self.audio = Vec::with_capacity(MAX_SAMPLES);
            self.audio.extend(self.preroll.drain(..));
            let lead_rms = rms(&self.audio);
            self.shared
                .level
                .store(lead_rms.to_bits(), Ordering::Relaxed);
            self.shared
                .peak
                .store(lead_rms.to_bits(), Ordering::Relaxed);
            self.fake = false;
        }
        if !self.shared.capture_requested.load(Ordering::Acquire) {
            self.close_stream();
            return Err("microphone opening was cancelled".into());
        }
        self.recording = true;
        self.close_at = None;
        self.shared.active.store(true, Ordering::Release);
        self.shared.warm.store(false, Ordering::Release);
        Ok(())
    }

    fn open(&mut self, requested: &str) -> Result<(), String> {
        let host = cpal::default_host();
        let selected = if requested.is_empty() {
            None
        } else {
            let devices = host
                .input_devices()
                .map_err(|error| format!("enumerating microphones: {error}"))?;
            let names: Vec<_> = devices
                .filter_map(|device| device.name().ok().map(|name| (device, name)))
                .collect();
            let exact = names.iter().position(|(_, name)| name == requested);
            // PortAudio/MME can truncate long friendly names. Resolve a unique
            // legacy prefix rather than resetting the stored selection.
            let prefix: Vec<_> = names
                .iter()
                .enumerate()
                .filter(|(_, (_, name))| name.starts_with(requested) || requested.starts_with(name))
                .map(|(index, _)| index)
                .collect();
            let selected_index = exact.or_else(|| (prefix.len() == 1).then(|| prefix[0]));
            selected_index.map(|index| names[index].0.clone())
        };
        if !requested.is_empty() && selected.is_none() {
            self.warning = Some(format!(
                "Microphone {requested:?} is unavailable; using Windows default"
            ));
        }
        let mut candidates = Vec::new();
        if let Some(device) = selected {
            candidates.push(device);
        }
        if let Some(device) = host.default_input_device() {
            candidates.push(device);
        }
        let mut errors = Vec::new();
        for (index, device) in candidates.iter().enumerate() {
            match open_input(device) {
                Ok((stream, ring, rate)) => {
                    self.preroll.reserve(PREROLL_SAMPLES);
                    self.stream = Some(stream);
                    self.ring = Some(ring);
                    self.resampler = LinearResampler::new(rate);
                    self.microphone = requested.to_owned();
                    self.close_at = None;
                    if index > 0 {
                        self.warning = Some(
                            "The selected microphone failed to open; using Windows default".into(),
                        );
                    }
                    return Ok(());
                }
                Err(error) => errors.push(error),
            }
        }
        Err(format!(
            "Could not open microphone: {}",
            if errors.is_empty() {
                "Windows has no default input device".into()
            } else {
                errors.join("; ")
            }
        ))
    }

    fn drain(&mut self) {
        let Some(ring) = self.ring.as_ref() else {
            return;
        };
        if ring.overflow.swap(false, Ordering::AcqRel) {
            self.failure =
                Some("microphone callback buffer overflowed; recording was not transcribed".into());
        }
        if ring.failed.load(Ordering::Acquire) {
            self.failure = Some("microphone stream failed or disconnected".into());
        }
        let mut squares = 0.0_f64;
        let mut count = 0;
        while let Some(sample) = ring.pop() {
            if !sample.is_finite() {
                self.failure = Some("microphone returned a nonfinite sample".into());
                continue;
            }
            squares += (sample as f64).powi(2);
            count += 1;
            let recording = self.recording;
            let audio = &mut self.audio;
            let preroll = &mut self.preroll;
            let failure = &mut self.failure;
            self.resampler.feed(sample, |value| {
                if recording {
                    if audio.len() < MAX_SAMPLES {
                        audio.push(value);
                    } else {
                        *failure = Some("recording exceeded the 600-second capture limit".into());
                    }
                } else {
                    if preroll.len() == PREROLL_SAMPLES {
                        preroll.pop_front();
                    }
                    preroll.push_back(value);
                }
            });
        }
        if count > 0 {
            let level = (squares / count as f64).sqrt() as f32;
            self.shared.level.store(level.to_bits(), Ordering::Relaxed);
            if self.recording {
                self.shared
                    .peak
                    .fetch_max(level.to_bits(), Ordering::Relaxed);
            }
        }
        if self.failure.is_some() {
            // A ring overflow or failed driver invalidates the whole clip.
            // Release capture now; Stop still returns the preserved error.
            self.close_stream();
        }
    }

    fn stop(&mut self) -> Result<(Vec<f32>, u32), String> {
        self.recording = false;
        self.shared.active.store(false, Ordering::Release);
        self.shared.level.store(0, Ordering::Relaxed);
        self.preroll.clear();
        let audio = std::mem::take(&mut self.audio);
        let failure = self.failure.take();
        if self.warm_seconds > 0.0 && self.stream.is_some() && !self.fake && failure.is_none() {
            self.close_at = Some(Instant::now() + Duration::from_secs_f64(self.warm_seconds));
            self.shared.warm.store(true, Ordering::Release);
        } else {
            self.close_stream();
        }
        failure.map_or_else(|| Ok((audio, SAMPLE_RATE)), Err)
    }

    fn close_stream(&mut self) {
        self.stream.take(); // Drop synchronizes CPAL callbacks on the owner.
        self.ring = None;
        self.audio.clear();
        self.preroll.clear();
        self.recording = false;
        self.close_at = None;
        self.shared.active.store(false, Ordering::Release);
        self.shared.warm.store(false, Ordering::Release);
        self.shared.level.store(0, Ordering::Relaxed);
    }
}

struct LinearResampler {
    input_rate: u32,
    index: u64,
    next_output: f64,
    previous: Option<f32>,
}

impl LinearResampler {
    fn new(input_rate: u32) -> Self {
        Self {
            input_rate,
            index: 0,
            next_output: 0.0,
            previous: None,
        }
    }

    fn feed(&mut self, sample: f32, mut output: impl FnMut(f32)) {
        if self.input_rate == SAMPLE_RATE {
            output(sample);
            return;
        }
        let step = self.input_rate as f64 / SAMPLE_RATE as f64;
        if let Some(previous) = self.previous {
            while self.next_output <= self.index as f64 {
                let fraction = (self.next_output - (self.index - 1) as f64) as f32;
                output(previous + (sample - previous) * fraction);
                self.next_output += step;
            }
        } else {
            output(sample);
            self.next_output = step;
        }
        self.previous = Some(sample);
        self.index += 1;
    }
}

fn build_input<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    ring: Arc<SampleRing>,
) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let errors = Arc::clone(&ring);
    device
        .build_input_stream(
            config,
            move |samples: &[T], _| {
                // Match the existing recorder: use the first channel of each frame.
                for frame in samples.chunks_exact(channels) {
                    ring.push(f32::from_sample(frame[0]));
                }
            },
            move |_| {
                errors.failed.store(true, Ordering::Release);
            },
            None,
        )
        .map_err(|error| format!("creating microphone stream: {error}"))
}

fn open_input(device: &cpal::Device) -> Result<(Stream, Arc<SampleRing>, u32), String> {
    let default = device
        .default_input_config()
        .map_err(|error| format!("microphone configuration: {error}"))?;
    let mut configs = Vec::new();
    if let Ok(ranges) = device.supported_input_configs() {
        for range in ranges {
            if range.channels() > 0
                && range.min_sample_rate().0 <= SAMPLE_RATE
                && range.max_sample_rate().0 >= SAMPLE_RATE
            {
                configs.push(range.with_sample_rate(cpal::SampleRate(SAMPLE_RATE)));
            }
        }
    }
    configs.sort_by_key(|config| {
        (
            config.channels(),
            config.sample_format() != SampleFormat::F32,
        )
    });
    configs.push(default);
    let mut last_error = "unsupported microphone sample format".to_owned();
    for supported in configs {
        let rate = supported.sample_rate().0;
        if rate == 0 || supported.channels() == 0 {
            continue;
        }
        let format = supported.sample_format();
        let config = supported.config();
        let ring = Arc::new(SampleRing::new(CALLBACK_RING_SAMPLES));
        macro_rules! build {
            ($t:ty) => {
                build_input::<$t>(device, &config, Arc::clone(&ring))
            };
        }
        let stream = match format {
            SampleFormat::F32 => build!(f32),
            SampleFormat::F64 => build!(f64),
            SampleFormat::I8 => build!(i8),
            SampleFormat::I16 => build!(i16),
            SampleFormat::I24 => build!(cpal::I24),
            SampleFormat::I32 => build!(i32),
            SampleFormat::I64 => build!(i64),
            SampleFormat::U8 => build!(u8),
            SampleFormat::U16 => build!(u16),
            SampleFormat::U32 => build!(u32),
            SampleFormat::U64 => build!(u64),
            _ => continue,
        };
        match stream.and_then(|stream| {
            stream
                .play()
                .map_err(|error| format!("starting microphone: {error}"))?;
            Ok(stream)
        }) {
            Ok(stream) => return Ok((stream, ring, rate)),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

pub fn input_devices() -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for device in cpal::default_host()
        .input_devices()
        .map_err(|error| format!("enumerating microphones: {error}"))?
    {
        let name = device
            .name()
            .map_err(|error| format!("reading microphone name: {error}"))?;
        if !names.contains(&name) && !name.contains("Microsoft Sound Mapper") {
            names.push(name);
        }
    }
    Ok(names)
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        0.0
    } else {
        (samples
            .iter()
            .map(|sample| (*sample as f64).powi(2))
            .sum::<f64>()
            / samples.len() as f64)
            .sqrt() as f32
    }
}

/// Read explicitly chosen PCM16 WAV, mixing stereo/multichannel to mono.
pub fn read_wav(path: &Path) -> Result<(Vec<f32>, u32), String> {
    use std::io::{BufReader, Read, Seek, SeekFrom};
    let file = std::fs::File::open(path)
        .map_err(|error| format!("opening WAV {}: {error}", path.display()))?;
    let size = file
        .metadata()
        .map_err(|error| format!("reading WAV metadata: {error}"))?
        .len();
    let mut file = BufReader::new(file);
    let mut riff = [0_u8; 12];
    file.read_exact(&mut riff)
        .map_err(|error| format!("reading WAV header: {error}"))?;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WAVE" {
        return Err("Use PCM 16-bit WAV audio".into());
    }
    let mut format = None;
    let mut data = None;
    while file.stream_position().map_err(|error| error.to_string())? + 8 <= size {
        let mut header = [0_u8; 8];
        file.read_exact(&mut header)
            .map_err(|error| format!("reading WAV chunk: {error}"))?;
        let length =
            u32::from_le_bytes(header[4..8].try_into().map_err(|_| "invalid WAV chunk")?) as u64;
        let start = file.stream_position().map_err(|error| error.to_string())?;
        if length > size.saturating_sub(start) {
            return Err("WAV chunk is truncated".into());
        }
        if &header[..4] == b"fmt " {
            if length < 16 {
                return Err("WAV format chunk is truncated".into());
            }
            let mut bytes = [0_u8; 16];
            file.read_exact(&mut bytes)
                .map_err(|error| error.to_string())?;
            let encoding = u16::from_le_bytes([bytes[0], bytes[1]]);
            let channels = u16::from_le_bytes([bytes[2], bytes[3]]);
            let rate = u32::from_le_bytes(bytes[4..8].try_into().map_err(|_| "invalid WAV rate")?);
            let bits = u16::from_le_bytes([bytes[14], bytes[15]]);
            let align = u16::from_le_bytes([bytes[12], bytes[13]]);
            if encoding != 1
                || channels == 0
                || rate == 0
                || bits != 16
                || align != channels.saturating_mul(2)
            {
                return Err("Use PCM 16-bit WAV audio".into());
            }
            format = Some((channels as usize, rate));
        } else if &header[..4] == b"data" {
            data = Some((start, length));
        }
        file.seek(SeekFrom::Start(start + length + (length % 2)))
            .map_err(|error| format!("seeking WAV chunk: {error}"))?;
    }
    let (channels, rate) = format.ok_or("WAV has no format chunk")?;
    let (position, bytes) = data.ok_or("WAV has no audio data")?;
    let frame_bytes = channels.checked_mul(2).ok_or("invalid WAV channel count")?;
    if bytes % frame_bytes as u64 != 0 {
        return Err("WAV contains a partial audio frame".into());
    }
    let frames = bytes / frame_bytes as u64;
    if frames > MAX_SECONDS as u64 * rate as u64 {
        return Err("WAV exceeds the 600-second audio limit".into());
    }
    file.seek(SeekFrom::Start(position))
        .map_err(|error| error.to_string())?;
    let mut audio = Vec::with_capacity(frames as usize);
    let mut frame = vec![0; frame_bytes];
    for _ in 0..frames {
        file.read_exact(&mut frame)
            .map_err(|error| format!("reading WAV samples: {error}"))?;
        let sum: f64 = frame
            .as_chunks::<2>()
            .0
            .iter()
            .map(|sample| i16::from_le_bytes([sample[0], sample[1]]) as f64 / 32768.0)
            .sum();
        audio.push((sum / channels as f64) as f32);
    }
    Ok((audio, rate))
}

/// Explicit Accuracy save only. Never called by capture/pre-roll.
pub fn write_wav(path: &Path, samples: &[f32], sample_rate: u32) -> Result<(), String> {
    use std::io::{BufWriter, Write};
    if sample_rate == 0
        || samples.len() > MAX_SECONDS * sample_rate as usize
        || samples.iter().any(|value| !value.is_finite())
    {
        return Err("invalid WAV samples or duration".into());
    }
    let data_bytes = u32::try_from(samples.len().checked_mul(2).ok_or("WAV length overflow")?)
        .map_err(|_| "WAV is too large")?;
    let file = std::fs::File::create(path)
        .map_err(|error| format!("creating WAV {}: {error}", path.display()))?;
    let mut file = BufWriter::new(file);
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16_u32.to_le_bytes());
    header.extend_from_slice(&1_u16.to_le_bytes());
    header.extend_from_slice(&1_u16.to_le_bytes());
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(
        &sample_rate
            .checked_mul(2)
            .ok_or("WAV rate overflow")?
            .to_le_bytes(),
    );
    header.extend_from_slice(&2_u16.to_le_bytes());
    header.extend_from_slice(&16_u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_bytes.to_le_bytes());
    file.write_all(&header)
        .map_err(|error| format!("writing WAV header: {error}"))?;
    for sample in samples {
        let integer = (sample.clamp(-1.0, 1.0) * 32768.0)
            .round()
            .clamp(-32768.0, 32767.0) as i16;
        file.write_all(&integer.to_le_bytes())
            .map_err(|error| format!("writing WAV samples: {error}"))?;
    }
    file.flush()
        .map_err(|error| format!("flushing WAV buffer: {error}"))?;
    file.get_ref()
        .sync_all()
        .map_err(|error| format!("flushing WAV: {error}"))
}

static CUE_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Nonblocking native cues with the original frequencies, volume and envelope.
pub fn play(name: &str) {
    let frequencies: [f32; 2] = match name {
        "start" => [660.0, 990.0],
        "stop" => [880.0, 587.0],
        "error" => [300.0, 220.0],
        _ => return,
    };
    let generation = CUE_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let _ = thread::Builder::new()
        .name("herro-audio-cue".into())
        .spawn(move || {
            let host = cpal::default_host();
            let Some(device) = host.default_output_device() else {
                return;
            };
            let Ok(supported) = device.default_output_config() else {
                return;
            };
            let format = supported.sample_format();
            let config = supported.config();
            macro_rules! output {
                ($t:ty) => {
                    build_cue::<$t>(&device, &config, frequencies, generation)
                };
            }
            let stream = match format {
                SampleFormat::F32 => output!(f32),
                SampleFormat::F64 => output!(f64),
                SampleFormat::I16 => output!(i16),
                SampleFormat::U16 => output!(u16),
                SampleFormat::I32 => output!(i32),
                SampleFormat::U32 => output!(u32),
                SampleFormat::I8 => output!(i8),
                SampleFormat::U8 => output!(u8),
                _ => return,
            };
            if let Ok(stream) = stream
                && stream.play().is_ok()
            {
                thread::sleep(Duration::from_millis(240));
            }
        });
}

fn build_cue<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    frequencies: [f32; 2],
    generation: u64,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    if config.sample_rate.0 == 0 || config.channels == 0 {
        return Err("invalid audio cue configuration".into());
    }
    let rate = config.sample_rate.0 as usize;
    let channels = config.channels as usize;
    let per = rate * 70 / 1000;
    let mut index = 0_usize;
    device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                for frame in output.chunks_exact_mut(channels) {
                    let value = if index < per * frequencies.len()
                        && CUE_GENERATION.load(Ordering::Acquire) == generation
                    {
                        let i = index % per;
                        let frequency = frequencies[index / per];
                        let envelope = 1.0_f32
                            .min(i as f32 / (rate as f32 * 0.005))
                            .min((per - i) as f32 / (rate as f32 * 0.02));
                        0.18 * envelope
                            * (std::f32::consts::TAU * frequency * i as f32 / rate as f32).sin()
                    } else {
                        0.0
                    };
                    for sample in frame {
                        *sample = T::from_sample(value);
                    }
                    index += 1;
                }
            },
            |_| {},
            None,
        )
        .map_err(|error| format!("creating cue stream: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("herro-audio-{}-{name}.wav", std::process::id()))
    }

    #[test]
    fn callback_ring_preserves_order_and_reports_overflow() {
        let ring = SampleRing::new(2);
        ring.push(1.0);
        ring.push(2.0);
        ring.push(3.0);
        assert!(ring.overflow.load(Ordering::Acquire));
        assert_eq!(ring.pop(), Some(1.0));
        assert_eq!(ring.pop(), Some(2.0));
        assert_eq!(ring.pop(), None);
        ring.push(4.0);
        assert_eq!(ring.pop(), Some(4.0));
    }

    #[test]
    fn resampling_is_continuous_across_callback_boundaries() {
        let input: Vec<_> = (0..48000).map(|index| index as f32).collect();
        let mut resampler = LinearResampler::new(48000);
        let mut audio = Vec::new();
        for chunk in input.chunks(127) {
            for &sample in chunk {
                resampler.feed(sample, |sample| audio.push(sample));
            }
        }
        assert_eq!(audio.len(), 16000);
        assert_eq!(audio[1], 3.0);
        assert_eq!(audio[15999], 47997.0);
    }

    #[test]
    fn preroll_is_memory_bounded_and_uses_samples_before_start() {
        let shared = Arc::new(Shared::default());
        let mut owner = AudioOwner::new(shared);
        owner.ring = Some(Arc::new(SampleRing::new(20000)));
        for index in 0..15000 {
            owner.ring.as_ref().unwrap().push(index as f32);
        }
        owner.drain();
        assert_eq!(owner.preroll.len(), PREROLL_SAMPLES);
        assert_eq!(owner.preroll.front(), Some(&5400.0));
    }

    #[test]
    fn explicit_wav_roundtrip_and_fake_recording_need_no_microphone() {
        let path = scratch("roundtrip");
        let samples: Vec<f32> = (0..16000)
            .map(|i| ((i as f32) * 0.02).sin() * 0.1)
            .collect();
        write_wav(&path, &samples, 16000).unwrap();
        let (decoded, rate) = read_wav(&path).unwrap();
        assert_eq!(rate, 16000);
        assert_eq!(decoded.len(), samples.len());
        assert!((decoded[100] - samples[100]).abs() < 1.0 / 32768.0);
        let mut recorder = Recorder::new();
        recorder.start_file(&path).unwrap();
        assert!(recorder.active());
        let (recorded, rate) = recorder.stop().unwrap();
        assert_eq!(rate, 16000);
        assert_eq!(recorded, decoded);
        assert!(!recorder.active());
        assert!(!recorder.warm());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancel_discards_audio_and_finite_validation_prevents_bad_save() {
        let path = scratch("cancel");
        write_wav(&path, &[0.1; 1600], 16000).unwrap();
        let mut recorder = Recorder::new();
        recorder.start_file(&path).unwrap();
        recorder.cancel();
        assert!(recorder.stop().unwrap().0.is_empty());
        assert!(write_wav(&path, &[f32::NAN], 16000).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn explicit_stereo_wav_import_mixes_channels_and_rejects_truncation() {
        let path = scratch("stereo");
        write_wav(&path, &[0.1, -0.1, 0.4, 0.2], 16000).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[22..24].copy_from_slice(&2_u16.to_le_bytes());
        bytes[28..32].copy_from_slice(&64000_u32.to_le_bytes());
        bytes[32..34].copy_from_slice(&4_u16.to_le_bytes());
        std::fs::write(&path, &bytes).unwrap();
        let (audio, rate) = read_wav(&path).unwrap();
        assert_eq!(rate, 16000);
        assert_eq!(audio.len(), 2);
        assert!(audio[0].abs() < 1.0 / 32768.0);
        assert!((audio[1] - 0.3).abs() < 1.0 / 32768.0);
        bytes.pop();
        std::fs::write(&path, bytes).unwrap();
        assert!(read_wav(&path).unwrap_err().contains("truncated"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn capture_overflow_does_not_return_partial_audio_as_success() {
        let shared = Arc::new(Shared::default());
        let mut owner = AudioOwner::new(shared);
        owner.recording = true;
        owner.ring = Some(Arc::new(SampleRing::new(2)));
        for _ in 0..3 {
            owner.ring.as_ref().unwrap().push(0.2);
        }
        owner.drain();
        assert!(owner.stop().unwrap_err().contains("overflow"));
    }
}
