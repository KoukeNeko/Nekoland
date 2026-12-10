//! What the desktop draws: its icons and their names, the band, what is dragged, and Quick Look.

use super::*;

pub(super) fn picture_element(
    renderer: &mut GlesRenderer,
    picture: &Picture,
    at: Point<i32, Logical>,
    scale: f64,
) -> Option<SceneElement> {
    MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        at.to_f64().to_physical(scale),
        &picture.buffer,
        None,
        None,
        None,
        Kind::Unspecified,
    )
    .ok()
    .map(SceneElement::Picture)
}

/// Draws Quick Look's panel for the item looked at once what it needs is read: a picture
/// on a thread, the panel showing when it is read, anything else at once.
pub(super) fn refresh_quick_look(desktop: &mut Desktop, item: &Item, wanted: Looked) {
    let reading = desktop.reading.as_ref().filter(|(looked, _)| *looked == wanted);
    let drawn = desktop
        .quick_look
        .as_ref()
        .is_some_and(|(looked, _)| *looked == wanted);
    if drawn && reading.is_none() && !desktop.look_waiting {
        return;
    }
    let (_, dark, size) = wanted.clone();
    let waits = text::icon_waits();
    if let Some((_, read)) = reading {
        let Some(pixels) = read.lock().ok().and_then(|mut read| read.take()) else {
            return;
        };
        desktop.reading = None;
        desktop.quick_look = draw_quick_look(item, pixels, size, dark).map(|picture| (wanted, picture));
        desktop.look_waiting = text::icon_waits() != waits;
        return;
    }
    desktop.reading = None;
    // Its card, as for any file, stands in until the picture is read: the picture itself,
    // or the thumbnail a file manager made of another file, for its icon.
    desktop.quick_look = draw_quick_look(item, None, size, dark).map(|picture| (wanted.clone(), picture));
    desktop.look_waiting = text::icon_waits() != waits;
    let scale = text::picture_scale();
    let picture = if item.kind.starts_with("image/") {
        Some((item.path.clone(), look_room(size) * scale))
    } else {
        let icon = Size::from((LOOK_ICON * scale, LOOK_ICON * scale));
        stacks::picture_path(item).map(|thumbnail| (thumbnail, icon))
    };
    if let Some((path, pixels)) = picture {
        desktop.reading = Some((wanted, stacks::read_on_a_thread(path, pixels)));
    }
}

/// Keeps an icon for each item, its kind's at first, then its picture once that is read on
/// a thread; one read in has the items drawn again.
pub(super) fn refresh_icons(desktop: &mut Desktop, items: &[Item]) {
    let shown: HashSet<&Item> = items.iter().collect();
    desktop.icons.retain(|(item, _)| shown.contains(item));
    desktop.icon_reads.retain(|(item, _)| shown.contains(item));
    let mut done = Vec::new();
    desktop.icon_reads.retain(
        |(item, read)| match read.lock().ok().and_then(|mut read| read.take()) {
            Some(pixels) => {
                done.push((item.clone(), pixels));
                false
            }
            None => true,
        },
    );
    for (item, pixels) in done {
        if let Some(icon) = pixels.and_then(stacks::pixels_surface) {
            desktop.icons.retain(|(known, _)| *known != item);
            desktop.icons.push((item, icon));
            desktop.drawn = None;
        }
    }
    let missing: Vec<&Item> = {
        let known: HashSet<&Item> = desktop
            .icons
            .iter()
            .map(|(item, _)| item)
            .chain(desktop.icon_reads.iter().map(|(item, _)| item))
            .collect();
        items.iter().filter(|item| !known.contains(item)).collect()
    };
    let waits = text::icon_waits();
    for item in missing {
        if let Some(icon) = stacks::kind_icon(item, ICON, (1.0, 1.0, 1.0)) {
            desktop.icons.push((item.clone(), icon));
            desktop.drawn = None;
        }
        if let Some(path) = stacks::picture_path(item) {
            let size = ICON * text::picture_scale();
            let read = stacks::read_on_a_thread(path, Size::from((size, size)));
            desktop.icon_reads.push((item.clone(), read));
        }
    }
    // Looked at again until its kind's icon is decoded.
    if text::icon_waits() != waits {
        desktop.checked = None;
    }
}

/// The most of the output Quick Look's picture or text takes, under its title.
pub(super) fn look_room(output: Size<i32, Logical>) -> Size<i32, Logical> {
    Size::from((output.w * 7 / 10, output.h * 7 / 10 - LOOK_TITLE))
}

/// Quick Look's panel for `item`, at most seven tenths of `output`: its name over the
/// picture it is, the start of the text it holds, or else its icon, kind, size and date.
pub(super) fn draw_quick_look(
    item: &Item,
    pixels: Option<stacks::Pixels>,
    output: Size<i32, Logical>,
    dark: bool,
) -> Option<Picture> {
    let colors = menubar::colors(dark);
    let room = look_room(output);
    let scale = text::picture_scale();
    let read = pixels.and_then(stacks::pixels_surface);
    let (image, thumbnail) = if item.kind.starts_with("image/") { (read, None) } else { (None, read) };
    let shown = (!item.is_dir && gio::content_type_is_a(&item.kind, "text/plain"))
        .then(|| {
            let mut start = Vec::new();
            std::fs::File::open(&item.path)
                .and_then(|file| file.take(LOOK_TEXT_BYTES).read_to_end(&mut start))
                .ok()?;
            Some(
                String::from_utf8_lossy(&start)
                    .lines()
                    .take(LOOK_TEXT_LINES)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        })
        .flatten();
    let body: Size<i32, Logical> = match (&image, &shown) {
        (Some(image), _) => {
            image.set_device_scale(f64::from(scale), f64::from(scale));
            let (w, h) = text::points(image);
            (w.ceil() as i32, h.ceil() as i32).into()
        }
        (None, Some(_)) => (room.w.min(720), room.h.min(540)).into(),
        (None, None) => (440, 168).into(),
    };
    let size = Size::<i32, Logical>::from((body.w.max(320), body.h + LOOK_TITLE));
    let surface = text::canvas(size.w, size.h).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let (w, h) = (f64::from(size.w), f64::from(size.h));
    text::rounded_rectangle(&cr, 0.5, 0.5, w - 1.0, h - 1.0, LOOK_RADIUS);
    let (r, g, b) = colors.sheet;
    cr.set_source_rgb(r, g, b);
    let _ = cr.fill_preserve();
    let (r, g, b, a) = colors.edge;
    cr.set_source_rgba(r, g, b, a);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let ink = |cr: &cairo::Context, (r, g, b): (f64, f64, f64)| cr.set_source_rgb(r, g, b);

    let title = text::new_layout(&cr);
    title.set_font_description(Some(&text::font("Semibold 11")));
    title.set_text(&item.name);
    title.set_width((size.w - 32) * pango::SCALE);
    title.set_ellipsize(pango::EllipsizeMode::Middle);
    title.set_alignment(pango::Alignment::Center);
    let (_, logical) = title.pixel_extents();
    ink(&cr, colors.ink);
    cr.move_to(16.0, f64::from(LOOK_TITLE - logical.height()) / 2.0);
    pangocairo::functions::show_layout(&cr, &title);
    let (r, g, b) = colors.ink;
    cr.set_source_rgba(r, g, b, 0.12);
    cr.rectangle(0.0, f64::from(LOOK_TITLE) - 1.0, w, 1.0);
    let _ = cr.fill();

    let top = f64::from(LOOK_TITLE);
    if let Some(image) = &image {
        let _ = cr.save();
        // The picture's corners go under the panel's rounded ones.
        text::rounded_rectangle(&cr, 0.0, 0.0, w, h, LOOK_RADIUS);
        cr.clip();
        let _ = cr.set_source_surface(image, (w - f64::from(body.w)) / 2.0, top);
        let _ = cr.paint();
        let _ = cr.restore();
    } else if let Some(shown) = &shown {
        let layout = text::new_layout(&cr);
        layout.set_font_description(Some(&text::font("Monospace 10")));
        layout.set_text(shown);
        layout.set_width((body.w - 32) * pango::SCALE);
        layout.set_height((body.h - 24) * pango::SCALE);
        layout.set_wrap(pango::WrapMode::WordChar);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        ink(&cr, colors.ink);
        cr.move_to(16.0, top + 12.0);
        pangocairo::functions::show_layout(&cr, &layout);
    } else {
        paint_look_details(&cr, item, thumbnail, &colors, size.w, top);
    }
    drop(cr);
    text::picture(surface)
}

/// Quick Look's panel for what is neither a picture nor text, under its title at `top`:
/// its icon, and beside it its name, kind, size and date.
pub(super) fn paint_look_details(
    cr: &cairo::Context,
    item: &Item,
    thumbnail: Option<ImageSurface>,
    colors: &menubar::Colors,
    width: i32,
    top: f64,
) {
    let ink = |cr: &cairo::Context, (r, g, b): (f64, f64, f64)| cr.set_source_rgb(r, g, b);
    if let Some(icon) = thumbnail.or_else(|| stacks::kind_icon(item, LOOK_ICON, colors.ink)) {
        let _ = cr.save();
        cr.translate(20.0, top + 20.0);
        stacks::paint_fitted(cr, &icon, f64::from(LOOK_ICON), 1.0);
        let _ = cr.restore();
    }
    let meta = std::fs::metadata(&item.path).ok();
    let modified = meta
        .as_ref()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|since| gio::glib::DateTime::from_unix_local(since.as_secs() as i64).ok())
        .and_then(|time| time.format("%Y/%m/%d %H:%M").ok());
    let size_text = meta
        .filter(|meta| !meta.is_dir())
        .map(|meta| gio::glib::format_size(meta.len()));
    let lines = [
        Some(gio::content_type_get_description(&item.kind)),
        size_text,
        modified,
    ];
    let x = f64::from(20 + LOOK_ICON + 20);
    let width = (width - 20 - LOOK_ICON - 40) * pango::SCALE;
    let name = text::new_layout(cr);
    name.set_font_description(Some(&text::font("Semibold 13")));
    name.set_text(&item.name);
    name.set_width(width);
    name.set_ellipsize(pango::EllipsizeMode::Middle);
    ink(cr, colors.ink);
    cr.move_to(x, top + 40.0);
    pangocairo::functions::show_layout(cr, &name);
    let mut y = top + 40.0 + f64::from(name.pixel_extents().1.height()) + 6.0;
    ink(cr, colors.ink_3);
    for line in lines.into_iter().flatten() {
        let layout = text::new_layout(cr);
        layout.set_font_description(Some(&text::font("11")));
        layout.set_text(&line);
        layout.set_width(width);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        cr.move_to(x, y);
        pangocairo::functions::show_layout(cr, &layout);
        y += f64::from(layout.pixel_extents().1.height()) + 2.0;
    }
}

/// The box choosing items: see-through white with a lighter edge, as the Mac's.
pub(super) fn draw_band(size: Size<i32, Logical>) -> Option<Picture> {
    let surface = text::canvas(size.w.max(1), size.h.max(1)).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    cr.rectangle(0.5, 0.5, f64::from(size.w) - 1.0, f64::from(size.h) - 1.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, f64::from(BAND_FILL_ALPHA));
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, f64::from(BAND_EDGE_ALPHA));
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    drop(cr);
    text::picture(surface)
}

/// `icon` dragged alone, as from a folder in the Dock, its middle `middle` from the
/// pointer, where it was taken.
pub(crate) fn dragged_alone(
    icon: &ImageSurface,
    middle: Point<i32, Logical>,
) -> Option<(Picture, Point<i32, Logical>)> {
    let offset = middle + Point::from((-ICON / 2, -ICON / 2 - DRAG_BADGE as i32 / 2));
    draw_dragged(icon, 1).map(|picture| (picture, offset))
}

/// The icon dragged, faded, with how many items go with it on a red badge when more
/// than one does.
pub(super) fn draw_dragged(icon: &ImageSurface, count: usize) -> Option<Picture> {
    let badge = DRAG_BADGE;
    let surface = text::canvas(ICON + badge as i32 / 2, ICON + badge as i32 / 2).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let _ = cr.save();
    cr.translate(0.0, badge / 2.0);
    stacks::paint_fitted(&cr, icon, f64::from(ICON), 0.7);
    let _ = cr.restore();
    if count > 1 {
        let center = (f64::from(ICON) - badge / 2.0, badge / 2.0);
        cr.set_source_rgb(0.92, 0.26, 0.24);
        cr.arc(center.0, center.1 + 1.0, badge / 2.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        let layout = text::new_layout(&cr);
        layout.set_font_description(Some(&text::font("Bold 9")));
        layout.set_text(&count.to_string());
        let (width, height) = layout.pixel_size();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.move_to(
            center.0 - f64::from(width) / 2.0,
            center.1 + 1.0 - f64::from(height) / 2.0,
        );
        pangocairo::functions::show_layout(&cr, &layout);
    }
    drop(cr);
    text::picture(surface)
}

/// The items drawn on one picture spanning their columns, the chosen ones marked as the
/// Mac does: a grey square behind the icon and the name on the accent colour. A name being
/// typed is drawn in a white field, with what is chosen of it marked and the caret.
pub(super) fn draw_items(
    items: &[(Item, Rectangle<i32, Logical>)],
    icons: &[(Item, ImageSurface)],
    selected: &[PathBuf],
    renaming: Option<&Rename>,
) -> Option<(Picture, Point<i32, Logical>)> {
    let mut area = items
        .iter()
        .map(|(_, rect)| *rect)
        .reduce(smithay::utils::Rectangle::merge)?;
    if renaming.is_some() {
        area.size.h += RENAME_ROOM;
    }
    let surface = text::canvas(area.size.w, area.size.h).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let [r, g, b, _] = OUTLINE_COLOR.map(f64::from);
    for (item, rect) in items {
        let at = rect.loc - area.loc;
        let (x, y) = (f64::from(at.x), f64::from(at.y));
        let chosen = selected.contains(&item.path);
        let icon_x = x + f64::from(CELL_WIDTH - ICON) / 2.0;
        if chosen {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
            text::rounded_rectangle(
                &cr,
                icon_x - 4.0,
                y + f64::from(ICON_TOP) - 4.0,
                f64::from(ICON + 8),
                f64::from(ICON + 8),
                6.0,
            );
            let _ = cr.fill();
        }
        if let Some((_, icon)) = icons.iter().find(|(known, _)| known == item) {
            let _ = cr.save();
            cr.translate(icon_x, y + f64::from(ICON_TOP));
            stacks::paint_fitted(&cr, icon, f64::from(ICON), 1.0);
            let _ = cr.restore();
        }
        let label_x = x + 4.0;
        let label_y = y + f64::from(LABEL_TOP);
        if let Some(rename) = renaming.filter(|rename| rename.path == item.path) {
            draw_field(&cr, rename, label_x, label_y, (r, g, b));
            continue;
        }
        let layout = label_layout(&cr, &item.name);
        layout.set_height(-2);
        layout.set_ellipsize(pango::EllipsizeMode::Middle);
        let (ink, logical) = layout.pixel_extents();
        if chosen {
            cr.set_source_rgb(r, g, b);
            text::rounded_rectangle(
                &cr,
                label_x + f64::from(ink.x()) - 4.0,
                label_y + f64::from(logical.y()) - 1.0,
                f64::from(ink.width()) + 8.0,
                f64::from(logical.height()) + 2.0,
                4.0,
            );
            let _ = cr.fill();
        } else {
            // A shadow keeps the name readable on any wallpaper.
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
            cr.move_to(label_x, label_y + 1.0);
            pangocairo::functions::show_layout(&cr, &layout);
        }
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.move_to(label_x, label_y);
        pangocairo::functions::show_layout(&cr, &layout);
    }
    drop(cr);
    Some((text::picture(surface)?, area.loc))
}

pub(super) fn label_layout(cr: &cairo::Context, name: &str) -> pango::Layout {
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(&text::font(&LABEL_POINTS.to_string())));
    layout.set_text(name);
    layout.set_width((CELL_WIDTH - 8) * pango::SCALE);
    layout.set_wrap(pango::WrapMode::WordChar);
    layout.set_alignment(pango::Alignment::Center);
    layout
}

/// A name being typed: black on a white field edged in the accent colour, what is chosen
/// of it on a light accent, what the input method composes underlined, and the caret.
pub(super) fn draw_field(cr: &cairo::Context, rename: &Rename, x: f64, y: f64, (r, g, b): (f64, f64, f64)) {
    let mut shown = rename.text.clone();
    shown.insert_str(rename.caret, &rename.preedit);
    let layout = label_layout(cr, &shown);
    let attributes = pango::AttrList::new();
    let rgb16 = |value: f64| (value * 65535.0) as u16;
    if let Some(end) = rename.chosen {
        let mut chosen = pango::AttrColor::new_background(
            rgb16(0.6 + r * 0.4),
            rgb16(0.6 + g * 0.4),
            rgb16(0.6 + b * 0.4),
        );
        chosen.set_start_index(0);
        chosen.set_end_index(end as u32);
        attributes.insert(chosen);
    }
    if !rename.preedit.is_empty() {
        let mut composing = pango::AttrInt::new_underline(pango::Underline::Single);
        composing.set_start_index(rename.caret as u32);
        composing.set_end_index((rename.caret + rename.preedit.len()) as u32);
        attributes.insert(composing);
    }
    layout.set_attributes(Some(&attributes));
    let (_, logical) = layout.pixel_extents();
    let field = (
        x + f64::from(logical.x()) - 4.0,
        y + f64::from(logical.y()) - 2.0,
        f64::from(logical.width()) + 8.0,
        f64::from(logical.height()) + 4.0,
    );
    text::rounded_rectangle(cr, field.0, field.1, field.2, field.3, f64::from(crate::radius::INNER));
    cr.set_source_rgb(1.0, 1.0, 1.0);
    let _ = cr.fill_preserve();
    cr.set_source_rgb(r, g, b);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
    cr.set_source_rgb(0.0, 0.0, 0.0);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
    if rename.chosen.is_none() {
        let (caret, _) = layout.cursor_pos((rename.caret + rename.preedit.len()) as i32);
        let scale = f64::from(pango::SCALE);
        cr.rectangle(
            x + f64::from(caret.x()) / scale,
            y + f64::from(caret.y()) / scale,
            1.0,
            f64::from(caret.height()) / scale,
        );
        let _ = cr.fill();
    }
}
