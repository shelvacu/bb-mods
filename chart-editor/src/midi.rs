//! Standard MIDI files, flattened to notes in seconds.

use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};

#[derive(Clone, Copy, Debug)]
pub struct Note {
    pub start: f64,
    pub end: f64,
    pub key: u8,
    pub vel: u8,
    pub track: u16,
}

pub struct Midi {
    pub path: String,
    /// sorted by start
    pub notes: Vec<Note>,
    pub tracks: Vec<String>,
    pub min_key: u8,
    pub max_key: u8,
}

pub fn load(path: &str) -> Result<Midi, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let smf = Smf::parse(&bytes).map_err(|e| e.to_string())?;

    // (tick, microseconds per quarter note) from every track
    let mut tempos: Vec<(u64, f64)> = Vec::new();
    for track in &smf.tracks {
        let mut tick = 0u64;
        for ev in track {
            tick += ev.delta.as_int() as u64;
            if let TrackEventKind::Meta(MetaMessage::Tempo(t)) = ev.kind {
                tempos.push((tick, t.as_int() as f64));
            }
        }
    }
    tempos.sort_by_key(|t| t.0);
    let to_sec: Box<dyn Fn(u64) -> f64> = match smf.header.timing {
        Timing::Metrical(tpq) => {
            let tpq = tpq.as_int().max(1) as f64;
            // (tick, sec at tick, us per qn)
            let mut map = vec![(0u64, 0.0f64, 500_000.0f64)];
            for (tick, us) in tempos {
                let (t0, s0, us0) = *map.last().unwrap();
                map.push((tick, s0 + (tick - t0) as f64 / tpq * us0 / 1e6, us));
            }
            Box::new(move |tick| {
                let i = map.partition_point(|m| m.0 <= tick).saturating_sub(1);
                let (t0, s0, us) = map[i];
                s0 + (tick - t0) as f64 / tpq * us / 1e6
            })
        }
        Timing::Timecode(fps, sub) => {
            let per = fps.as_f32() as f64 * sub.max(1) as f64;
            Box::new(move |tick| tick as f64 / per)
        }
    };

    let mut notes = Vec::new();
    let mut tracks = Vec::new();
    for (ti, track) in smf.tracks.iter().enumerate() {
        let mut name = String::new();
        let mut tick = 0u64;
        // (channel, key) -> (start tick, vel)
        let mut open: std::collections::HashMap<(u8, u8), (u64, u8)> = Default::default();
        for ev in track {
            tick += ev.delta.as_int() as u64;
            match ev.kind {
                TrackEventKind::Meta(MetaMessage::TrackName(n)) if name.is_empty() => {
                    name = String::from_utf8_lossy(n).trim().to_string();
                }
                TrackEventKind::Midi { channel, message } => {
                    let ch = channel.as_int();
                    let (key, on, vel) = match message {
                        MidiMessage::NoteOn { key, vel } => (key.as_int(), vel.as_int() > 0, vel.as_int()),
                        MidiMessage::NoteOff { key, .. } => (key.as_int(), false, 0),
                        _ => continue,
                    };
                    if let Some((start, v)) = open.remove(&(ch, key)) {
                        notes.push(Note { start: to_sec(start), end: to_sec(tick), key, vel: v, track: ti as u16 });
                    }
                    if on {
                        open.insert((ch, key), (tick, vel));
                    }
                }
                _ => {}
            }
        }
        for ((_, key), (start, vel)) in open {
            notes.push(Note { start: to_sec(start), end: to_sec(tick), key, vel, track: ti as u16 });
        }
        tracks.push(if name.is_empty() { format!("track {ti}") } else { name });
    }
    notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    let min_key = notes.iter().map(|n| n.key).min().unwrap_or(48);
    let max_key = notes.iter().map(|n| n.key).max().unwrap_or(72);
    Ok(Midi { path: path.to_string(), notes, tracks, min_key, max_key })
}
