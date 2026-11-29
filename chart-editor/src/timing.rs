//! Beats <-> song-file seconds, as lovebpm computes them from the level's
//! `play` and `setBPM` events.

use crate::doc::Doc;

#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub beat: f64,
    pub sec: f64,
    pub bpm: f64,
}

#[derive(Clone, Debug)]
pub struct Timing {
    pts: Vec<Point>,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            pts: vec![Point { beat: 0.0, sec: 0.0, bpm: 120.0 }],
        }
    }
}

impl Timing {
    pub fn from_doc(doc: &Doc) -> Timing {
        let mut play = None;
        let mut changes = Vec::new();
        for e in &doc.events {
            match e.ty() {
                "play" if play.is_none() => play = Some(e),
                "setBPM" => {
                    if let Some(bpm) = e.num("bpm").filter(|b| *b > 0.0) {
                        changes.push((e.time(), bpm));
                    }
                }
                _ => {}
            }
        }
        let Some(play) = play else {
            return Timing::default();
        };
        let bpm = play.num("bpm").filter(|b| *b > 0.0).unwrap_or(120.0);
        let mut pts = vec![Point {
            beat: play.time(),
            sec: play.num("offset").unwrap_or(0.0),
            bpm,
        }];
        // lovebpm takes them in load order; levels keep events sorted by time
        changes.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (beat, bpm) in changes {
            let last = *pts.last().unwrap();
            pts.push(Point {
                beat,
                sec: last.sec + (beat - last.beat) / last.bpm * 60.0,
                bpm,
            });
        }
        Timing { pts }
    }

    pub fn points(&self) -> &[Point] {
        &self.pts
    }

    fn by_beat(&self, beat: f64) -> &Point {
        let i = self.pts.partition_point(|p| p.beat <= beat);
        &self.pts[i.saturating_sub(1)]
    }

    fn by_sec(&self, sec: f64) -> &Point {
        let i = self.pts.partition_point(|p| p.sec <= sec);
        &self.pts[i.saturating_sub(1)]
    }

    pub fn beat_to_sec(&self, beat: f64) -> f64 {
        let p = self.by_beat(beat);
        p.sec + (beat - p.beat) * 60.0 / p.bpm
    }

    pub fn sec_to_beat(&self, sec: f64) -> f64 {
        let p = self.by_sec(sec);
        p.beat + (sec - p.sec) * p.bpm / 60.0
    }

    pub fn bpm_at(&self, beat: f64) -> f64 {
        self.by_beat(beat).bpm
    }
}

/// One timing event of the level, as edited by the retiming tools.
#[derive(Clone, Debug)]
pub struct TimingEvent {
    pub id: String,
    pub is_play: bool,
    pub beat: f64,
    pub bpm: f64,
    /// only for `play`: seconds into the song at its beat
    pub offset: f64,
}

pub fn timing_events(doc: &Doc) -> Vec<TimingEvent> {
    let mut out = Vec::new();
    let mut have_play = false;
    for e in &doc.events {
        match e.ty() {
            "play" if !have_play => {
                have_play = true;
                out.push(TimingEvent {
                    id: e.id.clone(),
                    is_play: true,
                    beat: e.time(),
                    bpm: e.num("bpm").filter(|b| *b > 0.0).unwrap_or(120.0),
                    offset: e.num("offset").unwrap_or(0.0),
                });
            }
            "setBPM" => {
                if let Some(bpm) = e.num("bpm").filter(|b| *b > 0.0) {
                    out.push(TimingEvent { id: e.id.clone(), is_play: false, beat: e.time(), bpm, offset: 0.0 });
                }
            }
            _ => {}
        }
    }
    // play first, then by beat (lovebpm puts play's point first)
    out.sort_by(|a, b| b.is_play.cmp(&a.is_play).then(a.beat.total_cmp(&b.beat)));
    out
}

impl Timing {
    pub fn from_events(evs: &[TimingEvent]) -> Timing {
        let Some(play) = evs.iter().find(|e| e.is_play) else { return Timing::default() };
        let mut pts = vec![Point { beat: play.beat, sec: play.offset, bpm: play.bpm }];
        for e in evs.iter().filter(|e| !e.is_play) {
            let last = *pts.last().unwrap();
            pts.push(Point { beat: e.beat, sec: last.sec + (e.beat - last.beat) / last.bpm * 60.0, bpm: e.bpm });
        }
        Timing { pts }
    }
}

/// `evs` with event `i` changed by `f`. With `keep_audio`, the timing
/// events after it keep their song time (so their beats move).
pub fn retimed(evs: &[TimingEvent], i: usize, keep_audio: bool, f: impl FnOnce(&mut TimingEvent)) -> Vec<TimingEvent> {
    let old = Timing::from_events(evs);
    let mut out = evs.to_vec();
    f(&mut out[i]);
    if keep_audio {
        let pivot = if out[i].is_play { f64::NEG_INFINITY } else { evs[i].beat };
        for k in 0..out.len() {
            if k == i || out[k].is_play || evs[k].beat <= pivot {
                continue;
            }
            let sec = old.beat_to_sec(evs[k].beat);
            let partial = Timing::from_events(&out[..k]);
            out[k].beat = crate::app::round_to(partial.sec_to_beat(sec), 6);
        }
    }
    out
}

/// One linear piece of a [`BeatMap`]: old beats after `start` go to
/// `to + (b - lo) * scale`.
#[derive(Clone, Copy, Debug)]
pub struct MapSeg {
    pub start: f64,
    pub lo: f64,
    pub to: f64,
    pub scale: f64,
}

impl MapSeg {
    pub fn map(&self, b: f64) -> f64 {
        self.to + (b - self.lo) * self.scale
    }
    pub fn inv(&self, b: f64) -> f64 {
        self.lo + (b - self.to) / self.scale
    }
}

/// Where a retime moves things that stay on the audio: old beat -> new beat,
/// piecewise linear between the old timing points.
#[derive(Clone, Debug)]
pub struct BeatMap {
    pub segs: Vec<MapSeg>,
}

impl BeatMap {
    /// With `hold_before`, beats at or before the play event stay put, as
    /// retiming leaves events there.
    pub fn new(old_evs: &[TimingEvent], new_evs: &[TimingEvent], hold_before: bool) -> BeatMap {
        let (old, new) = (Timing::from_events(old_evs), Timing::from_events(new_evs));
        let (op, np) = (old.points(), new.points());
        let mut segs = Vec::new();
        if hold_before {
            segs.push(MapSeg { start: f64::NEG_INFINITY, lo: 0.0, to: 0.0, scale: 1.0 });
        }
        for (o, n) in op.iter().zip(np) {
            let start = if segs.is_empty() { f64::NEG_INFINITY } else { o.beat };
            segs.push(MapSeg { start, lo: o.beat, to: new.sec_to_beat(o.sec), scale: n.bpm / o.bpm });
        }
        BeatMap { segs }
    }

    pub fn map(&self, b: f64) -> f64 {
        let i = self.segs.partition_point(|s| s.start < b);
        self.segs[i.saturating_sub(1)].map(b)
    }
}
