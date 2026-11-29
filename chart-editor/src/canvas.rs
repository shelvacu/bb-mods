//! The GL canvas: event lane, notes, MIDI and spectrogram columns sharing one
//! vertical (beat) axis, and the mouse/keyboard handling on them.

use crate::app::{self, Drag, HEADER_H, Part, Shared, Tool, is_hold, range, round};
use crate::doc::{Event, Op};
use crate::render::{self, MidiInst, MidiSlot, NoteSlot, Rect, Renderer, SegSlot, World, mode};
use crate::spectro::{BINS, TILE};
use crate::timing::BeatMap;
use gtk::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Map, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::{CStr, c_void};
use std::rc::Rc;
use std::time::Instant;

type GetProc = unsafe extern "C" fn(*const std::os::raw::c_char) -> *const c_void;

/// GTK makes the context current; find whichever API it used (EGL or GLX).
fn gl_loader() -> impl FnMut(&CStr) -> *const c_void {
    unsafe {
        let egl = libloading::Library::new("libEGL.so.1").ok().map(|l| Box::leak(Box::new(l)));
        let mut get: Option<GetProc> = None;
        if let Some(l) = egl {
            let cur = l.get::<unsafe extern "C" fn() -> *mut c_void>(b"eglGetCurrentContext").ok();
            if cur.is_some_and(|f| !f().is_null()) {
                get = l.get::<GetProc>(b"eglGetProcAddress").ok().map(|s| *s);
            }
        }
        if get.is_none() {
            if let Some(l) = libloading::Library::new("libGL.so.1").ok().map(|l| Box::leak(Box::new(l))) {
                get = l.get::<GetProc>(b"glXGetProcAddressARB").ok().map(|s| *s);
            }
        }
        let get = get.expect("no EGL or GLX context current");
        move |name: &CStr| get(name.as_ptr())
    }
}

pub struct Canvas {
    pub area: gtk::GLArea,
    renderer: RefCell<Option<Renderer>>,
    uploaded: Cell<(u64, u64, u64)>,
    sel_beats: RefCell<Vec<f64>>,
    midi_sel_up: Cell<(u64, u64)>,
    ticking: Cell<bool>,
    last_tick: Cell<Option<i64>>,
    /// (since, frames, fps, worst cpu ms this period, shown worst ms)
    frames: RefCell<(Instant, u32, f64, f64, f64)>,
    /// called when selection/doc/tool change, so the side panels update
    pub on_change: RefCell<Option<Box<dyn Fn()>>>,
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> [f32; 4] {
    [r, g, b, a]
}

fn rect(x: f64, y: f64, w: f64, h: f64, c: [f32; 4]) -> Rect {
    Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32, color: c }
}

fn fmt_beat(b: f64) -> String {
    if (b - b.round()).abs() < 1e-6 {
        format!("{}", b.round() as i64)
    } else {
        format!("{:.3}", b).trim_end_matches('0').to_string()
    }
}

pub fn fmt_time(s: f64) -> String {
    let neg = s < 0.0;
    let ms = (s.abs() * 1000.0).round() as u64;
    format!("{}{}:{:02}.{:03}", if neg { "-" } else { "" }, ms / 60000, ms / 1000 % 60, ms % 1000)
}

impl Canvas {
    pub fn new(app: Shared) -> Rc<Canvas> {
        let area = gtk::GLArea::new();
        area.set_allowed_apis(gdk::GLAPI::GL);
        area.set_required_version(3, 3);
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_focusable(true);
        area.set_has_stencil_buffer(false);
        area.set_has_depth_buffer(false);
        let c = Rc::new(Canvas {
            area,
            renderer: RefCell::new(None),
            uploaded: Cell::new((u64::MAX, u64::MAX, u64::MAX)),
            sel_beats: RefCell::new(Vec::new()),
            midi_sel_up: Cell::new((u64::MAX, u64::MAX)),
            ticking: Cell::new(false),
            last_tick: Cell::new(None),
            frames: RefCell::new((Instant::now(), 0, 0.0, 0.0, 0.0)),
            on_change: RefCell::new(None),
        });
        {
            let c2 = c.clone();
            c.area.connect_realize(move |a| {
                a.make_current();
                if let Some(e) = a.error() {
                    eprintln!("GL: {e}");
                    return;
                }
                let gl = unsafe { glow::Context::from_loader_function_cstr(gl_loader()) };
                *c2.renderer.borrow_mut() = Some(Renderer::new(gl));
                c2.uploaded.set((u64::MAX, u64::MAX, u64::MAX));
            });
        }
        {
            let c2 = c.clone();
            c.area.connect_unrealize(move |a| {
                a.make_current();
                *c2.renderer.borrow_mut() = None;
            });
        }
        {
            let (c2, app) = (c.clone(), app.clone());
            c.area.connect_render(move |a, _| {
                c2.render(&app, a);
                glib::Propagation::Stop
            });
        }
        c.input(app);
        c
    }

    pub fn changed(&self) {
        if let Some(f) = self.on_change.borrow().as_ref() {
            f();
        }
    }

    /// Redraw, and keep animating until the view settles.
    pub fn poke(self: &Rc<Self>, app: &Shared) {
        self.area.queue_render();
        if self.ticking.get() {
            return;
        }
        self.ticking.set(true);
        self.last_tick.set(None);
        let (c, app) = (self.clone(), app.clone());
        self.area.add_tick_callback(move |a, clock| {
            let t = clock.frame_time();
            let dt = c.last_tick.get().map(|l| (t - l) as f64 / 1e6).unwrap_or(1.0 / 120.0).clamp(0.0, 0.1);
            c.last_tick.set(Some(t));
            let more = {
                let mut ap = app.borrow_mut();
                if ap.preview_seek.is_some_and(|t| t.elapsed().as_millis() > 150) {
                    let b = ap.view.target_beat;
                    ap.preview_from(b);
                }
                ap.listen_tick();
                if ap.audio_playing() {
                    ap.update_ticks(false);
                }
                let m = ap.animate(dt);
                tick_drag(&mut ap);
                m || matches!(ap.drag, Drag::Box { .. } | Drag::Move { .. })
                    || ap.spec.as_ref().is_some_and(|s| !s.done)
                    || ap.settings.show_fps
            };
            send_seek(&app);
            a.queue_render();
            if more {
                glib::ControlFlow::Continue
            } else {
                c.ticking.set(false);
                glib::ControlFlow::Break
            }
        });
    }

    fn render(&self, app: &Shared, area: &gtk::GLArea) {
        let t0 = Instant::now();
        self.render_inner(app, area);
        let mut f = self.frames.borrow_mut();
        f.3 = f.3.max(t0.elapsed().as_secs_f64() * 1000.0);
    }

    fn render_inner(&self, app: &Shared, area: &gtk::GLArea) {
        let mut rb = self.renderer.borrow_mut();
        let Some(r) = rb.as_mut() else { return };
        let mut ap = app.borrow_mut();
        let (w, h) = (area.width() as f64, area.height() as f64);
        ap.view.w = w;
        ap.view.h = h;
        let scale = area.scale_factor() as f32;
        r.begin(w as f32, h as f32, scale);

        // uploads
        let (base, pending, midi) = ap.rebuild();
        let (_, sel_up, mov_up) = self.uploaded.get();
        if base || sel_up != ap.sel_gen {
            r.upload_notes(NoteSlot::Base, &ap.base.notes);
            r.upload_segs(SegSlot::Base, &ap.base.segs);
            let (sel, sel_beats) = ap.selection_insts();
            r.upload_notes(NoteSlot::Sel, &sel);
            *self.sel_beats.borrow_mut() = sel_beats;
            r.upload_notes(NoteSlot::Lane, &ap.lane_insts());
        }
        if mov_up != ap.moving_gen {
            let empty = app::Built::default();
            let m = ap.moving.as_ref().unwrap_or(&empty);
            r.upload_notes(NoteSlot::Moving, &m.notes);
            r.upload_segs(SegSlot::Moving, &m.segs);
        }
        self.uploaded.set((0, ap.sel_gen, ap.moving_gen));
        if pending {
            r.upload_notes(NoteSlot::Pending, &ap.pending_built.notes);
            r.upload_segs(SegSlot::Pending, &ap.pending_built.segs);
        }
        if midi {
            r.upload_midi(MidiSlot::Notes, &ap.midi_inst);
            let guides: Vec<MidiInst> = ap
                .midi_onsets
                .iter()
                .map(|&b| {
                    let (bhi, blo) = render::split(b);
                    MidiInst { bhi, blo, len: 0.0, key: 0.0, color: [0.4, 0.9, 0.6, 0.22] }
                })
                .collect();
            r.upload_midi(MidiSlot::Guides, &guides);
        }
        if midi || self.midi_sel_up.get() != (ap.midi_sel_gen, ap.midi_built.0) {
            self.midi_sel_up.set((ap.midi_sel_gen, ap.midi_built.0));
            let sel: Vec<MidiInst> = ap
                .midi_inst
                .iter()
                .zip(&ap.midi_idx)
                .filter(|(_, i)| ap.midi_sel.contains(i))
                .map(|(m, _)| MidiInst { color: [1.0, 1.0, 1.0, 0.95], ..*m })
                .collect();
            r.upload_midi(MidiSlot::Sel, &sel);
        }
        let ghost = ap.ghost.as_ref().map(|e| app::build(std::iter::once((u32::MAX, e)), &ap.schema, 0.0));
        if let Some(g) = &ghost {
            r.upload_notes(NoteSlot::Ghost, &g.notes);
            r.upload_segs(SegSlot::Ghost, &g.segs);
        }
        if let Some(sp) = ap.spec.as_mut() {
            if r.spec_tiles.key != sp.path {
                r.spec_clear(&sp.path);
                for l in sp.dirty.iter_mut() {
                    l.iter_mut().for_each(|d| *d = true);
                }
            }
            let mut budget = 24;
            'up: for l in 0..sp.levels.len() {
                let frames = sp.frames(l);
                for t in 0..sp.dirty[l].len() {
                    if sp.dirty[l][t] {
                        let rows = TILE.min(frames - t * TILE);
                        r.spec_tile_upload(l, t, &sp.levels[l][t * TILE * BINS..(t * TILE + rows) * BINS], rows);
                        sp.dirty[l][t] = false;
                        budget -= 1;
                        if budget == 0 {
                            break 'up;
                        }
                    }
                }
            }
        } else if !r.spec_tiles.key.is_empty() {
            r.spec_clear("");
        }

        let g = ap.geo();
        let (blo, bhi) = g.beats();
        let mut rects: Vec<Rect> = Vec::new();

        // backgrounds
        rects.push(rect(g.lane.0, 0.0, g.lane.1 - g.lane.0, h, rgba(0.10, 0.10, 0.12, 1.0)));
        rects.push(rect(g.notes.0, 0.0, g.notes.1 - g.notes.0, h, rgba(0.075, 0.075, 0.09, 1.0)));
        if let Some(m) = g.midi {
            rects.push(rect(m.0, 0.0, m.1 - m.0, h, rgba(0.06, 0.065, 0.07, 1.0)));
        }
        rects.push(rect(g.spec.0, 0.0, g.spec.1 - g.spec.0, h, rgba(0.0, 0.0, 0.02, 1.0)));
        r.draw_rects(&rects);
        rects.clear();

        // spectrogram
        r.clip(Some((g.spec.0 as f32, 0.0, (g.spec.1 - g.spec.0) as f32, h as f32)));
        if let Some(sp) = &ap.spec {
            draw_spec(r, &ap, sp, &g);
        }
        r.clip(None);

        // MIDI piano roll background: octave lines
        let midi_keys = ap.midi.as_ref().map(|m| (m.min_key as f64 - 1.0, m.max_key as f64 + 2.0));
        if let (Some(m), Some((k0, k1))) = (g.midi, midi_keys) {
            let kw = (m.1 - m.0) / (k1 - k0);
            for k in (k0 as i32)..(k1 as i32) {
                let x = m.0 + (k as f64 - k0) * kw;
                if k % 12 == 0 {
                    rects.push(rect(x, 0.0, 1.0, h, rgba(1.0, 1.0, 1.0, 0.10)));
                } else if [1, 3, 6, 8, 10].contains(&(k % 12)) {
                    rects.push(rect(x, 0.0, kw, h, rgba(0.0, 0.0, 0.0, 0.25)));
                }
            }
        }

        // beat grid
        let x_grid_end = g.midi.map(|m| m.1).unwrap_or(g.notes.1);
        let snap = ap.settings.beat_snap.max(1) as f64;
        let mut step = 1.0 / snap;
        while step * g.ppb < 7.0 {
            step *= if step < 1.0 { 2.0 } else { 4.0 };
        }
        let mut label_step = step;
        while label_step * g.ppb < 34.0 {
            label_step *= if label_step < 1.0 { 2.0 } else { 4.0 };
        }
        let label_step = label_step.max(1.0);
        let mut labels: Vec<(String, f64)> = Vec::new();
        let first = (blo / step).floor() as i64;
        let last = (bhi / step).ceil() as i64;
        if last - first < 20000 {
            for i in first..=last {
                let b = i as f64 * step;
                let y = g.y(b).round();
                let measure = (b / 4.0 - (b / 4.0).round()).abs() < 1e-9;
                let whole = (b - b.round()).abs() < 1e-9;
                let a = if measure { 0.20 } else if whole { 0.11 } else { 0.05 };
                rects.push(rect(g.lane.0, y, x_grid_end - g.lane.0, 1.0, rgba(1.0, 1.0, 1.0, a)));
                rects.push(rect(g.spec.0, y, g.spec.1 - g.spec.0, 1.0, rgba(1.0, 1.0, 1.0, a * 0.5)));
                if (b / label_step - (b / label_step).round()).abs() < 1e-9 {
                    labels.push((fmt_beat(b), y));
                }
            }
        }
        // angle grid
        let (va0, va1) = g.angles();
        let div = if ap.settings.angle_snap == 0 { 16.0 } else { ap.settings.angle_snap as f64 };
        let mut astep = 360.0 / div;
        while astep * g.ppd < 6.0 {
            astep *= 2.0;
        }
        let mut alabels: Vec<(String, f64)> = Vec::new();
        let (a_first, a_last) = ((va0 / astep).floor() as i64, (va1 / astep).ceil() as i64);
        let mut lstep = 45.0;
        while lstep * g.ppd < 40.0 {
            lstep *= 2.0;
        }
        for i in a_first..=a_last {
            let a = i as f64 * astep;
            let x = g.x(a).round();
            if x < g.notes.0 || x >= g.notes.1 {
                continue;
            }
            let m = a.rem_euclid(360.0);
            let al = if m.abs() < 1e-6 || (m - 360.0).abs() < 1e-6 {
                0.32
            } else if (m / 90.0 - (m / 90.0).round()).abs() < 1e-9 {
                0.16
            } else {
                0.06
            };
            rects.push(rect(x, 0.0, 1.0, h, rgba(1.0, 1.0, 1.0, al)));
            if (m / lstep - (m / lstep).round()).abs() < 1e-9 {
                alabels.push((format!("{}°", (m.round() as i64) % 360), x));
            }
        }
        r.draw_rects(&rects);
        rects.clear();

        let (note_map, audio_map) = match &ap.retime_map {
            Some((n, a)) => (n.as_ref(), Some(a)),
            None => (None, None),
        };

        // MIDI onset guides in the notes column
        let midi_count = ap.midi_beats.len();
        if ap.settings.midi_guides && !ap.midi_onsets.is_empty() {
            r.clip(Some((g.notes.0 as f32, 0.0, (g.notes.1 - g.notes.0) as f32, h as f32)));
            r.set_world(World { vbeat: g.vbeat, ppb: g.ppb, cy: g.cy, ax: 0.0, ac: 0.0, ppd: 1.0 });
            mapped(r, audio_map, &ap.midi_onsets, blo - 1.0, bhi + 1.0, 0.0, |r, a, n| {
                r.draw_midi(MidiSlot::Guides, a, n, g.notes.0 as f32, 0.0, (g.notes.1 - g.notes.0) as f32)
            });
        }

        // MIDI column
        if let (Some(m), Some((k0, k1))) = (g.midi, midi_keys) {
            r.clip(Some((m.0 as f32, 0.0, (m.1 - m.0) as f32, h as f32)));
            r.set_world(World { vbeat: g.vbeat, ppb: g.ppb, cy: g.cy, ax: 0.0, ac: 0.0, ppd: 1.0 });
            let maxlen = 60.0 * ap.timing.bpm_at(blo) / 60.0 * 8.0;
            let _ = midi_count;
            let kw = ((m.1 - m.0) / (k1 - k0)) as f32;
            mapped(r, audio_map, &ap.midi_beats, blo, bhi + 1.0, maxlen, |r, a, n| {
                r.draw_midi(MidiSlot::Notes, a, n, m.0 as f32, k0 as f32, kw)
            });
            if !ap.midi_sel.is_empty() {
                r.draw_midi(MidiSlot::Sel, 0, usize::MAX, m.0 as f32, k0 as f32, ((m.1 - m.0) / (k1 - k0)) as f32);
            }
        }

        // notes column
        r.clip(Some((g.notes.0 as f32, 0.0, (g.notes.1 - g.notes.0) as f32, h as f32)));
        r.set_world(World { vbeat: g.vbeat, ppb: g.ppb, cy: g.cy, ax: g.ax(), ac: g.ac, ppd: g.ppd });
        let pad = 14.0 / g.ppb;
        let copies = |amin: f64, amax: f64| {
            let k0 = ((va0 - amax) / 360.0).floor() as i64;
            let k1 = ((va1 - amin) / 360.0).ceil() as i64;
            (k0..=k1).map(|k| k as f64 * 360.0)
        };
        let b = &ap.base;
        let dim = mode::NORMAL;
        for c in copies(b.amin, b.amax) {
            mapped(r, note_map, &b.seg_b0, blo - pad, bhi + pad, b.seg_maxlen, |r, a, n| {
                r.draw_segs(SegSlot::Base, a, n, c, (0.0, 0.0), dim)
            });
        }
        for c in copies(b.amin, b.amax) {
            mapped(r, note_map, &b.note_beats, blo - pad, bhi + pad, 0.0, |r, a, n| {
                r.draw_notes(NoteSlot::Base, a, n, c, (0.0, 0.0), dim)
            });
        }
        if !ap.sel.is_empty() {
            let sb = self.sel_beats.borrow();
            for c in copies(0.0, 360.0) {
                mapped(r, note_map, &sb, blo - pad, bhi + pad, 0.0, |r, a, n| {
                    r.draw_notes(NoteSlot::Sel, a, n, c, (0.0, 0.0), mode::NORMAL)
                });
            }
        }
        if let Some(m) = &ap.moving {
            let shift = match &ap.drag {
                Drag::Move { db, da, .. } => (*db, *da),
                _ => (0.0, 0.0),
            };
            for c in copies(m.amin - 360.0, m.amax + 360.0) {
                r.draw_segs(SegSlot::Moving, 0, usize::MAX, c, shift, mode::NORMAL);
                r.draw_notes(NoteSlot::Moving, 0, usize::MAX, c, shift, mode::NORMAL);
            }
        }
        if ap.pending.is_some() {
            let p = &ap.pending_built;
            for c in copies(p.amin, p.amax) {
                r.draw_segs(SegSlot::Pending, 0, usize::MAX, c, (0.0, 0.0), mode::NORMAL);
                r.draw_notes(NoteSlot::Pending, 0, usize::MAX, c, (0.0, 0.0), mode::NORMAL);
            }
        }
        if let Some(gh) = &ghost {
            for c in copies(gh.amin, gh.amax) {
                r.draw_segs(SegSlot::Ghost, 0, usize::MAX, c, (0.0, 0.0), mode::GHOST);
                r.draw_notes(NoteSlot::Ghost, 0, usize::MAX, c, (0.0, 0.0), mode::GHOST);
            }
        }

        // event lane
        r.clip(Some((g.lane.0 as f32, 0.0, (g.lane.1 - g.lane.0) as f32, h as f32)));
        r.set_world(World {
            vbeat: g.vbeat,
            ppb: g.ppb,
            cy: g.cy,
            ax: (g.lane.0 + g.lane.1) / 2.0,
            ac: 0.0,
            ppd: 1.0,
        });
        mapped(r, note_map, &b.lane_beats, blo - pad, bhi + pad, 0.0, |r, a, n| {
            r.draw_notes(NoteSlot::Lane, a, n, 0.0, (0.0, 0.0), mode::NORMAL)
        });
        r.clip(None);

        // overlays
        if let Drag::Box { b0, a0, b1, a1, .. } = ap.drag {
            let (x0, x1) = (g.x(a0.min(a1)), g.x(a0.max(a1)));
            let (y0, y1) = (g.y(b0.max(b1)), g.y(b0.min(b1)));
            rects.push(rect(x0, y0, x1 - x0, y1 - y0, rgba(0.4, 0.6, 1.0, 0.12)));
            for (x, y, w, hh) in [(x0, y0, x1 - x0, 1.0), (x0, y1, x1 - x0, 1.0), (x0, y0, 1.0, y1 - y0), (x1, y0, 1.0, y1 - y0)] {
                rects.push(rect(x, y, w, hh, rgba(0.5, 0.7, 1.0, 0.8)));
            }
        }
        if let (Drag::MidiBox { b0, k0, b1, k1, .. }, Some((mx, mk0, kw))) = (&ap.drag, ap.midi_layout()) {
            let (x0, x1) = (mx + (k0.min(*k1).floor() - mk0) * kw, mx + (k0.max(*k1).floor() + 1.0 - mk0) * kw);
            let (y0, y1) = (g.y(b0.max(*b1)), g.y(b0.min(*b1)));
            rects.push(rect(x0, y0, x1 - x0, y1 - y0, rgba(1.0, 1.0, 1.0, 0.10)));
            for (x, y, w, hh) in [(x0, y0, x1 - x0, 1.0), (x0, y1, x1 - x0, 1.0), (x0, y0, 1.0, y1 - y0), (x1, y0, 1.0, y1 - y0)] {
                rects.push(rect(x, y, w, hh, rgba(1.0, 1.0, 1.0, 0.7)));
            }
        }
        let x_cols_end = g.midi.map(|m| m.1).unwrap_or(g.notes.1);
        let mut bm_labels: Vec<(String, f64, [f32; 3])> = Vec::new();
        for (b, name, _, col) in ap.bookmarks() {
            let b = note_map.map_or(b, |m| m.map(b));
            if b < blo - 1.0 || b > bhi + 1.0 {
                continue;
            }
            let y = g.y(b).round();
            rects.push(rect(g.lane.0, y - 1.0, x_cols_end - g.lane.0, 2.0, rgba(col[0], col[1], col[2], 0.8)));
            bm_labels.push((name, y, col));
        }
        let shown_timing = ap.timing_preview.as_ref().unwrap_or(&ap.timing);
        let mut tp_labels: Vec<(String, f64)> = Vec::new();
        for (i, p) in shown_timing.points().iter().enumerate() {
            if p.beat < blo - 1.0 || p.beat > bhi + 1.0 {
                continue;
            }
            let y = g.y(p.beat).round();
            rects.push(rect(g.spec.0, y, g.spec.1 - g.spec.0, 1.0, rgba(0.3, 1.0, 0.9, 0.9)));
            let label = if i == 0 { format!("{} bpm @ {:.3}s", fmt_beat((p.bpm * 1000.0).round() / 1000.0), p.sec) } else { format!("{} bpm", fmt_beat((p.bpm * 1000.0).round() / 1000.0)) };
            tp_labels.push((label, y));
        }
        if ap.tool == Tool::Timing
            && let Some((mx, my)) = ap.mouse
            && (mx >= g.notes.0 && mx < g.notes.1 || mx >= g.spec.0)
        {
            rects.push(rect(g.notes.0, my.round(), g.spec.1 - g.notes.0, 1.0, rgba(0.3, 1.0, 0.9, 0.5)));
        }
        // cursor / playhead
        let (cr, cg, cb) = if ap.previewing() {
            (0.45, 0.75, 1.0)
        } else if ap.play.playing {
            if ap.play.rec { (1.0, 0.3, 0.3) } else { (0.4, 1.0, 0.5) }
        } else {
            (1.0, 0.8, 0.3)
        };
        rects.push(rect(0.0, g.cy - 1.0, w, 2.0, rgba(cr, cg, cb, 0.85)));
        if let Some(b) = ap.listen_beat() {
            let y = g.y(b);
            rects.push(rect(0.0, y - 1.0, w, 2.0, rgba(0.45, 0.75, 1.0, 0.85)));
        }
        if ap.play.playing && !ap.settings.follow_play {
            let y = g.y(ap.now_beat());
            rects.push(rect(0.0, y - 1.0, w, 2.0, rgba(cr, cg, cb, 0.85)));
        }
        // hover line
        if let Some((mx, my)) = ap.mouse
            && mx < g.spec.1
        {
            let _ = mx;
            rects.push(rect(0.0, my.round(), w, 1.0, rgba(1.0, 1.0, 1.0, 0.12)));
        }
        // headers and dividers
        rects.push(rect(0.0, 0.0, w, HEADER_H, rgba(0.13, 0.13, 0.15, 0.92)));
        for x in [Some(g.lane.1), g.midi.map(|m| m.0), Some(g.spec.0)].into_iter().flatten() {
            rects.push(rect(x - 1.0, 0.0, 2.0, h, rgba(0.25, 0.25, 0.3, 1.0)));
        }
        r.draw_rects(&rects);

        let dimtext = [0.75, 0.75, 0.8, 1.0];
        r.clip(Some((g.notes.0 as f32, 0.0, (g.notes.1 - g.notes.0) as f32, h as f32)));
        for (s, y) in &labels {
            r.draw_text(s, g.notes.0 as f32 + 3.0, *y as f32 - 15.0, 0.0, [0.6, 0.6, 0.65, 0.9]);
        }
        for (s, x) in &alabels {
            r.draw_text(s, *x as f32, 3.0, 0.5, dimtext);
        }
        r.clip(None);
        if let Some(m) = g.midi {
            let title = match &ap.midi {
                Some(md) => std::path::Path::new(&md.path)
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default(),
                None => "MIDI: drop a .mid file".to_string(),
            };
            r.clip(Some((m.0 as f32, 0.0, (m.1 - m.0) as f32, h as f32)));
            r.draw_text(&title, m.0 as f32 + 4.0, 3.0, 0.0, dimtext);
            r.clip(None);
        }
        let spec_title = match (&ap.spec, &ap.spec_error) {
            (_, Some(e)) => format!("spectrogram: {e}"),
            (Some(s), _) if !s.done => {
                format!("spectrogram {}%", (s.received * 100 / s.meta.frames.max(1)).min(100))
            }
            (Some(_), _) => "spectrogram".into(),
            (None, _) => "no song".into(),
        };
        r.clip(Some((g.spec.0 as f32, 0.0, (g.spec.1 - g.spec.0) as f32, h as f32)));
        r.draw_text(&spec_title, g.spec.0 as f32 + 4.0, 3.0, 0.0, dimtext);
        r.clip(None);
        r.draw_text("ev", ((g.lane.0 + g.lane.1) / 2.0) as f32, 3.0, 0.5, dimtext);
        r.clip(Some((g.lane.0 as f32, HEADER_H as f32, (x_cols_end - g.lane.0) as f32, h as f32)));
        for (name, y, col) in &bm_labels {
            r.draw_text(name, g.notes.1 as f32 - 6.0, *y as f32 - 17.0, 1.0, [col[0], col[1], col[2], 1.0]);
        }
        r.clip(Some((g.spec.0 as f32, HEADER_H as f32, (g.spec.1 - g.spec.0) as f32, h as f32)));
        for (s, y) in &tp_labels {
            r.draw_text(s, g.spec.1 as f32 - 6.0, *y as f32 - 16.0, 1.0, [0.3, 1.0, 0.9, 1.0]);
        }
        r.clip(None);
        if !ap.taps.is_empty() {
            let msg = match ap.tap_bpm() {
                Some((bpm, n)) => format!("tap tempo: {bpm:.2} bpm from {n} taps; enter applies it here"),
                None => format!("tap tempo: {} taps, keep going", ap.taps.len()),
            };
            r.draw_text(&msg, ((g.notes.0 + g.notes.1) / 2.0) as f32, HEADER_H as f32 + 24.0, 0.5, [0.3, 1.0, 0.9, 1.0]);
        }

        // cursor beat label
        let cb_label = format!("{}  {}", fmt_beat((ap.now_beat() * 1000.0).round() / 1000.0), fmt_time(ap.timing_preview.as_ref().unwrap_or(&ap.timing).beat_to_sec(ap.now_beat())));
        r.draw_text(&cb_label, g.notes.1 as f32 - 4.0, g.cy as f32 + 3.0, 1.0, [cr, cg, cb, 1.0]);

        let center_msg = if ap.incompatible.is_some() {
            None
        } else if !ap.connected {
            Some("Waiting for Beatblock: turn on \"Chart editor link\" in shelly-mod's settings")
        } else if !ap.doc.loaded {
            Some("Open a level in Beatblock's editor")
        } else {
            None
        };
        if let Some(m) = center_msg {
            r.draw_text(m, ((g.notes.0 + g.notes.1) / 2.0) as f32, (h / 2.0) as f32, 0.5, [1.0, 1.0, 1.0, 0.9]);
        }
        if let Some(m) = &ap.incompatible {
            r.draw_text(m, ((g.notes.0 + g.notes.1) / 2.0) as f32, (h / 2.0) as f32 + 24.0, 0.5, [1.0, 0.45, 0.4, 1.0]);
        }
        if let Some((e, t)) = &ap.error
            && t.elapsed().as_secs_f64() < 5.0
        {
            r.draw_text(e, ((g.notes.0 + g.notes.1) / 2.0) as f32, HEADER_H as f32 + 6.0, 0.5, [1.0, 0.45, 0.4, 1.0]);
        }
        if ap.settings.show_fps {
            let mut f = self.frames.borrow_mut();
            f.1 += 1;
            let el = f.0.elapsed().as_secs_f64();
            if el >= 0.5 {
                *f = (Instant::now(), 0, f.1 as f64 / el, 0.0, f.3);
            }
            let txt = format!("{:.0} fps, worst frame {:.2} ms cpu", f.2, f.4);
            r.draw_text(&txt, w as f32 - 6.0, HEADER_H as f32 + 4.0, 1.0, [0.6, 1.0, 0.6, 1.0]);
        }
    }

    fn input(self: &Rc<Self>, app: Shared) {
        let area = &self.area;

        let motion = gtk::EventControllerMotion::new();
        {
            let (c, app) = (self.clone(), app.clone());
            motion.connect_motion(move |m, x, y| {
                let state = m.current_event_state();
                let changed = {
                    let mut ap = app.borrow_mut();
                    ap.mouse = Some((x, y));
                    on_motion(&mut ap, x, y, state)
                };
                if changed {
                    c.changed();
                }
                c.poke(&app);
            });
        }
        {
            let (c, app) = (self.clone(), app.clone());
            motion.connect_leave(move |_| {
                let mut ap = app.borrow_mut();
                ap.mouse = None;
                ap.ghost = None;
                ap.hover = None;
                drop(ap);
                c.area.queue_render();
            });
        }
        area.add_controller(motion);

        let drag = gtk::GestureDrag::new();
        drag.set_button(0);
        {
            let (c, app) = (self.clone(), app.clone());
            drag.connect_drag_begin(move |gs, x, y| {
                c.area.grab_focus();
                let button = gs.current_button();
                let state = gs.current_event_state();
                {
                    let mut ap = app.borrow_mut();
                    on_press(&mut ap, button, x, y, state);
                }
                c.changed();
                c.poke(&app);
            });
        }
        {
            let (c, app) = (self.clone(), app.clone());
            drag.connect_drag_update(move |gs, dx, dy| {
                let Some((sx, sy)) = gs.start_point() else { return };
                let state = gs.current_event_state();
                {
                    let mut ap = app.borrow_mut();
                    ap.mouse = Some((sx + dx, sy + dy));
                    on_motion(&mut ap, sx + dx, sy + dy, state);
                }
                c.poke(&app);
            });
        }
        {
            let (c, app) = (self.clone(), app.clone());
            drag.connect_drag_end(move |gs, dx, dy| {
                let Some((sx, sy)) = gs.start_point() else { return };
                let state = gs.current_event_state();
                {
                    let mut ap = app.borrow_mut();
                    on_release(&mut ap, sx + dx, sy + dy, state);
                }
                c.changed();
                c.poke(&app);
            });
        }
        area.add_controller(drag);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        {
            let (c, app) = (self.clone(), app.clone());
            scroll.connect_scroll(move |sc, dx, dy| {
                let state = sc.current_event_state();
                let wheel = sc.unit() == gdk::ScrollUnit::Wheel;
                {
                    let mut ap = app.borrow_mut();
                    on_scroll(&mut ap, dx, dy, wheel, state);
                }
                c.poke(&app);
                glib::Propagation::Stop
            });
        }
        area.add_controller(scroll);

        let keys = gtk::EventControllerKey::new();
        {
            let (c, app) = (self.clone(), app.clone());
            keys.connect_key_pressed(move |_, key, _, state| {
                let handled = {
                    let mut ap = app.borrow_mut();
                    on_key(&mut ap, key, state)
                };
                c.changed();
                c.poke(&app);
                if handled { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            });
        }
        area.add_controller(keys);
    }
}

fn send_seek(app: &Shared) {
    let mut ap = app.borrow_mut();
    if !ap.seek_dirty || !ap.settings.sync_cursor || ap.play.playing || !ap.connected {
        return;
    }
    let now = Instant::now();
    if ap.last_seek_sent.is_some_and(|(_, t)| now.duration_since(t).as_millis() < 40) {
        return;
    }
    let b = ap.view.target_beat;
    if (ap.view.beat - b).abs() * ap.view.ppb > 1.0 {
        // still animating; send the destination once it's close
        if ap.last_seek_sent.is_some_and(|(sb, _)| sb == b) {
            return;
        }
    }
    ap.seek_dirty = false;
    ap.last_seek_sent = Some((b, now));
    let _ = ap.bridge.send(&json!({"t": "seek", "beat": b}));
}

fn free(state: gdk::ModifierType) -> bool {
    state.contains(gdk::ModifierType::ALT_MASK)
}

fn on_motion(ap: &mut app::App, x: f64, y: f64, state: gdk::ModifierType) -> bool {
    let g = ap.geo();
    let fr = free(state);
    match std::mem::replace(&mut ap.drag, Drag::None) {
        Drag::None => {
            ap.hover = ap.hit(x, y);
            ap.ghost = match &ap.tool {
                Tool::Place(ty) if x >= g.notes.0 && x < g.notes.1 => {
                    let (b, a) = (ap.snap_beat(g.beat_at(y), fr), ap.snap_angle(g.angle_at(x), fr));
                    let ty = ty.clone();
                    Some(ap.new_event(&ty, b, a.rem_euclid(360.0)))
                }
                _ => None,
            };
            false
        }
        Drag::Press { x: px, y: py, hit, in_lane } => {
            if (x - px).hypot(y - py) < 4.0 {
                ap.drag = Drag::Press { x: px, y: py, hit, in_lane };
                return false;
            }
            match hit {
                Some(h) if h.part == Part::Tail && ap.sel.len() <= 1 => {
                    if let Some(e) = ap.doc.get(&h.id).cloned() {
                        ap.set_selection(HashSet::from([h.id.clone()]), true);
                        ap.hidden_ids_for_drag();
                        ap.drag = Drag::Tail { id: h.id, start: e };
                    }
                }
                Some(h) => {
                    if let Some(e) = ap.doc.get(&h.id) {
                        let (sb, sa) = (e.time(), e.angle());
                        ap.hidden_ids_for_drag();
                        ap.drag = Drag::Move {
                            anchor: h.id,
                            start_beat: sb,
                            start_angle: sa,
                            db: 0.0,
                            da: 0.0,
                            free_angle: in_lane,
                        };
                    }
                }
                None => {
                    ap.drag = Drag::Box {
                        b0: g.beat_at(py),
                        a0: g.angle_at(px),
                        b1: g.beat_at(y),
                        a1: g.angle_at(x),
                        add: state.contains(gdk::ModifierType::SHIFT_MASK)
                            || state.contains(gdk::ModifierType::CONTROL_MASK),
                    };
                }
            }
            on_motion(ap, x, y, state);
            false
        }
        Drag::Move { anchor, start_beat, start_angle, free_angle, .. } => {
            let (sx, sy) = ap.mouse_start.unwrap_or((x, y));
            let raw_db = g.beat_at(y) - g.beat_at(sy);
            let raw_da = if free_angle { 0.0 } else { g.angle_at(x) - g.angle_at(sx) };
            let db = ap.snap_beat(start_beat + raw_db, fr) - start_beat;
            let da = if free_angle { 0.0 } else { ap.snap_angle(start_angle + raw_da, fr) - start_angle };
            ap.drag = Drag::Move { anchor, start_beat, start_angle, db, da, free_angle };
            false
        }
        Drag::Tail { id, start } => {
            let mut e = start.clone();
            let t0 = e.time();
            let end = ap.snap_beat(g.beat_at(y), fr).max(t0);
            let a0 = e.angle();
            let old_a2 = e.num("angle2").unwrap_or(a0);
            // keep the winding: pick the copy of the mouse angle nearest the old end
            let ma = g.angle_at(x);
            let near = ma + ((old_a2 - ma) / 360.0).round() * 360.0;
            let a2 = ap.snap_angle(near, fr);
            e.obj.insert("duration".into(), json!(round(end - t0)));
            e.obj.insert("angle2".into(), json!(round(a2)));
            ap.set_moving(&[e]);
            ap.drag = Drag::Tail { id, start };
            false
        }
        Drag::Box { b0, a0, add, .. } => {
            ap.drag = Drag::Box { b0, a0, b1: g.beat_at(y), a1: g.angle_at(x), add };
            false
        }
        Drag::Place { mut ev } => {
            let t0 = ev.time();
            let end = ap.snap_beat(g.beat_at(y), fr).max(t0);
            let a0 = ev.angle();
            let ma = g.angle_at(x);
            let start_unwrapped = ap.mouse_start.map(|(sx, _)| g.angle_at(sx)).unwrap_or(a0);
            let a2 = ap.snap_angle(a0 + (ma - start_unwrapped), fr);
            ev.obj.insert("duration".into(), json!(round(end - t0)));
            ev.obj.insert("angle2".into(), json!(round(a2)));
            ap.ghost = Some(ev.clone());
            ap.drag = Drag::Place { ev };
            false
        }
        Drag::Pan { x: lx, y: ly } => {
            let (dx, dy) = (x - lx, y - ly);
            ap.view.zoom_anchor = None;
            ap.view.target_beat += dy / ap.view.ppb;
            ap.view.beat = ap.view.target_beat;
            ap.view.target_ac -= dx / ap.view.ppd;
            ap.view.ac = ap.view.target_ac;
            ap.seek_dirty = true;
            if ap.previewing() && dy != 0.0 {
                ap.preview_seek = Some(Instant::now());
            }
            ap.drag = Drag::Pan { x, y };
            false
        }
        Drag::Scrub { y: ly, moved } => {
            let dy = y - ly;
            let moved = moved || dy.abs() > 2.0;
            if moved {
                ap.view.zoom_anchor = None;
                ap.view.target_beat += dy / ap.view.ppb;
                ap.view.beat = ap.view.target_beat;
                ap.seek_dirty = true;
                if ap.previewing() || ap.preview_seek.is_some() {
                    ap.preview_seek = Some(Instant::now());
                }
                ap.drag = Drag::Scrub { y, moved };
            } else {
                ap.drag = Drag::Scrub { y: ly, moved };
            }
            false
        }
        Drag::Listen => {
            ap.listen_at(g.beat_at(y));
            ap.drag = Drag::Listen;
            false
        }
        Drag::Retime { sec, offset, moved } => {
            let moved = moved || ap.mouse_start.is_some_and(|s| (s.1 - y).abs() > 3.0);
            if moved {
                let b = ap.snap_beat(g.beat_at(y), fr);
                ap.retime_preview(sec, b, offset);
            }
            ap.drag = Drag::Retime { sec, offset, moved };
            false
        }
        Drag::MidiBox { b0, k0, add, .. } => {
            let (b1, k1) = match ap.midi_layout() {
                Some((mx, mk0, kw)) => (g.beat_at(y), mk0 + (x - mx) / kw),
                None => (b0, k0),
            };
            ap.drag = Drag::MidiBox { b0, k0, b1, k1, add };
            false
        }
        Drag::Divider { which, x: sx, w } => {
            let d = x - sx;
            match which {
                0 => ap.settings.midi_w = (w - d).max(40.0),
                _ => ap.settings.spec_w = (w - d).max(40.0),
            }
            ap.drag = Drag::Divider { which, x: sx, w };
            false
        }
    }
}

/// Autoscroll while box-selecting or moving near the top/bottom edge.
fn tick_drag(ap: &mut app::App) {
    if !matches!(ap.drag, Drag::Box { .. } | Drag::Move { .. }) {
        return;
    }
    let Some((x, y)) = ap.mouse else { return };
    let h = ap.view.h;
    let edge = 30.0;
    let v = if y < edge + HEADER_H {
        (edge + HEADER_H - y) / edge
    } else if y > h - edge {
        -(y - (h - edge)) / edge
    } else {
        return;
    };
    let db = v * 8.0 / ap.view.ppb * 4.0;
    ap.view.target_beat += db;
    ap.view.beat = ap.view.target_beat;
    if let Some(s) = ap.mouse_start.as_mut() {
        s.1 += db * ap.view.ppb;
    }
    on_motion(ap, x, y, gdk::ModifierType::empty());
}

fn on_press(ap: &mut app::App, button: u32, x: f64, y: f64, state: gdk::ModifierType) {
    let g = ap.geo();
    ap.mouse_start = Some((x, y));
    ap.ghost = None;
    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
    // dividers
    for (which, dx) in [(0u8, g.midi.map(|m| m.0)), (1u8, Some(g.spec.0))] {
        if let Some(dx) = dx
            && (x - dx).abs() < 4.0
            && button == 1
        {
            let w = if which == 0 { g.midi.map(|m| m.1 - m.0).unwrap_or(0.0) } else { g.spec.1 - g.spec.0 };
            ap.drag = Drag::Divider { which, x, w };
            return;
        }
    }
    if button == 2 {
        ap.drag = Drag::Pan { x, y };
        return;
    }
    let in_notes = x >= g.notes.0 && x < g.notes.1;
    let in_lane = x >= g.lane.0 && x < g.lane.1;
    let in_spec = x >= g.spec.0;
    if button == 3 && (in_spec || g.midi.is_some_and(|m| x >= m.0 && x < m.1)) {
        ap.listen_at(g.beat_at(y));
        ap.drag = Drag::Listen;
        return;
    }
    if ap.tool == Tool::Timing && button == 1 && (in_notes || in_spec) {
        let sec = ap.timing.beat_to_sec(g.beat_at(y));
        ap.drag = Drag::Retime { sec, offset: shift, moved: false };
        return;
    }
    if let Some((mx, k0, kw)) = ap.midi_layout()
        && g.midi.is_some_and(|m| x >= m.0 && x < m.1)
        && button == 1
    {
        match ap.midi_hit(x, y) {
            Some(i) => {
                let mut s = ap.midi_sel.clone();
                if ctrl {
                    if !s.remove(&i) {
                        s.insert(i);
                    }
                } else if shift {
                    s.insert(i);
                } else {
                    s = HashSet::from([i]);
                }
                ap.set_selection(HashSet::new(), true);
                ap.set_midi_selection(s);
            }
            None => {
                let k = k0 + (x - mx) / kw;
                let b = g.beat_at(y);
                ap.drag = Drag::MidiBox { b0: b, k0: k, b1: b, k1: k, add: ctrl || shift };
            }
        }
        return;
    }
    if !in_notes && !in_lane {
        if button == 1 {
            ap.drag = Drag::Scrub { y, moved: false };
        }
        return;
    }
    let hit = ap.hit(x, y);
    if button == 3 {
        if let Some(h) = hit {
            if ap.sel.contains(&h.id) {
                ap.delete_selection();
            } else {
                ap.edit("Delete", vec![Op::Del(h.id)]);
            }
        }
        return;
    }
    if button != 1 {
        return;
    }
    let fr = free(state);
    if let (Tool::Place(ty), true, None) = (ap.tool.clone(), in_notes, &hit) {
        let (b, a) = (ap.snap_beat(g.beat_at(y), fr), ap.snap_angle(g.angle_at(x), fr));
        let ev = ap.new_event(&ty, b, a.rem_euclid(360.0));
        if is_hold(&ty) {
            ap.drag = Drag::Place { ev };
        } else {
            let id = ev.id.clone();
            if ap.edit("Place note", vec![Op::Add(ev)]) {
                ap.set_selection(HashSet::from([id.clone()]), true);
                ap.drag = Drag::Press { x, y, hit: Some(app::Hit { id, part: Part::Head }), in_lane: false };
            }
        }
        return;
    }
    match &hit {
        Some(h) => {
            let mut sel = ap.sel.clone();
            if ctrl {
                if !sel.remove(&h.id) {
                    sel.insert(h.id.clone());
                }
            } else if shift {
                sel.insert(h.id.clone());
            } else if !sel.contains(&h.id) {
                sel = HashSet::from([h.id.clone()]);
            }
            ap.set_selection(sel, true);
        }
        None => {
            if !ctrl && !shift {
                ap.set_selection(HashSet::new(), true);
            }
        }
    }
    if in_lane && hit.is_none() {
        // clicking the lane's background just seeks
        ap.scroll_to(ap.snap_beat(g.beat_at(y), fr));
        return;
    }
    ap.drag = Drag::Press { x, y, hit, in_lane };
}

fn on_release(ap: &mut app::App, x: f64, y: f64, _state: gdk::ModifierType) {
    let g = ap.geo();
    match std::mem::replace(&mut ap.drag, Drag::None) {
        Drag::Move { db, da, .. } => {
            let ids = ap.sel.clone();
            let ops = ap.move_ops(&ids, db, da);
            ap.end_drag_hiding();
            ap.edit("Move", ops);
        }
        Drag::Tail { id, .. } => {
            let (dur, a2) = tail_values(ap, &id, x, y);
            ap.end_drag_hiding();
            let mut set = Map::new();
            set.insert("duration".into(), json!(dur));
            set.insert("angle2".into(), json!(a2));
            ap.edit("Change hold", vec![Op::Set { id, set, unset: Vec::new() }]);
        }
        Drag::Box { b0, a0, b1, a1, add } => {
            let mut ids = ap.box_select(b0, a0, b1, a1);
            if add {
                ids.extend(ap.sel.iter().cloned());
            }
            ap.set_selection(ids, true);
        }
        Drag::Place { mut ev } => {
            if ev.num("duration").unwrap_or(0.0) <= 0.0 {
                ev.obj.insert("duration".into(), json!(ap.beat_step()));
            }
            let id = ev.id.clone();
            ap.ghost = None;
            if ap.edit("Place hold", vec![Op::Add(ev)]) {
                ap.set_selection(HashSet::from([id]), true);
            }
        }
        Drag::Scrub { moved: false, .. } => {
            let b = ap.snap_beat(g.beat_at(y), false);
            ap.jump_to(b);
        }
        Drag::Listen => ap.listen_stop(),
        Drag::Retime { moved: true, .. } => ap.retime_apply(),
        Drag::Retime { moved: false, .. } => {
            ap.retime_cancel();
            let b = ap.snap_beat(g.beat_at(y), false);
            ap.add_tempo_point(b);
        }
        Drag::MidiBox { b0, k0, b1, k1, add } => {
            if (g.y(b0) - g.y(b1)).abs() < 4.0 && ap.mouse_start.is_some_and(|s| (s.0 - x).abs() < 4.0) {
                if !add {
                    ap.set_midi_selection(HashSet::new());
                }
                let b = ap.snap_beat(b0, false);
                ap.jump_to(b);
            } else {
                let mut s = ap.midi_box(b0, k0, b1, k1);
                if add {
                    s.extend(ap.midi_sel.iter().copied());
                }
                ap.set_selection(HashSet::new(), true);
                ap.set_midi_selection(s);
            }
        }
        Drag::Divider { .. } => ap.settings.save(),
        _ => {}
    }
    ap.mouse_start = None;
    ap.hover = ap.hit(x, y);
}

fn tail_values(ap: &app::App, id: &str, x: f64, y: f64) -> (f64, f64) {
    let g = ap.geo();
    let Some(e) = ap.doc.get(id) else { return (0.0, 0.0) };
    let t0 = e.time();
    let end = ap.snap_beat(g.beat_at(y), false).max(t0);
    let a0 = e.angle();
    let old_a2 = e.num("angle2").unwrap_or(a0);
    let ma = g.angle_at(x);
    let near = ma + ((old_a2 - ma) / 360.0).round() * 360.0;
    (round(end - t0), round(ap.snap_angle(near, false)))
}

fn on_scroll(ap: &mut app::App, dx: f64, dy: f64, wheel: bool, state: gdk::ModifierType) {
    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
    let alt = state.contains(gdk::ModifierType::ALT_MASK);
    let my = ap.mouse.map(|m| m.1).unwrap_or(ap.geo().cy);
    if ctrl {
        let f = if wheel { 1.25f64.powf(-dy) } else { (-dy * 0.01).exp() };
        ap.zoom_at(f, my);
        ap.settings.ppb = ap.view.target_ppb;
    } else if alt {
        let f = if wheel { 1.2f64.powf(-dy) } else { (-dy * 0.01).exp() };
        ap.view.ppd = (ap.view.ppd * f).clamp(0.2, 20.0);
        ap.settings.ppd = ap.view.ppd;
    } else if shift || dx != 0.0 {
        let d = if shift { dy + dx } else { dx };
        let px = if wheel { d * 60.0 } else { d };
        ap.view.target_ac += px / ap.view.ppd;
        if !wheel {
            ap.view.ac = ap.view.target_ac;
        }
    }
    if !ctrl && !alt && !shift && dy != 0.0 {
        ap.view.zoom_anchor = None;
        let px = if wheel { -dy * 80.0 } else { -dy };
        if ap.previewing() || ap.preview_seek.is_some() {
            ap.preview_seek = Some(Instant::now());
            ap.view.target_beat = ap.view.beat;
        }
        ap.view.target_beat += px / ap.view.ppb;
        if !wheel {
            ap.view.beat = ap.view.target_beat;
        }
        ap.seek_dirty = true;
    }
}

fn on_key(ap: &mut app::App, key: gdk::Key, state: gdk::ModifierType) -> bool {
    use gdk::Key;
    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
    let lower = key.to_lower();
    if ctrl {
        match lower {
            Key::z if shift => ap.send(json!({"t": "redo"})),
            Key::z => ap.send(json!({"t": "undo"})),
            Key::y => ap.send(json!({"t": "redo"})),
            Key::a => ap.select_all(),
            Key::c => ap.copy_selection(),
            Key::x => {
                ap.copy_selection();
                ap.delete_selection();
            }
            Key::v => ap.paste(),
            _ => return false,
        }
        return true;
    }
    let step = if shift { 1.0 } else { ap.beat_step() };
    match key {
        Key::Escape => {
            if ap.previewing() {
                ap.preview_stop();
            } else if !ap.taps.is_empty() {
                ap.taps.clear();
            } else if ap.play.playing {
                ap.send(json!({"t": "stop"}));
            } else if ap.tool != Tool::Select {
                ap.tool = Tool::Select;
                ap.ghost = None;
            } else {
                ap.set_selection(HashSet::new(), true);
            }
        }
        Key::Delete | Key::BackSpace => ap.delete_selection(),
        Key::space => ap.preview_toggle(),
        Key::p => playtest(ap),
        Key::r => record(ap),
        Key::b => ap.add_bookmark(),
        Key::bracketleft => ap.jump_bookmark(false),
        Key::bracketright => ap.jump_bookmark(true),
        Key::t => ap.tap(),
        Key::Return | Key::KP_Enter if !ap.taps.is_empty() => ap.tap_apply(),
        Key::_0 => {
            ap.tool = Tool::Timing;
            ap.ghost = None;
        }
        Key::v => {
            ap.tool = Tool::Select;
            ap.ghost = None;
        }
        Key::x | Key::m => ap.mirror_selection(),
        Key::f => ap.settings.follow_play = !ap.settings.follow_play,
        Key::Home => ap.jump_to(0.0),
        Key::End => {
            let last = ap.doc.events.iter().map(Event::time).fold(0.0, f64::max);
            ap.jump_to(last);
        }
        Key::Page_Up => {
            let b = ap.view.target_beat + ap.view.h * 0.8 / ap.view.ppb;
            ap.jump_to(b);
        }
        Key::Page_Down => {
            let b = ap.view.target_beat - ap.view.h * 0.8 / ap.view.ppb;
            ap.jump_to(b);
        }
        Key::Up | Key::Down => {
            let d = if key == Key::Up { step } else { -step };
            if ap.sel.is_empty() {
                let b = ap.snap_beat(ap.view.target_beat, false) + d;
                ap.scroll_to(b);
            } else {
                let ids = ap.sel.clone();
                let ops = ap.move_ops(&ids, d, 0.0);
                ap.edit("Nudge", ops);
            }
        }
        Key::Left | Key::Right => {
            let d = if key == Key::Right { ap.angle_step() } else { -ap.angle_step() };
            if ap.sel.is_empty() {
                ap.view.target_ac += d;
            } else {
                let ids = ap.sel.clone();
                let ops = ap.move_ops(&ids, 0.0, d);
                ap.edit("Rotate", ops);
            }
        }
        _ => {
            let n = key.to_unicode().and_then(|c| c.to_digit(10));
            match n {
                Some(d) if (1..=app::TOOLS.len() as u32).contains(&d) => {
                    ap.tool = Tool::Place(app::TOOLS[d as usize - 1].0.to_string());
                }
                _ => return false,
            }
        }
    }
    true
}

pub fn playtest(ap: &mut app::App) {
    ap.preview_stop();
    if ap.play.playing {
        ap.send(json!({"t": "stop"}));
        return;
    }
    let beat = ap.view.target_beat;
    let rate = ap.settings.playtest_rate;
    let raise = ap.settings.raise_game;
    ap.play.started_from = Some(beat);
    ap.send(json!({"t": "playtest", "beat": beat, "rate": rate, "raise": raise}));
}

pub fn record(ap: &mut app::App) {
    ap.preview_stop();
    if ap.play.playing {
        ap.send(json!({"t": "stop"}));
        return;
    }
    let beat = ap.view.target_beat;
    let raise = ap.settings.raise_game;
    ap.play.started_from = Some(beat);
    ap.send(json!({"t": "record", "beat": beat, "raise": raise}));
}

fn draw_spec(r: &mut Renderer, ap: &app::App, sp: &crate::spectro::Spectrogram, g: &app::Geo) {
    let (blo, bhi) = g.beats();
    let t = ap.timing_preview.as_ref().unwrap_or(&ap.timing);
    let (s0, s1) = (t.beat_to_sec(blo), t.beat_to_sec(bhi));
    let fs = sp.meta.frame_sec();
    // seconds per pixel, at the current tempo
    let spp = (s1 - s0) / g.h.max(1.0);
    let mut level = 0;
    while level + 1 < sp.levels.len() && fs * (1 << (level + 1)) as f64 <= spp * 1.5 {
        level += 1;
    }
    let lfs = fs * (1 << level) as f64;
    let frames = sp.frames(level);
    let f0 = ((s0 / lfs).floor().max(0.0)) as usize;
    let f1 = ((s1 / lfs).ceil().max(0.0) as usize).min(frames);
    if f0 >= f1 {
        return;
    }
    let (x0, x1) = (g.spec.0 as f32, g.spec.1 as f32);
    let pts = t.points();
    let (range, off): ((f32, f32), &[f32]) = if ap.settings.spec_auto {
        (sp.auto_range, &sp.band_offset)
    } else {
        ((ap.settings.spec_floor, ap.settings.spec_ceil), &[0.0; BINS])
    };
    for tile in f0 / TILE..f1.div_ceil(TILE) {
        let ta = (tile * TILE) as f64 * lfs;
        let tb = ((tile * TILE + TILE).min(frames)) as f64 * lfs;
        let (a, b) = (ta.max(s0), tb.min(s1));
        if a >= b {
            continue;
        }
        // split at tempo changes so each piece maps linearly
        let mut cuts = vec![a];
        for p in pts {
            if p.sec > a && p.sec < b {
                cuts.push(p.sec);
            }
        }
        cuts.push(b);
        let mut verts = Vec::with_capacity(cuts.len() * 6);
        // texel centres: frame k covers [k, k+1) * lfs
        let v = |s: f64| ((s / lfs - (tile * TILE) as f64) / TILE as f64) as f32;
        for w in cuts.windows(2) {
            let (pa, pb) = (w[0], w[1]);
            let ya = g.y(t.sec_to_beat(pa)) as f32;
            let yb = g.y(t.sec_to_beat(pb)) as f32;
            let (va, vb) = (v(pa), v(pb));
            let u0 = 0.5 / BINS as f32;
            let u1 = 1.0 - u0;
            verts.extend_from_slice(&[
                [x0, ya, u0, va],
                [x1, ya, u1, va],
                [x1, yb, u1, vb],
                [x0, ya, u0, va],
                [x1, yb, u1, vb],
                [x0, yb, u0, vb],
            ]);
        }
        r.draw_spec(level, tile, &verts, range, off);
    }
}

/// Calls `draw(first, count)` for the instances (sorted by `beats`) that `map`
/// puts in [lo, hi], one piece of the map at a time. `back` also takes
/// instances starting that far before (holds).
fn mapped(
    r: &mut Renderer,
    map: Option<&BeatMap>,
    beats: &[f64],
    lo: f64,
    hi: f64,
    back: f64,
    mut draw: impl FnMut(&mut Renderer, usize, usize),
) {
    let Some(m) = map else {
        let (a, n) = range(beats, lo - back, hi);
        draw(r, a, n);
        return;
    };
    for (k, s) in m.segs.iter().enumerate() {
        let end = m.segs.get(k + 1).map_or(f64::INFINITY, |n| n.start);
        let a = beats.partition_point(|b| *b <= s.start).max(beats.partition_point(|b| *b < s.inv(lo) - back));
        let z = beats.partition_point(|b| *b <= end).min(beats.partition_point(|b| *b <= s.inv(hi)));
        if z > a {
            r.set_map(Some(*s));
            draw(r, a, z - a);
        }
    }
    r.set_map(None);
}
