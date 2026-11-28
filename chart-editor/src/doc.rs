//! The game's copy of the level, mirrored from the bridge, and the edit
//! operations sent back to it.

use serde_json::{Map, Value, json};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Event {
    pub id: String,
    /// Every field the game has, except `_id`.
    pub obj: Map<String, Value>,
}

impl Event {
    pub fn from_value(v: Value) -> Option<Event> {
        let Value::Object(mut obj) = v else { return None };
        let id = obj.remove("_id")?.as_str()?.to_string();
        Some(Event { id, obj })
    }

    pub fn ty(&self) -> &str {
        self.obj.get("type").and_then(Value::as_str).unwrap_or("")
    }

    pub fn num(&self, k: &str) -> Option<f64> {
        self.obj.get(k).and_then(Value::as_f64)
    }

    pub fn flag(&self, k: &str) -> bool {
        self.obj.get(k).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn time(&self) -> f64 {
        self.num("time").unwrap_or(0.0)
    }

    pub fn angle(&self) -> f64 {
        self.num("angle").unwrap_or(0.0)
    }

    pub fn to_value(&self) -> Value {
        let mut m = self.obj.clone();
        m.insert("_id".into(), Value::String(self.id.clone()));
        Value::Object(m)
    }
}

#[derive(Clone, Debug)]
pub struct Prop {
    pub kind: String,
    pub key: String,
    pub tip: String,
    pub opts: Map<String, Value>,
}

impl Prop {
    pub fn opt_f64(&self, k: &str) -> Option<f64> {
        self.opts.get(k).and_then(Value::as_f64)
    }
    pub fn opt_bool(&self, k: &str) -> bool {
        self.opts.get(k).and_then(Value::as_bool).unwrap_or(false)
    }
    pub fn opt_str(&self, k: &str) -> Option<&str> {
        self.opts.get(k).and_then(Value::as_str)
    }
}

#[derive(Clone, Debug, Default)]
pub struct TypeInfo {
    pub name: String,
    pub chart: bool,
    pub tooltip: String,
    pub hide_order: bool,
    pub hide_variant: bool,
    pub props: Vec<Prop>,
}

#[derive(Default)]
pub struct Schema {
    pub types: HashMap<String, TypeInfo>,
    pub enums: HashMap<String, Vec<String>>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

impl Schema {
    pub fn from_value(v: &Value) -> Schema {
        let mut sc = Schema::default();
        if let Some(types) = v.get("types").and_then(Value::as_object) {
            for (name, t) in types {
                let props = t
                    .get("props")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|p| Prop {
                                kind: s(p, "kind"),
                                key: s(p, "key"),
                                tip: s(p, "tip"),
                                opts: p.get("opts").and_then(Value::as_object).cloned().unwrap_or_default(),
                            })
                            .filter(|p| !p.key.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                let b = |k: &str| t.get(k).and_then(Value::as_bool).unwrap_or(false);
                sc.types.insert(
                    name.clone(),
                    TypeInfo {
                        name: s(t, "name"),
                        chart: b("chart"),
                        tooltip: s(t, "tooltip"),
                        hide_order: b("hideOrder"),
                        hide_variant: b("hideVariant"),
                        props,
                    },
                );
            }
        }
        if let Some(enums) = v.get("enums").and_then(Value::as_object) {
            for (k, list) in enums {
                if let Some(a) = list.as_array() {
                    sc.enums
                        .insert(k.clone(), a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
                }
            }
        }
        sc
    }

    pub fn is_chart(&self, ty: &str) -> bool {
        self.types.get(ty).map(|t| t.chart).unwrap_or(false)
    }

    pub fn display_name<'a>(&'a self, ty: &'a str) -> &'a str {
        self.types.get(ty).map(|t| t.name.as_str()).filter(|n| !n.is_empty()).unwrap_or(ty)
    }
}

#[derive(Default)]
pub struct Snapshot {
    pub path: String,
    pub dir: Option<String>,
    pub variant: Option<String>,
    pub variants: Vec<String>,
    pub song_path: Option<String>,
    pub unsaved: bool,
    pub events: Vec<Event>,
}

impl Snapshot {
    pub fn from_value(mut v: Value) -> Snapshot {
        let events = match v.get_mut("events").map(Value::take) {
            Some(Value::Array(a)) => a.into_iter().filter_map(Event::from_value).collect(),
            _ => Vec::new(),
        };
        let opt = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        Snapshot {
            path: s(&v, "path"),
            dir: opt("dir"),
            variant: opt("variant"),
            variants: v
                .get("variants")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default(),
            song_path: v.get("song").and_then(|s| s.get("path")).and_then(Value::as_str).map(String::from),
            unsaved: v.get("unsaved").and_then(Value::as_bool).unwrap_or(false),
            events,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Op {
    Set { id: String, set: Map<String, Value>, unset: Vec<String> },
    Add(Event),
    Del(String),
}

impl Op {
    pub fn to_json(&self) -> Value {
        match self {
            Op::Set { id, set, unset } => json!({"op": "set", "id": id, "set": set, "unset": unset}),
            Op::Add(e) => json!({"op": "add", "event": e.to_value()}),
            Op::Del(id) => json!({"op": "del", "id": id}),
        }
    }
}

#[derive(Default)]
pub struct Doc {
    pub loaded: bool,
    pub snap: Snapshot,
    pub events: Vec<Event>,
    index: HashMap<String, usize>,
    /// Bumped on every change, so derived data knows to rebuild.
    pub version: u64,
}

impl Doc {
    pub fn load(&mut self, mut snap: Snapshot) {
        self.events = std::mem::take(&mut snap.events);
        self.snap = snap;
        self.loaded = true;
        self.reindex();
        self.version += 1;
    }

    pub fn clear(&mut self) {
        *self = Doc { version: self.version + 1, ..Default::default() };
    }

    fn reindex(&mut self) {
        self.index = self.events.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect();
    }

    pub fn get(&self, id: &str) -> Option<&Event> {
        self.index.get(id).map(|&i| &self.events[i])
    }

    pub fn upsert(&mut self, e: Event) {
        match self.index.get(&e.id) {
            Some(&i) => self.events[i] = e,
            None => {
                self.index.insert(e.id.clone(), self.events.len());
                self.events.push(e);
            }
        }
        self.version += 1;
    }

    pub fn remove(&mut self, id: &str) {
        if let Some(i) = self.index.remove(id) {
            self.events.swap_remove(i);
            if i < self.events.len() {
                self.index.insert(self.events[i].id.clone(), i);
            }
            self.version += 1;
        }
    }

    /// Optimistic local copy of an edit; the game's delta replaces it.
    pub fn apply(&mut self, ops: &[Op]) {
        for op in ops {
            match op {
                Op::Set { id, set, unset } => {
                    if let Some(&i) = self.index.get(id) {
                        let e = &mut self.events[i];
                        for (k, v) in set {
                            e.obj.insert(k.clone(), v.clone());
                        }
                        for k in unset {
                            e.obj.remove(k);
                        }
                    }
                }
                Op::Add(e) => self.upsert(e.clone()),
                Op::Del(id) => self.remove(id),
            }
        }
        self.version += 1;
    }
}
