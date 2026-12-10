use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        egl::EGLDevice,
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
            Bind, Blit, ImportDma, Offscreen, Texture, TextureFilter,
        },
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    input::pointer::{CursorIcon, CursorImageStatus},
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            ping::make_ping,
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        wayland_server::DisplayHandle,
        winit::{
            dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
            window::Window,
        },
    },
    utils::{Buffer, Physical, Rectangle, Size, Transform},
    wayland::dmabuf::DmabufFeedbackBuilder,
};

use crate::{
    glass::Glass,
    render::{dnd_icon_elements, scene_elements, zoomed, OutputElement, CLEAR_COLOR},
    udev::{QUIET_AFTER, QUIET_REDRAW},
    Nekoland,
};

/// How often an xrdp session's window looks whether the screen it covers changed size.
/// The display's name, which Settings keeps its scale under.
const OUTPUT_NAME: &str = "winit";
const SCREEN_CHECK: Duration = Duration::from_secs(1);
/// Windows' GPU as WSL shows it to Linux, which Mesa draws on through Direct3D 12. For a
/// window on Wayland Mesa picks llvmpipe unless told otherwise: every frame is then drawn by
/// the CPU, a thread a core, and each window's pixels are kept in memory a second time (with
/// three windows the compositor held 107 MB of its own, against 69 MB on the GPU, and showing
/// the desktop took 75% of a core against 15%).
const WINDOWS_GPU: &str = "/dev/dxg";
const MESA_DRIVER: &str = "GALLIUM_DRIVER";
const MESA_DRIVER_WINDOWS: &str = "d3d12";
const MESA_DRIVER_CPU: &str = "llvmpipe";

pub fn init_winit(
    event_loop: &EventLoop<Nekoland>,
    data: &mut Nekoland,
) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = &mut data.display_handle.clone();
    let state = &mut *data;

    let (backend, winit) = make_window(state.remote)?;
    if state.remote {
        cover_screen(backend.window());
    }

    let mode = Mode {
        size: backend.window_size(),
        refresh: refresh_rate(backend.window()),
    };
    // Frames come at the pace of the display the window is on: a fixed 60 a second halves
    // every animation on a faster one.
    let frame = Rc::new(Cell::new(frame_time(mode.refresh)));
    let output = map_output(state, display_handle, &backend, mode);

    let backend: Rc<RefCell<WinitGraphicsBackend<GlesRenderer>>> = Rc::new(RefCell::new(backend));
    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    // What changed since the frame before, whatever the buffer drawn into last showed: what
    // is sent to the host, so that xrdp encodes no more than that.
    let mut changes = OutputDamageTracker::from_output(&output);
    let mut glass = Glass::new(backend.borrow_mut().renderer())
        .inspect_err(|err| tracing::warn!("no glass: {err}"))
        .ok();
    let mut shown_cursor = Some(CursorIcon::Default);
    let mut knows_age = true;
    // The last frame, for where the window cannot tell its buffers' age, while it can be kept.
    let mut kept = None;
    let mut keeps = true;

    share_dmabufs(state, display_handle, &backend)?;

    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    let snapping = backend.clone();
    state.snapshooter = Some(Box::new(move |window, scale| {
        // Not while a frame is being drawn with it; the window then goes without its picture.
        let mut backend = snapping.try_borrow_mut().ok()?;
        crate::motion::snapshot(backend.renderer(), window, scale)
            .inspect_err(|err| tracing::warn!("window snapshot: {err}"))
            .ok()
            .flatten()
    }));

    let last_drawn = Rc::new(Cell::new(Instant::now()));
    pace_redraws(event_loop, state, &backend, &frame, &last_drawn)?;
    if state.remote {
        let covering = backend.clone();
        event_loop
            .handle()
            .insert_source(Timer::from_duration(SCREEN_CHECK), move |_, _, _| {
                cover_screen(covering.borrow().window());
                TimeoutAction::ToDuration(SCREEN_CHECK)
            })
            .map_err(|err| err.error)?;
    }

    event_loop.handle().insert_source(winit, move |event, _, data| {
        let display = &mut data.display_handle.clone();
        let state = &mut *data;
        let mut backend = backend.borrow_mut();

        match event {
            WinitEvent::Resized { size, scale_factor } => {
                kept = None;
                let refresh = refresh_rate(backend.window());
                frame.set(frame_time(refresh));
                let scale = chosen_scale(&state.config, scale_factor);
                fit_display(state, &output, Some(Mode { size, refresh }), scale);
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                // Another scale chosen in Settings, which no change of the window's size tells of.
                let scale = chosen_scale(&state.config, backend.scale_factor());
                if scale != output.current_scale().fractional_scale() {
                    kept = None;
                    fit_display(state, &output, None, scale);
                }
                state.prepare_frame();
                show_cursor(backend.window(), &state.cursor_status, &mut shown_cursor);
                redraw(
                    state,
                    display,
                    &mut backend,
                    &output,
                    glass.as_mut(),
                    &mut changes,
                    &mut damage_tracker,
                    (&mut knows_age, &mut keeps, &mut kept),
                    &last_drawn,
                );
            }
            WinitEvent::CloseRequested => {
                state.loop_signal.stop();
            }
            _ => (),
        };
    })?;

    Ok(())
}

/// Opens the compositor's window. Under WSL it is drawn on Windows' GPU; where that fails,
/// the compositor is started again to draw on the CPU.
fn make_window(
    remote: bool,
) -> Result<(WinitGraphicsBackend<GlesRenderer>, winit::WinitEventLoop), Box<dyn std::error::Error>> {
    let attributes = Window::default_attributes()
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_title("Nekoland")
        // In an xrdp session there is no window manager: the window is the whole screen.
        .with_decorations(!remote)
        .with_visible(true);
    // A driver already chosen is kept, and passed on to what is started from here.
    let on_windows_gpu = std::env::var_os(MESA_DRIVER).is_none() && std::path::Path::new(WINDOWS_GPU).exists();
    if on_windows_gpu {
        std::env::set_var(MESA_DRIVER, MESA_DRIVER_WINDOWS);
    }
    let made = winit::init_from_attributes::<GlesRenderer>(attributes);
    if let (true, Err(err)) = (on_windows_gpu, &made) {
        // A Mesa built without the driver, or Windows lending no GPU. winit makes its event
        // loop once in a process, so the CPU's turn is a new start.
        tracing::warn!("no drawing on Windows' GPU ({err}): starting again on the CPU");
        std::env::set_var(MESA_DRIVER, MESA_DRIVER_CPU);
        let failed = std::os::unix::process::CommandExt::exec(
            std::process::Command::new(std::env::current_exe()?).args(std::env::args_os().skip(1)),
        );
        return Err(failed.into());
    }
    if on_windows_gpu {
        // Only the compositor's own: a sandboxed program, as WebKit's web process, has no
        // /dev/dxg and aborts on d3d12, leaving Search's pages blank.
        std::env::remove_var(MESA_DRIVER);
    }
    Ok(made?)
}

/// The window's display, in `mode`, at the scale chosen for it, put at the space's origin.
fn map_output(
    state: &mut Nekoland,
    display_handle: &DisplayHandle,
    backend: &WinitGraphicsBackend<GlesRenderer>,
    mode: Mode,
) -> Output {
    let output = Output::new(
        OUTPUT_NAME.to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Smithay".into(),
            model: "Winit".into(),
            serial_number: "Unknown".into(),
        },
    );
    let _global = output.create_global::<Nekoland>(display_handle);
    // As the host scales its own windows, unless the configuration says otherwise.
    let initial = Scale::Fractional(chosen_scale(&state.config, backend.scale_factor()));
    crate::text::set_picture_scale(initial.fractional_scale());
    output.change_current_state(
        Some(mode),
        Some(Transform::Flipped180),
        Some(initial),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);

    state.space.map_output(&output, (0, 0));
    output
}

/// Clients that draw with the GPU hand their buffers over as dmabufs; without a device to
/// name, Xwayland has no DRI3 and its programs (Wine's Vulkan among them) cannot show.
fn share_dmabufs(
    state: &mut Nekoland,
    display_handle: &DisplayHandle,
    backend: &Rc<RefCell<WinitGraphicsBackend<GlesRenderer>>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let importer = backend.clone();
    let mut backend = backend.borrow_mut();
    let node = EGLDevice::device_for_display(backend.renderer().egl_context().display())
        .and_then(|device| device.try_get_render_node());
    match node {
        Ok(Some(node)) => {
            let formats = backend.renderer().dmabuf_formats();
            let feedback = DmabufFeedbackBuilder::new(node.dev_id(), formats).build()?;
            // The global lives as long as the compositor does.
            let _global = state
                .dmabuf_state
                .create_global_with_default_feedback::<Nekoland>(display_handle, &feedback);
            state.dmabuf_import = Some(Box::new(move |dmabuf| {
                importer.borrow_mut().renderer().import_dmabuf(dmabuf, None).is_ok()
            }));
        }
        other => {
            tracing::warn!("no dmabuf for clients: no render node ({other:?})");
            crate::draw_gtk_without_gl();
        }
    }
    Ok(())
}

/// The host gives a frame at once whenever one is asked for; frames come at the pace of
/// `frame` instead, and once nothing new has been drawn since `last_drawn` for a while, as
/// seldom as the DRM backend looks. Input and clients' new frames draw at once.
fn pace_redraws(
    event_loop: &EventLoop<Nekoland>,
    state: &mut Nekoland,
    backend: &Rc<RefCell<WinitGraphicsBackend<GlesRenderer>>>,
    frame: &Rc<Cell<Duration>>,
    last_drawn: &Rc<Cell<Instant>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let ticking = backend.clone();
    let pace = frame.clone();
    let quiet = last_drawn.clone();
    event_loop
        .handle()
        .insert_source(Timer::from_duration(frame.get()), move |_, _, _| {
            ticking.borrow().window().request_redraw();
            TimeoutAction::ToDuration(if quiet.get().elapsed() < QUIET_AFTER { pace.get() } else { QUIET_REDRAW })
        })
        .map_err(|err| err.error)?;
    // Input and clients' new frames draw at once, rather than at the next tick.
    let (ping, source) = make_ping()?;
    let pinged = backend.clone();
    event_loop
        .handle()
        .insert_source(source, move |_, _, _| pinged.borrow().window().request_redraw())
        .map_err(|err| err.error)?;
    crate::text::redraw_on_decoded_icons(ping.clone());
    state.redraw = Some(ping);
    Ok(())
}

/// Has the host show the cursor wanted, when it is not the one shown: the host draws the
/// cursor, and none is among the elements.
fn show_cursor(window: &Window, status: &CursorImageStatus, shown: &mut Option<CursorIcon>) {
    let wanted = match status {
        CursorImageStatus::Hidden => None,
        CursorImageStatus::Named(icon) => Some(*icon),
        // shortcut: a cursor a client drew itself shows as the arrow; give the
        // host its picture once programs that draw their own are common here.
        CursorImageStatus::Surface(_) => Some(CursorIcon::Default),
    };
    if wanted != *shown {
        window.set_cursor_visible(wanted.is_some());
        if let Some(icon) = wanted {
            window.set_cursor(icon);
        }
        *shown = wanted;
    }
}

/// Draws a frame: the scene, zoomed around the pointer, into the window, with what changed
/// sent to the host; then hands it to the lights and the captures, and tells the programs.
/// `drawing` is whether the buffers' age is known, whether a frame can be kept, and the one kept.
fn redraw(
    state: &mut Nekoland,
    display: &mut DisplayHandle,
    backend: &mut WinitGraphicsBackend<GlesRenderer>,
    output: &Output,
    glass: Option<&mut Glass>,
    changes: &mut OutputDamageTracker,
    damage_tracker: &mut OutputDamageTracker,
    drawing: (&mut bool, &mut bool, &mut Option<(GlesTexture, OutputDamageTracker)>),
    last_drawn: &Cell<Instant>,
) {
    let mut scene = dnd_icon_elements(state, backend.renderer(), output);
    match scene_elements(state, backend.renderer(), output, glass) {
        Ok(elements) => scene.extend(elements),
        // Nothing is shown this frame; the programs are still told, as for a frame
        // the DRM backend fails to draw, and captures wait for the next.
        Err(err) => {
            tracing::warn!("render: {err}");
            state.finish_frame(output, None);
            let _ = display.flush_clients();
            return;
        }
    }
    let pointer = state.seat.get_pointer().map(|pointer| pointer.current_location()).unwrap_or_default();
    let output_origin = state.space.output_geometry(output).map(|geometry| geometry.loc).unwrap_or_default();
    let around = (pointer - output_origin.to_f64())
        .to_physical(output.current_scale().fractional_scale())
        .to_i32_round();
    let elements = zoomed(scene, around, state.config.zoom);
    let (changed, mut shown) = match changes.damage_output(1, &elements) {
        Ok((damage, shown)) => (damage.cloned(), Some(shown)),
        Err(_) => (None, None),
    };
    let mut submitted = false;
    if let Some(changed) = changed {
        // A frame the GPU fails to draw is skipped, as the DRM backend skips one:
        // nothing counts as shown, and the next redraw tries again.
        match present(backend, output, &changed, &elements, damage_tracker, drawing) {
            Ok(()) => submitted = true,
            Err(err) => {
                tracing::warn!("render: {err}");
                shown = None;
                // Both trackers took this frame as drawn. Forgotten, they have the
                // next redraw draw and send the whole frame, even on a still desktop
                // where nothing else would change to make it draw again.
                *changes = OutputDamageTracker::from_output(output);
                *damage_tracker = OutputDamageTracker::from_output(output);
            }
        }
    }
    if state.lighting.wants_screen(&output.name(), true) {
        match crate::screencopy::edges(backend.renderer(), output, &elements) {
            Ok(edges) => state.lighting.screen(edges),
            Err(err) => tracing::debug!("lights: the screen's edges: {err}"),
        }
    }
    let frames = state.take_screencopy(output);
    if !frames.is_empty() {
        let readings = crate::screencopy::copy(backend.renderer(), output, &elements, 0, frames);
        crate::screencopy::finish(backend.renderer(), readings);
    }
    let readings = state.capture_windows(backend.renderer());
    crate::screencopy::finish(backend.renderer(), readings);
    state.capture_agent_windows(backend.renderer());

    state.finish_frame(output, shown.as_ref());
    if submitted {
        last_drawn.set(Instant::now());
        state.count_frame();
    }
    let _ = display.flush_clients();
}

/// Draws what changed into the window's buffer and shows it, sending the host `changed`.
/// `drawing` is as `redraw` takes it.
fn present(
    backend: &mut WinitGraphicsBackend<GlesRenderer>,
    output: &Output,
    changed: &[Rectangle<i32, Physical>],
    elements: &[OutputElement],
    damage_tracker: &mut OutputDamageTracker,
    (knows_age, keeps, kept): (&mut bool, &mut bool, &mut Option<(GlesTexture, OutputDamageTracker)>),
) -> Result<(), Box<dyn std::error::Error>> {
    // The buffer's age is known once it is bound. Mesa's software EGL, as
    // in an xrdp session, cannot tell it.
    let age = if *knows_age {
        drop(backend.bind()?);
        let age = backend.buffer_age();
        *knows_age = age.is_some();
        age
    } else {
        None
    };
    let scale = output.current_scale().fractional_scale();
    let whole = match age {
        Some(age) => Some(age),
        None if *keeps => draw_kept(backend, scale, kept, elements)
            .inspect_err(|err| tracing::warn!("each frame is drawn whole: {err}"))
            .err()
            .map(|_| {
                *keeps = false;
                0
            }),
        None => Some(0),
    };
    if let Some(age) = whole {
        let (renderer, mut framebuffer) = backend.bind()?;
        damage_tracker.render_output(renderer, &mut framebuffer, age, elements, CLEAR_COLOR)?;
    }
    backend.submit(Some(changed))?;
    Ok(())
}

/// The scale chosen for this display or for all in the configuration, else the host's own
/// for its windows.
fn chosen_scale(config: &crate::config::Config, host: f64) -> f64 {
    config.scale_of(OUTPUT_NAME).unwrap_or(host)
}

/// Gives the display a new size or scale, and fits what is on it: the bars are drawn again
/// and the windows moved to lie inside it, as on the other backends.
fn fit_display(state: &mut Nekoland, output: &Output, mode: Option<Mode>, scale: f64) {
    crate::text::set_picture_scale(scale);
    output.change_current_state(mode, None, Some(Scale::Fractional(scale)), None);
    smithay::desktop::layer_map_for_output(output).arrange();
    state.dock.drawn = None;
    state.menu_bar.drawn = None;
    state.fit_windows_to_display();
}

/// Draws a frame where the window's buffers cannot tell how old they are, as with Mesa's
/// software EGL: only what changed, into the texture `kept` that holds the last frame, which
/// is then copied across. Drawn straight into the window, the whole scene would be drawn
/// again each frame, glass and all, which a CPU drawing for the GPU spends most of its time on.
/// Fails where the renderer cannot copy from one to the other, before OpenGL ES 3.
fn draw_kept(
    backend: &mut WinitGraphicsBackend<GlesRenderer>,
    scale: f64,
    kept: &mut Option<(GlesTexture, OutputDamageTracker)>,
    elements: &[OutputElement],
) -> Result<(), Box<dyn std::error::Error>> {
    let size = backend.window_size();
    let buffer = Size::<i32, Buffer>::from((size.w, size.h));
    let fresh = kept.as_ref().is_none_or(|(texture, _)| texture.size() != buffer);
    if fresh {
        let texture = Offscreen::<GlesTexture>::create_buffer(backend.renderer(), Fourcc::Abgr8888, buffer)?;
        // Turned as the window's own buffer is, to be copied across row for row.
        *kept = Some((texture, OutputDamageTracker::new(size, scale, Transform::Flipped180)));
    }
    let (texture, tracker) = kept.as_mut().ok_or("no texture to keep the frame in")?;
    let drawn = {
        let renderer = backend.renderer();
        let mut target = renderer.bind(texture)?;
        tracker
            .render_output(renderer, &mut target, usize::from(!fresh), elements, CLEAR_COLOR)
            .map_err(|err| format!("{err:?}"))?;
        target
    };
    let whole = Rectangle::from_size(size);
    let (renderer, mut window) = backend.bind()?;
    // The window is swapped in the same GL context, which keeps the order; nothing to wait for.
    let _ = renderer.blit(&drawn, &mut window, whole, whole, TextureFilter::Nearest)?;
    Ok(())
}

/// The refresh rate, in millihertz, of the display the window is on, or of the fastest
/// display before the host says which that is.
// shortcut: on a host with displays of different rates the window may pace itself to the
// faster one until it is resized; follow the display it moves to if that ever matters.
fn refresh_rate(window: &Window) -> i32 {
    window
        .current_monitor()
        .and_then(|monitor| monitor.refresh_rate_millihertz())
        .or_else(|| window.available_monitors().filter_map(|monitor| monitor.refresh_rate_millihertz()).max())
        .filter(|&millihertz| millihertz > 0)
        .map_or(60_000, |millihertz| millihertz as i32)
}

fn frame_time(millihertz: i32) -> Duration {
    Duration::from_micros(1_000_000_000 / millihertz.max(1) as u64)
}

/// Puts the window over the whole of the X server's screen, which is what xrdp's client shows.
fn cover_screen(window: &Window) {
    let (right, bottom) = window
        .available_monitors()
        .fold((0, 0), |(right, bottom), monitor| {
            let (position, size) = (monitor.position(), monitor.size());
            (
                right.max(position.x + size.width as i32),
                bottom.max(position.y + size.height as i32),
            )
        });
    let size = PhysicalSize::new(right as u32, bottom as u32);
    if right > 0 && bottom > 0 && window.inner_size() != size {
        window.set_outer_position(PhysicalPosition::new(0, 0));
        let _ = window.request_inner_size(size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chosen_scale_prefers_display_then_global_then_host() {
        let mut config = crate::config::Config::default();
        assert!((chosen_scale(&config, 1.25) - 1.25).abs() < 1e-9);

        config.scale = Some(1.5);
        assert!((chosen_scale(&config, 1.25) - 1.5).abs() < 1e-9);

        config.display_scales.insert(OUTPUT_NAME.into(), 2.0);
        assert!((chosen_scale(&config, 1.25) - 2.0).abs() < 1e-9);

        // Out-of-range scales are rejected and fall back to host scale.
        config.display_scales.insert(OUTPUT_NAME.into(), 0.25);
        assert!((chosen_scale(&config, 1.25) - 1.25).abs() < 1e-9);

        config.display_scales.remove(OUTPUT_NAME);
        config.scale = Some(f64::NAN);
        assert!((chosen_scale(&config, 1.25) - 1.25).abs() < 1e-9);
    }

    #[test]
    fn frame_time_converts_millihertz_and_clamps_invalid_rates() {
        assert_eq!(frame_time(60_000), Duration::from_micros(16_666));
        assert_eq!(frame_time(120_000), Duration::from_micros(8_333));
        assert_eq!(frame_time(0), Duration::from_micros(1_000_000_000));
        assert_eq!(frame_time(-50), Duration::from_micros(1_000_000_000));
    }
}
