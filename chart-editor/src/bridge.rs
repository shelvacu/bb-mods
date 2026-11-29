//! Client for shelly-mod's remoteEditor: newline-delimited JSON over
//! localhost TCP. Reading and decoding happen on a thread, so a huge level
//! snapshot doesn't stall the UI.

use crate::doc::{Event, Schema, Snapshot};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Must equal `PROTO` in shelly-mod/features/remote-editor.lua; bump both
/// when either side's messages change incompatibly.
pub const PROTO: u64 = 2;

pub enum In {
    Connected,
    Disconnected,
    Schema(Schema),
    /// None: no level open in the game's editor
    Level(Option<Snapshot>),
    Delta { set: Vec<Event>, del: Vec<String> },
    Msg(Value),
}

#[derive(Clone)]
pub struct Bridge {
    stream: Arc<Mutex<Option<TcpStream>>>,
}

impl Bridge {
    pub fn start(port: u16) -> (Bridge, async_channel::Receiver<In>) {
        let (tx, rx) = async_channel::unbounded();
        let stream = Arc::new(Mutex::new(None));
        let shared = stream.clone();
        std::thread::Builder::new()
            .name("bridge".into())
            .spawn(move || {
                let addr = SocketAddr::from(([127, 0, 0, 1], port));
                loop {
                    let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
                        std::thread::sleep(Duration::from_millis(700));
                        continue;
                    };
                    let _ = s.set_nodelay(true);
                    let Ok(mut w) = s.try_clone() else { continue };
                    let hello = serde_json::json!({"t": "hello", "proto": PROTO, "app": env!("CARGO_PKG_VERSION")});
                    if w.write_all(format!("{hello}\n").as_bytes()).is_err() {
                        continue;
                    }
                    *shared.lock().unwrap() = Some(w);
                    if tx.send_blocking(In::Connected).is_err() {
                        return;
                    }
                    read_loop(s, &tx);
                    *shared.lock().unwrap() = None;
                    if tx.send_blocking(In::Disconnected).is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            })
            .expect("spawn bridge thread");
        (Bridge { stream }, rx)
    }

    pub fn send(&self, v: &Value) -> bool {
        let mut g = self.stream.lock().unwrap();
        let Some(s) = g.as_mut() else { return false };
        let mut line = serde_json::to_vec(v).unwrap();
        line.push(b'\n');
        if s.write_all(&line).is_err() {
            let _ = s.shutdown(std::net::Shutdown::Both);
            *g = None;
            return false;
        }
        true
    }
}

fn read_loop(s: TcpStream, tx: &async_channel::Sender<In>) {
    let mut r = BufReader::with_capacity(1 << 20, s);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
        let msg = match v.get("t").and_then(Value::as_str) {
            Some("schema") => In::Schema(Schema::from_value(&v)),
            Some("level") => {
                if v.get("events").is_some() {
                    In::Level(Some(Snapshot::from_value(v)))
                } else {
                    In::Level(None)
                }
            }
            Some("delta") => {
                let mut v = v;
                let set = match v.get_mut("set").map(Value::take) {
                    Some(Value::Array(a)) => a.into_iter().filter_map(Event::from_value).collect(),
                    _ => Vec::new(),
                };
                let del = v
                    .get("del")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                In::Delta { set, del }
            }
            _ => In::Msg(v),
        };
        if tx.send_blocking(msg).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn proto_matches_mod() {
        let lua = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../shelly-mod/features/remote-editor.lua")).unwrap();
        let line = lua.lines().find(|l| l.starts_with("local PROTO = ")).unwrap();
        assert_eq!(line["local PROTO = ".len()..].trim().parse::<u64>().unwrap(), super::PROTO);
    }
}
