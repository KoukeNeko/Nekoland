//! What the applications' page draws itself: the search field and its candidates, a
//! folder and its tiles, the dots of the pages, and what is held.

use super::*;

/// The search field, the design language's, with what was typed and what is being
/// composed, which is underlined, and the caret after them; or what the field is for. The
/// overview is dark, and so is its field.
pub(super) fn draw_search(query: &str, preedit: &str, size: Size<i32, Logical>) -> Option<Picture> {
    let surface = text::canvas(size.w, size.h).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        let colors = colors(true);
        // On glass, as all that floats over the desktop is.
        paint_pane(&cr, f64::from(size.w), f64::from(size.h), f64::from(SEARCH_RADIUS), true, Tier::Menu);
        cr.set_source_rgb(colors.ink_3.0, colors.ink_3.1, colors.ink_3.2);
        cr.set_line_width(1.6);
        let (cx, cy) = (22.0, f64::from(size.h) / 2.0 - 1.0);
        cr.arc(cx, cy, 6.0, 0.0, std::f64::consts::TAU);
        cr.stroke().ok()?;
        cr.move_to(cx + 4.5, cy + 4.5);
        cr.line_to(cx + 9.0, cy + 9.0);
        cr.stroke().ok()?;
        let empty = query.is_empty() && preedit.is_empty();
        let (text, color) = if empty {
            ("搜尋應用程式".to_string(), colors.ink_3)
        } else {
            (format!("{query}{preedit}"), colors.ink)
        };
        let line = text_layout(&cr, &text, 11.0);
        let (width, height) = line.pixel_size();
        let top = f64::from(size.h - height) / 2.0;
        cr.set_source_rgb(color.0, color.1, color.2);
        cr.move_to(40.0, top);
        pangocairo::functions::show_layout(&cr, &line);
        if !preedit.is_empty() {
            let start = f64::from(text_layout(&cr, query, 11.0).pixel_size().0);
            cr.rectangle(
                40.0 + start,
                top + f64::from(height),
                f64::from(width) - start,
                1.0,
            );
            cr.fill().ok()?;
        }
        if !empty {
            cr.rectangle(41.0 + f64::from(width), f64::from(size.h) / 2.0 - 9.0, 1.5, 18.0);
            cr.fill().ok()?;
        }
    }
    text::picture(surface)
}

/// The lit one is set in from the edge as a menu's rows are, so the row is as round as a menu.
pub(super) const CANDIDATES_RADIUS: i32 = crate::radius::MENU;

/// The input method's candidates in a row, each after the number that picks it, the lit
/// one on solid ink; then its note, such as the page.
pub(crate) fn draw_candidates((candidates, lit, note): &crate::ime::Candidates) -> Option<Picture> {
    const PAD: f64 = crate::radius::MENU_GAP as f64;
    const HEIGHT: i32 = 36;
    let measure = ImageSurface::create(Format::ARgb32, 1, 1).ok()?;
    let labels: Vec<String> = candidates
        .iter()
        .enumerate()
        .map(|(index, text)| format!("{} {text}", (index + 1) % 10))
        .collect();
    let widths: Vec<f64> = {
        let cr = Context::new(&measure).ok()?;
        labels
            .iter()
            .map(|label| f64::from(text_layout(&cr, label, 11.0).pixel_size().0) + 20.0)
            .chain(std::iter::once(if note.is_empty() {
                0.0
            } else {
                f64::from(text_layout(&cr, note, 9.5).pixel_size().0) + 20.0
            }))
            .collect()
    };
    let width = (widths.iter().sum::<f64>() + PAD * 2.0).ceil() as i32;
    let surface = text::canvas(width, HEIGHT).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        paint_pane(
            &cr,
            f64::from(width),
            f64::from(HEIGHT),
            f64::from(CANDIDATES_RADIUS),
            true,
            Tier::Menu,
        );
        let mut x = PAD;
        for (index, label) in labels.iter().enumerate() {
            let cell = widths[index];
            let on = *lit == Some(index);
            if on {
                text::rounded_rectangle(&cr, x, PAD, cell, f64::from(HEIGHT) - PAD * 2.0, f64::from(crate::radius::INNER));
                cr.set_source_rgba(0.945, 0.937, 0.918, 1.0);
                cr.fill().ok()?;
            }
            let line = text_layout(&cr, label, 11.0);
            let (_, height) = line.pixel_size();
            if on {
                cr.set_source_rgba(0.09, 0.09, 0.1, 1.0);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            }
            cr.move_to(x + 10.0, f64::from(HEIGHT - height) / 2.0);
            pangocairo::functions::show_layout(&cr, &line);
            x += cell;
        }
        if !note.is_empty() {
            let line = text_layout(&cr, note, 9.5);
            let (_, height) = line.pixel_size();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.6);
            cr.move_to(x + 10.0, f64::from(HEIGHT - height) / 2.0);
            pangocairo::functions::show_layout(&cr, &line);
        }
    }
    text::picture(surface)
}

/// A folder's square: translucent, its first applications in three rows of three.
pub(super) fn paint_folder(cr: &Context, x: f64, y: f64, size: f64, minis: &[Option<ImageSurface>]) {
    text::rounded_rectangle(cr, x, y, size, size, size * 0.24);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.2);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.3);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let inset = 7.0;
    let step = (size - inset * 2.0) / 3.0;
    for (index, mini) in minis.iter().enumerate().take(9) {
        let Some(mini) = mini else {
            continue;
        };
        let (row, column) = ((index / 3) as f64, (index % 3) as f64);
        let _ = cr.save();
        cr.translate(x + inset + column * step + 1.0, y + inset + row * step + 1.0);
        crate::stacks::paint_fitted(cr, mini, step - 2.0, 1.0);
        let _ = cr.restore();
    }
}

/// An application's icon or a folder's square at the top of a place `width` wide, its name
/// under it; the icon `lift` times its size about its middle.
pub(super) fn paint_tile_in(
    cr: &Context,
    x: f64,
    y: f64,
    tile: &Tile,
    width: i32,
    icon_size: i32,
    lift: f64,
) -> Option<()> {
    let size = f64::from(icon_size) * lift;
    let grown = (size - f64::from(icon_size)) / 2.0;
    let left = x + f64::from(width - icon_size) / 2.0 - grown;
    let top = y + 12.0 - grown;
    match &tile.icon {
        Some(icon) => {
            cr.save().ok()?;
            cr.translate(left, top);
            crate::stacks::paint_fitted(cr, icon, size, 1.0);
            cr.restore().ok()?;
        }
        None if !tile.minis.is_empty() => paint_folder(cr, left, top, size, &tile.minis),
        None => {}
    }
    let label = text_layout(cr, &tile.name, if icon_size < ICON { 9.0 } else { 10.0 });
    label.set_width((width - 14) * pango::SCALE);
    label.set_ellipsize(pango::EllipsizeMode::End);
    let (text_width, _) = label.pixel_size();
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.move_to(
        x + f64::from(width - text_width.min(width - 14)) / 2.0,
        y + f64::from(icon_size) + 20.0,
    );
    pangocairo::functions::show_layout(cr, &label);
    Some(())
}

/// How many times its size the search field is shown where the view is shown `zoom`
/// times its own: half as much larger, as a field that large would be out of scale.
pub(super) fn field_zoom(zoom: f64) -> f64 {
    1.0 + (zoom - 1.0) / 2.0
}

/// Enlarges what the view puts on screen about the output's corner. An overlay keeps its
/// size here and is drawn larger about its middle, which is put where it belongs;
/// `candidates` is the one that stays under the search field's corner.
pub(super) fn zoom_layers(layers: &mut [Layer<'_>], layout: &Layout, candidates: &Id) {
    let (pivot, zoom) = (layout.pivot.to_f64(), layout.zoom);
    if zoom != 1.0 {
        // The search field is in the middle of the room it has, not as much larger as
        // the rest; the candidates stay under its corner.
        let (field, grown) = (layout.search.to_f64(), field_zoom(zoom));
        let field_middle = field.loc + Point::from((field.size.w / 2.0, field.size.h / 2.0));
        let under_field = pivot + (field_middle - pivot).upscale(zoom)
            + Point::from((-field.size.w / 2.0, field.size.h / 2.0)).upscale(grown)
            + Point::from((0.0, 8.0));
        for layer in layers {
            match layer {
                Layer::Sprites(sprites) => {
                    *sprites = std::mem::take(sprites)
                        .into_iter()
                        .map(|sprite| sprite.scaled_about(pivot, zoom))
                        .collect();
                }
                Layer::Overlay(overlay) if std::ptr::eq(overlay.id, candidates) => {
                    // Drawn larger about its middle: its corner is that much further in.
                    let half = overlay.rect.size.to_f64().downscale(2.0);
                    let inset = Point::from((half.w, half.h)).upscale(grown - 1.0);
                    overlay.rect.loc = (under_field + inset).to_i32_round();
                }
                Layer::Overlay(overlay) => {
                    let half = overlay.rect.size.to_f64().downscale(2.0);
                    let middle = overlay.rect.loc.to_f64() + Point::from((half.w, half.h));
                    let shown = pivot + (middle - pivot).upscale(zoom) - Point::from((half.w, half.h));
                    overlay.rect.loc = shown.to_i32_round();
                }
            }
        }
    }
}

/// The dots that tell the pages, the one shown lit, in the middle of the grid's width.
pub(super) fn draw_dots(width: i32, pages: usize, lit: usize) -> Option<Picture> {
    let surface = text::canvas(width, DOTS).ok()?;
    if pages > 1 {
        let cr = Context::new(&surface).ok()?;
        let first = f64::from(width) / 2.0 - f64::from(pages as i32 - 1) * 9.0;
        for page in 0..pages {
            cr.arc(first + page as f64 * 18.0, 20.0, 3.5, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(1.0, 1.0, 1.0, if page == lit { 1.0 } else { 0.35 });
            cr.fill().ok()?;
        }
    }
    text::picture(surface)
}

/// The open folder's pane: its name, in a field while it is changed. Its applications are
/// sprites over it.
pub(super) fn draw_folder((size, name, renaming, title_x, notch, (pages, lit)): &FolderDrawn) -> Option<Picture> {
    let (width, top) = (f64::from(size.w), f64::from(FOLDER_NOTCH));
    let bottom = top + f64::from(size.h);
    let surface = text::canvas(size.w, size.h + FOLDER_NOTCH).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        // Its top edge, up to a point at its icon.
        let edge = || {
            cr.move_to(0.0, top);
            if let Some(notch) = notch.map(f64::from) {
                cr.line_to(notch - top, top);
                cr.line_to(notch, 0.0);
                cr.line_to(notch + top, top);
            }
            cr.line_to(width, top);
        };
        edge();
        cr.line_to(width, bottom);
        cr.line_to(0.0, bottom);
        cr.close_path();
        cr.clip_preserve();
        // Let into the pages: darker than they are, and darker yet under its top edge, in one
        // smooth fall rather than steps that show as bands. Its bottom edge is drawn apart.
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.34);
        cr.fill().ok()?;
        let shade = LinearGradient::new(0.0, top, 0.0, top + f64::from(FOLDER_SHADE));
        shade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, FOLDER_SHADE_ALPHA);
        shade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
        cr.set_source(&shade).ok()?;
        cr.rectangle(0.0, top, width, f64::from(FOLDER_SHADE));
        cr.fill().ok()?;
        cr.set_line_width(2.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.4);
        edge();
        cr.stroke().ok()?;

        let title = text_layout(&cr, name, 14.0);
        title.set_font_description(Some(&text::font("Bold 14")));
        let (width, height) = title.pixel_size();
        let (x, y) = (f64::from(*title_x), top + f64::from(FOLDER_PADDING + FOLDER_TITLE - height) / 2.0);
        if *renaming {
            // The design language's field around the name, dark as the overview is.
            let colors = colors(true);
            let field = f64::from(FIELD_HEIGHT);
            let top = y + f64::from(height) / 2.0 - field / 2.0;
            draw_field(&cr, (x - 12.0, top, f64::from(width) + 24.0, field), &colors);
            cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
            cr.rectangle(x + f64::from(width) + 2.0, y, 1.5, f64::from(height));
            cr.fill().ok()?;
        }
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.move_to(x, y);
        pangocairo::functions::show_layout(&cr, &title);
        // Its pages' dots, as the grid's are, on its name's line at the other side.
        if *pages > 1 {
            let last = f64::from(size.w - *title_x) - 3.5;
            for page in 0..*pages {
                let x = last - (*pages - 1 - page) as f64 * 18.0;
                cr.arc(x, top + f64::from(FOLDER_PADDING) + 12.0, 3.5, 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(1.0, 1.0, 1.0, if page == *lit { 1.0 } else { 0.35 });
                cr.fill().ok()?;
            }
        }
    }
    text::picture(surface)
}

/// An open folder's bottom edge: the strip darkening down to it, and a line of light along it.
pub(super) fn draw_folder_bottom(width: i32) -> Option<Picture> {
    let surface = text::canvas(width, FOLDER_SHADE).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        let (width, height) = (f64::from(width), f64::from(FOLDER_SHADE));
        let shade = LinearGradient::new(0.0, 0.0, 0.0, height);
        shade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        shade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, FOLDER_SHADE_ALPHA);
        cr.set_source(&shade).ok()?;
        cr.paint().ok()?;
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18);
        cr.rectangle(0.0, height - 1.0, width, 1.0);
        cr.fill().ok()?;
    }
    text::picture(surface)
}

/// The dragged entry's icon, a little bigger, as it follows the pointer.
pub(super) fn draw_held(tile: &Tile) -> Option<Picture> {
    let surface = text::canvas(HELD_SIZE, HELD_SIZE).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        match &tile.icon {
            Some(icon) => crate::stacks::paint_fitted(&cr, icon, f64::from(HELD_SIZE), 0.92),
            None => paint_folder(&cr, 0.0, 0.0, f64::from(HELD_SIZE), &tile.minis),
        }
    }
    text::picture(surface)
}
