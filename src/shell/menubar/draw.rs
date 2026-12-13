use std::{collections::HashMap, time::Instant};

use cairo::{Context, Format, ImageSurface};
use smithay::utils::{Logical, Point, Rectangle, Size};

use crate::{
    clockbar::{GLYPH_GAP, GLYPH_WIDTH, Face},
    config,
    control,
    menu_size::{CHECK_COLUMN, CHECK_INSET, CHECK_MARK, MIN_WIDTH as MENU_MIN_WIDTH, POINTS as MENU_POINTS, ROW_HEIGHT, SEPARATOR_HEIGHT},
    system::{Battery, Network, Volume},
    text,
};

use super::*;

/// Lights `rect` of the bar, as an open menu's title is.
pub(super) fn highlight(cr: &Context, rect: Rectangle<i32, Logical>, colors: &Colors) {
    let y = (MENU_BAR_HEIGHT - TITLE_HIGHLIGHT_HEIGHT) / 2;
    text::rounded_rectangle(
        cr,
        f64::from(rect.loc.x),
        f64::from(y),
        f64::from(rect.size.w),
        f64::from(TITLE_HIGHLIGHT_HEIGHT),
        f64::from(crate::radius::INNER),
    );
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    let _ = cr.fill();
}

/// A field of the design language being typed into: sheet on 8px corners, with a line of
/// ink just inside its edge.
pub(crate) fn draw_field(cr: &Context, (x, y, width, height): (f64, f64, f64, f64), colors: &Colors) {
    text::rounded_rectangle(cr, x, y, width, height, FIELD_RADIUS);
    cr.set_source_rgb(colors.sheet.0, colors.sheet.1, colors.sheet.2);
    let _ = cr.fill();
    text::rounded_rectangle(cr, x + 0.75, y + 0.75, width - 1.5, height - 1.5, FIELD_RADIUS - 0.75);
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
}

/// Whether the strip of `output` the bar covers is dark on average, with `image`, a copy of
/// one `original` pixels in size, drawn as swaybg draws it in `mode`; what it leaves bare
/// is swaybg's black.
pub(super) fn strip_is_dark(
    image: &gdk_pixbuf::Pixbuf,
    (width, height): (i32, i32),
    mode: config::WallpaperMode,
    output: Size<i32, Logical>,
) -> bool {
    let (w, h) = (f64::from(output.w), f64::from(output.h));
    let (iw, ih) = (f64::from(width), f64::from(height));
    // shortcut: centred images are taken at one pixel a point, which a scaled output is not.
    let scale = match mode {
        config::WallpaperMode::Fill => (w / iw).max(h / ih),
        config::WallpaperMode::Fit => (w / iw).min(h / ih),
        config::WallpaperMode::Center => 1.0,
    };
    let (left, top) = ((w - iw * scale) / 2.0, (h - ih * scale) / 2.0);
    let to_small = f64::from(image.width()) / iw;
    let pixels = image.read_pixel_bytes();
    let (stride, channels) = (image.rowstride() as usize, image.n_channels() as usize);
    let (columns, rows) = (64, 4);
    let mut sum = 0.0;
    for row in 0..rows {
        for column in 0..columns {
            let x = (f64::from(column) + 0.5) / f64::from(columns) * w;
            let y = (f64::from(row) + 0.5) / f64::from(rows) * f64::from(MENU_BAR_HEIGHT);
            let (ix, iy) = (((x - left) / scale * to_small), ((y - top) / scale * to_small));
            if ix < 0.0 || iy < 0.0 || ix >= f64::from(image.width()) || iy >= f64::from(image.height()) {
                continue;
            }
            let at = iy as usize * stride + ix as usize * channels;
            let [r, g, b] = [0, 1, 2].map(|c| f64::from(pixels[at + c]) / 255.0);
            sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
        }
    }
    sum / f64::from(columns * rows) < 0.5
}

pub(crate) fn colors(dark: bool) -> Colors {
    if dark {
        Colors {
            ink: (0.945, 0.937, 0.918),
            ink_3: (0.576, 0.569, 0.592),
            on_ink: (0.090, 0.090, 0.102),
            sheet: (0.133, 0.133, 0.149),
            edge: (1.0, 1.0, 1.0, 0.16),
        }
    } else {
        Colors {
            ink: (0.090, 0.090, 0.102),
            ink_3: (0.435, 0.427, 0.447),
            on_ink: (0.984, 0.980, 0.973),
            sheet: (0.984, 0.980, 0.973),
            edge: (0.0, 0.0, 0.0, 0.10),
        }
    }
}


pub(crate) fn font(weight: &str, points: f64) -> pango::FontDescription {
    text::font(&format!("{weight} {points}"))
}

pub(super) fn text_layout(cr: &Context, text: &str, font: &pango::FontDescription) -> pango::Layout {
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(text);
    layout
}

pub(crate) fn text_size(text: &str, font: &pango::FontDescription) -> (i32, i32) {
    // The bar asks for the same words' sizes each time the display is looked at, ten times a
    // second at rest, and setting them took a fifth of that look: each is measured once.
    thread_local! {
        static MEASURED: std::cell::RefCell<HashMap<pango::FontDescription, HashMap<String, (i32, i32)>>> = Default::default();
    }
    const KEPT: usize = 2048;
    if let Some(size) = MEASURED.with_borrow(|measured| measured.get(font)?.get(text).copied()) {
        return size;
    }
    let Ok(surface) = ImageSurface::create(Format::ARgb32, 1, 1) else {
        return (0, 0);
    };
    let Ok(cr) = Context::new(&surface) else {
        return (0, 0);
    };
    let size = text_layout(&cr, text, font).pixel_size();
    MEASURED.with_borrow_mut(|measured| {
        // Words that keep changing, as a clock's, are not kept for ever.
        if measured.values().map(HashMap::len).sum::<usize>() >= KEPT {
            measured.clear();
        }
        measured.entry(font.clone()).or_default().insert(text.to_string(), size);
    });
    size
}

pub(crate) fn show_text(cr: &Context, text: &str, font: &pango::FontDescription, x: f64, center_y: f64, color: Rgb) {
    let layout = text_layout(cr, text, font);
    let (_, height) = layout.pixel_size();
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.move_to(x, center_y - f64::from(height) / 2.0);
    pangocairo::functions::show_layout(cr, &layout);
}

/// Nekoland's mark: a cat's head, where the Mac has its apple.
pub(super) fn draw_logo(cr: &Context, x: f64, y: f64, color: Rgb) {
    let s = LOGO / 16.0;
    cr.move_to(x + 2.0 * s, y + 6.5 * s);
    cr.line_to(x + 3.0 * s, y + 1.0 * s);
    cr.line_to(x + 6.5 * s, y + 4.0 * s);
    cr.line_to(x + 9.5 * s, y + 4.0 * s);
    cr.line_to(x + 13.0 * s, y + 1.0 * s);
    cr.line_to(x + 14.0 * s, y + 6.5 * s);
    cr.curve_to(
        x + 15.5 * s,
        y + 11.5 * s,
        x + 12.0 * s,
        y + 15.0 * s,
        x + 8.0 * s,
        y + 15.0 * s,
    );
    cr.curve_to(
        x + 4.0 * s,
        y + 15.0 * s,
        x + 0.5 * s,
        y + 11.5 * s,
        x + 2.0 * s,
        y + 6.5 * s,
    );
    cr.close_path();
    cr.set_source_rgb(color.0, color.1, color.2);
    let _ = cr.fill();
}

pub(super) fn is_help(label: &str) -> bool {
    HELP_TITLES.contains(&label.trim().to_lowercase().as_str())
}

pub(crate) fn sound_icon(volume: Volume) -> &'static str {
    match (volume.muted, volume.percent) {
        (true, _) | (false, 0) => "audio-volume-muted-symbolic",
        (false, 1..=33) => "audio-volume-low-symbolic",
        (false, 34..=66) => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

/// How wide the battery is drawn in the bar, wider than an icon as the Mac's is, and its body.
const BATTERY_GLYPH: i32 = 27;
const BATTERY_BODY: (f64, f64) = (23.5, 11.5);
/// The charge at which the battery, running on it, is drawn red.
const BATTERY_LOW: u8 = 10;

/// How much of the battery's body is filled, and in which colour other than the bar's ink:
/// yellow in Low Power Mode and red when low, as the Mac's.
pub(super) fn battery_fill(battery: Battery, low_power: bool) -> (f64, Option<Rgb>) {
    let color = if low_power {
        Some(crate::fileinfo::YELLOW)
    } else if battery.percent <= BATTERY_LOW && !battery.adapter {
        Some(crate::fileinfo::RED)
    } else {
        None
    };
    (f64::from(battery.percent.max(4)) / 100.0, color)
}

/// The Mac's battery: an outlined body with its terminal, filled to the charge, with a bolt
/// cut into it while it charges and a plug while it is on the adapter and not.
pub(super) fn draw_battery(cr: &Context, x: f64, center: f64, battery: Battery, low_power: bool, ink: Rgb) {
    let (width, height) = BATTERY_BODY;
    let top = (center - height / 2.0).round();
    let (fill, color) = battery_fill(battery, low_power);
    cr.save().ok();
    cr.push_group();
    cr.set_source_rgba(ink.0, ink.1, ink.2, 0.45);
    cr.set_line_width(1.0);
    text::rounded_rectangle(cr, x + 0.5, top + 0.5, width - 1.0, height - 1.0, 3.5);
    let _ = cr.stroke();
    text::rounded_rectangle(cr, x + width + 0.5, top + height / 2.0 - 2.0, 1.75, 4.0, 0.9);
    let _ = cr.fill();
    let (r, g, b) = color.unwrap_or(ink);
    cr.set_source_rgb(r, g, b);
    text::rounded_rectangle(cr, x + 2.0, top + 2.0, (width - 4.0) * fill, height - 4.0, 1.75);
    let _ = cr.fill();
    let (mid_x, mid_y) = (x + width / 2.0, top + height / 2.0);
    let symbol: Option<fn(&Context, f64, f64)> = if battery.charging {
        Some(bolt_path)
    } else if battery.adapter {
        Some(plug_path)
    } else {
        None
    };
    if let Some(symbol) = symbol {
        // Cut out a little wider than drawn, so that it stands apart from the fill.
        cr.set_operator(cairo::Operator::Clear);
        symbol(cr, mid_x, mid_y);
        cr.set_line_width(2.5);
        cr.set_line_join(cairo::LineJoin::Round);
        let _ = cr.stroke_preserve();
        let _ = cr.fill();
        cr.set_operator(cairo::Operator::Over);
        cr.set_source_rgb(ink.0, ink.1, ink.2);
        symbol(cr, mid_x, mid_y);
        let _ = cr.fill();
    }
    let _ = cr.pop_group_to_source();
    let _ = cr.paint();
    cr.restore().ok();
}

/// A lightning bolt around (`x`, `y`), as the charging battery has.
pub(super) fn bolt_path(cr: &Context, x: f64, y: f64) {
    cr.new_path();
    for (index, (dx, dy)) in [(1.4, -5.5), (-3.4, 0.9), (-0.3, 0.9), (-1.4, 5.5), (3.4, -0.9), (0.3, -0.9)].into_iter().enumerate() {
        if index == 0 {
            cr.move_to(x + dx, y + dy);
        } else {
            cr.line_to(x + dx, y + dy);
        }
    }
    cr.close_path();
}

/// A plug with its two pins around (`x`, `y`), as the battery has on the adapter, not charging.
pub(super) fn plug_path(cr: &Context, x: f64, y: f64) {
    cr.new_path();
    text::rounded_rectangle(cr, x - 3.0, y - 2.0, 6.0, 4.0, 1.2);
    cr.rectangle(x - 2.25, y - 4.75, 1.2, 2.75);
    cr.rectangle(x + 1.05, y - 4.75, 1.2, 2.75);
    cr.rectangle(x - 0.6, y + 2.0, 1.2, 2.75);
}

pub(crate) fn network_icon(network: &Network) -> &'static str {
    match (network.connected, network.wireless) {
        (false, _) => "network-offline-symbolic",
        (true, true) => "network-wireless-signal-good-symbolic",
        (true, false) => "network-wired-symbolic",
    }
}

/// Is `point` inside the triangle `a`, `b`, `c`?
pub(super) fn in_triangle(
    point: Point<i32, Logical>,
    a: Point<i32, Logical>,
    b: Point<i32, Logical>,
    c: Point<i32, Logical>,
) -> bool {
    let side = |p: Point<i32, Logical>, q: Point<i32, Logical>, r: Point<i32, Logical>| {
        i64::from(p.x - r.x) * i64::from(q.y - r.y) - i64::from(q.x - r.x) * i64::from(p.y - r.y)
    };
    let (d1, d2, d3) = (side(point, a, b), side(point, b, c), side(point, c, a));
    let negative = d1 < 0 || d2 < 0 || d3 < 0;
    let positive = d1 > 0 || d2 > 0 || d3 > 0;
    !(negative && positive)
}

/// Every entry that can be chosen, with the way to it, for the Help menu's search.
pub(super) fn searchable(menus: &[(String, Vec<Entry>)]) -> Vec<Entry> {
    pub(super) fn walk(entries: &[Entry], path: &str, found: &mut Vec<Entry>) {
        for entry in entries {
            if entry.separator || entry.search {
                continue;
            }
            let here = format!("{path} › {}", entry.label);
            if entry.children.is_empty() {
                if entry.command.is_some() {
                    found.push(Entry {
                        label: here,
                        ..entry.clone()
                    });
                }
            } else {
                walk(&entry.children, &here, found);
            }
        }
    }
    let mut found = Vec::new();
    for (title, entries) in menus {
        walk(entries, title, &mut found);
    }
    found
}

impl MenuBar {
    /// Lays the bar out and draws it, its text for a `dark` background, on glass when it has
    /// a `background`.
    pub(super) fn draw_bar(
        &mut self,
        width: i32,
        titles: Vec<(Source, Option<String>)>,
        clock: &Face,
        (dark, background): (bool, bool),
        config: &config::Config,
    ) {
        let colors = colors(dark);
        let open = self.menu().and_then(|open| open.title);

        let Ok(mut surface) = text::canvas(width.max(1), MENU_BAR_HEIGHT) else {
            return;
        };
        let Ok(cr) = Context::new(&surface) else {
            return;
        };
        if background {
            let (r, g, b, a) = crate::glass::tint(dark, Tier::Bar);
            cr.set_source_rgba(r, g, b, a);
            let _ = cr.paint();
        }

        self.draw_titles(&cr, titles, open, &colors);
        let mut right = self.draw_clock_side(&cr, (width, open), clock, dark, &colors, config);

        let clock_font = font("Medium", 10.0);
        let slot = STATUS_ICON + config.menu_bar_spacing.min(32) as i32;
        let icons = self.status_icons(config);
        // Those that move go in the order they were left in, the ones not in it on the left.
        let order = self.reorder.as_ref().map_or(&config.menu_bar_order, |drag| &drag.order);
        let (fixed, mut moving): (Vec<Icon>, Vec<Icon>) =
            icons.into_iter().partition(|icon| self.order_name(&icon.0).is_none());
        moving.sort_by_key(|icon| {
            let name = self.order_name(&icon.0);
            let rank = name.as_ref().and_then(|name| order.iter().position(|placed| placed == name));
            // An input method not yet placed starts at the right, by the clock, where Windows
            // and the Mac have theirs.
            let input_method = name.is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                name.starts_with("item:fcitx") || name.starts_with("item:ibus")
            });
            (if rank.is_some() { 1 } else if input_method { 0 } else { 2 }, std::cmp::Reverse(rank))
        });
        let fixed_count = fixed.len();
        // The left and right ends of the icons that move.
        let mut region = (right, right);
        let mut placed = Vec::new();
        for (index, icon) in fixed.into_iter().chain(moving).enumerate() {
            if index == fixed_count {
                region.1 = right;
            }
            // The battery's percentage, when shown, goes before its icon, in the clock's type.
            let percent = self
                .battery
                .filter(|_| icon.0 == Source::Battery && config.menu_bar_battery_percent)
                .map(|battery| format!("{}%", battery.percent));
            let label_width = match &icon.0 {
                Source::Stats(View::Module(module)) => self.stats.item_width(*module, config) - STATUS_ICON,
                Source::Stats(View::Summary) => self.stats.combined_width(config) - STATUS_ICON,
                // The battery is wider than an icon, and the room for it goes with its percentage.
                Source::Battery => {
                    BATTERY_GLYPH - STATUS_ICON + percent.as_ref().map_or(0, |percent| text_size(percent, &clock_font).0 + 4)
                }
                _ => percent.as_ref().map_or(0, |percent| text_size(percent, &clock_font).0 + 4),
            };
            let rect = Rectangle::new(
                (right - slot - label_width, 0).into(),
                (slot + label_width, MENU_BAR_HEIGHT).into(),
            );
            right = rect.loc.x;
            placed.push((icon, rect, percent, label_width));
        }
        region.0 = right;

        self.draw_status_icons(&cr, placed, (width, region, slot), open, &colors, config);
        drop(cr);
        // A reading that slides in asks for the bar many times a second, and most of those
        // come out as the picture before: that one stays, and the display has nothing new.
        let hash = text::pixels_hash(&mut surface);
        if hash.is_some() && hash == self.picture_hash && self.picture.is_some() {
            return;
        }
        self.picture_hash = hash;
        self.picture = text::picture(surface);
    }

    /// Draws the bar's left side, the mark and then the application's menus, the one `open`
    /// lit, and keeps where each is.
    pub(super) fn draw_titles(
        &mut self,
        cr: &Context,
        titles: Vec<(Source, Option<String>)>,
        open: Option<usize>,
        colors: &Colors,
    ) {
        let title_font = font("Medium", 10.0);
        let app_font = font("Bold", 10.0);
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        // Left: the mark, then the application's menus.
        self.titles.clear();
        let mut x = 8;
        for (source, label) in titles {
            let font = if source == Source::App {
                &app_font
            } else {
                &title_font
            };
            let content = label
                .as_deref()
                .map_or(LOGO as i32, |label| text_size(label, font).0);
            let rect = Rectangle::new(
                (x, 0).into(),
                (content + TITLE_PADDING * 2, MENU_BAR_HEIGHT).into(),
            );
            let lit = open == Some(self.titles.len());
            if lit {
                highlight(cr, rect, colors);
            }
            let color = if lit { colors.on_ink } else { colors.ink };
            match &label {
                None => draw_logo(cr, f64::from(x + TITLE_PADDING), center - LOGO / 2.0, color),
                Some(label) => show_text(cr, label, font, f64::from(x + TITLE_PADDING), center, color),
            }
            self.titles.push(Title { rect, source });
            x += rect.size.w;
        }
    }

    /// Draws the bar's right end, from the edge in: the bell, the control center's button, the
    /// clock and the island, and keeps where each is. Returns where the system's items begin, on their right.
    pub(super) fn draw_clock_side(
        &mut self,
        cr: &Context,
        (width, open): (i32, Option<usize>),
        clock: &Face,
        dark: bool,
        colors: &Colors,
        config: &config::Config,
    ) -> i32 {
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        // Right, from the edge in: the bell, the control center's button, the clock, the
        // system's items, then the programs'.
        let slot = STATUS_ICON + config.menu_bar_spacing.min(32) as i32;
        let icon_at = |side| f64::from(side - STATUS_ICON) / 2.0;
        // The bell is what lights while the Notification Center is open, not the clock.
        let bell_rect = Rectangle::new((width - CLOCK_PADDING - slot, 0).into(), (slot, MENU_BAR_HEIGHT).into());
        let bell_lit = self.notification_center().is_some();
        if bell_lit {
            highlight(cr, bell_rect, colors);
        }
        crate::notification_center::draw_bar_icon(
            cr,
            f64::from(bell_rect.loc.x) + icon_at(slot),
            icon_at(MENU_BAR_HEIGHT),
            f64::from(STATUS_ICON),
            if bell_lit { colors.on_ink } else { colors.ink },
        );
        self.titles.push(Title {
            rect: bell_rect,
            source: Source::Notifications,
        });
        let control_rect = Rectangle::new((bell_rect.loc.x - slot, 0).into(), bell_rect.size);
        let control_lit = self.control().is_some();
        if control_lit {
            highlight(cr, control_rect, colors);
        }
        control::draw_bar_icon(
            cr,
            f64::from(control_rect.loc.x) + icon_at(slot),
            icon_at(MENU_BAR_HEIGHT),
            f64::from(STATUS_ICON),
            if control_lit { colors.on_ink } else { colors.ink },
        );
        self.titles.push(Title {
            rect: control_rect,
            source: Source::Control,
        });
        let clock_font = font("Medium", 10.0);
        let glyph_room = clock.glyph_day.map_or(0, |_| GLYPH_WIDTH + GLYPH_GAP);
        let clock_width = glyph_room + text_size(&clock.text, &clock_font).0;
        let mut right = control_rect.loc.x - CLOCK_PADDING - clock_width;
        let clock_rect = Rectangle::new(
            (right - CLOCK_PADDING, 0).into(),
            (clock_width + CLOCK_PADDING * 2, MENU_BAR_HEIGHT).into(),
        );
        // The flash lights the clock as an open menu's title is lit.
        let clock_lit = open == Some(self.titles.len()) || self.clock_panel().is_some() || clock.flash;
        if clock_lit {
            highlight(cr, clock_rect, colors);
        } else if config.clock_style != config::ClockStyle::Plain {
            let y = f64::from((MENU_BAR_HEIGHT - TITLE_HIGHLIGHT_HEIGHT) / 2);
            let (x, w, h) = (f64::from(clock_rect.loc.x), f64::from(clock_rect.size.w), f64::from(TITLE_HIGHLIGHT_HEIGHT));
            if config.clock_style == config::ClockStyle::Opaque {
                text::rounded_rectangle(cr, x, y, w, h, f64::from(crate::radius::INNER));
                cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, CLOCK_FILL_ALPHA);
                let _ = cr.fill();
            } else {
                text::rounded_rectangle(cr, x + 0.5, y + 0.5, w - 1.0, h - 1.0, f64::from(crate::radius::INNER) - 0.5);
                cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, CLOCK_OUTLINE_ALPHA);
                cr.set_line_width(1.0);
                let _ = cr.stroke();
            }
        }
        let clock_ink = if clock_lit { colors.on_ink } else { colors.ink };
        if let Some(day) = clock.glyph_day {
            crate::clockbar::draw_glyph(cr, f64::from(right), center, day, clock_ink);
        }
        show_text(cr, &clock.text, &clock_font, f64::from(right + glyph_room), center, clock_ink);
        self.titles.push(Title {
            rect: clock_rect,
            source: Source::Clock,
        });
        right -= CLOCK_PADDING;
        let island = self.stretch_island(config.animations);
        if island >= 1.0 {
            let rect = crate::island::pill(right, island);
            crate::island::draw_pill(cr, rect, self.island_uses(), (self.island().is_some(), dark));
            self.titles.push(Title { rect, source: Source::Island });
            right = rect.loc.x;
        }
        right
    }

    /// The items the bar shows right of the menus, the system's first and the programs' after.
    pub(super) fn status_icons(&self, config: &config::Config) -> Vec<Icon> {
        let mut icons: Vec<Icon> = Vec::new();
        if self.recording {
            let pause = if self.recording_paused {
                "media-record-symbolic"
            } else {
                "media-playback-pause-symbolic"
            };
            // Placed from the right: stop, and pause left of it.
            icons.push((
                Source::Recording,
                "recording".into(),
                "media-playback-stop-symbolic".into(),
                String::new(),
                None,
            ));
            icons.push((
                Source::RecordingPause,
                "recording-pause".into(),
                pause.into(),
                String::new(),
                None,
            ));
        }
        if self.battery.is_some() && config.menu_bar_battery {
            icons.push((Source::Battery, "battery".into(), String::new(), String::new(), None));
        }
        if let Some(network) = self.network.as_ref().filter(|_| config.menu_bar_network) {
            icons.push((
                Source::Network,
                "network".into(),
                network_icon(network).into(),
                String::new(),
                None,
            ));
        }
        if let Some(tunnels) = self.vpn.as_ref().filter(|tunnels| config.menu_bar_vpn && !tunnels.is_empty()) {
            icons.push((Source::Vpn, "vpn".into(), crate::vpn::icon(tunnels).into(), String::new(), None));
        }
        if let Some(volume) = self.sound.filter(|_| config.menu_bar_sound) {
            icons.push((
                Source::Sound,
                "sound".into(),
                sound_icon(volume).into(),
                String::new(),
                None,
            ));
        }
        // Placed from the right, so the first reading ends up leftmost, as Stats has them.
        let modules = self.stats.shown(config);
        let views: Vec<View> = if (config.stats_combined || !config.stats_text.is_empty()) && !modules.is_empty() {
            vec![View::Summary]
        } else {
            modules.into_iter().map(View::Module).collect()
        };
        for view in views.into_iter().rev() {
            icons.push((Source::Stats(view), view.order_name().into(), String::new(), String::new(), None));
        }
        icons.extend(self.items.iter().filter(|item| !item.passive).cloned().map(|item| {
            (
                Source::Status(item.key.clone()),
                item.key,
                item.icon_name,
                item.icon_theme_path,
                item.pixmap,
            )
        }));
        icons
    }

    /// Draws the system's and the programs' items where they were `placed`, those that move
    /// sliding within `region` to their places, and keeps where each is.
    pub(super) fn draw_status_icons(
        &mut self,
        cr: &Context,
        placed: Vec<Placed>,
        (width, region, slot): (i32, (i32, i32), i32),
        open: Option<usize>,
        colors: &Colors,
        config: &config::Config,
    ) {
        let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
        let clock_font = font("Medium", 10.0);
        let now = Instant::now();
        // A frame late by much is not taken as a jump.
        let seconds = now.duration_since(self.slid).as_secs_f64().min(0.05);
        self.slid = now;
        let sliding = self.reorder.is_some() || !self.slides.is_empty();
        let mut moved = false;
        let first = self.titles.len();
        self.titles
            .extend(placed.iter().map(|((source, ..), rect, ..)| Title { rect: *rect, source: source.clone() }));
        // The one dragged goes over those it passes.
        let dragged = self.reorder.as_ref().map(|drag| drag.name.clone());
        let mut placed: Vec<_> = placed.into_iter().enumerate().collect();
        placed.sort_by_key(|(_, ((source, ..), ..))| dragged.is_some() && self.order_name(source) == dragged);
        for (index, ((source, key, name, theme_path, pixmap), rect, percent, label_width)) in placed {
            let shift = match self.order_name(&source).filter(|_| sliding) {
                Some(order_name) => self.slide(order_name, rect, width, region, seconds, config.animations),
                None => 0.0,
            };
            moved |= shift != 0.0;
            cr.save().ok();
            cr.translate(shift, 0.0);
            let base = slot;
            let lit = open == Some(first + index)
                || (source == Source::Sound && self.sound_panel().is_some())
                || (source == Source::Network && self.network_panel().is_some())
                || matches!(source, Source::Stats(view) if self.stats_panel().is_some_and(|open| view.owns(open.view)));
            if lit {
                highlight(cr, rect, colors);
            }
            let tint = if lit { colors.on_ink } else { colors.ink };
            if let Some(percent) = &percent {
                let at = f64::from(rect.loc.x + (base - STATUS_ICON) / 2);
                show_text(cr, percent, &clock_font, at, center, tint);
            }
            if let Source::Stats(View::Module(module)) = source {
                self.stats.draw_item(cr, module, rect, tint, config);
            } else if source == Source::Stats(View::Summary) {
                self.stats.draw_combined(cr, rect, tint, config);
            } else if let Some(battery) = self.battery.filter(|_| source == Source::Battery) {
                let x = rect.loc.x + rect.size.w - (base - STATUS_ICON) / 2 - BATTERY_GLYPH;
                draw_battery(cr, f64::from(x), center, battery, self.low_power, tint);
            } else if let Some(icon) = self.icon(&key, &name, &theme_path, pixmap.as_ref(), tint) {
                let (w, h) = text::points(&icon);
                let scale = f64::from(STATUS_ICON) / w.max(h).max(1.0);
                cr.save().ok();
                cr.translate(
                    f64::from(rect.loc.x + label_width + (base - STATUS_ICON) / 2),
                    f64::from((MENU_BAR_HEIGHT - STATUS_ICON) / 2),
                );
                cr.scale(scale, scale);
                let _ = cr.set_source_surface(&icon, 0.0, 0.0);
                let _ = cr.paint();
                cr.restore().ok();
            }
            cr.restore().ok();
        }
        if self.reorder.is_none() && !moved {
            self.slides.clear();
        }
    }

    /// What the order of the bar's icons calls one that Ctrl and a drag move; none for one
    /// that stays put.
    pub(super) fn order_name(&self, source: &Source) -> Option<String> {
        Some(match source {
            Source::Battery => "battery".into(),
            Source::Network => "network".into(),
            Source::Vpn => "vpn".into(),
            Source::Sound => "sound".into(),
            Source::Stats(view) => view.order_name().into(),
            // Its key names it only while the program runs.
            Source::Status(key) => match self.items.iter().find(|item| item.key == *key && !item.id.is_empty()) {
                Some(item) => format!("item:{}", item.id),
                None => key.clone(),
            },
            _ => return None,
        })
    }

    /// The icons that move, by name, left to right, where the bar last put them.
    pub(super) fn movable_titles(&self) -> Vec<(String, Rectangle<i32, Logical>)> {
        let mut found: Vec<_> = self
            .titles
            .iter()
            .filter_map(|title| Some((self.order_name(&title.source)?, title.rect)))
            .collect();
        found.sort_by_key(|(_, rect)| rect.loc.x);
        found
    }

    /// How far from its place at `rect` the icon `name` is drawn, `seconds` on: the one
    /// dragged under the pointer, kept within the `region` of those that move, and the others
    /// sliding to where they now go.
    pub(super) fn slide(
        &mut self,
        name: String,
        rect: Rectangle<i32, Logical>,
        width: i32,
        region: (i32, i32),
        seconds: f64,
        animate: bool,
    ) -> f64 {
        let goal = f64::from(rect.loc.x - width);
        let held = self.reorder.as_ref().filter(|drag| drag.name == name);
        let (x, speed) = self.slides.entry(name).or_insert((goal, 0.0));
        if let Some(drag) = held {
            let (left, right) = (f64::from(region.0 - width), f64::from(region.1 - rect.size.w - width));
            *x = (drag.pointer - drag.grab).clamp(left, right);
            *speed = 0.0;
        } else {
            if animate {
                crate::motion::settle(x, speed, goal, ICON_SLIDE_RATE, seconds);
            }
            if !animate || ((*x - goal).abs() < 0.3 && speed.abs() < 1.0) {
                (*x, *speed) = (goal, 0.0);
            }
        }
        *x - goal
    }

    /// The pointer dragging an icon is at `x` on a bar `width` wide: the icon follows it, and
    /// goes to the place among the others nearest where it is.
    pub(super) fn reorder_to(&mut self, x: f64, width: i32) {
        let titles = self.movable_titles();
        let Some(drag) = self.reorder.as_mut() else {
            return;
        };
        drag.pointer = x - f64::from(width);
        let Some(dragged) = titles.iter().find(|(name, _)| *name == drag.name).map(|(_, rect)| rect.size.w) else {
            return;
        };
        let right = titles.iter().map(|(_, rect)| rect.loc.x + rect.size.w).max().unwrap_or(0);
        let others: Vec<&(String, Rectangle<i32, Logical>)> =
            titles.iter().filter(|(name, _)| *name != drag.name).collect();
        let widths: Vec<i32> = others.iter().map(|(_, rect)| rect.size.w).collect();
        let slot = reorder_slot(&widths, dragged, right, x - drag.grab);
        let mut order: Vec<String> = others.into_iter().map(|(name, _)| name.clone()).collect();
        order.insert(slot, drag.name.clone());
        drag.order = order;
    }

    /// Where a menu of these entries goes and where each entry is in it: under a title of
    /// the bar, or beside the row of another menu.
    pub(super) fn place_menu(
        entries: &[Entry],
        anchor: Rectangle<i32, Logical>,
        beside: bool,
        output: Size<i32, Logical>,
    ) -> (Rectangle<i32, Logical>, Vec<Rectangle<i32, Logical>>) {
        let label_font = font("", MENU_POINTS);
        let widest = entries
            .iter()
            .map(|entry| {
                let label = text_size(&entry.label, &label_font).0;
                let trailing = if !entry.children.is_empty() {
                    24
                } else if entry.shortcut.is_empty() {
                    0
                } else {
                    24 + text_size(&entry.shortcut, &label_font).0
                };
                label + trailing
            })
            .max()
            .unwrap_or(0);
        let width = (widest + CHECK_COLUMN + MENU_PADDING * 2 + 16).max(MENU_MIN_WIDTH);

        let mut rows = Vec::with_capacity(entries.len());
        let mut y = MENU_PADDING;
        for entry in entries {
            let height = match (entry.separator, entry.search) {
                (true, _) => SEPARATOR_HEIGHT,
                (_, true) => SEARCH_HEIGHT,
                _ => ROW_HEIGHT,
            };
            rows.push(Rectangle::new(
                (MENU_PADDING, y).into(),
                (width - MENU_PADDING * 2, height).into(),
            ));
            y += height;
        }
        let height = y + MENU_PADDING;
        let (x, top) = if beside {
            let right = anchor.loc.x + anchor.size.w + MENU_PADDING - SUBMENU_OVERLAP;
            // On the right if it fits there, else on the left.
            let x = if right + width <= output.w - 6 {
                right
            } else {
                anchor.loc.x - MENU_PADDING + SUBMENU_OVERLAP - width
            };
            (x, anchor.loc.y - MENU_PADDING)
        } else {
            (anchor.loc.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR)
        };
        let x = x.min(output.w - width - 6).max(6);
        let top = top
            .min(output.h - height - 6)
            .max(MENU_BAR_HEIGHT + GAP_BELOW_BAR);
        let rect = Rectangle::new((x, top).into(), (width, height).into());
        let rows = rows
            .into_iter()
            .map(|row| Rectangle::new(row.loc + rect.loc, row.size))
            .collect();
        (rect, rows)
    }

    pub(super) fn draw_menu(dark: bool, level: &mut Level) {
        let colors = colors(dark);
        let key = (level.highlighted, dark);
        if level.drawn == Some(key) && level.picture.is_some() {
            return;
        }
        level.drawn = Some(key);
        let waits = text::icon_waits();
        let size: Size<i32, Logical> = level.rect.size;
        let Some((surface, cr)) = crate::control::draw_panel(size.w, size.h, dark, MENU_RADIUS) else {
            return;
        };

        let label_font = font("", MENU_POINTS);
        let indent = f64::from(CHECK_COLUMN);
        for (index, (entry, row)) in level.entries.iter().zip(&level.rows).enumerate() {
            let local = Rectangle::<i32, Logical>::new(row.loc - level.rect.loc, row.size);
            let (x, y, w, h) = (
                f64::from(local.loc.x),
                f64::from(local.loc.y),
                f64::from(local.size.w),
                f64::from(local.size.h),
            );
            let center = y + h / 2.0;
            if entry.separator {
                cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.12);
                cr.rectangle(x + 4.0, center, w - 8.0, 1.0);
                let _ = cr.fill();
                continue;
            }
            if entry.search {
                let field = f64::from(FIELD_HEIGHT);
                draw_field(&cr, (x, y + 2.0, w, field), &colors);
                let center = y + 2.0 + field / 2.0;
                let (text, color) = if entry.label.is_empty() {
                    ("搜尋", colors.ink_3)
                } else {
                    (entry.label.as_str(), colors.ink)
                };
                show_text(&cr, text, &label_font, x + 12.0, center, color);
                if !entry.label.is_empty() {
                    // The caret, after what was typed.
                    let typed = text_size(&entry.label, &label_font).0;
                    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
                    cr.rectangle(x + 13.0 + f64::from(typed), center - 8.0, 1.0, 16.0);
                    let _ = cr.fill();
                }
                continue;
            }
            let lit = level.highlighted == Some(index);
            if lit {
                text::rounded_rectangle(&cr, x, y, w, h, f64::from(crate::radius::INNER));
                cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
                let _ = cr.fill();
            }
            let color = match (lit, entry.enabled) {
                (true, _) => colors.on_ink,
                (false, true) => colors.ink,
                (false, false) => colors.ink_3,
            };
            if entry.checked == Some(true) {
                // The same mark GTK's menus show, from data/themes/gtk/nekoland.css.
                if let Some(mark) = text::named_icon("nekoland-check-symbolic", "", CHECK_MARK, color) {
                    let _ = cr.set_source_surface(&mark, x + f64::from(CHECK_INSET), center - f64::from(CHECK_MARK) / 2.0);
                    let _ = cr.paint();
                }
            } else if let Some(icon) = entry
                .icon
                .iter()
                .find_map(|name| text::named_icon(name, "", 16, color))
            {
                let _ = cr.set_source_surface(&icon, x + 3.0, center - 8.0);
                let _ = cr.paint();
            }
            show_text(&cr, &entry.label, &label_font, x + indent, center, color);
            let trailing_color = if lit { colors.on_ink } else { colors.ink_3 };
            if !entry.children.is_empty() {
                // The same arrow GTK's menus show, from data/themes/gtk/nekoland.css.
                if let Some(arrow) = text::named_icon("nekoland-submenu-symbolic", "", 16, trailing_color) {
                    let _ = cr.set_source_surface(&arrow, x + w - 22.0, center - 8.0);
                    let _ = cr.paint();
                }
            } else if !entry.shortcut.is_empty() {
                let width = text_size(&entry.shortcut, &label_font).0;
                show_text(
                    &cr,
                    &entry.shortcut,
                    &label_font,
                    x + w - 10.0 - f64::from(width),
                    center,
                    trailing_color,
                );
            }
        }
        drop(cr);
        level.picture = text::picture(surface);
        if text::icon_waits() != waits {
            level.drawn = None;
        }
    }
}

