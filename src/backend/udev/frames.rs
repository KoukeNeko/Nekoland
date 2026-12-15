//! Drawing a display's frames: when one is due, what it holds, the colours it is shown
//! in, and the cursor.

use super::*;

pub(super) fn render_all(udev: &SharedUdev, data: &mut Nekoland, handle: &LoopHandle<'static, Nekoland>) {
    let crtcs: Vec<_> = udev.borrow().surfaces.keys().copied().collect();
    for crtc in crtcs {
        render(udev, crtc, data, handle);
    }
}

/// Draws one output. A frame that reaches the display is followed by a vblank event,
/// which draws the next one; a frame with nothing new is retried after `IDLE_REDRAW`.
pub(super) fn render(
    udev: &SharedUdev,
    crtc: crtc::Handle,
    data: &mut Nekoland,
    handle: &LoopHandle<'static, Nekoland>,
) {
    // Its vblank draws it next, or the timer holding it back.
    let held = udev.borrow().empty.get(&crtc).is_some_and(|(_, held)| *held);
    if held || udev.borrow().paused || udev.borrow().pending.contains(&crtc) {
        return;
    }
    // After a frame with nothing new, the next waits a refresh, as a shown frame waits for
    // its vblank: a program shown but drawing nothing new, as one asking for frames without
    // damage, is told at once that its frame was shown and would otherwise have everything
    // drawn again as fast as it can. Not after an idle look, which no program asked for.
    if let Some(wait) = hold_after_empty(udev, crtc) {
        render_after_hold(udev, crtc, wait, handle);
        return;
    }
    let state = &mut *data;
    state.prepare_frame();
    let mut guard = udev.borrow_mut();
    if !guard.applied.as_ref().is_some_and(|applied| applied.holds(&state.config, state.stream_mode)) {
        apply_display_settings(&mut guard, state);
    }
    let Udev {
        renderer,
        manager,
        surfaces,
        cursors,
        glass,
        slow_glass_frames,
        glass_too_slow,
        dark,
        gamma,
        ramps,
        filters,
        profile,
        readings,
        ..
    } = &mut *guard;
    let Some((surface, output)) = surfaces.get_mut(&crtc) else {
        return;
    };

    state.follow_night_shift();
    set_colours(state, manager, crtc, output, (gamma, ramps, filters, profile));

    // Read back by now, at a refresh or more since they were drawn.
    crate::screencopy::finish(renderer, std::mem::take(readings));

    // A dark output is still looked at every `IDLE_REDRAW`, to come back on at once.
    let mut captured_dark = false;
    let (queued, shown) = if state.screens_off || state.space.output_geometry(output).is_none() {
        if dark.insert(crtc) {
            if let Err(err) = surface.with_compositor(smithay::backend::drm::compositor::DrmCompositor::clear) {
                warn!("could not turn {} off: {err}", output.name());
            }
        }
        captured_dark = state.space.output_geometry(output).is_some()
            && capture_dark(state, renderer, output, cursors, glass.get_mut(&crtc), readings);
        (false, None)
    } else {
        if dark.remove(&crtc) {
            surface.reset_buffers();
        }
        let frames = state.take_screencopy(output);
        let started = Instant::now();
        let with_glass = glass.contains_key(&crtc);
        let (queued, shown) = match draw(state, renderer, surface, output, cursors, glass.get_mut(&crtc), frames, readings) {
            Ok((queued, shown)) => (queued, Some(shown)),
            Err(err) => {
                warn!("render: {err}");
                (false, None)
            }
        };
        if queued && with_glass {
            judge_glass_speed(glass, slow_glass_frames, glass_too_slow, started.elapsed());
        }
        readings.extend(state.capture_windows(renderer));
        state.capture_agent_windows(renderer);
        (queued, shown)
    };
    let output = output.clone();
    // Captures read back are copied at the next draw, which comes soon for them.
    let idle = if guard.last_drawn.elapsed() < QUIET_AFTER || !guard.readings.is_empty() || captured_dark {
        IDLE_REDRAW
    } else {
        QUIET_REDRAW
    };
    let retry = if queued {
        guard.last_drawn = Instant::now();
        guard.pending.insert(crtc);
        if state.unshown_locked.is_some() && state.lock.is_some() {
            guard.locked_pending.insert(crtc);
        }
        guard.empty.remove(&crtc);
        false
    } else {
        guard.empty.insert(crtc, (Instant::now(), false));
        guard.retrying.insert(crtc)
    };
    drop(guard);
    if queued {
        state.count_frame();
    }

    // One timer an output at most, however often it is drawn in between.
    if retry {
        look_again(udev, crtc, idle, handle);
    }

    state.finish_frame(&output, shown.as_ref());
    let _ = data.display_handle.flush_clients();
}

/// Draws `crtc` once `wait` is over, the draw held back after a frame with nothing new.
pub(super) fn render_after_hold(udev: &SharedUdev, crtc: crtc::Handle, wait: Duration, handle: &LoopHandle<'static, Nekoland>) {
    let timed = udev.clone();
    let loop_handle = handle.clone();
    if let Err(err) = handle.insert_source(Timer::from_duration(wait), move |_, _, data| {
        if let Some((_, held)) = timed.borrow_mut().empty.get_mut(&crtc) {
            *held = false;
        }
        render(&timed, crtc, data, &loop_handle);
        TimeoutAction::Drop
    }) {
        warn!("could not schedule a redraw: {err}");
        udev.borrow_mut().empty.remove(&crtc);
    }
}

/// Looks at `crtc` again after `idle` for something new to draw, its last look having had nothing.
pub(super) fn look_again(udev: &SharedUdev, crtc: crtc::Handle, idle: Duration, handle: &LoopHandle<'static, Nekoland>) {
    let timed = udev.clone();
    let loop_handle = handle.clone();
    let timer = Timer::from_duration(idle);
    if let Err(err) = handle.insert_source(timer, move |_, _, data| {
        timed.borrow_mut().retrying.remove(&crtc);
        render(&timed, crtc, data, &loop_handle);
        // An idle look that drew nothing new holds back no program's next frame, which
        // would otherwise reach the screen a refresh late; one held back stays held.
        let mut guard = timed.borrow_mut();
        if guard.empty.get(&crtc).is_some_and(|(_, held)| !*held) {
            guard.empty.remove(&crtc);
        }
        TimeoutAction::Drop
    }) {
        warn!("could not schedule a redraw: {err}");
        udev.borrow_mut().retrying.remove(&crtc);
    }
}

/// Sets `crtc`'s colour matrix to the colour filter chosen, and its gamma ramps to the
/// calibration profile, Night Shift's warmth and the inverting of colours; each only when it
/// changed. `colours` are the outputs' gamma sizes, ramps and filters as last set, and the
/// profile read.
pub(super) fn set_colours(
    state: &Nekoland,
    manager: &OutputManager,
    crtc: crtc::Handle,
    output: &Output,
    (gamma, ramps, filters, profile): (
        &mut HashMap<crtc::Handle, u32>,
        &mut HashMap<crtc::Handle, (f64, f64, f64, bool)>,
        &mut HashMap<crtc::Handle, Option<String>>,
        &mut (Option<String>, Option<crate::icc::Curves>),
    ),
) {
    if profile.0 != state.config.color_profile {
        *profile = (state.config.color_profile.clone(), state.config.color_profile.as_deref().and_then(crate::icc::load));
        ramps.clear();
    }
    let filter = &state.config.color_filter;
    let applied = filters.get(&crtc).map_or(Some("none"), Option::as_deref);
    if applied.is_some_and(|applied| applied != filter) {
        match set_colour_matrix(manager.device(), crtc, filter_matrix(filter)) {
            Ok(()) => {
                filters.insert(crtc, Some(filter.clone()));
            }
            Err(err) => {
                warn!("could not set the colour matrix of {}: {err}", output.name());
                filters.insert(crtc, None);
            }
        }
    }
    if let Some(&size) = gamma.get(&crtc) {
        let gains = if state.night_shift {
            crate::night::gains(state.config.night_shift_warmth)
        } else {
            (1.0, 1.0, 1.0)
        };
        let invert = state.config.invert_colors;
        let gains = (gains.0, gains.1, gains.2, invert);
        if ramps.get(&crtc) != Some(&gains) {
            let (r, g, b, _) = gains;
            let ramp = |channel: usize, gain: f64| -> Vec<u16> {
                (0..size)
                    .map(|i| {
                        let x = f64::from(i) / f64::from(size - 1);
                        let level = profile.1.as_ref().map_or(x, |curves| curves.at(channel, x));
                        let level = if invert { 1.0 - level } else { level };
                        (level * gain * 65535.0).round() as u16
                    })
                    .collect()
            };
            match manager.device().set_gamma(crtc, &ramp(0, r), &ramp(1, g), &ramp(2, b)) {
                Ok(()) => {
                    ramps.insert(crtc, gains);
                }
                Err(err) => {
                    warn!("could not set the gamma of {}: {err}", output.name());
                    gamma.remove(&crtc);
                }
            }
        }
    }
}

/// A frame drawn with glass slower than this, under seven a second, is too slow for it.
pub(super) const SLOW_GLASS_FRAME: Duration = Duration::from_millis(150);
/// How many such frames in a row turn the glass off; one alone may be the first, which
/// builds the shaders.
pub(super) const SLOW_GLASS_FRAMES: u32 = 3;

/// Turns the glass off for good once frames drawn with it keep being too slow, as where Mesa
/// draws on a slow CPU: unkernel's guest takes half a second over its blur, holding back the
/// input read after it, so that a key let go is seen long after it was and repeats.
pub(super) fn judge_glass_speed(
    glass: &mut HashMap<crtc::Handle, Glass>,
    slow_frames: &mut u32,
    too_slow: &mut bool,
    took: Duration,
) {
    if took <= SLOW_GLASS_FRAME {
        *slow_frames = 0;
        return;
    }
    *slow_frames += 1;
    if *slow_frames >= SLOW_GLASS_FRAMES {
        warn!("frames take {} ms with glass: drawing without it", took.as_millis());
        glass.clear();
        *too_slow = true;
    }
}

/// How long a draw of `crtc` waits, when its last frame had nothing new and a refresh has not
/// passed since; None when it draws now.
pub(super) fn hold_after_empty(udev: &SharedUdev, crtc: crtc::Handle) -> Option<Duration> {
    let mut guard = udev.borrow_mut();
    let refresh = guard
        .surfaces
        .get(&crtc)
        .and_then(|(_, output)| output.current_mode())
        .map(|mode| mode.refresh)
        .filter(|millihertz| *millihertz > 0)
        .map_or(IDLE_REDRAW, |millihertz| Duration::from_secs_f64(1000.0 / f64::from(millihertz)));
    let (at, held) = guard.empty.get_mut(&crtc)?;
    let wait = refresh.checked_sub(at.elapsed())?;
    *held = true;
    Some(wait)
}

/// Returns whether a frame was handed to the display, and what it showed of each element.
pub(super) fn draw(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    surface: &mut Surface,
    output: &Output,
    cursors: &mut Cursors,
    glass: Option<&mut Glass>,
    screencopy: Vec<crate::screencopy::Frame>,
    readings: &mut Vec<crate::screencopy::Reading>,
) -> Result<(bool, RenderElementStates), Box<dyn std::error::Error>> {
    let (elements, cursor) = elements(state, renderer, output, cursors, glass)?;
    let mut frame = surface
        .render_frame(renderer, &elements, CLEAR_COLOR, FrameFlags::DEFAULT)
        .map_err(|err| err.to_string())?;
    wait_until_drawn(&frame);
    let is_empty = frame.is_empty;
    let shown = std::mem::take(&mut frame.states);
    if !screencopy.is_empty() {
        readings.extend(crate::screencopy::copy(renderer, output, &elements, cursor, screencopy));
    }
    if state.lighting.wants_screen(&output.name(), state.space.outputs().next() == Some(output)) {
        match crate::screencopy::edges(renderer, output, &elements[cursor.min(elements.len())..]) {
            Ok(edges) => state.lighting.screen(edges),
            Err(err) => tracing::debug!("lights: the screen's edges: {err}"),
        }
    }
    if is_empty {
        return Ok((false, shown));
    }
    surface.queue_frame(()).map_err(|err| err.to_string())?;
    Ok((true, shown))
}

/// Copies what `output`, turned off, would show into the frames waiting for it, so that
/// sharing it goes on; and the windows shared. Whether there were frames for it.
fn capture_dark(
    state: &mut Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    cursors: &mut Cursors,
    glass: Option<&mut Glass>,
    readings: &mut Vec<crate::screencopy::Reading>,
) -> bool {
    let frames = state.take_screencopy(output);
    let captured = !frames.is_empty();
    if captured {
        match elements(state, renderer, output, cursors, glass) {
            Ok((elements, cursor)) => readings.extend(crate::screencopy::copy(renderer, output, &elements, cursor, frames)),
            Err(err) => {
                warn!("render: {err}");
                frames.iter().for_each(crate::screencopy::Frame::failed);
            }
        }
    }
    readings.extend(state.capture_windows(renderer));
    state.capture_agent_windows(renderer);
    captured
}

/// What `output` shows, front to back, and how many of them, at the front, are the cursor.
fn elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    cursors: &mut Cursors,
    glass: Option<&mut Glass>,
) -> Result<(Vec<OutputElement>, usize), Box<dyn std::error::Error>> {
    let output_origin = state
        .space
        .output_geometry(output)
        .ok_or("output is not mapped")?
        .loc;
    let pointer = state
        .seat
        .get_pointer()
        .ok_or("seat has no pointer")?
        .current_location();
    let scale = output.current_scale().fractional_scale();
    let pointer = (pointer - output_origin.to_f64())
        .to_physical(scale)
        .to_i32_round();

    // Front to back: the cursor is above everything else, and keeps its size when zoomed.
    let mut elements: Vec<OutputElement> =
        cursor_elements(state, renderer, cursors, pointer, scale).into_iter().map(OutputElement::Scene).collect();
    let mut scene = dnd_icon_elements(state, renderer, output);
    let cursor = elements.len() + scene.len();
    scene.extend(scene_elements(state, renderer, output, glass)?);
    elements.extend(zoomed(scene, pointer, state.config.zoom));
    Ok((elements, cursor))
}

/// Where the display cannot be told to wait for the renderer, waits for it here. Without
/// this a software renderer's frame is shown half drawn: on Hyper-V the menu bar and the
/// Dock, drawn last, were missing or flickered.
pub(super) fn wait_until_drawn<B: Buffer, F: Framebuffer, E>(frame: &RenderFrameResult<'_, B, F, E>) {
    if !frame.needs_sync() {
        return;
    }
    if let PrimaryPlaneElement::Swapchain(element) = &frame.primary_element {
        if let Err(err) = element.sync.wait() {
            warn!("the frame may be shown before it is drawn: {err:?}");
        }
    }
}

/// The cursor a client drew itself, or the theme's picture for the one it named.
pub(crate) fn cursor_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    cursors: &mut Cursors,
    pointer: Point<i32, Physical>,
    scale: f64,
) -> Vec<SceneElement> {
    if cursors.asked != state.config.cursor_theme {
        *cursors = Cursors::load(&state.config.cursor_theme);
    }
    let icon = match &state.cursor_status {
        CursorImageStatus::Hidden => return Vec::new(),
        CursorImageStatus::Surface(surface) if surface.alive() => {
            let hotspot = with_states(surface, |states| {
                states
                    .data_map
                    .get::<Mutex<CursorImageAttributes>>()
                    .map(|attributes| attributes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).hotspot)
                    .unwrap_or_default()
            });
            let location = pointer - hotspot.to_physical_precise_round(scale);
            let larger = x11_picture_scale(state, cursors, surface);
            let elements: Vec<SurfaceElement> =
                render_elements_from_surface_tree(renderer, surface, location, scale, 1.0, Kind::Cursor);
            return elements
                .into_iter()
                .map(|element| {
                    SceneElement::Cursor(RescaleRenderElement::from_element(element, pointer, larger))
                })
                .collect();
        }
        // A client that went away leaves its cursor behind; fall back to the arrow.
        CursorImageStatus::Surface(_) => CursorIcon::Default,
        CursorImageStatus::Named(icon) => *icon,
    };
    let Some(image) = cursors.get(icon, scale, state.config.cursor_size) else {
        return Vec::new();
    };
    let location = pointer.to_f64() - image.hotspot.to_physical(scale);
    MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        location,
        &image.buffer,
        None,
        None,
        None,
        Kind::Cursor,
    )
    .map(|element| vec![SceneElement::Picture(element)])
    .unwrap_or_else(|err| {
        warn!("cursor: {err}");
        Vec::new()
    })
}

/// How many times larger than its windows an X11 program's cursor is drawn. X11 programs
/// draw at the display's density, and the theme's cursors are given to them at it, so their
/// pixels are shrunk with the windows'. A picture of a program's own no bigger than the
/// theme's arrow at one pixel a point (Wine's and games' 32-pixel cursors, X's 16-pixel ones)
/// was drawn for a display without scaling, and shrunk would be two thirds of the arrow at 1.5.
pub(super) fn x11_picture_scale(state: &Nekoland, cursors: &mut Cursors, surface: &WlSurface) -> f64 {
    let Some(data) = state
        .xwayland_client
        .as_ref()
        .filter(|xwayland| {
            surface
                .client()
                .is_some_and(|client| client.id() == xwayland.id())
        })
        .and_then(|xwayland| xwayland.get_data::<XWaylandClientData>())
    else {
        return 1.0;
    };
    let picture = with_renderer_surface_state(surface, |surface| surface.buffer_size()).flatten();
    let arrow = cursors
        .get(CursorIcon::Default, 1.0, state.config.cursor_size)
        .map(|arrow| arrow.size);
    match (picture, arrow) {
        (Some(picture), Some(arrow)) if picture.w <= arrow.w && picture.h <= arrow.h => {
            data.compositor_state.client_scale()
        }
        _ => 1.0,
    }
}
