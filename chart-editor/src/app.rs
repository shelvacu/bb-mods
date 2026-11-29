//! Editor state shared by the canvas, inspector and toolbar.

use crate::bridge::Bridge;
use crate::doc::{Doc, Event, Op, Schema};
use crate::midi::Midi;
use crate::render::{FLAG_PENDING, FLAG_TAP, MidiInst, NoteInst, SegInst, kind, split};
use crate::settings::Settings;
use crate::spectro::Spectrogram;
use crate::timing::{BeatMap, Timing, TimingEvent, retimed, timing_events};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

pub const LANE_W: f64 = 30.0;
pub const HEADER_H: f64 = 20.0;
pub const MIN_NOTES_W: f64 = 160.0;

/// Note types in tool order (keys 1..9).
pub const TOOLS: &[(&str, &str)] = &[
    ("block", "Block"),
    ("side", "Side"),
    ("inverse", "Inverse"),
    ("mine", "Mine"),
    ("hold", "Hold"),
    ("mineHold", "Mine hold"),
    ("trace", "Trace"),
    ("bounce", "Bounce"),
    ("extraTap", "Extra tap"),
];

pub fn is_hold(ty: &str) -> bool {
    matches!(ty, "hold" | "mineHold" | "trace")
}

#[derive(Clone, PartialEq, Debug)]
pub enum Tool {
    Select,
    Place(String),
    /// drag the audio onto the beat grid; click adds a tempo change
    Timing,
}

#[derive(Default)]
pub struct Play {
    pub playing: bool,
    pub beat: f64,
    pub at: Option<Instant>,
    pub bpm: f64,
    pub rec: bool,
    pub started_from: Option<f64>,
}

pub struct Pending {
    pub events: Vec<Event>,
    pub beat_snap: f64,
    pub angle_snap: f64,
    pub shift_ms: f64,
}

pub struct View {
    pub beat: f64,
    pub target_beat: f64,
    pub ppb: f64,
    pub target_ppb: f64,
    /// zoom anchor: (beat, y) kept in place while ppb animates
    pub zoom_anchor: Option<(f64, f64)>,
    pub ac: f64,
    pub target_ac: f64,
    pub ppd: f64,
    pub w: f64,
    pub h: f64,
    pub cursor_frac: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Geo {
    pub h: f64,
    pub lane: (f64, f64),
    pub notes: (f64, f64),
    pub midi: Option<(f64, f64)>,
    pub spec: (f64, f64),
    pub cy: f64,
    pub vbeat: f64,
    pub ppb: f64,
    pub ac: f64,
    pub ppd: f64,
}

impl Geo {
    pub fn y(&self, beat: f64) -> f64 {
        self.cy - (beat - self.vbeat) * self.ppb
    }
    pub fn beat_at(&self, y: f64) -> f64 {
        self.vbeat + (self.cy - y) / self.ppb
    }
    pub fn ax(&self) -> f64 {
        (self.notes.0 + self.notes.1) / 2.0
    }
    pub fn x(&self, a: f64) -> f64 {
        self.ax() + (a - self.ac) * self.ppd
    }
    pub fn angle_at(&self, x: f64) -> f64 {
        self.ac + (x - self.ax()) / self.ppd
    }
    /// (earliest, latest) visible beat
    pub fn beats(&self) -> (f64, f64) {
        (self.beat_at(self.h), self.beat_at(0.0))
    }
    pub fn angles(&self) -> (f64, f64) {
        (self.angle_at(self.notes.0), self.angle_at(self.notes.1))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Head,
    Tail,
    Body,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub id: String,
    pub part: Part,
}

/// Instances of a set of events, sorted by beat, with the event each came from.
#[derive(Default)]
pub struct Built {
    pub notes: Vec<NoteInst>,
    pub note_beats: Vec<f64>,
    pub note_ev: Vec<u32>,
    pub segs: Vec<SegInst>,
    pub seg_b0: Vec<f64>,
    pub seg_ev: Vec<u32>,
    pub seg_maxlen: f64,
    pub lane: Vec<NoteInst>,
    pub lane_beats: Vec<f64>,
    pub lane_ev: Vec<u32>,
    /// unwrapped angle extent, for how many copies to draw
    pub amin: f64,
    pub amax: f64,
}

fn ease(name: &str, t: f64) -> f64 {
    use std::f64::consts::PI;
    let (dir, shape) = ["inOut", "outIn", "in", "out"]
        .iter()
        .find_map(|p| {
            let rest = name.strip_prefix(p)?;
            rest.chars().next().filter(|c| c.is_uppercase()).map(|_| (*p, rest))
        })
        .unwrap_or(("", name));
    let f_in = |t: f64| -> f64 {
        match shape {
            "Sine" => 1.0 - (t * PI / 2.0).cos(),
            "Quad" => t * t,
            "Cubic" => t.powi(3),
            "Quart" => t.powi(4),
            "Quint" => t.powi(5),
            "Expo" => {
                if t == 0.0 {
                    0.0
                } else {
                    2f64.powf(10.0 * (t - 1.0))
                }
            }
            "Circ" => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
            "SquaredCirc" => (1.0 - (1.0 - t * t).max(0.0).sqrt()).powi(2),
            "Back" => t * t * (2.70158 * t - 1.70158),
            "Elastic" => {
                if t == 0.0 || t == 1.0 {
                    t
                } else {
                    -(2f64.powf(10.0 * (t - 1.0))) * ((t - 1.075) * 2.0 * PI / 0.3).sin()
                }
            }
            "Bounce" => {
                let b = |x: f64| {
                    if x < 1.0 / 2.75 {
                        7.5625 * x * x
                    } else if x < 2.0 / 2.75 {
                        let x = x - 1.5 / 2.75;
                        7.5625 * x * x + 0.75
                    } else if x < 2.5 / 2.75 {
                        let x = x - 2.25 / 2.75;
                        7.5625 * x * x + 0.9375
                    } else {
                        let x = x - 2.625 / 2.75;
                        7.5625 * x * x + 0.984375
                    }
                };
                1.0 - b(1.0 - t)
            }
            _ => t,
        }
    };
    let out = |t: f64| 1.0 - f_in(1.0 - t);
    match dir {
        "in" => f_in(t),
        "out" => out(t),
        "inOut" => {
            if t < 0.5 {
                f_in(2.0 * t) / 2.0
            } else {
                0.5 + out(2.0 * t - 1.0) / 2.0
            }
        }
        "outIn" => {
            if t < 0.5 {
                out(2.0 * t) / 2.0
            } else {
                0.5 + f_in(2.0 * t - 1.0) / 2.0
            }
        }
        _ => t,
    }
}

fn note_kind(ty: &str) -> f32 {
    match ty {
        "block" => kind::BLOCK,
        "inverse" => kind::INVERSE,
        "side" => kind::SIDE,
        "mine" => kind::MINE,
        "extraTap" => kind::EXTRA_TAP,
        "bounce" => kind::BOUNCE,
        "hold" => kind::HOLD,
        "mineHold" => kind::MINE_HOLD,
        "trace" => kind::TRACE,
        _ => kind::OTHER,
    }
}

pub fn build<'a>(events: impl Iterator<Item = (u32, &'a Event)>, schema: &Schema, flags: f32) -> Built {
    let mut notes: Vec<(f64, NoteInst, u32)> = Vec::new();
    let mut segs: Vec<(f64, SegInst, u32)> = Vec::new();
    let mut lane: Vec<(f64, NoteInst, u32)> = Vec::new();
    let mut b = Built { amin: 0.0, amax: 360.0, ..Default::default() };
    let note = |beat: f64, angle: f64, k: f32, f: f32| {
        let (bhi, blo) = split(beat);
        NoteInst { bhi, blo, angle: angle as f32, kind: k, flags: f }
    };
    for (i, e) in events {
        let ty = e.ty();
        let t = e.time();
        if !schema.is_chart(ty) && !TOOLS.iter().any(|x| x.0 == ty) {
            lane.push((t, note(t, 0.0, kind::LANE, flags), i));
            continue;
        }
        let raw = e.angle();
        let a = raw.rem_euclid(360.0);
        let wrap = a - raw;
        let tap = if e.flag("tap") { FLAG_TAP } else { 0.0 };
        let k = note_kind(ty);
        notes.push((t, note(t, a, k, flags + tap), i));
        if is_hold(ty) {
            let dur = e.num("duration").unwrap_or(0.0).max(0.0);
            let a2 = e.num("angle2").unwrap_or(raw) + wrap;
            let ename = e
                .obj
                .get(if ty == "trace" { "traceEase" } else { "holdEase" })
                .and_then(Value::as_str)
                .unwrap_or("linear");
            let curved = ename != "linear";
            let n = ((dur * if curved { 24.0 } else { 1.0 }).max((a2 - a).abs() / 6.0).ceil() as usize).clamp(1, 512);
            let sk = match ty {
                "mineHold" => 1.0,
                "trace" => 2.0,
                _ => 0.0,
            };
            let mut prev = (t, a);
            for s in 1..=n {
                let f = s as f64 / n as f64;
                let p = (t + dur * f, a + (a2 - a) * ease(ename, f));
                let (b0hi, b0lo) = split(prev.0);
                let (b1hi, b1lo) = split(p.0);
                segs.push((
                    prev.0,
                    SegInst { b0hi, b0lo, a0: prev.1 as f32, b1hi, b1lo, a1: p.1 as f32, kind: sk, flags },
                    i,
                ));
                b.amin = b.amin.min(p.1);
                b.amax = b.amax.max(p.1);
                prev = p;
            }
            b.seg_maxlen = b.seg_maxlen.max(dur);
            let tk = match ty {
                "mineHold" => kind::MINE_HOLD_TAIL,
                "trace" => kind::TRACE_TAIL,
                _ => kind::HOLD_TAIL,
            };
            notes.push((t + dur, note(t + dur, a2, tk, flags), i));
            b.amin = b.amin.min(a2);
            b.amax = b.amax.max(a2);
        } else if ty == "bounce" {
            let count = e.num("bounces").unwrap_or(1.0).clamp(0.0, 64.0) as usize;
            let delay = e.num("delay").unwrap_or(1.0);
            let rot = e.num("rotation").unwrap_or(0.0);
            for j in 1..=count {
                let (bt, ba) = (t + delay * j as f64, a + rot * j as f64);
                notes.push((bt, note(bt, ba.rem_euclid(360.0), kind::BOUNCE_GHOST, flags), i));
            }
        }
    }
    notes.sort_by(|x, y| x.0.total_cmp(&y.0));
    segs.sort_by(|x, y| x.0.total_cmp(&y.0));
    lane.sort_by(|x, y| x.0.total_cmp(&y.0));
    for (bt, n, i) in notes {
        b.note_beats.push(bt);
        b.notes.push(n);
        b.note_ev.push(i);
    }
    for (bt, s, i) in segs {
        b.seg_b0.push(bt);
        b.segs.push(s);
        b.seg_ev.push(i);
    }
    for (bt, n, i) in lane {
        b.lane_beats.push(bt);
        b.lane.push(n);
        b.lane_ev.push(i);
    }
    b
}

pub fn range(beats: &[f64], lo: f64, hi: f64) -> (usize, usize) {
    let a = beats.partition_point(|b| *b < lo);
    let z = beats.partition_point(|b| *b <= hi);
    (a, z.max(a) - a)
}

pub fn wrap_diff(a: f64, b: f64) -> f64 {
    (a - b + 180.0).rem_euclid(360.0) - 180.0
}

pub enum Drag {
    None,
    /// pressed, not yet moved far enough to count as a drag
    Press { x: f64, y: f64, hit: Option<Hit>, in_lane: bool },
    Move { anchor: String, start_beat: f64, start_angle: f64, db: f64, da: f64, free_angle: bool },
    Tail { id: String, start: Event },
    Box { b0: f64, a0: f64, b1: f64, a1: f64, add: bool },
    Place { ev: Event },
    Pan { x: f64, y: f64 },
    Scrub { y: f64, moved: bool },
    Divider { which: u8, x: f64, w: f64 },
    /// right button held on the spectrogram or MIDI: listening there
    Listen,
    /// timing tool: the song time grabbed, and whether shift moves the offset
    Retime { sec: f64, offset: bool, moved: bool },
    MidiBox { b0: f64, k0: f64, b1: f64, k1: f64, add: bool },
}

pub struct App {
    pub bridge: Bridge,
    pub connected: bool,
    /// the game's mod speaks another protocol version: why, for the user
    pub incompatible: Option<String>,
    pub doc: Doc,
    pub schema: Schema,
    pub schema_gen: u64,
    pub timing: Timing,
    pub settings: Settings,
    pub view: View,
    pub tool: Tool,
    pub sel: HashSet<String>,
    pub sel_gen: u64,
    pub base: Built,
    pub built_gen: (u64, u64),
    pub moving: Option<Built>,
    pub moving_gen: u64,
    pub hidden: HashSet<String>,
    pub pending: Option<Pending>,
    pub pending_built: Built,
    pub pending_gen: u64,
    pub ghost: Option<Event>,
    pub play: Play,
    pub midi: Option<Midi>,
    pub midi_gen: u64,
    /// MIDI note onsets in beats (sorted), and their instances
    pub midi_beats: Vec<f64>,
    pub midi_inst: Vec<MidiInst>,
    pub midi_onsets: Vec<f64>,
    pub midi_built: (u64, u64),
    pub spec: Option<Spectrogram>,
    pub spec_error: Option<String>,
    pub clipboard: Vec<Event>,
    pub drag: Drag,
    pub hover: Option<Hit>,
    pub mouse: Option<(f64, f64)>,
    pub mouse_start: Option<(f64, f64)>,
    pub error: Option<(String, Instant)>,
    pub next_cid: u64,
    cid_prefix: String,
    pub last_seek_sent: Option<(f64, Instant)>,
    pub seek_dirty: bool,
    pub preview: Option<crate::audio::Player>,
    /// the user scrolled during a preview; restart it there once they stop
    pub preview_seek: Option<Instant>,
    pub listen: Option<Listen>,
    ticks_key: (u64, u64, u64, String),
    /// index into midi.notes of each midi_inst
    pub midi_idx: Vec<u32>,
    pub midi_sel: HashSet<u32>,
    pub midi_sel_gen: u64,
    /// tempo map shown while dragging with the timing tool
    pub timing_preview: Option<Timing>,
    /// (timing events before, after) of the running timing drag
    pub retime_plan: Option<(Vec<TimingEvent>, Vec<TimingEvent>)>,
    /// where the running timing drag moves (notes, audio-locked things)
    pub retime_map: Option<(Option<BeatMap>, BeatMap)>,
    pub midi_maxlen: f64,
    /// song times of tap-tempo taps
    pub taps: Vec<f64>,
}

fn midi_color(track: u16) -> [f32; 3] {
    let h = (track as f32 * 0.618034).fract();
    let s = 0.55;
    let v = 0.95;
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - f * s), v * (1.0 - (1.0 - f) * s));
    match i as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

impl App {
    pub fn new(bridge: Bridge) -> App {
        let settings = Settings::load();
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        App {
            bridge,
            connected: false,
            incompatible: None,
            doc: Doc::default(),
            schema: Schema::default(),
            schema_gen: 0,
            timing: Timing::default(),
            view: View {
                beat: 0.0,
                target_beat: 0.0,
                ppb: settings.ppb,
                target_ppb: settings.ppb,
                zoom_anchor: None,
                ac: 0.0,
                target_ac: 0.0,
                ppd: settings.ppd,
                w: 800.0,
                h: 600.0,
                cursor_frac: 0.15,
            },
            settings,
            tool: Tool::Select,
            sel: HashSet::new(),
            sel_gen: 0,
            base: Built::default(),
            built_gen: (u64::MAX, u64::MAX),
            moving: None,
            moving_gen: 0,
            hidden: HashSet::new(),
            pending: None,
            pending_built: Built::default(),
            pending_gen: 0,
            ghost: None,
            play: Play::default(),
            midi: None,
            midi_gen: 0,
            midi_beats: Vec::new(),
            midi_inst: Vec::new(),
            midi_onsets: Vec::new(),
            midi_built: (u64::MAX, u64::MAX),
            spec: None,
            spec_error: None,
            clipboard: Vec::new(),
            drag: Drag::None,
            hover: None,
            mouse: None,
            mouse_start: None,
            error: None,
            next_cid: 0,
            cid_prefix: format!("c{ms:x}-"),
            last_seek_sent: None,
            seek_dirty: false,
            preview: None,
            preview_seek: None,
            listen: None,
            ticks_key: (u64::MAX, 0, 0, String::new()),
            midi_idx: Vec::new(),
            midi_sel: HashSet::new(),
            midi_sel_gen: 0,
            timing_preview: None,
            retime_plan: None,
            retime_map: None,
            midi_maxlen: 0.0,
            taps: Vec::new(),
        }
    }

    pub fn geo(&self) -> Geo {
        let v = &self.view;
        let w = v.w;
        let spec_w = self.settings.spec_w.clamp(40.0, (w - LANE_W - MIN_NOTES_W).max(40.0));
        let spec = (w - spec_w, w);
        let midi = if self.settings.show_midi {
            let mw = self.settings.midi_w.clamp(40.0, (spec.0 - LANE_W - MIN_NOTES_W).max(40.0));
            Some((spec.0 - mw, spec.0))
        } else {
            None
        };
        let notes_end = midi.map(|m| m.0).unwrap_or(spec.0);
        Geo {
            h: v.h,
            lane: (0.0, LANE_W),
            notes: (LANE_W, notes_end),
            midi,
            spec,
            cy: v.h * (1.0 - v.cursor_frac),
            vbeat: v.beat,
            ppb: v.ppb,
            ac: v.ac,
            ppd: v.ppd,
        }
    }

    /// Playing the preview from the cursor (not listening elsewhere).
    pub fn previewing(&self) -> bool {
        self.listen.is_none() && self.audio_playing()
    }

    pub fn audio_playing(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| p.playing())
    }

    /// Where the audio is, while listening away from the cursor.
    pub fn listen_beat(&self) -> Option<f64> {
        self.listen.as_ref()?;
        let p = self.preview.as_ref().filter(|p| p.playing())?;
        Some(self.timing.sec_to_beat(p.position()))
    }

    pub fn now_beat(&self) -> f64 {
        if self.previewing() {
            let p = self.preview.as_ref().unwrap();
            return self.timing.sec_to_beat(p.position());
        }
        if self.play.playing {
            let dt = self.play.at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0).min(0.1);
            self.play.beat + dt * self.play.bpm / 60.0
        } else {
            self.view.target_beat
        }
    }

    pub fn flash_error(&mut self, msg: impl Into<String>) {
        self.error = Some((msg.into(), Instant::now()));
    }

    // derived data ----------------------------------------------------------

    /// Rebuilds instance data that's out of date. Returns which GPU buffers
    /// need uploading: (base, pending, midi).
    pub fn rebuild(&mut self) -> (bool, bool, bool) {
        let mut up = (false, false, false);
        let key = (self.doc.version, self.sel_gen ^ (self.schema_gen << 32));
        if key != self.built_gen {
            if self.doc.version != self.built_gen.0 {
                self.timing = Timing::from_doc(&self.doc);
            }
            self.built_gen = key;
            let hidden = &self.hidden;
            let sel = &self.sel;
            let mut b = build(
                self.doc.events.iter().enumerate().filter(|(_, e)| !hidden.contains(&e.id)).map(|(i, e)| (i as u32, e)),
                &self.schema,
                0.0,
            );
            for (s, ev) in b.segs.iter_mut().zip(&b.seg_ev) {
                if sel.contains(&self.doc.events[*ev as usize].id) {
                    s.flags += 4.0;
                }
            }
            self.base = b;
            up.0 = true;
        }
        if self.pending_gen != 0 {
            self.pending_gen = 0;
            self.pending_built = match &self.pending {
                Some(p) => build(p.events.iter().map(|e| (u32::MAX, e)), &self.schema, FLAG_PENDING),
                None => Built::default(),
            };
            up.1 = true;
        }
        let mkey = (self.midi_gen, self.doc.version);
        if mkey != self.midi_built {
            self.midi_built = mkey;
            self.rebuild_midi();
            up.2 = true;
        }
        up
    }

    fn rebuild_midi(&mut self) {
        self.midi_inst.clear();
        self.midi_idx.clear();
        self.midi_beats.clear();
        self.midi_onsets.clear();
        let Some(m) = &self.midi else { return };
        let ls = self.settings.levels.get(&self.doc.snap.path).cloned().unwrap_or_default();
        let off = ls.midi_offset_ms / 1000.0;
        for (ni, n) in m.notes.iter().enumerate() {
            if ls.hidden_tracks.contains(&(n.track as usize)) {
                continue;
            }
            let b0 = self.timing.sec_to_beat(n.start + off);
            let b1 = self.timing.sec_to_beat(n.end + off);
            let (bhi, blo) = split(b0);
            let c = midi_color(n.track);
            let a = 0.35 + 0.65 * n.vel as f32 / 127.0;
            self.midi_inst.push(MidiInst { bhi, blo, len: (b1 - b0) as f32, key: n.key as f32, color: [c[0], c[1], c[2], a] });
            self.midi_beats.push(b0);
            self.midi_idx.push(ni as u32);
        }
        self.midi_maxlen = self.midi_inst.iter().map(|m| m.len as f64).fold(0.0, f64::max);
        let mut on = self.midi_beats.clone();
        on.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        self.midi_onsets = on;
    }

    /// Rings for the selected notes, and their beats.
    pub fn selection_insts(&self) -> (Vec<NoteInst>, Vec<f64>) {
        let (mut out, mut beats) = (Vec::new(), Vec::new());
        for ((n, ev), b) in self.base.notes.iter().zip(&self.base.note_ev).zip(&self.base.note_beats) {
            if n.kind != kind::BOUNCE_GHOST && self.sel.contains(&self.doc.events[*ev as usize].id) {
                out.push(NoteInst { kind: kind::RING, ..*n });
                beats.push(*b);
            }
        }
        (out, beats)
    }

    pub fn lane_insts(&self) -> Vec<NoteInst> {
        self.base
            .lane
            .iter()
            .zip(&self.base.lane_ev)
            .map(|(n, ev)| {
                let sel = self.sel.contains(&self.doc.events[*ev as usize].id);
                NoteInst { kind: if sel { kind::RING } else { kind::LANE }, ..*n }
            })
            .collect()
    }

    // hit testing -----------------------------------------------------------

    pub fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        let g = self.geo();
        if x >= g.lane.0 && x < g.lane.1 {
            let (lo, hi) = (g.beat_at(y + 7.0), g.beat_at(y - 7.0));
            let (a, n) = range(&self.base.lane_beats, lo, hi);
            return (a..a + n)
                .min_by(|i, j| {
                    let d = |k: usize| (g.y(self.base.lane_beats[k]) - y).abs();
                    d(*i).total_cmp(&d(*j))
                })
                .map(|k| Hit { id: self.doc.events[self.base.lane_ev[k] as usize].id.clone(), part: Part::Head });
        }
        if !(x >= g.notes.0 && x < g.notes.1) {
            return None;
        }
        let r = 9.0;
        let ma = g.angle_at(x);
        let (lo, hi) = (g.beat_at(y + r), g.beat_at(y - r));
        let (a, n) = range(&self.base.note_beats, lo, hi);
        let mut best: Option<(f64, usize)> = None;
        for k in a..a + n {
            let ni = &self.base.notes[k];
            if ni.kind == kind::BOUNCE_GHOST {
                continue;
            }
            let dx = wrap_diff(ni.angle as f64, ma) * g.ppd;
            let dy = g.y(self.base.note_beats[k]) - y;
            let d = (dx * dx + dy * dy).sqrt();
            if d < r && best.is_none_or(|b| d < b.0) {
                best = Some((d, k));
            }
        }
        if let Some((_, k)) = best {
            let ni = &self.base.notes[k];
            let part = if (kind::HOLD_TAIL..=kind::TRACE_TAIL).contains(&ni.kind) { Part::Tail } else { Part::Head };
            return Some(Hit { id: self.doc.events[self.base.note_ev[k] as usize].id.clone(), part });
        }
        // hold bodies
        let (a, n) = range(&self.base.seg_b0, lo - self.base.seg_maxlen, hi);
        let mut best: Option<(f64, usize)> = None;
        for k in a..a + n {
            let s = &self.base.segs[k];
            let b0 = s.b0hi as f64 + s.b0lo as f64;
            let b1 = s.b1hi as f64 + s.b1lo as f64;
            let mid = (s.a0 as f64 + s.a1 as f64) / 2.0;
            let mx = ma + ((mid - ma) / 360.0).round() * 360.0;
            let p = (g.x(mx), y);
            let (p0, p1) = ((g.x(s.a0 as f64), g.y(b0)), (g.x(s.a1 as f64), g.y(b1)));
            let d = seg_dist(p, p0, p1);
            if d < 6.0 && best.is_none_or(|b| d < b.0) {
                best = Some((d, k));
            }
        }
        best.map(|(_, k)| Hit { id: self.doc.events[self.base.seg_ev[k] as usize].id.clone(), part: Part::Body })
    }

    /// Ids of chart notes whose head is inside a beat/unwrapped-angle box.
    pub fn box_select(&self, b0: f64, a0: f64, b1: f64, a1: f64) -> HashSet<String> {
        let (blo, bhi) = (b0.min(b1), b0.max(b1));
        let (alo, ahi) = (a0.min(a1), a0.max(a1));
        let (s, n) = range(&self.base.note_beats, blo, bhi);
        let mut out = HashSet::new();
        for k in s..s + n {
            let ni = &self.base.notes[k];
            if ni.kind == kind::BOUNCE_GHOST {
                continue;
            }
            let a = ni.angle as f64;
            let kmin = ((alo - a) / 360.0).ceil();
            if a + kmin * 360.0 <= ahi {
                out.insert(self.doc.events[self.base.note_ev[k] as usize].id.clone());
            }
        }
        out
    }

    // snapping ----------------------------------------------------------------

    pub fn snap_beat(&self, b: f64, free: bool) -> f64 {
        if free {
            return b;
        }
        if self.settings.snap_midi && !self.midi_onsets.is_empty() {
            let tol = 8.0 / self.view.ppb;
            let i = self.midi_onsets.partition_point(|x| *x < b);
            let near = [i.wrapping_sub(1), i]
                .iter()
                .filter_map(|&j| self.midi_onsets.get(j))
                .copied()
                .min_by(|x, y| (x - b).abs().total_cmp(&(y - b).abs()));
            if let Some(n) = near.filter(|n| (n - b).abs() <= tol) {
                return n;
            }
        }
        let s = self.settings.beat_snap as f64;
        if s == 0.0 { b } else { (b * s).round() / s }
    }

    pub fn snap_angle(&self, a: f64, free: bool) -> f64 {
        let d = self.settings.angle_snap as f64;
        if free || d == 0.0 {
            a
        } else {
            let step = 360.0 / d;
            (a / step).round() * step
        }
    }

    pub fn beat_step(&self) -> f64 {
        let s = self.settings.beat_snap;
        if s == 0 { 0.25 } else { 1.0 / s as f64 }
    }

    pub fn angle_step(&self) -> f64 {
        let d = self.settings.angle_snap;
        if d == 0 { 360.0 / 64.0 } else { 360.0 / d as f64 }
    }

    // edits -------------------------------------------------------------------

    pub fn new_id(&mut self) -> String {
        self.next_cid += 1;
        format!("{}{}", self.cid_prefix, self.next_cid)
    }

    /// Sends an edit to the game and applies it locally right away.
    pub fn edit(&mut self, label: &str, ops: Vec<Op>) -> bool {
        if ops.is_empty() {
            return true;
        }
        if !self.connected || !self.doc.loaded {
            self.flash_error("not connected to a level in the game's editor");
            return false;
        }
        let msg = json!({"t": "edit", "label": label, "ops": ops.iter().map(Op::to_json).collect::<Vec<_>>()});
        if !self.bridge.send(&msg) {
            self.flash_error("lost the connection to the game");
            return false;
        }
        self.doc.apply(&ops);
        true
    }

    pub fn send(&mut self, v: Value) {
        if let Some(m) = &self.incompatible {
            let m = m.clone();
            self.flash_error(m);
            return;
        }
        if !self.bridge.send(&v) {
            self.flash_error("not connected to the game");
        }
    }

    pub fn set_selection(&mut self, ids: HashSet<String>, tell_game: bool) {
        if ids != self.sel {
            self.sel = ids;
            self.sel_gen += 1;
            if tell_game {
                let ids: Vec<&String> = self.sel.iter().collect();
                let _ = self.bridge.send(&json!({"t": "select", "ids": ids}));
            }
        }
    }

    /// A new event of `ty` with the schema's non-optional defaults.
    pub fn new_event(&mut self, ty: &str, time: f64, angle: f64) -> Event {
        let mut obj = Map::new();
        obj.insert("type".into(), json!(ty));
        obj.insert("time".into(), json!(time));
        obj.insert("angle".into(), json!(angle));
        if let Some(t) = self.schema.types.get(ty) {
            for p in &t.props {
                if p.opt_bool("optional") || p.opt_bool("trueOrNil") || obj.contains_key(&p.key) {
                    continue;
                }
                if let Some(d) = p.opts.get("default") {
                    obj.insert(p.key.clone(), d.clone());
                }
            }
        }
        if is_hold(ty) {
            obj.insert("angle2".into(), json!(angle));
            obj.insert("duration".into(), json!(1.0));
        }
        Event { id: self.new_id(), obj }
    }

    /// set ops that move `ids` by db beats and da degrees, keeping angles in [0, 360)
    pub fn move_ops(&self, ids: &HashSet<String>, db: f64, da: f64) -> Vec<Op> {
        let mut ops = Vec::new();
        for id in ids {
            let Some(e) = self.doc.get(id) else { continue };
            let mut set = Map::new();
            if db != 0.0 {
                set.insert("time".into(), json!(round(e.time() + db)));
            }
            if da != 0.0 || e.angle().rem_euclid(360.0) != e.angle() {
                let na = e.angle() + da;
                let wrap = na.rem_euclid(360.0) - na;
                set.insert("angle".into(), json!(round(na + wrap)));
                if is_hold(e.ty()) {
                    let a2 = e.num("angle2").unwrap_or(e.angle());
                    set.insert("angle2".into(), json!(round(a2 + da + wrap)));
                }
            }
            if !set.is_empty() {
                ops.push(Op::Set { id: id.clone(), set, unset: Vec::new() });
            }
        }
        ops
    }

    pub fn delete_selection(&mut self) {
        let ops: Vec<Op> = self.sel.iter().map(|id| Op::Del(id.clone())).collect();
        if self.edit("Delete", ops) {
            self.set_selection(HashSet::new(), false);
        }
    }

    pub fn mirror_selection(&mut self) {
        let mut ops = Vec::new();
        for id in &self.sel {
            let Some(e) = self.doc.get(id) else { continue };
            if !self.schema.is_chart(e.ty()) {
                continue;
            }
            let mut set = Map::new();
            let na = (360.0 - e.angle()).rem_euclid(360.0);
            set.insert("angle".into(), json!(round(na)));
            if is_hold(e.ty()) {
                let a2 = e.num("angle2").unwrap_or(e.angle());
                set.insert("angle2".into(), json!(round(na - (a2 - e.angle()))));
            }
            if let Some(r) = e.num("rotation") {
                set.insert("rotation".into(), json!(-r));
            }
            ops.push(Op::Set { id: id.clone(), set, unset: Vec::new() });
        }
        self.edit("Mirror", ops);
    }

    pub fn copy_selection(&mut self) {
        let mut evs: Vec<Event> = self.sel.iter().filter_map(|id| self.doc.get(id).cloned()).collect();
        let t0 = evs.iter().map(Event::time).fold(f64::INFINITY, f64::min);
        for e in &mut evs {
            e.obj.insert("time".into(), json!(e.time() - t0));
        }
        self.clipboard = evs;
    }

    pub fn paste(&mut self) {
        let at = self.snap_beat(self.view.target_beat, false);
        let mut ops = Vec::new();
        let mut ids = HashSet::new();
        for e in self.clipboard.clone() {
            let mut n = e.clone();
            n.id = self.new_id();
            n.obj.insert("time".into(), json!(round(e.time() + at)));
            ids.insert(n.id.clone());
            ops.push(Op::Add(n));
        }
        if self.edit("Paste", ops) {
            self.set_selection(ids, false);
        }
    }

    pub fn select_all(&mut self) {
        let ids = self.doc.events.iter().filter(|e| self.schema.is_chart(e.ty())).map(|e| e.id.clone()).collect();
        self.set_selection(ids, false);
    }

    // view ----------------------------------------------------------------

    pub fn scroll_to(&mut self, beat: f64) {
        self.view.zoom_anchor = None;
        self.view.target_beat = beat;
        self.seek_dirty = true;
    }

    pub fn zoom_at(&mut self, factor: f64, y: f64) {
        let g = self.geo();
        let anchor = (g.beat_at(y), y);
        self.view.target_ppb = (self.view.target_ppb * factor).clamp(0.002, 4000.0);
        self.view.zoom_anchor = Some(anchor);
    }

    /// One animation step. Returns whether anything is still moving.
    pub fn animate(&mut self, dt: f64) -> bool {
        let k = 1.0 - (-dt * 22.0).exp();
        let v = &mut self.view;
        let mut moving = false;
        if (v.ppb - v.target_ppb).abs() > v.target_ppb * 1e-4 {
            v.ppb *= (v.target_ppb / v.ppb).powf(k);
            moving = true;
        } else {
            v.ppb = v.target_ppb;
        }
        if let Some((b, y)) = v.zoom_anchor {
            // keep the beat under the mouse where it was
            let cy = v.h * (1.0 - v.cursor_frac);
            v.target_beat = b - (cy - y) / v.ppb;
            v.beat = v.target_beat;
            if !moving {
                v.zoom_anchor = None;
                self.seek_dirty = true;
            }
        }
        if self.previewing() && self.settings.follow_play && self.preview_seek.is_none() {
            let b = self.now_beat();
            let v = &mut self.view;
            v.beat = b;
            v.target_beat = b;
            moving = true;
        } else if self.play.playing && self.settings.follow_play {
            let b = {
                let dt = self.play.at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0).min(0.1);
                self.play.beat + dt * self.play.bpm / 60.0
            };
            let v = &mut self.view;
            v.beat = b;
            v.target_beat = b;
            moving = true;
        } else {
            let v = &mut self.view;
            let d = v.target_beat - v.beat;
            if d.abs() * v.ppb > 0.05 {
                v.beat += d * k;
                moving = true;
            } else {
                v.beat = v.target_beat;
            }
        }
        let v = &mut self.view;
        let d = v.target_ac - v.ac;
        if d.abs() * v.ppd > 0.05 {
            v.ac += d * k;
            moving = true;
        } else {
            v.ac = v.target_ac;
        }
        moving || self.play.playing || self.audio_playing() || self.preview_seek.is_some() || self.listen.is_some()
    }

    pub fn level_settings_mut(&mut self) -> &mut crate::settings::LevelSettings {
        let path = self.doc.snap.path.clone();
        self.settings.level(&path)
    }

    pub fn hidden_ids_for_drag(&mut self) {
        self.hidden = self.sel.clone();
        self.built_gen = (u64::MAX, u64::MAX);
        let sel = &self.sel;
        self.moving = Some(build(
            self.doc.events.iter().enumerate().filter(|(_, e)| sel.contains(&e.id)).map(|(i, e)| (i as u32, e)),
            &self.schema,
            0.0,
        ));
        self.moving_gen += 1;
    }

    pub fn end_drag_hiding(&mut self) {
        if !self.hidden.is_empty() || self.moving.is_some() {
            self.hidden.clear();
            self.moving = None;
            self.moving_gen += 1;
            self.built_gen = (u64::MAX, u64::MAX);
        }
    }

    pub fn set_moving(&mut self, evs: &[Event]) {
        self.moving = Some(build(evs.iter().map(|e| (u32::MAX, e)), &self.schema, 0.0));
        self.moving_gen += 1;
    }
}

pub struct Listen {
    /// cursor preview to pick up again afterwards
    pub resume: Option<f64>,
    pub started: Instant,
    pub want: Option<f64>,
    pub at: f64,
}

/// To `places` decimals, for values computed rather than typed.
pub fn round_to(x: f64, places: i32) -> f64 {
    let m = 10f64.powi(places);
    (x * m).round() / m
}

/// Rounds away float noise (0.1 + 0.2) so saved charts stay tidy.
pub fn round(x: f64) -> f64 {
    let r = (x * 1e6).round() / 1e6;
    if (r - x).abs() < 1e-9 { r } else { x }
}

fn seg_dist(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

pub fn pending_from(v: &Value) -> Option<Pending> {
    let evs = v.get("events")?.as_array()?;
    let events = evs
        .iter()
        .enumerate()
        .filter_map(|(i, e)| Some(Event { id: format!("p{i}"), obj: e.as_object()?.clone() }))
        .collect();
    let n = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    Some(Pending { events, beat_snap: n("beatSnap"), angle_snap: n("angleSnap"), shift_ms: n("shiftMs") })
}

pub type Shared = std::rc::Rc<std::cell::RefCell<App>>;

#[allow(dead_code)]
pub fn type_counts(app: &App) -> HashMap<String, usize> {
    let mut m = HashMap::new();
    for id in &app.sel {
        if let Some(e) = app.doc.get(id) {
            *m.entry(e.ty().to_string()).or_insert(0) += 1;
        }
    }
    m
}

impl App {
    // preview -----------------------------------------------------------------

    pub fn preview_toggle(&mut self) {
        if self.previewing() {
            self.preview_stop();
        } else {
            let b = self.view.target_beat;
            self.preview_from(b);
        }
    }

    pub fn preview_stop(&mut self) {
        if !self.previewing() {
            return;
        }
        let b = self.now_beat();
        if let Some(p) = self.preview.as_mut() {
            p.stop();
        }
        self.view.target_beat = b;
        self.view.beat = b;
        self.seek_dirty = true;
        self.preview_seek = None;
    }

    /// Plays from `beat` without moving the cursor, until `listen_stop`.
    pub fn listen_at(&mut self, beat: f64) {
        let now = Instant::now();
        match &mut self.listen {
            Some(l) => {
                if (beat - l.at).abs() * self.view.ppb < 2.0 {
                    return;
                }
                l.at = beat;
                // restarting decodes from a seek; don't on every motion event
                l.want = Some(beat);
                if now.duration_since(l.started).as_millis() < 80 {
                    return;
                }
            }
            None => {
                let resume = self.previewing().then(|| self.now_beat());
                if let Some(p) = self.preview.as_mut() {
                    p.stop();
                }
                self.preview_seek = None;
                self.listen = Some(Listen { resume, started: now, want: Some(beat), at: beat });
            }
        }
        self.listen_tick();
    }

    /// Starts a listen restart that `listen_at` held back.
    pub fn listen_tick(&mut self) {
        let Some(l) = &mut self.listen else { return };
        let Some(b) = l.want.take() else { return };
        l.started = Instant::now();
        let (resume, at) = (l.resume, l.at);
        self.preview_from(b);
        self.listen = Some(Listen { resume, started: Instant::now(), want: None, at });
    }

    pub fn listen_stop(&mut self) {
        let Some(l) = self.listen.take() else { return };
        if let Some(p) = self.preview.as_mut() {
            p.stop();
        }
        if let Some(b) = l.resume {
            self.preview_from(b);
        }
    }

    pub fn preview_from(&mut self, beat: f64) {
        self.listen = None;
        let Some(path) = self.doc.snap.song_path.clone() else {
            self.flash_error("the level has no song");
            return;
        };
        if self.play.playing {
            self.send(json!({"t": "stop"}));
        }
        if self.preview.is_none() {
            match crate::audio::Player::new() {
                Ok(p) => self.preview = Some(p),
                Err(e) => {
                    self.flash_error(format!("audio: {e}"));
                    return;
                }
            }
        }
        self.update_ticks(true);
        let sec = self.timing.beat_to_sec(beat);
        let rate = self.settings.playtest_rate;
        let p = self.preview.as_mut().unwrap();
        p.play(&path, sec, rate);
        self.preview_seek = None;
    }

    /// Hitsound times, rebuilt when what they come from changed.
    pub fn update_ticks(&mut self, force: bool) {
        let Some(p) = &self.preview else { return };
        let off = self.settings.levels.get(&self.doc.snap.path).map(|l| l.midi_offset_ms).unwrap_or(0.0);
        let key = (self.doc.version, self.midi_gen, off.to_bits(), self.settings.ticks.clone());
        p.set_mix(crate::audio::Mix { music: self.settings.music_volume, ticks: self.settings.tick_volume });
        if key == self.ticks_key && !force {
            return;
        }
        self.ticks_key = key;
        let mode = self.settings.ticks.as_str();
        let mut v: Vec<f64> = Vec::new();
        if mode == "notes" || mode == "both" {
            for e in &self.doc.events {
                let ty = e.ty();
                if self.schema.is_chart(ty) || TOOLS.iter().any(|t| t.0 == ty) {
                    v.push(self.timing.beat_to_sec(e.time()));
                }
            }
        }
        if (mode == "midi" || mode == "both")
            && let Some(m) = &self.midi
        {
            let ls = self.settings.levels.get(&self.doc.snap.path).cloned().unwrap_or_default();
            for n in &m.notes {
                if !ls.hidden_tracks.contains(&(n.track as usize)) {
                    v.push(n.start + off / 1000.0);
                }
            }
        }
        v.sort_by(f64::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 0.004);
        p.set_ticks(std::sync::Arc::new(v));
    }

    // MIDI selection and conversion -------------------------------------------

    /// (column x, lowest key shown, key width)
    pub fn midi_layout(&self) -> Option<(f64, f64, f64)> {
        let (x0, x1) = self.geo().midi?;
        let m = self.midi.as_ref()?;
        let (k0, k1) = (m.min_key as f64 - 1.0, m.max_key as f64 + 2.0);
        Some((x0, k0, (x1 - x0) / (k1 - k0)))
    }

    pub fn midi_hit(&self, x: f64, y: f64) -> Option<u32> {
        let (mx, k0, kw) = self.midi_layout()?;
        let g = self.geo();
        let key = (k0 + (x - mx) / kw).floor() as f32;
        let tol = 3.0 / g.ppb;
        let b = g.beat_at(y);
        let (a, n) = range(&self.midi_beats, b - self.midi_maxlen - tol, b + tol);
        (a..a + n)
            .filter(|&i| {
                let m = &self.midi_inst[i];
                let b0 = self.midi_beats[i];
                m.key == key && b0 - tol <= b && b <= b0 + (m.len as f64).max(1.0 / g.ppb) + tol
            })
            .min_by(|&i, &j| (self.midi_beats[i] - b).abs().total_cmp(&(self.midi_beats[j] - b).abs()))
            .map(|i| self.midi_idx[i])
    }

    pub fn midi_box(&self, b0: f64, k0: f64, b1: f64, k1: f64) -> HashSet<u32> {
        let (blo, bhi) = (b0.min(b1), b0.max(b1));
        let (klo, khi) = (k0.min(k1).floor(), k0.max(k1).floor());
        let (a, n) = range(&self.midi_beats, blo, bhi);
        (a..a + n)
            .filter(|&i| {
                let k = self.midi_inst[i].key as f64;
                k >= klo && k <= khi
            })
            .map(|i| self.midi_idx[i])
            .collect()
    }

    pub fn set_midi_selection(&mut self, s: HashSet<u32>) {
        if s != self.midi_sel {
            self.midi_sel = s;
            self.midi_sel_gen += 1;
        }
    }

    /// Chart notes from the selected MIDI notes, per settings.midi_convert.
    pub fn midi_convert(&mut self) {
        let Some(m) = &self.midi else { return };
        let c = self.settings.midi_convert.clone();
        let off = self.settings.levels.get(&self.doc.snap.path).map(|l| l.midi_offset_ms).unwrap_or(0.0) / 1000.0;
        // (start beat, end beat, key)
        let mut notes: Vec<(f64, f64, u8)> = self
            .midi_sel
            .iter()
            .filter_map(|&i| m.notes.get(i as usize))
            .map(|n| (self.timing.sec_to_beat(n.start + off), self.timing.sec_to_beat(n.end + off), n.key))
            .collect();
        if notes.is_empty() {
            return;
        }
        notes.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.2.cmp(&a.2)));
        let min_key = notes.iter().map(|n| n.2).min().unwrap() as f64;
        // group chords: same onset (after snapping, if snapping)
        let snap = |app: &App, b: f64| if c.snap_beat { app.snap_beat(b, false) } else { b };
        let mut groups: Vec<Vec<(f64, f64, u8)>> = Vec::new();
        for n in notes {
            let s = snap(self, n.0);
            match groups.last_mut() {
                Some(g) if (snap(self, g[0].0) - s).abs() < 1e-6 => g.push(n),
                _ => groups.push(vec![n]),
            }
        }
        let mut ops = Vec::new();
        let mut ids = HashSet::new();
        let mut angle = c.base;
        let mut prev_key: Option<f64> = None;
        for g in groups {
            let picked: Vec<(f64, f64, u8)> = match c.chords.as_str() {
                "highest" => vec![g[0]],
                "lowest" => vec![*g.last().unwrap()],
                _ => g.clone(),
            };
            let lead = picked[0].2 as f64;
            match c.angle_mode.as_str() {
                "pitch" => angle = c.base + (lead - min_key) * c.degrees,
                "step" => {
                    if prev_key.is_some() {
                        angle += c.degrees;
                    }
                }
                "contour" => {
                    if let Some(p) = prev_key {
                        angle += c.degrees * (lead - p).signum();
                    }
                }
                _ => angle = c.base,
            }
            prev_key = Some(lead);
            for (j, n) in picked.iter().enumerate() {
                let a = match c.angle_mode.as_str() {
                    "pitch" => c.base + (n.2 as f64 - min_key) * c.degrees,
                    _ => angle + j as f64 * c.degrees,
                };
                let a = if c.snap_angle { self.snap_angle(a, false) } else { a };
                let t = round(snap(self, n.0));
                let end = snap(self, n.1);
                let long = c.holds && n.1 - n.0 >= c.hold_min && end > t;
                let ty = match (long, c.ty.as_str()) {
                    (true, "mine") => "mineHold".to_string(),
                    (true, _) => "hold".to_string(),
                    (false, t) => t.to_string(),
                };
                let mut e = self.new_event(&ty, t, a.rem_euclid(360.0));
                if long {
                    e.obj.insert("duration".into(), json!(round(end - t)));
                    e.obj.insert("angle2".into(), json!(round(a.rem_euclid(360.0))));
                }
                ids.insert(e.id.clone());
                ops.push(Op::Add(e));
            }
        }
        let n = ops.len();
        if self.edit(&format!("{n} notes from MIDI"), ops) {
            self.set_midi_selection(HashSet::new());
            self.set_selection(ids, false);
        }
    }

    // timing ------------------------------------------------------------------

    /// Retimes so that song time `sec` falls on `beat`: by changing the tempo
    /// before it, or (offset) by moving the whole song.
    pub fn retime_preview(&mut self, sec: f64, beat: f64, offset: bool) {
        let evs = timing_events(&self.doc);
        if !evs.iter().any(|e| e.is_play) {
            self.flash_error("the level has no play event to time");
            return;
        }
        let old = Timing::from_events(&evs);
        let pts = old.points();
        // the timing point before the grabbed time
        let i = (0..evs.len()).rev().find(|&k| pts[k].sec < sec - 1e-4);
        let keep = self.settings.keep_audio;
        let new = match i {
            Some(i) if !offset && beat > evs[i].beat + 1e-6 => {
                let bpm = ((beat - evs[i].beat) * 60.0 / (sec - pts[i].sec)).clamp(5.0, 3000.0);
                retimed(&evs, i, keep, |e| e.bpm = round_to(bpm, 4))
            }
            _ => {
                let p0 = &evs[0];
                let off = sec - (beat - p0.beat) * 60.0 / p0.bpm;
                retimed(&evs, 0, keep, |e| e.offset = round_to(off, 6))
            }
        };
        self.timing_preview = Some(Timing::from_events(&new));
        let notes = keep.then(|| BeatMap::new(&evs, &new, true));
        self.retime_map = Some((notes, BeatMap::new(&evs, &new, false)));
        self.retime_plan = Some((evs, new));
    }

    pub fn retime_cancel(&mut self) {
        self.timing_preview = None;
        self.retime_plan = None;
        self.retime_map = None;
    }

    pub fn retime_apply(&mut self) {
        self.timing_preview = None;
        self.retime_map = None;
        let Some((old_evs, new_evs)) = self.retime_plan.take() else { return };
        let ops = self.retime_ops(&old_evs, &new_evs);
        self.edit("Retime", ops);
    }

    fn retime_ops(&self, old_evs: &[TimingEvent], new_evs: &[TimingEvent]) -> Vec<Op> {
        let old = Timing::from_events(old_evs);
        let new = Timing::from_events(new_evs);
        let mut ops = Vec::new();
        let mut changed_from = f64::INFINITY;
        for (o, n) in old_evs.iter().zip(new_evs) {
            let mut set = Map::new();
            if o.bpm != n.bpm {
                set.insert("bpm".into(), json!(n.bpm));
            }
            if o.offset != n.offset {
                set.insert("offset".into(), json!(n.offset));
            }
            if o.beat != n.beat {
                set.insert("time".into(), json!(n.beat));
            }
            if !set.is_empty() {
                changed_from = changed_from.min(if n.is_play { f64::NEG_INFINITY } else { o.beat });
                ops.push(Op::Set { id: n.id.clone(), set, unset: Vec::new() });
            }
        }
        if !self.settings.keep_audio || ops.is_empty() {
            return ops;
        }
        let play_beat = old_evs.iter().find(|e| e.is_play).map(|e| e.beat).unwrap_or(0.0);
        let pivot = changed_from.max(play_beat);
        let timing_ids: HashSet<&str> = old_evs.iter().map(|e| e.id.as_str()).collect();
        let remap = |b: f64| round_to(new.sec_to_beat(old.beat_to_sec(b)), 6);
        for e in &self.doc.events {
            let t = e.time();
            if t <= pivot || timing_ids.contains(e.id.as_str()) {
                continue;
            }
            let mut set = Map::new();
            let nt = remap(t);
            if nt != t {
                set.insert("time".into(), json!(nt));
            }
            if let Some(d) = e.num("duration").filter(|d| *d > 0.0) {
                let nd = round_to(remap(t + d) - nt, 6);
                if nd != d {
                    set.insert("duration".into(), json!(nd));
                }
            }
            if !set.is_empty() {
                ops.push(Op::Set { id: e.id.clone(), set, unset: Vec::new() });
            }
        }
        ops
    }

    /// A tempo change at `beat` that changes nothing yet, for dragging after it.
    pub fn add_tempo_point(&mut self, beat: f64) {
        let evs = timing_events(&self.doc);
        if evs.iter().any(|e| (e.beat - beat).abs() < 1e-6) {
            return;
        }
        let bpm = round(self.timing.bpm_at(beat));
        let mut e = self.new_event("setBPM", beat, 0.0);
        e.obj.insert("bpm".into(), json!(bpm));
        let id = e.id.clone();
        if self.edit("Add tempo change", vec![Op::Add(e)]) {
            self.set_selection(HashSet::from([id]), true);
        }
    }

    pub fn tap(&mut self) {
        let Some(p) = self.preview.as_ref().filter(|p| p.playing()) else {
            self.flash_error("start the preview (space) to tap a tempo");
            return;
        };
        let s = p.position();
        if self.taps.last().is_some_and(|l| s - l > 2.5 || s <= *l) {
            self.taps.clear();
        }
        self.taps.push(s);
    }

    /// (bpm, taps) from a least-squares fit of the taps
    pub fn tap_bpm(&self) -> Option<(f64, usize)> {
        let n = self.taps.len();
        if n < 4 {
            return None;
        }
        let mx = (n - 1) as f64 / 2.0;
        let my = self.taps.iter().sum::<f64>() / n as f64;
        let (mut sxy, mut sxx) = (0.0, 0.0);
        for (i, t) in self.taps.iter().enumerate() {
            sxy += (i as f64 - mx) * (t - my);
            sxx += (i as f64 - mx).powi(2);
        }
        let spb = sxy / sxx;
        (spb > 0.0).then(|| (60.0 / spb, n))
    }

    /// Gives the tempo segment the taps started in the tapped tempo.
    pub fn tap_apply(&mut self) {
        let Some((bpm, _)) = self.tap_bpm() else { return };
        let evs = timing_events(&self.doc);
        let old = Timing::from_events(&evs);
        let first = self.taps[0];
        let Some(i) = (0..evs.len()).rev().find(|&k| old.points()[k].sec <= first) else { return };
        let new = retimed(&evs, i, self.settings.keep_audio, |e| e.bpm = (bpm * 100.0).round() / 100.0);
        let ops = self.retime_ops(&evs, &new);
        self.taps.clear();
        self.edit("Tap tempo", ops);
    }

    // bookmarks -----------------------------------------------------------

    /// (beat, name, id, color) sorted by beat
    pub fn bookmarks(&self) -> Vec<(f64, String, String, [f32; 3])> {
        let mut v: Vec<_> = self
            .doc
            .events
            .iter()
            .filter(|e| e.ty() == "bookmark")
            .map(|e| {
                let name = e.obj.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                let c = |k: &str| e.num(k).unwrap_or(0.0) as f32 / 255.0;
                let mut col = [c("r"), c("g"), c("b")];
                if col == [0.0, 0.0, 0.0] {
                    col = [1.0, 0.8, 0.3];
                }
                (e.time(), name, e.id.clone(), col)
            })
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    }

    pub fn add_bookmark(&mut self) {
        let beat = self.snap_beat(self.view.target_beat, false);
        let n = self.bookmarks().len() + 1;
        let mut e = self.new_event("bookmark", beat, 0.0);
        e.obj.insert("name".into(), json!(format!("Section {n}")));
        let id = e.id.clone();
        if self.edit("Add bookmark", vec![Op::Add(e)]) {
            self.set_selection(HashSet::from([id]), true);
        }
    }

    pub fn jump_bookmark(&mut self, forward: bool) {
        let at = self.view.target_beat;
        let bms = self.bookmarks();
        let target = if forward {
            bms.iter().find(|b| b.0 > at + 1e-6).map(|b| b.0)
        } else {
            bms.iter().rev().find(|b| b.0 < at - 1e-6).map(|b| b.0)
        };
        if let Some(b) = target {
            self.jump_to(b);
        }
    }

    /// Moves the cursor, and the preview with it.
    pub fn jump_to(&mut self, beat: f64) {
        self.scroll_to(beat);
        if self.previewing() {
            self.preview_from(beat);
        }
    }
}
