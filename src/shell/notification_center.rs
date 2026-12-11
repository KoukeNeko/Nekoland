//! The Notification Center, as the Mac's: the notifications kept after their banners, each on
//! glass of its own as its banner was, in a column where the banners stand, opened and closed
//! by a click on the bell. Each program's are stacked under its newest, saying how many, and
//! spread out by a click on the stack; a click on one does what its banner would. The × on
//! a notification or a stack under the pointer, 清除 over a program's spread out and
//! 清除全部 at the top clear them.

use std::{f64::consts::TAU, time::Instant};

use cairo::Context;
use smithay::{
    backend::renderer::element::Id,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    control::{draw_well, rect, show_line},
    glass::Tier,
    menubar::{colors, font, show_text, text_size, Colors, Overlay, Popup, MENU_BAR_HEIGHT},
    motion::Follow,
    notices::{self, card_height, draw_card, draw_ground, relative_time, shown_top, Face, Kept, DISMISSED},
    text::{self, Picture},
    Nekoland,
};

/// The column is as wide as a banner, and stands where the banners do.
const WIDTH: i32 = notices::WIDTH;
/// Between the notifications of a program spread out, as between banners.
const CARD_GAP: i32 = notices::GAP;
/// Between one program's notifications and the next program's.
const GAP: i32 = 16;
/// What the column says when empty stands on glass this tall.
const EMPTY_HEIGHT: i32 = 64;
/// How much of each notification stacked under a program's newest shows below it, how much
/// narrower than the one over it it is on either side, and how many of them show.
const STACK_PEEK: i32 = 7;
const STACK_INSET: i32 = 10;
const STACK_SHOWN: usize = 2;
/// How much there to see each of those is, fading down the stack.
const UNDER_ALPHA: [f32; STACK_SHOWN] = [0.78, 0.45];
/// How much of the glass's blur what is behind the column shows through while it is open,
/// as the Mac blurs what is behind its own, and how far out from the column that fades away.
const BACKDROP_BLUR: f32 = 0.85;
const BACKDROP_FEATHER: i32 = 64;
/// The × on a notification or a stack under the pointer, in the time's place: its radius,
/// how far its centre is in from the card's top right corner, and how far the arms of its
/// cross reach from that centre.
const CLEAR_RADIUS: i32 = 11;
const CLEAR_INSET: i32 = 20;
const CROSS: f64 = 3.0;
/// A text button or a program's name over its notifications spread out, on a pill of glass:
/// how tall it is, the room either side of its words, and the room between two in a row.
const CHIP_HEIGHT: i32 = 24;
const CHIP_PADDING: i32 = 10;
const CHIP_GAP: i32 = 6;
const BUTTON_POINTS: f64 = 9.0;
const NAME_POINTS: f64 = 10.0;
const EMPTY_POINTS: f64 = 10.0;

/// The grid the bar's bell is drawn on, as the control center's icon is, and how thick
/// its line is on it.
const BELL_GRID: f64 = 16.0;
const BELL_LINE: f64 = 1.5;

const CLEAR_ALL: &str = "清除全部";
const CLEAR_APP: &str = "清除";
const SHOW_LESS: &str = "顯示較少";
const EMPTY: &str = "沒有通知";

#[derive(Clone, Debug, PartialEq)]
enum Part {
    ClearAll,
    /// A notification, by its ID: what its banner would do.
    Notice(u32),
    /// The × on a notification.
    Clear(u32),
    /// A program's notifications stacked under its newest, by the program's name: spreads
    /// them out.
    Stack(String),
    /// The × on a stack, or 清除 over a program's spread out: clears that program's.
    ClearApp(String),
    /// 顯示較少 over a program's spread out: stacks them again.
    Collapse(String),
}

/// A card in the column: the notification it shows, by its ID and its place among those
/// kept, the ID of its program's newest, from under which it comes, the program's name over
/// its title and how many notifications it stands for, and what its × and a click on it do.
struct Card {
    id: u32,
    index: usize,
    rect: Rectangle<i32, Logical>,
    top: u32,
    label: Option<String>,
    count: usize,
    clear: Part,
    press: Part,
}

/// Where everything is, from the top left of the column, scrolled or not.
#[derive(Default)]
struct Layout {
    height: i32,
    cards: Vec<Card>,
    /// The edges of those stacked under a program's newest: the program, how far down its
    /// stack, and where.
    unders: Vec<(String, usize, Rectangle<i32, Logical>)>,
    /// The programs' names over their notifications spread out.
    headers: Vec<(String, Rectangle<i32, Logical>)>,
    buttons: Vec<(Part, &'static str, Rectangle<i32, Logical>)>,
    /// The cards' ×s and the cards, each × before its card, which it overlaps.
    parts: Vec<(Part, Rectangle<i32, Logical>)>,
}

/// What decides where everything is: what is kept, which programs' are spread out, and
/// whether notifications' text is shown.
#[derive(Clone, PartialEq)]
struct LayoutKey {
    revision: u64,
    expanded: Vec<String>,
    previews: bool,
}

/// What a piece of the column is.
#[derive(Clone, Debug, PartialEq)]
enum What {
    /// A notification's card, by its ID.
    Card(u32),
    /// The edge of one stacked under a program's newest: the program, and how far down.
    Under(String, usize),
    Button(Part),
    /// A program's name over its notifications spread out.
    Name(String),
    /// What the column says when nothing is kept.
    Empty,
}

/// What a piece's picture shows; it is drawn again when any of it changes.
#[derive(Clone, PartialEq)]
struct Look {
    dark: bool,
    /// Under the pointer, and on a card whether its × is.
    lit: bool,
    clear_lit: bool,
    /// When a card's notification came, as it reads now.
    time: String,
}

/// A piece of the column, on glass of its own as a banner is.
struct Piece {
    what: What,
    id: Id,
    picture: Option<Picture>,
    look: Option<Look>,
    /// Where it is across the column and how large; how far down is its place's.
    rect: Rectangle<i32, Logical>,
    /// Where it stands from the top, and where it was before it last moved and when, to
    /// glide there, as a banner does.
    place: (i32, f64, Instant),
    came: Instant,
    /// When it went, and whether out to the side, as a banner does, rather than where it
    /// stands or under its program's newest.
    left: Option<(Instant, bool)>,
}

pub struct NotificationCenter {
    /// The programs whose notifications are spread out.
    expanded: Vec<String>,
    /// How far down what it holds is scrolled, in points.
    scroll: i32,
    hovered: Option<Part>,
    pressed: Option<Part>,
    layout: Layout,
    laid_out: Option<LayoutKey>,
    /// What it shows, front first, those going after those that stay.
    pieces: Vec<Piece>,
    /// Nothing to see, over the glass that blurs what is behind the column.
    backdrop: Option<Picture>,
    backdrop_id: Id,
    /// How tall what it holds is, and how tall it was before that last changed and when: the
    /// blur behind glides from one to the other, as the pieces do.
    extent: (i32, f64, Instant),
    /// How far in from the right it is while it comes in or goes out, under fingers on the
    /// touchpad or by itself.
    slide: Option<Follow>,
}

/// The kept notifications by program, as places among them: each program's together,
/// newest first, the programs in the order of their newest.
fn group_by_program(apps: &[&str]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, app) in apps.iter().enumerate() {
        match groups.iter_mut().find(|group| apps[group[0]] == *app) {
            Some(group) => group.push(index),
            None => groups.push(vec![index]),
        }
    }
    groups
}

fn card_face<'a>(label: Option<&'a str>, count: usize, time: &'a str, previews: bool, hide_time: bool) -> Face<'a> {
    Face {
        app: label,
        count,
        hide_time,
        time,
        width: WIDTH,
        body: previews,
    }
}

/// Where the column starts on the output: at its right, under the bar, as the banners do.
fn column_origin(output_width: i32) -> Point<i32, Logical> {
    (output_width - WIDTH - notices::MARGIN, MENU_BAR_HEIGHT + notices::MARGIN).into()
}

/// A text button in a row at `y`, its right edge at `right`.
fn button_rect(label: &str, right: i32, y: i32) -> Rectangle<i32, Logical> {
    let width = text_size(label, &font("", BUTTON_POINTS)).0 + CHIP_PADDING * 2;
    rect(right - width, y, width, CHIP_HEIGHT)
}

/// Where a card's ×, in the time's place at its top right, is.
fn clear_rect(card: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    rect(
        card.loc.x + card.size.w - CLEAR_INSET - CLEAR_RADIUS,
        card.loc.y + CLEAR_INSET - CLEAR_RADIUS,
        CLEAR_RADIUS * 2,
        CLEAR_RADIUS * 2,
    )
}

/// How round the glass under a piece is: a card's as a banner's, a button's a pill.
fn glass_radius(what: &What) -> i32 {
    match what {
        What::Button(_) | What::Name(_) => CHIP_HEIGHT / 2,
        What::Card(_) | What::Under(..) | What::Empty => notices::RADIUS,
    }
}

impl Layout {
    fn new(kept: &[Kept], expanded: &[String], previews: bool) -> Self {
        let mut layout = Layout::default();
        if kept.is_empty() {
            layout.height = EMPTY_HEIGHT;
            return layout;
        }
        let mut y = 0;
        layout.buttons.push((Part::ClearAll, CLEAR_ALL, button_rect(CLEAR_ALL, WIDTH, y)));
        y += CHIP_HEIGHT + CARD_GAP;

        let apps: Vec<&str> = kept.iter().map(|kept| kept.notification.app_name.as_str()).collect();
        for group in group_by_program(&apps) {
            let app = apps[group[0]].to_string();
            let top = kept[group[0]].notification.id;
            if group.len() > 1 && expanded.contains(&app) {
                let clear = button_rect(CLEAR_APP, WIDTH, y);
                let less = button_rect(SHOW_LESS, clear.loc.x - CHIP_GAP, y);
                let name = text_size(&app, &font("Bold", NAME_POINTS)).0 + CHIP_PADDING * 2;
                layout.headers.push((app.clone(), rect(0, y, name.min(less.loc.x - CHIP_GAP), CHIP_HEIGHT)));
                layout.buttons.push((Part::ClearApp(app.clone()), CLEAR_APP, clear));
                layout.buttons.push((Part::Collapse(app.clone()), SHOW_LESS, less));
                y += CHIP_HEIGHT + CARD_GAP;
                for &index in &group {
                    let id = kept[index].notification.id;
                    let parts = (Part::Clear(id), Part::Notice(id));
                    // The program's name is over them already.
                    y += layout.add_card(kept, (index, top), y, (0, None, 1), parts, previews) + CARD_GAP;
                }
                y += GAP - CARD_GAP;
            } else {
                let parts = if group.len() > 1 {
                    (Part::ClearApp(app.clone()), Part::Stack(app.clone()))
                } else {
                    (Part::Clear(top), Part::Notice(top))
                };
                let label = (!app.is_empty()).then(|| app.clone());
                let stack = ((group.len() - 1).min(STACK_SHOWN), label, group.len());
                y += layout.add_card(kept, (group[0], top), y, stack, parts, previews) + GAP;
            }
        }
        layout.height = y - GAP;
        layout
    }

    /// Puts a card at `y` for the kept notification at `index`, whose program's newest is
    /// `top`, with how many are stacked under it, the program's name over its title and how
    /// many it stands for; `clear` is what its × does and `press` what a click on it does.
    /// Returns how tall it is with those stacked under it.
    fn add_card(
        &mut self,
        kept: &[Kept],
        (index, top): (usize, u32),
        y: i32,
        (stacked, label, count): (usize, Option<String>, usize),
        (clear, press): (Part, Part),
        previews: bool,
    ) -> i32 {
        let notification = &kept[index].notification;
        let Some(height) = card_height(notification, &card_face(label.as_deref(), count, "", previews, false)) else {
            tracing::warn!("notification center: could not lay out notification {}", notification.id);
            return 0;
        };
        let card = rect(0, y, WIDTH, height);
        let total = height + STACK_PEEK * stacked as i32;
        for step in 1..=stacked {
            let inset = STACK_INSET * step as i32;
            let under = rect(inset, y + STACK_PEEK * step as i32, WIDTH - inset * 2, height);
            self.unders.push((notification.app_name.clone(), step, under));
        }
        self.parts.push((clear.clone(), clear_rect(card)));
        self.parts.push((press.clone(), rect(0, y, WIDTH, total)));
        self.cards.push(Card {
            id: notification.id,
            index,
            rect: card,
            top,
            label,
            count,
            clear,
            press,
        });
        total
    }

    fn part_at(&self, at: Point<i32, Logical>) -> Option<Part> {
        let button = self.buttons.iter().map(|(part, _, area)| (part, area));
        let card = self.parts.iter().map(|(part, area)| (part, area));
        button
            .chain(card)
            .find(|(_, area)| area.contains(at))
            .map(|(part, _)| part.clone())
    }

    /// Every piece there is to show, front first, and where; a card with the ID of its
    /// program's newest.
    fn slots(&self) -> Vec<(What, Rectangle<i32, Logical>, Option<u32>)> {
        if self.cards.is_empty() {
            return vec![(What::Empty, rect(0, 0, WIDTH, EMPTY_HEIGHT), None)];
        }
        let buttons = self.buttons.iter().map(|(part, _, area)| (What::Button(part.clone()), *area, None));
        let names = self.headers.iter().map(|(name, area)| (What::Name(name.clone()), *area, None));
        let cards = self.cards.iter().map(|card| (What::Card(card.id), card.rect, Some(card.top)));
        let unders = self.unders.iter().map(|(app, step, area)| (What::Under(app.clone(), *step), *area, None));
        buttons.chain(names).chain(cards).chain(unders).collect()
    }
}

impl NotificationCenter {
    fn new() -> Self {
        Self {
            expanded: Vec::new(),
            scroll: 0,
            hovered: None,
            pressed: None,
            layout: Layout::default(),
            laid_out: None,
            pieces: Vec::new(),
            backdrop: text::canvas(1, 1).ok().and_then(text::picture),
            backdrop_id: Id::new(),
            extent: (0, 0.0, Instant::now()),
            slide: None,
        }
    }

    /// Sets off back out to the right from where it is.
    pub(crate) fn leave(mut self) -> Self {
        self.slide.get_or_insert_with(|| Follow::held(1.0)).let_go(false, 0.0);
        self
    }

    /// Takes the pieces to where the layout now has them: those that stay glide there, new
    /// cards come from under their program's newest, and what is no longer there goes, a
    /// notification cleared out to the side and one stacked again under its program's newest.
    fn place_pieces(&mut self, kept: &[Kept], animated: bool) {
        let now = Instant::now();
        let mut before = std::mem::take(&mut self.pieces);
        let shown: Vec<(What, f64)> = before
            .iter()
            .filter(|piece| piece.left.is_none())
            .map(|piece| (piece.what.clone(), shown_top(Some(piece.place))))
            .collect();
        for (what, area, top) in self.layout.slots() {
            let known = before.iter().position(|piece| piece.left.is_none() && piece.what == what);
            let piece = match known.map(|index| before.remove(index)) {
                Some(mut piece) => {
                    if piece.place.0 != area.loc.y {
                        piece.place = (area.loc.y, shown_top(Some(piece.place)), now);
                    }
                    // What it shows may have changed with the layout.
                    piece.look = None;
                    Piece { rect: area, ..piece }
                }
                None => {
                    let from = shown
                        .iter()
                        .find(|(known, _)| top.is_some_and(|top| *known == What::Card(top)))
                        .map_or_else(|| f64::from(area.loc.y), |(_, y)| *y);
                    Piece {
                        what,
                        id: Id::new(),
                        picture: None,
                        look: None,
                        rect: area,
                        place: (area.loc.y, from, now),
                        came: now,
                        left: None,
                    }
                }
            };
            self.pieces.push(piece);
        }
        if !animated {
            return;
        }
        for mut piece in before {
            if piece.left.is_none() {
                let stacked_under = match &piece.what {
                    What::Card(id) => kept
                        .iter()
                        .find(|kept| kept.notification.id == *id)
                        .map(|kept| kept.notification.app_name.as_str())
                        .and_then(|app| self.layout.cards.iter().find(|card| kept[card.index].notification.app_name == app))
                        .map(|card| card.rect.loc.y),
                    // The edges under a stack go with it.
                    What::Under(app, _) if kept.iter().all(|kept| kept.notification.app_name != *app) => None,
                    _ => Some(piece.place.0),
                };
                if let Some(y) = stacked_under.filter(|y| *y != piece.place.0) {
                    piece.place = (y, shown_top(Some(piece.place)), now);
                }
                piece.left = Some((now, stacked_under.is_none()));
            }
            self.pieces.push(piece);
        }
    }

    /// Draws the pieces that are new or show something else now.
    fn draw_pieces(&mut self, kept: &[Kept], dark: bool, previews: bool, icons_ready: bool) {
        let hovered = self.hovered.as_ref();
        for piece in self.pieces.iter_mut().filter(|piece| piece.left.is_none()) {
            let card = match &piece.what {
                What::Card(id) => self.layout.cards.iter().find(|card| card.id == *id),
                _ => None,
            };
            let clear_lit = card.is_some_and(|card| hovered == Some(&card.clear));
            let look = Look {
                dark,
                lit: clear_lit
                    || card.is_some_and(|card| hovered == Some(&card.press))
                    || matches!(&piece.what, What::Button(part) if hovered == Some(part)),
                clear_lit,
                time: card.map_or_else(String::new, |card| relative_time(kept[card.index].came.elapsed())),
            };
            if piece.look.as_ref() == Some(&look) && piece.picture.is_some() {
                continue;
            }
            piece.picture = draw_piece(&self.layout, kept, piece, &look, previews);
            if piece.picture.is_none() {
                tracing::warn!("notification center: could not draw {:?}", piece.what);
            }
            piece.look = icons_ready.then_some(look);
        }
    }
}

/// A piece's picture: what it stands on, as a banner does, and what it shows.
fn draw_piece(layout: &Layout, kept: &[Kept], piece: &Piece, look: &Look, previews: bool) -> Option<Picture> {
    let (width, height) = (piece.rect.size.w, piece.rect.size.h);
    let surface = text::canvas(width, height).ok()?;
    let cr = Context::new(&surface).ok()?;
    let colors = colors(look.dark);
    let area = rect(0, 0, width, height);
    let radius = f64::from(glass_radius(&piece.what));
    draw_ground(&cr, width, height, radius, look.dark)?;
    if look.lit {
        draw_well(&cr, &colors, area, radius);
    }
    let middle = f64::from(height) / 2.0;
    let left = f64::from(CHIP_PADDING);
    match &piece.what {
        What::Card(id) => {
            let card = layout.cards.iter().find(|card| card.id == *id)?;
            let kept = &kept[card.index];
            let icon = kept.icon.as_ref().and_then(|(_, icon)| icon.as_ref());
            let face = card_face(card.label.as_deref(), card.count, &look.time, previews, look.lit);
            draw_card(&cr, &kept.notification, icon, look.dark, &face)?;
            if look.lit {
                draw_clear_button(&cr, &colors, area, look.clear_lit);
            }
        }
        What::Button(part) => {
            let (_, label, _) = layout.buttons.iter().find(|(known, _, _)| known == part)?;
            show_text(&cr, label, &font("", BUTTON_POINTS), left, middle, colors.ink);
        }
        What::Name(name) => {
            let room = f64::from(width - CHIP_PADDING * 2);
            show_line(&cr, name, &font("Bold", NAME_POINTS), (left, middle, room), colors.ink);
        }
        What::Empty => {
            let empty_font = font("", EMPTY_POINTS);
            let x = f64::from((width - text_size(EMPTY, &empty_font).0) / 2);
            show_text(&cr, EMPTY, &empty_font, x, middle, colors.ink_3);
        }
        What::Under(..) => {}
    }
    drop(cr);
    text::picture(surface)
}

/// The Notification Center's icon in the bar: a bell, on the control center's own grid
/// and of its line.
pub(crate) fn draw_bar_icon(cr: &Context, x: f64, y: f64, size: f64, color: (f64, f64, f64)) {
    let unit = size / BELL_GRID;
    cr.save().ok();
    cr.translate(x, y);
    cr.scale(unit, unit);
    cr.set_source_rgb(color.0, color.1, color.2);
    cr.set_line_width(BELL_LINE);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_line_cap(cairo::LineCap::Round);
    // The body: a dome over sides that flare out to the rim.
    cr.new_sub_path();
    cr.move_to(2.5, 11.25);
    cr.curve_to(4.0, 10.0, 4.0, 8.5, 4.0, 6.5);
    cr.curve_to(4.0, 4.0, 5.75, 2.25, 8.0, 2.25);
    cr.curve_to(10.25, 2.25, 12.0, 4.0, 12.0, 6.5);
    cr.curve_to(12.0, 8.5, 12.0, 10.0, 13.5, 11.25);
    cr.close_path();
    let _ = cr.stroke();
    // The clapper, showing under the rim.
    cr.new_sub_path();
    cr.arc(8.0, 12.25, 1.5, 0.0, std::f64::consts::PI);
    let _ = cr.stroke();
    cr.restore().ok();
}

/// The × on a card under the pointer, where its time was, darker under the pointer itself.
fn draw_clear_button(cr: &Context, colors: &Colors, card: Rectangle<i32, Logical>, lit: bool) {
    let x = f64::from(card.loc.x + card.size.w - CLEAR_INSET);
    let y = f64::from(card.loc.y + CLEAR_INSET);
    // On its own, not joined by a line to where what was drawn before it ended.
    cr.new_sub_path();
    cr.arc(x, y, f64::from(CLEAR_RADIUS), 0.0, TAU);
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, if lit { 0.14 } else { 0.08 });
    let _ = cr.fill();
    cr.move_to(x - CROSS, y - CROSS);
    cr.line_to(x + CROSS, y + CROSS);
    cr.move_to(x + CROSS, y - CROSS);
    cr.line_to(x - CROSS, y + CROSS);
    cr.set_source_rgb(colors.ink.0, colors.ink.1, colors.ink.2);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
}

impl Nekoland {
    /// Brings the Notification Center in from the right, where the banners stand, or takes
    /// it back out.
    pub(crate) fn toggle_notification_center(&mut self) {
        if self.menu_bar.notification_center().is_some() {
            self.close_menu();
        } else if self.hold_notification_center().is_some() {
            self.let_go_notification_center(true, 0.0);
        } else {
            self.menu_bar.show(Popup::Notifications(NotificationCenter::new()));
        }
    }

    /// The Notification Center open, or going back out.
    pub(crate) fn shown_notification_center(&self) -> Option<&NotificationCenter> {
        self.menu_bar.notification_center().or(self.menu_bar.notifications_aside.as_ref())
    }

    /// Fingers on the touchpad take hold of the panel, to bring it in from the right or take
    /// it back out: how far in it is, 0 to 1; none with animations off.
    pub(crate) fn hold_notification_center(&mut self) -> Option<f64> {
        if !self.config.animations {
            return None;
        }
        if self.menu_bar.notification_center().is_none() {
            // One on its way out comes back from where it is.
            let center = self.menu_bar.notifications_aside.take().unwrap_or_else(|| {
                let mut center = NotificationCenter::new();
                center.slide = Some(Follow::held(0.0));
                center
            });
            self.menu_bar.show(Popup::Notifications(center));
        }
        let slide = self.menu_bar.notification_center_mut()?.slide.get_or_insert_with(|| Follow::held(1.0));
        slide.hold();
        Some(slide.at)
    }

    pub(crate) fn move_held_notification_center(&mut self, at: f64) {
        if let Some(slide) = self.menu_bar.notification_center_mut().and_then(|center| center.slide.as_mut()) {
            slide.move_to(at);
        }
    }

    /// The fingers let go of the panel going `speed` a second: it goes on in, or out and away.
    pub(crate) fn let_go_notification_center(&mut self, open: bool, speed: f64) {
        let center = if open {
            self.menu_bar.notification_center_mut()
        } else {
            self.close_menu();
            self.menu_bar.notifications_aside.as_mut()
        };
        if let Some(slide) = center.and_then(|center| center.slide.as_mut()) {
            slide.let_go(open, speed);
        }
    }

    /// Lays the column out again when what it holds changed, and draws what shows something
    /// else now.
    pub(crate) fn refresh_notification_center(&mut self) {
        let aside = &mut self.menu_bar.notifications_aside;
        if aside.as_mut().is_some_and(|center| center.slide.as_mut().is_none_or(Follow::tick)) {
            *aside = None;
        }
        let Some(center) = self.menu_bar.notification_center_mut() else {
            return;
        };
        if center.slide.as_mut().is_some_and(Follow::tick) {
            center.slide = None;
        }
        let dark = self.menu_bar.dark;
        let waits = text::icon_waits();
        self.refresh_kept_icons(dark);
        let icons_ready = text::icon_waits() == waits;
        let room = self.bar_size().h - (MENU_BAR_HEIGHT + notices::MARGIN) - notices::MARGIN;
        let previews = self.config.notification_previews;
        let animated = self.config.animations;
        let revision = self.notices.kept_revision;
        let kept = &self.notices.kept;
        let Some(center) = self.menu_bar.notification_center_mut() else {
            return;
        };
        let layout_key = LayoutKey {
            revision,
            expanded: center.expanded.clone(),
            previews,
        };
        if center.laid_out.as_ref() != Some(&layout_key) {
            center.layout = Layout::new(kept, &center.expanded, previews);
            let height = center.layout.height;
            // As tall as that at once when first opened.
            let from = if center.laid_out.is_some() { shown_top(Some(center.extent)) } else { f64::from(height) };
            center.extent = (height, from, Instant::now());
            center.laid_out = Some(layout_key);
            center.place_pieces(kept, animated);
        }
        center.scroll = center.scroll.clamp(0, (center.layout.height - room).max(0));
        center.pieces.retain(|piece| piece.left.is_none_or(|(left, _)| crate::motion::notice_out(left).is_some()));
        center.draw_pieces(kept, dark, previews, icons_ready);
    }

    /// What the Notification Center puts on screen, front first.
    pub(crate) fn notification_center_overlays(&self) -> Vec<Overlay<'_>> {
        let (Some(output), Some(center)) = (self.bar_area(), self.shown_notification_center()) else {
            return Vec::new();
        };
        let animated = self.config.animations;
        let out_of_sight = f64::from(WIDTH + notices::MARGIN);
        // Coming in or going out, it is as far past the right edge as it has yet to come.
        let slide = center.slide.map(|slide| slide.at);
        let fade = slide.map_or_else(|| self.menu_bar.popup_fade(animated), |at| at as f32);
        let away = slide.map_or(0, |at| ((1.0 - at) * out_of_sight).round() as i32);
        let origin = output.loc + column_origin(output.size.w) + Point::from((away, -center.scroll));
        let bottom = output.loc.y + output.size.h;
        center
            .pieces
            .iter()
            .filter_map(|piece| {
                let picture = piece.picture.as_ref()?;
                let (top, came, out) = if animated {
                    let out = match piece.left {
                        Some((left, aside)) => Some((crate::motion::notice_out(left)?, aside)),
                        None => None,
                    };
                    (shown_top(Some(piece.place)).round() as i32, crate::motion::notice_in(piece.came).1, out)
                } else {
                    (piece.place.0, 1.0, None)
                };
                let aside = out.map_or(0, |(out, aside)| if aside { (out * out_of_sight).round() as i32 } else { 0 });
                let loc = origin + Point::from((piece.rect.loc.x + aside, top));
                // What is scrolled past the bar or the bottom of the screen is not there to see.
                if loc.y + piece.rect.size.h <= output.loc.y + MENU_BAR_HEIGHT || loc.y >= bottom {
                    return None;
                }
                let stacked = match piece.what {
                    What::Under(_, step) => UNDER_ALPHA[step - 1],
                    _ => 1.0,
                };
                Some(Overlay {
                    id: &piece.id,
                    rect: Rectangle::new(loc, piece.rect.size),
                    glass: Some((Tier::Bar, glass_radius(&piece.what))),
                    alpha: 1.0,
                    fade: fade * stacked * (came * (1.0 - out.map_or(0.0, |(out, _)| out))) as f32,
                    picture,
                })
            })
            .collect()
    }

    /// The glass that blurs what is behind the column while it is open, fading away around
    /// what it holds, and under the Dock as under the bar, which stay clear.
    pub(crate) fn notification_center_backdrop(&self) -> Option<Overlay<'_>> {
        let output = self.bar_area().filter(|_| self.menu_bar_shown())?;
        let center = self.shown_notification_center()?;
        let slide = center.slide.map(|slide| slide.at);
        let shown = slide.map_or_else(|| self.menu_bar.popup_fade(self.config.animations), |at| at as f32);
        let away = slide.map_or(0, |at| ((1.0 - at) * f64::from(WIDTH + notices::MARGIN)).round() as i32);
        // It is all there where the column is, and fades from there: past the top and the
        // right of the screen, where that is not seen.
        let column = column_origin(output.size.w);
        let animated = self.config.animations;
        let height = if animated { shown_top(Some(center.extent)).round() as i32 } else { center.extent.0 };
        let bottom = (column.y + height - center.scroll).min(output.size.h);
        let loc = output.loc + Point::from((column.x - BACKDROP_FEATHER + away, column.y - BACKDROP_FEATHER));
        let size = (output.size.w - column.x + BACKDROP_FEATHER * 2, bottom - column.y + BACKDROP_FEATHER * 2);
        Some(Overlay {
            id: &center.backdrop_id,
            rect: Rectangle::new(loc, size.into()),
            glass: Some((Tier::Bar, BACKDROP_FEATHER)),
            alpha: 1.0,
            fade: shown * BACKDROP_BLUR,
            picture: center.backdrop.as_ref()?,
        })
    }

    /// How far in from its edge the glass of the overlay `id` comes to be all there, if it is
    /// the one behind the column.
    pub(crate) fn notification_center_feather_of(&self, id: &Id) -> Option<i32> {
        let center = self.shown_notification_center()?;
        (&center.backdrop_id == id).then_some(BACKDROP_FEATHER)
    }

    /// Where a point of the output is in what the column holds, scrolled as it is, if it is
    /// on the column and under the bar.
    fn notification_center_at(&self, local: Point<i32, Logical>) -> Option<Point<i32, Logical>> {
        let center = self.menu_bar.notification_center()?;
        let at = local - column_origin(self.bar_size().w) + Point::from((0, center.scroll));
        (local.y >= MENU_BAR_HEIGHT && (0..WIDTH).contains(&at.x) && (0..center.layout.height).contains(&at.y))
            .then_some(at)
    }

    /// A press on the output, at `local`. Returns whether it was on something of the
    /// column's: one between its notifications is on the desktop, and closes it.
    pub(crate) fn notification_center_press(&mut self, local: Point<i32, Logical>) -> bool {
        let at = self.notification_center_at(local);
        let Some(center) = self.menu_bar.notification_center_mut() else {
            return false;
        };
        center.pressed = at.and_then(|at| center.layout.part_at(at));
        center.pressed.is_some()
    }

    pub(crate) fn notification_center_motion(&mut self, local: Point<i32, Logical>) {
        let at = self.notification_center_at(local);
        if let Some(center) = self.menu_bar.notification_center_mut() {
            center.hovered = at.and_then(|at| center.layout.part_at(at));
        }
    }

    pub(crate) fn notification_center_release(&mut self, local: Point<i32, Logical>) {
        let at = self.notification_center_at(local);
        let Some(center) = self.menu_bar.notification_center_mut() else {
            return;
        };
        let under = at.and_then(|at| center.layout.part_at(at));
        if let Some(part) = center.pressed.take().filter(|part| Some(part) == under.as_ref()) {
            self.notification_center_activate(part);
        }
    }

    /// The wheel over the panel scrolls what it holds. Returns whether it was over it.
    pub fn notification_center_scroll(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        let Some(local) = self.local(pos) else {
            return false;
        };
        if self.notification_center_at(local).is_none() || !self.menu_bar_shown() {
            return false;
        }
        // It is kept within what there is to scroll when the panel is drawn next.
        if let Some(center) = self.menu_bar.notification_center_mut() {
            center.scroll += amount.round() as i32;
        }
        true
    }

    /// The IDs of the kept notifications, all of them or `app`'s.
    fn kept_ids(&self, app: Option<&str>) -> Vec<u32> {
        self.notices
            .kept
            .iter()
            .map(|kept| &kept.notification)
            .filter(|notification| app.is_none_or(|app| notification.app_name == app))
            .map(|notification| notification.id)
            .collect()
    }

    fn notification_center_activate(&mut self, part: Part) {
        match part {
            // As on the Mac, the panel goes as the program comes forward.
            Part::Notice(id) => {
                self.close_menu();
                self.activate_notice(id);
                return;
            }
            Part::Clear(id) => self.close_notice(id, DISMISSED),
            Part::ClearAll => {
                for id in self.kept_ids(None) {
                    self.close_notice(id, DISMISSED);
                }
            }
            Part::ClearApp(ref app) => {
                for id in self.kept_ids(Some(app)) {
                    self.close_notice(id, DISMISSED);
                }
            }
            Part::Stack(_) | Part::Collapse(_) => {}
        }
        let Some(center) = self.menu_bar.notification_center_mut() else {
            return;
        };
        match part {
            Part::Stack(app) => center.expanded.push(app),
            Part::Collapse(app) | Part::ClearApp(app) => center.expanded.retain(|open| *open != app),
            Part::Notice(_) | Part::Clear(_) | Part::ClearAll => {}
        }
        // What was under the pointer may have gone; the next move finds what is there now.
        center.hovered = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbus::{Expiry, Notification};

    #[test]
    fn each_programs_notifications_group_under_its_newest_in_the_order_they_came() {
        let apps = ["Mail", "Calendar", "Mail", "Files", "Calendar", "Mail"];
        assert_eq!(group_by_program(&apps), [vec![0, 2, 5], vec![1, 4], vec![3]]);
        assert!(group_by_program(&[]).is_empty());
    }

    fn kept(id: u32, app: &str) -> Kept {
        Kept {
            notification: Notification {
                id,
                app_name: app.into(),
                icon: String::new(),
                image: None,
                summary: String::new(),
                body: String::new(),
                actions: Vec::new(),
                timeout: Expiry::AsSet,
                transient: false,
                urgent: false,
                reply_placeholder: String::new(),
            },
            came: Instant::now(),
            icon: None,
        }
    }

    fn card(id: u32, index: usize, y: i32, top: u32) -> Card {
        Card {
            id,
            index,
            rect: rect(0, y, WIDTH, 56),
            top,
            label: None,
            count: 1,
            clear: Part::Clear(id),
            press: Part::Notice(id),
        }
    }

    #[test]
    fn pieces_glide_to_their_new_places_and_what_is_gone_goes() {
        let mut center = NotificationCenter::new();
        let before = [kept(1, "Mail"), kept(2, "Mail"), kept(3, "Files")];
        center.layout.cards = vec![card(1, 0, 0, 1), card(2, 1, 64, 1), card(3, 2, 128, 3)];
        center.place_pieces(&before, true);
        assert!(center.pieces.iter().all(|piece| piece.left.is_none()));

        // Mail's are stacked again and Files' is cleared.
        let after = [kept(1, "Mail"), kept(2, "Mail")];
        center.layout.cards = vec![card(1, 0, 0, 1)];
        center.place_pieces(&after, true);
        assert!(piece_of(&center, 1).left.is_none());
        // Under its program's newest, from where it was.
        assert_eq!((piece_of(&center, 2).place.0, piece_of(&center, 2).place.1), (0, 64.0));
        assert!(matches!(piece_of(&center, 2).left, Some((_, false))));
        // Out to the side, where it stood.
        assert_eq!(piece_of(&center, 3).place.0, 128);
        assert!(matches!(piece_of(&center, 3).left, Some((_, true))));

        // Spread out again, the second comes from under the first.
        center.pieces.retain(|piece| piece.left.is_none());
        center.layout.cards = vec![card(1, 0, 32, 1), card(2, 1, 96, 1)];
        center.place_pieces(&after, true);
        assert_eq!((piece_of(&center, 1).place.0, piece_of(&center, 1).place.1), (32, 0.0));
        assert_eq!((piece_of(&center, 2).place.0, piece_of(&center, 2).place.1), (96, 0.0));
    }

    fn piece_of(center: &NotificationCenter, id: u32) -> &Piece {
        center.pieces.iter().find(|piece| piece.what == What::Card(id)).unwrap()
    }
}
