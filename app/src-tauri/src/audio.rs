//! Microphone capture.
//!
//! The mic stream is opened once and kept open, so pressing the hotkey starts
//! recording instantly. While idle it keeps only the last 0.5 s ("pre-roll"),
//! which is added to the front of each recording so the first word isn't cut.
//! cpal streams can't move between threads, so one thread owns the stream.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const TARGET_RATE: u32 = 16_000; // what Whisper expects
const PREROLL_SECONDS: f32 = 0.5;
/// Hands-free listening reads from this rolling copy of everything the mic hears.
const RING_SECONDS: f32 = 15.0;

struct Inner {
    rate: u32,
    recording: bool,
    samples: Vec<f32>,
    preroll: VecDeque<f32>,
    last_level: Instant,
    sum_sq: f32,
    count: usize,
    ring: VecDeque<f32>,
    /// How many samples have ever gone into `ring` (its end position).
    ring_end: u64,
}

#[derive(Clone)]
pub struct Recorder {
    inner: Arc<Mutex<Inner>>,
    reopen: Sender<()>,
    broken: Arc<AtomicBool>,
    /// Microphone name to use; empty = Windows default.
    device: Arc<Mutex<String>>,
}

impl Recorder {
    /// Opens the mic on its own thread. `on_level` gets loudness values while recording.
    pub fn spawn(mic: String, on_level: impl Fn(f32) + Send + Sync + 'static) -> Recorder {
        let device = Arc::new(Mutex::new(mic));
        let inner = Arc::new(Mutex::new(Inner {
            rate: 48_000,
            recording: false,
            samples: Vec::new(),
            preroll: VecDeque::new(),
            last_level: Instant::now(),
            sum_sq: 0.0,
            count: 0,
            ring: VecDeque::new(),
            ring_end: 0,
        }));
        let broken = Arc::new(AtomicBool::new(true));
        let (reopen, rx) = channel::<()>();
        let on_level: Arc<dyn Fn(f32) + Send + Sync> = Arc::new(on_level);
        {
            let inner = inner.clone();
            let broken = broken.clone();
            let device = device.clone();
            std::thread::spawn(move || {
                let open = || match open_stream(&device.lock().unwrap().clone(), inner.clone(), on_level.clone(), broken.clone()) {
                    Ok(s) => {
                        broken.store(false, Ordering::SeqCst);
                        Some(s)
                    }
                    Err(e) => {
                        eprintln!("mic error: {e}");
                        None
                    }
                };
                let mut stream: Option<cpal::Stream> = open();
                // Each message asks for a fresh stream (e.g. after the mic was unplugged).
                for _ in rx {
                    drop(stream.take());
                    stream = open();
                }
            });
        }
        Recorder { inner, reopen, broken, device }
    }

    /// Switch to another microphone (empty = Windows default). Takes effect right away.
    pub fn set_device(&self, name: &str) {
        *self.device.lock().unwrap() = name.to_string();
        let _ = self.reopen.send(());
    }

    /// Starts recording, beginning `secs` seconds in the past (from the rolling copy), so
    /// nothing said since then is lost. 0 = the usual half-second pre-roll.
    pub fn start_with_backfill(&self, secs: f32) {
        if self.broken.load(Ordering::SeqCst) {
            let _ = self.reopen.send(());
            std::thread::sleep(Duration::from_millis(400));
        }
        let mut s = self.inner.lock().unwrap();
        s.samples.clear();
        let back: Vec<f32> = if secs > 0.0 {
            let n = ((s.rate as f32 * secs) as usize).min(s.ring.len());
            s.ring.iter().skip(s.ring.len() - n).copied().collect()
        } else {
            s.preroll.iter().copied().collect()
        };
        s.samples.extend(back);
        s.recording = true;
    }

    /// Stops and returns the whole recording at 16 kHz.
    pub fn stop(&self) -> Vec<f32> {
        let (raw, rate) = {
            let mut s = self.inner.lock().unwrap();
            s.recording = false;
            (std::mem::take(&mut s.samples), s.rate)
        };
        let peak = raw.iter().fold(0f32, |m, v| m.max(v.abs()));
        eprintln!("[shadowstt] stop: {} raw samples at {rate} Hz, peak {peak:.5}", raw.len());
        resample(&raw, rate, TARGET_RATE)
    }

    /// A copy of what has been recorded so far, at 16 kHz, without stopping.
    pub fn snapshot(&self) -> Vec<f32> {
        let (raw, rate) = {
            let s = self.inner.lock().unwrap();
            (s.samples.clone(), s.rate)
        };
        resample(&raw, rate, TARGET_RATE)
    }

    /// Everything the mic heard after position `pos` (at the mic's own rate), the rate,
    /// and the new end position. Used by hands-free listening; works while idle.
    pub fn read_since(&self, pos: u64) -> (Vec<f32>, u32, u64) {
        let s = self.inner.lock().unwrap();
        let start_of_ring = s.ring_end - s.ring.len() as u64;
        let from = pos.max(start_of_ring);
        let skip = (from - start_of_ring) as usize;
        (s.ring.iter().skip(skip).copied().collect(), s.rate, s.ring_end)
    }

    pub fn is_ok(&self) -> bool {
        !self.broken.load(Ordering::SeqCst)
    }
}

/// Names of the microphones Windows knows about.
pub fn list_inputs() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices().map(|ds| ds.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

fn open_stream(
    wanted: &str,
    inner: Arc<Mutex<Inner>>,
    on_level: Arc<dyn Fn(f32) + Send + Sync>,
    broken: Arc<AtomicBool>,
) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    // The chosen mic if it's plugged in, otherwise the Windows default.
    let chosen = if wanted.is_empty() {
        None
    } else {
        host.input_devices().ok().and_then(|mut ds| ds.find(|d| d.name().map(|n| n == wanted).unwrap_or(false)))
    };
    let device = match chosen {
        Some(d) => d,
        None => host.default_input_device().ok_or("No microphone found")?,
    };
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let channels = config.channels() as usize;
    eprintln!(
        "[shadowstt] mic: {} | {} Hz, {} ch, {:?}",
        device.name().unwrap_or_default(),
        config.sample_rate().0,
        channels,
        config.sample_format()
    );
    {
        let mut i = inner.lock().unwrap();
        i.rate = config.sample_rate().0;
        i.preroll.clear(); // may hold audio at the old mic's rate
        i.ring.clear();
    }
    let cfg: cpal::StreamConfig = config.clone().into();
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(&device, &cfg, channels, inner, on_level, broken),
        cpal::SampleFormat::I16 => build::<i16>(&device, &cfg, channels, inner, on_level, broken),
        cpal::SampleFormat::U16 => build::<u16>(&device, &cfg, channels, inner, on_level, broken),
        cpal::SampleFormat::I32 => build::<i32>(&device, &cfg, channels, inner, on_level, broken),
        f => return Err(format!("Unsupported mic sample format {f:?}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn build<T>(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    channels: usize,
    inner: Arc<Mutex<Inner>>,
    on_level: Arc<dyn Fn(f32) + Send + Sync>,
    broken: Arc<AtomicBool>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| {
                let mut s = inner.lock().unwrap();
                let pre_max = (s.rate as f32 * PREROLL_SECONDS) as usize;
                for frame in data.chunks(channels) {
                    let v = frame.iter().map(|x| f32::from_sample_(*x)).sum::<f32>() / channels as f32;
                    s.ring.push_back(v);
                    s.ring_end += 1;
                    if s.ring.len() > (s.rate as f32 * RING_SECONDS) as usize {
                        s.ring.pop_front();
                    }
                    if s.recording {
                        s.samples.push(v);
                        s.sum_sq += v * v;
                        s.count += 1;
                    } else {
                        s.preroll.push_back(v);
                        if s.preroll.len() > pre_max {
                            s.preroll.pop_front();
                        }
                    }
                }
                if s.recording && s.count > 0 && s.last_level.elapsed() >= Duration::from_millis(33) {
                    let rms = (s.sum_sq / s.count as f32).sqrt();
                    s.sum_sq = 0.0;
                    s.count = 0;
                    s.last_level = Instant::now();
                    drop(s);
                    on_level(rms);
                }
            },
            move |err| {
                eprintln!("mic stream error: {err}");
                broken.store(true, Ordering::SeqCst);
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Downsample to 16 kHz. Whole-number ratios (48k, 32k) average each group,
/// which also filters out high frequencies; anything else uses linear interpolation.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    if from % to == 0 {
        let k = (from / to) as usize;
        return input.chunks(k).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    }
    let ratio = from as f64 / to as f64;
    let out_len = (input.len() as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos as usize;
            let frac = (pos - idx as f64) as f32;
            let a = input[idx];
            let b = *input.get(idx + 1).unwrap_or(&a);
            a + (b - a) * frac
        })
        .collect()
}

fn wav_spec() -> hound::WavSpec {
    hound::WavSpec { channels: 1, sample_rate: TARGET_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }
}

pub fn wav_bytes(samples: &[f32]) -> Result<Vec<u8>, String> {
    let mut cur = std::io::Cursor::new(Vec::with_capacity(samples.len() * 2 + 44));
    {
        let mut w = hound::WavWriter::new(&mut cur, wav_spec()).map_err(|e| e.to_string())?;
        for &s in samples {
            w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).map_err(|e| e.to_string())?;
        }
        w.finalize().map_err(|e| e.to_string())?;
    }
    Ok(cur.into_inner())
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|v| v * v).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Index of the quietest 100 ms stretch between `from` and `to` (a good place to split
/// audio without cutting a word). Falls back to `to` if the range is empty.
pub fn quietest_point(samples: &[f32], from: usize, to: usize) -> usize {
    let frame = (TARGET_RATE / 10) as usize;
    let to = to.min(samples.len());
    let mut best = (f32::MAX, to);
    let mut i = from;
    while i + frame <= to {
        let e = rms(&samples[i..i + frame]);
        if e < best.0 {
            best = (e, i + frame / 2);
        }
        i += frame / 2;
    }
    best.1
}
