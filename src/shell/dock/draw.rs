use std::{path::Path, time::Instant};

use cairo::{Context, ImageSurface, LineCap, LineJoin, Matrix, Operator};
use smithay::{
    backend::renderer::element::Id,
    desktop::Window,
    utils::{IsAlive, Logical, Point, Rectangle, Size},
};

use crate::{
    config::DockPosition,
    control::ease_out,
    glass::Tier,
    media,
    menubar::{text_size, Overlay},
    stacks as folder_stacks,
    text::{self, Picture},
    windows::{is_managed, window_names},
    Nekoland,
};

use super::stacks::tile_picture;
use super::*;

/// An icon's art without the empty margin around it, fitted to a square of `size`.
pub(super) fn trimmed(mut surface: ImageSurface, size: i32) -> Option<ImageSurface> {
    let (width, height) = (surface.width(), surface.height());
    let stride = surface.stride() as usize;
    let (bounds, round) = {
        let data = surface.data().ok()?;
        let alpha = |x: i32, y: i32| {
            let at = y as usize * stride + x as usize * 4;
            u32::from_ne_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) >> 24
        };
        let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
        for y in 0..height {
            for x in 0..width {
                if alpha(x, y) > 24 {
                    left = left.min(x);
                    right = right.max(x + 1);
                    top = top.min(y);
                    bottom = bottom.max(y + 1);
                }
            }
        }
        if right <= left || bottom <= top {
            return None;
        }
        let (w, h) = (right - left, bottom - top);
        // A circle leaves its corners empty a tenth of the way in; a rounded square does not.
        let corners = [(1, 1), (9, 1), (1, 9), (9, 9)].map(|(cx, cy)| {
            alpha(
                (left + w * cx / 10).min(width - 1),
                (top + h * cy / 10).min(height - 1),
            )
        });
        let square = (w as f64 / h as f64 - 1.0).abs() < 0.1;
        let round = square && corners.iter().all(|&a| a < 24);
        ((left, top, w, h), round)
    };
    let (left, top, w, h) = bounds;
    // The bounds are in the icon's pixels; it is drawn in its points.
    let pixels = surface.device_scale().0;
    let (left, top, w, h) = (
        f64::from(left) / pixels,
        f64::from(top) / pixels,
        f64::from(w) / pixels,
        f64::from(h) / pixels,
    );
    let fit = f64::from(size) * if round { ROUND_SCALE } else { 1.0 };
    let scale = fit / w.max(h);
    let out = text::canvas(size, size).ok()?;
    {
        let cr = Context::new(&out).ok()?;
        cr.translate(
            (f64::from(size) - w * scale) / 2.0,
            (f64::from(size) - h * scale) / 2.0,
        );
        cr.scale(scale, scale);
        cr.set_source_surface(&surface, -left, -top).ok()?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok()?;
    }
    Some(out)
}

/// An application without an icon: a tile with its initial.
fn draw_initial(cr: &Context, x: f64, y: f64, size: f64, name: &str, dark: bool) {
    let (r, g, b) = ink(dark);
    text::rounded_rectangle(cr, x, y, size, size, size * 0.23);
    cr.set_source_rgba(r, g, b, 0.16);
    let _ = cr.fill();
    let initial: String = name
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(&text::font(&format!("Bold {}", (size * 0.36).round()))));
    layout.set_text(&initial);
    let (width, height) = layout.pixel_size();
    cr.set_source_rgb(r, g, b);
    cr.move_to(
        x + (size - f64::from(width)) / 2.0,
        y + (size - f64::from(height)) / 2.0,
    );
    pangocairo::functions::show_layout(cr, &layout);
}

/// How far something has come, on a line across the bottom of an icon `size` big: ink
/// over the sheet, as the design language's sliders are, edged in the sheet to stand out
/// on any icon.
fn draw_progress(cr: &Context, x: f64, y: f64, size: f64, progress: f64, dark: bool) {
    let height = (size * 0.12).max(4.0);
    let (left, width, top) = (x + size * 0.1, size * 0.8, y + size * 0.86 - height);
    let (sheet, ink) = (ink(!dark), ink(dark));
    text::rounded_rectangle(cr, left, top, width, height, height / 2.0);
    cr.set_source_rgb(sheet.0, sheet.1, sheet.2);
    let _ = cr.fill();
    text::rounded_rectangle(cr, left, top, (width * progress).max(height), height, height / 2.0);
    cr.set_source_rgb(ink.0, ink.1, ink.2);
    let _ = cr.fill();
    text::rounded_rectangle(cr, left - 0.5, top - 0.5, width + 1.0, height + 1.0, height / 2.0 + 0.5);
    cr.set_source_rgb(sheet.0, sheet.1, sheet.2);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

/// A count over the top right corner `(right, top)` of an icon `size` big: the design
/// language's solid badge.
fn draw_badge(cr: &Context, right: f64, top: f64, size: f64, text: &str, dark: bool) {
    let height = (size * BADGE_HEIGHT).round();
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(&text::font(&format!("Medium {}", (height * 0.6).round()))));
    layout.set_text(text);
    let (text_width, text_height) = layout.pixel_size();
    let width = (f64::from(text_width) + height * 0.6).max(height);
    let (x, y) = (right - width + height * 0.3, top - size * BADGE_OVERHANG);
    text::rounded_rectangle(cr, x, y, width, height, height / 2.0);
    let (r, g, b) = ink(dark);
    cr.set_source_rgb(r, g, b);
    let _ = cr.fill();
    let (r, g, b) = ink(!dark);
    cr.set_source_rgb(r, g, b);
    cr.move_to(x + (width - f64::from(text_width)) / 2.0, y + (height - f64::from(text_height)) / 2.0);
    pangocairo::functions::show_layout(cr, &layout);
}

/// The button an open folder's tile becomes, in the icon's place `(x, y, size)`: a chevron
/// toward the Dock's edge on the fan's pill.
fn paint_close_chevron(cr: &Context, (ax, ay, size): (f64, f64, f64), alpha: f64, dark: bool) {
    let (r, g, b) = ink(dark);
    // Smaller than the icons around it, so it reads as a button rather than an icon.
    let side = size * 0.6;
    let (bx, by) = (ax + (size - side) / 2.0, ay + (size - side) / 2.0);
    text::rounded_rectangle(cr, bx, by, side, side, side * 0.25);
    let (fill, edge) = if dark {
        ((0.13, 0.13, 0.15, 0.88), 0.14)
    } else {
        ((0.98, 0.98, 0.97, 0.92), 0.5)
    };
    cr.set_source_rgba(fill.0, fill.1, fill.2, fill.3 * alpha);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, edge * alpha);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let (mid, arm) = (bx + side / 2.0, side * 0.16);
    let top = by + side / 2.0 - arm / 2.0;
    cr.move_to(mid - arm, top);
    cr.line_to(mid, top + arm);
    cr.line_to(mid + arm, top);
    cr.set_source_rgba(r, g, b, alpha);
    cr.set_line_width((side * 0.06).max(1.5));
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    let _ = cr.stroke();
}

/// Rings the tile the keyboard is on and darkens the one dragged files would go to, its
/// icon at `(x, y, size)` in the Dock's picture.
fn mark_dock_tile(cr: &Context, (ax, ay, size): (f64, f64, f64), drawn: &Drawn, key: &Key) {
    let (r, g, b) = ink(drawn.dark);
    // Where dragged files would go darkens, as on the Mac: only the icon's own
    // pixels, which are all this picture has there.
    if drawn.focused.as_ref() == Some(key) {
        let ring = 1.5;
        let out = 3.0 + ring / 2.0;
        text::rounded_rectangle(
            cr,
            ax - out,
            ay - out,
            size + 2.0 * out,
            size + 2.0 * out,
            size * 0.25,
        );
        cr.set_source_rgb(r, g, b);
        cr.set_line_width(ring);
        let _ = cr.stroke();
    }
    if drawn.target.as_ref() == Some(key) {
        let _ = cr.save();
        cr.set_operator(Operator::Atop);
        cr.rectangle(ax, ay, size, size);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        let _ = cr.fill();
        let _ = cr.restore();
    }
}

/// A name on a small pane of glass, as shown over a pointed-at icon.
fn label_picture(name: &str, height: i32, radius: i32, points: f64, dark: bool) -> Option<Picture> {
    let font = text::font(&points.to_string());
    let (text_width, text_height) = text_size(name, &font);
    let width = text_width + 20;
    let surface = text::canvas(width, height).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        paint_pane(
            &cr,
            f64::from(width),
            f64::from(height),
            f64::from(radius),
            dark,
            Tier::Menu,
        );
        let layout = text::new_layout(&cr);
        layout.set_font_description(Some(&font));
        layout.set_text(name);
        let (r, g, b) = ink(dark);
        cr.set_source_rgb(r, g, b);
        cr.move_to(10.0, f64::from(height - text_height) / 2.0);
        pangocairo::functions::show_layout(&cr, &layout);
    }
    text::picture(surface)
}

/// The pane of window pictures: a card for each window with its icon and title, the card
/// under the pointer shaded with its close button showing. The pictures themselves are
/// drawn live over it.
fn draw_preview(
    size: Size<i32, Logical>,
    cards: &[Rectangle<i32, Logical>],
    origin: Point<i32, Logical>,
    titles: &[String],
    icon: Option<&ImageSurface>,
    hovered: Option<usize>,
    close_hovered: bool,
    dark: bool,
) -> Option<Picture> {
    let surface = text::canvas(size.w, size.h).ok()?;
    {
        let cr = Context::new(&surface).ok()?;
        paint_pane(
            &cr,
            f64::from(size.w),
            f64::from(size.h),
            f64::from(PREVIEW_RADIUS),
            dark,
            Tier::Menu,
        );
        let (r, g, b) = ink(dark);
        let font = text::font("9.75");
        for (index, (card, title)) in cards.iter().zip(titles).enumerate() {
            let card = Rectangle::<i32, Logical>::new(card.loc - origin, card.size);
            let (x, y) = (f64::from(card.loc.x), f64::from(card.loc.y));
            let lit = hovered == Some(index);
            if lit {
                text::rounded_rectangle(&cr, x, y, f64::from(card.size.w), f64::from(card.size.h), f64::from(crate::radius::INNER));
                cr.set_source_rgba(r, g, b, 0.10);
                cr.fill().ok()?;
            }
            let header_y = y + f64::from(CARD_PADDING);
            if let Some(icon) = icon {
                cr.set_source_surface(icon, x + f64::from(CARD_PADDING) + 2.0, header_y + 4.0)
                    .ok()?;
                cr.paint().ok()?;
            }
            let layout = text::new_layout(&cr);
            layout.set_font_description(Some(&font));
            layout.set_text(title);
            layout.set_width((CARD_WIDTH - CARD_PADDING * 2 - 16 - 12 - CLOSE - 6) * pango::SCALE);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            let text_height = layout.pixel_size().1;
            cr.set_source_rgb(r, g, b);
            cr.move_to(
                x + f64::from(CARD_PADDING + 2 + 16 + 6),
                header_y + f64::from(CARD_HEADER - text_height) / 2.0,
            );
            pangocairo::functions::show_layout(&cr, &layout);

            let shot = Preview::shot(card);
            text::rounded_rectangle(
                &cr,
                f64::from(shot.loc.x),
                f64::from(shot.loc.y),
                f64::from(shot.size.w),
                f64::from(shot.size.h),
                6.0,
            );
            cr.set_source_rgba(0.0, 0.0, 0.0, if dark { 0.25 } else { 0.10 });
            cr.fill().ok()?;

            if lit {
                let button = Preview::close_button(card);
                let (cx, cy) = (
                    f64::from(button.loc.x) + f64::from(CLOSE) / 2.0,
                    f64::from(button.loc.y) + f64::from(CLOSE) / 2.0,
                );
                cr.arc(cx, cy, f64::from(CLOSE) / 2.0, 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(r, g, b, if close_hovered { 0.22 } else { 0.10 });
                cr.fill().ok()?;
                let (r2, g2, b2) = ink_2(dark);
                cr.set_source_rgb(r2, g2, b2);
                cr.set_line_width(1.6);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.move_to(cx - 3.5, cy - 3.5);
                cr.line_to(cx + 3.5, cy + 3.5);
                cr.move_to(cx + 3.5, cy - 3.5);
                cr.line_to(cx - 3.5, cy + 3.5);
                cr.stroke().ok()?;
            }
        }
    }
    text::picture(surface)
}

impl Nekoland {
    /// Brings the Dock up to date before a frame: what it shows, where everything is on
    /// its way, and what opens over it.
    pub fn refresh_dock(&mut self) {
        self.take_read_file_icons();
        self.open_listed_stack();
        let now = Instant::now();
        let dt = self
            .dock
            .last_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f64().min(0.1));
        self.dock.last_tick = Some(now);
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        let turned = pointer
            .zip(self.dock_frame())
            .map(|(pos, frame)| frame.point(pos));
        let dark = self.menu_bar_dark();
        let menu_open = self.menu_bar.menu().is_some();
        self.refresh_media(now, dt);

        let mut tiles = self.dock_tiles();
        let running = |tiles: &[Tile], app_id: &str| {
            tiles.iter().any(|tile| {
                matches!(tile, Tile::App { app_id: id, running: true, .. } if id.eq_ignore_ascii_case(app_id))
            })
        };
        self.dock
            .launching
            .retain(|(app_id, at)| !running(&tiles, app_id) && at.elapsed() < LAUNCH_TIMEOUT);
        self.dock
            .minimizing
            .retain(|(window, _, at)| window.alive() && at.elapsed().as_secs_f64() < MINIMIZE_TIME);
        self.dock
            .restoring
            .retain(|(window, _, at)| window.alive() && at.elapsed().as_secs_f64() < MINIMIZE_TIME);

        let gap = self.make_room_for_drag(&mut tiles, turned);
        if self
            .dock
            .tiles
            .iter()
            .map(Tile::key)
            .ne(tiles.iter().map(Tile::key))
        {
            self.dock.hovered = None;
            self.dock.press = None;
        }
        let (spans, width) = Self::lay_out(&tiles, gap, self.dock_sizes());

        // Everything moves toward where it goes.
        let approach = 1.0 - (-dt / (MOVE_TIME / 3.0)).exp();
        if self.dock.shown_width == 0.0 {
            self.dock.shown_width = f64::from(width);
        }
        self.dock.shown_width += (f64::from(width) - self.dock.shown_width) * approach;
        let step = dt / SLIDE_TIME;
        self.dock.hidden = if self.dock_wanted(pointer) {
            (self.dock.hidden - step).max(0.0)
        } else {
            (self.dock.hidden + step).min(1.0)
        };
        if (self.dock.shown_width - f64::from(width)).abs() < 0.5 {
            self.dock.shown_width = f64::from(width);
        }
        self.move_tiles(&tiles, &spans, width, turned, menu_open, dt);
        self.dock.tiles = tiles;
        self.dock.spans = spans;
        self.dock.width = width;

        if menu_open || !self.dock_shown() {
            self.close_dock_stack();
            self.close_media_card();
        }
        self.refresh_card(dark, now, dt);
        self.refresh_preview(pointer, dark, menu_open, now);
        self.refresh_stack(pointer, dark, false);
        self.refresh_stack(None, dark, true);
        // A hidden Dock is drawn again as it comes back, against what it last showed.
        if self.dock_shown() {
            self.draw_dock(dark, now);
        }
        self.dock_badges();
        self.refresh_dock_popups(dark, menu_open);
    }

    /// A dragged icon leaves its place, and the others of its kind make room where it
    /// would go: kept applications after the button for all of them, folders after the
    /// line at the right end. Returns where the room is among `tiles`.
    fn make_room_for_drag(&mut self, tiles: &mut Vec<Tile>, turned: Option<Point<f64, Logical>>) -> Option<usize> {
        // One dragged from the grid leaves its place only to take a new one.
        let mut gap = None;
        let dragged = match &self.dock.drag {
            Some(drag) => Some((drag.what.key(), matches!(drag.what, Dragged::Stack { .. }), true)),
            None => self
                .dock
                .incoming
                .as_ref()
                .filter(|_| self.apps_shown())
                .map(|(app_id, _)| (Key::App(app_id.clone()), false, false)),
        };
        if let Some((key, stack, leaves)) = dragged {
            let kept = tiles.clone();
            tiles.retain(|tile| tile.key() != key);
            let (start, alike): (usize, fn(&Tile) -> bool) = match stack {
                false => (1, |tile| matches!(tile, Tile::App { kept: true, .. })),
                true => (
                    tiles
                        .iter()
                        .position(|tile| *tile == Tile::Separator("right"))
                        .map_or(tiles.len(), |at| at + 1),
                    |tile| matches!(tile, Tile::Stack { .. }),
                ),
            };
            let count = tiles[start..].iter().take_while(|tile| alike(tile)).count();
            let (spans, width) = Self::lay_out(tiles, None, self.dock_sizes());
            let slot = match (turned, self.dock_rect_of(width)) {
                (Some(pos), Some(rect)) if pos.y >= f64::from(rect.loc.y) - REMOVE_DISTANCE => {
                    let x = pos.x - f64::from(rect.loc.x);
                    Some(
                        spans[start..start + count]
                            .iter()
                            .filter(|(start, width)| f64::from(start + width / 2) < x)
                            .count(),
                    )
                }
                _ => None,
            };
            gap = slot.map(|slot| slot + start);
            if let Some(drag) = self.dock.drag.as_mut() {
                drag.slot = slot;
            }
            if let Some((_, incoming)) = self.dock.incoming.as_mut() {
                *incoming = slot;
            }
            if !leaves && slot.is_none() {
                *tiles = kept;
            }
        }
        gap
    }

    /// Moves each tile on its way: toward its place across the Dock, lifted or grown by
    /// how near the pointer is, and its dot toward the size it has.
    fn move_tiles(
        &mut self,
        tiles: &[Tile],
        spans: &[(i32, i32)],
        width: i32,
        turned: Option<Point<f64, Logical>>,
        menu_open: bool,
        dt: f64,
    ) {
        let approach = 1.0 - (-dt / (MOVE_TIME / 3.0)).exp();
        let hovered_key = self
            .dock
            .hovered
            .filter(|_| !menu_open && self.dock.drag.is_none())
            .and_then(|index| self.dock.tiles.get(index))
            .map(Tile::key);
        // As on the Mac, icons grow by how near the pointer is to where each would be at
        // its size, while it is over the Dock or the icons grown out of it.
        let magnify = self.magnify_scale();
        let rise = f64::from(self.dock_rise());
        let pointed = turned.filter(|pos| {
            magnify > 1.0
                && !menu_open
                && self.dock.drag.is_none()
                && self.dock.resizing.is_none()
                && self.dock.stack.is_none()
                && self.dock_shown()
                && self.dock_rect().is_some_and(|rect| {
                    let rect = rect.to_f64();
                    pos.x >= rect.loc.x
                        && pos.x < rect.loc.x + rect.size.w
                        && pos.y >= rect.loc.y - rise
                        && pos.y < rect.loc.y + rect.size.h
                })
        });
        let base = self.dock_rect_of(width).map(|rect| f64::from(rect.loc.x));
        let s = self.dock_sizes();
        let range = MAGNIFY_RANGE * f64::from(s.art + s.gap);
        let zoom_to = |start: i32, tile_width: i32| match (pointed, base) {
            (Some(pos), Some(left)) => {
                let distance = (pos.x - (left + f64::from(start) + f64::from(tile_width) / 2.0)).abs();
                magnification(distance / range, magnify)
            }
            _ => 1.0,
        };
        // While a menu or a stack opened from the Dock is open, its icons stay as they were,
        // as on the Mac.
        let held = self.dock.stack.is_some()
            || self.dock.card.as_ref().is_some_and(|card| card.closing.is_none())
            || self
                .menu_bar
                .menu()
                .is_some_and(|open| open.title.is_none());
        let follow = if held {
            0.0
        } else {
            1.0 - (-dt / MAGNIFY_TIME).exp()
        };
        let old = std::mem::take(&mut self.dock.motions);
        self.dock.motions = tiles
            .iter()
            .zip(spans)
            .map(|(tile, (target, tile_width))| {
                let key = tile.key();
                // Magnified icons grow instead of lifting.
                // What plays is not an icon: it neither lifts nor grows.
                let icon = !matches!(tile, Tile::Media(_));
                let lift_to = if Some(&key) == hovered_key.as_ref() && magnify <= 1.0 && icon {
                    1.0
                } else {
                    0.0
                };
                let zoom_to = if icon { zoom_to(*target, *tile_width) } else { 1.0 };
                let dot_to = match tile {
                    Tile::App { active: true, .. } => ACTIVE_DOT,
                    _ => DOT,
                };
                match old.iter().find(|motion| motion.key == key) {
                    Some(motion) => {
                        let mut x = motion.x + (f64::from(*target) - motion.x) * approach;
                        if (x - f64::from(*target)).abs() < 0.5 {
                            x = f64::from(*target);
                        }
                        let step = dt / LIFT_TIME;
                        let lift = if lift_to > motion.lift {
                            (motion.lift + step).min(1.0)
                        } else {
                            (motion.lift - step).max(0.0)
                        };
                        let mut zoom = motion.zoom + (zoom_to - motion.zoom) * follow;
                        if (zoom - zoom_to).abs() < 0.002 {
                            zoom = zoom_to;
                        }
                        let (mut dot, mut dot_speed) = (motion.dot, motion.dot_speed);
                        crate::motion::swing(&mut dot, &mut dot_speed, dot_to, DOT_RATE, DOT_DAMPING, dt);
                        if !self.config.animations || ((dot - dot_to).abs() < 0.01 && dot_speed.abs() < 0.1) {
                            (dot, dot_speed) = (dot_to, 0.0);
                        }
                        Motion { key, x, lift, zoom, dot, dot_speed }
                    }
                    None => Motion {
                        key,
                        x: f64::from(*target),
                        lift: 0.0,
                        zoom: 1.0,
                        dot: dot_to,
                        dot_speed: 0.0,
                    },
                }
            })
            .collect();
    }

    /// How big a tile is drawn now, and how solid: smaller while pressed, coming back with
    /// a little bounce, and breathing while its application starts.
    fn tile_scale(&self, tile: &Tile) -> (f64, f64) {
        let key = tile.key();
        if let Some(press) = self.dock.press.as_ref().filter(|press| press.key == key) {
            let t = press.at.elapsed().as_secs_f64() / PRESS_TIME;
            return (1.0 - (1.0 - PRESSED_SCALE) * ease_out(t), 1.0);
        }
        if let Some((_, at)) = self.dock.bounce.as_ref().filter(|(bounced, _)| *bounced == key) {
            let t = at.elapsed().as_secs_f64() / BOUNCE_TIME;
            if t < 1.0 {
                return (PRESSED_SCALE + (1.0 - PRESSED_SCALE) * ease_out_back(t), 1.0);
            }
        }
        if let Tile::App { app_id, .. } = tile {
            if let Some((_, at)) = self.dock.launching.iter().find(|(id, _)| id == app_id) {
                let phase = at.elapsed().as_secs_f64() / BREATHE_TIME * std::f64::consts::TAU;
                let breath = (1.0 - phase.cos()) / 2.0;
                return (1.0 - 0.1 * breath, 1.0 - 0.4 * breath);
            }
        }
        (1.0, 1.0)
    }

    /// Draws the media tile in a picture of its own, where it changed.
    fn draw_media(&mut self, dark: bool) {
        let Some(index) = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Media(_)))
        else {
            self.dock.media_layer = None;
            return;
        };
        let Tile::Media(face) = &self.dock.tiles[index] else {
            return;
        };
        let art = self.dock_sizes().art;
        let cover_of = self
            .dock
            .media
            .as_ref()
            .and_then(|media| media.player.as_ref())
            .and_then(|player| player.art.clone());
        let drawn = (face.clone(), art, dark, cover_of);
        if self
            .dock
            .media_layer
            .as_ref()
            .is_some_and(|layer| layer.drawn.as_ref() == Some(&drawn))
        {
            return;
        }
        let face = face.clone();
        let width = self.dock.tiles[index].width(art);
        let pad = media_pad(art);
        let Ok(surface) = text::canvas(width + 2 * pad, art) else {
            return;
        };
        let waits = text::icon_waits();
        let cover = self.dock.media.as_mut().and_then(|media| {
            media
                .cover(64 * text::picture_scale())
                .map(|(cover, _)| cover.clone())
        });
        if let Ok(cr) = Context::new(&surface) {
            media::draw_tile(
                &cr,
                (f64::from(pad), 0.0, f64::from(art)),
                &face,
                cover.as_ref(),
                dark,
            );
        }
        self.dock.media_layer = text::picture(surface).map(|picture| MediaLayer {
            picture,
            drawn: (text::icon_waits() == waits).then_some(drawn),
        });
    }

    /// Spring-loading: files held over a folder open it in the file manager, and over an
    /// application bring its windows forward, where the drag goes on. `target` is the tile
    /// they are held over.
    fn spring_load(&mut self, target: Option<Key>) {
        let held = target.filter(|key| matches!(key, Key::Stack(_) | Key::App(_)));
        let mut sprung = None;
        match (&mut self.dock.spring, held) {
            (Some((was, at, opened)), Some(held)) if *was == held => {
                if !*opened && at.elapsed().as_secs_f64() >= SPRING_TIME {
                    *opened = true;
                    sprung = Some(held);
                }
            }
            (spring, held) => *spring = held.map(|held| (held, Instant::now(), false)),
        }
        match sprung {
            Some(Key::Stack(folder)) => open_path(&folder),
            Some(Key::App(app_id)) => self.bring_app(&app_id),
            _ => {}
        }
    }

    /// Where each tile is drawn, as `Drawn::placed` keeps it, `offsets` being how far
    /// magnified icons push each aside.
    fn placed_tiles(&self, offsets: &[f64]) -> Vec<(i32, u16, u8, u8, u16, u16)> {
        self.dock
            .tiles
            .iter()
            .zip(&self.dock.motions)
            .zip(offsets)
            .map(|((tile, motion), offset)| {
                let (scale, alpha) = self.tile_scale(tile);
                (
                    ((motion.x + offset) * 2.0).round() as i32,
                    ((motion.lift * LIFT + self.hop(tile)) * 4.0).round() as u16,
                    (scale * 200.0).round() as u8,
                    (alpha * 100.0).round() as u8,
                    (motion.zoom * 1000.0).round() as u16,
                    (motion.dot * 20.0).round() as u16,
                )
            })
            .collect()
    }

    /// Draws the Dock's pane `width` long again when what it is drawn as changed. Returns
    /// `None` when there was no picture to draw it in.
    fn draw_dock_pane(&mut self, width: i32, dark: bool, s: Sizes) -> Option<()> {
        let (glass, side) = (self.config.dock_glass, self.config.dock_position);
        let turn = |long: i32, high: i32| match side {
            DockPosition::Bottom => (long, high),
            _ => (high, long),
        };
        let pane_drawn = (width, dark, glass, side, s.height, s.radius);
        // Whatever forgot what was drawn, as a change of scale, forgets the pane too.
        if self.dock.drawn.is_none()
            || self.dock.pane_drawn != Some(pane_drawn)
            || self.dock.picture.is_none()
        {
            let (pane_width, pane_height) = turn(width.max(1), s.height);
            let pane = text::canvas(pane_width, pane_height).ok()?;
            if let Ok(cr) = Context::new(&pane) {
                // Without glass under it, its tint is the more solid one, to read on.
                paint_pane(
                    &cr,
                    f64::from(pane_width),
                    f64::from(pane_height),
                    f64::from(s.radius),
                    dark,
                    if glass { Tier::Bar } else { Tier::Menu },
                );
            }
            self.dock.picture = text::picture(pane);
            self.dock.pane_drawn = Some(pane_drawn);
        }
        Some(())
    }

    fn draw_dock(&mut self, dark: bool, now: Instant) {
        if self
            .dock
            .bounce
            .as_ref()
            .is_some_and(|(_, at)| now.duration_since(*at).as_secs_f64() > BOUNCE_TIME)
        {
            self.dock.bounce = None;
        }
        let width = self.dock_rect().map_or(0, |rect| rect.size.w);
        let glass = self.config.dock_glass;
        let s = self.dock_sizes();
        let rise = self.dock_rise();
        let offsets = self.magnified_offsets().0;
        let target = self
            .dock
            .dnd
            .as_ref()
            .and(self.dock.pointer)
            .and_then(|pos| self.dock_tile_at(pos))
            .and_then(|index| self.dock.tiles.get(index))
            .filter(|tile| matches!(tile, Tile::App { .. } | Tile::Stack { .. } | Tile::Trash { .. }))
            .map(Tile::key);
        self.spring_load(target.clone());
        let drawn = Drawn {
            target,
            focused: self.dock_keyboard_index().map(|index| self.dock.tiles[index].key()),
            // Until a folder has gone all the way back in, its tile is still the button that
            // closed it: the folder's own icon returns where the last item lands.
            opened: (self.dock.stack.as_ref())
                .or(self.dock.closing.as_ref())
                .map(|stack| stack.folder.clone()),
            day: text::today(),
            dark,
            glass,
            art: s.art,
            width,
            rise,
            placed: self.placed_tiles(&offsets),
        };
        self.draw_media(dark);
        if self.dock.drawn.as_ref() == Some(&drawn)
            && same_for_icons(&self.dock.drawn_tiles, &self.dock.tiles)
            && self.dock.picture.is_some()
        {
            return;
        }

        let side = self.config.dock_position;
        let turn = |long: i32, high: i32| match side {
            DockPosition::Bottom => (long, high),
            _ => (high, long),
        };
        if self.draw_dock_pane(width, dark, s).is_none() {
            return;
        }
        // Icons are read at the biggest they grow to, and drawn down to the size they are.
        // While the Dock is resized its icons are scaled from the size it started at, rather
        // than made again at each size it passes; they are made once more when it is let go.
        let art = self.dock.resizing.map_or(s.art, |(_, start)| start);
        let big = (f64::from(art) * self.magnify_scale()).ceil() as i32;
        let (icons_width, icons_height) = turn(width.max(1), s.height + rise);
        let Ok(surface) = text::canvas(icons_width, icons_height) else {
            return;
        };
        let tiles = self.dock.tiles.clone();
        let waits = text::icon_waits();
        {
            let Ok(cr) = Context::new(&surface) else {
                return;
            };
            // Drawn as at the bottom, and turned onto the side.
            match side {
                DockPosition::Bottom => {}
                DockPosition::Left => {
                    cr.transform(Matrix::new(0.0, 1.0, -1.0, 0.0, f64::from(icons_width), 0.0))
                }
                DockPosition::Right => cr.transform(Matrix::new(0.0, 1.0, 1.0, 0.0, 0.0, 0.0)),
            }
            for (tile, placed) in tiles.iter().zip(&drawn.placed) {
                let (ax, ay, size) = self.paint_dock_tile(&cr, tile, placed, &drawn, s, big);
                mark_dock_tile(&cr, (ax, ay, size), &drawn, &tile.key());
            }
        }
        self.dock.icons_picture = text::picture(surface);
        self.dock.drawn = (text::icon_waits() == waits).then_some(drawn);
        self.dock.drawn_tiles = tiles;
    }

    /// Paints a tile of the Dock where `placed` has it, as at the bottom, and returns
    /// where its icon is and how large, in the Dock's own picture.
    fn paint_dock_tile(
        &mut self,
        cr: &Context,
        tile: &Tile,
        &(x, lift, scale, alpha, zoom, dot): &(i32, u16, u8, u8, u16, u16),
        drawn: &Drawn,
        s: Sizes,
        big: i32,
    ) -> (f64, f64, f64) {
        let (side, dark, rise) = (self.config.dock_position, drawn.dark, drawn.rise);
        let (r, g, b) = ink(dark);
        let x = f64::from(x) / 2.0;
        let zoom = f64::from(zoom) / 1000.0;
        let art = f64::from(s.art) * zoom;
        let y = f64::from(rise + s.pad + s.art) - art - f64::from(lift) / 4.0;
        let (scale, alpha) = (f64::from(scale) / 200.0, f64::from(alpha) / 100.0);
        // Pressed and breathing icons shrink around their middle.
        let inset = art * (1.0 - scale) / 2.0;
        let (ax, ay, size) = (x + inset, y + inset, art * scale);
        match tile {
            Tile::Apps => {
                cr.set_source_rgba(r, g, b, alpha);
                for row in -1..=1 {
                    for column in -1..=1 {
                        cr.arc(
                            x + art / 2.0 + f64::from(column) * art * 0.3 * scale,
                            y + art / 2.0 + f64::from(row) * art * 0.3 * scale,
                            art * 0.075 * scale,
                            0.0,
                            std::f64::consts::TAU,
                        );
                        let _ = cr.fill();
                    }
                }
            }
            Tile::Separator(_) => {
                let line = f64::from(s.art) * 0.8;
                cr.set_source_rgba(r, g, b, 0.18);
                cr.rectangle(
                    x,
                    f64::from(rise + s.pad) + (f64::from(s.art) - line) / 2.0,
                    1.0,
                    line,
                );
                let _ = cr.fill();
            }
            Tile::App {
                name,
                icon,
                running,
                badge,
                progress,
                ..
            } => {
                let image = icon.as_deref().and_then(|icon| self.dock_icon(icon, big, dark));
                let _ = cr.save();
                stand_upright(cr, side, ax + size / 2.0, ay + size / 2.0);
                match image {
                    Some(image) => paint_scaled(cr, &image, ax, ay, size / f64::from(big), alpha),
                    None => draw_initial(cr, ax, ay, size, name, dark),
                }
                if let Some(progress) = progress {
                    draw_progress(cr, ax, ay, size, f64::from(*progress) / 1000.0, dark);
                }
                if let Some(badge) = badge {
                    draw_badge(cr, ax + size, ay, size, badge, dark);
                }
                let _ = cr.restore();
                if *running && self.config.dock_indicators {
                    let dot = f64::from(dot) / 20.0;
                    text::rounded_rectangle(
                        cr,
                        x + art / 2.0 - dot / 2.0,
                        f64::from(rise + s.height) - 4.0 - DOT,
                        dot,
                        DOT,
                        DOT / 2.0,
                    );
                    cr.set_source_rgb(r, g, b);
                    let _ = cr.fill();
                }
            }
            // A window's picture is drawn over the Dock on its own, with nothing behind it;
            // what plays is drawn apart, in its own picture.
            Tile::Window { .. } | Tile::Media(_) => {}
            // An open folder's tile closes it, as the Mac's does: a chevron toward the
            // Dock's edge, on the fan's pill.
            Tile::Stack { path, .. } if drawn.opened.as_ref() == Some(path) => {
                paint_close_chevron(cr, (ax, ay, size), alpha, dark);
            }
            Tile::Stack {
                path, show, covers, ..
            } => {
                // As a stack, its newest items piled up, the newest on top.
                let piled: &[Item] = if *show == Show::Stack { covers } else { &[] };
                self.paint_stack_tile(cr, (path, piled), (ax, ay, size), (zoom, alpha), big, dark);
            }
            Tile::Trash { full } => {
                let name = if *full { "user-trash-full" } else { "user-trash" };
                if let Some(icon) = self.dock_icon(name, big, dark) {
                    let _ = cr.save();
                    stand_upright(cr, side, ax + size / 2.0, ay + size / 2.0);
                    paint_scaled(cr, &icon, ax, ay, size / f64::from(big), alpha);
                    let _ = cr.restore();
                }
            }
        }
        (ax, ay, size)
    }

    /// A kept folder's tile at `(x, y, size)`: the items `piled` up, the newest on top, or
    /// the folder's own icon when there are none to pile.
    fn paint_stack_tile(
        &mut self,
        cr: &Context,
        (path, piled): (&Path, &[Item]),
        (ax, ay, size): (f64, f64, f64),
        (zoom, alpha): (f64, f64),
        big: i32,
        dark: bool,
    ) {
        let _ = cr.save();
        stand_upright(cr, self.config.dock_position, ax + size / 2.0, ay + size / 2.0);
        let images: Vec<ImageSurface> = piled.iter().filter_map(|item| self.file_icon(item, dark)).collect();
        if images.is_empty() {
            if let Some(icon) = self.folder_icon(path, big, dark) {
                let _ = cr.save();
                cr.translate(ax, ay);
                folder_stacks::paint_fitted(cr, &icon, size, alpha);
                let _ = cr.restore();
            }
        }
        for (index, image) in images.iter().enumerate().rev() {
            let (turn, shrink) = [(0.0, 1.0), (-0.08, 0.9), (0.08, 0.82)][index];
            let piece = size * shrink;
            let _ = cr.save();
            cr.translate(ax + size / 2.0, ay + size / 2.0 - index as f64 * 2.0 * zoom);
            cr.rotate(turn);
            cr.translate(-piece / 2.0, -piece / 2.0);
            folder_stacks::paint_fitted(cr, image, piece, alpha);
            let _ = cr.restore();
        }
        let _ = cr.restore();
    }

    /// Opens, keeps or closes the pictures of the pointed-at application's windows.
    fn refresh_preview(
        &mut self,
        pointer: Option<Point<f64, Logical>>,
        dark: bool,
        menu_open: bool,
        now: Instant,
    ) {
        let quiet = !menu_open
            && self.dock.press.is_none()
            && self.dock.drag.is_none()
            && self.dock.stack.is_none()
            && self.dock.dnd.is_none()
            && self.overview.is_none()
            && self.dock_shown();
        let candidate =
            self.dock
                .hovered
                .filter(|_| quiet)
                .and_then(|index| match self.dock.tiles.get(index) {
                    Some(Tile::App {
                        app_id,
                        running: true,
                        ..
                    }) => Some((index, app_id.clone())),
                    _ => None,
                });
        let showing = self.dock.preview.as_ref().map(|preview| preview.app_id.clone());
        let dock_top = f64::from(self.dock_rect().map_or(0, |rect| rect.loc.y));
        let frame = self.dock_frame();
        let target = match (&candidate, showing) {
            _ if !quiet => None,
            // Resting long enough on an icon, or moving to another while pictures show.
            (Some((_, app_id)), showing)
                if showing.is_some()
                    || self
                        .dock
                        .hovered_since
                        .is_some_and(|since| now.duration_since(since) >= PREVIEW_DELAY) =>
            {
                Some(app_id.clone())
            }
            (_, Some(showing)) => {
                let Some(preview) = self.dock.preview.as_mut() else {
                    return;
                };
                // Over the pictures, or on the way down to the icon.
                let inside = pointer.zip(frame).is_some_and(|(pos, frame)| {
                    let (pos, rect) = (frame.point(pos), frame.unrect(preview.rect.to_f64()));
                    pos.x >= rect.loc.x
                        && pos.x < rect.loc.x + rect.size.w
                        && pos.y >= rect.loc.y
                        && pos.y < dock_top
                });
                if inside {
                    preview.away = None;
                    Some(showing)
                } else {
                    let away = *preview.away.get_or_insert(now);
                    (now.duration_since(away) < PREVIEW_LINGER).then_some(showing)
                }
            }
            _ => None,
        };
        let Some(app_id) = target else {
            self.dock.preview = None;
            return;
        };
        // Moving to another icon while pictures show changes them without fading in again.
        let opened = self.dock.preview.as_ref().map_or(now, |preview| preview.opened);
        if self
            .dock
            .preview
            .as_ref()
            .is_some_and(|preview| preview.app_id != app_id)
        {
            self.dock.preview = None;
        }
        self.show_preview(app_id, pointer, dark, opened, candidate.is_some());
    }

    /// Shows the pictures of `app_id`'s windows over its icon, drawn again where they
    /// changed; `opened` is when they first showed, and `pointed` whether its icon is
    /// pointed at, which keeps them from going away.
    fn show_preview(
        &mut self,
        app_id: String,
        pointer: Option<Point<f64, Logical>>,
        dark: bool,
        opened: Instant,
        pointed: bool,
    ) {
        let windows: Vec<Window> = self
            .dock_windows()
            .into_iter()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .collect();
        let (Some(output), Some(index)) = (
            self.output_rect(),
            self.dock
                .tiles
                .iter()
                .position(|tile| matches!(tile, Tile::App { app_id: id, .. } if *id == app_id)),
        ) else {
            self.dock.preview = None;
            return;
        };
        let fits =
            ((output.size.w - 24 - PREVIEW_PADDING * 2 + CARD_GAP) / (CARD_WIDTH + CARD_GAP)).max(1) as usize;
        let windows: Vec<Window> = windows.into_iter().take(fits).collect();
        if windows.is_empty() {
            self.dock.preview = None;
            return;
        }
        let count = windows.len() as i32;
        let size = Size::from((
            PREVIEW_PADDING * 2 + count * CARD_WIDTH + (count - 1) * CARD_GAP,
            PREVIEW_PADDING * 2 + CARD_PADDING * 2 + CARD_HEADER + 6 + SHOT_HEIGHT,
        ));
        let Some(loc) = self.popup_loc(index, true, size) else {
            return;
        };
        let rect = Rectangle::new(loc, size);
        let cards: Vec<Rectangle<i32, Logical>> = (0..count)
            .map(|i| {
                Rectangle::new(
                    (
                        rect.loc.x + PREVIEW_PADDING + i * (CARD_WIDTH + CARD_GAP),
                        rect.loc.y + PREVIEW_PADDING,
                    )
                        .into(),
                    (CARD_WIDTH, size.h - PREVIEW_PADDING * 2).into(),
                )
            })
            .collect();
        let hovered = pointer.and_then(|pos| cards.iter().position(|card| card.to_f64().contains(pos)));
        let close_hovered = hovered
            .zip(pointer)
            .is_some_and(|(index, pos)| Preview::close_button(cards[index]).to_f64().contains(pos));
        let titles: Vec<String> = windows.iter().map(|window| window_names(window).0).collect();
        let key = (titles.clone(), hovered, close_hovered, dark);
        let icon = self.apps.info(&app_id).icon_name.clone();
        let stale = self
            .dock
            .preview
            .as_ref()
            .is_none_or(|preview| preview.drawn.as_ref() != Some(&key) || preview.picture.is_none());
        let waits = text::icon_waits();
        let picture = if stale {
            let header_icon = icon.as_deref().and_then(|icon| self.dock_icon(icon, 16, dark));
            draw_preview(
                size,
                &cards,
                rect.loc,
                &titles,
                header_icon.as_ref(),
                hovered,
                close_hovered,
                dark,
            )
        } else {
            self.dock
                .preview
                .as_mut()
                .and_then(|preview| preview.picture.take())
        };
        let away = self.dock.preview.as_ref().and_then(|preview| preview.away);
        self.dock.preview = Some(Preview {
            app_id,
            windows,
            rect,
            cards,
            away: if pointed { None } else { away },
            opened,
            picture,
            drawn: (text::icon_waits() == waits).then_some(key),
        });
    }

    /// The name over the pointed-at icon, and the icon being dragged with its tag.
    fn refresh_dock_popups(&mut self, dark: bool, menu_open: bool) {
        let named = self
            .dock_keyboard_index()
            .or(self.dock.hovered)
            .filter(|_| {
                !menu_open
                    && self.dock.drag.is_none()
                    && self.dock.preview.is_none()
                    && self.dock.stack.is_none()
            })
            .and_then(|index| self.dock.tiles.get(index))
            .and_then(|tile| Some((tile.key(), tile.name()?.to_string())));
        self.dock.label = match named {
            Some((key, name)) => match self.dock.label.take() {
                Some(label) if label.0 == key && label.1 == dark => Some(label),
                // From one icon's name to the next's, without fading in again.
                previous => {
                    let opened = previous.map_or_else(Instant::now, |label| label.3);
                    label_picture(&name, LABEL_HEIGHT, LABEL_RADIUS, 9.75, dark)
                        .map(|picture| (key, dark, picture, opened))
                }
            },
            None => None,
        };
        if self
            .dock
            .poof
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed().as_secs_f64() >= FADE_OUT_TIME)
        {
            self.dock.poof = None;
        }

        let Some(drag) = &self.dock.drag else {
            self.dock.held = None;
            self.dock.tag = None;
            return;
        };
        let removing = drag.slot.is_none() && drag.kept;
        if self.dock.held.as_ref().is_none_or(|(_, read)| !read) {
            let size = (f64::from(self.dock_sizes().art) * HELD_SCALE).round() as i32;
            let waits = text::icon_waits();
            let (image, name) = match &drag.what {
                Dragged::App { app_id, icon } => {
                    let (icon, name) = (icon.clone(), app_id.clone());
                    (
                        icon.as_deref().and_then(|icon| self.dock_icon(icon, size, dark)),
                        name,
                    )
                }
                Dragged::Stack { path, .. } => {
                    let path = path.clone();
                    (self.folder_icon(&path, size, dark), folder_stacks::folder_name(&path))
                }
            };
            let held = text::canvas(size, size).ok().and_then(|surface| {
                {
                    let cr = Context::new(&surface).ok()?;
                    match &image {
                        Some(image) => {
                            cr.set_source_surface(image, 0.0, 0.0).ok()?;
                            cr.paint_with_alpha(0.9).ok()?;
                        }
                        None => draw_initial(&cr, 0.0, 0.0, f64::from(size), &name, dark),
                    }
                }
                text::picture(surface)
            });
            self.dock.held = held.map(|held| (held, text::icon_waits() == waits));
        }
        self.dock.tag = match self.dock.tag.take() {
            Some(tag) if removing && tag.0 == dark => Some(tag),
            _ if removing => label_picture("移除", 24, LABEL_RADIUS, 9.0, dark).map(|picture| (dark, picture)),
            _ => None,
        };
    }

    /// What the Dock puts on screen, front first.
    pub fn dock_overlays(&self) -> Vec<Overlay<'_>> {
        if !self.dock_shown() {
            return Vec::new();
        }
        let (Some(frame), Some(turned), Some(area), Some(picture), Some(ids)) = (
            self.dock_frame(),
            self.dock_rect(),
            self.dock_area(),
            &self.dock.picture,
            &self.dock.ids,
        ) else {
            return Vec::new();
        };
        let rect = frame.rect_i32(turned);
        let mut overlays = Vec::new();
        if let Some((card, picture)) = self
            .dock
            .card
            .as_ref()
            .and_then(|card| Some((card, card.picture.as_ref()?)))
        {
            let (shown, _, fade) = card.shown(self.config.animations);
            overlays.push(Overlay {
                fade,
                id: &ids.card,
                rect: shown,
                glass: Some((Tier::Menu, media::CARD_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        for (stack, picture, id) in [(&self.dock.closing, &ids.closing), (&self.dock.stack, &ids.stack)]
            .into_iter()
            .filter_map(|(stack, id)| Some((stack.as_ref()?, stack.as_ref()?.picture.as_ref()?, id)))
        {
            let grid = matches!(stack.view, Opened::Grid { .. });
            overlays.push(Overlay {
                fade: if grid { stack.out(FADE_IN_TIME) as f32 } else { 1.0 },
                id,
                rect: stack.rect,
                glass: grid.then_some((Tier::Menu, folder_stacks::GRID_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        self.dock_drag_overlays(ids, &mut overlays);
        self.dock_popup_overlays(ids, &mut overlays);
        if let Some(icons) = &self.dock.icons_picture {
            overlays.push(Overlay {
                fade: 1.0,
                id: &ids.icons,
                rect: Rectangle::new(frame.rect_i32(area).loc, icons.size),
                glass: None,
                alpha: 1.0,
                picture: icons,
            });
        }
        overlays.push(Overlay {
            fade: 1.0,
            id: &ids.dock,
            rect,
            glass: self
                .config
                .dock_glass
                .then_some((Tier::Bar, self.dock_sizes().radius)),
            alpha: 1.0,
            picture,
        });
        overlays
    }

    /// The icon being dragged off the Dock with its tag, and the puff of one let go off it.
    fn dock_drag_overlays<'a>(&'a self, ids: &'a Ids, overlays: &mut Vec<Overlay<'a>>) {
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        if let (Some(drag), Some((held, _)), Some(pos)) = (&self.dock.drag, &self.dock.held, pointer) {
            let at = Point::from((
                (pos.x - drag.grab.x * HELD_SCALE).round() as i32,
                (pos.y - drag.grab.y * HELD_SCALE).round() as i32,
            ));
            if let Some((_, tag)) = &self.dock.tag {
                overlays.push(Overlay {
                    fade: 1.0,
                    id: &ids.tag,
                    rect: Rectangle::new(
                        (at.x + held.size.w / 2 - tag.size.w / 2, at.y - 8 - tag.size.h).into(),
                        tag.size,
                    ),
                    glass: Some((Tier::Menu, LABEL_RADIUS)),
                    alpha: 1.0,
                    picture: tag,
                });
            }
            overlays.push(Overlay {
                fade: 1.0,
                id: &ids.held,
                rect: Rectangle::new(at, held.size),
                glass: None,
                alpha: 1.0,
                picture: held,
            });
        }
        if let Some((picture, at, gone)) = &self.dock.poof {
            overlays.push(Overlay {
                fade: (1.0 - gone.elapsed().as_secs_f64() / FADE_OUT_TIME).max(0.0) as f32,
                id: &ids.held,
                rect: Rectangle::new(*at, picture.size),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
    }

    /// The name over the pointed-at icon, the pictures of its application's windows, and
    /// what plays in its tile.
    fn dock_popup_overlays<'a>(&'a self, ids: &'a Ids, overlays: &mut Vec<Overlay<'a>>) {
        let fade_in = |opened: &Instant| ease_out(opened.elapsed().as_secs_f64() / FADE_IN_TIME) as f32;
        if let Some((key, _, label, opened)) = &self.dock.label {
            if let Some(loc) = self
                .dock
                .tiles
                .iter()
                .position(|tile| tile.key() == *key)
                .and_then(|index| self.popup_loc(index, true, label.size))
            {
                overlays.push(Overlay {
                    fade: fade_in(opened),
                    id: &ids.label,
                    rect: Rectangle::new(loc, label.size),
                    glass: Some((Tier::Menu, LABEL_RADIUS)),
                    alpha: 1.0,
                    picture: label,
                });
            }
        }
        if let Some((preview, picture)) = self
            .dock
            .preview
            .as_ref()
            .and_then(|preview| Some((preview, preview.picture.as_ref()?)))
        {
            overlays.push(Overlay {
                fade: fade_in(&preview.opened),
                id: &ids.preview,
                rect: preview.rect,
                glass: Some((Tier::Menu, PREVIEW_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        if let (Some(layer), Some(index)) = (
            &self.dock.media_layer,
            self.dock
                .tiles
                .iter()
                .position(|tile| matches!(tile, Tile::Media(_))),
        ) {
            if let Some(tile) = self.tile_rect(index) {
                let pad = media_pad(self.dock_sizes().art);
                overlays.push(Overlay {
                    fade: 1.0,
                    id: &ids.media,
                    rect: Rectangle::new((tile.loc.x - pad, tile.loc.y).into(), layer.picture.size),
                    glass: None,
                    alpha: 1.0,
                    picture: &layer.picture,
                });
            }
        }
    }

    /// The windows pictured on the Dock, live: each minimized one in its tile and, while
    /// they show, the pointed-at application's in their cards. Each is fitted to its rectangle.
    pub fn dock_thumbnails(&self) -> Vec<(Window, Rectangle<i32, Logical>)> {
        if !self.dock_shown() {
            return Vec::new();
        }
        let mut thumbnails = Vec::new();
        if let Some(preview) = &self.dock.preview {
            for (window, card) in preview.windows.iter().zip(&preview.cards) {
                thumbnails.push((window.clone(), Preview::shot(*card)));
            }
        }
        for (index, tile) in self.dock.tiles.iter().enumerate() {
            if let (Tile::Window { window, .. }, Some(rect)) = (tile, self.tile_rect(index)) {
                // A window on its way in is drawn by its Genie until it is there.
                if self
                    .dock
                    .minimizing
                    .iter()
                    .any(|(minimizing, ..)| minimizing == window)
                {
                    continue;
                }
                thumbnails.push((window.clone(), tile_picture(rect)));
            }
        }
        thumbnails
    }

    /// The windows on their way into the Dock or out of it: each with where it is when it
    /// is not minimized, where its picture is in its tile, and how far it has gone in.
    pub fn dock_genies(&self) -> Vec<Genie> {
        let mut genies = Vec::new();
        let Some(frame) = self.dock_frame() else {
            return genies;
        };
        for (window, from, at) in &self.dock.minimizing {
            let tile = self.minimized_tile(window).and_then(|index| self.tile_rect(index));
            if let Some(tile) = tile {
                let progress = at.elapsed().as_secs_f64() / MINIMIZE_TIME;
                genies.push(Genie {
                    frame,
                    window: window.clone(),
                    from: *from,
                    into: fit_window(window, tile_picture(tile)),
                    progress,
                });
            }
        }
        for (window, into, at) in &self.dock.restoring {
            if let Some(location) = self.space.element_location(window) {
                let rect = Rectangle::new(location, window.geometry().size);
                let progress = 1.0 - at.elapsed().as_secs_f64() / MINIMIZE_TIME;
                genies.push(Genie {
                    frame,
                    window: window.clone(),
                    from: rect,
                    into: *into,
                    progress,
                });
            }
        }
        genies
    }

    /// The application's icon at the corner of each minimized window's tile, drawn over
    /// its picture.
    pub fn dock_badges(&mut self) {
        let dark = self.menu_bar_dark();
        let look = (dark, text::picture_scale());
        let wanted: Vec<Option<String>> = self
            .dock
            .tiles
            .iter()
            .filter_map(|tile| match tile {
                Tile::Window { icon, .. } => Some(icon.clone()),
                _ => None,
            })
            .collect();
        for icon in wanted {
            if self
                .dock
                .badges
                .iter()
                .any(|(cached, cached_look, _)| *cached == icon && *cached_look == look)
            {
                continue;
            }
            // A picture takes the surface's pixels, which cairo gives out only for a surface
            // nothing else holds; the cached icon is held by the cache.
            let waits = text::icon_waits();
            let picture = icon
                .as_deref()
                .and_then(|icon| self.dock_icon(icon, BADGE, dark))
                .and_then(|icon| text::picture(text::copy_of(&icon)?));
            if text::icon_waits() == waits {
                self.dock.badges.push((icon, look, picture));
            }
        }
    }

    /// The badges [`Self::dock_badges`] made, and where they go.
    pub fn dock_badge_pictures(&self) -> Vec<(&Picture, Point<i32, Logical>)> {
        if !self.dock_shown() {
            return Vec::new();
        }
        let look = (self.menu_bar_dark(), text::picture_scale());
        self.dock
            .tiles
            .iter()
            .enumerate()
            .filter_map(|(index, tile)| {
                let Tile::Window { icon, .. } = tile else {
                    return None;
                };
                let rect = self.tile_rect(index)?;
                let picture = self
                    .dock
                    .badges
                    .iter()
                    .find(|(cached, cached_look, _)| cached == icon && *cached_look == look)?
                    .2
                    .as_ref()?;
                Some((
                    picture,
                    rect.loc + Point::from((rect.size.w - BADGE + 4, rect.size.h - BADGE + 4)),
                ))
            })
            .collect()
    }

    /// Makes the ids the Dock's elements go by; called once the renderer is up.
    pub fn dock_ids(&mut self) {
        if self.dock.ids.is_none() {
            self.dock.ids = Some(Ids {
                dock: Id::new(),
                icons: Id::new(),
                label: Id::new(),
                preview: Id::new(),
                stack: Id::new(),
                closing: Id::new(),
                held: Id::new(),
                tag: Id::new(),
                card: Id::new(),
                media: Id::new(),
            });
        }
    }

}
