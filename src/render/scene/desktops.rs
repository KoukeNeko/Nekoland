//! The overview's scene: the windows spread out, the bar of desktops with their
//! thumbnails, and the menu bar and the Dock sliding away.

use super::*;

/// The overview: the desktops' bar and the dock, then the windows spread apart, named, over a
/// dimmed wallpaper.
pub(super) fn overview_scene(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    mut glass: Option<&mut Glass>,
    overview: &Overview,
    scale: f64,
) -> Result<Vec<SceneElement>, Box<dyn std::error::Error>> {
    let output_geometry = state
        .space
        .output_geometry(output)
        .ok_or("output is not mapped")?;
    let progress = overview.progress();
    let fade = progress as f32;
    let to_output = |point: Point<i32, Logical>| (point - output_geometry.loc).to_f64().to_physical(scale);
    let picture = |renderer: &mut GlesRenderer, picture: &Picture, at: Point<i32, Logical>| {
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            to_output(at),
            &picture.buffer,
            Some(fade),
            None,
            None,
            Kind::Unspecified,
        )
        .ok()
        .map(SceneElement::Picture)
    };

    // Everything under the dock and other floating layers, which their glass shows blurred.
    // With the applications shown, the windows are not.
    let apps = overview.apps.is_some();
    let mut elements = Vec::new();

    // A window being dragged goes over everything else in the overview, without its name.
    let dragged = overview.dragged();
    // Put in front of the scene, the bar included, once it is put together.
    let dragged_elements: Vec<SceneElement> = dragged
        .and_then(|index| overview.slots.get(index))
        .map(|slot| window_thumbnail(renderer, slot, output_geometry.loc, scale))
        .unwrap_or_default();
    let resting = || {
        overview
            .slots
            .iter()
            .enumerate()
            .rev()
            .filter(move |(index, _)| Some(*index) != dragged)
            .map(|(_, slot)| slot)
            .chain(overview.passing.iter().flat_map(|(_, slots)| slots.iter().rev()))
    };

    // The icon straddles the window's bottom edge, with the name under it, in front of the
    // outline.
    for slot in resting().filter(|_| !apps) {
        if let Some(badge) = &slot.badge {
            let at = Point::from((
                slot.now.loc.x + (slot.now.size.w - badge.size.w) / 2,
                slot.now.loc.y + slot.now.size.h - ICON_SIZE / 2,
            ));
            elements.extend(picture(renderer, badge, at));
        }
    }
    elements.extend(hovered_outline(overview, apps, output_geometry.loc, scale));

    // Under the applications too, whose glass shows them blurred where they are. Each
    // window keeps its own glass, as on the desktop, so a see-through sidebar stays blurred
    // all the way in and out.
    let mut backdrop = vec![SceneElement::Solid(SolidColorRenderElement::from_buffer(
        &overview.dim,
        (0, 0),
        scale,
        1.0,
        Kind::Unspecified,
    ))];
    backdrop.extend(layer_elements(renderer, output, &BELOW_WINDOWS));
    let posed: Vec<(Window, Pose)> = resting()
        .map(|slot| {
            let pose = Pose {
                actual: slot.from,
                shown: slot.now,
                alpha: 1.0,
            };
            (slot.window.clone(), pose)
        })
        .collect();
    elements.extend(windows_on_glass(state, renderer, output, glass.as_deref_mut(), &posed, backdrop));
    let floating = overview_floating(state, renderer, output, glass, &elements);
    // Each desktop as it is, small, in the opened-up bar, over everything, and the close
    // button of the one the pointer is on over that.
    let mut scene = dragged_elements;
    scene.extend(
        state
            .overview_close_button()
            .and_then(|(rect, button)| picture(renderer, button, rect.loc)),
    );
    scene.extend(add_desktop_button(state, renderer, output_geometry.loc, scale));
    scene.extend(desktop_thumbnails(state, renderer, output, output_geometry.loc));
    scene.extend(menu_bar_leaving(state, renderer));
    scene.extend(dock_front(state, renderer, None, output_geometry.loc, scale));
    scene.extend(floating);
    scene.extend(elements);
    Ok(scene)
}

/// The outline around the window the pointer is on in the overview; none while the
/// applications are shown, as the windows are not.
pub(super) fn hovered_outline(overview: &Overview, apps: bool, output_loc: Point<i32, Logical>, scale: f64) -> Vec<SceneElement> {
    let mut elements = Vec::new();
    if let Some(slot) = overview
        .hovered
        .filter(|_| !apps)
        .and_then(|index| overview.slots.get(index))
    {
        let outer = Rectangle::new(
            slot.now.loc - Point::from((OUTLINE, OUTLINE)) - output_loc,
            slot.now.size + Size::from((OUTLINE * 2, OUTLINE * 2)),
        );
        for (id, side) in overview.outline.iter().zip(outline_sides(outer, OUTLINE)) {
            elements.push(SceneElement::Solid(SolidColorRenderElement::new(
                id.clone(),
                side.to_physical_precise_round(scale),
                CommitCounter::default(),
                OUTLINE_COLOR,
                Kind::Unspecified,
            )));
        }
    }
    elements
}

/// A window in the overview, drawn at its size and scaled down to where its slot is now.
pub(super) fn window_thumbnail(
    renderer: &mut GlesRenderer,
    slot: &Slot,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    let geometry = slot.window.geometry();
    let natural = (slot.from.loc - geometry.loc - output_loc).to_physical_precise_round(scale);
    let origin = (slot.from.loc - output_loc).to_physical_precise_round(scale);
    let offset = (slot.now.loc - slot.from.loc).to_physical_precise_round(scale);
    let factor = f64::from(slot.now.size.w) / f64::from(slot.from.size.w.max(1));
    AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
        &slot.window,
        renderer,
        natural,
        Scale::from(scale),
        1.0,
    )
    .into_iter()
    .map(move |element| {
        let scaled = RescaleRenderElement::from_element(element, origin, factor);
        SceneElement::Thumbnail(RelocateRenderElement::from_element(
            scaled,
            offset,
            Relocate::Relative,
        ))
    })
    .collect::<Vec<_>>()
}

/// What floats over the overview's windows: the applications in front of the desktops'
/// bar, on glass behind everything else, the overview's own overlays and the dock's.
pub(super) fn overview_floating(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    glass: Option<&mut Glass>,
    under: &[SceneElement],
) -> Vec<SceneElement> {
    let apps = state.apps_scene();
    // A menu a right click opened here, over it all.
    let mut overlays = state.menu_bar_overlays();
    // Each group of sprites goes in front of the overlay that follows it.
    let mut sprites = Vec::new();
    for layer in apps.front {
        match layer {
            AppsLayer::Overlay(overlay) => overlays.push(overlay),
            AppsLayer::Sprites(group) => sprites.push((overlays.len(), group)),
        }
    }
    overlays.extend(state.overview_overlays());
    overlays.extend(state.dock_overlays());
    overlays.extend(state.notification_center_backdrop());
    let on_top = OnTop {
        overlays: &overlays,
        sprites: &sprites,
        backdrop: apps.backdrop.as_ref(),
        windows: &[],
        popups_of: &[],
        without_top_panel: true,
    };
    floating_elements(state, renderer, output, glass, under, &on_top)
}

/// The button that adds a desktop, at the end of the desktops' bar while it is opened up,
/// cut off where the bar ends.
pub(super) fn add_desktop_button(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Option<SceneElement> {
    state
        .overview_add_button()
        .filter(|_| state.overview_expansion() > 0.0)
        .and_then(|(rect, plus)| {
            let within = state.overview_panel()?.intersection(rect)?;
            let cut = Rectangle::from_size(within.size).to_f64();
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                (rect.loc - output_loc).to_f64().to_physical(scale),
                &plus.buffer,
                Some(state.overview_expansion() as f32),
                Some(cut),
                Some(within.size),
                Kind::Unspecified,
            )
            .ok()
            .map(SceneElement::Picture)
        })
}

/// The menu bar's content over its tint, sliding up off the screen as the overview opens,
/// and back.
pub(super) fn menu_bar_leaving(state: &Nekoland, renderer: &mut GlesRenderer) -> Vec<SceneElement> {
    let away = state.overview_menu_away();
    let bar = [state.menu_bar_picture(), state.menu_bar_tint()];
    bar.into_iter()
        .flatten()
        .filter(|_| away < 1.0)
        .filter_map(|bar| {
            let gone = (f64::from(bar.size.h) * away).round() as i32;
            let shown = Size::from((bar.size.w, bar.size.h - gone));
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                (0.0, 0.0),
                &bar.buffer,
                None,
                Some(Rectangle::new(Point::from((0, gone)), shown).to_f64()),
                Some(shown),
                Kind::Unspecified,
            )
            .ok()
            .map(SceneElement::Picture)
        })
        .collect()
}

/// Every desktop's wallpaper and windows, scaled down into its place in the desktops' bar,
/// fading in as the bar opens up, and cut off where it ends.
pub(super) fn desktop_thumbnails(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    output_loc: Point<i32, Logical>,
) -> Vec<SceneElement> {
    let expansion = state.overview_expansion() as f32;
    let Some(panel) = state.overview_panel().filter(|_| expansion > 0.0) else {
        return Vec::new();
    };
    let scale = output.current_scale().fractional_scale();
    let crop = Rectangle::new(panel.loc - output_loc, panel.size).to_physical_precise_round(scale);
    let output_width = state
        .space
        .output_geometry(output)
        .map_or(1, |geometry| geometry.size.w.max(1));
    let map = layer_map_for_output(output);
    let mut elements = Vec::new();
    // The add button is a desktop with no windows yet: the wallpaper alone.
    let add = state.overview_add_button().map(|(rect, _)| (None, rect));
    let desktops = state.overview_thumbnails().into_iter().map(|(index, rect)| (Some(index), rect));
    let row_end = state.overview_row_end().unwrap_or(i32::MAX);
    for (index, rect) in desktops.chain(add) {
        let factor = f64::from(rect.size.w) / f64::from(output_width);
        let offset = (rect.loc - output_loc).to_physical_precise_round(scale);
        // Each is cut to its own picture as well as to the bar.
        // Desktops scrolled along the row stop short of the add button.
        let mut shown = Rectangle::new(rect.loc - output_loc, rect.size);
        if index.is_some() {
            shown.size.w = shown.size.w.min(row_end - rect.loc.x);
            // Wholly past the row's end, it would make a rectangle of negative width.
            if shown.size.w <= 0 {
                continue;
            }
        }
        let Some(crop) = crop.intersection(shown.to_physical_precise_round(scale))
        else {
            continue;
        };
        let mut surfaces: Vec<SurfaceElement> = Vec::new();
        // Front to back: the windows, top of the stack first, then the wallpaper.
        let windows = index.map(|index| state.desktop_windows(index)).unwrap_or_default();
        for (window, location) in windows.into_iter().rev() {
            surfaces.extend(
                AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
                    &window,
                    renderer,
                    (location - window.geometry().loc - output_loc).to_physical_precise_round(scale),
                    Scale::from(scale),
                    expansion,
                ),
            );
        }
        // A desktop with a wallpaper of its own has it on its frame instead.
        let own_wallpaper = index.is_some_and(|index| state.overview_own_wallpaper(index).is_some());
        for surface in BELOW_WINDOWS
            .into_iter()
            .filter(|_| !own_wallpaper)
            .flat_map(|layer| map.layers_on(layer).rev())
        {
            let location = map.layer_geometry(surface).unwrap_or_default().loc;
            surfaces.extend(
                AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
                    surface,
                    renderer,
                    location.to_physical_precise_round(scale),
                    Scale::from(scale),
                    expansion,
                ),
            );
        }
        elements.extend(surfaces.into_iter().filter_map(|surface| {
            let scaled = RescaleRenderElement::from_element(surface, (0, 0).into(), factor);
            let placed = RelocateRenderElement::from_element(scaled, offset, Relocate::Relative);
            CropRenderElement::from_element(placed, scale, crop).map(SceneElement::Desktop)
        }));
    }
    elements
}

/// The switcher's windows, small in their cells, each with its icon in front of it.
pub(super) fn switcher_front(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    let thumbnails: Vec<_> = state
        .switcher_thumbnails()
        .iter()
        .chain(state.snap_assist_thumbnails())
        .collect();
    let mut elements: Vec<SceneElement> = thumbnails
        .iter()
        .filter_map(|(_, _, icon, at)| {
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                (*at - output_loc).to_f64().to_physical(scale),
                &icon.as_ref()?.buffer,
                None,
                None,
                None,
                Kind::Unspecified,
            )
            .ok()
            .map(SceneElement::Picture)
        })
        .collect();
    for (window, rect, _, _) in state.switcher_thumbnails() {
        elements.extend(window_fitted(renderer, window, *rect, output_loc, scale, 1.0));
    }
    // Snap Assist's come in with its panel.
    let fade = state.snap_assist_fade();
    for (window, rect, _, _) in state.snap_assist_thumbnails() {
        elements.extend(window_fitted(renderer, window, *rect, output_loc, scale, fade));
    }
    elements
}

/// The menu bar's content of the desktop gone to and of the one left, sliding past each other
/// with their windows, each cut to the bar's display.
pub(super) fn menu_bar_sliding(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output_geometry: Rectangle<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    if state.bar_area() != Some(output_geometry) || !state.menu_bar_shown() {
        return Vec::new();
    }
    let width = output_geometry.size.w;
    let Some((coming, others)) = state.menu_bar_slide(width) else {
        return Vec::new();
    };
    state
        .menu_bar_picture()
        .map(|bar| (bar, coming))
        .into_iter()
        .chain(others)
        .filter_map(|(bar, offset)| {
            // A desktop further than a screen away, as the view hurries past, shows none.
            let shown_width = (bar.size.w - offset.abs()).min(width - offset.max(0));
            if shown_width <= 0 {
                return None;
            }
            let shown = Size::from((shown_width, bar.size.h));
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<i32, Logical>::from((offset.max(0), 0)).to_f64().to_physical(scale),
                &bar.buffer,
                None,
                Some(Rectangle::new(Point::from(((-offset).max(0), 0)), shown).to_f64()),
                Some(shown),
                Kind::Unspecified,
            )
            .ok()
            .map(SceneElement::Picture)
        })
        .collect()
}

/// What the Dock shows live over its glass, front first: the icons at the corners of the
/// minimized windows' tiles, and the windows themselves, each fitted to its place.
pub(super) fn dock_front(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    glass: Option<&Glass>,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Vec<SceneElement> {
    let scaled = state.config.dock_minimize_effect == MinimizeEffect::Scale;
    let mut elements: Vec<SceneElement> = state
        .dock_genies()
        .into_iter()
        .flat_map(|genie| {
            let shown = genie_shown(state, &genie.window, genie.from);
            let Some(picture) = window_picture(state, renderer, &genie.window, shown, scale) else {
                return Vec::new();
            };
            // The glass its see-through parts show, of what is where it was, goes with it.
            let pane = glass.zip(genie_glass(state, &genie.window, shown, output_loc, scale)).and_then(
                |(glass, (area, radius))| glass.window_pane(window_glass_id(&genie.window), area, radius),
            )
            .map(Pane::circular);
            if scaled {
                // Straight to its place in the Dock, shrinking as it goes.
                let t = 1.0 - (1.0 - genie.progress.clamp(0.0, 1.0)).powi(3);
                let mix = |from: i32, to: i32| (f64::from(from) + f64::from(to - from) * t).round() as i32;
                let (from, into) = (shown, genie.into);
                let rect = Rectangle::new(
                    (mix(from.loc.x, into.loc.x), mix(from.loc.y, into.loc.y)).into(),
                    (mix(from.size.w, into.size.w), mix(from.size.h, into.size.h)).into(),
                );
                let Some((factor, fitted)) = fit(shown.size, rect) else {
                    return Vec::new();
                };
                let crop =
                    Rectangle::new(fitted.loc - output_loc, fitted.size).to_physical_precise_round(scale);
                return bent_picture(&picture, shown.size, factor, crop.loc, scale, crop)
                    .into_iter()
                    .chain(pane.and_then(|pane| bent_glass(&pane, factor, crop.loc, scale, crop)))
                    .collect();
            }
            let (into, progress) = (genie.into, genie.progress);
            draw_genie(genie.frame, &picture, pane.as_ref(), shown, into, progress, output_loc, scale)
        })
        .collect();
    elements.extend(state.dock_badge_pictures().into_iter().filter_map(|(badge, at)| {
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (at - output_loc).to_f64().to_physical(scale),
            &badge.buffer,
            None,
            None,
            None,
            Kind::Unspecified,
        )
        .ok()
        .map(SceneElement::Picture)
    }));
    for (window, rect) in state.dock_thumbnails() {
        elements.extend(window_fitted(renderer, &window, rect, output_loc, scale, 1.0));
    }
    elements
}
