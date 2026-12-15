//! Screenshots and screen sharing, through wlr-screencopy: grim takes pictures with it,
//! and xdg-desktop-portal-wlr shares the screen through it with the programs that ask the
//! portal, such as browsers and Discord. A frame asked for is copied, into the client's
//! shared memory, when the output is next drawn; ext-image-copy-capture's frames of an
//! output (`image_capture`) wait and are copied with these. The picture comes back from
//! the GPU meanwhile, and is copied into the client's memory at the draw after, rather than
//! waited for: a screen share asks for every frame.
//!
//! A wlr frame of a whole display may also be a dmabuf, drawn into on the GPU: Sunshine
//! takes nothing else.

use std::{sync::Mutex, time::Duration};

use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, Buffer, Fourcc},
        renderer::{
            damage::OutputDamageTracker,
            element::{utils::RescaleRenderElement, RenderElement},
            gles::{GlesMapping, GlesRenderer, GlesTexture},
            Bind, ExportMem, Offscreen, TextureMapping,
        },
    },
    output::Output,
    reexports::{
        wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::{
            ExtImageCopyCaptureFrameV1, FailureReason,
        },
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Physical, Rectangle, Size, Transform},
    wayland::{dmabuf::get_dmabuf, shm::with_buffer_contents_mut},
};

use crate::{render::CLEAR_COLOR, Nekoland};

const VERSION: u32 = 3;
pub(crate) const BYTES_PER_PIXEL: i32 = 4;

/// What a client asked to capture.
pub struct FrameData {
    /// None for an output that has gone: the frame fails.
    output: Option<Output>,
    /// The part of the output, in its pixels.
    region: Rectangle<i32, Physical>,
    cursor: bool,
    /// Whether a dmabuf was offered for it, as for a whole display.
    dmabuf: bool,
    /// Set once the client gave a buffer: a frame is copied only once.
    used: Mutex<bool>,
}

/// Which protocol a frame was asked for in, to answer it in.
pub enum Target {
    Wlr(ZwlrScreencopyFrameV1),
    Ext(ExtImageCopyCaptureFrameV1),
}

/// A frame waiting for its output to be drawn.
pub struct Frame {
    pub target: Target,
    pub buffer: WlBuffer,
    /// None for a window's, copied apart from any output's drawing.
    pub output: Option<Output>,
    /// The part of the output, in its pixels.
    pub region: Rectangle<i32, Physical>,
    pub cursor: bool,
    /// One of a stream, as a recorder's or a screen share's, rather than a screenshot.
    pub streaming: bool,
}

impl Frame {
    fn is_alive(&self) -> bool {
        match &self.target {
            Target::Wlr(frame) => frame.is_alive(),
            Target::Ext(frame) => frame.is_alive(),
        }
    }

    pub(crate) fn failed(&self) {
        match &self.target {
            Target::Wlr(frame) => frame.failed(),
            Target::Ext(frame) => frame.failed(FailureReason::Unknown),
        }
    }

    fn ready(&self, transform: Transform, time: Duration) {
        let (seconds, nanos) = (time.as_secs(), time.subsec_nanos());
        let size = self.region.size;
        match &self.target {
            Target::Wlr(frame) => {
                if self.streaming {
                    frame.damage(0, 0, size.w as u32, size.h as u32);
                }
                frame.flags(Flags::empty());
                frame.ready((seconds >> 32) as u32, seconds as u32, nanos);
            }
            Target::Ext(frame) => {
                frame.transform(transform.into());
                frame.damage(0, 0, size.w, size.h);
                frame.presentation_time((seconds >> 32) as u32, seconds as u32, nanos);
                frame.ready();
            }
        }
    }
}

/// The format a wlr frame of a whole display offers as a dmabuf.
const DMABUF_FORMAT: Fourcc = Fourcc::Xrgb8888;

/// Whether `buffer` is a dmabuf for a whole display `size` large, in the format offered.
fn fits_dmabuf(buffer: &WlBuffer, size: Size<i32, Physical>) -> bool {
    get_dmabuf(buffer).is_ok_and(|dmabuf| {
        dmabuf.format().code == DMABUF_FORMAT
            && (dmabuf.width(), dmabuf.height()) == (size.w as u32, size.h as u32)
    })
}

/// Whether `buffer` is shared memory in the format frames are copied in, `size` large: its
/// alpha kept or not, the bytes the same.
pub fn fits(buffer: &WlBuffer, size: Size<i32, Physical>) -> bool {
    with_buffer_contents_mut(buffer, |_, len, shm| {
        matches!(shm.format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888)
            && shm.width == size.w
            && shm.height == size.h
            && shm.stride >= size.w * BYTES_PER_PIXEL
            && shm.offset as usize + (shm.stride * shm.height) as usize <= len
    })
    .unwrap_or(false)
}

pub fn create_global(dh: &DisplayHandle) {
    dh.create_global::<Nekoland, ZwlrScreencopyManagerV1, _>(VERSION, ());
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Nekoland {
    fn bind(
        _state: &mut Self,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }

    // It sees what every program shows.
    fn can_view(client: Client, _global_data: &()) -> bool {
        crate::state::unsandboxed(&client)
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Nekoland {
    fn request(
        _state: &mut Self,
        _client: &Client,
        manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (frame, cursor, output, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output,
            } => (frame, overlay_cursor, output, None),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => (frame, overlay_cursor, output, Some(Rectangle::new((x, y).into(), (width, height).into()))),
            _ => return,
        };
        let output = Output::from_resource(&output);
        let size = output
            .as_ref()
            .and_then(Output::current_mode)
            .map(|mode| mode.size)
            .unwrap_or_default();
        let whole = Rectangle::from_size(size);
        let scale = output.as_ref().map_or(1.0, |output| output.current_scale().fractional_scale());
        // The frame is the display's own picture, unturned, as wlroots gives it: the region
        // asked for is on the output as it is turned, and is turned back onto it here; the
        // client turns the picture upright by the output's transform.
        let transform = output.as_ref().map_or(Transform::Normal, Output::current_transform);
        let turned = Rectangle::from_size(transform.transform_size(size));
        let region = region
            .map(|region| region.to_physical_precise_round(scale))
            .map_or(Some(turned), |region| region.intersection(turned))
            .filter(|region| !region.is_empty())
            .map(|region| transform.invert().transform_rect_in(region, &turned.size));
        let (Some(output), Some(region)) = (output, region) else {
            let data = FrameData {
                output: None,
                region: whole,
                cursor: false,
                dmabuf: false,
                used: Mutex::new(true),
            };
            data_init.init(frame, data).failed();
            return;
        };
        // Drawn straight into, a dmabuf holds the whole display only.
        let dmabuf = manager.version() >= 3 && region == whole;
        let frame = data_init.init(
            frame,
            FrameData {
                output: Some(output),
                region,
                cursor: cursor != 0,
                dmabuf,
                used: Mutex::new(false),
            },
        );
        frame.buffer(
            wl_shm::Format::Xrgb8888,
            region.size.w as u32,
            region.size.h as u32,
            (region.size.w * BYTES_PER_PIXEL) as u32,
        );
        if frame.version() >= 3 {
            if dmabuf {
                frame.linux_dmabuf(DMABUF_FORMAT as u32, region.size.w as u32, region.size.h as u32);
            }
            frame.buffer_done();
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Nekoland {
    fn request(
        state: &mut Self,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let (buffer, with_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            zwlr_screencopy_frame_v1::Request::Destroy => {
                state
                    .screencopy
                    .retain(|pending| !matches!(&pending.target, Target::Wlr(known) if known == frame));
                return;
            }
            _ => return,
        };
        let mut used = data.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *used {
            frame.post_error(zwlr_screencopy_frame_v1::Error::AlreadyUsed, "the frame was copied already");
            return;
        }
        // The buffer must be one the frame said.
        if !fits(&buffer, data.region.size) && !(data.dmabuf && fits_dmabuf(&buffer, data.region.size)) {
            frame.post_error(zwlr_screencopy_frame_v1::Error::InvalidBuffer, "not the buffer the frame asked for");
            return;
        }
        *used = true;
        // An output unplugged or left dark since is drawn no more, to copy the frame at.
        let Some(output) = data.output.clone().filter(|output| state.space.outputs().any(|shown| shown == output))
        else {
            return frame.failed();
        };
        state.screencopy.push(Frame {
            target: Target::Wlr(frame.clone()),
            buffer,
            output: Some(output),
            region: data.region,
            cursor: data.cursor,
            streaming: with_damage,
        });
    }
}

impl Nekoland {
    /// The frames waiting for an output, taken to be copied as it is drawn.
    pub fn take_screencopy(&mut self, output: &Output) -> Vec<Frame> {
        let (frames, rest) = std::mem::take(&mut self.screencopy)
            .into_iter()
            .filter(Frame::is_alive)
            .partition(|frame| frame.output.as_ref() == Some(output));
        self.screencopy = rest;
        if let Some(frame) = frames.iter().find(|frame| frame.streaming) {
            let client = match &frame.target {
                Target::Wlr(frame) => frame.client(),
                Target::Ext(frame) => frame.client(),
            };
            let pid = client.and_then(|client| client.get_credentials(&self.display_handle).ok()).map(|seen| seen.pid);
            self.note_screen_frame(pid);
        }
        frames
    }

    /// Fails the frames waiting for `output`, which is drawn no more, unplugged or left dark:
    /// they would wait for it forever. Every ext session of it is told it has stopped.
    pub fn stop_screencopy(&mut self, output: &Output) {
        self.screencopy.retain(|frame| {
            if frame.output.as_ref() != Some(output) {
                return true;
            }
            match &frame.target {
                Target::Wlr(wlr) => wlr.failed(),
                Target::Ext(ext) => crate::image_capture::stop(ext),
            }
            false
        });
        crate::image_capture::stop_output(output);
    }
}

/// A frame whose picture is on its way back from the GPU, for `finish` to copy into its
/// buffer.
pub struct Reading {
    frame: Frame,
    mapping: GlesMapping,
    size: Size<i32, Physical>,
    transform: Transform,
    time: Duration,
}

/// Copies what is drawn on `output` into each frame; `cursor` is how many of the elements,
/// at their front, are the cursor. A frame in shared memory is returned still being read
/// back, for `finish`.
#[must_use]
pub fn copy<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    output: &Output,
    elements: &[E],
    cursor: usize,
    frames: Vec<Frame>,
) -> Vec<Reading> {
    let mut readings = Vec::new();
    let Some(size) = output.current_mode().map(|mode| mode.size) else {
        frames.iter().for_each(Frame::failed);
        return readings;
    };
    let time = monotonic_now();
    let turned = output.current_transform();
    for frame in frames {
        let elements = if frame.cursor { elements } else { &elements[cursor.min(elements.len())..] };
        // wlr-screencopy's picture is the display's own, unturned; ext-image-copy-capture's
        // is drawn upright, as programs that ignore the transform it says would show it.
        let (size, transform) = match frame.target {
            Target::Wlr(_) => (size, turned),
            Target::Ext(_) => (turned.transform_size(size), Transform::Normal),
        };
        let drawn = (size, output.current_scale().fractional_scale(), transform);
        // The region was cut from the output as it was when the frame was asked for; a
        // display made smaller since then no longer holds it.
        let copied = if let Some(dmabuf) = get_dmabuf(&frame.buffer).ok().cloned() {
            if frame.region == Rectangle::from_size(size) {
                draw_into(renderer, drawn, elements, dmabuf)
            } else {
                Err("the display changed size since the frame was asked for".into())
            }
        } else if Rectangle::from_size(size).contains_rect(frame.region) {
            match read(renderer, drawn, elements, CLEAR_COLOR) {
                Ok(mapping) => {
                    readings.push(Reading { frame, mapping, size, transform, time });
                    continue;
                }
                Err(err) => Err(err),
            }
        } else {
            Err("the display changed size since the frame was asked for".into())
        };
        match copied {
            Ok(()) => frame.ready(transform, time),
            Err(err) => {
                tracing::warn!("screen capture: {err}");
                frame.failed();
            }
        }
    }
    readings
}

/// Copies each picture read back into its frame's buffer, and tells the client it is there.
pub fn finish(renderer: &mut GlesRenderer, readings: Vec<Reading>) {
    for Reading { frame, mapping, size, transform, time } in readings {
        if !frame.is_alive() {
            continue;
        }
        match write(renderer, &mapping, size, frame.region, &frame.buffer) {
            Ok(()) => frame.ready(transform, time),
            Err(err) => {
                tracing::warn!("screen capture: {err}");
                frame.failed();
            }
        }
    }
}

/// Draws `elements` as on a display `size` large, at `scale` and turned by `transform`, and
/// starts reading it back for `frame`, the whole of it, for `finish` to copy; fails the frame
/// if it cannot be drawn.
#[must_use]
pub fn start<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    (size, scale, transform): (Size<i32, Physical>, f64, Transform),
    elements: &[E],
    clear: [f32; 4],
    frame: Frame,
    time: Duration,
) -> Option<Reading> {
    match read(renderer, (size, scale, transform), elements, clear) {
        Ok(mapping) => Some(Reading { frame, mapping, size, transform, time }),
        Err(err) => {
            tracing::warn!("capture: {err}");
            frame.failed();
            None
        }
    }
}

/// The colors along each edge of what `elements` draw on `output`, for the lights' screen
/// effect: drawn as a capture is, and only strips along the edges read back, each averaged
/// into stretches. It waits for the GPU, a few times a second at most.
pub fn edges<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    output: &Output,
    elements: &[E],
) -> Result<crate::lighting::engine::Edges, Box<dyn std::error::Error>> {
    const ACROSS: usize = 24;
    const DOWN: usize = 14;
    let full = output.current_mode().ok_or("the display has no mode")?.size;
    // Drawn at an eighth of the size, at least 16 pixels across: the strips are averaged into
    // a few stretches anyway, and the whole display drawn and read back at the lights' rate
    // costs as much as showing it.
    let shrink = (full.w.min(full.h) / 16).clamp(1, 8);
    let size: Size<i32, Physical> = (full.w / shrink, full.h / shrink).into();
    let small: Vec<_> = elements
        .iter()
        .map(|element| RescaleRenderElement::from_element(element, (0, 0).into(), 1.0 / f64::from(shrink)))
        .collect();
    let (w, h) = (size.w, size.h);
    let (deep, wide) = ((h / 12).max(1), (w / 12).max(1));
    let strips = [rect(0, 0, w, deep), rect(0, h - deep, w, deep), rect(0, 0, wide, h), rect(w - wide, 0, wide, h)];
    let mut texture = Offscreen::<GlesTexture>::create_buffer(
        renderer,
        Fourcc::Abgr8888,
        size.to_logical(1).to_buffer(1, Transform::Normal),
    )?;
    let mappings = {
        let mut target = renderer.bind(&mut texture)?;
        OutputDamageTracker::new(size, output.current_scale().fractional_scale(), output.current_transform())
            .render_output(renderer, &mut target, 0, &small, CLEAR_COLOR)?;
        let mut mappings = Vec::new();
        for strip in strips {
            mappings.push(renderer.copy_framebuffer(&target, strip, Fourcc::Argb8888)?);
        }
        mappings
    };
    let mut sides: Vec<(Vec<[u8; 3]>, bool)> = Vec::new();
    for (at, mapping) in mappings.iter().enumerate() {
        // Read back from a texture, the rows are bottom first unless the mapping says not.
        let bottom_first = !mapping.flipped();
        let strip = strips[at];
        let (sw, sh) = (strip.size.w as usize, strip.size.h as usize);
        let pixels = renderer.map_texture(mapping)?;
        let across = at < 2;
        let bins = if across { ACROSS } else { DOWN };
        let mut sums = vec![[0u64; 4]; bins];
        for y in 0..sh {
            for x in 0..sw {
                let Some(pixel) = pixels.get((y * sw + x) * 4..(y * sw + x) * 4 + 3) else {
                    continue;
                };
                let row = if bottom_first { sh - 1 - y } else { y };
                let bin = if across { x * bins / sw } else { row * bins / sh };
                let sum = &mut sums[bin.min(bins - 1)];
                // Blue first.
                sum[0] += u64::from(pixel[2]);
                sum[1] += u64::from(pixel[1]);
                sum[2] += u64::from(pixel[0]);
                sum[3] += 1;
            }
        }
        let colors = sums.iter().map(|sum| [0, 1, 2].map(|part| (sum[part] / sum[3].max(1)) as u8)).collect();
        sides.push((colors, bottom_first));
    }
    let take = |at: usize| sides.get(at).map(|(colors, _)| colors.clone()).unwrap_or_default();
    // Bottom first, the strip read from the top of the texture is the display's bottom.
    let swapped = sides.first().is_some_and(|(_, bottom_first)| *bottom_first);
    let (top, bottom) = if swapped { (take(1), take(0)) } else { (take(0), take(1)) };
    Ok(crate::lighting::engine::Edges { top, bottom, left: take(2), right: take(3) })
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, smithay::utils::Buffer> {
    Rectangle::new((x, y).into(), (w, h).into())
}

/// Draws `elements` over `clear` as `start` does, and starts reading the whole of it
/// back, its alpha with it.
fn read<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    (size, scale, transform): (Size<i32, Physical>, f64, Transform),
    elements: &[E],
    clear: [f32; 4],
) -> Result<GlesMapping, Box<dyn std::error::Error>> {
    let mut texture = Offscreen::<GlesTexture>::create_buffer(
        renderer,
        Fourcc::Abgr8888,
        size.to_logical(1).to_buffer(1, Transform::Normal),
    )?;
    let mut target = renderer.bind(&mut texture)?;
    // Drawn as the display is, turned with the output.
    OutputDamageTracker::new(size, scale, transform).render_output(
        renderer,
        &mut target,
        0,
        elements,
        clear,
    )?;
    // The whole output is read, and the region cut from it in `write`, whichever way up it
    // comes.
    let whole = Rectangle::from_size((size.w, size.h).into());
    let mapping = renderer.copy_framebuffer(&target, whole, Fourcc::Argb8888)?;
    // Sent to the GPU now, to be done by the time it is mapped.
    renderer.with_context(|gl| unsafe { gl.Flush() })?;
    Ok(mapping)
}

/// Renders `elements` offscreen and reads them back as top-down `ARGB8888` bytes.
pub(crate) fn capture_offscreen_argb<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    scale: f64,
    elements: &[E],
    clear: [f32; 4],
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mapping = read(renderer, (size, scale, Transform::Normal), elements, clear)?;
    let flipped = !mapping.flipped();
    let pixels = renderer.map_texture(&mapping)?;
    let row = (size.w * BYTES_PER_PIXEL) as usize;
    let total_rows = size.h as usize;
    let mut out = vec![0u8; row * total_rows];
    for y in 0..total_rows {
        let from = if flipped { total_rows - 1 - y } else { y } * row;
        let at = y * row;
        out[at..at + row].copy_from_slice(&pixels[from..from + row]);
    }
    Ok(out)
}

/// Copies `region` of the picture `mapping` holds, of a display `size` large, into `buffer`,
/// which `fits` it; waits for the GPU if it is not done reading it back.
fn write(
    renderer: &mut GlesRenderer,
    mapping: &GlesMapping,
    size: Size<i32, Physical>,
    region: Rectangle<i32, Physical>,
    buffer: &WlBuffer,
) -> Result<(), Box<dyn std::error::Error>> {
    // Drawn into a texture, the picture is bottom row first, as GL counts from the lower
    // left: the mapping's flag says so the other way round.
    let flipped = !mapping.flipped();
    let pixels = renderer.map_texture(mapping)?;
    let output_row = (size.w * BYTES_PER_PIXEL) as usize;
    let row = (region.size.w * BYTES_PER_PIXEL) as usize;
    let left = (region.loc.x * BYTES_PER_PIXEL) as usize;
    with_buffer_contents_mut(buffer, |ptr, len, shm| {
        // Checked when the buffer was given: it holds every row at its stride.
        let memory = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
        for y in 0..region.size.h as usize {
            let line = region.loc.y as usize + y;
            let from = if flipped { size.h as usize - 1 - line } else { line } * output_row + left;
            let at = shm.offset as usize + y * shm.stride as usize;
            memory[at..at + row].copy_from_slice(&pixels[from..from + row]);
        }
    })?;
    Ok(())
}

/// Draws `elements` into `dmabuf`, a whole display's frame, as `start` draws them, and
/// waits for the GPU to finish before the client reads it.
fn draw_into<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    (size, scale, transform): (Size<i32, Physical>, f64, Transform),
    elements: &[E],
    mut dmabuf: Dmabuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut target = renderer.bind(&mut dmabuf)?;
    let mut damage = OutputDamageTracker::new(size, scale, transform);
    let drawn = damage.render_output(renderer, &mut target, 0, elements, CLEAR_COLOR)?;
    drawn.sync.wait()?;
    Ok(())
}

/// The time on the clock the protocol's timestamps are on.
pub fn monotonic_now() -> Duration {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // Cannot fail for CLOCK_MONOTONIC with a valid pointer.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}
