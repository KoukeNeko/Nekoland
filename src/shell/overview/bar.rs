//! How the bar of desktops is drawn: its glass, pills and tiles, the wallpapers in its
//! thumbnails, and where its row sits.

use super::*;

impl BarColors {
    pub(super) fn new(dark: bool) -> Self {
        if dark {
            Self {
                ink: (0.945, 0.937, 0.918),
                on_ink: (0.090, 0.090, 0.102),
                tint: crate::glass::tint(dark, Tier::Bar),
            }
        } else {
            Self {
                ink: (0.090, 0.090, 0.102),
                on_ink: (0.984, 0.980, 0.973),
                tint: crate::glass::tint(dark, Tier::Bar),
            }
        }
    }

    pub(super) fn paint_glass(&self, cr: &cairo::Context) {
        cr.set_source_rgba(self.tint.0, self.tint.1, self.tint.2, self.tint.3);
        let _ = cr.paint();
    }

    pub(super) fn fill_pill(&self, cr: &cairo::Context, rect: Rectangle<i32, Logical>) {
        text::rounded_rectangle(
            cr,
            f64::from(rect.loc.x),
            f64::from(rect.loc.y),
            f64::from(rect.size.w),
            f64::from(rect.size.h),
            6.0,
        );
        cr.set_source_rgb(self.ink.0, self.ink.1, self.ink.2);
        let _ = cr.fill();
    }

    pub(super) fn fill_tile(&self, cr: &cairo::Context, rect: Rectangle<i32, Logical>) {
        text::rounded_rectangle(
            cr,
            f64::from(rect.loc.x),
            f64::from(rect.loc.y),
            f64::from(rect.size.w),
            f64::from(rect.size.h),
            6.0,
        );
        cr.set_source_rgba(self.ink.0, self.ink.1, self.ink.2, 0.10);
        let _ = cr.fill();
    }

    pub(super) fn ring(&self, cr: &cairo::Context, rect: Rectangle<i32, Logical>) {
        text::rounded_rectangle(
            cr,
            f64::from(rect.loc.x) - 3.0,
            f64::from(rect.loc.y) - 3.0,
            f64::from(rect.size.w) + 6.0,
            f64::from(rect.size.h) + 6.0,
            8.0,
        );
        cr.set_source_rgb(self.ink.0, self.ink.1, self.ink.2);
        cr.set_line_width(2.5);
        let _ = cr.stroke();
    }

    /// A desktop's name being typed: in a field, with the caret after it.
    pub(super) fn field(&self, cr: &cairo::Context, rect: Rectangle<i32, Logical>, typed: &str, chosen: bool, font: &pango::FontDescription) {
        text::rounded_rectangle(
            cr,
            f64::from(rect.loc.x) + 0.5,
            f64::from(rect.loc.y) + 0.5,
            f64::from(rect.size.w) - 1.0,
            f64::from(rect.size.h) - 1.0,
            4.0,
        );
        cr.set_source_rgba(self.ink.0, self.ink.1, self.ink.2, 0.10);
        let _ = cr.fill_preserve();
        cr.set_source_rgb(self.ink.0, self.ink.1, self.ink.2);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        let inner = Rectangle::new(rect.loc + Point::from((6, 0)), rect.size - Size::from((14, 0)));
        let width = text_size(typed, font).0.min(inner.size.w);
        if chosen {
            cr.rectangle(
                f64::from(inner.loc.x + (inner.size.w - width) / 2) - 2.0,
                f64::from(rect.loc.y) + 3.0,
                f64::from(width) + 4.0,
                f64::from(rect.size.h) - 6.0,
            );
            cr.set_source_rgba(self.ink.0, self.ink.1, self.ink.2, 0.25);
            let _ = cr.fill();
            cr.set_source_rgb(self.ink.0, self.ink.1, self.ink.2);
        }
        show_centered(cr, typed, font, inner, self.ink);
        let caret = f64::from(inner.loc.x + (inner.size.w + width) / 2) + 1.5;
        cr.move_to(caret, f64::from(rect.loc.y) + 4.0);
        cr.line_to(caret, f64::from(rect.loc.y + rect.size.h) - 4.0);
        let _ = cr.stroke();
    }

    pub(super) fn draw_plus(&self, cr: &cairo::Context, rect: Rectangle<i32, Logical>, size: f64) {
        let (x, y) = (
            f64::from(rect.loc.x) + f64::from(rect.size.w) / 2.0,
            f64::from(rect.loc.y) + f64::from(rect.size.h) / 2.0,
        );
        cr.set_source_rgb(self.ink.0, self.ink.1, self.ink.2);
        cr.set_line_width(1.75);
        cr.move_to(x - size / 2.0, y);
        cr.line_to(x + size / 2.0, y);
        cr.move_to(x, y - size / 2.0);
        cr.line_to(x, y + size / 2.0);
        let _ = cr.stroke();
    }
}

/// Where a desktop's close button sits: over the top left corner of its picture.
pub(super) fn close_button_rect(thumbnail: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(
        thumbnail.loc - Point::from((CLOSE_SIZE / 3, CLOSE_SIZE / 3)),
        Size::from((CLOSE_SIZE, CLOSE_SIZE)),
    )
}

/// How wide a desktop's picture is in the opened-up bar with room for it.
pub(super) fn full_width(screen_width: i32) -> i32 {
    (screen_width / THUMBNAIL_SHARE).max(1)
}

/// The narrowest the desktops' pictures get to fit more along the bar; past that, it scrolls.
pub(super) fn least_width(screen_width: i32) -> i32 {
    full_width(screen_width) * 5 / 8
}

/// How high the line of a desktop's name is under its picture: larger on a screen wider
/// than 1280, by three fifths of what the screen is.
pub(super) fn label_height(screen_width: i32) -> i32 {
    (LABEL_HEIGHT * (2 * 1280 + 3 * screen_width) / (5 * 1280)).max(LABEL_HEIGHT)
}

pub(super) fn thumbnail_height(output: Rectangle<i32, Logical>) -> i32 {
    (full_width(output.size.w) * output.size.h / output.size.w.max(1)).max(1)
}

/// How tall the desktops' bar is opened up, from the top of the screen.
pub(crate) fn expanded_height(output: Rectangle<i32, Logical>) -> i32 {
    MENU_BAR_HEIGHT + EXPANDED_PADDING * 2 + thumbnail_height(output) + label_height(output.size.w)
}

pub(super) fn show_centered(
    cr: &cairo::Context,
    text: &str,
    font: &pango::FontDescription,
    rect: Rectangle<i32, Logical>,
    color: (f64, f64, f64),
) {
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(text);
    layout.set_width(rect.size.w * pango::SCALE);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    let (width, height) = layout.pixel_size();
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.move_to(
        f64::from(rect.loc.x) + f64::from(rect.size.w - width) / 2.0,
        f64::from(rect.loc.y) + f64::from(rect.size.h - height) / 2.0,
    );
    pangocairo::functions::show_layout(cr, &layout);
}

/// How the opened-up bar lays out `count` desktops on a screen `screen_width` wide: as wide
/// as each picture is, where the first one starts, and how far along the row is scrolled,
/// out of how far it can be. They shrink to fit left of the add button, down to a width;
/// more than fit then scroll, at first as far as shows the one shown, `active`.
pub(super) fn bar_row(screen_width: i32, count: usize, active: usize, scroll: Option<f64>) -> (i32, i32, f64, f64) {
    let count = count.max(1) as i32;
    let right = screen_width - add_width(screen_width) - ADD_MARGIN - THUMBNAIL_GAP;
    let room = right - BAR_EDGE;
    let fitted = (room - THUMBNAIL_GAP * (count - 1)) / count;
    let width = fitted.clamp(least_width(screen_width), full_width(screen_width));
    let row = (width + THUMBNAIL_GAP) * count - THUMBNAIL_GAP;
    if row <= room {
        return (width, ((screen_width - row) / 2).min(right - row), 0.0, 0.0);
    }
    let end = f64::from(row - room);
    let centered = f64::from((width + THUMBNAIL_GAP) * active as i32 + width / 2 - room / 2);
    let scroll = scroll.unwrap_or(centered).clamp(0.0, end);
    (width, BAR_EDGE - scroll.round() as i32, scroll, end)
}

/// The add button is a bit more than half a full-size desktop, and keeps that size however
/// small the desktops get.
pub(super) fn add_width(screen_width: i32) -> i32 {
    (f64::from(full_width(screen_width)) * ADD_SIZE).round() as i32
}

/// Where the strip's row of names `row` wide starts on a screen `screen_width` wide:
/// centered, or, too long for that, as far along as shows the one shown, which is `at`
/// along the row and `width` wide.
pub(super) fn strip_start(screen_width: i32, row: i32, at: i32, width: i32) -> i32 {
    // Clear of the add button at the right end, and as far from the left.
    let edge = MENU_BAR_HEIGHT + 16;
    if row <= screen_width - edge * 2 {
        return (screen_width - row) / 2;
    }
    let centered = screen_width / 2 - at - width / 2;
    centered.clamp(screen_width - edge - row, edge)
}

thread_local! {
    /// The wallpapers of desktops that have their own, drawn at a size as their pictures in
    /// the bar show them, by path, size and when the file changed: kept from one overview to
    /// the next, as decoding a photo takes a good part of a second.
    static WALLPAPER_TILES: std::cell::RefCell<WallpaperTiles> = std::cell::RefCell::default();
}

/// Each count of desktops has its own width, so a wallpaper is kept at a few.
pub(super) type WallpaperTiles =
    crate::kept::Kept<(String, i32, i32, Option<std::time::SystemTime>), WallpaperTile, 32>;

pub(super) enum WallpaperTile {
    Reading(crate::stacks::Reading),
    Drawn(Option<cairo::ImageSurface>),
}

/// A wallpaper filling a desktop's picture `width` by `height`, cut to it as swaybg's fill
/// mode does.
pub(super) fn wallpaper_tile(path: &str, width: i32, height: i32) -> Option<cairo::ImageSurface> {
    let changed = std::fs::metadata(crate::config::expand_home(path))
        .and_then(|meta| meta.modified())
        .ok();
    let key = (path.to_string(), width, height, changed);
    WALLPAPER_TILES.with_borrow_mut(|tiles| {
        let tile = tiles.get_or_insert_with(key, || {
            let path = crate::config::expand_home(path).into();
            WallpaperTile::Reading(crate::stacks::read_on_a_thread(path, Size::from((-1, height * 2))))
        });
        let read = match tile {
            WallpaperTile::Drawn(drawn) => return drawn.clone(),
            WallpaperTile::Reading(reading) => reading.lock().ok().and_then(|mut read| read.take()),
        };
        let Some(pixels) = read else {
            text::picture_waited();
            return None;
        };
        let drawn = pixels.and_then(|pixels| draw_wallpaper_tile(pixels, width, height));
        *tile = WallpaperTile::Drawn(drawn.clone());
        drawn
    })
}

pub(super) fn draw_wallpaper_tile(
    pixels: crate::stacks::Pixels,
    width: i32,
    height: i32,
) -> Option<cairo::ImageSurface> {
    let picture = crate::stacks::pixels_surface(pixels)?;
    let tile = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
    let cr = cairo::Context::new(&tile).ok()?;
    let scale = (f64::from(width) / f64::from(picture.width())).max(f64::from(height) / f64::from(picture.height()));
    cr.translate(
        (f64::from(width) - f64::from(picture.width()) * scale) / 2.0,
        (f64::from(height) - f64::from(picture.height()) * scale) / 2.0,
    );
    cr.scale(scale, scale);
    cr.set_source_surface(&picture, 0.0, 0.0).ok()?;
    cr.paint().ok()?;
    drop(cr);
    Some(tile)
}

/// The pictures offered as a desktop's own wallpaper, from where Settings finds them.
pub(super) fn wallpaper_choices() -> Vec<String> {
    const DIRS: [&str; 3] = ["~/.local/share/backgrounds", "~/Pictures/Wallpapers", "/usr/share/backgrounds"];
    const MOST: usize = 12;
    let mut found = Vec::new();
    for dir in DIRS {
        let Ok(entries) = std::fs::read_dir(crate::config::expand_home(dir)) else {
            continue;
        };
        let mut pictures: Vec<String> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| matches!(extension.to_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp"))
            })
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        pictures.sort();
        found.extend(pictures);
    }
    found.truncate(MOST);
    found
}

/// A picture drawn by `paint` on a surface of that size.
pub(super) fn draw(width: i32, height: i32, paint: impl FnOnce(&cairo::Context)) -> Option<Picture> {
    let surface = text::canvas(width.max(1), height.max(1)).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        paint(&cr);
    }
    text::picture(surface)
}

/// The desktops' bar closed, where the menu bar was: the names in a row, centered, the current
/// one on a pill, and the add button at the right end; with where each of them is.
pub(super) fn draw_strip(
    output: Rectangle<i32, Logical>,
    names: &[String],
    active: usize,
    colors: &BarColors,
    font: &pango::FontDescription,
) -> (Option<Picture>, Vec<BarItem>) {
    let count = names.len();
    let widths: Vec<i32> = names
        .iter()
        .map(|name| text_size(name, font).0 + NAME_PADDING * 2)
        .collect();
    let row: i32 = widths.iter().sum::<i32>() + NAME_GAP * (count as i32 - 1).max(0);
    let active_at: i32 = widths.iter().take(active).map(|width| width + NAME_GAP).sum();
    let active_width = widths.get(active).copied().unwrap_or(0);
    let mut strip_items = Vec::with_capacity(count + 1);
    let strip = draw(output.size.w, MENU_BAR_HEIGHT, |cr| {
        let mut x = strip_start(output.size.w, row, active_at, active_width);
        for (index, (name, width)) in names.iter().zip(&widths).enumerate() {
            let pill = Rectangle::new(
                Point::from((x, (MENU_BAR_HEIGHT - NAME_PILL) / 2)),
                Size::from((*width, NAME_PILL)),
            );
            let ink = if index == active {
                colors.fill_pill(cr, pill);
                colors.on_ink
            } else {
                colors.ink
            };
            show_centered(cr, name, font, pill, ink);
            strip_items.push(BarItem {
                rect: Rectangle::new(output.loc + pill.loc, pill.size),
                action: BarAction::Switch(index),
            });
            x += width + NAME_GAP;
        }
        let plus = Rectangle::new(
            Point::from((output.size.w - MENU_BAR_HEIGHT - 8, 0)),
            Size::from((MENU_BAR_HEIGHT, MENU_BAR_HEIGHT)),
        );
        colors.draw_plus(cr, plus, 12.0);
        strip_items.push(BarItem {
            rect: Rectangle::new(output.loc + plus.loc, plus.size),
            action: BarAction::Add,
        });
    });
    (strip, strip_items)
}

/// A desktop's frame in the opened-up bar, behind its live picture, which is drawn over it:
/// its tile, its own wallpaper if it has one, a ring when it is the current desktop, and under
/// it its name, or the field it is being renamed in with what is typed and whether it is chosen.
pub(super) fn draw_frame(
    colors: &BarColors,
    (tile, label_height): (Size<i32, Logical>, i32),
    wallpaper: Option<&cairo::ImageSurface>,
    current: bool,
    name: &str,
    typed: Option<(&str, bool)>,
    label_font: &pango::FontDescription,
) -> Option<Picture> {
    let on_frame = Rectangle::new(Point::from((FRAME_MARGIN, FRAME_MARGIN)), tile);
    draw(
        tile.w + FRAME_MARGIN * 2,
        tile.h + label_height + FRAME_MARGIN * 2,
        |cr| {
            colors.fill_tile(cr, on_frame);
            if let Some(wallpaper) = wallpaper {
                let _ = cr.save();
                text::rounded_rectangle(
                    cr,
                    f64::from(on_frame.loc.x),
                    f64::from(on_frame.loc.y),
                    f64::from(on_frame.size.w),
                    f64::from(on_frame.size.h),
                    6.0,
                );
                cr.clip();
                let _ = cr.set_source_surface(wallpaper, f64::from(on_frame.loc.x), f64::from(on_frame.loc.y));
                let _ = cr.paint();
                let _ = cr.restore();
            }
            if current {
                colors.ring(cr, on_frame);
            }
            let on_label = Rectangle::new(
                Point::from((FRAME_MARGIN, FRAME_MARGIN + tile.h + 4)),
                Size::from((tile.w, label_height - 4)),
            );
            match typed {
                Some((typed, chosen)) => colors.field(cr, on_label, typed, chosen, label_font),
                None => show_centered(cr, name, label_font, on_label, colors.ink),
            }
        },
    )
}

/// The add button's plus, over the wallpaper's picture dimmed.
pub(super) fn draw_add_plus(size: Size<i32, Logical>) -> Option<Picture> {
    draw(size.w, size.h, |cr| {
        cr.set_source_rgba(0.0, 0.0, 0.0, ADD_DIM);
        let _ = cr.paint();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.set_line_width(1.75);
        let (x, y, arm) = (f64::from(size.w) / 2.0, f64::from(size.h) / 2.0, 9.0);
        cr.move_to(x - arm, y);
        cr.line_to(x + arm, y);
        cr.move_to(x, y - arm);
        cr.line_to(x, y + arm);
        let _ = cr.stroke();
    })
}

/// A dark disc with a cross, as the Mac shows on a desktop to take it away.
pub(super) fn draw_close(colors: &BarColors) -> Option<Picture> {
    draw(CLOSE_SIZE, CLOSE_SIZE, |cr| {
        let radius = f64::from(CLOSE_SIZE) / 2.0;
        cr.arc(radius, radius, radius - 0.5, 0.0, std::f64::consts::TAU);
        cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
        let _ = cr.fill();
        cr.set_source_rgb(colors.on_ink.0, colors.on_ink.1, colors.on_ink.2);
        cr.set_line_width(1.75);
        let arm = radius * 0.4;
        cr.move_to(radius - arm, radius - arm);
        cr.line_to(radius + arm, radius + arm);
        cr.move_to(radius + arm, radius - arm);
        cr.line_to(radius - arm, radius + arm);
        let _ = cr.stroke();
    })
}
