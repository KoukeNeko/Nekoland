use cairo::{Context, ImageSurface};

use crate::{stacks, text};

use super::*;

/// How many of a line's `words` have been sung at `at`, and how far into the next one it is,
/// from 0 to 1.
pub(super) fn words_sung(words: &[(f64, String)], at: f64) -> (usize, f64) {
    let sung = words.iter().take_while(|(time, _)| *time <= at).count();
    let into = match (sung.checked_sub(1).and_then(|i| words.get(i)), words.get(sung)) {
        (Some((from, _)), Some((to, _))) => ((at - from) / (to - from).max(0.01)).clamp(0.0, 1.0),
        (Some(_), None) => 1.0,
        _ => 0.0,
    };
    (sung, into)
}

/// Which of a long line's `pieces` shows `into` seconds into the line, which lasts `span`
/// seconds: each piece for its share of the line's time.
pub(super) fn piece_at(pieces: &[(String, f64, f64)], span: f64, into: f64) -> usize {
    let span = span.clamp(0.1, 8.0);
    let total: usize = pieces.iter().map(|(piece, ..)| piece.chars().count()).sum();
    let mut piece = 0;
    let mut through = pieces[0].0.chars().count();
    while piece + 1 < pieces.len() && into / span > through as f64 / total as f64 {
        piece += 1;
        through += pieces[piece].0.chars().count();
    }
    piece
}

/// `line` broken after punctuation and at spaces into pieces, neighbours joined while they
/// fit in `room` as `width` measures them.
pub(super) fn split_to_fit(line: &str, room: f64, width: impl Fn(&str) -> f64) -> Vec<String> {
    if width(line) <= room {
        return vec![line.to_string()];
    }
    let mut parts: Vec<String> = Vec::new();
    let mut part = String::new();
    for c in line.chars() {
        if c.is_whitespace() {
            if !part.is_empty() {
                parts.push(std::mem::take(&mut part));
            }
            continue;
        }
        part.push(c);
        if "，、。,；！？!?".contains(c) {
            parts.push(std::mem::take(&mut part));
        }
    }
    if !part.is_empty() {
        parts.push(part);
    }
    let mut pieces: Vec<String> = Vec::new();
    for part in parts {
        // Words of a Latin script were apart, Chinese characters were not.
        let joined = |last: &str| {
            let space = if last.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                " "
            } else {
                ""
            };
            format!("{last}{space}{part}")
        };
        match pieces.last_mut() {
            Some(last) if width(&joined(last)) <= room => *last = joined(last),
            _ => pieces.push(part),
        }
    }
    // A piece's trailing comma is left out: the next piece shows the line goes on.
    pieces
        .into_iter()
        .map(|piece| piece.trim_end_matches(['，', '、', ',']).to_string())
        .collect()
}

/// The three colours of a cover: its top left, middle and bottom right, each averaged.
pub(super) fn cover_colors((bytes, alpha, width, height, stride): &stacks::Pixels) -> [Rgb; 3] {
    let channels = if *alpha { 4 } else { 3 };
    let average = |x0: i32, y0: i32| {
        let (mut sum, mut count) = ((0.0, 0.0, 0.0), 0.0);
        for y in (y0..y0 + height / 2).step_by(4) {
            for x in (x0..x0 + width / 2).step_by(4) {
                let at = (y * stride + x * channels) as usize;
                if let Some(pixel) = bytes.get(at..at + 3) {
                    sum.0 += f64::from(pixel[0]);
                    sum.1 += f64::from(pixel[1]);
                    sum.2 += f64::from(pixel[2]);
                    count += 1.0;
                }
            }
        }
        let count = f64::max(count, 1.0) * 255.0;
        (sum.0 / count, sum.1 / count, sum.2 / count)
    };
    [
        average(0, 0),
        average(width / 4, height / 4),
        average(width / 2, height / 2),
    ]
}

pub(super) fn face(weight: pango::Weight, size: f64) -> pango::FontDescription {
    let mut font = text::font("");
    font.set_weight(weight);
    font.set_absolute_size(size * f64::from(pango::SCALE));
    font
}

pub(super) fn layout_line(cr: &Context, line: &str, font: &pango::FontDescription) -> pango::Layout {
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(line);
    layout
}

/// A line cut short with an ellipsis where it would pass `width`, its top at `y`.
pub(super) fn show_cut(cr: &Context, line: &str, font: &pango::FontDescription, x: f64, y: f64, width: f64) -> f64 {
    let layout = layout_line(cr, line, font);
    layout.set_width((width.max(0.0) * f64::from(pango::SCALE)) as i32);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
    f64::from(layout.pixel_size().0)
}

/// Draws the Dock's tile at `(x, y)`, its art `art` big.
pub fn draw_tile(
    cr: &Context,
    (x, y, art): (f64, f64, f64),
    tile: &Face,
    cover: Option<&ImageSurface>,
    dark: bool,
) {
    let unit = art / 40.0;
    let ink = crate::dock::ink(dark);
    let ink_3 = crate::menubar::colors(dark).ink_3;
    let middle = y + art / 2.0;

    let pressed = |part| if tile.pressed == Some(part) { PRESSED } else { 1.0 };
    draw_tile_cover(cr, (x, y, art), tile, cover, (ink, ink_3), pressed(Part::Cover));

    if tile.side {
        return;
    }

    // Two lines: what plays, and the line sung now coming up from under it.
    let left = x + TEXT_X * unit;
    let room = TEXT_WIDTH * unit;
    cr.set_source_rgb(ink_3.0, ink_3.1, ink_3.2);
    show_cut(
        cr,
        &tile.upper,
        &face(pango::Weight::Normal, 11.0 * unit),
        left,
        middle - 17.0 * unit,
        room,
    );
    let row = (middle - 3.0 * unit, LINE_RISE * unit);
    let _ = cr.save();
    cr.rectangle(left - 2.0, row.0, room + 4.0, row.1);
    cr.clip();
    cr.push_group();
    if let Some(old) = &tile.old {
        draw_tile_line(cr, (left, room, unit, ink), row, old, (tile.moving.2, tile.moving.3), None, None);
    }
    draw_tile_line(
        cr,
        (left, room, unit, ink),
        row,
        &tile.lower,
        (tile.moving.0, tile.moving.1),
        tile.slide,
        tile.lit,
    );
    // Lines moving in or out fade at the row's edges rather than being cut there.
    if let Ok(lines) = cr.pop_group() {
        let edge = 4.0 * unit / row.1;
        let fade = cairo::LinearGradient::new(0.0, row.0, 0.0, row.0 + row.1);
        fade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        fade.add_color_stop_rgba(edge, 0.0, 0.0, 0.0, 1.0);
        fade.add_color_stop_rgba(1.0 - edge, 0.0, 0.0, 0.0, 1.0);
        fade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
        let _ = cr.set_source(&lines);
        let _ = cr.mask(&fade);
    }
    let _ = cr.restore();

    // The buttons, the one to play or pause on a faint round ground.
    for (part, at, width) in BUTTONS {
        let center = x + (at + width / 2.0) * unit;
        let scale = pressed(part);
        let (name, icon) = match part {
            Part::Previous => ("media-skip-backward-symbolic", 17.0),
            Part::Next => ("media-skip-forward-symbolic", 17.0),
            _ if tile.playing => ("media-playback-pause-symbolic", 18.0),
            _ => ("media-playback-start-symbolic", 18.0),
        };
        let _ = cr.save();
        cr.translate(center, middle);
        cr.scale(scale, scale);
        if part == Part::PlayPause {
            cr.set_source_rgba(ink.0, ink.1, ink.2, 0.08);
            cr.arc(0.0, 0.0, 16.0 * unit, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
        let pixels = (icon * unit).round() as i32;
        if let Some(icon) = text::named_icon(name, "", pixels, ink) {
            let half = f64::from(pixels) / 2.0;
            let _ = cr.set_source_surface(&icon, -half, -half);
            let _ = cr.paint();
        }
        let _ = cr.restore();
    }
}

/// Draws the tile's cover, `pressed` the scale pressing gives it, with the bars that show a
/// song playing in its corner.
fn draw_tile_cover(
    cr: &Context,
    (x, y, art): (f64, f64, f64),
    tile: &Face,
    cover: Option<&ImageSurface>,
    (ink, ink_3): (Rgb, Rgb),
    pressed: f64,
) {
    let unit = art / 40.0;
    let middle = y + art / 2.0;
    // The cover, smaller while paused or pressed.
    let scale = f64::from(tile.cover.0) / 1000.0 * f64::from(tile.arrival.2) / 1000.0 * pressed;
    let size = art * scale;
    let shift = f64::from(tile.arrival.0) / 4.0 * unit;
    let solid = f64::from(tile.arrival.1) / 100.0;
    let (cx, cy) = (x + (art - size) / 2.0 + shift, y + (art - size) / 2.0);
    let _ = cr.save();
    text::rounded_rectangle(cr, cx, cy, size, size, 6.0 * unit * scale);
    match cover {
        Some(cover) => {
            cr.clip();
            let (width, height) = text::points(cover);
            cr.translate(cx, cy);
            cr.scale(size / width, size / height);
            let _ = cr.set_source_surface(cover, 0.0, 0.0);
            let _ = cr.paint_with_alpha(solid);
        }
        None => {
            cr.set_source_rgba(ink.0, ink.1, ink.2, 0.08 * solid);
            let _ = cr.fill();
            if let Some(icon) = text::named_icon("audio-x-generic-symbolic", "", 16, ink_3) {
                let _ = cr.set_source_surface(&icon, x + (art - 16.0) / 2.0, middle - 8.0);
                let _ = cr.paint();
            }
        }
    }
    let _ = cr.restore();
    if tile.bars.iter().any(|&bar| bar > 0) {
        // Three bars on a dark patch in the cover's corner.
        let (bar, gap, tall) = (2.0 * unit, 1.5 * unit, 9.0 * unit);
        let right = cx + size - 4.0 * unit;
        let bottom = cy + size - 4.0 * unit;
        let width = 3.0 * bar + 2.0 * gap;
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        text::rounded_rectangle(
            cr,
            right - width - 2.0 * unit,
            bottom - tall - 2.0 * unit,
            width + 4.0 * unit,
            tall + 4.0 * unit,
            3.0 * unit,
        );
        let _ = cr.fill();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
        for (index, level) in tile.bars.iter().enumerate() {
            let height = (tall * f64::from(*level) / 20.0).max(bar);
            let left = right - width + index as f64 * (bar + gap);
            text::rounded_rectangle(cr, left, bottom - height, bar, height, bar / 2.0);
            let _ = cr.fill();
        }
    }
}

/// Draws one of the tile's lines in `row`, the top and height of the lines' room, moved
/// down by `dy` quarter points at `alpha` hundredths: the dots between lines, a line lit as
/// it is sung, or one slid along or cut where it is too long.
fn draw_tile_line(
    cr: &Context,
    (left, room, unit, ink): (f64, f64, f64, Rgb),
    row: (f64, f64),
    (line, size, dots): &(String, u16, Option<u8>),
    (dy, alpha): (i16, u8),
    slide: Option<(u16, bool, bool)>,
    lit: Option<(u16, u8)>,
) {
    let alpha = f64::from(alpha) / 100.0;
    let top = row.0 + f64::from(dy) / 4.0 * unit;
    if let Some(lit) = dots {
        for dot in 0..3u8 {
            let on = if dot < *lit { 1.0 } else { 0.35 };
            cr.set_source_rgba(ink.0, ink.1, ink.2, alpha * on);
            cr.arc(
                left + (4.0 + f64::from(dot) * 11.0) * unit,
                top + row.1 / 2.0,
                2.5 * unit,
                0.0,
                std::f64::consts::TAU,
            );
            let _ = cr.fill();
        }
        return;
    }
    cr.set_source_rgba(ink.0, ink.1, ink.2, alpha);
    let font = face(pango::Weight::Semibold, f64::from(*size) / 4.0 * unit);
    let layout = layout_line(cr, line, &font);
    let height = f64::from(layout.pixel_size().1);
    if let Some((sung, into)) = lit {
        // Lit as far as it is sung, and followed along if it is too wide for its room.
        let scale = f64::from(pango::SCALE);
        let said = layout.text();
        let byte = |chars: usize| said.char_indices().nth(chars).map_or(said.len(), |(i, _)| i) as i32;
        let x_at = |chars: usize| f64::from(layout.index_to_pos(byte(chars)).x()) / scale;
        let sung = usize::from(sung);
        let edge = if sung == 0 {
            0.0
        } else {
            let (from, to) = (x_at(sung - 1), x_at(sung));
            from + (to - from) * f64::from(into) / 4.0
        };
        let over = (f64::from(layout.pixel_size().0) - room).max(0.0);
        let off = if over > 0.0 {
            (edge - room * 0.65).clamp(0.0, over)
        } else {
            0.0
        };
        let y = top + (row.1 - height) / 2.0;
        cr.push_group();
        cr.set_source_rgba(ink.0, ink.1, ink.2, alpha * 0.5);
        cr.move_to(left - off, y);
        pangocairo::functions::show_layout(cr, &layout);
        cr.push_group();
        cr.set_source_rgba(ink.0, ink.1, ink.2, alpha);
        cr.move_to(left - off, y);
        pangocairo::functions::show_layout(cr, &layout);
        if let Ok(bright) = cr.pop_group() {
            let soft = 5.0 * unit;
            let reach =
                cairo::LinearGradient::new(left - off + edge - soft, 0.0, left - off + edge + soft, 0.0);
            reach.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 1.0);
            reach.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
            let _ = cr.set_source(&bright);
            let _ = cr.mask(&reach);
        }
        if let Ok(both) = cr.pop_group() {
            let fade = cairo::LinearGradient::new(left, 0.0, left + room, 0.0);
            let edge = 24.0 * unit / room;
            fade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, if off > 0.5 { 0.0 } else { 1.0 });
            fade.add_color_stop_rgba(edge, 0.0, 0.0, 0.0, 1.0);
            fade.add_color_stop_rgba(1.0 - edge, 0.0, 0.0, 0.0, 1.0);
            fade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, if off < over - 0.5 { 0.0 } else { 1.0 });
            let _ = cr.set_source(&both);
            let _ = cr.mask(&fade);
        }
        return;
    }
    let Some((off, left_fade, right_fade)) = slide else {
        show_cut(cr, line, &font, left, top + (row.1 - height) / 2.0, room);
        return;
    };
    // Slid along whole, fading where more of it is out of sight.
    cr.push_group();
    cr.move_to(left - f64::from(off) / 4.0 * unit, top + (row.1 - height) / 2.0);
    pangocairo::functions::show_layout(cr, &layout);
    if let Ok(text) = cr.pop_group() {
        let edge = 24.0 * unit / room;
        let fade = cairo::LinearGradient::new(left, 0.0, left + room, 0.0);
        fade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, if left_fade { 0.0 } else { 1.0 });
        fade.add_color_stop_rgba(edge, 0.0, 0.0, 0.0, 1.0);
        fade.add_color_stop_rgba(1.0 - edge, 0.0, 0.0, 0.0, 1.0);
        fade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, if right_fade { 0.0 } else { 1.0 });
        let _ = cr.set_source(&text);
        let _ = cr.mask(&fade);
    }
}
