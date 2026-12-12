//! Non-blocking UNIX socket listener for `$XDG_RUNTIME_DIR/nekoland-agent-<display>.sock`.

use std::{
    ffi::OsStr,
    io::{Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
};

use common::agent::{
    AgentRequest, AgentResponse, ErrorCode, ReplyFrame, RequestFrame, AGENT_SOCKET_ENV, AGENT_SOCKET_PREFIX,
};
use smithay::reexports::calloop::{generic::Generic, Interest, LoopHandle, Mode, PostAction};

use super::auth::{self, AuthDecision};
use super::capture::CompletedCapture;
use super::{
    atspi,
    policy::{Connection, Ticket},
};
use crate::{ipc, Nekoland};
use std::time::Instant;

const MAX_AGENT_MESSAGE: usize = 64 << 10;
const PRIVATE_SOCKET_MODE: u32 = 0o600;

fn socket_path(display: &OsStr) -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    Some(runtime.join(format!("{AGENT_SOCKET_PREFIX}{}.sock", display.to_string_lossy())))
}

/// Starts listening on the background-agent socket and attaches auth/capture channels.
pub fn listen(
    handle: &LoopHandle<'static, Nekoland>,
    display: &OsStr,
    state: &mut Nekoland,
) -> std::io::Result<()> {
    let path = socket_path(display).ok_or(std::io::ErrorKind::NotFound)?;
    // Old clients can only stop. They cannot acquire grants or inspect windows.
    let old = bind(&path)?;
    let legacy_handle = handle.clone();
    handle
        .insert_source(Generic::new(old, Interest::READ, Mode::Level), move |_, l, _| {
            while let Ok((s, _)) = l.accept() {
                legacy(&legacy_handle, s)?;
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let path = path.with_extension("v2.sock");
    let listener = bind(&path)?;
    std::env::set_var(AGENT_SOCKET_ENV, &path);
    let (tx, rx) = smithay::reexports::calloop::channel::channel();
    state.agent.jobs = Some(atspi::start(tx)?);
    handle
        .insert_source(rx, |event, _, data| {
            if let smithay::reexports::calloop::channel::Event::Msg(msg) = event {
                data.worker_event(msg);
            }
        })
        .map_err(|e| std::io::Error::other(e.to_string()))?;

    let (auth_tx, auth_rx) = smithay::reexports::calloop::channel::channel::<AuthDecision>();
    state.agent.auth_tx = Some(auth_tx);
    handle
        .insert_source(auth_rx, |event, _, data| {
            if let smithay::reexports::calloop::channel::Event::Msg(decision) = event {
                data.decided(decision);
            }
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;

    let (cap_tx, cap_rx) = smithay::reexports::calloop::channel::channel::<CompletedCapture>();
    state.agent.capture_tx = Some(cap_tx);

    handle
        .insert_source(cap_rx, move |event, _, data| {
            if let smithay::reexports::calloop::channel::Event::Msg(done) = event {
                if data.live(done.ticket) && data.current_window(done.ticket.session).is_ok() {
                    data.reply_bytes(done.ticket, done.reply);
                } else {
                    data.respond(done.ticket, Err(ErrorCode::Revoked));
                }
            }
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;

    let clients = handle.clone();
    handle
        .insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            move |_, listener, state| {
                while let Ok((stream, _)) = listener.accept() {
                    if let Err(err) = read_client(&clients, stream, state) {
                        tracing::warn!("agent client: {err}");
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    Ok(())
}

fn bind(path: &std::path::Path) -> std::io::Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(PRIVATE_SOCKET_MODE))?;
    l.set_nonblocking(true)?;
    Ok(l)
}

fn legacy(handle: &LoopHandle<'static, Nekoland>, stream: UnixStream) -> std::io::Result<()> {
    stream.set_nonblocking(true)?;
    let h = handle.clone();
    let mut line = Vec::new();
    handle
        .insert_source(
            Generic::new(stream, Interest::READ, Mode::Level),
            move |_, s, data| {
                let mut buf = [0; 1024];
                let Ok(n) = (&**s).read(&mut buf) else {
                    return Ok(PostAction::Remove);
                };
                line.extend_from_slice(&buf[..n]);
                if n > 0 && line.len() < 1024 && !line.contains(&b'\n') {
                    return Ok(PostAction::Continue);
                }
                let response = if matches!(
                    serde_json::from_slice::<AgentRequest>(&line),
                    Ok(AgentRequest::Stop)
                ) {
                    data.stop_agent();
                    AgentResponse::ack(None)
                } else {
                    AgentResponse::err(ErrorCode::Unsupported, "upgrade to v2")
                };
                let mut bytes = serde_json::to_vec(&response)?;
                bytes.push(b'\n');
                let _ = ipc::write_reply(&h, s.try_clone()?, bytes, "agent legacy");
                Ok(PostAction::Remove)
            },
        )
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(())
}

fn read_client(
    handle: &LoopHandle<'static, Nekoland>,
    stream: UnixStream,
    state: &mut Nekoland,
) -> std::io::Result<()> {
    if state.agent.clients.len() >= 64 {
        return Ok(());
    }
    stream.set_nonblocking(true)?;
    let peer = auth::identify_peer(&stream);
    if peer.pid <= 0 {
        return Ok(());
    }
    state.agent.next_session += 1;
    let id = state.agent.next_session;
    let mut line = Vec::new();
    let connection = Connection {
        peer,
        seq: 0,
        stream: stream.try_clone()?,
        busy: false,
        since: Instant::now(),
        grant: None,
        permit: Default::default(),
        prompting: false,
        submitting: None,
        target: None,
    };
    handle
        .insert_source(
            Generic::new(stream, Interest::READ, Mode::Level),
            move |_, s, data| {
                let mut buf = [0; 4096];
                let n = match (&**s).read(&mut buf) {
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(PostAction::Continue),
                    Ok(n) => n,
                    _ => 0,
                };
                let Some(c) = data.agent.clients.get_mut(&id) else {
                    return Ok(PostAction::Remove);
                };
                if n == 0 || c.busy || line.len() + n > MAX_AGENT_MESSAGE {
                    data.agent.clients.remove(&id);
                    return Ok(PostAction::Remove);
                }
                line.extend_from_slice(&buf[..n]);
                if !line.contains(&b'\n') {
                    return Ok(PostAction::Continue);
                }
                let Ok(frame) = serde_json::from_slice::<RequestFrame>(&line) else {
                    data.agent.clients.remove(&id);
                    return Ok(PostAction::Remove);
                };
                line.clear();
                if frame.request_id != c.seq + 1 {
                    data.agent.clients.remove(&id);
                    return Ok(PostAction::Remove);
                }
                c.submitting = None;
                c.target = None;
                c.seq = frame.request_id;
                c.busy = true;
                c.since = Instant::now();
                let ticket = Ticket {
                    session: id,
                    seq: c.seq,
                };
                if ticket.seq == 1 && !matches!(frame.request, AgentRequest::Hello { version: 2 }) {
                    data.agent.clients.remove(&id);
                    return Ok(PostAction::Remove);
                }
                match data.dispatch(ticket, frame.request) {
                    Ok(None) => {}
                    Ok(Some(r)) => data.reply(ticket, r),
                    Err(e) => data.respond(ticket, Err(e)),
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    state.agent.clients.insert(id, connection);
    Ok(())
}

pub(super) fn encode_response_line(t: Ticket, response: AgentResponse) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&ReplyFrame {
        request_id: t.seq,
        response,
    })
    .unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

impl Nekoland {
    pub(super) fn live(&self, t: Ticket) -> bool {
        self.agent
            .clients
            .get(&t.session)
            .is_some_and(|c| c.busy && c.seq == t.seq)
    }

    pub(super) fn respond(&mut self, t: Ticket, result: Result<AgentResponse, ErrorCode>) {
        self.reply(
            t,
            result.unwrap_or_else(|e| AgentResponse::err(e, format!("{e:?}"))),
        );
    }

    pub(super) fn reply(&mut self, t: Ticket, response: AgentResponse) {
        self.reply_bytes(t, encode_response_line(t, response));
    }

    fn reply_bytes(&mut self, t: Ticket, bytes: Vec<u8>) {
        if !self.live(t) {
            return;
        }
        let c = &self.agent.clients[&t.session];
        let Ok(stream) = c.stream.try_clone() else {
            self.agent.clients.remove(&t.session);
            return;
        };
        let mut offset = 0;
        let result = self.loop_handle.insert_source(
            Generic::new(stream, Interest::WRITE, Mode::Level),
            move |_, s, data| {
                if !data.live(t) {
                    return Ok(PostAction::Remove);
                }
                let c = &data.agent.clients[&t.session];
                if c.grant.is_some() && !data.agent.paused && data.current_window(t.session).is_err() {
                    data.agent.clients.remove(&t.session);
                    return Ok(PostAction::Remove);
                }
                match (&**s).write(&bytes[offset..]) {
                    Ok(n) if n > 0 => {
                        offset += n;
                        if offset < bytes.len() {
                            return Ok(PostAction::Continue);
                        }
                        if let Some(client) = data.agent.clients.get_mut(&t.session) {
                            client.busy = false;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(PostAction::Continue),
                    _ => {
                        data.agent.clients.remove(&t.session);
                    }
                }
                Ok(PostAction::Remove)
            },
        );
        if result.is_err() {
            self.agent.clients.remove(&t.session);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
    use std::time::Duration;

    // A real connection and event loop, no desktop programs or display backend.
    #[test]
    #[ignore = "run with a private XDG_RUNTIME_DIR"]
    fn isolated_agent_socket() {
        let mut events = EventLoop::try_new().unwrap();
        let mut state = Nekoland::new(&mut events, Display::new().unwrap());
        let (server, mut client) = UnixStream::pair().unwrap();
        read_client(&events.handle(), server, &mut state).unwrap();
        client.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let mut send = |seq, request| {
            let mut line = serde_json::to_vec(&RequestFrame {
                request_id: seq,
                request,
            })
            .unwrap();
            line.push(b'\n');
            client.write_all(&line).unwrap();
            for _ in 0..5 {
                events.dispatch(Duration::from_millis(10), &mut state).unwrap();
                if state.agent.clients.values().all(|c| !c.busy && c.seq == seq) {
                    break;
                }
            }
            let mut buf = [0; 4096];
            let n = client.read(&mut buf).unwrap();
            let frame: ReplyFrame = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(frame.request_id, seq);
            frame.response
        };
        assert!(send(1, AgentRequest::Hello { version: 2 }).ok);
        assert_eq!(
            send(
                2,
                AgentRequest::Inspect {
                    window_id: "not-granted".into(),
                    max_depth: 5
                }
            )
            .code,
            Some(ErrorCode::Denied)
        );
        assert!(send(3, AgentRequest::Pause).ok);
        assert_eq!(send(4, AgentRequest::ListWindows).code, Some(ErrorCode::Paused));
        assert!(send(5, AgentRequest::Resume).ok);
        assert!(send(6, AgentRequest::Stop).ok);
        assert_eq!(send(7, AgentRequest::Resume).code, Some(ErrorCode::Revoked));
        assert_eq!(
            send(8, AgentRequest::ListWindows).code,
            Some(ErrorCode::WindowNotFound)
        );
        state.stop_agent();
        assert!(state.agent.clients.is_empty());
    }
}
