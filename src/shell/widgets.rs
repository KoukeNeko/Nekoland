//! The widgets Super+W brings up at the left, under the bar, as Windows' board: the day,
//! what is on today, what plays and the battery; what plays and the battery only when
//! there are any.

use std::{sync::mpsc::Receiver, time::Instant};

use calendar_data::{date::WEEKDAY_NAMES, event::on_day, Date};
use smithay::{
    backend::renderer::element::Id,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    clockmenu::{when_text, CALENDAR_COMMAND},
    config,
    control::{draw_panel, ease_out, show_line, OPEN_TIME},
    glass::Tier,
    menubar::{colors, font, show_text, text_size, Overlay, MENU_BAR_HEIGHT},
    system::{self, Battery, Player},
    text::{self, Picture},
    Nekoland,
};

const WIDTH: i32 = 320;
const PADDING: i32 = 16;
const INSET: i32 = 8;
const ROW: i32 = 24;
/// Between one widget and the next.
const GAP: i32 = 16;
const EVENTS_SHOWN: usize = 5;

pub struct Widgets {
    /// What plays, read off the compositor's thread once it opens.
    player: Option<Player>,
    found: Option<Receiver<Option<Player>>>,
    id: Id,
    picture: Option<Picture>,
    drawn: Option<(Date, bool, Option<Player>, u64, Option<Battery>)>,
    rect: Rectangle<i32, Logical>,
    /// Where the agenda is in the panel, for a click there to open the calendar.
    agenda: Option<Rectangle<i32, Logical>>,
    opened: Instant,
}

impl Nekoland {
    pub fn toggle_widgets(&mut self) {
        if self.widgets.take().is_some() {
            return;
        }
        let (send, found) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("nekoland-widgets".into())
            .spawn(move || drop(send.send(system::read_player())));
        if let Err(err) = &spawned {
            tracing::warn!("widgets: {err}");
        }
        self.widgets = Some(Widgets {
            player: None,
            found: spawned.is_ok().then_some(found),
            id: Id::new(),
            picture: None,
            drawn: None,
            rect: Rectangle::default(),
            agenda: None,
            opened: Instant::now(),
        });
    }

    /// Esc closes the widgets. Returns whether it did.
    pub fn widgets_key(&mut self, sym: smithay::input::keyboard::Keysym) -> bool {
        if self.widgets.is_some() && sym == smithay::input::keyboard::Keysym::Escape {
            self.widgets = None;
            return true;
        }
        false
    }

    /// A click on the agenda opens the calendar; anywhere outside closes the widgets.
    /// Returns whether the click was theirs.
    pub fn widgets_press(&mut self, pos: Point<f64, Logical>) -> bool {
        let Some(widgets) = self.widgets.as_ref() else {
            return false;
        };
        let at = pos.to_i32_round();
        if !widgets.rect.contains(at) {
            self.widgets = None;
            return false;
        }
        if widgets
            .agenda
            .is_some_and(|agenda| agenda.contains(at - widgets.rect.loc))
        {
            config::spawn(&format!("{CALENDAR_COMMAND} --date {}", Date::today().key()));
            self.widgets = None;
        }
        true
    }

    pub fn refresh_widgets(&mut self) {
        let dark = self.menu_bar.dark;
        let Some(output) = self.bar_area() else {
            return;
        };
        let Some(widgets) = self.widgets.as_mut() else {
            return;
        };
        if let Some(player) = widgets.found.as_ref().and_then(|found| found.try_recv().ok()) {
            widgets.player = player;
            widgets.found = None;
        }
        let today = Date::today();
        let drawn = (
            today,
            dark,
            widgets.player.clone(),
            self.menu_bar.agenda.revision,
            self.menu_bar.battery,
        );
        if widgets.drawn.as_ref() == Some(&drawn) && widgets.picture.is_some() {
            return;
        }
        let agenda = &self.menu_bar.agenda;
        let events: Vec<(String, String)> = on_day(agenda.events(), today)
            .into_iter()
            .filter(|occurrence| agenda.shown(occurrence.event.calendar))
            .take(EVENTS_SHOWN)
            .map(|occurrence| (when_text(occurrence.event), occurrence.event.title.clone()))
            .collect();
        let battery = self.menu_bar.battery;

        // Each widget's rows: a heading, then what it says, measured before it is drawn.
        let mut height = PADDING + 36;
        // The agenda stays when the day is free, as the way into the calendar.
        let agenda_top = height + GAP;
        let agenda_rows = 1 + events.len().max(1) as i32;
        height = agenda_top + ROW * agenda_rows;
        let player_top = height + GAP;
        if widgets.player.is_some() {
            height = player_top + ROW * 3;
        }
        let battery_top = height + GAP;
        if battery.is_some() {
            height = battery_top + ROW * 2;
        }
        height += PADDING;

        let Some((surface, cr)) = draw_panel(WIDTH, height, dark, crate::radius::WINDOW) else {
            return;
        };
        draw_board(
            &cr,
            dark,
            today,
            &events,
            widgets.player.as_ref(),
            battery,
            (agenda_top, player_top, battery_top),
        );
        drop(cr);
        widgets.picture = text::picture(surface);
        widgets.drawn = Some(drawn);
        widgets.agenda = Some(Rectangle::new(
            (0, agenda_top).into(),
            (WIDTH, ROW * agenda_rows).into(),
        ));
        widgets.rect = Rectangle::new(
            output.loc + Point::from((INSET, MENU_BAR_HEIGHT + INSET)),
            (WIDTH, height).into(),
        );
    }

    pub fn widgets_overlay(&self) -> Option<Overlay<'_>> {
        let widgets = self.widgets.as_ref()?;
        let picture = widgets.picture.as_ref()?;
        Some(Overlay {
            id: &widgets.id,
            rect: Rectangle::new(widgets.rect.loc, picture.size),
            glass: Some((Tier::Menu, crate::radius::WINDOW)),
            alpha: 1.0,
            fade: ease_out(widgets.opened.elapsed().as_secs_f64() / OPEN_TIME) as f32,
            picture,
        })
    }
}

/// Draws the day, what is on today, what plays and the battery, each widget from the top
/// measured for it; what plays and the battery only when there are any.
fn draw_board(
    cr: &cairo::Context,
    dark: bool,
    today: Date,
    events: &[(String, String)],
    player: Option<&Player>,
    battery: Option<Battery>,
    (agenda_top, player_top, battery_top): (i32, i32, i32),
) {
    let colors = colors(dark);
    let ink = colors.ink;
    let title = font("600", 10.0);
    let body = font("400", 10.5);
    let big = font("600", 20.0);
    let room = WIDTH - 2 * PADDING;
    let x = f64::from(PADDING);
    let center = |top: i32, row: i32| f64::from(top + ROW * row + ROW / 2);
    let heading = |top: i32, label: &str| show_text(cr, label, &title, x, center(top, 0), colors.ink_3);
    let day = format!(
        "{}月{}日 週{}",
        today.month,
        today.day,
        WEEKDAY_NAMES[today.weekday()]
    );
    show_text(cr, &day, &big, x, f64::from(PADDING + 18), ink);

    heading(agenda_top, "今天");
    if events.is_empty() {
        show_text(cr, "沒有行程", &body, x, center(agenda_top, 1), ink);
    }
    for (row, (when, what)) in events.iter().enumerate() {
        let y = center(agenda_top, row as i32 + 1);
        let (when_width, _) = text_size(when, &body);
        show_text(cr, when, &body, x, y, ink);
        let at = when_width + 12;
        show_line(cr, what, &font("500", 10.5), (x + f64::from(at), y, f64::from(room - at)), ink);
    }
    if let Some(player) = player {
        heading(
            player_top,
            if player.playing {
                "正在播放"
            } else {
                "已暫停"
            },
        );
        show_line(cr, &player.title, &font("500", 10.5), (x, center(player_top, 1), f64::from(room)), ink);
        let by = if player.artist.is_empty() {
            &player.app
        } else {
            &player.artist
        };
        show_line(cr, by, &body, (x, center(player_top, 2), f64::from(room)), colors.ink_3);
    }
    if let Some(battery) = battery {
        heading(battery_top, "電池");
        let state = if battery.charging { "，充電中" } else { "" };
        show_text(
            cr,
            &format!("{}%{state}", battery.percent),
            &body,
            x,
            center(battery_top, 1),
            ink,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_board_renders_light_empty_and_dark_populated_widgets() {
        let today = Date::new(2026, 4, 15).expect("valid date");

        let empty_surface = text::canvas(WIDTH, 200).expect("empty canvas");
        {
            let cr = cairo::Context::new(&empty_surface).expect("empty cairo context");
            draw_board(&cr, false, today, &[], None, None, (56, 120, 120));
        }
        assert!(text::picture(empty_surface).is_some());

        let populated_surface = text::canvas(WIDTH, 320).expect("populated canvas");
        {
            let cr = cairo::Context::new(&populated_surface).expect("populated cairo context");
            let events = vec![("09:30".into(), "Standup".into())];
            let player = Player {
                bus: "org.mpris.MediaPlayer2.test".into(),
                app: "Music".into(),
                title: "Song Title".into(),
                artist: String::new(),
                art: None,
                playing: true,
                album: String::new(),
                length: None,
                trackid: None,
            };
            let battery = Battery {
                percent: 82,
                charging: true,
                plugged_full: false,
                adapter: true,
                minutes: Some(35),
            };
            draw_board(&cr, true, today, &events, Some(&player), Some(battery), (56, 120, 210));
        }
        let picture = text::picture(populated_surface).expect("populated widgets picture");
        assert_eq!(picture.size.w, WIDTH);
    }
}
