//! Mel spectrogram of the song: decoded and computed in parallel segments,
//! streamed to the UI as it goes, cached on disk. Values are dB in
//! [-120, 0] quantized to u8.

use realfft::RealFftPlanner;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::PathBuf;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub const BINS: usize = 128;
pub const TILE: usize = 4096;
const FFT: usize = 2048;
const DB_RANGE: f32 = 120.0;
const CACHE_VERSION: u32 = 1;
const CHUNK: usize = 1024;

#[derive(Clone, Copy, Debug)]
pub struct Meta {
    pub sr: u32,
    pub hop: u32,
    pub frames: usize,
}

impl Meta {
    pub fn frame_sec(&self) -> f64 {
        self.hop as f64 / self.sr as f64
    }
}

pub enum Msg {
    Meta(Meta),
    Chunk { start: usize, data: Vec<u8> },
    Done,
    Error(String),
}


/// What the UI keeps: level 0 plus a max-pooled pyramid, and which tiles
/// changed since they were last uploaded.
pub struct Spectrogram {
    pub path: String,
    pub meta: Meta,
    pub levels: Vec<Vec<u8>>,
    pub dirty: Vec<Vec<bool>>,
    pub done: bool,
    pub received: usize,
    /// dB added per band to flatten the average spectrum
    pub band_offset: [f32; BINS],
    /// (floor, ceiling) dB after band_offset, from percentiles
    pub auto_range: (f32, f32),
}

impl Spectrogram {
    pub fn new(path: String, meta: Meta) -> Spectrogram {
        let mut levels = Vec::new();
        let mut dirty = Vec::new();
        let mut n = meta.frames.max(1);
        loop {
            levels.push(vec![0u8; n * BINS]);
            dirty.push(vec![false; n.div_ceil(TILE)]);
            if n <= TILE {
                break;
            }
            n = n.div_ceil(2);
        }
        Spectrogram {
            path,
            meta,
            levels,
            dirty,
            done: false,
            received: 0,
            band_offset: [0.0; BINS],
            auto_range: (-70.0, -10.0),
        }
    }

    /// Flattens the average spectrum and picks a display range from
    /// percentiles, sampling the coarsest level that has some detail.
    pub fn auto_levels(&mut self) {
        let l = self.levels.iter().position(|v| v.len() / BINS <= 1 << 14).unwrap_or(self.levels.len() - 1);
        let data = &self.levels[l];
        let n = data.len() / BINS;
        if n == 0 {
            return;
        }
        let db = |q: u8| q as f32 / 255.0 * DB_RANGE - DB_RANGE;
        let mut mean = [0f32; BINS];
        for f in 0..n {
            for (b, m) in mean.iter_mut().enumerate() {
                *m += db(data[f * BINS + b]);
            }
        }
        let global = mean.iter().sum::<f32>() / (BINS * n) as f32;
        for (b, m) in mean.iter().enumerate() {
            self.band_offset[b] = (global - m / n as f32) * 0.8;
        }
        let mut vals: Vec<f32> = Vec::with_capacity(n * BINS);
        for f in 0..n {
            for b in 0..BINS {
                vals.push(db(data[f * BINS + b]) + self.band_offset[b]);
            }
        }
        vals.sort_by(f32::total_cmp);
        let pct = |p: f64| vals[((vals.len() - 1) as f64 * p) as usize];
        self.auto_range = (pct(0.35), pct(0.998));
    }
}

impl Spectrogram {
    pub fn frames(&self, level: usize) -> usize {
        self.levels[level].len() / BINS
    }

    pub fn add(&mut self, start: usize, data: &[u8]) {
        let n0 = self.frames(0);
        if start >= n0 {
            return;
        }
        let count = (data.len() / BINS).min(n0 - start);
        self.levels[0][start * BINS..(start + count) * BINS].copy_from_slice(&data[..count * BINS]);
        self.received += count;
        let (mut a, mut b) = (start, start + count);
        for t in a / TILE..b.div_ceil(TILE) {
            self.dirty[0][t] = true;
        }
        for l in 1..self.levels.len() {
            a /= 2;
            b = b.div_ceil(2);
            let nl = self.frames(l);
            let below = self.frames(l - 1);
            b = b.min(nl);
            let (lo, hi) = self.levels.split_at_mut(l);
            let src = &lo[l - 1];
            let dst = &mut hi[0];
            for f in a..b {
                let f0 = 2 * f;
                let f1 = (2 * f + 1).min(below - 1);
                for k in 0..BINS {
                    dst[f * BINS + k] = src[f0 * BINS + k].max(src[f1 * BINS + k]);
                }
            }
            for t in a / TILE..b.div_ceil(TILE) {
                self.dirty[l][t] = true;
            }
        }
    }
}

fn cache_path(path: &str) -> Option<PathBuf> {
    let md = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, md.len(), md.modified().ok(), CACHE_VERSION, BINS, FFT).hash(&mut h);
    Some(dirs::cache_dir()?.join("bb-chart-editor").join(format!("{:016x}.spec", h.finish())))
}

fn read_cache(p: &PathBuf) -> Option<(Meta, Vec<u8>)> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut head = [0u8; 24];
    f.read_exact(&mut head).ok()?;
    if &head[..8] != b"BBSPEC1\0" {
        return None;
    }
    let frames = u64::from_le_bytes(head[8..16].try_into().unwrap()) as usize;
    let sr = u32::from_le_bytes(head[16..20].try_into().unwrap());
    let hop = u32::from_le_bytes(head[20..24].try_into().unwrap());
    let mut data = Vec::with_capacity(frames * BINS);
    f.read_to_end(&mut data).ok()?;
    (data.len() == frames * BINS).then_some((Meta { sr, hop, frames }, data))
}

fn write_cache(p: &PathBuf, meta: Meta, data: &[u8]) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("tmp");
    let Ok(mut f) = std::fs::File::create(&tmp) else { return };
    let mut head = Vec::with_capacity(24);
    head.extend_from_slice(b"BBSPEC1\0");
    head.extend_from_slice(&(meta.frames as u64).to_le_bytes());
    head.extend_from_slice(&meta.sr.to_le_bytes());
    head.extend_from_slice(&meta.hop.to_le_bytes());
    if f.write_all(&head).and_then(|_| f.write_all(data)).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

struct Source {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::Decoder>,
    track: u32,
    sr: u32,
    /// packet timestamp units per sample
    ts_per_sample: f64,
    n_samples: Option<u64>,
}

fn open(path: &str) -> Result<Source, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = std::path::Path::new(path).extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| e.to_string())?;
    let format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("no audio track")?;
    let params = track.codec_params.clone();
    let sr = params.sample_rate.ok_or("unknown sample rate")?;
    let ts_per_sample = params
        .time_base
        .map(|tb| tb.denom as f64 / tb.numer as f64 / sr as f64)
        .unwrap_or(1.0);
    let decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| e.to_string())?;
    Ok(Source { track: track.id, format, decoder, sr, ts_per_sample, n_samples: params.n_frames })
}

struct Mel {
    /// per band: first fft bin and weights
    bands: Vec<(usize, Vec<f32>)>,
    window: Vec<f32>,
    scale: f32,
}

impl Mel {
    fn new(sr: u32) -> Mel {
        let hz_to_mel = |f: f64| 2595.0 * (1.0 + f / 700.0).log10();
        let mel_to_hz = |m: f64| 700.0 * (10f64.powf(m / 2595.0) - 1.0);
        let fmax = (sr as f64 / 2.0).min(16000.0);
        let (m0, m1) = (hz_to_mel(30.0), hz_to_mel(fmax));
        let pts: Vec<f64> = (0..BINS + 2)
            .map(|i| mel_to_hz(m0 + (m1 - m0) * i as f64 / (BINS + 1) as f64) * FFT as f64 / sr as f64)
            .collect();
        let bands = (0..BINS)
            .map(|b| {
                let (l, c, r) = (pts[b], pts[b + 1], pts[b + 2]);
                let first = l.floor().max(0.0) as usize;
                let last = (r.ceil() as usize).min(FFT / 2).max(first);
                let mut w: Vec<f32> = (first..=last)
                    .map(|k| {
                        let k = k as f64;
                        let v = if k <= c { (k - l) / (c - l).max(1e-9) } else { (r - k) / (r - c).max(1e-9) };
                        v.max(0.0) as f32
                    })
                    .collect();
                // narrow low bands can fall between bins
                if w.iter().all(|x| *x == 0.0) {
                    w = vec![0.0; last - first + 1];
                    let k = (c.round() as usize).clamp(first, last);
                    w[k - first] = 1.0;
                }
                (first, w)
            })
            .collect();
        let window: Vec<f32> = (0..FFT)
            .map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / FFT as f64).cos()) as f32)
            .collect();
        let sum: f32 = window.iter().sum();
        Mel { bands, window, scale: (2.0 / sum).powi(2) }
    }
}

/// Decodes [first, last) frames' worth of audio and sends their columns.
fn segment(path: &str, hop: usize, first: usize, last: usize, tx: &async_channel::Sender<Msg>) -> Result<(), String> {
    let mut src = open(path)?;
    let mel = Mel::new(src.sr);
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT);
    let mut input = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let mut power = vec![0f32; FFT / 2 + 1];

    let need_from = (first * hop) as i64 - FFT as i64 / 2;
    if first > 0 {
        // a second early, so whatever the decoder does right after a seek is long past
        let target = (need_from - src.sr as i64).max(0) as f64;
        let ts = (target * src.ts_per_sample) as u64;
        src.format
            .seek(SeekMode::Accurate, SeekTo::TimeStamp { ts, track_id: src.track })
            .map_err(|e| e.to_string())?;
        src.decoder.reset();
    }
    // mono samples starting at sample index `base`
    let mut buf: Vec<f32> = Vec::new();
    let mut base: i64 = 0;
    let mut next_frame = first;
    let mut out: Vec<u8> = Vec::with_capacity(CHUNK * BINS);
    let mut out_start = first;
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut eof = false;
    let mut pos_known: Option<i64> = None;

    while next_frame < last {
        // enough samples for next_frame?
        let need_to = (next_frame * hop) as i64 + FFT as i64 / 2;
        let have_to = pos_known.unwrap_or(i64::MIN);
        if have_to < need_to && !eof {
            let packet = match src.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(_)) | Err(SymError::ResetRequired) => {
                    eof = true;
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            if packet.track_id() != src.track {
                continue;
            }
            let pstart = (packet.ts() as f64 / src.ts_per_sample).round() as i64;
            let decoded = match src.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymError::DecodeError(_)) => continue,
                Err(e) => return Err(e.to_string()),
            };
            let spec = *decoded.spec();
            let ch = spec.channels.count().max(1);
            let sb = match &mut sample_buf {
                Some(sb) if sb.capacity() >= decoded.capacity() => sb,
                _ => {
                    sample_buf = Some(SampleBuffer::new(decoded.capacity() as u64, spec));
                    sample_buf.as_mut().unwrap()
                }
            };
            sb.copy_interleaved_ref(decoded);
            let samples = sb.samples();
            let n = samples.len() / ch;
            let mut skip = 0usize;
            match pos_known {
                None => base = pstart,
                Some(p) if pstart > p => buf.resize(buf.len() + (pstart - p) as usize, 0.0),
                Some(p) => skip = ((p - pstart) as usize).min(n),
            }
            for i in skip..n {
                let mut v = 0.0;
                for c in 0..ch {
                    v += samples[i * ch + c];
                }
                buf.push(v / ch as f32);
            }
            pos_known = Some(base + buf.len() as i64);
            continue;
        }
        // compute next_frame from buf
        let start = (next_frame * hop) as i64 - FFT as i64 / 2;
        for i in 0..FFT {
            let idx = start + i as i64 - base;
            let s = if idx >= 0 && (idx as usize) < buf.len() { buf[idx as usize] } else { 0.0 };
            input[i] = s * mel.window[i];
        }
        fft.process(&mut input, &mut spectrum).map_err(|e| e.to_string())?;
        for (p, c) in power.iter_mut().zip(&spectrum) {
            *p = c.norm_sqr();
        }
        for (first_bin, w) in &mel.bands {
            let mut e = 0f32;
            for (j, wj) in w.iter().enumerate() {
                e += power[first_bin + j] * wj;
            }
            let db = 10.0 * (e * mel.scale + 1e-12).log10();
            out.push(((db + DB_RANGE) / DB_RANGE * 255.0).clamp(0.0, 255.0) as u8);
        }
        next_frame += 1;
        if out.len() >= CHUNK * BINS || next_frame == last {
            let data = std::mem::replace(&mut out, Vec::with_capacity(CHUNK * BINS));
            if tx.send_blocking(Msg::Chunk { start: out_start, data }).is_err() {
                return Ok(());
            }
            out_start = next_frame;
        }
        // drop samples no later frame needs
        let keep_from = (next_frame * hop) as i64 - FFT as i64 / 2 - base;
        if keep_from > (1 << 20) {
            buf.drain(..keep_from as usize);
            base += keep_from;
        }
    }
    Ok(())
}

pub fn spawn(path: String) -> async_channel::Receiver<Msg> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        let cache = cache_path(&path);
        if let Some((meta, data)) = cache.as_ref().and_then(read_cache) {
            let _ = tx.send_blocking(Msg::Meta(meta));
            let _ = tx.send_blocking(Msg::Chunk { start: 0, data });
            let _ = tx.send_blocking(Msg::Done);
            return;
        }
        let src = match open(&path) {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send_blocking(Msg::Error(e));
                return;
            }
        };
        // ~5.8 ms at 44.1 kHz
        let hop = ((src.sr as f64 * 0.0058).round() as usize).max(32);
        let n_samples = match src.n_samples {
            Some(n) => n as usize,
            None => {
                let _ = tx.send_blocking(Msg::Error("unknown length".into()));
                return;
            }
        };
        let frames = n_samples.div_ceil(hop);
        let meta = Meta { sr: src.sr, hop: hop as u32, frames };
        drop(src);
        let _ = tx.send_blocking(Msg::Meta(meta));

        // segments write into this too, for the cache
        let full = std::sync::Mutex::new(vec![0u8; frames * BINS]);
        let (itx, irx) = async_channel::unbounded::<Msg>();
        let secs = n_samples as f64 / meta.sr as f64;
        let nseg = ((secs / 20.0).ceil() as usize).clamp(1, rayon::current_num_threads().max(1) * 4);
        let per = frames.div_ceil(nseg);
        let failed = std::sync::Mutex::new(None);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while let Ok(m) = irx.recv_blocking() {
                    if let Msg::Chunk { start, data } = &m {
                        let mut f = full.lock().unwrap();
                        let end = (start * BINS + data.len()).min(f.len());
                        f[start * BINS..end].copy_from_slice(&data[..end - start * BINS]);
                    }
                    if tx.send_blocking(m).is_err() {
                        break;
                    }
                }
            });
            rayon::scope(|rs| {
                for s in 0..nseg {
                    let (a, b) = (s * per, ((s + 1) * per).min(frames));
                    if a >= b {
                        continue;
                    }
                    let (itx, path, failed) = (itx.clone(), &path, &failed);
                    rs.spawn(move |_| {
                        if let Err(e) = segment(path, hop, a, b, &itx) {
                            *failed.lock().unwrap() = Some(e);
                        }
                    });
                }
            });
            drop(itx);
        });
        if let Some(e) = failed.into_inner().unwrap() {
            let _ = tx.send_blocking(Msg::Error(e));
            return;
        }
        if let Some(p) = cache {
            write_cache(&p, meta, &full.into_inner().unwrap());
        }
        let _ = tx.send_blocking(Msg::Done);
    });
    rx
}
