//! How the Control Center's parts are drawn: tiles, rows, sliders, switches and the
//! player, and the pieces other panels draw with too.

use super::*;

/// The wells the panel's parts are grouped in, each with its title if it has one; a well still
/// too short to see while it opens is left out.
pub(super) fn draw_groups(
    cr: &Context,
    colors: &Colors,
    groups: &[(Rectangle<i32, Logical>, Option<&'static str>)],
    small: &pango::FontDescription,
) {
    let well_radius = f64::from(radius::WELL);
    for (group, title) in groups {
        if group.size.h < 2 {
            continue;
        }
        draw_well(cr, colors, *group, well_radius);
        if let Some(title) = title {
            show_text(
                cr,
                title,
                small,
                f64::from(group.loc.x + 12),
                f64::from(group.loc.y + 18),
                colors.ink_3,
            );
        }
    }
}

/// A tile: filled in ink when it is on and a well when it is off, its icon, its title and what
/// it says under the title, drawn a little smaller while it is pressed.
pub(super) fn draw_tile(
    cr: &Context,
    colors: &Colors,
    shown: &Shown,
    (tile, area): (Part, Rectangle<i32, Logical>),
    (on, icon, title, detail): (bool, &'static str, &'static str, Option<String>),
    label: &pango::FontDescription,
    small: &pango::FontDescription,
) {
    let (x, y, w, h) = to_f64(area);
    let center = y + h / 2.0;
    let well_radius = f64::from(radius::WELL);
    cr.save().ok();
    if shown.pressed == Some(tile) {
        cr.translate(x + w / 2.0, center);
        cr.scale(PRESSED_SCALE, PRESSED_SCALE);
        cr.translate(-(x + w / 2.0), -center);
    }
    if on {
        text::rounded_rectangle(cr, x, y, w, h, well_radius);
        cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
        let _ = cr.fill();
    } else {
        draw_well(cr, colors, area, well_radius);
    }
    let color = if on { colors.on_ink } else { colors.ink };
    draw_icon(cr, icon, x + 12.0, center, color);
    match detail {
        Some(detail) => {
            show_text(cr, title, label, x + 38.0, center - 8.0, color);
            cr.push_group();
            let width = w - 38.0 - if tile == Part::Network { 22.0 } else { 8.0 };
            show_line(cr, &detail, small, (x + 38.0, center + 9.0, width), color);
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(0.7);
        }
        None => show_text(cr, title, label, x + 38.0, center, color),
    }
    if tile == Part::Network && shown.wifi.is_some() {
        let turn = f64::from(shown.wifi_open) / 1000.0;
        draw_chevron(cr, x + w - 14.0, center, turn, color);
    }
    cr.restore().ok();
}

/// A network of the Wi-Fi list: a tick when joined, its name, a lock when it asks for a
/// password, and its signal.
pub(super) fn draw_network_row(
    cr: &Context,
    colors: &Colors,
    shown: &Shown,
    index: usize,
    area: Rectangle<i32, Logical>,
    label: &pango::FontDescription,
) {
    let Some(network) = shown.wifi.as_ref().and_then(|wifi| wifi.networks.get(index)) else {
        return;
    };
    let (x, y, w, h) = to_f64(area);
    let center = y + h / 2.0;
    let color = draw_list_row(cr, colors, area, shown.hovered == Some(Part::Wifi(index)));
    if network.active {
        show_text(cr, "✓", label, x + 10.0, center, color);
    }
    let icon = match network.signal {
        0..=24 => "network-wireless-signal-weak-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    };
    let signal_x = x + w - 10.0 - f64::from(ICON);
    let lock = if network.secure { f64::from(ICON) + 4.0 } else { 0.0 };
    show_line(cr, &network.ssid, label, (x + 34.0, center, w - 70.0 - lock), color);
    if network.secure {
        draw_icon(cr, "changes-prevent-symbolic", signal_x - lock, center, color);
    }
    draw_icon(cr, icon, signal_x, center, color);
}

/// A profile of the lights, filled in ink when it is the one in use.
pub(super) fn draw_profile_chip(
    cr: &Context,
    colors: &Colors,
    shown: &Shown,
    index: usize,
    area: Rectangle<i32, Logical>,
    small: &pango::FontDescription,
) {
    let Some(lights) = &shown.lights else {
        return;
    };
    let Some(name) = lights.profiles.get(index) else {
        return;
    };
    let (x, y, w, h) = to_f64(area);
    let center = y + h / 2.0;
    let current = lights.current.as_ref() == Some(name);
    let color = if current {
        text::rounded_rectangle(cr, x, y, w, h, h / 2.0);
        cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
        let _ = cr.fill();
        colors.on_ink
    } else {
        draw_well(cr, colors, area, h / 2.0);
        if shown.hovered == Some(Part::LightsProfile(index)) {
            draw_well(cr, colors, area, h / 2.0);
        }
        colors.ink
    };
    show_line(cr, name, small, (x + 10.0, center, w - 20.0), color);
}

/// A slider, with the icon of the brightness it sets if it sets one, filled to its level, or
/// empty when what it sets is muted or off.
pub(super) fn draw_slider_part(cr: &Context, colors: &Colors, shown: &Shown, slider: Part, area: Rectangle<i32, Logical>) {
    let (_, y, _, h) = to_f64(area);
    let center = y + h / 2.0;
    let left = f64::from(PADDING + 12);
    if slider == Part::Brightness {
        draw_icon(cr, "display-brightness-symbolic", left, center, colors.ink);
    }
    if slider == Part::LightsBrightness {
        draw_icon(cr, "keyboard-brightness-symbolic", left, center, colors.ink);
    }
    let (level, muted) = match slider {
        Part::Brightness => (shown.brightness.unwrap_or(0), false),
        Part::LightsBrightness => shown
            .lights
            .as_ref()
            .map_or((0, false), |lights| (lights.brightness / 10, !lights.on)),
        Part::Volume => shown
            .volume
            .map_or((0, false), |volume| (volume.percent, volume.muted)),
        _ => shown
            .microphone
            .map_or((0, false), |volume| (volume.percent, volume.muted)),
    };
    let level = if muted {
        0.0
    } else {
        f64::from(level.min(100)) / 100.0
    };
    draw_valued_slider(cr, colors, shown.dark, area, level);
}

/// The output or input device in use, with a chevron that turns as its list opens.
pub(super) fn draw_current_device(
    cr: &Context,
    colors: &Colors,
    shown: &Shown,
    part: Part,
    area: Rectangle<i32, Logical>,
    label: &pango::FontDescription,
) {
    let (x, y, w, h) = to_f64(area);
    let center = y + h / 2.0;
    let (devices, open) = match part {
        Part::Output => (&shown.sinks, shown.output_open),
        _ => (&shown.sources, shown.input_open),
    };
    let current = devices.iter().find(|device| device.default).or_else(|| devices.first());
    if part == Part::Output {
        draw_speaker(cr, x + 8.0, center, colors.ink);
    } else {
        draw_icon(
            cr,
            "audio-input-microphone-symbolic",
            x + 8.0,
            center,
            colors.ink,
        );
    }
    if let Some(device) = current {
        show_line(
            cr,
            &device.description,
            label,
            (x + 34.0, center, w - 64.0),
            colors.ink,
        );
    }
    let turn = f64::from(open) / 1000.0;
    draw_chevron(cr, x + w - 16.0, center, turn, colors.ink_3);
    if open > 0 {
        rule(cr, colors, x, y + h + f64::from(LIST_RULE / 2), w);
    }
}

/// A device of the output or input list, ticked when it is the one in use.
pub(super) fn draw_device_row(
    cr: &Context,
    colors: &Colors,
    shown: &Shown,
    (part, area): (Part, Rectangle<i32, Logical>),
    index: usize,
    label: &pango::FontDescription,
) {
    let devices = if matches!(part, Part::Sink(_)) {
        &shown.sinks
    } else {
        &shown.sources
    };
    let Some(device) = devices.get(index) else {
        return;
    };
    let (x, y, w, h) = to_f64(area);
    let center = y + h / 2.0;
    let color = draw_list_row(cr, colors, area, shown.hovered == Some(part));
    if device.default {
        show_text(cr, "✓", label, x + 10.0, center, color);
    }
    show_line(
        cr,
        &device.description,
        label,
        (x + 34.0, center, w - 44.0),
        color,
    );
}

/// A panel's glass, its corners and its edge, on a surface of its own size to draw into. The
/// edge is a window's (src/glass.rs): one line lighter than what is behind by an eighth.
pub(crate) fn draw_panel(width: i32, height: i32, dark: bool, radius: i32) -> Option<(ImageSurface, Context)> {
    let surface = text::canvas(width, height).ok()?;
    let cr = Context::new(&surface).ok()?;
    let (w, h, radius) = (f64::from(width), f64::from(height), f64::from(radius));
    text::rounded_rectangle(&cr, 0.5, 0.5, w - 1.0, h - 1.0, radius);
    let (r, g, b, a) = crate::glass::tint(dark, Tier::Menu);
    cr.set_source_rgba(r, g, b, a);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, EDGE_LIGHT);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    Some((surface, cr))
}

/// How much lighter than what is behind a window's edge is, as src/glass.rs draws it.
pub(super) const EDGE_LIGHT: f64 = 0.12;

/// A switch, lit in ink when on, its knob at the end it is turned to.
pub(super) fn draw_switch(cr: &Context, colors: &Colors, (x, y, w, h): (f64, f64, f64, f64), on: bool) {
    text::rounded_rectangle(cr, x, y, w, h, h / 2.0);
    let alpha = if on { 1.0 } else { 0.18 };
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, alpha);
    let _ = cr.fill();
    let radius = h / 2.0 - 2.0;
    let knob = if on { x + w - h / 2.0 } else { x + h / 2.0 };
    cr.arc(knob, y + h / 2.0, radius, 0.0, std::f64::consts::TAU);
    let fill = if on { colors.on_ink } else { (1.0, 1.0, 1.0) };
    cr.set_source_rgb(fill.0, fill.1, fill.2);
    let _ = cr.fill();
}

/// The well a panel's parts sit in.
pub(crate) fn draw_well(cr: &Context, colors: &Colors, area: Rectangle<i32, Logical>, radius: f64) {
    let (x, y, w, h) = to_f64(area);
    text::rounded_rectangle(cr, x, y, w, h, radius);
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.07);
    let _ = cr.fill();
}

/// A row of a list, lit in ink under the pointer as a menu's item is; the colour its text takes.
pub(crate) fn draw_list_row(
    cr: &Context,
    colors: &Colors,
    area: Rectangle<i32, Logical>,
    lit: bool,
) -> (f64, f64, f64) {
    if !lit {
        return colors.ink;
    }
    let (x, y, w, h) = to_f64(area);
    text::rounded_rectangle(cr, x, y, w, h, f64::from(radius::INNER));
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    let _ = cr.fill();
    colors.on_ink
}

/// A tile's look: whether it is on, its icon, its title and what it says under the title.
pub(super) fn tile_face(
    tile: Part,
    shown: &Shown,
    bluetooth: bool,
) -> (bool, &'static str, &'static str, Option<String>) {
    match tile {
        Part::Network => {
            let network = shown.network.as_ref();
            let title = match network {
                Some(network) if network.wireless => "Wi-Fi",
                Some(_) => "乙太網路",
                None => "網路",
            };
            let connected = network.is_some_and(|network| network.connected);
            let icon = network.map_or("network-offline-symbolic", network_icon);
            let active = shown
                .wifi
                .as_ref()
                .and_then(|wifi| wifi.networks.iter().find(|network| network.active));
            let (on, detail) = match (&shown.wifi, active) {
                (Some(wifi), _) if !wifi.on => (false, "已關閉".to_string()),
                (Some(_), Some(active)) => (true, active.ssid.clone()),
                _ => (connected, if connected { "已連線" } else { "未連線" }.to_string()),
            };
            (on, icon, title, Some(detail))
        }
        Part::Bluetooth => {
            let (icon, detail) = if bluetooth {
                ("bluetooth-symbolic", "未連線")
            } else {
                ("bluetooth-disabled-symbolic", "沒有裝置")
            };
            (false, icon, "藍牙", Some(detail.to_string()))
        }
        Part::KoukeDrop => (shown.koukedrop.0, "koukedrop-filled-symbolic", "KoukeDrop", Some(shown.koukedrop.1.clone())),
        Part::Quiet => (shown.quiet, "notifications-disabled-symbolic", "勿擾", None),
        Part::Dark => (shown.dark, "weather-clear-night-symbolic", "深色", None),
        Part::Night => (shown.night, "night-light-symbolic", "夜覽", None),
        Part::LowPower => {
            let detail = shown.battery.map(|battery| {
                let source = if battery.adapter { "電源轉接器" } else { "電池" };
                format!("{source} {}%", battery.percent)
            });
            let icon = match shown.battery {
                Some(battery) if battery.charging => "battery-good-charging-symbolic",
                Some(battery) if battery.percent <= 20 => "battery-caution-symbolic",
                _ => "battery-good-symbolic",
            };
            (shown.low_power, icon, "低耗電模式", detail)
        }
        _ => (false, "applets-screenshooter-symbolic", "截圖", None),
    }
}

pub(crate) fn to_f64(area: Rectangle<i32, Logical>) -> (f64, f64, f64, f64) {
    (
        f64::from(area.loc.x),
        f64::from(area.loc.y),
        f64::from(area.size.w),
        f64::from(area.size.h),
    )
}

/// One line of text, cut short with an ellipsis where it would pass `width`.
pub(crate) fn show_line(
    cr: &Context,
    line: &str,
    font: &pango::FontDescription,
    (x, center, width): (f64, f64, f64),
    color: (f64, f64, f64),
) {
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(line);
    layout.set_width((width.max(0.0) * f64::from(pango::SCALE)) as i32);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    let (_, height) = layout.pixel_size();
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.move_to(x, center - f64::from(height) / 2.0);
    pangocairo::functions::show_layout(cr, &layout);
}

/// The rule between a list's row and the rows under it.
pub(crate) fn rule(cr: &Context, colors: &Colors, x: f64, y: f64, width: f64) {
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.12);
    cr.rectangle(x + 4.0, y.floor(), width - 8.0, 1.0);
    let _ = cr.fill();
}

/// A symbolic icon from the theme, its left edge at `x`, centred on `center`.
pub(crate) fn draw_icon(cr: &Context, name: &str, x: f64, center: f64, color: (f64, f64, f64)) {
    if let Some(icon) = text::named_icon(name, "", ICON, color) {
        let _ = cr.set_source_surface(&icon, x, center - f64::from(ICON) / 2.0);
        let _ = cr.paint();
    }
}

/// A speaker box, apart from the volume's icon, for the device the sound plays on.
pub(super) fn draw_speaker(cr: &Context, x: f64, center: f64, color: (f64, f64, f64)) {
    let y = center - f64::from(ICON) / 2.0;
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.set_line_width(1.5);
    text::rounded_rectangle(cr, x + 4.0, y + 1.75, 8.0, 12.5, 1.5);
    let _ = cr.stroke();
    cr.arc(x + 8.0, y + 9.5, 2.0, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();
    cr.arc(x + 8.0, y + 4.6, 0.75, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
}

/// A slider's value, its digits all as wide.
pub(crate) fn value_layout(cr: &Context, value: &str) -> pango::Layout {
    let layout = text::new_layout(cr);
    layout.set_font_description(Some(&font("", 10.0)));
    layout.set_text(value);
    let digits = pango::AttrList::new();
    digits.insert(pango::AttrFontFeatures::new("tnum 1"));
    layout.set_attributes(Some(&digits));
    layout
}

/// How wide a slider's widest value, "100%", is.
pub(super) fn value_width() -> i32 {
    let Ok(surface) = ImageSurface::create(cairo::Format::ARgb32, 1, 1) else {
        return 0;
    };
    let Ok(cr) = Context::new(&surface) else {
        return 0;
    };
    value_layout(&cr, "100%").pixel_size().0
}

/// Where a slider's icon and its track go in a row at `y` of a well as wide as the panel:
/// the icon at the left, the value, then the track. The track is where the knob can go, which
/// stays within the line: a group's padding, then the design language's 8 either side of the
/// widest value, and the line stops a group's padding from the well's edge.
/// What plays: its cover and title, then the buttons, from `y` on.
pub(super) fn layout_player(
    groups: &mut Vec<(Rectangle<i32, Logical>, Option<&'static str>)>,
    parts: &mut Vec<(Part, Rectangle<i32, Logical>)>,
    y: &mut i32,
) {
    let inner = WIDTH - PADDING * 2;
    groups.push((rect(PADDING, *y, inner, PLAYER_HEIGHT), None));
    let buttons = [Part::Previous, Part::PlayPause, Part::Next];
    let first = PADDING + inner - 8 - BUTTON * buttons.len() as i32;
    parts.push((
        Part::Player,
        rect(
            PADDING + 12,
            *y + (PLAYER_HEIGHT - ART) / 2,
            first - PADDING - 20,
            ART,
        ),
    ));
    for (index, part) in buttons.into_iter().enumerate() {
        parts.push((
            part,
            rect(
                first + BUTTON * index as i32,
                *y + (PLAYER_HEIGHT - BUTTON) / 2,
                BUTTON,
                BUTTON,
            ),
        ));
    }
    *y += PLAYER_HEIGHT + GAP;
}

pub(crate) fn slider_row(y: i32) -> (Rectangle<i32, Logical>, Rectangle<i32, Logical>) {
    let start = 12 + ICON + 8 + value_width() + 8 + KNOB;
    let inner = WIDTH - PADDING * 2;
    (rect(PADDING + 8, y, 24, 24), rect(PADDING + start, y, inner - start - 12 - KNOB, 24))
}

/// A slider in its row at `area`, where its knob's centre travels, with its value before it.
pub(crate) fn draw_valued_slider(cr: &Context, colors: &Colors, dark: bool, area: Rectangle<i32, Logical>, level: f64) {
    let (x, y, w, h) = to_f64(area);
    let center = y + h / 2.0;
    draw_slider(cr, colors, dark, (x, center, w), level);
    let value = value_layout(cr, &format!("{:.0}%", level * 100.0));
    let (width, height) = value.pixel_size();
    cr.set_source_rgb(colors.ink_3.0, colors.ink_3.1, colors.ink_3.2);
    cr.move_to(x - f64::from(KNOB + 8 + width), center - f64::from(height) / 2.0);
    pangocairo::functions::show_layout(cr, &value);
}

/// A track, filled in ink as far as `level`, with its knob there. `x` and `width` are where
/// the knob's centre travels; the line runs a knob further each way, out to its far side,
/// as Settings' sliders do.
pub(crate) fn draw_slider(cr: &Context, colors: &Colors, dark: bool, (x, center, width): (f64, f64, f64), level: f64) {
    let at = x + width * level;
    let knob = f64::from(KNOB);
    let x = x - knob;
    text::rounded_rectangle(cr, x, center - 2.0, width + knob * 2.0, 4.0, 2.0);
    // Light ink on dark glass shows less, so the empty track takes more of it there.
    let empty = if dark { 0.25 } else { 0.16 };
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, empty);
    let _ = cr.fill();
    text::rounded_rectangle(cr, x, center - 2.0, at - x, 4.0, 2.0);
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    let _ = cr.fill();
    cr.arc(at, center, f64::from(KNOB), 0.0, std::f64::consts::TAU);
    cr.set_source_rgb(colors.on_ink.0, colors.on_ink.1, colors.on_ink.2);
    let _ = cr.fill_preserve();
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
}

/// The menus' submenu arrow, pointing right, turned down as far as `turn`, from 0 to 1.
pub(crate) fn draw_chevron(cr: &Context, x: f64, center: f64, turn: f64, color: (f64, f64, f64)) {
    let Some(arrow) = text::named_icon("nekoland-submenu-symbolic", "", 16, color) else {
        return;
    };
    cr.save().ok();
    cr.translate(x, center);
    cr.rotate(turn * std::f64::consts::FRAC_PI_2);
    let _ = cr.set_source_surface(&arrow, -8.0, -8.0);
    let _ = cr.paint();
    cr.restore().ok();
}

/// The control center's icon in the bar: two switches, one on each side.
pub(crate) fn draw_bar_icon(cr: &Context, x: f64, y: f64, size: f64, color: (f64, f64, f64)) {
    let s = size / 16.0;
    cr.save().ok();
    cr.translate(x, y);
    cr.scale(s, s);
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.set_line_width(1.5);
    for (top, knob) in [(2.75, 11.75), (8.75, 4.25)] {
        text::rounded_rectangle(cr, 1.75, top, 12.5, 4.5, 2.25);
        let _ = cr.stroke();
        cr.arc(knob, top + 2.25, 1.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
    cr.restore().ok();
}
