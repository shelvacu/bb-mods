use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelSettings {
    pub midi_path: Option<String>,
    pub midi_offset_ms: f64,
    pub hidden_tracks: Vec<usize>,
}

impl Default for LevelSettings {
    fn default() -> Self {
        LevelSettings { midi_path: None, midi_offset_ms: 0.0, hidden_tracks: Vec::new() }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MidiConvert {
    pub ty: String,
    /// pitch, contour, step or fixed
    pub angle_mode: String,
    pub base: f64,
    pub degrees: f64,
    /// all, highest or lowest
    pub chords: String,
    pub holds: bool,
    pub hold_min: f64,
    pub snap_beat: bool,
    pub snap_angle: bool,
}

impl Default for MidiConvert {
    fn default() -> Self {
        MidiConvert {
            ty: "block".into(),
            angle_mode: "contour".into(),
            base: 0.0,
            degrees: 22.5,
            chords: "highest".into(),
            holds: true,
            hold_min: 1.0,
            snap_beat: true,
            snap_angle: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// divisions per beat, 0 = off
    pub beat_snap: u32,
    /// divisions per circle, 0 = off
    pub angle_snap: u32,
    pub ppb: f64,
    pub ppd: f64,
    pub show_midi: bool,
    pub midi_w: f64,
    pub spec_w: f64,
    pub inspector_w: i32,
    pub spec_floor: f32,
    pub spec_ceil: f32,
    pub spec_auto: bool,
    pub follow_play: bool,
    pub return_after_play: bool,
    pub sync_cursor: bool,
    pub raise_game: bool,
    pub playtest_rate: f64,
    pub midi_guides: bool,
    pub snap_midi: bool,
    pub show_fps: bool,
    pub music_volume: f32,
    pub tick_volume: f32,
    /// notes, midi, both or off
    pub ticks: String,
    /// retiming moves notes and later tempo changes so they stay on the audio
    pub keep_audio: bool,
    pub midi_convert: MidiConvert,
    pub levels: HashMap<String, LevelSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            beat_snap: 4,
            angle_snap: 16,
            ppb: 120.0,
            ppd: 1.6,
            show_midi: true,
            midi_w: 220.0,
            spec_w: 320.0,
            inspector_w: 330,
            spec_floor: -85.0,
            spec_ceil: -15.0,
            spec_auto: true,
            follow_play: true,
            return_after_play: true,
            sync_cursor: true,
            raise_game: true,
            playtest_rate: 1.0,
            midi_guides: true,
            snap_midi: false,
            show_fps: false,
            music_volume: 1.0,
            tick_volume: 0.6,
            ticks: "notes".into(),
            keep_audio: true,
            midi_convert: MidiConvert::default(),
            levels: HashMap::new(),
        }
    }
}

fn path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("bb-chart-editor").join("settings.json"))
}

impl Settings {
    pub fn load() -> Settings {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap()).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }

    pub fn level(&mut self, path: &str) -> &mut LevelSettings {
        self.levels.entry(path.to_string()).or_default()
    }
}
