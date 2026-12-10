//! `koukedrop-quickshare`: KoukeDrop's Quick Share engine. It finds the Android devices nearby and
//! moves files to and from them through rquickshare's library, speaking the same JSON lines on
//! stdin and stdout as the AirDrop engine (`data/programs/koukedrop-engine.py`, whose header lists them),
//! with a `pin` on asks and sends: the code both screens show, as Quick Share has them compared.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rqs_lib::channel::{ChannelAction, ChannelDirection, ChannelMessage, TransferType};
use rqs_lib::{DeviceType, EndpointInfo, OutboundPayload, SendInfo, State, Visibility, RQS};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::broadcast::{self, error::RecvError};

#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Command {
    Browse { on: bool },
    Discoverable { on: bool },
    Send { send: String, peer: String, files: Vec<String> },
    Cancel { send: String },
    Answer { ask: String, accept: bool },
    SimulateAsk,
}

fn emit(event: &Value) {
    // stdout is line-buffered: each event goes out whole as its line ends.
    println!("{event}");
}

/// What kind of device it is, worded as the AirDrop engine's models are, for the window to pick
/// its picture.
fn model(kind: Option<&DeviceType>) -> &'static str {
    match kind {
        Some(DeviceType::Phone) => "Android phone",
        Some(DeviceType::Tablet) => "Android tablet",
        Some(DeviceType::Laptop) => "Laptop",
        _ => "Android",
    }
}

fn action(id: &str, action: ChannelAction) -> ChannelMessage {
    ChannelMessage {
        id: id.to_owned(),
        direction: ChannelDirection::FrontToLib,
        action: Some(action),
        ..Default::default()
    }
}

/// A file's name as given, by the library already cut to its last part, in the folder it went to.
fn received_paths(destination: Option<&str>, files: Option<&[String]>) -> Vec<String> {
    let (Some(folder), Some(files)) = (destination, files) else {
        return Vec::new();
    };
    files.iter().map(|name| Path::new(folder).join(name).to_string_lossy().into_owned()).collect()
}

/// The library's word for a text's kind, "Url" or "Text", which its type is not exported to name.
fn text_kind<T: serde::Serialize>(kind: &T) -> Option<String> {
    serde_json::to_value(kind).ok()?.as_str().map(str::to_owned)
}

/// Turns the library's state changes into the engine's events, once each.
fn follow(mut messages: broadcast::Receiver<ChannelMessage>) {
    tokio::spawn(async move {
        let mut asked = HashSet::new();
        let mut ended = HashSet::new();
        let mut waiting = HashSet::new();
        loop {
            let message = match messages.recv().await {
                Ok(message) => message,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            if message.direction != ChannelDirection::LibToFront || ended.contains(&message.id) {
                continue;
            }
            let id = message.id.clone();
            let meta = message.meta.unwrap_or_default();
            let state = message.state.unwrap_or_default();
            let (done, total) = (meta.ack_bytes, meta.total_bytes);
            match message.rtype {
                Some(TransferType::Inbound) => match state {
                    State::WaitingForUserConsent if asked.insert(id.clone()) => {
                        let source = meta.source.as_ref();
                        emit(&json!({
                            "event": "ask", "ask": id,
                            "sender": source.map(|source| source.name.clone()).unwrap_or_default(),
                            "model": model(source.map(|source| &source.device_type)),
                            "files": meta.files.clone().unwrap_or_default(),
                            "url": null, "text": meta.text_description, "icon": null,
                            "pin": meta.pin_code,
                        }));
                    }
                    State::ReceivingFiles => {
                        emit(&json!({"event": "receiving", "ask": id, "done": done, "total": total}));
                    }
                    State::Finished => {
                        ended.insert(id.clone());
                        let kind = meta.text_type.as_ref().and_then(text_kind);
                        let text = meta.text_payload.clone();
                        emit(&json!({
                            "event": "received", "ask": id,
                            "paths": received_paths(meta.destination.as_deref(), meta.files.as_deref()),
                            "url": if kind.as_deref() == Some("Url") { text.clone() } else { None },
                            "text": if kind.as_deref() == Some("Text") { text } else { None },
                        }));
                    }
                    State::Rejected | State::Cancelled | State::Disconnected => {
                        ended.insert(id.clone());
                        if asked.contains(&id) {
                            emit(&json!({"event": "ask_gone", "ask": id}));
                        }
                    }
                    _ => {}
                },
                Some(TransferType::Outbound) => {
                    let said = match state {
                        State::SendingFiles => "sending",
                        State::Finished => "sent",
                        State::Rejected => "declined",
                        State::Cancelled => "cancelled",
                        State::Disconnected => "failed",
                        // The handshake: the other side is being asked.
                        _ if waiting.insert(id.clone()) => "waiting",
                        _ => continue,
                    };
                    if matches!(said, "sent" | "declined" | "cancelled" | "failed") {
                        ended.insert(id.clone());
                    }
                    emit(&json!({
                        "event": "send", "send": id, "state": said, "done": done, "total": total,
                        "pin": meta.pin_code,
                    }));
                }
                None => {}
            }
        }
    });
}

/// Lists the devices found while browsing, and keeps where each is for sending to it.
fn list_found(mut found: broadcast::Receiver<EndpointInfo>, peers: Arc<Mutex<HashMap<String, (String, String)>>>) {
    tokio::spawn(async move {
        loop {
            let endpoint = match found.recv().await {
                Ok(endpoint) => endpoint,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            if endpoint.present.unwrap_or(false) {
                let (Some(ip), Some(port)) = (&endpoint.ip, &endpoint.port) else {
                    continue;
                };
                let name = endpoint.name.clone().unwrap_or_default();
                peers.lock().unwrap().insert(endpoint.id.clone(), (name.clone(), format!("{ip}:{port}")));
                emit(&json!({"event": "peer", "id": endpoint.id, "name": name, "model": model(endpoint.rtype.as_ref())}));
            } else if peers.lock().unwrap().remove(&endpoint.id).is_some() {
                emit(&json!({"event": "lost", "id": endpoint.id}));
            }
        }
    });
}

fn argument(name: &str) -> Option<String> {
    let mut arguments = std::env::args().skip_while(|argument| argument != name);
    arguments.next()?;
    arguments.next()
}

#[tokio::main]
async fn main() {
    let downloads = argument("--downloads").map(PathBuf::from);
    let mut rqs = RQS::new(Visibility::Invisible, None, downloads);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let sender = match rqs.run().await {
        Ok((sender, _)) => sender,
        Err(err) => {
            emit(&json!({"event": "ready", "radio": "none", "reason": err.to_string()}));
            // Waits for the app to go, as the other engine does, rather than being started again.
            while let Ok(Some(_)) = lines.next_line().await {}
            return;
        }
    };
    emit(&json!({"event": "ready", "radio": "lan"}));
    let messages = rqs.message_sender.clone();
    follow(messages.subscribe());
    let peers = Arc::new(Mutex::new(HashMap::new()));
    let (found, _) = broadcast::channel(32);
    list_found(found.subscribe(), peers.clone());

    while let Ok(Some(line)) = lines.next_line().await {
        let command = match serde_json::from_str::<Command>(&line) {
            Ok(command) => command,
            Err(err) => {
                eprintln!("koukedrop-quickshare: {line}: {err}");
                continue;
            }
        };
        match command {
            Command::Browse { on: true } => {
                if let Err(err) = rqs.discovery(found.clone()) {
                    eprintln!("koukedrop-quickshare: looking for devices: {err}");
                }
            }
            Command::Browse { on: false } => {
                rqs.stop_discovery();
                peers.lock().unwrap().clear();
            }
            Command::Discoverable { on } => rqs.change_visibility(if on { Visibility::Visible } else { Visibility::Invisible }),
            Command::Send { send, peer, files } => {
                let known = peers.lock().unwrap().get(&peer).cloned();
                let Some((name, addr)) = known else {
                    emit(&json!({"event": "send", "send": send, "state": "failed", "done": 0, "total": 0}));
                    continue;
                };
                let info = SendInfo { id: send.clone(), name, addr, ob: OutboundPayload::Files(files) };
                if sender.send(info).await.is_err() {
                    emit(&json!({"event": "send", "send": send, "state": "failed", "done": 0, "total": 0}));
                }
            }
            Command::Cancel { send } => {
                let _ = messages.send(action(&send, ChannelAction::CancelTransfer));
            }
            Command::Answer { ask, accept } => {
                let _ = messages.send(action(&ask, if accept { ChannelAction::AcceptTransfer } else { ChannelAction::RejectTransfer }));
            }
            Command::SimulateAsk => {}
        }
    }
    rqs.stop().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_read_as_the_app_writes_them() {
        let send: Command = serde_json::from_str(r#"{"cmd":"send","send":"s1","peer":"10.0.0.2:4000","files":["/a"]}"#).unwrap();
        assert_eq!(send, Command::Send { send: "s1".into(), peer: "10.0.0.2:4000".into(), files: vec!["/a".into()] });
        let answer: Command = serde_json::from_str(r#"{"cmd":"answer","ask":"x","accept":false}"#).unwrap();
        assert_eq!(answer, Command::Answer { ask: "x".into(), accept: false });
        assert!(serde_json::from_str::<Command>(r#"{"cmd":"nonsense"}"#).is_err());
    }

    #[test]
    fn received_files_are_named_in_their_folder() {
        assert_eq!(received_paths(Some("/home/a/Downloads"), Some(&["x.jpg".into()])), vec!["/home/a/Downloads/x.jpg"]);
        assert!(received_paths(None, Some(&["x.jpg".into()])).is_empty());
    }
}
