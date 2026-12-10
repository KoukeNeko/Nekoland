//! A window bent into the Dock and out of it, and a window's picture fitted to a place.

use super::*;

/// A window `progress` of the way into the Dock, as the Mac's Genie draws it: first its
/// lower part bends toward `into`, the place of its picture in the Dock, then it slides
/// down the funnel that makes and into it. It is cut into bands across, each squeezed to
/// the funnel's width where it is. All this is worked out in the Dock's turned `frame`, so
/// that into a side Dock the window flows sideways, in bands from top to bottom.
pub(super) fn draw_genie(
    frame: Frame,
    picture: &TextureBuffer<GlesTexture>,
    pane: Option<&Pane>,
    from: Rectangle<i32, Logical>,
    into: Rectangle<i32, Logical>,
    progress: f64,
    output_loc: Point<i32, Logical>,
    output_scale: f64,
) -> Vec<SceneElement> {
    let size = from.size;
    if size.w <= 0 || size.h <= 0 {
        return Vec::new();
    }
    let progress = progress.clamp(0.0, 1.0);
    let smooth = |t: f64| t * t * (3.0 - 2.0 * t);
    let (bend, slide) = if progress < GENIE_BEND {
        (smooth(progress / GENIE_BEND), 0.0)
    } else {
        (1.0, smooth((progress - GENIE_BEND) / (1.0 - GENIE_BEND)))
    };
    let (from, into) = (frame.unrect(from.to_f64()), frame.unrect(into.to_f64()));
    // The window's length down the turned output, across which the bands are cut.
    let length = match frame.side {
        DockPosition::Bottom => f64::from(size.h),
        _ => f64::from(size.w),
    };
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    // How far a height on screen is down the funnel, from the window's top to its picture's.
    let depth = (into.loc.y - from.loc.y).max(1.0);
    let funnel = |y: f64| smooth(((y - from.loc.y) / depth).clamp(0.0, 1.0)) * bend;
    let row_y = |v: f64| lerp(from.loc.y + v * from.size.h, into.loc.y + v * into.size.h, slide);
    let bands = (from.size.h / GENIE_BAND).ceil().clamp(16.0, 240.0) as usize;
    let mut elements = Vec::new();
    // Behind all the bands, which its edge past each one would otherwise cross.
    let mut glass = Vec::new();
    for band in 0..bands {
        let (v0, v1) = (band as f64 / bands as f64, (band + 1) as f64 / bands as f64);
        let (y0, y1) = (row_y(v0), row_y(v1));
        if y1 - y0 < 0.25 {
            continue;
        }
        let f = funnel((y0 + y1) / 2.0);
        let left = lerp(from.loc.x, into.loc.x, f);
        let right = lerp(from.loc.x + from.size.w, into.loc.x + into.size.w, f);
        let band = frame.rect(Rectangle::new((left, y0).into(), (right - left, y1 - y0).into()));
        // The band's part of the window, across it on the output: a Dock on the left turns
        // the window's right side to the top of the turned output.
        let part = (v1 - v0) * length;
        let start = match frame.side {
            DockPosition::Left => (1.0 - v1) * length,
            _ => v0 * length,
        };
        let (scale, offset, grown) = match frame.side {
            DockPosition::Bottom => {
                let scale = Scale::from((band.size.w / f64::from(size.w), band.size.h / part));
                let offset = Point::from((band.loc.x, band.loc.y - start * scale.y));
                (scale, offset, Size::from((0.0, 1.0)))
            }
            _ => {
                let scale = Scale::from((band.size.w / part, band.size.h / f64::from(size.h)));
                let offset = Point::from((band.loc.x - start * scale.x, band.loc.y));
                (scale, offset, Size::from((1.0, 0.0)))
            }
        };
        let offset: Point<f64, Logical> = offset - output_loc.to_f64();
        // One pixel longer, so that the bands meet without a seam.
        let crop = Rectangle::<f64, Logical>::new(band.loc - output_loc.to_f64(), band.size + grown)
            .to_physical(output_scale)
            .to_i32_round();
        let offset = offset.to_physical(output_scale).to_i32_round();
        elements.extend(bent_picture(picture, size, scale, offset, output_scale, crop));
        glass.extend(pane.and_then(|pane| bent_glass(pane, scale, offset, output_scale, crop)));
    }
    elements.extend(glass);
    elements
}

/// `picture` of a window `size` large, stretched by `scale` and put at `at`, as much of it as
/// is within `crop`.
pub(super) fn bent_picture(
    picture: &TextureBuffer<GlesTexture>,
    size: Size<i32, Logical>,
    scale: impl Into<Scale<f64>>,
    at: Point<i32, Physical>,
    output_scale: f64,
    crop: Rectangle<i32, Physical>,
) -> Option<SceneElement> {
    // The picture is as many pixels as the window is at `output_scale`; without its own
    // source the element would read only `size` of them.
    let pixels: Size<i32, Physical> = size.to_physical_precise_round(output_scale);
    let src = Rectangle::from_size(Size::from((f64::from(pixels.w), f64::from(pixels.h))));
    let element =
        Snapshot::from_texture_buffer((0.0, 0.0), picture, None, Some(src), Some(size), Kind::Unspecified);
    let scaled = RescaleRenderElement::from_element(element, (0, 0).into(), scale);
    let placed = RelocateRenderElement::from_element(scaled, at, Relocate::Relative);
    CropRenderElement::from_element(placed, output_scale, crop).map(SceneElement::BentPicture)
}

/// Where a window on its way into the Dock or out is shown when it is not minimized, at
/// `from`: without what is trimmed off it, with the compositor's bar over it.
pub(super) fn genie_shown(state: &Nekoland, window: &Window, from: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    state.with_title(window, Rectangle::new(from.loc, from.size - crate::frame::trim(window)))
}

/// A window as it is drawn where it is `shown`: under the compositor's bar and with the
/// corners it cuts, in a texture of its own for its way into the Dock to bend.
pub(super) fn window_picture(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    window: &Window,
    shown: Rectangle<i32, Logical>,
    scale: f64,
) -> Option<TextureBuffer<GlesTexture>> {
    let size: Size<i32, Physical> = shown.size.to_physical_precise_round(scale);
    if size.w <= 0 || size.h <= 0 {
        return None;
    }
    // Where the window's own top left is, under the bar.
    let own = state.without_title(window, shown).loc;
    let location: Point<i32, Physical> =
        (own - shown.loc - window.geometry().loc).to_physical_precise_round(scale);
    let corner = (f64::from(WINDOW_RADIUS) * crate::windows::roundness(window).0).round() as i32;
    let rounding = (corner > 0 && state.cuts_corners(window))
        .then(|| {
            let radius = (f64::from(corner) * scale).round() as i32;
            crate::rounded::Rounding::new(renderer, radius, Rectangle::from_size(size), scale, false)
        })
        .flatten();
    let mut elements: Vec<SceneElement> =
        crate::frame::title_element_at(state, renderer, window, own, shown.loc, scale).into_iter().collect();
    let surfaces = AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
        window,
        renderer,
        location,
        Scale::from(scale),
        1.0,
    );
    elements.extend(surfaces.into_iter().map(|surface| match &rounding {
        Some(rounding) => SceneElement::Rounded(rounding.apply(surface)),
        None => SceneElement::Surface(surface),
    }));
    let drawn = (|| -> Result<GlesTexture, Box<dyn std::error::Error>> {
        let mut texture: GlesTexture =
            Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, (size.w, size.h).into())?;
        let mut tracker = OutputDamageTracker::new(size, scale, Transform::Normal);
        let mut target = renderer.bind(&mut texture)?;
        tracker
            .render_output(renderer, &mut target, 0, &elements, Color32F::TRANSPARENT)
            .map_err(|err| format!("{err:?}"))?;
        drop(target);
        Ok(texture)
    })();
    let texture = drawn.inspect_err(|err| tracing::warn!("window picture: {err}")).ok()?;
    Some(TextureBuffer::from_texture(renderer, texture, 1, Transform::Normal, None))
}

/// How much smaller something `size` large is drawn to fit `rect`, and where it then is, in
/// the middle of it.
pub(super) fn fit(size: Size<i32, Logical>, rect: Rectangle<i32, Logical>) -> Option<(f64, Rectangle<i32, Logical>)> {
    if size.w <= 0 || size.h <= 0 {
        return None;
    }
    let factor = (f64::from(rect.size.w) / f64::from(size.w)).min(f64::from(rect.size.h) / f64::from(size.h));
    let fitted = Size::from((
        (f64::from(size.w) * factor).round() as i32,
        (f64::from(size.h) * factor).round() as i32,
    ));
    let at = rect.loc + Point::from(((rect.size.w - fitted.w) / 2, (rect.size.h - fitted.h) / 2));
    Some((factor, Rectangle::new(at, fitted)))
}

/// `pane`, the glass behind a window and its edge, stretched by `scale` as the window is and
/// put where the window's top left then is, `at`, as much of it as is within `crop` of the
/// window and the edge around that.
pub(super) fn bent_glass(
    pane: &Pane,
    scale: impl Into<Scale<f64>>,
    at: Point<i32, Physical>,
    output_scale: f64,
    crop: Rectangle<i32, Physical>,
) -> Option<SceneElement> {
    let origin = pane.geometry(Scale::from(output_scale)).loc + Point::from((RIM, RIM));
    let scaled = RescaleRenderElement::from_element(pane.clone(), origin, scale);
    let placed = RelocateRenderElement::from_element(scaled, at - origin, Relocate::Relative);
    let crop = Rectangle::new(
        crop.loc - Point::from((RIM, RIM)),
        crop.size + Size::from((2 * RIM, 2 * RIM)),
    );
    CropRenderElement::from_element(placed, output_scale, crop).map(SceneElement::BentGlass)
}

/// Where the glass behind a window on its way into the Dock or out is, and how round, as
/// where it is when it is not minimized, `from`: behind all of it, with the edge that shows
/// past it, for one that has glass or an edge of it.
pub(super) fn genie_glass(
    state: &Nekoland,
    window: &Window,
    from: Rectangle<i32, Logical>,
    output_loc: Point<i32, Logical>,
    scale: f64,
) -> Option<(Rectangle<i32, Physical>, i32)> {
    let corner = (f64::from(WINDOW_RADIUS) * crate::windows::roundness(window).0).round() as i32;
    let radius = match state.shadow_radius(window, corner) {
        Some(radius) => radius,
        None if is_managed(window) && !is_x11_drawing_own_frame(window) => corner,
        None => return None,
    };
    let body = Rectangle::new(from.loc - output_loc, from.size).to_physical_precise_round(scale);
    let area = Rectangle::new(
        body.loc - Point::from((RIM, RIM)),
        body.size + Size::from((2 * RIM, 2 * RIM)),
    );
    Some((area, (f64::from(radius) * scale).round() as i32 + RIM))
}

/// A window scaled down to fit `rect`, in the middle of it, its shadow cut off.
pub(super) fn window_fitted(
    renderer: &mut GlesRenderer,
    window: &Window,
    rect: Rectangle<i32, Logical>,
    output_loc: Point<i32, Logical>,
    scale: f64,
    alpha: f32,
) -> Vec<SceneElement> {
    let geometry = window.geometry();
    let Some((factor, fitted)) = fit(geometry.size, rect) else {
        return Vec::new();
    };
    let at = fitted.loc - output_loc;
    let crop = Rectangle::new(at, fitted.size).to_physical_precise_round(scale);
    AsRenderElements::<GlesRenderer>::render_elements::<SurfaceElement>(
        window,
        renderer,
        Point::from((-geometry.loc.x, -geometry.loc.y)).to_physical_precise_round(scale),
        Scale::from(scale),
        alpha,
    )
    .into_iter()
    .filter_map(|surface| {
        let scaled = RescaleRenderElement::from_element(surface, (0, 0).into(), factor);
        let placed = RelocateRenderElement::from_element(
            scaled,
            at.to_physical_precise_round(scale),
            Relocate::Relative,
        );
        CropRenderElement::from_element(placed, scale, crop).map(SceneElement::Desktop)
    })
    .collect()
}
