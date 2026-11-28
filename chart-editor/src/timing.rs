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
