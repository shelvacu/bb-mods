//! Window, toolbar and the handling of messages from the game.

use crate::app::{self, App, Shared, TOOLS, Tool, pending_from};
use crate::bridge::{Bridge, In};
use crate::canvas::{self, Canvas};
use crate::inspector::Inspector;
use crate::spectro::{self, Spectrogram};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

const BEAT_SNAPS: &[u32] = &[0, 1, 2, 3, 4, 5, 6, 8, 12, 16, 24, 32];
const ANGLE_SNAPS: &[u32] = &[0, 4, 8, 12, 16, 24, 32, 48, 64];

pub struct Ui {
    app: Shared,
    canvas: Rc<Canvas>,
    inspector: Rc<Inspector>,
    status: gtk::Label,
    conn: gtk::Label,
    title: gtk::Label,
    variant: gtk::DropDown,
    variant_list: RefCell<Vec<String>>,
    tools: Vec<gtk::ToggleButton>,
    beat_snap: gtk::DropDown,
    angle_snap: gtk::DropDown,
    play_btn: gtk::Button,
    preview_btn: gtk::Button,
    bookmarks: gtk::Box,
    bookmarks_sig: RefCell<String>,
    rec_btn: gtk::Button,
    midi_tracks: gtk::Box,
    midi_offset: gtk::SpinButton,
    updating: Cell<bool>,
    spec_gen: Cell<u64>,
    last_cursor_from_game: Cell<Option<Instant>>,
}

fn check(label: &str, on: bool) -> gtk::CheckButton {
    let c = gtk::CheckButton::with_label(label);
    c.set_active(on);
    c
}

impl Ui {
    pub fn build(gapp: &gtk::Application, port: u16) {
        let (bridge, rx) = Bridge::start(port);
        let app: Shared = Rc::new(RefCell::new(App::new(bridge)));
        let canvas = Canvas::new(app.clone());
        let inspector = Inspector::new(app.clone());

        let win = gtk::ApplicationWindow::builder()
            .application(gapp)
            .title("Beatblock chart editor")
            .default_width(1600)
            .default_height(950)
            .build();

        // header
        let header = gtk::HeaderBar::new();
        let conn = gtk::Label::new(Some("○ offline"));
        conn.add_css_class("dim-label");
        header.pack_start(&conn);
        let undo = gtk::Button::with_label("Undo");
        undo.set_tooltip_text(Some("Undo (ctrl+z)"));
        let redo = gtk::Button::with_label("Redo");
        redo.set_tooltip_text(Some("Redo (ctrl+shift+z)"));
        let save = gtk::Button::with_label("Save");
        save.set_tooltip_text(Some("Save both files (ctrl+s)"));
        header.pack_start(&undo);
        header.pack_start(&redo);
        header.pack_start(&save);
        let title_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Beatblock chart editor"));
        title.add_css_class("title");
        let variant = gtk::DropDown::from_strings(&[]);
        variant.set_tooltip_text(Some("Variant (reopens the level in the game's editor)"));
        title_box.append(&title);
        title_box.append(&variant);
        header.set_title_widget(Some(&title_box));

        let menu_btn = gtk::MenuButton::new();
        menu_btn.set_label("View");
        header.pack_end(&menu_btn);
        let rec_btn = gtk::Button::with_label("● Record");
        rec_btn.set_tooltip_text(Some("Record notes with the note recorder from the cursor (r)"));
        let play_btn = gtk::Button::with_label("▶ Playtest");
        play_btn.set_tooltip_text(Some("Playtest in the game from the cursor (space)"));
        play_btn.add_css_class("suggested-action");
        let rate = gtk::SpinButton::with_range(0.1, 2.0, 0.05);
        rate.set_digits(2);
        rate.set_tooltip_text(Some("Playtest speed"));
        rate.set_value(app.borrow().settings.playtest_rate);
        header.pack_end(&rec_btn);
        let preview_btn = gtk::Button::with_label("♪ Preview");
        preview_btn.set_tooltip_text(Some("Play the song here with hitsounds (space)"));
        header.pack_end(&play_btn);
        header.pack_end(&rate);
        header.pack_end(&preview_btn);
        win.set_titlebar(Some(&header));

        // tool row
        let toolrow = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        toolrow.set_margin_start(6);
        toolrow.set_margin_end(6);
        toolrow.set_margin_top(4);
        toolrow.set_margin_bottom(4);
        let tools_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        tools_box.add_css_class("linked");
        let mut tools = Vec::new();
        let sel_btn = gtk::ToggleButton::with_label("Select");
        sel_btn.set_tooltip_text(Some("Select (v)"));
        tools_box.append(&sel_btn);
        tools.push(sel_btn.clone());
        for (i, (_, name)) in TOOLS.iter().enumerate() {
            let b = gtk::ToggleButton::with_label(name);
            b.set_group(Some(&sel_btn));
            b.set_tooltip_text(Some(&format!("{name} ({})", i + 1)));
            tools_box.append(&b);
            tools.push(b);
        }
        let timing_btn = gtk::ToggleButton::with_label("Timing");
        timing_btn.set_group(Some(&sel_btn));
        timing_btn.set_tooltip_text(Some(
            "Timing (0): drag the spectrogram so a hit lands on a beat line (changes the tempo before it; shift moves the whole song). Click adds a tempo change.",
        ));
        tools_box.append(&timing_btn);
        tools.push(timing_btn);
        sel_btn.set_active(true);
        toolrow.append(&tools_box);
        let bm_btn = gtk::MenuButton::new();
        bm_btn.set_label("Bookmarks");
        bm_btn.set_tooltip_text(Some("Jump to a bookmark (b adds one at the cursor, [ and ] jump)"));
        let bookmark_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let bm_scroll = gtk::ScrolledWindow::builder()
            .child(&bookmark_box)
            .max_content_height(500)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .build();
        let bm_pop = gtk::Popover::new();
        bm_pop.set_child(Some(&bm_scroll));
        bm_btn.set_popover(Some(&bm_pop));
        toolrow.append(&bm_btn);
        toolrow.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        let bs_strs: Vec<String> = BEAT_SNAPS.iter().map(|v| if *v == 0 { "free".into() } else { format!("1/{v}") }).collect();
        let as_strs: Vec<String> = ANGLE_SNAPS.iter().map(|v| if *v == 0 { "free".into() } else { format!("{v}") }).collect();
        let beat_snap = gtk::DropDown::from_strings(&bs_strs.iter().map(String::as_str).collect::<Vec<_>>());
        let angle_snap = gtk::DropDown::from_strings(&as_strs.iter().map(String::as_str).collect::<Vec<_>>());
        beat_snap.set_tooltip_text(Some("Beat snap"));
        angle_snap.set_tooltip_text(Some("Angle snap (directions per circle)"));
        toolrow.append(&gtk::Label::new(Some("Beat")));
        toolrow.append(&beat_snap);
        toolrow.append(&gtk::Label::new(Some("Angle")));
        toolrow.append(&angle_snap);

        // settings popover
        let pop_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        pop_box.set_margin_top(8);
        pop_box.set_margin_bottom(8);
        pop_box.set_margin_start(8);
        pop_box.set_margin_end(8);
        let s = app.borrow().settings.clone();
        let c_midi = check("Show MIDI column", s.show_midi);
        let c_guides = check("MIDI onsets as lines in the notes column", s.midi_guides);
        let c_snapmidi = check("Snap to MIDI onsets (within 8 px)", s.snap_midi);
        let c_follow = check("Follow playback (f)", s.follow_play);
        let c_return = check("Return to the start after a playtest", s.return_after_play);
        let c_sync = check("Move the game editor's cursor along", s.sync_cursor);
        let c_raise = check("Raise the game window on playtest", s.raise_game);
        let c_fps = check("Show FPS", s.show_fps);
        let c_auto = check("Spectrogram auto levels", s.spec_auto);
        let c_keep = check("Retiming keeps notes on the audio", s.keep_audio);
        c_keep.set_tooltip_text(Some(
            "Changing a tempo moves the notes and tempo changes after it so they stay where they were in the song",
        ));
        for c in [&c_midi, &c_guides, &c_snapmidi, &c_follow, &c_return, &c_sync, &c_raise, &c_fps, &c_auto, &c_keep] {
            pop_box.append(c);
        }
        let grid = gtk::Grid::new();
        grid.set_row_spacing(4);
        grid.set_column_spacing(6);
        let floor = gtk::SpinButton::with_range(-120.0, 0.0, 1.0);
        floor.set_value(s.spec_floor as f64);
        let ceil = gtk::SpinButton::with_range(-120.0, 0.0, 1.0);
        ceil.set_value(s.spec_ceil as f64);
        let midi_offset = gtk::SpinButton::with_range(-600000.0, 600000.0, 1.0);
        midi_offset.set_digits(1);
        grid.attach(&gtk::Label::new(Some("Spectrogram floor (dB)")), 0, 0, 1, 1);
        grid.attach(&floor, 1, 0, 1, 1);
        grid.attach(&gtk::Label::new(Some("Spectrogram ceiling (dB)")), 0, 1, 1, 1);
        grid.attach(&ceil, 1, 1, 1, 1);
        grid.attach(&gtk::Label::new(Some("MIDI offset (ms)")), 0, 2, 1, 1);
        grid.attach(&midi_offset, 1, 2, 1, 1);
        let ticks_modes = ["notes", "midi", "both", "off"];
        let ticks_dd = gtk::DropDown::from_strings(&["chart notes", "MIDI notes", "both", "off"]);
        ticks_dd.set_selected(ticks_modes.iter().position(|m| *m == s.ticks).unwrap_or(0) as u32);
        let music_vol = gtk::SpinButton::with_range(0.0, 1.0, 0.05);
        music_vol.set_digits(2);
        music_vol.set_value(s.music_volume as f64);
        let tick_vol = gtk::SpinButton::with_range(0.0, 1.0, 0.05);
        tick_vol.set_digits(2);
        tick_vol.set_value(s.tick_volume as f64);
        grid.attach(&gtk::Label::new(Some("Preview hitsounds")), 0, 3, 1, 1);
        grid.attach(&ticks_dd, 1, 3, 1, 1);
        grid.attach(&gtk::Label::new(Some("Music volume")), 0, 4, 1, 1);
        grid.attach(&music_vol, 1, 4, 1, 1);
        grid.attach(&gtk::Label::new(Some("Hitsound volume")), 0, 5, 1, 1);
        grid.attach(&tick_vol, 1, 5, 1, 1);
        pop_box.append(&grid);
        let midi_btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let midi_open = gtk::Button::with_label("Choose MIDI file…");
        let midi_clear = gtk::Button::with_label("No MIDI");
        midi_btns.append(&midi_open);
        midi_btns.append(&midi_clear);
        pop_box.append(&midi_btns);
        let midi_tracks = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let scroller = gtk::ScrolledWindow::builder()
            .child(&midi_tracks)
            .max_content_height(260)
            .propagate_natural_height(true)
            .build();
        pop_box.append(&scroller);
        let pop = gtk::Popover::new();
        pop.set_child(Some(&pop_box));
        menu_btn.set_popover(Some(&pop));

        // layout
        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.set_margin_start(6);
        status.add_css_class("monospace");
        status.add_css_class("caption");
        let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
        right.append(&canvas.area);
        right.append(&status);
        let insp_scroll = gtk::ScrolledWindow::builder()
            .child(&inspector.root)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
        paned.set_start_child(Some(&insp_scroll));
        paned.set_end_child(Some(&right));
        paned.set_position(s.inspector_w);
        paned.set_shrink_start_child(false);
        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        vbox.append(&toolrow);
        vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        vbox.append(&paned);
        win.set_child(Some(&vbox));

        let ui = Rc::new(Ui {
            app: app.clone(),
            canvas: canvas.clone(),
            inspector: inspector.clone(),
            status,
            conn,
            title,
            variant,
            variant_list: RefCell::new(Vec::new()),
            tools,
            beat_snap,
            angle_snap,
            play_btn,
            preview_btn,
            bookmarks: bookmark_box,
            bookmarks_sig: RefCell::new(String::new()),
            rec_btn,
            midi_tracks,
            midi_offset,
            updating: Cell::new(false),
            spec_gen: Cell::new(0),
            last_cursor_from_game: Cell::new(None),
        });

        {
            let u = ui.clone();
            *canvas.on_change.borrow_mut() = Some(Box::new(move || u.sync()));
        }
        {
            let u = ui.clone();
            *inspector.poke.borrow_mut() = Some(Rc::new(move || {
                u.canvas.poke(&u.app);
            }));
        }
        {
            let u = ui.clone();
            *inspector.focus_canvas.borrow_mut() = Some(Rc::new(move || {
                u.canvas.area.grab_focus();
            }));
        }

        // wiring
        let simple = |b: &gtk::Button, msg: &'static str| {
            let u = ui.clone();
            b.connect_clicked(move |_| u.app.borrow_mut().send(json!({ "t": msg })));
        };
        simple(&undo, "undo");
        simple(&redo, "redo");
        simple(&save, "save");
        {
            let u = ui.clone();
            ui.play_btn.connect_clicked(move |_| {
                canvas::playtest(&mut u.app.borrow_mut());
            });
        }
        {
            let u = ui.clone();
            ui.rec_btn.connect_clicked(move |_| {
                canvas::record(&mut u.app.borrow_mut());
            });
        }
        {
            let u = ui.clone();
            rate.connect_value_changed(move |r| {
                let mut ap = u.app.borrow_mut();
                ap.settings.playtest_rate = r.value();
                ap.settings.save();
            });
        }
        for (i, b) in ui.tools.iter().enumerate() {
            let u = ui.clone();
            b.connect_toggled(move |b| {
                if !b.is_active() || u.updating.get() {
                    return;
                }
                let mut ap = u.app.borrow_mut();
                ap.tool = if i == 0 {
                    Tool::Select
                } else if i > TOOLS.len() {
                    Tool::Timing
                } else {
                    Tool::Place(TOOLS[i - 1].0.to_string())
                };
                ap.ghost = None;
                drop(ap);
                u.canvas.area.grab_focus();
            });
        }
        {
            let u = ui.clone();
            ui.beat_snap.connect_selected_notify(move |d| {
                if u.updating.get() {
                    return;
                }
                if let Some(v) = BEAT_SNAPS.get(d.selected() as usize) {
                    let mut ap = u.app.borrow_mut();
                    ap.settings.beat_snap = *v;
                    ap.settings.save();
                    ap.sel_gen += 1;
                }
                u.canvas.poke(&u.app);
                u.inspector.sync();
            });
        }
        {
            let u = ui.clone();
            ui.angle_snap.connect_selected_notify(move |d| {
                if u.updating.get() {
                    return;
                }
                if let Some(v) = ANGLE_SNAPS.get(d.selected() as usize) {
                    let mut ap = u.app.borrow_mut();
                    ap.settings.angle_snap = *v;
                    ap.settings.save();
                }
                u.canvas.poke(&u.app);
            });
        }
        {
            let u = ui.clone();
            ui.variant.connect_selected_notify(move |d| {
                if u.updating.get() {
                    return;
                }
                let list = u.variant_list.borrow();
                if let Some(v) = list.get(d.selected() as usize) {
                    let mut ap = u.app.borrow_mut();
                    if ap.doc.snap.variant.as_deref() != Some(v) {
                        let path = ap.doc.snap.path.clone();
                        ap.send(json!({"t": "open", "path": path, "variant": v}));
                    }
                }
            });
        }
        let bind = |c: &gtk::CheckButton, f: fn(&mut crate::settings::Settings, bool)| {
            let u = ui.clone();
            c.connect_toggled(move |c| {
                {
                    let mut ap = u.app.borrow_mut();
                    f(&mut ap.settings, c.is_active());
                    ap.settings.save();
                    ap.midi_built = (u64::MAX, u64::MAX);
                }
                u.canvas.poke(&u.app);
            });
        };
        bind(&c_midi, |s, v| s.show_midi = v);
        bind(&c_guides, |s, v| s.midi_guides = v);
        bind(&c_snapmidi, |s, v| s.snap_midi = v);
        bind(&c_follow, |s, v| s.follow_play = v);
        bind(&c_return, |s, v| s.return_after_play = v);
        bind(&c_sync, |s, v| s.sync_cursor = v);
        bind(&c_raise, |s, v| s.raise_game = v);
        bind(&c_fps, |s, v| s.show_fps = v);
        bind(&c_auto, |s, v| s.spec_auto = v);
        bind(&c_keep, |s, v| s.keep_audio = v);
        {
            let u = ui.clone();
            ticks_dd.connect_selected_notify(move |d| {
                let mut ap = u.app.borrow_mut();
                ap.settings.ticks = ticks_modes[d.selected() as usize % 4].to_string();
                ap.settings.save();
                ap.update_ticks(true);
            });
        }
        {
            let u = ui.clone();
            music_vol.connect_value_changed(move |b| {
                let mut ap = u.app.borrow_mut();
                ap.settings.music_volume = b.value() as f32;
                ap.settings.save();
                ap.update_ticks(false);
            });
        }
        {
            let u = ui.clone();
            tick_vol.connect_value_changed(move |b| {
                let mut ap = u.app.borrow_mut();
                ap.settings.tick_volume = b.value() as f32;
                ap.settings.save();
                ap.update_ticks(false);
            });
        }
        {
            let u = ui.clone();
            ui.preview_btn.connect_clicked(move |_| {
                u.app.borrow_mut().preview_toggle();
                u.sync();
                u.canvas.poke(&u.app);
            });
        }
        {
            let u = ui.clone();
            floor.connect_value_changed(move |b| {
                u.app.borrow_mut().settings.spec_floor = b.value() as f32;
                u.app.borrow().settings.save();
                u.canvas.poke(&u.app);
            });
        }
        {
            let u = ui.clone();
            ceil.connect_value_changed(move |b| {
                u.app.borrow_mut().settings.spec_ceil = b.value() as f32;
                u.app.borrow().settings.save();
                u.canvas.poke(&u.app);
            });
        }
        {
            let u = ui.clone();
            ui.midi_offset.connect_value_changed(move |b| {
                if u.updating.get() {
                    return;
                }
                let mut ap = u.app.borrow_mut();
                ap.level_settings_mut().midi_offset_ms = b.value();
                ap.settings.save();
                ap.midi_built = (u64::MAX, u64::MAX);
                drop(ap);
                u.canvas.poke(&u.app);
            });
        }
        {
            let (u, win2) = (ui.clone(), win.clone());
            midi_open.connect_clicked(move |_| {
                let filter = gtk::FileFilter::new();
                filter.add_suffix("mid");
                filter.add_suffix("midi");
                filter.set_name(Some("MIDI files"));
                let filters = gio::ListStore::new::<gtk::FileFilter>();
                filters.append(&filter);
                let dialog = gtk::FileDialog::builder().title("MIDI file").filters(&filters).build();
                if let Some(dir) = u.app.borrow().doc.snap.dir.clone() {
                    dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
                }
                let u2 = u.clone();
                dialog.open(Some(&win2), gio::Cancellable::NONE, move |r| {
                    if let Ok(f) = r
                        && let Some(p) = f.path()
                    {
                        u2.load_midi(&p.to_string_lossy(), true);
                    }
                });
            });
        }
        {
            let u = ui.clone();
            midi_clear.connect_clicked(move |_| {
                let mut ap = u.app.borrow_mut();
                ap.midi = None;
                ap.midi_gen += 1;
                ap.level_settings_mut().midi_path = Some(String::new());
                ap.settings.save();
                drop(ap);
                u.sync_midi_tracks();
                u.canvas.poke(&u.app);
            });
        }
        {
            let u = ui.clone();
            paned.connect_position_notify(move |p| {
                if let Ok(mut ap) = u.app.try_borrow_mut() {
                    ap.settings.inspector_w = p.position();
                }
            });
        }

        // drop a MIDI file anywhere
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        {
            let u = ui.clone();
            drop.connect_drop(move |_, v, _, _| {
                let Ok(list) = v.get::<gdk::FileList>() else { return false };
                for f in list.files() {
                    if let Some(p) = f.path() {
                        let s = p.to_string_lossy().to_string();
                        let lower = s.to_lowercase();
                        if lower.ends_with(".mid") || lower.ends_with(".midi") {
                            u.load_midi(&s, true);
                            return true;
                        }
                    }
                }
                false
            });
        }
        win.add_controller(drop);

        // window-wide shortcuts
        let actions = [
            ("save", "<Ctrl>s", json!({"t": "save"})),
            ("playtest", "F5", Value::Null),
            ("record", "F6", Value::Null),
            ("stop", "F8", json!({"t": "stop"})),
        ];
        for (name, accel, msg) in actions {
            let a = gio::SimpleAction::new(name, None);
            let u = ui.clone();
            a.connect_activate(move |_, _| {
                let mut ap = u.app.borrow_mut();
                match name {
                    "playtest" => canvas::playtest(&mut ap),
                    "record" => canvas::record(&mut ap),
                    _ => ap.send(msg.clone()),
                }
            });
            gapp.add_action(&a);
            gapp.set_accels_for_action(&format!("app.{name}"), &[accel]);
        }

        {
            let u = ui.clone();
            win.connect_close_request(move |_| {
                u.app.borrow().settings.save();
                glib::Propagation::Proceed
            });
        }

        // messages from the game
        {
            let u = ui.clone();
            glib::spawn_future_local(async move {
                while let Ok(m) = rx.recv().await {
                    u.handle(m);
                    // drain what's queued before redrawing
                    while let Ok(m) = rx.try_recv() {
                        u.handle(m);
                    }
                    u.sync();
                    u.canvas.poke(&u.app);
                }
            });
        }

        ui.sync();
        win.present();
        canvas.area.grab_focus();
    }

    fn handle(self: &Rc<Self>, m: In) {
        let mut ap = self.app.borrow_mut();
        if ap.incompatible.is_some() && !matches!(m, In::Connected | In::Disconnected) {
            return;
        }
        match m {
            In::Connected => {
                ap.connected = true;
                ap.incompatible = None;
            }
            In::Disconnected => {
                ap.connected = false;
                ap.incompatible = None;
                ap.doc.clear();
                ap.pending = None;
                ap.pending_gen = 1;
                ap.play = app::Play::default();
            }
            In::Schema(s) => {
                ap.schema = s;
                ap.schema_gen += 1;
            }
            In::Level(None) => ap.doc.clear(),
            In::Level(Some(snap)) => {
                let new_level = ap.doc.snap.path != snap.path || !ap.doc.loaded;
                let new_song = ap.doc.snap.song_path != snap.song_path || ap.spec.is_none();
                let song = snap.song_path.clone();
                ap.doc.load(snap);
                let keep: HashSet<String> = ap.sel.iter().filter(|id| ap.doc.get(id).is_some()).cloned().collect();
                ap.set_selection(keep, false);
                drop(ap);
                if new_song {
                    self.load_song(song);
                }
                if new_level {
                    self.autoload_midi();
                }
                return;
            }
            In::Delta { set, del } => {
                for e in set {
                    ap.doc.upsert(e);
                }
                for id in &del {
                    ap.doc.remove(id);
                }
                if del.iter().any(|d| ap.sel.contains(d)) {
                    let keep: HashSet<String> = ap.sel.iter().filter(|id| ap.doc.get(id).is_some()).cloned().collect();
                    ap.set_selection(keep, false);
                }
            }
            In::Msg(v) => match v.get("t").and_then(Value::as_str).unwrap_or("") {
                "hello" => {
                    let theirs = v.get("proto").and_then(Value::as_u64).unwrap_or(0);
                    let ours = crate::bridge::PROTO;
                    if theirs != ours {
                        let older = if theirs < ours { "the game (shelly-mod is older)" } else { "this editor (it is older)" };
                        ap.incompatible = Some(format!(
                            "game speaks link protocol {theirs}, editor {ours}: update and restart {older}"
                        ));
                        ap.doc.clear();
                    }
                }
                "play" => {
                    if v.get("stopped").is_some() {
                        ap.play.playing = false;
                        if let Some(b) = ap.play.started_from.take()
                            && ap.settings.return_after_play
                        {
                            ap.view.target_beat = b;
                            ap.view.beat = b;
                        }
                    } else {
                        let n = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
                        if !ap.play.playing {
                            ap.play.playing = true;
                            if ap.play.started_from.is_none() {
                                ap.play.started_from = Some(ap.view.target_beat);
                            }
                        }
                        ap.play.beat = n("beat");
                        ap.play.bpm = n("bpm");
                        ap.play.at = Some(Instant::now());
                        ap.play.rec = v.get("rec").and_then(Value::as_bool).unwrap_or(false);
                    }
                }
                "cursor" => {
                    if let Some(b) = v.get("beat").and_then(Value::as_f64)
                        && !ap.play.playing
                    {
                        let ours = ap.last_seek_sent.is_some_and(|(_, t)| t.elapsed().as_millis() < 400);
                        if !ours && matches!(ap.drag, app::Drag::None) {
                            ap.view.zoom_anchor = None;
                            ap.view.target_beat = b;
                            self.last_cursor_from_game.set(Some(Instant::now()));
                        }
                    }
                }
                "select" => {
                    if matches!(ap.drag, app::Drag::None) {
                        let ids: HashSet<String> = v
                            .get("ids")
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                            .unwrap_or_default();
                        // the game only knows single selections; don't let it shrink ours
                        if !(ids.len() <= 1 && ap.sel.len() > 1 && ids.iter().all(|i| ap.sel.contains(i))) {
                            ap.set_selection(ids, false);
                        }
                    }
                }
                "pending" => {
                    ap.pending = pending_from(&v);
                    ap.pending_gen = 1;
                }
                "status" => ap.doc.snap.unsaved = v.get("unsaved").and_then(Value::as_bool).unwrap_or(false),
                "error" => {
                    let msg = v.get("msg").and_then(Value::as_str).unwrap_or("error").to_string();
                    ap.flash_error(format!("game: {msg}"));
                }
                _ => {}
            },
        }
        let _ = self.last_cursor_from_game.get();
    }

    fn load_song(self: &Rc<Self>, path: Option<String>) {
        let sgen = self.spec_gen.get() + 1;
        self.spec_gen.set(sgen);
        {
            let mut ap = self.app.borrow_mut();
            ap.spec = None;
            ap.spec_error = None;
        }
        let Some(path) = path else { return };
        let rx = spectro::spawn(path.clone());
        let u = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                if u.spec_gen.get() != sgen {
                    return;
                }
                {
                    let mut ap = u.app.borrow_mut();
                    match m {
                        spectro::Msg::Meta(meta) => ap.spec = Some(Spectrogram::new(path.clone(), meta)),
                        spectro::Msg::Chunk { start, data } => {
                            if let Some(s) = ap.spec.as_mut() {
                                s.add(start, &data);
                            }
                        }
                        spectro::Msg::Done => {
                            if let Some(s) = ap.spec.as_mut() {
                                s.done = true;
                                s.auto_levels();
                            }
                        }
                        spectro::Msg::Error(e) => ap.spec_error = Some(e),
                    }
                }
                u.canvas.poke(&u.app);
            }
        });
    }

    fn autoload_midi(self: &Rc<Self>) {
        let (stored, dir) = {
            let mut ap = self.app.borrow_mut();
            ap.midi = None;
            ap.midi_gen += 1;
            let dir = ap.doc.snap.dir.clone();
            (ap.level_settings_mut().midi_path.clone(), dir)
        };
        let path = match stored {
            Some(p) if p.is_empty() => None,
            Some(p) => Some(p),
            None => dir.and_then(|d| {
                let mut found: Vec<String> = std::fs::read_dir(d)
                    .ok()?
                    .filter_map(|e| e.ok())
                    .map(|e| e.path().to_string_lossy().to_string())
                    .filter(|p| {
                        let l = p.to_lowercase();
                        l.ends_with(".mid") || l.ends_with(".midi")
                    })
                    .collect();
                found.sort();
                found.into_iter().next()
            }),
        };
        if let Some(p) = path {
            self.load_midi(&p, false);
        } else {
            self.sync_midi_tracks();
        }
    }

    fn load_midi(self: &Rc<Self>, path: &str, remember: bool) {
        let r = crate::midi::load(path);
        {
            let mut ap = self.app.borrow_mut();
            match r {
                Ok(m) => {
                    ap.midi = Some(m);
                    if remember {
                        ap.level_settings_mut().midi_path = Some(path.to_string());
                        ap.settings.save();
                    }
                }
                Err(e) => {
                    ap.midi = None;
                    ap.flash_error(format!("MIDI {path}: {e}"));
                }
            }
            ap.midi_gen += 1;
        }
        self.sync_midi_tracks();
        self.canvas.poke(&self.app);
    }

    fn sync_midi_tracks(self: &Rc<Self>) {
        while let Some(c) = self.midi_tracks.first_child() {
            self.midi_tracks.remove(&c);
        }
        let (tracks, hidden, offset) = {
            let mut ap = self.app.borrow_mut();
            let tracks: Vec<(usize, String, usize)> = ap
                .midi
                .as_ref()
                .map(|m| {
                    m.tracks
                        .iter()
                        .enumerate()
                        .map(|(i, n)| (i, n.clone(), m.notes.iter().filter(|x| x.track as usize == i).count()))
                        .filter(|t| t.2 > 0)
                        .collect()
                })
                .unwrap_or_default();
            let ls = ap.level_settings_mut().clone();
            (tracks, ls.hidden_tracks, ls.midi_offset_ms)
        };
        self.updating.set(true);
        self.midi_offset.set_value(offset);
        self.updating.set(false);
        for (i, name, count) in tracks {
            let c = check(&format!("{name} ({count} notes)"), !hidden.contains(&i));
            let u = self.clone();
            c.connect_toggled(move |c| {
                let mut ap = u.app.borrow_mut();
                let ls = ap.level_settings_mut();
                ls.hidden_tracks.retain(|t| *t != i);
                if !c.is_active() {
                    ls.hidden_tracks.push(i);
                }
                ap.settings.save();
                ap.midi_built = (u64::MAX, u64::MAX);
                drop(ap);
                u.canvas.poke(&u.app);
            });
            self.midi_tracks.append(&c);
        }
    }

    /// Brings the widgets in line with the app state.
    pub fn sync(self: &Rc<Self>) {
        self.updating.set(true);
        {
            let ap = self.app.borrow();
            self.conn.set_text(if ap.incompatible.is_some() {
                "⚠ version mismatch"
            } else if ap.connected {
                "● connected"
            } else {
                "○ offline"
            });
            let title = if ap.doc.loaded {
                let p = ap.doc.snap.path.trim_end_matches('/');
                let name = p.rsplit('/').next().unwrap_or(p);
                format!("{name}{}", if ap.doc.snap.unsaved { " •" } else { "" })
            } else {
                "Beatblock chart editor".into()
            };
            self.title.set_text(&title);
            let vars = ap.doc.snap.variants.clone();
            if *self.variant_list.borrow() != vars {
                let strs: Vec<&str> = vars.iter().map(String::as_str).collect();
                self.variant.set_model(Some(&gtk::StringList::new(&strs)));
                *self.variant_list.borrow_mut() = vars.clone();
            }
            self.variant.set_visible(!vars.is_empty());
            if let Some(v) = &ap.doc.snap.variant
                && let Some(i) = vars.iter().position(|x| x == v)
            {
                self.variant.set_selected(i as u32);
            }
            let ti = match &ap.tool {
                Tool::Select => 0,
                Tool::Place(t) => TOOLS.iter().position(|x| x.0 == t).map(|i| i + 1).unwrap_or(0),
                Tool::Timing => TOOLS.len() + 1,
            };
            if !self.tools[ti].is_active() {
                self.tools[ti].set_active(true);
            }
            if let Some(i) = BEAT_SNAPS.iter().position(|v| *v == ap.settings.beat_snap) {
                self.beat_snap.set_selected(i as u32);
            }
            if let Some(i) = ANGLE_SNAPS.iter().position(|v| *v == ap.settings.angle_snap) {
                self.angle_snap.set_selected(i as u32);
            }
            self.preview_btn.set_label(if ap.previewing() { "⏸ Pause" } else { "♪ Preview" });
            self.play_btn.set_label(if ap.play.playing && !ap.play.rec { "■ Stop" } else { "▶ Playtest" });
            self.rec_btn.set_label(if ap.play.playing && ap.play.rec { "■ Stop" } else { "● Record" });
            self.status.set_text(&status_text(&ap));
        }
        self.updating.set(false);
        self.sync_bookmarks();
        self.inspector.sync();
    }

    fn sync_bookmarks(self: &Rc<Self>) {
        let bms = self.app.borrow().bookmarks();
        let sig: String = bms.iter().map(|b| format!("{}:{};", b.0, b.1)).collect();
        if *self.bookmarks_sig.borrow() == sig {
            return;
        }
        *self.bookmarks_sig.borrow_mut() = sig;
        while let Some(c) = self.bookmarks.first_child() {
            self.bookmarks.remove(&c);
        }
        if bms.is_empty() {
            let l = gtk::Label::new(Some("No bookmarks yet: press b to add one at the cursor"));
            l.add_css_class("dim-label");
            self.bookmarks.append(&l);
        }
        for (beat, name, _, _) in bms {
            let sec = self.app.borrow().timing.beat_to_sec(beat);
            let text = format!("{}   {}  ·  beat {}", canvas::fmt_time(sec), if name.is_empty() { "(unnamed)" } else { &name }, beat);
            let b = gtk::Button::with_label(&text);
            b.add_css_class("flat");
            if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                l.set_xalign(0.0);
            }
            let u = self.clone();
            b.connect_clicked(move |b| {
                u.app.borrow_mut().jump_to(beat);
                if let Some(p) = b.ancestor(gtk::Popover::static_type()).and_then(|p| p.downcast::<gtk::Popover>().ok()) {
                    p.popdown();
                }
                u.canvas.poke(&u.app);
                u.canvas.area.grab_focus();
            });
            self.bookmarks.append(&b);
        }
    }
}

fn status_text(ap: &App) -> String {
    let g = ap.geo();
    let mut s = String::new();
    if let Some((x, y)) = ap.mouse {
        let b = g.beat_at(y);
        s.push_str(&format!("beat {:>10.3}   {}", b, canvas::fmt_time(ap.timing.beat_to_sec(b))));
        if x >= g.notes.0 && x < g.notes.1 {
            s.push_str(&format!("   angle {:>7.2}°", g.angle_at(x).rem_euclid(360.0)));
        }
        s.push_str(&format!("   {:.1} bpm", ap.timing.bpm_at(b)));
    }
    s.push_str(&format!("      {} events, {} selected", ap.doc.events.len(), ap.sel.len()));
    s
}
