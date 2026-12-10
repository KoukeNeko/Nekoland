//! KoukeDrop's engines, each a program of its own that speaks JSON lines: the AirDrop one
//! (`data/programs/koukedrop-engine.py`, whose header lists the lines) and the Quick Share one
//! (`koukedrop-quickshare`). Their events come to the main loop; commands go to their stdin.

use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
};

use serde::Deserialize;
use serde_json::{json, Value};

/// Where an engine is installed, unless the environment names another, as a test does.
const AIRDROP_ENGINE: &str = "/usr/local/libexec/nekoland-koukedrop-engine";
const QUICKSHARE_ENGINE: &str = "/usr/local/bin/nekoland-koukedrop-quickshare";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    AirDrop,
    QuickShare,
}

impl Protocol {
    pub fn key(self) -> &'static str {
        match self {
            Protocol::AirDrop => "airdrop",
            Protocol::QuickShare => "quickshare",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendState {
    Waiting,
    Sending,
    Sent,
    Declined,
    Failed,
    Cancelled,
}

impl SendState {
    pub fn is_over(self) -> bool {
        !matches!(self, SendState::Waiting | SendState::Sending)
    }
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Ready {
        radio: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Peer {
        id: String,
        name: String,
        #[serde(default)]
        model: Option<String>,
    },
    Lost {
        id: String,
    },
    Ask {
        ask: String,
        sender: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        files: Vec<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        icon: Option<String>,
        #[serde(default)]
        pin: Option<String>,
    },
    AskGone {
        ask: String,
    },
    Receiving {
        ask: String,
        done: u64,
        #[serde(default)]
        total: Option<u64>,
    },
    Received {
        ask: String,
        #[serde(default)]
        paths: Vec<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        text: Option<String>,
    },
    Send {
        send: String,
        state: SendState,
        #[serde(default)]
        done: u64,
        #[serde(default)]
        total: u64,
        #[serde(default)]
        pin: Option<String>,
    },
}

/// A line an engine wrote, or None for one that is not an event, logged.
pub fn read_event(line: &str) -> Option<Event> {
    match serde_json::from_str(line) {
        Ok(event) => Some(event),
        Err(err) => {
            eprintln!("nekoland-koukedrop: {line}: {err}");
            None
        }
    }
}

/// What kind of device a model names: the AirDrop engine passes Apple's model ids ("iPhone16,1",
/// "iPad14,1", "Mac15,12"), the Quick Share one its own words ("Android phone").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Phone,
    Tablet,
    Computer,
}

pub fn kind(model: Option<&str>) -> Kind {
    let model = model.unwrap_or_default().to_ascii_lowercase();
    if model.starts_with("ipad") || model.contains("tablet") {
        Kind::Tablet
    } else if model.starts_with("mac")
        || model.starts_with("imac")
        || model.contains("laptop")
        || model.contains("nekoland")
        // What owly answers as, on another Linux computer.
        || model == "linux"
    {
        Kind::Computer
    } else {
        // iPhones, Android phones, and what does not say, mostly phones.
        Kind::Phone
    }
}

/// What a tile says under a device's name before anything is sent: what it is, where the model
/// says; nothing where it does not.
pub fn platform(model: Option<&str>) -> &'static str {
    let model = model.unwrap_or_default().to_ascii_lowercase();
    if model.starts_with("iphone") {
        "iPhone"
    } else if model.starts_with("ipad") {
        "iPad"
    } else if model.starts_with("mac") || model.starts_with("imac") {
        "Mac"
    } else if model.contains("android") {
        "Android"
    } else if model.contains("nekoland") {
        "Nekoland"
    } else if model == "linux" {
        "Linux"
    } else {
        ""
    }
}

/// One engine running: its process and its stdin.
pub struct Engine {
    pub protocol: Protocol,
    child: Child,
    stdin: RefCell<ChildStdin>,
}

/// How the engines are started.
pub struct Start<'a> {
    pub name: &'a str,
    pub downloads: &'a str,
    pub simulate: bool,
}

impl Engine {
    /// Starts the engine for `protocol`, its events sent on as they come, with it. None, said
    /// on stderr, when it is not installed.
    pub fn start(protocol: Protocol, start: &Start, events: async_channel::Sender<(Protocol, Event)>) -> Option<Engine> {
        let mut command = match protocol {
            Protocol::AirDrop => {
                let program = std::env::var("KOUKEDROP_ENGINE").unwrap_or_else(|_| AIRDROP_ENGINE.into());
                let mut command = Command::new(program);
                command.args(["--name", start.name, "--downloads", start.downloads]);
                if start.simulate {
                    command.arg("--simulate");
                }
                command
            }
            Protocol::QuickShare => {
                let program = std::env::var("KOUKEDROP_QUICKSHARE").unwrap_or_else(|_| QUICKSHARE_ENGINE.into());
                let mut command = Command::new(program);
                command.args(["--downloads", start.downloads]);
                command
            }
        };
        let mut child = match command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn() {
            Ok(child) => child,
            Err(err) => {
                eprintln!("nekoland-koukedrop: starting the {} engine: {err}", protocol.key());
                return None;
            }
        };
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(event) = read_event(&line) {
                    if events.send_blocking((protocol, event)).is_err() {
                        return;
                    }
                }
            }
        });
        Some(Engine {
            protocol,
            child,
            stdin: RefCell::new(stdin),
        })
    }

    pub fn tell(&self, command: &Value) {
        let mut stdin = self.stdin.borrow_mut();
        if let Err(err) = writeln!(stdin, "{command}").and_then(|()| stdin.flush()) {
            eprintln!("nekoland-koukedrop: telling the {} engine: {err}", self.protocol.key());
        }
    }

    pub fn browse(&self, on: bool) {
        self.tell(&json!({"cmd": "browse", "on": on}));
    }

    pub fn set_discoverable(&self, on: bool) {
        self.tell(&json!({"cmd": "discoverable", "on": on}));
    }

    pub fn send(&self, send: &str, peer: &str, files: &[String]) {
        self.tell(&json!({"cmd": "send", "send": send, "peer": peer, "files": files}));
    }

    pub fn cancel(&self, send: &str) {
        self.tell(&json!({"cmd": "cancel", "send": send}));
    }

    pub fn answer(&self, ask: &str, accept: bool) {
        self.tell(&json!({"cmd": "answer", "ask": ask, "accept": accept}));
    }

    pub fn simulate_ask(&self) {
        self.tell(&json!({"cmd": "simulate_ask"}));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Its stdin closes with it, which ends it; this only reaps it.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_read_as_the_engines_write_them() {
        assert_eq!(
            read_event(r#"{"event": "ready", "radio": "simulated"}"#),
            Some(Event::Ready { radio: "simulated".into(), reason: None })
        );
        assert_eq!(
            read_event(r#"{"event": "peer", "id": "a1", "name": "Mika 的 iPhone", "model": null}"#),
            Some(Event::Peer { id: "a1".into(), name: "Mika 的 iPhone".into(), model: None })
        );
        // The AirDrop engine says nothing of the total while receiving, the Quick Share one does.
        assert_eq!(
            read_event(r#"{"event": "receiving", "ask": "x", "done": 10, "total": null}"#),
            Some(Event::Receiving { ask: "x".into(), done: 10, total: None })
        );
        assert_eq!(
            read_event(r#"{"event": "send", "send": "s1", "state": "declined", "done": 0, "total": 4}"#),
            Some(Event::Send { send: "s1".into(), state: SendState::Declined, done: 0, total: 4, pin: None })
        );
        let ask = read_event(
            r#"{"event": "ask", "ask": "q", "sender": "Aki", "model": "Android phone", "files": ["a.png"], "url": null, "text": null, "icon": null, "pin": "4827"}"#,
        );
        assert!(matches!(ask, Some(Event::Ask { pin: Some(pin), .. }) if pin == "4827"));
        assert_eq!(read_event("not json"), None);
        assert_eq!(read_event(r#"{"event": "unknown"}"#), None);
    }

    #[test]
    fn models_tell_the_kind_of_device() {
        assert_eq!(kind(Some("iPhone16,1")), Kind::Phone);
        assert_eq!(kind(Some("iPad14,1")), Kind::Tablet);
        assert_eq!(kind(Some("Mac15,12")), Kind::Computer);
        assert_eq!(kind(Some("Android phone")), Kind::Phone);
        assert_eq!(kind(Some("Android tablet")), Kind::Tablet);
        assert_eq!(kind(Some("Laptop")), Kind::Computer);
        assert_eq!(kind(None), Kind::Phone);
        assert_eq!(platform(Some("iPhone16,1")), "iPhone");
        assert_eq!(platform(Some("Mac15,12")), "Mac");
        assert_eq!((kind(Some("iMac24,1")), platform(Some("iMac24,1"))), (Kind::Computer, "Mac"));
        assert_eq!(platform(Some("Android phone")), "Android");
        assert_eq!(platform(Some("Laptop")), "");
        assert_eq!((kind(Some("Linux")), platform(Some("Linux"))), (Kind::Computer, "Linux"));
        assert!(SendState::Sent.is_over() && !SendState::Sending.is_over());
    }
}
