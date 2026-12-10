//! Non-blocking UNIX socket listener for `$XDG_RUNTIME_DIR/nekoland-agent-<display>.sock`.

use std::{
    ffi::OsStr,
    io::Read,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
};

use common::agent::{
    AgentRequest, AgentResponse, ErrorCode, AGENT_SOCKET_ENV, AGENT_SOCKET_PREFIX, AGENT_SOCKET_SUFFIX,
};
use smithay::reexports::calloop::{generic::Generic, Interest, LoopHandle, Mode, PostAction};

use super::auth::{self, AuthDecision};
use super::capture::CompletedCapture;
use crate::{ipc, Nekoland};

const MAX_AGENT_MESSAGE: usize = 64 << 10;
const PRIVATE_SOCKET_MODE: u32 = 0o600;

fn socket_path(display: &OsStr) -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    Some(runtime.join(format!(
        "{AGENT_SOCKET_PREFIX}{}{AGENT_SOCKET_SUFFIX}",
        display.to_string_lossy()
    )))
}

/// Starts listening on the background-agent socket and attaches auth/capture channels.
pub fn listen(handle: &LoopHandle<'static, Nekoland>, display: &OsStr, state: &mut Nekoland) -> std::io::Result<()> {
    let path = socket_path(display).ok_or(std::io::ErrorKind::NotFound)?;
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(PRIVATE_SOCKET_MODE))?;
    listener.set_nonblocking(true)?;
    std::env::set_var(AGENT_SOCKET_ENV, &path);

    let (auth_tx, auth_rx) = smithay::reexports::calloop::channel::channel::<AuthDecision>();
    state.agent.auth_tx = Some(auth_tx);
    handle
        .insert_source(auth_rx, |event, _, data| {
            if let smithay::reexports::calloop::channel::Event::Msg(decision) = event {
                data.handle_agent_auth_decision(&decision);
            }
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;

    let (cap_tx, cap_rx) = smithay::reexports::calloop::channel::channel::<CompletedCapture>();
    state.agent.capture_tx = Some(cap_tx);
    let cap_handle = handle.clone();
    handle
        .insert_source(cap_rx, move |event, _, _| {
            if let smithay::reexports::calloop::channel::Event::Msg(done) = event {
                if let Err(err) = ipc::write_reply(&cap_handle, done.stream, done.reply, "agent-screenshot") {
                    tracing::warn!("agent screenshot reply: {err}");
                }
            }
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;

    let clients = handle.clone();
    handle
        .insert_source(Generic::new(listener, Interest::READ, Mode::Level), move |_, listener, _| {
            while let Ok((stream, _)) = listener.accept() {
                if let Err(err) = read_client(&clients, stream) {
                    tracing::warn!("agent client: {err}");
                }
            }
            Ok(PostAction::Continue)
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    Ok(())
}

fn read_client(handle: &LoopHandle<'static, Nekoland>, stream: UnixStream) -> std::io::Result<()> {
    stream.set_nonblocking(true)?;
    let peer = auth::identify_peer(&stream);
    let mut message = Vec::new();
    let reply_handle = handle.clone();
    handle
        .insert_source(Generic::new(stream, Interest::READ, Mode::Level), move |_, stream, data| {
            let mut chunk = [0u8; 4096];
            loop {
                match (&**stream).read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) if message.len() + read <= MAX_AGENT_MESSAGE => {
                        message.extend_from_slice(&chunk[..read]);
                        if message.contains(&b'\n') {
                            break;
                        }
                    }
                    Ok(_) => {
                        reply_error(&reply_handle, stream, ErrorCode::InvalidRequest, "request too large");
                        return Ok(PostAction::Remove);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return Ok(PostAction::Continue),
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return Ok(PostAction::Remove),
                }
            }
            let text = String::from_utf8_lossy(&message);
            let trimmed = text.lines().next().unwrap_or("").trim();
            if trimmed.is_empty() {
                return Ok(PostAction::Remove);
            }
            let Ok(reply_stream) = stream.try_clone() else {
                return Ok(PostAction::Remove);
            };
            match serde_json::from_str::<AgentRequest>(trimmed) {
                Ok(request) => data.handle_agent_request(peer.clone(), request, reply_stream),
                Err(err) => reply_error(
                    &reply_handle,
                    &reply_stream,
                    ErrorCode::InvalidRequest,
                    &format!("invalid JSON request: {err}"),
                ),
            }
            Ok(PostAction::Remove)
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    Ok(())
}

pub(super) fn encode_response_line(response: &AgentResponse) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(response).unwrap_or_else(|err| {
        let fallback = AgentResponse::err(ErrorCode::Internal, format!("serialize failed: {err}"));
        serde_json::to_vec(&fallback).unwrap_or_default()
    });
    bytes.push(b'\n');
    bytes
}

fn reply_error(handle: &LoopHandle<'static, Nekoland>, stream: &UnixStream, code: ErrorCode, msg: &str) {
    let bytes = encode_response_line(&AgentResponse::err(code, msg));
    if let Ok(cloned) = stream.try_clone() {
        let _ = ipc::write_reply(handle, cloned, bytes, "agent-error");
    }
}

impl Nekoland {
    /// Serializes `response` as one JSON line and schedules an asynchronous non-blocking reply.
    pub(crate) fn reply_agent_json(&self, stream: UnixStream, response: &AgentResponse, label: &str) {
        let bytes = encode_response_line(response);
        if let Err(err) = ipc::write_reply(&self.loop_handle, stream, bytes, label) {
            tracing::warn!("agent reply ({label}): {err}");
        }
    }
}
