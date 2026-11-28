//! Song preview with hitsound ticks. A decoder thread resamples the song
//! (at the preview speed) from the start position and mixes ticks in at
//! their exact sample; the output callback only copies from a buffer.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Seconds of audio the decoder keeps ahead of the output.
const AHEAD: f64 = 0.12;

#[derive(Clone, Copy)]
pub struct Mix {
    pub music: f32,
    pub ticks: f32,
}

struct Shared {
    buf: Mutex<VecDeque<f32>>,
    /// bumped by every play/stop; decoders of older generations exit
    generation: AtomicU64,
    playing: AtomicBool,
    /// (frames consumed before the last callback, when it ran, output latency s)
    clock: Mutex<(u64, Instant, f64)>,
    ticks: Mutex<Arc<Vec<f64>>>,
    mix: Mutex<Mix>,
    ended: AtomicBool,
}

pub struct Player {
    shared: Arc<Shared>,
    out_sr: u32,
    _stream: Option<cpal::Stream>,
    start_sec: f64,
    rate: f64,
}

fn pull(shared: &Shared, out: &mut [f32], channels: usize, latency: f64) {
    let frames = out.len() / channels;
    {
        let mut c = shared.clock.lock().unwrap();
        *c = (c.0, Instant::now(), latency);
    }
    let mut got = 0;
    if shared.playing.load(Ordering::Relaxed) {
        let mut b = shared.buf.lock().unwrap();
        for f in 0..frames {
            let (Some(l), Some(r)) = (b.pop_front(), b.pop_front()) else { break };
            for c in 0..channels {
                out[f * channels + c] = if c % 2 == 0 { l } else { r };
            }
            got += 1;
        }
    }
    for v in &mut out[got * channels..] {
        *v = 0.0;
    }
    let mut c = shared.clock.lock().unwrap();
    c.0 += got as u64;
}

impl Player {
    pub fn new() -> Result<Player, String> {
        let shared = Arc::new(Shared {
            buf: Mutex::new(VecDeque::new()),
            generation: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            clock: Mutex::new((0, Instant::now(), 0.0)),
            ticks: Mutex::new(Arc::new(Vec::new())),
            mix: Mutex::new(Mix { music: 1.0, ticks: 0.6 }),
            ended: AtomicBool::new(false),
        });
        // for tests: write what would be played to a WAV, in real time
        if let Ok(path) = std::env::var("BBCE_AUDIO_DUMP") {
            let sh = shared.clone();
            let out_sr = 48000u32;
            std::thread::spawn(move || {
                let mut samples: Vec<f32> = Vec::new();
                let mut last = Instant::now();
                loop {
                    std::thread::sleep(Duration::from_millis(10));
                    let n = (last.elapsed().as_secs_f64() * out_sr as f64) as usize;
                    last += Duration::from_secs_f64(n as f64 / out_sr as f64);
                    let mut out = vec![0f32; n * 2];
                    pull(&sh, &mut out, 2, 0.0);
                    if sh.playing.load(Ordering::Relaxed) {
                        samples.extend_from_slice(&out);
                        write_wav(&path, out_sr, &samples);
                    }
                }
            });
            return Ok(Player { shared, out_sr, _stream: None, start_sec: 0.0, rate: 1.0 });
        }
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no audio output device")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let out_sr = config.sample_rate();
        let channels = config.channels() as usize;
        let mut cfg: cpal::StreamConfig = config.into();
        cfg.buffer_size = cpal::BufferSize::Default;
        let sh = shared.clone();
        let stream = device
            .build_output_stream(
                cfg,
                move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    let ts = info.timestamp();
                    let lat = ts.playback.duration_since(ts.callback).as_secs_f64();
                    pull(&sh, data, channels, lat);
                },
                |e| eprintln!("audio: {e}"),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Player { shared, out_sr, _stream: Some(stream), start_sec: 0.0, rate: 1.0 })
    }

    pub fn set_ticks(&self, ticks: Arc<Vec<f64>>) {
        *self.shared.ticks.lock().unwrap() = ticks;
    }

    pub fn set_mix(&self, mix: Mix) {
        *self.shared.mix.lock().unwrap() = mix;
    }

    pub fn playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed) && !self.shared.ended.load(Ordering::Relaxed)
    }

    /// The song time being heard now.
    pub fn position(&self) -> f64 {
        let (frames, at, lat) = *self.shared.clock.lock().unwrap();
        let since = if self.playing() { at.elapsed().as_secs_f64().min(0.1) } else { 0.0 };
        let heard = (frames as f64 / self.out_sr as f64 + since - lat).max(0.0);
        self.start_sec + heard * self.rate
    }

    pub fn play(&mut self, path: &str, from_sec: f64, rate: f64) {
        let g = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.buf.lock().unwrap().clear();
        *self.shared.clock.lock().unwrap() = (0, Instant::now(), 0.0);
        self.shared.ended.store(false, Ordering::Relaxed);
        self.start_sec = from_sec;
        self.rate = rate;
        let (sh, path, out_sr) = (self.shared.clone(), path.to_string(), self.out_sr);
        std::thread::spawn(move || {
            if let Err(e) = decode(&sh, g, &path, from_sec, rate, out_sr) {
                eprintln!("preview: {e}");
            }
            if sh.generation.load(Ordering::SeqCst) == g {
                // let the buffer drain, then report the end
                while !sh.buf.lock().unwrap().is_empty() && sh.generation.load(Ordering::SeqCst) == g {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if sh.generation.load(Ordering::SeqCst) == g {
                    sh.ended.store(true, Ordering::Relaxed);
                }
            }
        });
        self.shared.playing.store(true, Ordering::Relaxed);
    }

    pub fn stop(&mut self) {
        self.start_sec = self.position();
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.playing.store(false, Ordering::Relaxed);
        self.shared.buf.lock().unwrap().clear();
        *self.shared.clock.lock().unwrap() = (0, Instant::now(), 0.0);
    }
}

/// A short click: a decaying 1.6 kHz tone with a noise transient.
fn tick_sound(sr: u32) -> Vec<f32> {
    let n = (sr as f64 * 0.035) as usize;
    let mut seed = 12345u32;
    (0..n)
        .map(|i| {
            let t = i as f32 / sr as f32;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed >> 9) as f32 / (1 << 23) as f32 - 1.0;
            let env = (-t * 140.0).exp();
            (0.8 * (t * 1600.0 * std::f32::consts::TAU).sin() + 0.5 * noise * (-t * 900.0).exp()) * env
        })
        .collect()
}

fn decode(sh: &Shared, g: u64, path: &str, from_sec: f64, rate: f64, out_sr: u32) -> Result<(), String> {
    let live = || sh.generation.load(Ordering::SeqCst) == g;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = std::path::Path::new(path).extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| e.to_string())?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("no audio track")?;
    let params = track.codec_params.clone();
    let track_id = track.id;
    let sr = params.sample_rate.ok_or("unknown sample rate")? as f64;
    let ts_per_sample = params.time_base.map(|tb| tb.denom as f64 / tb.numer as f64 / sr).unwrap_or(1.0);
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| e.to_string())?;
    if from_sec > 0.5 {
        let ts = ((from_sec - 0.25) * sr * ts_per_sample) as u64;
        let _ = format.seek(SeekMode::Accurate, SeekTo::TimeStamp { ts, track_id });
        decoder.reset();
    }
    let tick = tick_sound(out_sr);
    let step = sr * rate / out_sr as f64;
    // source position (in source samples) of the next output frame
    let mut pos = from_sec * sr;
    // decoded stereo frames, the first at source index `base`
    let mut src: VecDeque<[f32; 2]> = VecDeque::new();
    let mut base: i64 = 0;
    let mut src_end: Option<i64> = None;
    let mut eof = false;
    let mut voices: Vec<usize> = Vec::new();
    let mut ticks = sh.ticks.lock().unwrap().clone();
    let mut next_tick = ticks.partition_point(|t| *t < from_sec);
    let mut sb: Option<SampleBuffer<f32>> = None;
    let mut out: Vec<f32> = Vec::with_capacity(4096);
    loop {
        if !live() {
            return Ok(());
        }
        // decode until the source covers pos + 1
        let need = pos.floor() as i64 + 2;
        if !eof && src_end.is_none_or(|e| e < need) {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => {
                    eof = true;
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            if packet.track_id() != track_id {
                continue;
            }
            let pstart = (packet.ts() as f64 / ts_per_sample).round() as i64;
            let d = match decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return Err(e.to_string()),
            };
            let spec = *d.spec();
            let ch = spec.channels.count().max(1);
            let b = match &mut sb {
                Some(b) if b.capacity() >= d.capacity() => b,
                _ => {
                    sb = Some(SampleBuffer::new(d.capacity() as u64, spec));
                    sb.as_mut().unwrap()
                }
            };
            b.copy_interleaved_ref(d);
            let s = b.samples();
            let n = s.len() / ch;
            let mut skip = 0;
            match src_end {
                None => base = pstart,
                Some(e) if pstart > e => src.extend(std::iter::repeat_n([0.0, 0.0], (pstart - e) as usize)),
                Some(e) => skip = ((e - pstart) as usize).min(n),
            }
            for i in skip..n {
                let l = s[i * ch];
                let r = if ch > 1 { s[i * ch + 1] } else { l };
                src.push_back([l, r]);
            }
            src_end = Some(base + src.len() as i64);
            continue;
        }
        if eof && src_end.is_none_or(|e| (pos.floor() as i64) >= e) && voices.is_empty() {
            return Ok(());
        }
        // produce a block
        let mix = *sh.mix.lock().unwrap();
        {
            let latest = sh.ticks.lock().unwrap().clone();
            if !Arc::ptr_eq(&latest, &ticks) {
                ticks = latest;
                next_tick = ticks.partition_point(|t| *t < pos / sr);
            }
        }
        out.clear();
        for _ in 0..1024 {
            let i = pos.floor() as i64;
            let frac = (pos - i as f64) as f32;
            let at = |k: i64| -> [f32; 2] {
                if k < base {
                    return [0.0, 0.0];
                }
                src.get((k - base) as usize).copied().unwrap_or([0.0, 0.0])
            };
            if src_end.is_some_and(|e| i + 1 >= e) && !eof {
                break;
            }
            let (a, b) = (at(i), at(i + 1));
            let mut l = (a[0] + (b[0] - a[0]) * frac) * mix.music;
            let mut r = (a[1] + (b[1] - a[1]) * frac) * mix.music;
            let now = pos / sr;
            while next_tick < ticks.len() && ticks[next_tick] <= now {
                if now - ticks[next_tick] < 0.05 {
                    voices.push(0);
                }
                next_tick += 1;
            }
            voices.retain_mut(|v| {
                let s = tick[*v] * mix.ticks;
                l += s;
                r += s;
                *v += 1;
                *v < tick.len()
            });
            out.push(l.clamp(-1.0, 1.0));
            out.push(r.clamp(-1.0, 1.0));
            pos += step;
        }
        // drop source frames no longer needed
        let keep_from = pos.floor() as i64 - 1;
        while base < keep_from && !src.is_empty() {
            src.pop_front();
            base += 1;
        }
        if out.is_empty() {
            continue;
        }
        loop {
            if !live() {
                return Ok(());
            }
            let len = sh.buf.lock().unwrap().len();
            if (len as f64 / 2.0) < AHEAD * out_sr as f64 {
                break;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        sh.buf.lock().unwrap().extend(out.iter().copied());
    }
}

fn write_wav(path: &str, sr: u32, s: &[f32]) {
    let mut b = Vec::with_capacity(44 + s.len() * 2);
    let data = (s.len() * 2) as u32;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&sr.to_le_bytes());
    b.extend_from_slice(&(sr * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for v in s {
        b.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
    }
    let _ = std::fs::write(path, b);
}
