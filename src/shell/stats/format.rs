use std::{
    io::Write,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Sender},
};

use cairo::{Context, LinearGradient};

use crate::{
    clockmenu::show_right,
    config::StatsScale,
    control::show_line,
    fileinfo::{RED, YELLOW},
    menubar::{font, show_text, text_size, Colors},
    text,
};

use super::panel::Rail;
use super::*;

// Words.

pub(super) fn percent(value: f64) -> String {
    format!("{:.0}%", value * 100.0)
}

/// Bytes in the binary units, with a decimal under ten.
pub(super) fn size_text(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes.max(0.0);
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub(super) fn speed_text(bytes: f64) -> String {
    format!("{}/s", size_text(bytes))
}

/// Bytes a second as bits, in the decimal units networks are sold in.
pub(super) fn bits_text(bytes: f64) -> String {
    const UNITS: [&str; 4] = ["b/s", "Kb/s", "Mb/s", "Gb/s"];
    let mut value = (bytes * 8.0).max(0.0);
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// What the helper is told to set the fan at `pwm`: `mode`, its `pwm_enable`, or `speed`,
/// how fast from 0 to 255.
pub(super) fn fan_command(command: &str, pwm: &str, value: u32) -> String {
    format!("{command} {pwm} {value}\n")
}

/// Where the fans are set from: a thread handing each command to the helper, started once
/// as root through pkexec and kept until the compositor exits and its input closes, so the
/// password is asked once a login. Started again, asking again, if it was refused or ended.
pub(super) fn fan_helper() -> Option<Sender<String>> {
    let (sender, commands) = mpsc::channel::<String>();
    let spawned = std::thread::Builder::new().name("nekoland-fan".into()).spawn(move || {
        let mut helper: Option<Child> = None;
        for command in commands {
            if let Some(mut ended) = helper.take_if(|child| !matches!(child.try_wait(), Ok(None))) {
                let _ = ended.wait();
            }
            if helper.is_none() {
                match Command::new("pkexec").args([FAN_HELPER, "serve"]).stdin(Stdio::piped()).spawn() {
                    Ok(child) => helper = Some(child),
                    Err(err) => {
                        tracing::warn!("pkexec {FAN_HELPER} serve: {err}");
                        continue;
                    }
                }
            }
            let child = helper.as_mut().expect("started above");
            let written = child.stdin.as_mut().expect("piped").write_all(command.as_bytes());
            if let Err(err) = written {
                tracing::warn!("{FAN_HELPER}: {err}");
                let _ = child.kill();
                let _ = child.wait();
                helper = None;
            }
        }
    });
    match spawned {
        Ok(_) => Some(sender),
        Err(err) => {
            tracing::warn!("nekoland-fan: {err}");
            None
        }
    }
}

/// `template` with each reading's name, `$cpu` and the like, replaced by its value, or by – for
/// one not read.
pub(super) fn fill_text(template: &str, sample: &Sample, fahrenheit: bool) -> String {
    let usage = |module| sample.fraction(module).map(percent);
    let net = sample.network.as_ref();
    [
        ("$cpu", usage(Module::Cpu)),
        ("$gpu", usage(Module::Gpu)),
        ("$ram", usage(Module::Ram)),
        ("$disk", usage(Module::Disk)),
        ("$temp", sample.hottest().map(|(_, celsius)| temperature_text(*celsius, fahrenheit, false))),
        ("$down", net.map(|net| speed_text(net.received))),
        ("$up", net.map(|net| speed_text(net.sent))),
        ("$power", sample.power.as_ref().map(|power| watts_text(power.total))),
    ]
    .into_iter()
    .fold(template.to_string(), |text, (name, value)| text.replace(name, value.as_deref().unwrap_or("–")))
}

pub(super) fn watts_text(watts: f64) -> String {
    format!("{watts:.0} W")
}

pub(super) fn temperature_text(celsius: f64, fahrenheit: bool, unit: bool) -> String {
    let (value, symbol) = if fahrenheit { (celsius * 9.0 / 5.0 + 32.0, "°F") } else { (celsius, "°C") };
    if unit {
        format!("{value:.0} {symbol}")
    } else {
        format!("{value:.0}°")
    }
}

pub(super) fn uptime_text(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    if days > 0 {
        format!("{days} 天 {hours} 小時")
    } else if hours > 0 {
        format!("{hours} 小時 {minutes} 分")
    } else {
        format!("{minutes} 分")
    }
}

/// Ink, or yellow and red where a value needs attention.
pub(super) fn level_color(value: f64, ink: Rgb) -> Rgb {
    if value >= ALERT {
        RED
    } else if value >= WARN {
        YELLOW
    } else {
        ink
    }
}

pub(super) fn lerp(from: f64, to: f64, progress: f64) -> f64 {
    from + (to - from) * progress
}

/// The colour of a reading eased from how full it was `before` to how full it is `now`:
/// ink, turning to yellow and to red past the thresholds over the same time.
pub(super) fn level_mix((before, now): (f64, f64), progress: f64, ink: Rgb) -> Rgb {
    let (from, to) = (level_color(before, ink), level_color(now, ink));
    (lerp(from.0, to.0, progress), lerp(from.1, to.1, progress), lerp(from.2, to.2, progress))
}

/// A rail at `y` across `width`: its name, what it reads, its parts filling the track, the
/// second at half strength, and what each part is or a line of it under them.
pub(super) fn draw_rail(cr: &Context, colors: &Colors, rail: &Rail, (x, y, width): (f64, f64, f64), progress: f64) {
    let label = font("", 10.0);
    let strong = font("Medium", 10.0);
    let small = font("", 9.0);
    let color = level_mix(rail.level, progress, colors.ink);
    let center = y + 10.0;
    let (before, figure, after) = &rail.value;
    let mut right = x + width;
    for (text, font, color) in [(after, &label, colors.ink_3), (figure, &strong, color), (before, &label, colors.ink_3)] {
        show_right(cr, text, font, (right, center), color);
        right -= f64::from(text_size(text, font).0);
    }
    show_line(cr, &rail.name, &label, (x, center, right - x - 8.0), colors.ink);

    let track = y + 20.0;
    text::rounded_rectangle(cr, x, track, width, RAIL, RAIL / 2.0);
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.12);
    let _ = cr.fill();
    let (mut at, mut room) = (x, 1.0);
    for (index, part) in rail.parts.iter().enumerate() {
        let part = part.clamp(0.0, room);
        room -= part;
        // Parts side by side are kept apart, so that two are told apart in so thin a rail.
        let gap = if rail.parts.get(index + 1).is_some_and(|next| *next > 0.0) { RAIL_GAP } else { 0.0 };
        let length = part * width - gap;
        if length >= 1.0 {
            text::rounded_rectangle(cr, at, track, length, RAIL, (RAIL / 2.0).min(length / 2.0));
            cr.set_source_rgba(color.0, color.1, color.2, if index == 0 { 1.0 } else { 0.5 });
            let _ = cr.fill();
        }
        at += part * width;
    }

    let mut below = y + f64::from(RAIL_ROW) + 4.0;
    if !rail.legend.is_empty() {
        let mut at = x;
        for (index, name) in rail.legend.iter().enumerate() {
            cr.new_sub_path();
            cr.arc(at + 3.0, below, 3.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(color.0, color.1, color.2, if index == 0 { 1.0 } else { 0.5 });
            let _ = cr.fill();
            show_text(cr, name, &small, at + 10.0, below, colors.ink_3);
            at += 10.0 + f64::from(text_size(name, &small).0) + 12.0;
        }
        below += f64::from(NOTE_ROW);
    }
    if let Some(note) = &rail.note {
        show_line(cr, note, &small, (x, below, width), colors.ink_3);
    }
}

// Drawing, shared by the bar and the panels.

/// A line of `values` from 0 to 1, oldest first, across `capacity` places of `area`, the
/// newest `slide` of the way in from the right, over a fill that fades down from it.
pub(super) fn draw_line(cr: &Context, (x, y, w, h): (f64, f64, f64, f64), values: &[f64], capacity: usize, slide: f64, color: Rgb, width: f64, fill: bool) {
    if values.len() < 2 {
        return;
    }
    let step = w / (capacity.max(2) - 1) as f64;
    let last = values.len() - 1;
    let point = |index: usize, value: f64| {
        (
            x + w - (last - index) as f64 * step + (1.0 - slide) * step,
            y + h - value.clamp(0.0, 1.0) * (h - width) - width / 2.0,
        )
    };
    cr.save().ok();
    cr.rectangle(x, y, w, h);
    cr.clip();
    let first = values.len().saturating_sub(capacity + 1);
    let trace = |cr: &Context| {
        for (index, value) in values.iter().enumerate().skip(first) {
            let (px, py) = point(index, *value);
            if index == first {
                cr.move_to(px, py);
            } else {
                cr.line_to(px, py);
            }
        }
    };
    if fill {
        trace(cr);
        cr.line_to(point(last, 0.0).0, y + h);
        cr.line_to(point(first, 0.0).0, y + h);
        cr.close_path();
        let gradient = LinearGradient::new(0.0, y, 0.0, y + h);
        gradient.add_color_stop_rgba(0.0, color.0, color.1, color.2, 0.3);
        gradient.add_color_stop_rgba(1.0, color.0, color.1, color.2, 0.02);
        let _ = cr.set_source(&gradient);
        let _ = cr.fill();
    }
    trace(cr);
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.set_line_width(width);
    cr.set_line_join(cairo::LineJoin::Round);
    let _ = cr.stroke();
    cr.restore().ok();
}

/// Bars from 0 to 1 side by side across `area`, each on a track, and with `alert` yellow or red
/// when high.
pub(super) fn draw_columns(cr: &Context, (x, y, w, h): (f64, f64, f64, f64), values: &[f64], gap: f64, ink: Rgb, alert: bool) {
    if values.is_empty() {
        return;
    }
    let count = values.len() as f64;
    let width = ((w - gap * (count - 1.0)) / count).max(1.0);
    let radius = (width / 2.0).min(2.0);
    for (index, value) in values.iter().enumerate() {
        let left = x + index as f64 * (width + gap);
        text::rounded_rectangle(cr, left, y, width, h, radius);
        cr.set_source_rgba(ink.0, ink.1, ink.2, 0.15);
        let _ = cr.fill();
        let filled = (value.clamp(0.0, 1.0) * h).max(if *value > 0.0 { 1.0 } else { 0.0 });
        if filled > 0.0 {
            text::rounded_rectangle(cr, left, y + h - filled, width, filled, radius.min(filled / 2.0));
            let (r, g, b) = if alert { level_color(*value, ink) } else { ink };
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill();
        }
    }
}

/// So many cores that their bars would crowd the bar are shown as pairs, each the two's mean.
pub(super) fn grouped_cores(cores: &[f64], most: usize) -> Vec<f64> {
    let size = cores.len().div_ceil(most.max(1)).max(1);
    cores.chunks(size).map(|chunk| chunk.iter().sum::<f64>() / chunk.len() as f64).collect()
}

/// Speeds as fractions of the most of them, or of `LEAST_SPEED`, the slower drawn taller
/// as `scale` asks.
pub(super) fn scaled(pairs: &[(f64, f64)], scale: StatsScale) -> (Vec<f64>, Vec<f64>) {
    let most = pairs.iter().fold(LEAST_SPEED, |most, (a, b)| most.max(*a).max(*b));
    let shown = |speed: f64| match scale {
        StatsScale::Linear => speed / most,
        StatsScale::Square => (speed / most).sqrt(),
        StatsScale::Cube => (speed / most).cbrt(),
        StatsScale::Log => speed.ln_1p() / most.ln_1p(),
    };
    (pairs.iter().map(|(a, _)| shown(*a)).collect(), pairs.iter().map(|(_, b)| shown(*b)).collect())
}

