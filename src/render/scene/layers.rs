//! What lies over the windows and around them: floating windows, layer surfaces, the
//! shell's overlays, and popups.

use super::*;

/// What goes over the windows: the compositor's own overlays, windows on glass, and the
/// layers above the windows, less a top panel where the overview's bar takes its place.
pub(super) struct OnTop<'a> {
    pub(super) overlays: &'a [Overlay<'a>],
    /// Sprites, each group in front of the overlay at the place it names.
    pub(super) sprites: &'a [(usize, Vec<Placed<'a>>)],
    /// The applications' glass, behind every overlay.
    pub(super) backdrop: Option<&'a Backdrop<'a>>,
    pub(super) windows: &'a [Window],
    /// Windows drawn under the glass, whose menus and other popups go over it.
    pub(super) popups_of: &'a [Window],
    pub(super) without_top_panel: bool,
}

/// What goes over `under`, each overlay, window and surface the configuration names on
/// glass that shows `under` blurred.
pub(super) fn floating_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    mut glass: Option<&mut Glass>,
    under: &[SceneElement],
    on_top: &OnTop<'_>,
) -> Vec<SceneElement> {
    let OnTop {
        overlays,
        sprites,
        backdrop,
        windows,
        popups_of,
        without_top_panel,
    } = *on_top;
    let output_width = state
        .space
        .output_geometry(output)
        .map_or(i32::MAX, |geometry| geometry.size.w);
    let scale = output.current_scale().fractional_scale();
    let map = layer_map_for_output(output);
    let radius_of = |surface: &LayerSurface| state.config.glass.get(surface.namespace()).copied();
    let surfaces: Vec<LayerSurface> = ABOVE_WINDOWS
        .into_iter()
        .flat_map(|layer| map.layers_on(layer).rev())
        .filter(|surface| !(without_top_panel && is_top_panel(&map, surface)))
        .cloned()
        .collect();

    let output_loc = state
        .space
        .output_geometry(output)
        .map(|geometry| geometry.loc)
        .unwrap_or_default();
    let popups: Vec<(PopupKind, Point<i32, Logical>)> = popups_of
        .iter()
        .flat_map(|window| window_popups(state, window, output_loc))
        .collect();
    let areas = glass_areas(state, on_top, &map, &surfaces, &popups, output_loc, scale);
    if let (Some(glass), Some(mode)) = (glass.as_deref_mut(), output.current_mode()) {
        if !areas.is_empty() {
            if let Err(err) = glass.update(renderer, (mode.size, scale), &areas, under) {
                tracing::warn!("glass: {err}");
            }
        }
    }

    let mut elements = Vec::new();
    for (index, overlay) in overlays.iter().enumerate() {
        for (_, group) in sprites.iter().filter(|(before, _)| *before == index) {
            elements.extend(
                group
                    .iter()
                    .filter_map(|sprite| sprite.element(renderer, output_loc, scale))
                    .map(SceneElement::Sprite),
            );
        }
        elements.extend(overlay_elements(state, renderer, glass.as_deref_mut(), overlay, output_loc, scale));
    }
    crate::rounded::keep_overlay_shadows(output_loc, |id| overlays.iter().any(|overlay| overlay.id == id));
    if let Some(backdrop) = backdrop {
        let rect = Rectangle::new(backdrop.rect.loc - output_loc, backdrop.rect.size);
        elements.push(SceneElement::Solid(SolidColorRenderElement::from_buffer(
            backdrop.tint,
            rect.loc.to_physical_precise_round(scale),
            scale,
            backdrop.fade,
            Kind::Unspecified,
        )));
        elements.extend(
            glass
                .as_deref_mut()
                .and_then(|glass| {
                    glass.pane_with(backdrop.id.clone(), Tier::Menu, rect.to_physical_precise_round(scale), 0)
                })
                .map(|pane| SceneElement::Glass(pane.faded(backdrop.fade))),
        );
    }
    for window in windows {
        elements.extend(floating_window_elements(state, renderer, glass.as_deref_mut(), window, output_loc, scale));
    }
    // An input method's candidates follow the caret anywhere, so they go over everything here,
    // the Dock and the menu bar included; other popups stay among the windows.
    let mut in_front = Vec::new();
    for (popup, origin) in &popups {
        let elements = if matches!(popup, PopupKind::InputMethod(_)) {
            &mut in_front
        } else {
            &mut elements
        };
        elements.extend(popup_elements(state, renderer, glass.as_deref_mut(), popup, *origin, scale));
    }
    for surface in &surfaces {
        let geometry = map.layer_geometry(surface).unwrap_or_default();
        let radius = radius_of(surface);
        elements.extend(layer_surface_elements(renderer, glass.as_deref_mut(), surface, geometry, radius, output_width, scale));
    }
    in_front.extend(elements);
    in_front
}

/// A layer surface over the windows at `geometry`, on glass with corners of `radius` when
/// the configuration names it.
pub(super) fn layer_surface_elements(
    renderer: &mut GlesRenderer,
    glass: Option<&mut Glass>,
    surface: &LayerSurface,
    geometry: Rectangle<i32, Logical>,
    radius: Option<i32>,
    output_width: i32,
    scale: f64,
) -> Vec<SceneElement> {
    let mut elements: Vec<SceneElement> = AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
        surface,
        renderer,
        geometry.loc.to_physical_precise_round(scale),
        Scale::from(scale),
        1.0,
    )
    .into_iter()
    .map(SceneElement::Surface)
    .collect();
    if let Some(radius) = radius {
        // A bar across the whole output has no corners to round.
        let radius = if geometry.size.w >= output_width {
            0
        } else {
            radius
        };
        elements.extend(
            glass
                .and_then(|glass| {
                    glass.pane(
                        surface.wl_surface(),
                        Tier::Menu,
                        geometry.to_physical_precise_round(scale),
                        glass_pixels(radius, scale),
                    )
                })
                .map(SceneElement::Glass),
        );
    }
    elements
}

/// Where the glass goes over `under`, and what kind: behind the overlays that have it, the
/// applications' backdrop, the layer surfaces and windows the configuration names, and the
/// popups that have it.
pub(super) fn glass_areas(
    state: &Nekoland,
    on_top: &OnTop<'_>,
    map: &smithay::desktop::LayerMap,
    surfaces: &[LayerSurface],
    popups: &[(PopupKind, Point<i32, Logical>)],
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<(Tier, Rectangle<i32, Physical>)> {
    let radius_of = |surface: &LayerSurface| state.config.glass.get(surface.namespace()).copied();
    on_top
        .overlays
        .iter()
        .filter_map(|overlay| {
            let (tier, _) = overlay.glass?;
            let rect = Rectangle::new(overlay.rect.loc - output_loc, overlay.rect.size);
            Some((tier, rect.to_physical_precise_round(scale)))
        })
        .chain(on_top.backdrop.map(|backdrop| {
            let rect = Rectangle::new(backdrop.rect.loc - output_loc, backdrop.rect.size);
            (Tier::Menu, rect.to_physical_precise_round(scale))
        }))
        .chain(
            surfaces
                .iter()
                .filter(|surface| radius_of(surface).is_some())
                .map(|surface| {
                    let geometry = map.layer_geometry(surface).unwrap_or_default();
                    (Tier::Menu, geometry.to_physical_precise_round(scale))
                }),
        )
        .chain(
            on_top
                .windows
                .iter()
                .filter_map(|window| window_area(state, window, output_loc, scale))
                .map(|area| (Tier::Menu, area)),
        )
        .chain(
            popups
                .iter()
                .filter_map(|(popup, origin)| popup_glass_area(popup, *origin))
                .map(|(area, _)| (Tier::Menu, area.to_physical_precise_round(scale))),
        )
        .collect()
}

/// A radius in points as glass takes it: glass corners are drawn in pixels.
pub(super) fn glass_pixels(radius: i32, scale: f64) -> i32 {
    (f64::from(radius) * scale).round() as i32
}

/// An overlay's picture, zoomed while the applications, a notice or the dock's come in or go
/// out, the glass behind it, which goes with it, and a menu's or a panel's shadow.
pub(super) fn overlay_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    glass: Option<&mut Glass>,
    overlay: &Overlay<'_>,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    let mut elements = Vec::new();
    let rect =
        Rectangle::new(overlay.rect.loc - output_loc, overlay.rect.size).to_physical_precise_round(scale);
    // An overlay smaller than its picture shows as much of it as fits, from the top left.
    let fits = Size::from((
        overlay.rect.size.w.min(overlay.picture.size.w),
        overlay.rect.size.h.min(overlay.picture.size.h),
    ));
    let crop = (fits != overlay.picture.size).then_some(fits);
    let picture = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        rect.loc.to_f64(),
        &overlay.picture.buffer,
        Some(overlay.alpha * overlay.fade),
        crop.map(|size| Rectangle::from_size(size).to_f64()),
        crop,
        Kind::Unspecified,
    )
    .ok();
    // The applications come in and go out a little larger, around their middle; the
    // glass behind goes with them.
    let zoom = state
        .apps_zoom_of(overlay.id)
        .or_else(|| state.notice_zoom_of(overlay.id))
        .or_else(|| state.dock_zoom_of(overlay.id))
        .map(|zoom| (rect.loc + Point::from((rect.size.w / 2, rect.size.h / 2)), zoom));
    elements.extend(picture.map(|picture| match zoom {
        Some((pivot, zoom)) => {
            SceneElement::ZoomedPicture(RescaleRenderElement::from_element(picture, pivot, zoom))
        }
        None => SceneElement::Picture(picture),
    }));
    let (rect, grown) = match zoom {
        Some((pivot, zoom)) => (
            Rectangle::new(
                pivot + (rect.loc - pivot).to_f64().upscale(zoom).to_i32_round(),
                rect.size.to_f64().upscale(zoom).to_i32_round(),
            ),
            zoom,
        ),
        None => (rect, 1.0),
    };
    elements.extend(
        glass
            .zip(overlay.glass)
            .and_then(|(glass, (tier, radius))| {
                glass.pane_with(overlay.id.clone(), tier, rect, (f64::from(glass_pixels(radius, scale)) * grown).round() as i32)
            })
            .map(|pane| {
                let feather = state.notification_center_feather_of(overlay.id).map_or(0, |feather| glass_pixels(feather, scale));
                SceneElement::Glass(pane.faded(overlay.fade).feathered(feather as f32))
            }),
    );
    // Menus and panels cast a shadow, as the Mac's do; what zooms in is not one.
    if let (None, Some((Tier::Menu, radius))) = (zoom, overlay.glass) {
        let body = Rectangle::new(overlay.rect.loc - output_loc, overlay.rect.size);
        let strength = overlay.alpha * overlay.fade;
        elements.extend(crate::rounded::overlay_shadow(renderer, overlay.id, output_loc, body, radius, strength));
    }
    elements
}

/// A window the configuration puts on glass, over it: its title bar, its surfaces and the
/// glass behind them.
pub(super) fn floating_window_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    glass: Option<&mut Glass>,
    window: &Window,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    let mut elements = Vec::new();
    if let Some(pose) = state.window_pose(window) {
        elements.extend(state.agent_window_elements(renderer, window, pose, output_loc, scale));
    }
    // Before the window, which a bar over a title bar of the program's own covers.
    if let Some(pose) = state.window_pose(window).filter(crate::motion::Pose::is_still) {
        elements.extend(crate::frame::title_element(state, renderer, window, pose, output_loc, scale));
    }
    elements.extend(window_elements(state, renderer, window, output_loc, scale));
    let radius = state
        .config
        .glass
        .get(&app_id(window))
        .copied()
        .unwrap_or_default();
    if let Some(pose) = state.window_pose(window) {
        let area = pose_area(window, pose, output_loc, scale);
        elements.extend(
            glass
                .and_then(|glass| glass.pane_with(window_glass_id(window), Tier::Menu, area, glass_pixels(radius, scale)))
                .map(|pane| SceneElement::Glass(pane.faded(pose.alpha))),
        );
    }
    elements
}

/// A popup's surfaces over the window it is of, with its glass; a menu grows out of what
/// it was opened from, its glass with it.
pub(super) fn popup_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    glass: Option<&mut Glass>,
    popup: &PopupKind,
    origin: Point<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    let mut elements = Vec::new();
    // Input methods animate their own surfaces. Scaling them around the
    // padded popup's center pulls the candidates away from the caret.
    let pop = if state.config.animations && matches!(popup, PopupKind::Xdg(_)) {
        motion::popup_pop(popup.wl_surface())
    } else {
        None
    };
    let alpha = pop.map_or(1.0, |(_, alpha)| alpha);
    let pivot = popup_pivot(popup, Rectangle::new(origin, popup.geometry().size));
    let surfaces: Vec<SurfaceElement> = render_elements_from_surface_tree(
        renderer,
        popup.wl_surface(),
        (origin - popup.geometry().loc).to_physical_precise_round(scale),
        scale,
        alpha,
        Kind::Unspecified,
    );
    match pop {
        Some((factor, _)) => {
            let about: Point<i32, Physical> = pivot.to_physical_precise_round(scale);
            elements.extend(surfaces.into_iter().map(|surface| {
                let scaled = RescaleRenderElement::from_element(surface, about, factor);
                SceneElement::Thumbnail(RelocateRenderElement::from_element(
                    scaled,
                    Point::default(),
                    Relocate::Relative,
                ))
            }));
        }
        None => elements.extend(surfaces.into_iter().map(SceneElement::Surface)),
    }
    if let Some((area, radius)) = popup_glass_area(popup, origin) {
        let area = pop.map_or(area, |(factor, _)| motion::scaled_about(area, pivot, factor));
        elements.extend(
            glass
                .and_then(|glass| {
                    glass.pane(
                        popup.wl_surface(),
                        Tier::Menu,
                        area.to_physical_precise_round(scale),
                        glass_pixels(radius, scale),
                    )
                })
                // Input-method blur regions follow circular arcs drawn by the client.
                // Keep the compositor's continuous corners for menus.
                .map(|pane| if matches!(popup, PopupKind::InputMethod(_)) { pane.circular() } else { pane })
                .map(|pane| SceneElement::Glass(pane.faded(alpha * surface_alpha(popup.wl_surface())))),
        );
    }
    elements
}

/// A window's surfaces, with its popups, where it is drawn on the output.
pub(super) fn window_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    window: &Window,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    state
        .window_pose(window)
        .map(|pose| posed_elements(renderer, window, pose, output_loc, scale, true, None))
        .unwrap_or_default()
}

/// A window's surfaces where `pose` draws it: stretched from where the window is to there,
/// and as much there to see. Without its popups, they are left to go over the windows on
/// glass.
pub(super) fn posed_elements(
    renderer: &mut GlesRenderer,
    window: &Window,
    pose: Pose,
    output_loc: Point<i32, Logical>,
    scale: f64,
    with_popups: bool,
    rounding: Option<&crate::rounded::Rounding>,
) -> Vec<SceneElement> {
    let natural: Point<i32, Physical> =
        (pose.actual.loc - window.geometry().loc - output_loc).to_physical_precise_round(scale);
    let surfaces: Vec<SurfaceElement> = match window.toplevel().filter(|_| !with_popups) {
        Some(toplevel) => render_elements_from_surface_tree(
            renderer,
            toplevel.wl_surface(),
            natural,
            scale,
            pose.alpha,
            Kind::Unspecified,
        ),
        None => AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
            window,
            renderer,
            natural,
            Scale::from(scale),
            pose.alpha,
        ),
    };
    let (actual, shown) = (pose.actual, pose.shown);
    if shown == actual || actual.size.w <= 0 || actual.size.h <= 0 {
        return surfaces
            .into_iter()
            .map(|surface| match rounding {
                Some(rounding) => SceneElement::Rounded(rounding.apply(surface)),
                None => SceneElement::Surface(surface),
            })
            .collect();
    }
    let origin: Point<i32, Physical> = (actual.loc - output_loc).to_physical_precise_round(scale);
    let offset: Point<i32, Physical> = (shown.loc - actual.loc).to_physical_precise_round(scale);
    let factor = Scale::from((
        f64::from(shown.size.w) / f64::from(actual.size.w),
        f64::from(shown.size.h) / f64::from(actual.size.h),
    ));
    surfaces
        .into_iter()
        .map(|surface| match rounding {
            // Round as it is drawn, so its corners are as round however far it is stretched.
            Some(rounding) => {
                let scaled = RescaleRenderElement::from_element(rounding.apply(surface), origin, factor);
                let relocated = RelocateRenderElement::from_element(scaled, offset, Relocate::Relative);
                SceneElement::RoundedThumbnail(relocated)
            }
            None => {
                let scaled = RescaleRenderElement::from_element(surface, origin, factor);
                let relocated = RelocateRenderElement::from_element(scaled, offset, Relocate::Relative);
                SceneElement::Thumbnail(relocated)
            }
        })
        .collect()
}

/// A window's popups, frontmost first, each with where its window geometry starts on the output.
pub(super) fn window_popups(
    state: &Nekoland,
    window: &Window,
    output_loc: Point<i32, Logical>,
) -> Vec<(PopupKind, Point<i32, Logical>)> {
    let Some(toplevel) = window.toplevel() else {
        return Vec::new();
    };
    let location = state.space.element_location(window).unwrap_or_default();
    PopupManager::popups_for_surface(toplevel.wl_surface())
        .map(|(popup, offset)| (popup, location + offset - output_loc))
        .collect()
}

/// The corners of a GTK popover in Nekoland's look, as `popover > contents` has them:
/// libadwaita sets a menu's entries 6px in from its edge.
pub(super) const POPUP_RADIUS: i32 = crate::radius::around(crate::radius::INNER, 6);
/// GTK draws a popover's arrow inside its window geometry, as a band this deep on the side
/// toward what it points at.
pub(super) const GTK_TAIL_HEIGHT: i32 = 12;

/// The part of the output a menu's glass covers: its window geometry, less a GTK arrow's band.
/// How much a surface's program fades it through wp_alpha_modifier, which smithay applies to
/// what the surface draws; its glass goes with it.
pub(super) fn surface_alpha(surface: &WlSurface) -> f32 {
    with_states(surface, |states| {
        states
            .cached_state
            .get::<AlphaModifierSurfaceCachedState>()
            .current()
            .multiplier_f32()
            .unwrap_or(1.0)
    })
}

/// Where a popup's glass goes, and the radius of its corners: a menu's, or the blur an input
/// method asked for through ext-background-effect.
pub(super) fn popup_glass_area(popup: &PopupKind, origin: Point<i32, Logical>) -> Option<(Rectangle<i32, Logical>, i32)> {
    let xdg = match popup {
        PopupKind::Xdg(xdg) => xdg,
        PopupKind::InputMethod(_) => {
            let blur = crate::handlers::background_effect::blur_of(popup.wl_surface())?;
            let area = Rectangle::new(blur.area.loc + origin - popup.geometry().loc, blur.area.size);
            return Some((area, blur.radius));
        }
    };
    let mut area = Rectangle::new(origin, popup.geometry().size);
    // shortcut: a popover with an arrow is known by GTK's input region, which is the arrow and
    // the rounded contents rather than one rectangle; other toolkits drawing arrows would need
    // a way to say where their glass goes.
    let shaped = with_states(xdg.wl_surface(), |states| {
        states
            .cached_state
            .get::<SurfaceAttributes>()
            .current()
            .input_region
            .as_ref()
            .is_some_and(|region| region.rects.len() > 1)
    });
    if let (true, Some((geometry, anchor))) = (shaped, popup_placement(popup)) {
        if geometry.loc.y >= anchor.loc.y + anchor.size.h {
            area.loc.y += GTK_TAIL_HEIGHT;
            area.size.h -= GTK_TAIL_HEIGHT;
        } else if geometry.loc.y + geometry.size.h <= anchor.loc.y {
            area.size.h -= GTK_TAIL_HEIGHT;
        } else if geometry.loc.x >= anchor.loc.x + anchor.size.w {
            area.loc.x += GTK_TAIL_HEIGHT;
            area.size.w -= GTK_TAIL_HEIGHT;
        } else if geometry.loc.x + geometry.size.w <= anchor.loc.x {
            area.size.w -= GTK_TAIL_HEIGHT;
        }
    }
    (!area.is_empty()).then_some((area, POPUP_RADIUS))
}

/// Where a menu was put and what it was opened from, both from where its parent's window
/// geometry starts.
pub(super) fn popup_placement(popup: &PopupKind) -> Option<(Rectangle<i32, Logical>, Rectangle<i32, Logical>)> {
    let PopupKind::Xdg(xdg) = popup else {
        return None;
    };
    xdg.with_committed_state(|state| state.map(|state| (state.geometry, state.positioner.anchor_rect)))
}

/// The point of a menu, drawn over `rect`, nearest the middle of what it was opened from:
/// where it grows out of. Its own middle, when it does not say what that was.
pub(super) fn popup_pivot(popup: &PopupKind, rect: Rectangle<i32, Logical>) -> Point<i32, Logical> {
    let Some((geometry, anchor)) = popup_placement(popup) else {
        return rect.loc + Point::from((rect.size.w / 2, rect.size.h / 2));
    };
    let anchor_middle = anchor.loc + Point::from((anchor.size.w / 2, anchor.size.h / 2)) - geometry.loc;
    rect.loc
        + Point::from((
            anchor_middle.x.clamp(0, rect.size.w.max(0)),
            anchor_middle.y.clamp(0, rect.size.h.max(0)),
        ))
}
