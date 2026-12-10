//! The displays that are connected: their modes, scale and depth, where each lies, and
//! the settings applied to them.

use super::*;

/// Sets up the displays plugged in since the last look, and lets go of those unplugged.
pub(super) fn rescan(udev: &mut Udev, state: &mut Nekoland) -> std::io::Result<()> {
    let mut changed = false;
    for event in udev.scanner.scan_connectors(udev.manager.device())? {
        match event {
            DrmScanEvent::Connected {
                connector,
                crtc: Some(crtc),
            } => match connect(udev, state, &connector, crtc) {
                Ok(()) => changed = true,
                Err(err) => warn!("{err}"),
            },
            DrmScanEvent::Disconnected { crtc: Some(crtc), .. } => {
                disconnect(udev, state, crtc);
                changed = true;
            }
            _ => {}
        }
    }
    if changed {
        state.night_shift_available = !udev.gamma.is_empty();
        lay_out_outputs(udev, state);
        state.tell_surfaces_the_scale();
        state.dock.drawn = None;
        state.menu_bar.drawn = None;
        state.fit_windows_to_display();
    }
    Ok(())
}

/// Sets a display up at the mode and scale the settings ask for, to the right of the others.
pub(super) fn connect(udev: &mut Udev, state: &Nekoland, connector: &connector::Info, crtc: crtc::Handle) -> Result<(), String> {
    let name = format!("{}-{}", connector.interface().as_str(), connector.interface_id());
    let modes = connector.modes();
    let drm_mode = choose_mode(&name, modes, &state.config, None).ok_or_else(|| format!("{name} has no modes"))?;
    let mode = Mode::from(drm_mode);
    let (width_mm, height_mm) = connector.size().unwrap_or((0, 0));

    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (width_mm as i32, height_mm as i32).into(),
            subpixel: connector.subpixel().into(),
            make: "Unknown".into(),
            model: "Unknown".into(),
            serial_number: "Unknown".into(),
        },
    );
    for mode in modes {
        output.add_mode(Mode::from(*mode));
    }

    let scale = chosen_scale(&state.config, &name, mode, (width_mm, height_mm));
    info!("{name}: scale {scale}");
    // What Settings offers as the default, whichever mode the settings set now.
    output.set_preferred(preferred_mode(modes).map_or(mode, Mode::from));
    // Where it goes, and whether it is shown at all, is the layout's.
    output.change_current_state(
        Some(mode),
        Some(state.config.rotation_of(&name).transform()),
        Some(Scale::Fractional(scale)),
        None,
    );

    let surface = udev
        .manager
        .lock()
        .initialize_output::<GlesRenderer, SceneElement>(
            crtc,
            drm_mode,
            &[connector.handle()],
            &output,
            None,
            &mut udev.renderer,
            &DrmOutputRenderElements::default(),
        )
        .map_err(|err| format!("could not set up {name}: {err}"))?;
    info!("{name}: {}x{}", mode.size.w, mode.size.h);
    match udev.manager.device().get_crtc(crtc) {
        Ok(info) if info.gamma_length() > 1 => {
            udev.gamma.insert(crtc, info.gamma_length());
        }
        Ok(_) => {}
        Err(err) => warn!("{name}: no gamma: {err}"),
    }
    if !udev.glass_too_slow {
        match Glass::new(&mut udev.renderer) {
            Ok(glass) => {
                udev.glass.insert(crtc, glass);
            }
            Err(err) => warn!("no glass: {err}"),
        }
    }
    let render_formats = udev.renderer.egl_context().dmabuf_render_formats();
    let ten_bit = surface.with_compositor(|compositor| {
        compositor.surface().planes().primary.iter().any(|plane| {
            TEN_BIT.iter().any(|code| {
                plane.formats.iter().any(|format| format.code == *code)
                    && render_formats.iter().any(|format| format.code == *code)
            })
        })
    });
    let variable_refresh = surface
        .with_compositor(|compositor| compositor.vrr_supported(connector.handle()))
        .is_ok_and(|support| support != VrrSupport::NotSupported);
    output.user_data().insert_if_missing(|| Abilities { ten_bit, variable_refresh });
    udev.surfaces.insert(crtc, (surface, output));
    udev.displays.insert(crtc, (connector.handle(), modes.to_vec(), (width_mm, height_mm)));
    apply_colour_depth_and_refresh(udev, &state.config, crtc);
    Ok(())
}

/// Sends a display its colours at the depth the settings ask for, and lets its refresh follow
/// the frames if they ask for it and it can; a depth the display or the card cannot take is
/// left as it was.
pub(super) fn apply_colour_depth_and_refresh(udev: &Udev, config: &Config, crtc: crtc::Handle) {
    let (Some((surface, output)), Some((connector, _, _))) = (udev.surfaces.get(&crtc), udev.displays.get(&crtc)) else {
        return;
    };
    let name = output.name();
    let depth = config.color_depth_of(&name);
    let wanted = if depth >= 10 { TEN_BIT } else { EIGHT_BIT };
    let render_formats = udev.renderer.egl_context().dmabuf_render_formats();
    let allocator = udev.manager.allocator().clone();
    let variable_refresh = config.variable_refresh_of(&name);
    surface.with_compositor(|compositor| {
        if !wanted.contains(&compositor.format()) {
            let set = wanted.iter().find_map(|code| {
                let modifiers = render_formats.iter().filter(|format| format.code == *code).map(|format| format.modifier);
                compositor
                    .set_format(allocator.clone(), *code, modifiers)
                    .inspect_err(|err| warn!("{name}: no {code} framebuffer: {err}"))
                    .ok()
                    .map(|()| *code)
            });
            match set {
                Some(code) => info!("{name}: {depth}-bit colour ({code})"),
                None => warn!("{name}: kept {} for {depth}-bit colour", compositor.format()),
            }
        }
        let supported = compositor.vrr_supported(*connector).is_ok_and(|support| support != VrrSupport::NotSupported);
        if supported && compositor.vrr_enabled() != variable_refresh {
            if let Err(err) = compositor.use_vrr(variable_refresh) {
                warn!("{name}: could not set variable refresh: {err}");
            }
        }
    });
    // Intel's and AMD's links carry no more bits than this lets them, whatever the framebuffer
    // holds; NVIDIA's has no such property and follows the framebuffer.
    if let Err(err) = set_max_bpc(udev.manager.device(), *connector, depth) {
        tracing::debug!("{name}: max bpc: {err}");
    }
}

/// Sets a connector's `max bpc`, held to the range it takes; an error for one that has none.
pub(super) fn set_max_bpc(
    device: &impl smithay::reexports::drm::control::Device,
    connector: connector::Handle,
    depth: u32,
) -> Result<(), String> {
    use smithay::reexports::drm::control::property::ValueType;
    let properties = device.get_properties(connector).map_err(|err| err.to_string())?;
    let (handles, values) = properties.as_props_and_values();
    let (handle, info, current) = handles
        .iter()
        .zip(values)
        .find_map(|(handle, value)| {
            let info = device.get_property(*handle).ok()?;
            (info.name().to_bytes() == b"max bpc").then_some((*handle, info, *value))
        })
        .ok_or("no max bpc property")?;
    let wanted = match info.value_type() {
        ValueType::UnsignedRange(least, most) => u64::from(depth).clamp(least, most),
        _ => u64::from(depth),
    };
    if wanted == current {
        return Ok(());
    }
    device.set_property(connector, handle, wanted).map_err(|err| err.to_string())
}

/// Lets go of an unplugged display; its windows are fitted to the displays left.
pub(super) fn disconnect(udev: &mut Udev, state: &mut Nekoland, crtc: crtc::Handle) {
    if let Some((_, output)) = udev.surfaces.remove(&crtc) {
        info!("{}: unplugged", output.name());
        state.space.unmap_output(&output);
        state.stop_screencopy(&output);
        state.connected_outputs.retain(|connected| *connected != output);
    }
    if let Some(global) = udev.globals.remove(&crtc) {
        state.display_handle.remove_global::<Nekoland>(global);
    }
    udev.displays.remove(&crtc);
    udev.glass.remove(&crtc);
    udev.gamma.remove(&crtc);
    udev.ramps.remove(&crtc);
    udev.filters.remove(&crtc);
    udev.dark.remove(&crtc);
    udev.pending.remove(&crtc);
}

/// The mode the settings ask for, at its fastest rate unless they name one; the display's
/// preferred mode otherwise. While a Sunshine client streams, `stream` is its size and rate,
/// and the mode nearest it is chosen instead.
pub(super) fn choose_mode(
    name: &str,
    modes: &[DrmMode],
    config: &Config,
    stream: Option<((u16, u16), Option<u32>)>,
) -> Option<DrmMode> {
    if let Some((wanted, rate)) = stream {
        let sizes: Vec<(u16, u16)> = modes.iter().map(DrmMode::size).collect();
        let size = nearest_size(&sizes, wanted)?;
        let of_size = || modes.iter().filter(move |mode| mode.size() == size);
        // As fast as the client shows, else as fast as the display goes.
        return of_size()
            .filter(|mode| rate.is_none_or(|rate| mode.vrefresh() <= rate))
            .max_by_key(|mode| mode.vrefresh())
            .or_else(|| of_size().max_by_key(|mode| mode.vrefresh()))
            .copied();
    }
    let configured = config.wanted_mode(name).and_then(|(size, rate)| {
        let found = modes
            .iter()
            .filter(|mode| mode.size() == size && rate.is_none_or(|rate| mode.vrefresh() == rate))
            .max_by_key(|mode| mode.vrefresh());
        if found.is_none() {
            warn!("{name} has no {} mode", config.mode.as_deref().unwrap_or_default());
        }
        found
    });
    configured.copied().or_else(|| preferred_mode(modes))
}

/// The size of a display's nearest to a client's screen: its own, else the smallest that holds
/// it, which Sunshine scales down sharply, else the largest the display has.
pub(super) fn nearest_size(sizes: &[(u16, u16)], wanted: (u16, u16)) -> Option<(u16, u16)> {
    let area = |(width, height): (u16, u16)| u32::from(width) * u32::from(height);
    sizes
        .iter()
        .copied()
        .filter(|&(width, height)| width >= wanted.0 && height >= wanted.1)
        .min_by_key(|&size| area(size))
        .or_else(|| sizes.iter().copied().max_by_key(|&size| area(size)))
}

/// The display's preferred size at its fastest rate: a display's EDID prefers 60 Hz even
/// where it runs at 120 or more, and every animation then gets half its frames.
pub(super) fn preferred_mode(modes: &[DrmMode]) -> Option<DrmMode> {
    let preferred = modes.iter().find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED));
    preferred
        .and_then(|preferred| {
            modes
                .iter()
                .filter(|mode| mode.size() == preferred.size() && !mode.flags().contains(ModeFlags::INTERLACE))
                .max_by_key(|mode| mode.vrefresh())
        })
        .or(preferred)
        .or_else(|| modes.first())
        .copied()
}

pub(super) fn chosen_scale(config: &Config, name: &str, mode: Mode, (width_mm, height_mm): (u32, u32)) -> f64 {
    config.scale_of(name).unwrap_or_else(|| density_scale(mode.size.w, mode.size.h, width_mm, height_mm))
}

/// The settings the outputs are set up from, to tell when they change.
pub(super) struct DisplaySettings {
    pub(super) stream: Option<((u16, u16), Option<u32>)>,
    pub(super) mode: Option<String>,
    pub(super) display_modes: BTreeMap<String, String>,
    pub(super) scale: Option<f64>,
    pub(super) display_scales: BTreeMap<String, f64>,
    pub(super) rotation: Rotation,
    pub(super) display_rotations: BTreeMap<String, Rotation>,
    pub(super) color_depth: u32,
    pub(super) display_color_depths: BTreeMap<String, u32>,
    pub(super) variable_refresh: bool,
    pub(super) display_variable_refresh: BTreeMap<String, bool>,
    pub(super) display_positions: BTreeMap<String, [i32; 2]>,
    pub(super) display_order: Vec<String>,
    pub(super) projection: Projection,
}

impl DisplaySettings {
    pub(super) fn of(config: &Config, stream: Option<((u16, u16), Option<u32>)>) -> Self {
        Self {
            stream,
            mode: config.mode.clone(),
            display_modes: config.display_modes.clone(),
            scale: config.scale,
            display_scales: config.display_scales.clone(),
            rotation: config.rotation,
            display_rotations: config.display_rotations.clone(),
            color_depth: config.color_depth,
            display_color_depths: config.display_color_depths.clone(),
            variable_refresh: config.variable_refresh,
            display_variable_refresh: config.display_variable_refresh.clone(),
            display_positions: config.display_positions.clone(),
            display_order: config.display_order.clone(),
            projection: config.projection(),
        }
    }

    /// Whether the settings are still these, compared in place: it is asked at every frame.
    pub(super) fn holds(&self, config: &Config, stream: Option<((u16, u16), Option<u32>)>) -> bool {
        self.stream == stream
            && self.mode == config.mode
            && self.display_modes == config.display_modes
            && self.scale == config.scale
            && self.display_scales == config.display_scales
            && self.rotation == config.rotation
            && self.display_rotations == config.display_rotations
            && self.color_depth == config.color_depth
            && self.display_color_depths == config.display_color_depths
            && self.variable_refresh == config.variable_refresh
            && self.display_variable_refresh == config.display_variable_refresh
            && self.display_positions == config.display_positions
            && self.display_order == config.display_order
            && self.projection == config.projection()
    }
}

/// An output's size in points, as its mode, scale and rotation make it, mapped or not.
pub fn logical_size(output: &Output) -> Size<i32, Logical> {
    let mode = output.current_mode().map_or_else(Size::default, |mode| mode.size);
    let size = output.current_transform().transform_size(mode);
    size.to_f64().to_logical(output.current_scale().fractional_scale()).to_i32_round()
}

/// Lights the displays the projection shows and puts them where the settings say, or side by
/// side in the order they name; the first shown is the main display everything else follows.
/// Those it leaves dark are taken off the desktop, and from the programs.
pub(super) fn lay_out_outputs(udev: &mut Udev, state: &mut Nekoland) {
    let outputs = ordered_outputs(udev, &state.config);
    let projection = state.config.projection();
    let mut places: Vec<(Output, Point<i32, Logical>)> = Vec::new();
    let mut right = 0;
    for (_, output, shown) in &outputs {
        if !shown {
            continue;
        }
        let place: Point<i32, Logical> = match projection {
            Projection::Duplicate => (0, 0).into(),
            _ => state.config.display_positions.get(&output.name()).map_or_else(|| (right, 0).into(), |&[x, y]| (x, y).into()),
        };
        right = right.max(place.x + logical_size(output).w);
        places.push((output.clone(), place));
    }
    // The desktop starts at the top left of the displays, wherever they were put.
    let origin = places.iter().fold(None, |least: Option<Point<i32, Logical>>, (_, place)| {
        Some(least.map_or(*place, |least| (least.x.min(place.x), least.y.min(place.y)).into()))
    });

    for (_, output, _) in &outputs {
        state.space.unmap_output(output);
    }
    for (crtc, output, _) in &outputs {
        let place = places.iter().find(|(placed, _)| placed == output).map(|(_, place)| *place - origin.unwrap_or_default());
        match place {
            Some(place) => {
                output.change_current_state(None, None, None, Some(place));
                state.space.map_output(output, place);
                udev.globals
                    .entry(*crtc)
                    .or_insert_with(|| output.create_global::<Nekoland>(&state.display_handle));
            }
            None => {
                state.stop_screencopy(output);
                if let Some(global) = udev.globals.remove(crtc) {
                    state.display_handle.remove_global::<Nekoland>(global);
                }
            }
        }
    }
    state.connected_outputs = outputs.into_iter().map(|(_, output, _)| output).collect();
    // The menu bar's and the Dock's pictures are drawn for the main display.
    if let Some((main, _)) = places.first() {
        crate::text::set_picture_scale(main.current_scale().fractional_scale());
    }
}

/// The outputs in the order the settings give them, each with whether the projection shows
/// it; the first shown is the main display.
pub(super) fn ordered_outputs(udev: &Udev, config: &Config) -> Vec<(crtc::Handle, Output, bool)> {
    let mut outputs: Vec<(crtc::Handle, Output)> =
        udev.surfaces.iter().map(|(crtc, (_, output))| (*crtc, output.clone())).collect();
    let order = |output: &Output| config.display_order.iter().position(|name| *name == output.name());
    outputs.sort_by_key(|(_, output)| (order(output).unwrap_or(usize::MAX), output.name()));
    let projection = config.projection();
    let count = outputs.len();
    outputs
        .into_iter()
        .enumerate()
        .map(|(index, (crtc, output))| {
            let shown = match projection {
                _ if count < 2 => true,
                Projection::MainOnly => index == 0,
                Projection::SecondOnly => index > 0,
                Projection::Extend | Projection::Duplicate => true,
            };
            (crtc, output, shown)
        })
        .collect()
}

/// Sets every output to the mode, scale and rotation the settings now ask for, lays the
/// outputs out side by side again, and fits the windows to them.
pub(super) fn apply_display_settings(udev: &mut Udev, state: &mut Nekoland) {
    if udev.unset_tried.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
        return;
    }
    // What Sunshine captures is the main display.
    let main = ordered_outputs(udev, &state.config)
        .into_iter()
        .find(|(_, _, shown)| *shown)
        .map(|(crtc, _, _)| crtc);
    for (crtc, (surface, output)) in &mut udev.surfaces {
        let Some((_, modes, size_mm)) = udev.displays.get(crtc) else {
            continue;
        };
        let stream = state.stream_mode.filter(|_| main == Some(*crtc));
        let Some(drm_mode) = choose_mode(&output.name(), modes, &state.config, stream) else {
            continue;
        };
        let mode = Mode::from(drm_mode);
        if output.current_mode() != Some(mode) {
            let elements = DrmOutputRenderElements::<GlesRenderer, SceneElement>::default();
            if let Err(err) = surface.use_mode(drm_mode, &mut udev.renderer, &elements) {
                warn!("{}: could not change the mode: {err}", output.name());
                continue;
            }
            // A mode the display no longer offers was kept only while it still showed it.
            if let Some(old) = output
                .current_mode()
                .filter(|old| !modes.iter().any(|offered| Mode::from(*offered) == *old))
            {
                output.delete_mode(old);
            }
            info!("{}: {}x{}", output.name(), mode.size.w, mode.size.h);
        }
        let scale = chosen_scale(&state.config, &output.name(), mode, *size_mm);
        output.change_current_state(
            Some(mode),
            Some(state.config.rotation_of(&output.name()).transform()),
            Some(Scale::Fractional(scale)),
            None,
        );
        smithay::desktop::layer_map_for_output(output).arrange();
    }
    // An output left without a mode is set up again at a frame a second on.
    let all_set = udev.surfaces.values().all(|(_, output)| output.current_mode().is_some());
    udev.applied = all_set.then(|| DisplaySettings::of(&state.config, state.stream_mode));
    udev.unset_tried = (!all_set).then(Instant::now);
    let crtcs: Vec<crtc::Handle> = udev.surfaces.keys().copied().collect();
    for crtc in crtcs {
        apply_colour_depth_and_refresh(udev, &state.config, crtc);
    }
    lay_out_outputs(udev, state);
    state.tell_surfaces_the_scale();
    state.dock.drawn = None;
    state.menu_bar.drawn = None;
    state.fit_windows_to_display();
}

/// Reads the displays' modes again, and where they changed sets the displays up from the
/// settings again: without a mode set, each takes its new preferred one.
pub(super) fn reprobe_modes(udev: &mut Udev, state: &mut Nekoland) {
    let mut changed = false;
    for (crtc, (connector, modes, _)) in &mut udev.displays {
        let Ok(info) = udev.manager.device().get_connector(*connector, true) else {
            continue;
        };
        if info.modes().is_empty() || info.modes() == modes.as_slice() {
            continue;
        }
        if let Some((_, output)) = udev.surfaces.get(crtc) {
            // The display shows its current mode until another is set, so the output keeps it:
            // without one it would have no place, if the new mode cannot be set.
            let current = output.current_mode();
            for mode in modes.iter() {
                if Some(Mode::from(*mode)) != current {
                    output.delete_mode(Mode::from(*mode));
                }
            }
            for mode in info.modes() {
                output.add_mode(Mode::from(*mode));
            }
            if let Some(preferred) = preferred_mode(info.modes()) {
                output.set_preferred(Mode::from(preferred));
            }
        }
        *modes = info.modes().to_vec();
        changed = true;
    }
    if changed {
        apply_display_settings(udev, state);
    }
}
