//! What windows have behind and around them: the glass under each, what hides it, the
//! snap targets, and the areas they cover.

use super::*;

/// `windows`, front to back, each where it is drawn, over `backdrop` and on glass of what is
/// under it.
pub(super) fn windows_on_glass(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    mut glass: Option<&mut Glass>,
    windows: &[(Window, Pose)],
    backdrop: Vec<SceneElement>,
) -> Vec<SceneElement> {
    let output_loc = state
        .space
        .output_geometry(output)
        .map(|geometry| geometry.loc)
        .unwrap_or_default();
    let scale = output.current_scale().fractional_scale();
    let output_size = output.current_mode().map(|mode| mode.size);
    // Back to front while it is put together, each window added on top, and turned round once
    // at the end.
    let mut scene = backdrop;
    scene.reverse();
    let mut kept = Vec::new();
    // From the bottom up, so the glass of each one shows those under it, theirs included.
    for (window, pose) in windows.iter().rev() {
        // Where a window being dragged will go shows under it, over the rest.
        if state.snap.target.as_ref().is_some_and(|target| &target.window == window) {
            snap_target_elements(state, renderer, glass.as_deref_mut(), (output_loc, output_size, scale), &mut scene, &mut kept);
        }
        let (round, turning) = crate::windows::roundness(window);
        let corner = (f64::from(WINDOW_RADIUS) * round).round() as i32;
        // Corners a program draws square are cut here: still while they turn square, for a
        // window maximized as it grows.
        let rounding = (corner > 0 && state.cuts_corners(window))
            .then(|| {
                let radius = (f64::from(corner) * scale).round() as i32;
                // Where the window is, not where it is shown: its surfaces are put there and
                // then stretched. Under the compositor's bar the corners are the bar's, so
                // only the bottom ones are round.
                let body = Rectangle::new(
                    pose.actual.loc - output_loc,
                    pose.actual.size - crate::frame::trim(window),
                );
                let body = state.with_title(window, body).to_physical_precise_round(scale);
                crate::rounded::Rounding::new(renderer, radius, body, scale, turning)
            })
            .flatten();
        let mut elements =
            posed_elements(renderer, window, *pose, output_loc, scale, false, rounding.as_ref());
        // Agent cursor and border go directly above this window so foreground human windows occlude it.
        elements.splice(0..0, state.agent_window_elements(renderer, window, *pose, output_loc, scale));
        // In front of the window, which a bar over a title bar of the program's own covers.
        elements.splice(0..0, crate::frame::title_element(state, renderer, window, *pose, output_loc, scale));
        // Where the compositor draws the window's frame: around the window and the bar over it.
        let framed = state.shadow_radius(window, corner).map(|radius| {
            let body = Rectangle::new(
                pose.shown.loc - output_loc,
                pose.shown.size - crate::frame::trim(window),
            );
            (state.with_title(window, body), radius)
        });
        // A program not GTK's has only a line at its edge, as wide as GTK's own and grey as
        // it, lighter than what is around the window.
        let rim = framed.filter(|_| ![CONFIRM_APP_ID, LAUNCHER_APP_ID].contains(&app_id(window).as_str()));
        let (area, radius, covered) = window_glass_area(window, *pose, (rim, framed, corner), output_loc, scale);
        let area = area.filter(|area| !area.is_empty());
        if let (Some(glass), Some(area), Some(size)) = (glass.as_deref_mut(), area, output_size) {
            let id = window_glass_id(window);
            let shown = area.subtract_rects(covered.into_iter().filter(|part| !part.is_empty()));
            if let Err(err) = glass.update_window(renderer, id.clone(), (size, scale), &shown, &scene) {
                tracing::warn!("glass: {err}");
            }
            elements.extend(
                glass
                    .window_pane(id.clone(), area, radius)
                    // An edge round as the corners the compositor cuts, past them all along.
                    .map(|pane| if rim.is_some() { pane.circular().outline() } else { pane })
                    .map(|pane| SceneElement::Glass(pane.only(&shown).faded(pose.alpha).reshaped(turning))),
            );
            kept.push(id);
        }
        if let Some((body, radius)) = framed {
            let focused = state.focused_window().as_ref() == Some(window);
            elements.extend(crate::rounded::shadow(
                renderer,
                window,
                output_loc,
                body,
                radius,
                pose.alpha,
                focused,
            ));
        }
        scene.extend(elements.into_iter().rev());
    }
    if let Some(glass) = glass {
        // A window on its way into the Dock keeps the glass of what is under where it was.
        for genie in state.dock_genies() {
            let shown = genie_shown(state, &genie.window, genie.from);
            let (Some((area, _)), Some(size)) =
                (genie_glass(state, &genie.window, shown, output_loc, scale), output_size)
            else {
                continue;
            };
            let id = window_glass_id(&genie.window);
            if let Err(err) = glass.update_window(renderer, id.clone(), (size, scale), &[area], &scene) {
                tracing::warn!("glass: {err}");
            }
            kept.push(id);
        }
        glass.keep_windows(&kept);
    }
    scene.reverse();
    scene
}

/// Where a window being dragged will go, added on top of `scene`, back to front: on glass of
/// what is under it, whose id is put in `kept`, with the window's picture when it is of the
/// size it will be. The output is given by its place, its size in pixels and its scale.
pub(super) fn snap_target_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    glass: Option<&mut Glass>,
    (output_loc, output_size, scale): (Point<i32, Logical>, Option<Size<i32, Physical>>, f64),
    scene: &mut Vec<SceneElement>,
    kept: &mut Vec<Id>,
) {
    let Some(target) = state.snap.target.as_ref() else {
        return;
    };
    let area = Rectangle::new(target.rect.loc - output_loc, target.rect.size)
        .to_physical_precise_round(scale);
    if let (Some(glass), Some(size)) = (glass, output_size) {
        let id = state.snap.id.clone();
        if let Err(err) = glass.update_window(renderer, id, (size, scale), &[area], &*scene) {
            tracing::warn!("glass: {err}");
        }
        let radius = (f64::from(WINDOW_RADIUS) * scale).round() as i32;
        scene.extend(glass.window_pane(state.snap.id.clone(), area, radius).map(SceneElement::Glass));
        kept.push(state.snap.id.clone());
    }
    scene.extend(
        state
            .snap
            .picture
            .as_ref()
            .filter(|(size, ..)| *size == target.rect.size)
            .and_then(|(_, _, picture)| {
                MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    area.loc.to_f64(),
                    &picture.buffer,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                )
                .ok()
            })
            .map(SceneElement::Picture),
    );
}

/// Where a window's glass goes, in pixels, the radius of its corners, and the parts of it its
/// body covers, where only what shows is blurred and drawn. It is worked out from the line at
/// the edge of a program not GTK's, the frame the compositor draws, and the window's corner.
pub(super) fn window_glass_area(
    window: &Window,
    pose: Pose,
    (rim, framed, corner): (Option<(Rectangle<i32, Logical>, i32)>, Option<(Rectangle<i32, Logical>, i32)>, i32),
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> (Option<Rectangle<i32, Physical>>, i32, Vec<Rectangle<i32, Physical>>) {
    match rim {
        Some((body, radius)) => {
            let body = body.to_physical_precise_round(scale);
            let outer = Rectangle::new(
                body.loc - Point::from((RIM, RIM)),
                body.size + Size::from((2 * RIM, 2 * RIM)),
            );
            let corner = (f64::from(radius) * scale).round() as i32;
            // All of the body but its corners, the compositor cuts them; none while it fades.
            let covered = if pose.alpha < 1.0 {
                Vec::new()
            } else {
                vec![
                    Rectangle::new(
                        body.loc + Point::from((corner, 0)),
                        body.size - Size::from((2 * corner, 0)),
                    ),
                    Rectangle::new(
                        body.loc + Point::from((0, corner)),
                        body.size - Size::from((0, 2 * corner)),
                    ),
                ]
            };
            (Some(outer), corner + RIM, covered)
        }
        None => {
            // An X11 program's menus and tooltips are mostly transparent shadow margin,
            // which glass would blur: X11 gives no way to tell their shadow from their
            // body, and they draw their own background anyway.
            let area = (is_managed(window) && !is_x11_drawing_own_frame(window))
                .then(|| pose_area(window, pose, output_loc, scale));
            let radius = framed.map_or(corner, |(_, radius)| radius);
            // Nor behind one that covers all of it, which would never show.
            let area = area.filter(|_| !hides_glass(window, pose, radius));
            let covered = opaque_area(window, pose, output_loc, scale);
            (area, (f64::from(radius) * scale).round() as i32, covered)
        }
    }
}

/// Whether a Wayland window drawn as `pose` is opaque wherever its glass would show, which
/// is then never seen: the opaque region it gives covers all of it but its corners, `radius`
/// round, which GTK leaves out. Not while it fades, nor when it is drawn larger than it is,
/// with corners rounder than the glass's.
pub(super) fn hides_glass(window: &Window, pose: Pose, radius: i32) -> bool {
    let (actual, shown) = (pose.actual.size, pose.shown.size);
    if pose.alpha < 1.0 || shown.w <= 0 || shown.h <= 0 {
        return false;
    }
    // The corners in the surface's own points, smaller as it is drawn larger: left out to
    // be safe.
    let (corner_w, corner_h) = (radius * actual.w / shown.w, radius * actual.h / shown.h);
    if actual.w <= 2 * corner_w || actual.h <= 2 * corner_h {
        return false;
    }
    let body = Rectangle::new(window.geometry().loc, actual);
    let without_corners = [
        Rectangle::new(
            body.loc + Point::from((corner_w, 0)),
            body.size - Size::from((2 * corner_w, 0)),
        ),
        Rectangle::new(
            body.loc + Point::from((0, corner_h)),
            body.size - Size::from((0, 2 * corner_h)),
        ),
    ];
    opaque_region(window)
        .is_some_and(|opaque| Rectangle::subtract_rects_many(without_corners, opaque).is_empty())
}

/// Where a Wayland window drawn as `pose` says it is opaque, on the output, rounded inward;
/// nothing while it fades or is drawn at another size than its own.
pub(super) fn opaque_area(
    window: &Window,
    pose: Pose,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<Rectangle<i32, Physical>> {
    if pose.alpha < 1.0 || pose.shown.size != pose.actual.size {
        return Vec::new();
    }
    // Put as `pose_area` puts the surface.
    let surface: Point<i32, Physical> =
        (pose.shown.loc - window.geometry().loc - output_loc).to_physical_precise_round(scale);
    opaque_region(window)
        .unwrap_or_default()
        .into_iter()
        .map(|part| {
            let part = part.to_f64().to_physical(scale);
            Rectangle::from_extremities(
                surface + part.loc.to_i32_ceil(),
                surface + (part.loc + part.size.to_point()).to_i32_floor(),
            )
        })
        .collect()
}

/// The opaque region a Wayland window's surface gave, in its own points.
pub(super) fn opaque_region(window: &Window) -> Option<Vec<Rectangle<i32, Logical>>> {
    let toplevel = window.toplevel()?;
    with_states(toplevel.wl_surface(), |states| {
        let surface = states.data_map.get::<RendererSurfaceStateUserData>()?;
        let surface = surface.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        surface.opaque_regions().map(<[_]>::to_vec)
    })
}

/// How opaque the white of the box choosing desktop items is, inside and at its edge. The
/// design page in Settings shows them as `.nk-band`.
pub(crate) const BAND_FILL_ALPHA: f32 = 0.15;
pub(crate) const BAND_EDGE_ALPHA: f32 = 0.6;

/// The four sides of a line width thick just inside outer: top, bottom, left, right.
pub(super) fn outline_sides(outer: Rectangle<i32, Logical>, width: i32) -> [Rectangle<i32, Logical>; 4] {
    [
        Rectangle::new(outer.loc, Size::from((outer.size.w, width))),
        Rectangle::new(
            outer.loc + Point::from((0, outer.size.h - width)),
            Size::from((outer.size.w, width)),
        ),
        Rectangle::new(outer.loc, Size::from((width, outer.size.h))),
        Rectangle::new(
            outer.loc + Point::from((outer.size.w - width, 0)),
            Size::from((width, outer.size.h)),
        ),
    ]
}

/// The part of the output a window is drawn over, without its shadow.
pub(super) fn window_area(
    state: &Nekoland,
    window: &Window,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Option<Rectangle<i32, Physical>> {
    state.window_pose(window).map(|pose| pose_area(window, pose, output_loc, scale))
}

pub(super) fn pose_area(
    window: &Window,
    pose: Pose,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Rectangle<i32, Physical> {
    // Rounded from where the window's surface is put, as its pixels are: rounded from the
    // body, it lies half a pixel off them one way or the other at a fractional scale, as the
    // window moves, and its edge shows past the window's own or not.
    let margin = window.geometry().loc;
    let surface: Point<i32, Physical> =
        (pose.shown.loc - margin - output_loc).to_physical_precise_round(scale);
    let body = surface + margin.to_physical_precise_round(scale);
    Rectangle::new(body, pose.shown.size.to_physical_precise_round(scale))
}

/// What a window's glass goes by from frame to frame: the window keeps it.
pub(super) fn window_glass_id(window: &Window) -> Id {
    window.user_data().get_or_insert(Id::new).clone()
}

pub(super) fn is_top_panel(map: &smithay::desktop::LayerMap, surface: &LayerSurface) -> bool {
    let geometry = map.layer_geometry(surface).unwrap_or_default();
    geometry.loc.y == 0 && geometry.size.h <= TOP_PANEL_MAX_HEIGHT
}

/// The surfaces of some layers, front to back.
pub(super) fn layer_elements(renderer: &mut GlesRenderer, output: &Output, layers: &[Layer]) -> Vec<SceneElement> {
    layer_elements_where(renderer, output, layers, |_| true)
}

/// The surfaces of some layers that `keep` keeps, front to back.
pub(super) fn layer_elements_where(
    renderer: &mut GlesRenderer,
    output: &Output,
    layers: &[Layer],
    keep: impl Fn(&LayerSurface) -> bool,
) -> Vec<SceneElement> {
    let scale = output.current_scale().fractional_scale();
    let map = layer_map_for_output(output);
    layers
        .iter()
        .flat_map(|layer| map.layers_on(*layer).rev())
        .filter(|surface| keep(surface))
        .flat_map(|surface| {
            let location = map.layer_geometry(surface).unwrap_or_default().loc;
            AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
                surface,
                renderer,
                location.to_physical_precise_round(scale),
                Scale::from(scale),
                1.0,
            )
        })
        .map(SceneElement::Surface)
        .collect()
}
