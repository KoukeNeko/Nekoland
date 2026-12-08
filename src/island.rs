//! The menu bar's island, as the Mac's holds what goes on: a black capsule beside the clock
//! while a program uses the camera, the microphone, the screen or the keyboard and mouse,
//! with each one's icon in its colour. Pressed, it opens the list of those programs under it,
//! as macOS 27 lists what an indicator is for: each with its icon, its name and what it uses.
//! A click on a row goes to its window. The round button at its end opens the privacy
//! settings, or for the screen, stops sharing it.

use cairo::{Context, ImageSurface};
use smithay::{
    backend::renderer::element::Id,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    config,
    control::{draw_icon, draw_panel, draw_well, rect, rule, show_line, to_f64, PADDING},
    glass::Tier,
    menubar::{colors, font, Command as MenuCommand, MenuBar, Overlay, Popup, GAP_BELOW_BAR, MENU_BAR_HEIGHT, MENU_RADIUS},
    privacy::{self, InUse, User},
    text::{self, Picture},
    Nekoland,
};

const WIDTH: i32 = 340;
const ROW: i32 = 56;
const APP_ICON: i32 = 36;
const BUTTON: i32 = 30;
/// The theme's symbolic icons, as the control center draws them.
const SYMBOL: f64 = 16.0;
/// The capsule: as tall as a lit title, its icons, the room between and around them, and
/// the room between it and the clock.
const PILL_HEIGHT: f64 = 22.0;
const PILL_ICON: i32 = 14;
const PILL_GAP: i32 = 6;
const PILL_PAD: i32 = 9;
const PILL_MARGIN: i32 = 4;
const PILL_ALPHA: f64 = 0.92;
/// How long the capsule takes to grow into the list, in seconds, as a spring that goes a
/// little past and settles back, as the island does.
const GROW_TIME: f64 = 0.38;
/// The share of the growing after which the rows come in.
const ROWS_FROM: f64 = 0.45;

/// What each use is called and drawn as, in the order the capsule shows them.
fn kinds(uses: InUse) -> impl Iterator<Item = (&'static str, &'static str, (f64, f64, f64))> {
    [
        (uses.camera, "相機", "camera-web-symbolic", privacy::CAMERA),
        (uses.microphone, "麥克風", "audio-input-microphone-symbolic", privacy::MICROPHONE),
        (uses.screen, "螢幕", "video-display-symbolic", privacy::SCREEN),
        (uses.input, "鍵盤與滑鼠", "input-keyboard-symbolic", privacy::INPUT),
    ]
    .into_iter()
    .filter(|(on, ..)| *on)
    .map(|(_, name, icon, color)| (name, icon, color))
}

/// What a row says its program does.
fn doing(uses: InUse) -> String {
    let names: Vec<&str> = kinds(uses).map(|(name, ..)| name).collect();
    match names.split_last() {
        Some((&"螢幕", [])) => "正在分享螢幕".into(),
        Some((last, [])) => format!("正在使用{last}"),
        Some((last, rest)) => format!("正在使用{}和{last}", rest.join("、")),
        None => String::new(),
    }
}

/// The capsule's place in the bar, leftwards from `right`, for what is in use.
pub(crate) fn pill(right: i32, uses: InUse) -> Rectangle<i32, Logical> {
    let count = kinds(uses).count() as i32;
    let width = PILL_PAD * 2 + count * PILL_ICON + (count - 1).max(0) * PILL_GAP;
    rect(right - PILL_MARGIN - width, 0, width + PILL_MARGIN, MENU_BAR_HEIGHT)
}

/// The capsule: black as the island is on any bar, lighter while its list is open.
pub(crate) fn draw_pill(cr: &Context, area: Rectangle<i32, Logical>, uses: InUse, open: bool) {
    let center = f64::from(MENU_BAR_HEIGHT) / 2.0;
    let (x, width) = (f64::from(area.loc.x), f64::from(area.size.w - PILL_MARGIN));
    text::rounded_rectangle(cr, x, center - PILL_HEIGHT / 2.0, width, PILL_HEIGHT, PILL_HEIGHT / 2.0);
    let shade = if open { 0.26 } else { 0.0 };
    cr.set_source_rgba(shade, shade, shade, PILL_ALPHA);
    let _ = cr.fill();
    let mut at = x + f64::from(PILL_PAD);
    for (_, icon, color) in kinds(uses) {
        if let Some(icon) = text::named_icon(icon, "", PILL_ICON, color) {
            let _ = cr.set_source_surface(&icon, at, center - f64::from(PILL_ICON) / 2.0);
            let _ = cr.paint();
        }
        at += f64::from(PILL_ICON + PILL_GAP);
    }
}

impl MenuBar {
    /// What the capsule shows: what the watcher found, and the microphone while the sound
    /// server has something record, which it may do with no device file of its own.
    pub(crate) fn island_uses(&self) -> InUse {
        let recording = self.mixer.as_ref().is_some_and(|mixer| !mixer.recorders.is_empty());
        self.in_use.or(InUse { microphone: recording, ..InUse::default() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Row(usize),
    Button(usize),
}

#[derive(Clone, PartialEq)]
struct Shown {
    dark: bool,
    rows: Vec<User>,
    hovered: Option<Part>,
    /// How far it has grown out of the capsule, in thousandths.
    grown: i32,
}

/// Eased out past the end and back, as a spring that barely swings.
fn spring(t: f64) -> f64 {
    let (t, c1) = (t.clamp(0.0, 1.0) - 1.0, 1.4);
    1.0 + (c1 + 1.0) * t.powi(3) + c1 * t.powi(2)
}

fn mix(from: i32, to: i32, grown: f64) -> i32 {
    (f64::from(from) + f64::from(to - from) * grown).round() as i32
}

pub struct Panel {
    /// Its left edge, from the output's.
    x: i32,
    /// The capsule it grows out of, from the output's corner, and when it began to.
    from: Rectangle<i32, Logical>,
    opened: std::time::Instant,
    /// How far it had grown when its picture was drawn.
    drawn: f64,
    rows: Vec<User>,
    pressed: Option<Part>,
    hovered: Option<Part>,
    shown: Option<Shown>,
    picture: Option<Picture>,
    id: Id,
}

/// The panel's height for `rows`, and its parts, the buttons before the rows they are on.
fn layout(rows: usize) -> (i32, Vec<(Part, Rectangle<i32, Logical>)>) {
    let mut parts = Vec::new();
    for index in 0..rows {
        let top = PADDING + ROW * index as i32;
        parts.push((Part::Button(index), button(top)));
        parts.push((Part::Row(index), rect(PADDING, top, WIDTH - PADDING * 2, ROW)));
    }
    (PADDING * 2 + ROW * rows as i32, parts)
}

fn button(top: i32) -> Rectangle<i32, Logical> {
    rect(WIDTH - PADDING - 10 - BUTTON, top + (ROW - BUTTON) / 2, BUTTON, BUTTON)
}

fn part_at(rows: usize, at: Point<i32, Logical>) -> Option<Part> {
    layout(rows).1.into_iter().find(|(_, area)| area.contains(at)).map(|(part, _)| part)
}

impl Panel {
    /// How far it has grown, past 1 as it swings; 1 without animations.
    fn grown(&self, animations: bool) -> f64 {
        if animations { spring(self.opened.elapsed().as_secs_f64() / GROW_TIME) } else { 1.0 }
    }

    /// Where it is, from the output's corner, `grown` of the way from the capsule.
    fn place(&self, grown: f64) -> Rectangle<i32, Logical> {
        let (height, _) = layout(self.rows.len());
        let to = rect(self.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR, WIDTH, height);
        rect(
            mix(self.from.loc.x, to.loc.x, grown),
            mix(self.from.loc.y, to.loc.y, grown),
            mix(self.from.size.w, to.size.w, grown).max(1),
            mix(self.from.size.h, to.size.h, grown).max(1),
        )
    }

    fn draw(&mut self, shown: &Shown, faces: &[(String, Option<ImageSurface>)]) {
        let colors = colors(shown.dark);
        let grown = f64::from(shown.grown) / 1000.0;
        let size = self.place(grown).size;
        self.drawn = grown;
        let Some((surface, cr)) = draw_panel(size.w, size.h, shown.dark, &colors) else {
            return;
        };
        // What it grows out of: the capsule's black, which gives way to the glass, and the
        // rows, cut to it, which come in once it has room for them.
        let (w, h) = (f64::from(size.w), f64::from(size.h));
        let radius = f64::from(MENU_RADIUS).min(h / 2.0);
        text::rounded_rectangle(&cr, 0.0, 0.0, w, h, radius);
        cr.clip_preserve();
        cr.set_source_rgba(0.0, 0.0, 0.0, PILL_ALPHA * (1.0 - grown).clamp(0.0, 1.0));
        let _ = cr.fill();
        cr.push_group();
        let (name_font, small) = (font("Medium", 10.5), font("", 9.0));
        for (index, (user, (name, icon))) in shown.rows.iter().zip(faces).enumerate() {
            let top = PADDING + ROW * index as i32;
            if index > 0 {
                rule(&cr, &colors, f64::from(PADDING + 8), f64::from(top), f64::from(WIDTH - PADDING * 2 - 16));
            }
            if shown.hovered == Some(Part::Row(index)) {
                draw_well(&cr, &colors, rect(PADDING, top, WIDTH - PADDING * 2, ROW), 8.0);
            }
            let center = f64::from(top + ROW / 2);
            let (icon_x, size) = (f64::from(PADDING + 10), f64::from(APP_ICON));
            match icon {
                Some(icon) => {
                    cr.save().ok();
                    cr.translate(icon_x, center - size / 2.0);
                    crate::stacks::paint_fitted(&cr, icon, size, 1.0);
                    cr.restore().ok();
                }
                // A program with no desktop entry: what it uses, in a well of an icon's size.
                None => {
                    draw_well(&cr, &colors, rect(icon_x as i32, (center - size / 2.0) as i32, APP_ICON, APP_ICON), 9.0);
                    if let Some((_, symbol, color)) = kinds(user.uses).next() {
                        draw_icon(&cr, symbol, icon_x + (size - SYMBOL) / 2.0, center, color);
                    }
                }
            }
            let (bx, by, side, _) = to_f64(button(top));
            let text_x = icon_x + size + 12.0;
            let width = bx - 8.0 - text_x;
            show_line(&cr, name, &name_font, (text_x, center - 9.0, width), colors.ink);
            show_line(&cr, &format!("{} ›", doing(user.uses)), &small, (text_x, center + 9.0, width), colors.ink_3);
            let alpha = if shown.hovered == Some(Part::Button(index)) { 0.2 } else { 0.1 };
            cr.arc(bx + side / 2.0, by + side / 2.0, side / 2.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, alpha);
            let _ = cr.fill();
            let symbol = if user.uses.screen { "media-playback-stop-symbolic" } else { "emblem-system-symbolic" };
            draw_icon(&cr, symbol, bx + (side - SYMBOL) / 2.0, by + side / 2.0, colors.ink);
        }
        let _ = cr.pop_group_to_source();
        let _ = cr.paint_with_alpha(((grown - ROWS_FROM) / (1.0 - ROWS_FROM)).clamp(0.0, 1.0));
        drop(cr);
        self.picture = text::picture(surface);
    }
}

impl Nekoland {
    /// The programs that use what the capsule shows, one row each: those recording through
    /// the sound server, those the watcher found, the client capturing the screen; and for
    /// a use none of them accounts for, a program not known.
    fn island_rows(&self) -> Vec<User> {
        let mut rows: Vec<User> = Vec::new();
        let mut add = |user: User| {
            match rows.iter_mut().find(|row| (user.pid.is_some() && row.pid == user.pid) || row.name == user.name) {
                Some(row) => row.uses = row.uses.or(user.uses),
                None => rows.push(user),
            }
        };
        let microphone = InUse { microphone: true, ..InUse::default() };
        for recorder in self.menu_bar.mixer.iter().flat_map(|mixer| &mixer.recorders) {
            add(User { pid: recorder.pid, name: recorder.name.clone(), ids: recorder.ids.clone(), uses: microphone });
        }
        self.menu_bar.users.iter().cloned().for_each(&mut add);
        // A portal captures for another program, which PipeWire tells of.
        if let Some((pid, name)) = self.menu_bar.screen_client.as_ref().filter(|_| self.menu_bar.in_use.screen) {
            if !name.starts_with("xdg-desktop-por") {
                let uses = InUse { screen: true, ..InUse::default() };
                add(User { pid: Some(*pid), name: name.clone(), ids: vec![name.clone()], uses });
            }
        }
        let covered = rows.iter().fold(InUse::default(), |all, row| all.or(row.uses));
        let unknown = self.menu_bar.island_uses();
        let unknown = InUse {
            microphone: unknown.microphone && !covered.microphone,
            camera: unknown.camera && !covered.camera,
            screen: unknown.screen && !covered.screen,
            input: unknown.input && !covered.input,
        };
        if unknown.any() {
            rows.push(User { pid: None, name: "不明的程式".into(), ids: Vec::new(), uses: unknown });
        }
        rows
    }

    /// Opens the list under the capsule, or closes it.
    pub(crate) fn toggle_island(&mut self) {
        if self.menu_bar.island().is_some() {
            self.close_menu();
            return;
        }
        let Some(anchor) = self.island_anchor() else {
            return;
        };
        let width = self.bar_size().w;
        let middle = anchor.loc.x + (anchor.size.w - PILL_MARGIN) / 2;
        let top = ((f64::from(MENU_BAR_HEIGHT) - PILL_HEIGHT) / 2.0) as i32;
        self.menu_bar.show(Popup::Island(Panel {
            x: (middle - WIDTH / 2).min(width - WIDTH - 6).max(6),
            from: rect(anchor.loc.x, top, anchor.size.w - PILL_MARGIN, PILL_HEIGHT as i32),
            opened: std::time::Instant::now(),
            drawn: 1.0,
            rows: Vec::new(),
            pressed: None,
            hovered: None,
            shown: None,
            picture: None,
            id: Id::new(),
        }));
    }

    /// Draws the list again when what it shows changed; it closes once nothing is in use.
    pub(crate) fn refresh_island(&mut self) {
        if self.menu_bar.island().is_none() {
            return;
        }
        let rows = self.island_rows();
        if rows.is_empty() {
            self.close_menu();
            return;
        }
        let dark = self.menu_bar.dark;
        let animations = self.config.animations;
        let Some(panel) = self.menu_bar.island_mut() else {
            return;
        };
        panel.rows = rows.clone();
        let grown = (panel.grown(animations) * 1000.0).round() as i32;
        let shown = Shown { dark, rows, hovered: panel.hovered, grown };
        if panel.shown.as_ref() == Some(&shown) && panel.picture.is_some() {
            return;
        }
        let waits = text::icon_waits();
        let faces: Vec<_> =
            shown.rows.iter().map(|user| self.app_face((user.pid, &user.ids, &user.name), APP_ICON, dark)).collect();
        if let Some(panel) = self.menu_bar.island_mut() {
            panel.draw(&shown, &faces);
            panel.shown = (text::icon_waits() == waits).then_some(shown);
        }
    }

    pub(crate) fn island_overlay(&self) -> Option<Overlay<'_>> {
        let output = self.bar_area()?;
        let panel = self.menu_bar.island()?;
        let picture = panel.picture.as_ref()?;
        // It grows out of the capsule rather than fading in.
        Some(Overlay {
            id: &panel.id,
            rect: Rectangle::new(output.loc + panel.place(panel.drawn).loc, picture.size),
            glass: Some((Tier::Menu, MENU_RADIUS.min(picture.size.h / 2))),
            alpha: 1.0,
            fade: 1.0,
            picture,
        })
    }

    /// Where a point of the output is on the list, as it is once grown, if it is on it.
    fn island_at(&self, local: Point<i32, Logical>) -> Option<(Point<i32, Logical>, usize)> {
        let panel = self.menu_bar.island()?;
        let place = panel.place(1.0);
        let at = local - place.loc;
        Rectangle::from_size(place.size).contains(at).then_some((at, panel.rows.len()))
    }

    /// A press on the output, at `local`. Returns whether it was on the list.
    pub(crate) fn island_press(&mut self, local: Point<i32, Logical>) -> bool {
        let Some((at, rows)) = self.island_at(local) else {
            return false;
        };
        if let Some(panel) = self.menu_bar.island_mut() {
            panel.pressed = part_at(rows, at);
        }
        true
    }

    pub(crate) fn island_motion(&mut self, local: Point<i32, Logical>) {
        let hovered = self.island_at(local).and_then(|(at, rows)| part_at(rows, at));
        if let Some(panel) = self.menu_bar.island_mut() {
            panel.hovered = hovered;
        }
    }

    pub(crate) fn island_release(&mut self, local: Point<i32, Logical>) {
        let under = self.island_at(local).and_then(|(at, rows)| part_at(rows, at));
        let Some(panel) = self.menu_bar.island_mut() else {
            return;
        };
        let Some(part) = panel.pressed.take().filter(|&part| Some(part) == under) else {
            return;
        };
        let (Part::Row(index) | Part::Button(index)) = part;
        let Some(user) = panel.rows.get(index).cloned() else {
            return;
        };
        self.close_menu();
        match part {
            Part::Button(_) if user.uses.screen => config::spawn("nekoland-screenshare stop"),
            Part::Button(_) => self.run_menu_command(MenuCommand::SettingsPage("隱私")),
            Part::Row(_) => {
                let window = self.all_windows().find(|window| user.pid.is_some() && self.window_pid(window) == user.pid);
                if let Some(window) = window.map(|window| window.clone()) {
                    self.focus_window(&window);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_says_what_its_program_uses() {
        let uses = |microphone, camera, screen, input| InUse { microphone, camera, screen, input };
        assert_eq!(doing(uses(true, false, false, false)), "正在使用麥克風");
        assert_eq!(doing(uses(true, true, false, false)), "正在使用相機和麥克風");
        assert_eq!(doing(uses(true, true, false, true)), "正在使用相機、麥克風和鍵盤與滑鼠");
        assert_eq!(doing(uses(false, false, true, false)), "正在分享螢幕");
        assert_eq!(doing(InUse::default()), "");
    }

    #[test]
    fn the_capsule_fits_its_icons_and_the_list_its_rows() {
        let one = pill(1000, InUse { camera: true, ..InUse::default() });
        let two = pill(1000, InUse { camera: true, microphone: true, ..InUse::default() });
        assert_eq!(one.loc.x + one.size.w, 1000);
        assert_eq!(two.size.w - one.size.w, PILL_ICON + PILL_GAP);
        let (height, parts) = layout(2);
        assert_eq!(height, PADDING * 2 + ROW * 2);
        // The button is found before the row it is on.
        let middle = button(PADDING + ROW).loc + Point::from((BUTTON / 2, BUTTON / 2));
        assert_eq!(part_at(2, middle), Some(Part::Button(1)));
        assert_eq!(part_at(2, Point::from((PADDING + 4, PADDING + 4))), Some(Part::Row(0)));
        assert_eq!(parts.len(), 4);
    }

    #[test]
    fn the_list_grows_out_of_the_capsule_and_swings_a_little_past() {
        assert_eq!(spring(0.0), 0.0);
        assert!((spring(1.0) - 1.0).abs() < 1e-9);
        let most = (1..100).map(|step| spring(f64::from(step) / 100.0)).fold(0.0, f64::max);
        assert!(most > 1.0 && most < 1.15, "{most}");
        let panel = Panel {
            x: 700,
            from: rect(900, 4, 60, 22),
            opened: std::time::Instant::now(),
            drawn: 0.0,
            rows: vec![User { pid: None, name: "a".into(), ids: Vec::new(), uses: InUse::default() }],
            pressed: None,
            hovered: None,
            shown: None,
            picture: None,
            id: Id::new(),
        };
        assert_eq!(panel.place(0.0), rect(900, 4, 60, 22));
        assert_eq!(panel.place(1.0), rect(700, MENU_BAR_HEIGHT + GAP_BELOW_BAR, WIDTH, PADDING * 2 + ROW));
        assert!(!panel.grown(false).is_nan() && panel.grown(false) == 1.0);
    }
}
