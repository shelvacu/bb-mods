//! The attributes column: the selected events' properties, as the game's
//! own property definitions (captured by the bridge) describe them.

use crate::app::{Shared, round};
use crate::doc::{Event, Op, Prop};
use gtk::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type Setter = Box<dyn Fn(Option<&Value>, bool)>;

pub struct Inspector {
    pub root: gtk::Box,
    pending: gtk::Box,
    content: gtk::Box,
    sig: RefCell<String>,
    pending_sig: RefCell<String>,
    setters: RefCell<Vec<(String, Setter)>>,
    updating: Rc<Cell<bool>>,
    app: Shared,
    pub poke: RefCell<Option<Rc<dyn Fn()>>>,
    pub focus_canvas: RefCell<Option<Rc<dyn Fn()>>>,
}

/// pseudo key for a bookmark's r, g and b
const RGB: &str = "\u{0}rgb";

const BEAT_SNAPS: &[u32] = &[0, 1, 2, 3, 4, 6, 8, 12, 16];
const ANGLE_SNAPS: &[u32] = &[0, 4, 8, 12, 16, 24, 32, 64];

const HELP: &str = "\
Mouse
  click: select (ctrl toggle, shift add)
  drag a note: move · drag a hold's end: reshape
  drag empty space: box select
  right-click: delete
  middle drag: pan · wheel: scroll
  ctrl+wheel: zoom time · alt+wheel: zoom angle
  shift+wheel: pan angle (wraps forever)
  alt while dragging: no snapping
  MIDI/spectrogram: click to seek, drag to scroll,
    hold right button to listen there (cursor stays)

Keys
  1-9: place block, side, inverse, mine, hold,
       mine hold, trace, bounce, extra tap
  v / esc: select tool
  space: preview here with hitsounds
  p: playtest in the game · r: record here
  b: bookmark here · [ / ]: previous / next bookmark
  0: timing tool · t: tap tempo (while previewing),
     enter applies it
  esc while playing: stop
  arrows: nudge selection (shift: whole beats)
  x: mirror · del: delete
  ctrl+z / ctrl+shift+z: undo / redo
  ctrl+c / x / v: copy / cut / paste at cursor
  ctrl+a: select all notes · ctrl+s: save
  f: follow playback · home / end";

#[derive(Clone)]
struct Field {
    key: String,
    kind: String,
    tip: String,
    prop: Option<Prop>,
    step: f64,
    optional: bool,
    true_or_nil: bool,
    enum_values: Vec<String>,
}

fn label(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l
}

fn number_default(f: &Field) -> Value {
    f.prop.as_ref().and_then(|p| p.opts.get("default").cloned()).unwrap_or(json!(0))
}

impl Inspector {
    pub fn new(app: Shared) -> Rc<Inspector> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.set_margin_top(8);
        root.set_margin_bottom(8);
        root.set_margin_start(8);
        root.set_margin_end(8);
        let pending = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.append(&pending);
        root.append(&content);
        Rc::new(Inspector {
            root,
            pending,
            content,
            sig: RefCell::new("-".into()),
            pending_sig: RefCell::new("-".into()),
            setters: RefCell::new(Vec::new()),
            updating: Rc::new(Cell::new(false)),
            app,
            poke: RefCell::new(None),
            focus_canvas: RefCell::new(None),
        })
    }

    fn poke(&self) {
        if let Some(p) = self.poke.borrow().clone() {
            p();
        }
    }

    pub fn sync(self: &Rc<Self>) {
        self.sync_pending();
        let (sig, evs) = {
            let ap = self.app.borrow();
            let mut ids: Vec<&String> = ap.sel.iter().collect();
            ids.sort();
            let mut sig = format!("{}|{}|{}|", ap.schema_gen, ap.doc.loaded, ap.doc.snap.variants.join(","));
            if ids.is_empty() && !ap.midi_sel.is_empty() {
                sig.push_str(&format!("midi{}:{}|", ap.midi_sel_gen, ap.midi_sel.len()));
            }
            if ids.len() <= 64 {
                for id in &ids {
                    sig.push_str(id);
                    sig.push(',');
                }
            } else {
                sig.push_str(&format!("{}:{}", ids.len(), ap.sel_gen));
            }
            let evs: Vec<Event> = ids.iter().filter_map(|id| ap.doc.get(id).cloned()).collect();
            // which fields exist depends on the types, too
            let mut types: Vec<&str> = evs.iter().map(Event::ty).collect();
            types.sort();
            types.dedup();
            sig.push_str(&types.join(","));
            // and on optional fields being set
            if evs.len() == 1 {
                let mut keys: Vec<&String> = evs[0].obj.keys().collect();
                keys.sort();
                for k in keys {
                    sig.push(';');
                    sig.push_str(k);
                }
            }
            (sig, evs)
        };
        if *self.sig.borrow() != sig {
            *self.sig.borrow_mut() = sig;
            self.rebuild(&evs);
        } else {
            self.refresh(&evs);
        }
    }

    fn fields(&self, evs: &[Event]) -> Vec<Field> {
        let ap = self.app.borrow();
        let sc = &ap.schema;
        let mut out = Vec::new();
        let field = |key: &str, kind: &str, tip: &str, step: f64| Field {
            key: key.into(),
            kind: kind.into(),
            tip: tip.into(),
            prop: None,
            step,
            optional: false,
            true_or_nil: false,
            enum_values: Vec::new(),
        };
        out.push(field("time", "decimal", "Beat to activate on", ap.beat_step()));
        out.push(field("angle", "decimal", "Angle to activate at", ap.angle_step()));
        let infos: Vec<_> = evs.iter().map(|e| sc.types.get(e.ty())).collect();
        if !evs.is_empty() && evs.iter().all(|e| e.ty() == "bookmark") {
            // the game edits these three keys with its own colour picker
            out.push(field(RGB, "rgbKeys", "Colour of the bookmark's ring (black: no ring)", 0.0));
        }
        if !ap.doc.snap.variants.is_empty()
            && infos.iter().all(|t| t.is_some_and(|t| !t.chart && !t.hide_variant))
        {
            let mut f = field("variant", "enum", "Make this event specific to a variant", 0.0);
            f.optional = true;
            f.enum_values = ap.doc.snap.variants.clone();
            out.push(f);
        }
        if infos.iter().all(|t| t.is_some_and(|t| !t.hide_order)) {
            let mut f = field("order", "int", "Order to run on, lower = first", 1.0);
            f.optional = true;
            out.push(f);
        }
        if let Some(Some(first)) = infos.first() {
            for p in &first.props {
                if out.iter().any(|f| f.key == p.key) {
                    continue;
                }
                let everywhere = infos
                    .iter()
                    .all(|t| t.is_some_and(|t| t.props.iter().any(|q| q.key == p.key && q.kind == p.kind)));
                if !everywhere {
                    continue;
                }
                let step = p.opt_f64("step").unwrap_or(if p.kind == "int" { 1.0 } else { 0.01 });
                let enum_values = match p.kind.as_str() {
                    "enum" => p.opt_str("enum").and_then(|e| sc.enums.get(e)).cloned().unwrap_or_default(),
                    _ => Vec::new(),
                };
                out.push(Field {
                    key: p.key.clone(),
                    kind: p.kind.clone(),
                    tip: p.tip.clone(),
                    prop: Some(p.clone()),
                    step: if step == 0.0 { 0.01 } else { step },
                    optional: p.opt_bool("optional"),
                    true_or_nil: p.opt_bool("trueOrNil"),
                    enum_values,
                });
            }
        }
        out
    }

    fn edit_many(&self, kv: &[(&str, Value)]) {
        if self.updating.get() {
            return;
        }
        {
            let mut ap = self.app.borrow_mut();
            let ids: Vec<String> = ap.sel.iter().cloned().collect();
            let ops = ids
                .into_iter()
                .map(|id| {
                    let set: Map<String, Value> = kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
                    Op::Set { id, set, unset: Vec::new() }
                })
                .collect();
            ap.edit("Edit colour", ops);
        }
        self.poke();
    }

    /// Options for turning the selected MIDI notes into chart notes.
    fn midi_panel(self: &Rc<Self>) {
        let (n, c) = {
            let ap = self.app.borrow();
            (ap.midi_sel.len(), ap.settings.midi_convert.clone())
        };
        let t = label(&format!("{n} MIDI notes selected"));
        t.add_css_class("title-4");
        self.content.append(&t);
        let grid = gtk::Grid::new();
        grid.set_row_spacing(4);
        grid.set_column_spacing(6);
        let set = {
            let me = self.clone();
            move |f: &dyn Fn(&mut crate::settings::MidiConvert)| {
                let mut ap = me.app.borrow_mut();
                f(&mut ap.settings.midi_convert);
                ap.settings.save();
            }
        };
        let set = Rc::new(set);
        let dropdown = |row: i32, name: &str, tip: &str, values: &[(&str, &str)], cur: &str, f: fn(&mut crate::settings::MidiConvert, String)| {
            let labels: Vec<&str> = values.iter().map(|v| v.1).collect();
            let dd = gtk::DropDown::from_strings(&labels);
            dd.set_selected(values.iter().position(|v| v.0 == cur).unwrap_or(0) as u32);
            dd.set_tooltip_text(Some(tip));
            let keys: Vec<String> = values.iter().map(|v| v.0.to_string()).collect();
            let s2 = set.clone();
            dd.connect_selected_notify(move |d| {
                let k = keys[d.selected() as usize % keys.len()].clone();
                s2(&|m| f(m, k.clone()));
            });
            grid.attach(&label(name), 0, row, 1, 1);
            grid.attach(&dd, 1, row, 1, 1);
        };
        let types: Vec<(&str, &str)> = crate::app::TOOLS.iter().filter(|t| !crate::app::is_hold(t.0)).map(|t| (t.0, t.1)).collect();
        dropdown(0, "Note type", "Long notes become holds (mine holds from mines) if that's on", &types, &c.ty, |m, v| m.ty = v);
        dropdown(
            1,
            "Angle",
            "Contour: turns by the step when the pitch goes up, back when it goes down. Pitch: base + step per semitone above the lowest note. Step: turns by the step every note. Fixed: always the base angle.",
            &[("contour", "follow the contour"), ("pitch", "from pitch"), ("step", "step each note"), ("fixed", "fixed")],
            &c.angle_mode,
            |m, v| m.angle_mode = v,
        );
        dropdown(
            4,
            "Chords",
            "Which notes of notes starting together become chart notes",
            &[("highest", "highest note"), ("lowest", "lowest note"), ("all", "all, spread by the step")],
            &c.chords,
            |m, v| m.chords = v,
        );
        let spin = |row: i32, name: &str, lo: f64, hi: f64, step: f64, cur: f64, f: fn(&mut crate::settings::MidiConvert, f64)| {
            let sb = gtk::SpinButton::with_range(lo, hi, step);
            sb.set_digits(2);
            sb.set_value(cur);
            let s2 = set.clone();
            sb.connect_value_changed(move |b| {
                let v = b.value();
                s2(&|m| f(m, v));
            });
            grid.attach(&label(name), 0, row, 1, 1);
            grid.attach(&sb, 1, row, 1, 1);
        };
        spin(2, "Base angle", -360.0, 360.0, 22.5, c.base, |m, v| m.base = v);
        spin(3, "Step (°)", -180.0, 180.0, 5.625, c.degrees, |m, v| m.degrees = v);
        spin(5, "Hold if ≥ (beats)", 0.0, 64.0, 0.25, c.hold_min, |m, v| m.hold_min = v);
        let check = |row: i32, name: &str, cur: bool, f: fn(&mut crate::settings::MidiConvert, bool)| {
            let cb = gtk::CheckButton::with_label(name);
            cb.set_active(cur);
            let s2 = set.clone();
            cb.connect_toggled(move |b| {
                let v = b.is_active();
                s2(&|m| f(m, v));
            });
            grid.attach(&cb, 0, row, 2, 1);
        };
        check(6, "Long notes become holds", c.holds, |m, v| m.holds = v);
        check(7, "Snap to the beat grid", c.snap_beat, |m, v| m.snap_beat = v);
        check(8, "Snap to the angle grid", c.snap_angle, |m, v| m.snap_angle = v);
        self.content.append(&grid);
        let go = gtk::Button::with_label("Create notes");
        go.add_css_class("suggested-action");
        {
            let me = self.clone();
            go.connect_clicked(move |_| {
                me.app.borrow_mut().midi_convert();
                me.poke();
            });
        }
        let clear = gtk::Button::with_label("Deselect");
        {
            let me = self.clone();
            clear.connect_clicked(move |_| {
                me.app.borrow_mut().set_midi_selection(std::collections::HashSet::new());
                me.poke();
            });
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&go);
        row.append(&clear);
        self.content.append(&row);
        let hint = label("Click MIDI notes to select them (shift adds, ctrl toggles), or drag a box. Hide tracks in the View menu to leave them out.");
        hint.set_wrap(true);
        hint.add_css_class("dim-label");
        self.content.append(&hint);
    }

    fn edit(&self, key: &str, v: Option<Value>) {
        if self.updating.get() {
            return;
        }
        {
            let mut ap = self.app.borrow_mut();
            let ids: Vec<String> = ap.sel.iter().cloned().collect();
            let ops = ids
                .into_iter()
                .map(|id| match &v {
                    Some(v) => {
                        let mut set = Map::new();
                        set.insert(key.to_string(), v.clone());
                        Op::Set { id, set, unset: Vec::new() }
                    }
                    None => Op::Set { id, set: Map::new(), unset: vec![key.to_string()] },
                })
                .collect();
            ap.edit(&format!("Edit {key}"), ops);
        }
        self.poke();
    }

    fn rebuild(self: &Rc<Self>, evs: &[Event]) {
        // GTK would move focus to the first new field, where keys edit it
        if self.content.focus_child().is_some()
            && let Some(f) = self.focus_canvas.borrow().clone()
        {
            glib::idle_add_local_once(move || f());
        }
        while let Some(c) = self.content.first_child() {
            self.content.remove(&c);
        }
        self.setters.borrow_mut().clear();
        let (loaded, connected, title, info) = {
            let ap = self.app.borrow();
            let title = match evs.len() {
                0 => String::new(),
                1 => ap.schema.display_name(evs[0].ty()).to_string(),
                n => {
                    let mut counts: Vec<(String, usize)> = Vec::new();
                    for e in evs {
                        let name = ap.schema.display_name(e.ty()).to_string();
                        match counts.iter_mut().find(|c| c.0 == name) {
                            Some(c) => c.1 += 1,
                            None => counts.push((name, 1)),
                        }
                    }
                    counts.sort_by(|a, b| b.1.cmp(&a.1));
                    let parts: Vec<String> = counts.iter().take(4).map(|(n, c)| format!("{c} {n}")).collect();
                    format!("{n} events: {}{}", parts.join(", "), if counts.len() > 4 { ", …" } else { "" })
                }
            };
            let info = evs.first().and_then(|e| ap.schema.types.get(e.ty())).map(|t| t.tooltip.clone());
            (ap.doc.loaded, ap.connected, title, info)
        };
        if evs.is_empty() && !self.app.borrow().midi_sel.is_empty() {
            self.midi_panel();
            return;
        }
        if evs.is_empty() {
            let text = if !connected {
                "Not connected to Beatblock."
            } else if !loaded {
                "No level is open in Beatblock's editor."
            } else {
                "Nothing selected."
            };
            let l = label(text);
            l.add_css_class("dim-label");
            self.content.append(&l);
            let help = label(HELP);
            help.add_css_class("caption");
            help.add_css_class("monospace");
            self.content.append(&help);
            return;
        }
        let t = label(&title);
        t.add_css_class("title-4");
        t.set_wrap(true);
        self.content.append(&t);
        if evs.len() == 1
            && let Some(i) = info.filter(|i| !i.is_empty())
        {
            let l = label(&i);
            l.add_css_class("dim-label");
            l.set_wrap(true);
            self.content.append(&l);
        }
        let grid = gtk::Grid::new();
        grid.set_row_spacing(4);
        grid.set_column_spacing(6);
        let fields = self.fields(evs);
        for (row, f) in fields.iter().enumerate() {
            self.add_field(&grid, row as i32, f);
        }
        self.content.append(&grid);

        // fields the schema doesn't describe, as raw JSON
        if evs.len() == 1 {
            let known: Vec<&str> = fields.iter().map(|f| f.key.as_str()).collect();
            let rgb = fields.iter().any(|f| f.key == RGB);
            let mut extra: Vec<(&String, &Value)> =
                evs[0].obj.iter().filter(|(k, _)| k.as_str() != "type" && !known.contains(&k.as_str()))
                .filter(|(k, _)| !(rgb && matches!(k.as_str(), "r" | "g" | "b")))
                .collect();
            extra.sort_by(|a, b| a.0.cmp(b.0));
            if !extra.is_empty() {
                let exp = gtk::Expander::new(Some("Other fields"));
                let g2 = gtk::Grid::new();
                g2.set_row_spacing(4);
                g2.set_column_spacing(6);
                for (row, (k, _)) in extra.iter().enumerate() {
                    let f = Field {
                        key: (*k).clone(),
                        kind: "json".into(),
                        tip: "Not described by the game's editor; edited as JSON".into(),
                        prop: None,
                        step: 0.0,
                        optional: false,
                        true_or_nil: false,
                        enum_values: Vec::new(),
                    };
                    self.add_field(&g2, row as i32, &f);
                }
                exp.set_child(Some(&g2));
                self.content.append(&exp);
            }
        }

        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let del = gtk::Button::with_label("Delete");
        del.add_css_class("destructive-action");
        {
            let me = self.clone();
            del.connect_clicked(move |_| {
                me.app.borrow_mut().delete_selection();
                me.poke();
            });
        }
        buttons.append(&del);
        let mirror = gtk::Button::with_label("Mirror");
        {
            let me = self.clone();
            mirror.connect_clicked(move |_| {
                me.app.borrow_mut().mirror_selection();
                me.poke();
            });
        }
        buttons.append(&mirror);
        self.content.append(&buttons);
        self.refresh(evs);
    }

    fn add_field(self: &Rc<Self>, grid: &gtk::Grid, row: i32, f: &Field) {
        let name = label(if f.key == RGB { "colour" } else { &f.key });
        name.set_tooltip_text(Some(&f.tip));
        let enable = (f.optional || f.true_or_nil && f.kind != "bool").then(|| {
            let c = gtk::CheckButton::new();
            c.set_tooltip_text(Some("Set this optional field"));
            c
        });
        let (widget, set): (gtk::Widget, Setter) = self.make_widget(f);
        widget.set_hexpand(true);
        widget.set_tooltip_text(Some(&f.tip));
        if let Some(c) = &enable {
            grid.attach(c, 0, row, 1, 1);
            let me = self.clone();
            let f2 = f.clone();
            c.connect_toggled(move |c| {
                if c.is_active() {
                    me.edit(&f2.key, Some(default_for(&f2)));
                } else {
                    me.edit(&f2.key, None);
                }
            });
        }
        grid.attach(&name, 1, row, 1, 1);
        grid.attach(&widget, 2, row, 1, 1);
        let up = self.updating.clone();
        let w2 = widget.clone();
        let setter: Setter = Box::new(move |v: Option<&Value>, mixed: bool| {
            up.set(true);
            if let Some(c) = &enable {
                c.set_active(v.is_some());
                c.set_inconsistent(mixed && v.is_none());
            }
            w2.set_sensitive(v.is_some() || enable.is_none());
            set(v, mixed);
            up.set(false);
        });
        self.setters.borrow_mut().push((f.key.clone(), setter));
    }

    fn make_widget(self: &Rc<Self>, f: &Field) -> (gtk::Widget, Setter) {
        let me = self.clone();
        let key = f.key.clone();
        match f.kind.as_str() {
            "decimal" | "int" => {
                let p = f.prop.as_ref();
                let min = p.and_then(|p| p.opt_f64("min")).unwrap_or(-1e9);
                let max = p.and_then(|p| p.opt_f64("max")).unwrap_or(1e9);
                let sb = gtk::SpinButton::with_range(min, max, f.step);
                sb.set_digits(if f.kind == "int" { 0 } else { 4 });
                sb.set_numeric(false);
                sb.set_update_policy(gtk::SpinButtonUpdatePolicy::IfValid);
                let int = f.kind == "int";
                sb.connect_value_changed(move |sb| {
                    let v = sb.value();
                    me.edit(&key, Some(if int { json!(v.round() as i64) } else { json!(round(v)) }));
                });
                let w = sb.clone();
                (
                    sb.upcast(),
                    Box::new(move |v, mixed| {
                        if w.has_focus() || w.first_child().is_some_and(|c| c.has_focus()) {
                            return;
                        }
                        w.set_value(v.and_then(Value::as_f64).unwrap_or(0.0));
                        w.set_tooltip_text(mixed.then_some("values differ; editing sets all"));
                    }),
                )
            }
            "bool" => {
                let c = gtk::CheckButton::new();
                let tri = f.true_or_nil;
                c.connect_toggled(move |c| {
                    me.edit(&key, if c.is_active() { Some(json!(true)) } else if tri { None } else { Some(json!(false)) });
                });
                let w = c.clone();
                (
                    c.upcast(),
                    Box::new(move |v, mixed| {
                        w.set_active(v.and_then(Value::as_bool).unwrap_or(false));
                        w.set_inconsistent(mixed);
                    }),
                )
            }
            "enum" | "ease" => {
                let values: Vec<String> = if f.kind == "ease" { ease_names() } else { f.enum_values.clone() };
                let strs: Vec<&str> = values.iter().map(String::as_str).collect();
                let dd = gtk::DropDown::from_strings(&strs);
                dd.set_enable_search(values.len() > 12);
                let vals = values.clone();
                dd.connect_selected_notify(move |dd| {
                    if let Some(s) = vals.get(dd.selected() as usize) {
                        me.edit(&key, Some(json!(s)));
                    }
                });
                let w = dd.clone();
                (
                    dd.upcast(),
                    Box::new(move |v, _| {
                        let s = v.and_then(Value::as_str).unwrap_or("");
                        let i = values.iter().position(|x| x == s).map(|i| i as u32).unwrap_or(gtk::INVALID_LIST_POSITION);
                        w.set_selected(i);
                    }),
                )
            }
            "rgbKeys" => {
                let b = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
                b.connect_rgba_notify(move |b| {
                    let c = b.rgba();
                    let to = |x: f32| (x * 255.0).round() as i64;
                    me.edit_many(&[("r", json!(to(c.red()))), ("g", json!(to(c.green()))), ("b", json!(to(c.blue())))]);
                });
                let w = b.clone();
                (
                    b.upcast(),
                    Box::new(move |v, _| {
                        let g = |k: &str| v.and_then(|v| v.get(k)).and_then(Value::as_f64).unwrap_or(0.0) as f32 / 255.0;
                        w.set_rgba(&gdk::RGBA::new(g("r"), g("g"), g("b"), 1.0));
                    }),
                )
            }
            "colorIndex" => {
                let lo = if f.prop.as_ref().is_some_and(|p| p.opt_bool("noColor")) { -1.0 } else { 0.0 };
                let sb = gtk::SpinButton::with_range(lo, 7.0, 1.0);
                sb.connect_value_changed(move |sb| me.edit(&key, Some(json!(sb.value() as i64))));
                let w = sb.clone();
                (sb.upcast(), Box::new(move |v, _| w.set_value(v.and_then(Value::as_f64).unwrap_or(0.0))))
            }
            "color" => {
                let b = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
                b.connect_rgba_notify(move |b| {
                    let c = b.rgba();
                    let to = |x: f32| (x * 255.0).round() as i64;
                    me.edit(&key, Some(json!({"r": to(c.red()), "g": to(c.green()), "b": to(c.blue())})));
                });
                let w = b.clone();
                (
                    b.upcast(),
                    Box::new(move |v, _| {
                        let g = |k: &str| v.and_then(|v| v.get(k)).and_then(Value::as_f64).unwrap_or(0.0) as f32 / 255.0;
                        w.set_rgba(&gdk::RGBA::new(g("r"), g("g"), g("b"), 1.0));
                    }),
                )
            }
            "multiline" | "wideString" => {
                let tv = gtk::TextView::new();
                tv.set_wrap_mode(gtk::WrapMode::WordChar);
                tv.set_monospace(true);
                tv.set_size_request(-1, 80);
                let focus = gtk::EventControllerFocus::new();
                let tv2 = tv.clone();
                focus.connect_leave(move |_| {
                    let b = tv2.buffer();
                    let s = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
                    me.edit(&key, Some(json!(s)));
                });
                tv.add_controller(focus);
                let frame = gtk::Frame::new(None);
                frame.set_child(Some(&tv));
                (
                    frame.upcast(),
                    Box::new(move |v, _| {
                        if !tv.has_focus() {
                            tv.buffer().set_text(v.and_then(Value::as_str).unwrap_or(""));
                        }
                    }),
                )
            }
            kind => {
                // string, json and anything unknown: a text entry
                let json_mode = kind != "string";
                let e = gtk::Entry::new();
                let commit = {
                    let me = me.clone();
                    let key = key.clone();
                    move |e: &gtk::Entry| {
                        let s = e.text().to_string();
                        if json_mode {
                            match serde_json::from_str::<Value>(&s) {
                                Ok(v) => {
                                    e.remove_css_class("error");
                                    me.edit(&key, Some(v));
                                }
                                Err(_) => e.add_css_class("error"),
                            }
                        } else {
                            me.edit(&key, Some(json!(s)));
                        }
                    }
                };
                let c2 = commit.clone();
                e.connect_activate(move |e| c2(e));
                let focus = gtk::EventControllerFocus::new();
                let e2 = e.clone();
                focus.connect_leave(move |_| commit(&e2));
                e.add_controller(focus);
                let w = e.clone();
                (
                    e.upcast(),
                    Box::new(move |v, _| {
                        if w.has_focus() || w.first_child().is_some_and(|c| c.has_focus()) {
                            return;
                        }
                        let s = match v {
                            None => String::new(),
                            Some(Value::String(s)) if !json_mode => s.clone(),
                            Some(v) => v.to_string(),
                        };
                        if w.text() != s {
                            w.set_text(&s);
                        }
                    }),
                )
            }
        }
    }

    fn refresh(&self, evs: &[Event]) {
        let setters = self.setters.borrow();
        for (key, set) in setters.iter() {
            if key == RGB {
                let rgb = |e: &Event| {
                    let c = |k: &str| e.num(k).unwrap_or(0.0);
                    json!({"r": c("r"), "g": c("g"), "b": c("b")})
                };
                let first = evs.first().map(rgb);
                let mixed = evs.iter().skip(1).any(|e| Some(rgb(e)) != first);
                set(first.as_ref(), mixed);
                continue;
            }
            let first = evs.first().and_then(|e| e.obj.get(key));
            let mixed = evs.iter().skip(1).any(|e| e.obj.get(key) != first);
            set(first, mixed);
        }
    }

    fn sync_pending(self: &Rc<Self>) {
        let state = {
            let ap = self.app.borrow();
            ap.pending.as_ref().map(|p| (p.events.len(), p.beat_snap, p.angle_snap, p.shift_ms))
        };
        let sig = format!("{state:?}");
        if *self.pending_sig.borrow() == sig {
            return;
        }
        let had = self.pending_sig.borrow().starts_with("Some");
        *self.pending_sig.borrow_mut() = sig;
        let Some((n, bs, asn, shift)) = state else {
            while let Some(c) = self.pending.first_child() {
                self.pending.remove(&c);
            }
            return;
        };
        if had {
            // only the label needs to change; rebuilding would steal focus
            if let Some(l) = self.pending.first_child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                l.set_text(&format!("Recorded: {n} pending notes"));
            }
            return;
        }
        let up = self.updating.clone();
        up.set(true);
        let l = label(&format!("Recorded: {n} pending notes"));
        l.add_css_class("heading");
        self.pending.append(&l);
        let grid = gtk::Grid::new();
        grid.set_row_spacing(4);
        grid.set_column_spacing(6);
        let send = {
            let me = self.clone();
            move |k: &str, v: f64| {
                if me.updating.get() {
                    return;
                }
                let mut ap = me.app.borrow_mut();
                if let Some(p) = ap.pending.as_mut() {
                    match k {
                        "beatSnap" => p.beat_snap = v,
                        "angleSnap" => p.angle_snap = v,
                        _ => p.shift_ms = v,
                    }
                }
                ap.send(json!({"t": "pendingSet", k: v}));
            }
        };
        let fmt_b: Vec<String> = BEAT_SNAPS.iter().map(|v| if *v == 0 { "none".into() } else { format!("1/{v}") }).collect();
        let fmt_a: Vec<String> = ANGLE_SNAPS.iter().map(|v| if *v == 0 { "none".into() } else { format!("{v} dirs") }).collect();
        for (row, (name, list, fmt, cur, key)) in [
            ("Beat snap", BEAT_SNAPS, &fmt_b, bs, "beatSnap"),
            ("Angle snap", ANGLE_SNAPS, &fmt_a, asn, "angleSnap"),
        ]
        .into_iter()
        .enumerate()
        {
            let strs: Vec<&str> = fmt.iter().map(String::as_str).collect();
            let dd = gtk::DropDown::from_strings(&strs);
            dd.set_selected(list.iter().position(|x| *x as f64 == cur).map(|i| i as u32).unwrap_or(gtk::INVALID_LIST_POSITION));
            let s2 = send.clone();
            dd.connect_selected_notify(move |dd| {
                if let Some(v) = list.get(dd.selected() as usize) {
                    s2(key, *v as f64);
                }
            });
            grid.attach(&label(name), 0, row as i32, 1, 1);
            grid.attach(&dd, 1, row as i32, 1, 1);
        }
        let sb = gtk::SpinButton::with_range(-2000.0, 2000.0, 5.0);
        sb.set_value(shift);
        let s2 = send.clone();
        sb.connect_value_changed(move |sb| s2("shiftMs", sb.value()));
        grid.attach(&label("Shift (ms)"), 0, 2, 1, 1);
        grid.attach(&sb, 1, 2, 1, 1);
        self.pending.append(&grid);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for (text, msg, css) in [
            ("Accept", "accept", Some("suggested-action")),
            ("Discard", "discard", Some("destructive-action")),
            ("Playtest", "playtest", None),
        ] {
            let b = gtk::Button::with_label(text);
            if let Some(c) = css {
                b.add_css_class(c);
            }
            let me = self.clone();
            b.connect_clicked(move |_| {
                let mut ap = me.app.borrow_mut();
                if msg == "playtest" {
                    crate::canvas::playtest(&mut ap);
                } else {
                    ap.send(json!({"t": msg}));
                }
            });
            buttons.append(&b);
        }
        self.pending.append(&buttons);
        self.pending.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        up.set(false);
    }
}

fn default_for(f: &Field) -> Value {
    match f.kind.as_str() {
        "bool" => json!(true),
        "enum" => f
            .prop
            .as_ref()
            .and_then(|p| p.opts.get("default").cloned())
            .or_else(|| f.enum_values.first().map(|s| json!(s)))
            .unwrap_or(json!("")),
        "ease" => json!("linear"),
        "string" | "multiline" | "wideString" => {
            f.prop.as_ref().and_then(|p| p.opts.get("default").cloned()).unwrap_or(json!(""))
        }
        "color" => json!({"r": 0, "g": 0, "b": 0}),
        _ => number_default(f),
    }
}

fn ease_names() -> Vec<String> {
    let shapes = ["Sine", "Quad", "Cubic", "Quart", "Quint", "Expo", "Circ", "SquaredCirc", "Elastic", "Back", "Bounce"];
    let mut v = vec!["linear".to_string()];
    for d in ["in", "out", "inOut", "outIn"] {
        for s in shapes {
            v.push(format!("{d}{s}"));
        }
    }
    v
}

