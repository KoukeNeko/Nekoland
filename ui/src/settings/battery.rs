//! The battery's history as Settings charts it, as the Mac's Battery settings do: over the
//! last 24 hours its level, the times on the adapter shaded, and how long the screen was on
//! each hour; over the last 10 or 30 days how much of it was used and how long the screen was
//! on each day. The compositor writes the history, a line every five minutes.

use std::{cell::Cell, rc::Rc};

use adw::prelude::*;
use gtk::{cairo, glib, pango};

/// What the compositor keeps under the state folder, and how often it adds a line.
const HISTORY_FILE: &str = "nekoland/battery-history";
const HISTORY_EVERY: i64 = 300;
const QUARTER: i64 = 900;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// The Mac's system colours: the level green, the screen's time blue.
const GREEN: (f64, f64, f64) = (0.20, 0.78, 0.35);
const BLUE: (f64, f64, f64) = (0.04, 0.52, 1.0);
const RED: (f64, f64, f64) = (1.0, 0.23, 0.19);
/// The level at which a bar is drawn red.
const LOW: f64 = 20.0;

/// The room the values' labels take right of the charts, and the charts' parts' heights.
const AXIS: f64 = 46.0;
const TITLE: f64 = 20.0;
const LEVEL_CHART: f64 = 120.0;
const SCREEN_CHART: f64 = 72.0;
const TIME_LABELS: f64 = 20.0;
const SECTION_GAP: f64 = 14.0;
const HEIGHT: f64 = TITLE + LEVEL_CHART + TIME_LABELS + SECTION_GAP + TITLE + SCREEN_CHART + TIME_LABELS;

/// One line of the history: when, the charge, whether on the adapter and the screen on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: i64,
    pub percent: u8,
    pub adapter: bool,
    pub screen: bool,
}

pub fn parse(text: &str) -> Vec<Sample> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let mut next = || fields.next()?.parse::<i64>().ok();
            Some(Sample {
                at: next()?,
                percent: u8::try_from(next()?).ok()?.min(100),
                adapter: next()? == 1,
                screen: next()? == 1,
            })
        })
        .collect()
}

fn read_history() -> Vec<Sample> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| glib::home_dir().join(".local/state"));
    parse(&std::fs::read_to_string(state.join(HISTORY_FILE)).unwrap_or_default())
}

/// The samples in each slot between consecutive `bounds`.
fn slots<'a>(samples: &'a [Sample], bounds: &[i64]) -> Vec<Vec<&'a Sample>> {
    bounds
        .windows(2)
        .map(|slot| samples.iter().filter(|sample| sample.at >= slot[0] && sample.at < slot[1]).collect())
        .collect()
}

/// Each slot's last level, and whether it was on the adapter at all in it.
pub fn levels(samples: &[Sample], bounds: &[i64]) -> Vec<(Option<f64>, bool)> {
    slots(samples, bounds)
        .into_iter()
        .map(|slot| (slot.last().map(|sample| f64::from(sample.percent)), slot.iter().any(|sample| sample.adapter)))
        .collect()
}

/// The minutes the screen was on in each slot, a line standing for the five minutes before it.
pub fn screen_minutes(samples: &[Sample], bounds: &[i64]) -> Vec<Option<f64>> {
    slots(samples, bounds)
        .into_iter()
        .map(|slot| {
            (!slot.is_empty()).then(|| slot.iter().filter(|sample| sample.screen).count() as f64 * (HISTORY_EVERY / 60) as f64)
        })
        .collect()
}

/// How much of the battery, in percent, was used in each slot: what it fell by off the adapter.
pub fn used(samples: &[Sample], bounds: &[i64]) -> Vec<Option<f64>> {
    bounds
        .windows(2)
        .map(|slot| {
            let mut any = false;
            let fell: u32 = samples
                .windows(2)
                .filter(|pair| pair[1].at >= slot[0] && pair[1].at < slot[1])
                .inspect(|_| any = true)
                .filter(|pair| !pair[1].adapter)
                .map(|pair| u32::from(pair[0].percent.saturating_sub(pair[1].percent)))
                .sum();
            any.then_some(f64::from(fell))
        })
        .collect()
}

/// The level the battery was last charged to and when it came off the adapter.
pub fn last_charged(samples: &[Sample]) -> Option<(u8, i64)> {
    samples.windows(2).rev().find(|pair| pair[0].adapter && !pair[1].adapter).map(|pair| (pair[0].percent, pair[0].at))
}

/// The local midnight starting the day `at` falls on.
fn midnight(at: i64) -> i64 {
    glib::DateTime::from_unix_local(at)
        .and_then(|time| glib::DateTime::from_local(time.year(), time.month(), time.day_of_month(), 0, 0, 0.0))
        .map_or_else(|_| at - at.rem_euclid(DAY), |time| time.to_unix())
}

fn local(at: i64, format: &str) -> String {
    glib::DateTime::from_unix_local(at).and_then(|time| time.format(format)).map(String::from).unwrap_or_default()
}

/// When the battery was last charged, as the Mac says it: "今天 09:41" or "12/7 22:10".
pub fn when_text(at: i64, now: i64) -> String {
    if midnight(at) == midnight(now) {
        format!("今天 {}", local(at, "%H:%M"))
    } else if midnight(at) == midnight(midnight(now) - 1) {
        format!("昨天 {}", local(at, "%H:%M"))
    } else {
        local(at, "%-m/%-d %H:%M")
    }
}

/// The bounds `count` slots of `step` seconds take back from `end`.
fn back_from(end: i64, step: i64, count: i64) -> Vec<i64> {
    (0..=count).map(|index| end - (count - index) * step).collect()
}

/// The bounds of the last `count` days, each from its local midnight, today's last.
fn last_days(now: i64, count: usize) -> Vec<i64> {
    // Each midnight is found from an hour past or before the one next to it, as a day the
    // clocks change on is not 24 hours long.
    let mut bounds = vec![midnight(midnight(now) + DAY + HOUR)];
    while bounds.len() <= count {
        let before = midnight(bounds[bounds.len() - 1] - HOUR);
        bounds.push(before);
    }
    bounds.reverse();
    bounds
}

/// A bar chart's look: its colour for a value, the most it goes to and its labels' unit.
struct Chart<'a> {
    values: &'a [Option<f64>],
    shaded: &'a [bool],
    most: f64,
    color: fn(f64) -> (f64, f64, f64),
    unit: fn(f64) -> String,
}

/// The parts drawn in the area's colour, `ink`, and text in the area's own font made small.
struct Pen<'a> {
    cr: &'a cairo::Context,
    area: &'a gtk::DrawingArea,
    ink: (f64, f64, f64),
}

impl Pen<'_> {
    fn text(&self, text: &str, x: f64, y: f64, align_right: bool, strong: bool) {
        let layout = self.area.create_pango_layout(Some(text));
        let mut font = self.area.pango_context().font_description().unwrap_or_default();
        font.set_size(if strong { 10 } else { 9 } * pango::SCALE);
        if strong {
            font.set_weight(pango::Weight::Semibold);
        }
        layout.set_font_description(Some(&font));
        let (width, _) = layout.pixel_size();
        let x = if align_right { x - f64::from(width) } else { x };
        let alpha = if strong { 0.85 } else { 0.55 };
        self.cr.set_source_rgba(self.ink.0, self.ink.1, self.ink.2, alpha);
        self.cr.move_to(x, y);
        pangocairo::functions::show_layout(self.cr, &layout);
    }

    fn line(&self, x: f64, y: f64, width: f64) {
        self.cr.set_source_rgba(self.ink.0, self.ink.1, self.ink.2, 0.12);
        self.cr.rectangle(x, y.floor(), width, 1.0);
        let _ = self.cr.fill();
    }

    /// The bars of `chart` in the box at `x`, `top`, `width` by `height`, with its lines and
    /// their values at its right; the slot under the pointer at `hover` lit, and its index.
    fn bars(&self, chart: &Chart, (x, top, width, height): (f64, f64, f64, f64), hover: Option<(f64, f64)>) -> Option<usize> {
        let count = chart.values.len().max(1) as f64;
        let slot = width / count;
        let gap = (slot * 0.25).clamp(1.0, 6.0);
        let hovered = hover
            .filter(|(px, py)| (x..x + width).contains(px) && (top..top + height).contains(py))
            .map(|(px, _)| ((px - x) / slot) as usize)
            .filter(|index| chart.values.get(*index).is_some_and(Option::is_some));
        if let Some(index) = hovered {
            self.cr.set_source_rgba(self.ink.0, self.ink.1, self.ink.2, 0.08);
            self.cr.rectangle(x + index as f64 * slot, top, slot, height);
            let _ = self.cr.fill();
        }
        for (index, shaded) in chart.shaded.iter().enumerate() {
            if *shaded {
                self.cr.set_source_rgba(GREEN.0, GREEN.1, GREEN.2, 0.14);
                self.cr.rectangle(x + index as f64 * slot, top, slot, height);
                let _ = self.cr.fill();
            }
        }
        for value in [chart.most, chart.most / 2.0, 0.0] {
            let y = top + height - value / chart.most * height;
            self.line(x, y, width);
            self.text(&(chart.unit)(value), x + width + AXIS, y - 7.0, true, false);
        }
        for (index, value) in chart.values.iter().enumerate() {
            let Some(value) = value.filter(|value| *value > 0.0) else {
                continue;
            };
            let tall = (value.min(chart.most) / chart.most * height).max(1.5);
            let (r, g, b) = (chart.color)(value);
            self.cr.set_source_rgb(r, g, b);
            let left = x + index as f64 * slot + gap / 2.0;
            let wide = slot - gap;
            let radius = (wide / 2.0).min(2.0).min(tall / 2.0);
            rounded_top(self.cr, left, top + height - tall, wide, tall, radius);
            let _ = self.cr.fill();
        }
        hovered
    }

    /// What the lit bar stands for, in a bubble at the top of its chart, over its slot at
    /// `center` but kept inside `width`.
    fn bubble(&self, text: &str, center: f64, top: f64, width: f64) {
        let layout = self.area.create_pango_layout(Some(text));
        let mut font = self.area.pango_context().font_description().unwrap_or_default();
        font.set_size(9 * pango::SCALE);
        layout.set_font_description(Some(&font));
        let (w, h) = layout.pixel_size();
        let (w, h) = (f64::from(w) + 16.0, f64::from(h) + 8.0);
        let left = (center - w / 2.0).clamp(0.0, (width - w).max(0.0));
        // A dark bubble on light ink, a light one on dark, as a tooltip is.
        let light_ink = self.ink.0 + self.ink.1 + self.ink.2 > 1.5;
        let back = if light_ink { (0.17, 0.17, 0.18) } else { (0.99, 0.99, 0.99) };
        self.cr.new_path();
        let r = 6.0;
        self.cr.arc(left + r, top + r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
        self.cr.arc(left + w - r, top + r, r, 1.5 * std::f64::consts::PI, 0.0);
        self.cr.arc(left + w - r, top + h - r, r, 0.0, 0.5 * std::f64::consts::PI);
        self.cr.arc(left + r, top + h - r, r, 0.5 * std::f64::consts::PI, std::f64::consts::PI);
        self.cr.close_path();
        self.cr.set_source_rgba(back.0, back.1, back.2, 0.96);
        let _ = self.cr.fill_preserve();
        self.cr.set_source_rgba(self.ink.0, self.ink.1, self.ink.2, 0.18);
        self.cr.set_line_width(1.0);
        let _ = self.cr.stroke();
        self.cr.set_source_rgb(self.ink.0, self.ink.1, self.ink.2);
        self.cr.move_to(left + 8.0, top + 4.0);
        pangocairo::functions::show_layout(self.cr, &layout);
    }
}

fn rounded_top(cr: &cairo::Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + radius, y + radius, radius, PI, PI + FRAC_PI_2);
    cr.arc(x + width - radius, y + radius, radius, -FRAC_PI_2, 0.0);
    cr.line_to(x + width, y + height);
    cr.line_to(x, y + height);
    cr.close_path();
}

/// When the slot from `bounds[index]` is, as the bubble over its bar says.
fn slot_text(bounds: &[i64], index: usize, days: bool) -> String {
    if days {
        local(bounds[index], "%-m/%-d")
    } else {
        format!("{}–{}", local(bounds[index], "%H:%M"), local(bounds[index + 1], "%H:%M"))
    }
}

/// Draws the history over the last day, or over the last `count` days when it is not 0, with
/// what the bar under the pointer at `hover` stands for.
fn draw(area: &gtk::DrawingArea, cr: &cairo::Context, width: f64, samples: &[Sample], (count, hover): (usize, Option<(f64, f64)>)) {
    let days = count > 0;
    let color = area.color();
    let pen = Pen { cr, area, ink: (color.red().into(), color.green().into(), color.blue().into()) };
    let now = glib::real_time() / 1_000_000;
    let chart_width = (width - AXIS).max(1.0);
    if samples.is_empty() {
        pen.text("尚無紀錄：電池的使用情形每 5 分鐘記下一次。", 0.0, HEIGHT / 2.0 - 8.0, false, false);
        return;
    }
    let level_color: fn(f64) -> (f64, f64, f64) = |value| if value <= LOW { RED } else { GREEN };
    let percent: fn(f64) -> String = |value| format!("{value:.0}%");
    let (level_bounds, screen_bounds) = if days {
        let bounds = last_days(now, count);
        (bounds.clone(), bounds)
    } else {
        // Up to the next quarter of an hour and the next hour, as the bars are.
        let end = now - now.rem_euclid(QUARTER) + QUARTER;
        let hour_end = now - now.rem_euclid(HOUR) + HOUR;
        (back_from(end, QUARTER, 96), back_from(hour_end, HOUR, 24))
    };

    // The level over the day, the times on the adapter shaded, or how much was used each day.
    let (values, shaded): (Vec<Option<f64>>, Vec<bool>) = if days {
        let used = used(samples, &level_bounds);
        (used.clone(), vec![false; used.len()])
    } else {
        levels(samples, &level_bounds).into_iter().unzip()
    };
    let chart = if days {
        let most = values.iter().flatten().fold(100.0_f64, |most, value| most.max(*value));
        Chart { values: &values, shaded: &[], most: (most / 50.0).ceil() * 50.0, color: |_| GREEN, unit: percent }
    } else {
        Chart { values: &values, shaded: &shaded, most: 100.0, color: level_color, unit: percent }
    };
    pen.text(if days { "電池用量" } else { "電池電量" }, 0.0, 0.0, false, true);
    let slot = chart_width / values.len().max(1) as f64;
    let mut bubble = pen.bars(&chart, (0.0, TITLE, chart_width, LEVEL_CHART), hover).map(|index| {
        let value = values[index].unwrap_or_default();
        let what = if days {
            format!("用量 {value:.0}%")
        } else if shaded[index] {
            format!("{value:.0}%・使用電源轉接器")
        } else {
            format!("{value:.0}%")
        };
        (format!("{}  {what}", slot_text(&level_bounds, index, days)), (index as f64 + 0.5) * slot, TITLE)
    });
    time_labels(&pen, &screen_bounds, days, (chart_width, TITLE + LEVEL_CHART + 3.0));

    // How long the screen was on.
    let top = TITLE + LEVEL_CHART + TIME_LABELS + SECTION_GAP;
    let minutes = screen_minutes(samples, &screen_bounds);
    let screen_on = if days {
        let most = minutes.iter().flatten().fold(60.0_f64, |most, value| most.max(*value));
        Chart { values: &minutes, shaded: &[], most: (most / 120.0).ceil() * 120.0, color: |_| BLUE, unit: |minutes| format!("{:.0} 小時", minutes / 60.0) }
    } else {
        Chart { values: &minutes, shaded: &[], most: 60.0, color: |_| BLUE, unit: |minutes| format!("{minutes:.0} 分") }
    };
    pen.text("螢幕開啟時間", 0.0, top, false, true);
    let slot = chart_width / minutes.len().max(1) as f64;
    if let Some(index) = pen.bars(&screen_on, (0.0, top + TITLE, chart_width, SCREEN_CHART), hover) {
        let value = minutes[index].unwrap_or_default();
        let what = if days { format!("螢幕開啟 {:.1} 小時", value / 60.0) } else { format!("螢幕開啟 {value:.0} 分鐘") };
        bubble = Some((format!("{}  {what}", slot_text(&screen_bounds, index, days)), (index as f64 + 0.5) * slot, top + TITLE));
    }
    time_labels(&pen, &screen_bounds, days, (chart_width, top + TITLE + SCREEN_CHART + 3.0));
    if let Some((text, center, top)) = bubble {
        pen.bubble(&text, center, top + 2.0, chart_width);
    }
}

/// Under a chart, the hours every six, or the days' dates under their bars: each day's over
/// ten days, every third over thirty, today's always.
fn time_labels(pen: &Pen, bounds: &[i64], days: bool, (width, y): (f64, f64)) {
    let count = bounds.len().saturating_sub(1);
    let slot = width / count.max(1) as f64;
    let every = count.div_ceil(10).max(1);
    for (index, at) in bounds.iter().enumerate().take(count) {
        if days {
            if !(count - 1 - index).is_multiple_of(every) {
                continue;
            }
            let label = local(*at, "%-m/%-d");
            let layout = pen.area.create_pango_layout(Some(&label));
            let center = index as f64 * slot + slot / 2.0 - f64::from(layout.pixel_size().0) * 0.45;
            pen.text(&label, center, y, false, false);
        } else if local(*at, "%H").parse::<u32>().is_ok_and(|hour| hour % 6 == 0) {
            pen.text(&local(*at, "%H:%M"), index as f64 * slot, y, false, false);
        }
    }
}

/// The group of the battery's history: its charts with a switch between the last day, the
/// last ten days and the last thirty, and when it was last charged.
pub fn usage_group() -> adw::PreferencesGroup {
    let samples = Rc::new(read_history());
    let group = adw::PreferencesGroup::builder().title("使用情形").build();
    let day = gtk::ToggleButton::builder().label("最近 24 小時").active(true).build();
    let switch = gtk::Box::builder().css_classes(["linked"]).valign(gtk::Align::Center).build();
    switch.append(&day);
    group.set_header_suffix(Some(&switch));

    let area = gtk::DrawingArea::builder().content_height(HEIGHT as i32).hexpand(true).build();
    // The days charted, 0 for the last 24 hours.
    let days = Rc::new(Cell::new(0));
    let hover: Rc<Cell<Option<(f64, f64)>>> = Rc::default();
    area.set_draw_func(glib::clone!(
        #[strong]
        samples,
        #[strong]
        days,
        #[strong]
        hover,
        move |area, cr, width, _| draw(area, cr, f64::from(width), &samples, (days.get(), hover.get()))
    ));
    // Pointing at a bar says what it stands for, as the Mac's charts do.
    let motion = gtk::EventControllerMotion::new();
    let pointed = hover.clone();
    let point = move |motion: &gtk::EventControllerMotion, x: f64, y: f64| {
        pointed.set(Some((x, y)));
        if let Some(area) = motion.widget() {
            area.queue_draw();
        }
    };
    // A pointer that comes in at a bar, without moving over it after, enters only.
    motion.connect_enter(point.clone());
    motion.connect_motion(point);
    motion.connect_leave(move |motion| {
        hover.set(None);
        if let Some(area) = motion.widget() {
            area.queue_draw();
        }
    });
    area.add_controller(motion);
    for count in [10, 30] {
        let button = gtk::ToggleButton::builder().label(format!("最近 {count} 天")).group(&day).build();
        button.connect_toggled(glib::clone!(
            #[weak]
            area,
            #[strong]
            days,
            move |button| {
                if button.is_active() {
                    days.set(count);
                } else if days.get() == count {
                    days.set(0);
                }
                area.queue_draw();
            }
        ));
        switch.append(&button);
    }
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["card"])
        .build();
    let inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_top(14)
        .margin_bottom(12)
        .margin_start(16)
        .margin_end(12)
        .build();
    inner.append(&area);
    card.append(&inner);
    group.add(&card);

    let now = glib::real_time() / 1_000_000;
    if let Some((percent, at)) = last_charged(&samples) {
        let note = gtk::Label::builder()
            .label(format!("上次充電至 {percent}%：{}", when_text(at, now)))
            .xalign(0.0)
            .margin_top(8)
            .css_classes(["dim-label", "caption"])
            .build();
        group.add(&note);
    }
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: i64, percent: u8, adapter: bool, screen: bool) -> Sample {
        Sample { at, percent, adapter, screen }
    }

    #[test]
    fn the_history_is_read_line_by_line() {
        let text = "100 80 0 1\nbroken\n400 79 1 0\n700 101 0 1\n";
        assert_eq!(parse(text), vec![sample(100, 80, false, true), sample(400, 79, true, false), sample(700, 100, false, true)]);
    }

    #[test]
    fn each_slot_has_its_level_its_screen_time_and_what_was_used() {
        let samples = [
            sample(0, 90, false, true),
            sample(300, 85, false, true),
            sample(600, 80, false, false),
            sample(900, 82, true, true),
            sample(1200, 90, true, true),
        ];
        let bounds = [0, 900, 1800, 2700];
        assert_eq!(levels(&samples, &bounds), vec![(Some(80.0), false), (Some(90.0), true), (None, false)]);
        assert_eq!(screen_minutes(&samples, &bounds), vec![Some(10.0), Some(10.0), None]);
        // 90 to 80 off the adapter; charging is not use.
        assert_eq!(used(&samples, &bounds), vec![Some(10.0), Some(0.0), None]);
    }

    #[test]
    fn last_charged_is_where_the_adapter_was_pulled() {
        let samples = [sample(0, 50, true, true), sample(300, 96, true, true), sample(600, 95, false, true), sample(900, 90, false, true)];
        assert_eq!(last_charged(&samples), Some((96, 300)));
        assert_eq!(last_charged(&samples[..2]), None);
    }

    #[test]
    fn the_days_end_with_today() {
        let now = glib::real_time() / 1_000_000;
        for count in [10, 30] {
            let bounds = last_days(now, count);
            assert_eq!(bounds.len(), count + 1);
            assert!(bounds.windows(2).all(|day| (day[1] - day[0] - DAY).abs() <= HOUR));
            assert!(bounds[count - 1] <= now && now < bounds[count]);
        }
    }
}
