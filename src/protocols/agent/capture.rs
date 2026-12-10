//! Offscreen per-window screenshot capture and off-thread PNG encoding for background agents.

use std::{os::unix::net::UnixStream, time::Duration};

use base64::{engine::general_purpose::STANDARD, Engine};
use common::agent::{AgentPayload, AgentResponse, ErrorCode, ScreenshotResult};
use smithay::{
    backend::renderer::{
        element::{
            surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
            AsRenderElements, Kind,
        },
        gles::GlesRenderer,
    },
    desktop::Window,
    reexports::calloop::channel::Sender,
    utils::{IsAlive, Logical, Point, Scale},
};

use crate::{screencopy, Nekoland};

pub(crate) struct PendingCapture {
    pub window_id: String,
    pub window: Window,
    pub include_popups: bool,
    pub stream: UnixStream,
}

pub(crate) struct CompletedCapture {
    pub stream: UnixStream,
    pub reply: Vec<u8>,
}

fn spawn_png_encoder(
    tx: Sender<CompletedCapture>,
    stream: UnixStream,
    window_id: String,
    logical_size: (i32, i32),
    pixel_size: (i32, i32),
    scale: f64,
    argb: Vec<u8>,
) {
    let err_tx = tx.clone();
    let err_stream = stream.try_clone();
    let spawned = std::thread::Builder::new().name("nekoland-agent-png".into()).spawn(move || {
        let response = encode_argb_png(window_id, logical_size, pixel_size, scale, argb);
        let _ = tx.send(CompletedCapture {
            stream,
            reply: super::socket::encode_response_line(&response),
        });
    });
    if let Err(err) = spawned {
        tracing::warn!("agent png thread: {err}");
        if let Ok(reply_stream) = err_stream {
            let reply = super::socket::encode_response_line(&AgentResponse::err(
                ErrorCode::Internal,
                format!("png encoder thread failed: {err}"),
            ));
            let _ = err_tx.send(CompletedCapture {
                stream: reply_stream,
                reply,
            });
        }
    }
}

fn encode_argb_png(
    window_id: String,
    (width, height): (i32, i32),
    (pixel_width, pixel_height): (i32, i32),
    scale: f64,
    argb: Vec<u8>,
) -> AgentResponse {
    let surface = match cairo::ImageSurface::create_for_data(
        argb,
        cairo::Format::ARgb32,
        pixel_width,
        pixel_height,
        pixel_width * screencopy::BYTES_PER_PIXEL,
    ) {
        Ok(surface) => surface,
        Err(err) => return AgentResponse::err(ErrorCode::CaptureFailed, format!("image surface: {err}")),
    };
    let mut png = Vec::new();
    if let Err(err) = surface.write_to_png(&mut png) {
        return AgentResponse::err(ErrorCode::CaptureFailed, format!("png encode: {err}"));
    }
    AgentResponse::ok(AgentPayload::Screenshot(ScreenshotResult {
        window_id,
        width,
        height,
        pixel_width,
        pixel_height,
        scale,
        png_base64: STANDARD.encode(png),
    }))
}

impl Nekoland {
    /// Queues a per-window offscreen screenshot and pings the renderer to draw on the next pass.
    pub(crate) fn queue_agent_capture(&mut self, window_id: String, window: Window, include_popups: bool, stream: UnixStream) {
        self.agent.mark_window_active(&window);
        self.agent.pending_captures.push(PendingCapture {
            window_id,
            window,
            include_popups,
            stream,
        });
        if let Some(redraw) = &self.redraw {
            redraw.ping();
        }
    }

    /// Captures all queued background-agent window screenshots during the backend render step.
    pub fn capture_agent_windows(&mut self, renderer: &mut GlesRenderer) {
        if self.agent.pending_captures.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.agent.pending_captures);
        if self.is_locked() {
            for item in pending {
                self.reply_agent_json(
                    item.stream,
                    &AgentResponse::err(ErrorCode::Locked, "session is locked"),
                    "agent-capture-locked",
                );
            }
            return;
        }
        let scale = self.display_scale();
        let output = self.space.outputs().next().cloned();
        let now = self.start_time.elapsed();
        let capture_tx = self.agent.capture_tx.clone();

        for item in pending {
            self.capture_one_agent_window(renderer, capture_tx.as_ref(), scale, output.as_ref(), now, item);
        }
    }

    fn capture_one_agent_window(
        &self,
        renderer: &mut GlesRenderer,
        capture_tx: Option<&Sender<CompletedCapture>>,
        scale: f64,
        output: Option<&smithay::output::Output>,
        now: Duration,
        item: PendingCapture,
    ) {
        if !item.window.alive() {
            self.reply_agent_json(
                item.stream,
                &AgentResponse::err(ErrorCode::WindowNotFound, "window closed before capture"),
                "agent-capture-gone",
            );
            return;
        }
        let geom = item.window.geometry();
        let pixel_size = geom.size.to_physical_precise_round(scale);
        if pixel_size.w <= 0 || pixel_size.h <= 0 {
            self.reply_agent_json(
                item.stream,
                &AgentResponse::err(ErrorCode::CaptureFailed, "window has zero size"),
                "agent-capture-empty",
            );
            return;
        }
        let at = Point::<i32, Logical>::from((-geom.loc.x, -geom.loc.y)).to_physical_precise_round(scale);
        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            match item.window.toplevel().filter(|_| !item.include_popups) {
                Some(toplevel) => render_elements_from_surface_tree(
                    renderer,
                    toplevel.wl_surface(),
                    at,
                    scale,
                    1.0,
                    Kind::Unspecified,
                ),
                None => AsRenderElements::<GlesRenderer>::render_elements::<
                    WaylandSurfaceRenderElement<GlesRenderer>,
                >(&item.window, renderer, at, Scale::from(scale), 1.0),
            };
        if let Some(output) = output {
            item.window
                .send_frame(output, now, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
        let argb = match screencopy::capture_offscreen_argb(renderer, pixel_size, scale, &elements, [0.0; 4]) {
            Ok(argb) => argb,
            Err(err) => {
                self.reply_agent_json(
                    item.stream,
                    &AgentResponse::err(ErrorCode::CaptureFailed, format!("capture failed: {err}")),
                    "agent-capture-err",
                );
                return;
            }
        };
        let Some(tx) = capture_tx else {
            self.reply_agent_json(
                item.stream,
                &AgentResponse::err(ErrorCode::Internal, "agent capture channel unavailable"),
                "agent-capture-tx",
            );
            return;
        };
        spawn_png_encoder(
            tx.clone(),
            item.stream,
            item.window_id,
            (geom.size.w, geom.size.h),
            (pixel_size.w, pixel_size.h),
            scale,
            argb,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_argb_buffer_into_valid_png_base64() {
        let argb = vec![255u8; 4 * 4 * 4];
        let resp = encode_argb_png("win-1".into(), (4, 4), (4, 4), 1.0, argb);
        assert!(resp.ok);
        let Some(AgentPayload::Screenshot(shot)) = resp.result else {
            panic!("expected screenshot payload");
        };
        let decoded = STANDARD.decode(&shot.png_base64).unwrap();
        assert_eq!(&decoded[..8], b"\x89PNG\r\n\x1a\n");
    }
}
