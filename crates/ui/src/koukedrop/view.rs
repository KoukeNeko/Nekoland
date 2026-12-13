//! KoukeDrop's window and sheet, as the Mac's AirDrop in Finder and its share sheet: the devices
//! nearby, each a round picture with its name, files dropped on one or chosen for it sent there
//! with a ring around it filling as they go; the window over a radar of rings from its icon,
//! with who may find this computer under it.

use std::{
    cell::{Cell, RefCell},
    f64::consts::PI,
    rc::{Rc, Weak},
};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use super::{engine::Kind, Shared, APP_ID};
use crate::engine::SendState;

/// Settings' page for KoukeDrop, as NEKOLAND_SETTINGS_PAGE names it.
const SETTINGS_PAGE: &str = "KoukeDrop";
const AVATAR: i32 = 64;
/// The ring around a picture, past its edge.
const RING: i32 = AVATAR + 10;
/// How long a radar ring takes from the icon to the window's edge.
const RADAR_PERIOD: f64 = 3.2;
const RADAR_RINGS: usize = 4;
/// How long the dashes around a picture take to go round while the other side is asked.
const WAIT_PERIOD: f64 = 2.4;
/// KoukeDrop's mark in the sheet while nothing is found, and how long its arcs take to go round.
const MARK: i32 = 64;
const SEARCH_PERIOD: f64 = 3.0;

/// Progress, the PIN and the way to Settings are in KoukeDrop's blue, not the accent colour: with
/// a red or green accent they would read as failed or done.
const CSS: &str = "
.koukedrop-avatar { min-width: 64px; min-height: 64px; border-radius: 999px; background: alpha(currentColor, .07); }
.koukedrop-tile { padding: 8px 4px 6px; background: none; box-shadow: none; }
.koukedrop-tile:hover { background: alpha(currentColor, .06); }
.koukedrop-tile.dropping { background: alpha(currentColor, .11); }
.koukedrop-ring { color: #2f8cf6; }
.koukedrop-badge { min-width: 22px; min-height: 22px; border-radius: 999px; background: @success_bg_color; color: @success_fg_color; box-shadow: 0 0 0 2px @window_bg_color; }
.koukedrop-name { font-size: 12px; font-weight: 600; }
.koukedrop-status { font-size: 11px; color: alpha(currentColor, .62); font-feature-settings: \"tnum\"; }
.koukedrop-status.sending { color: mix(#2f8cf6, currentColor, .3); }
.koukedrop-status.sent { color: @success_color; }
.koukedrop-status.failed { color: @error_color; }
.koukedrop-status.pin { color: mix(#2f8cf6, currentColor, .3); background: alpha(#2f8cf6, .14); border-radius: 999px; padding: 1px 8px; font-weight: 700; }
.koukedrop-blurb { color: alpha(currentColor, .72); }
.koukedrop-hint { font-size: 12px; color: alpha(currentColor, .62); }
.koukedrop-section { font-size: 12px; font-weight: 600; color: alpha(currentColor, .62); }
.koukedrop-thumb { border-radius: 8px; }
";

pub fn load_style() {
    let provider = gtk::CssProvider::new();
    let radius = super::radius::CONTROL;
    provider.load_from_string(&format!(
        "{CSS}.koukedrop-tile {{ border-radius: {radius}px; }}\n.koukedrop-thumb {{ border-radius: {}px; }}\n",
        super::radius::INNER
    ));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

fn icon_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Phone => "phone-symbolic",
        Kind::Tablet => "tablet-symbolic",
        Kind::Computer => "computer-symbolic",
    }
}

/// What a tile says under the name: how its last send to the device goes.
fn status_text(state: SendState, fraction: f64, pin: Option<&str>) -> String {
    match state {
        SendState::Waiting => match pin {
            Some(pin) => format!("PIN {pin}"),
            None => "等待中…".into(),
        },
        SendState::Sending => format!("傳送中… {}%", (fraction * 100.0).round() as u32),
        SendState::Sent => "已傳送".into(),
        SendState::Declined => "已拒絕".into(),
        SendState::Failed => "傳送失敗".into(),
        SendState::Cancelled => String::new(),
    }
}

/// How the line under the name is coloured: the PIN as a chip, the rest by how it went.
fn status_class(state: SendState, pin: Option<&str>) -> Option<&'static str> {
    match state {
        SendState::Waiting => pin.map(|_| "pin"),
        SendState::Sending => Some("sending"),
        SendState::Sent => Some("sent"),
        SendState::Declined | SendState::Failed => Some("failed"),
        SendState::Cancelled => None,
    }
}

fn animated() -> bool {
    gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations())
}

/// A device's tile: its picture with the ring, its name and how a send goes.
struct Tile {
    button: gtk::Button,
    icon: gtk::Image,
    name: gtk::Label,
    status: gtk::Label,
    ring: gtk::DrawingArea,
    /// The tick, shown once the files are there.
    badge: gtk::Image,
    /// How far the ring is drawn, and whether it is waiting, drawn as dashes going round.
    fraction: Rc<Cell<f64>>,
    waiting: Rc<Cell<bool>>,
    turn: Rc<Cell<f64>>,
    spinning: Rc<Cell<bool>>,
}

impl Tile {
    fn new() -> Tile {
        let icon = gtk::Image::builder().pixel_size(30).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
        let avatar = gtk::Box::builder().css_classes(["koukedrop-avatar"]).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
        avatar.set_size_request(AVATAR, AVATAR);
        avatar.append(&icon);
        icon.set_hexpand(true);
        let ring = gtk::DrawingArea::builder()
            .content_width(RING)
            .content_height(RING)
            .can_target(false)
            .css_classes(["koukedrop-ring"])
            .build();
        let fraction = Rc::new(Cell::new(0.0));
        let waiting = Rc::new(Cell::new(false));
        let turn = Rc::new(Cell::new(0.0));
        let (shown, wait, turned) = (fraction.clone(), waiting.clone(), turn.clone());
        ring.set_draw_func(move |area, cr, width, height| {
            let color = area.color();
            let (red, green, blue) = (color.red().into(), color.green().into(), color.blue().into());
            let (x, y) = (f64::from(width) / 2.0, f64::from(height) / 2.0);
            let radius = f64::from(RING) / 2.0 - 2.0;
            cr.set_line_width(3.0);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            if wait.get() {
                // Dashes going round while the other side is asked, whole ones all the way round.
                let step = 2.0 * PI * radius / 16.0;
                cr.set_dash(&[step * 0.35, step * 0.65], 0.0);
                cr.set_source_rgba(red, green, blue, 0.75);
                let from = 2.0 * PI * turned.get();
                cr.arc(x, y, radius, from, from + 2.0 * PI);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            } else if shown.get() > 0.0 {
                cr.set_source_rgba(red, green, blue, 0.16);
                cr.arc(x, y, radius, 0.0, 2.0 * PI);
                let _ = cr.stroke();
                cr.set_source_rgba(red, green, blue, 1.0);
                cr.arc(x, y, radius, -PI / 2.0, -PI / 2.0 + 2.0 * PI * shown.get());
                let _ = cr.stroke();
            }
        });
        let badge = gtk::Image::builder()
            .icon_name("object-select-symbolic")
            .pixel_size(12)
            .css_classes(["koukedrop-badge"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(3)
            .margin_bottom(3)
            .visible(false)
            .build();
        let overlay = gtk::Overlay::builder().halign(gtk::Align::Center).build();
        overlay.set_child(Some(&ring));
        overlay.add_overlay(&avatar);
        overlay.add_overlay(&badge);
        let name = gtk::Label::builder()
            .css_classes(["koukedrop-name"])
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .lines(2)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .justify(gtk::Justification::Center)
            .max_width_chars(9)
            .width_chars(9)
            .build();
        let status = gtk::Label::builder()
            .css_classes(["koukedrop-status"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(14)
            .halign(gtk::Align::Center)
            .build();
        let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
        column.append(&overlay);
        column.append(&name);
        column.append(&status);
        let button = gtk::Button::builder().child(&column).css_classes(["koukedrop-tile", "flat"]).build();
        Tile {
            button,
            icon,
            name,
            status,
            ring,
            badge,
            fraction,
            waiting,
            turn,
            spinning: Rc::new(Cell::new(false)),
        }
    }

    fn show(&self, name: &str, kind: Kind, platform: &str, sending: Option<(SendState, f64, Option<&str>)>) {
        self.name.set_text(name);
        self.icon.set_icon_name(Some(icon_of(kind)));
        let (fraction, waiting, status, class) = match sending {
            Some((state, fraction, pin)) => (
                match state {
                    SendState::Sending => fraction.max(0.02),
                    SendState::Sent => 1.0,
                    _ => 0.0,
                },
                state == SendState::Waiting,
                status_text(state, fraction, pin),
                status_class(state, pin),
            ),
            None => (0.0, false, String::new(), None),
        };
        // What it is, until something is sent; a space keeps the line's height, so tiles do not
        // jump as sends start and end.
        let status = if status.is_empty() { platform } else { &status };
        self.status.set_text(if status.is_empty() { " " } else { status });
        for each in ["pin", "sending", "sent", "failed"] {
            if Some(each) == class {
                self.status.add_css_class(each);
            } else {
                self.status.remove_css_class(each);
            }
        }
        let tooltip = match sending {
            Some((SendState::Waiting, _, Some(_))) => Some("對方畫面上應顯示同一組 PIN。按一下以取消"),
            Some((SendState::Waiting | SendState::Sending, _, _)) => Some("按一下以取消"),
            _ => None,
        };
        self.button.set_tooltip_text(tooltip);
        self.badge.set_visible(fraction >= 1.0);
        if (self.fraction.get(), self.waiting.get()) != (fraction, waiting) {
            self.fraction.set(fraction);
            self.waiting.set(waiting);
            self.ring.queue_draw();
        }
        if waiting && !self.spinning.get() && animated() {
            self.spinning.set(true);
            let (waiting, spinning, turn) = (self.waiting.clone(), self.spinning.clone(), self.turn.clone());
            self.ring.add_tick_callback(move |ring, clock| {
                if !waiting.get() {
                    spinning.set(false);
                    return glib::ControlFlow::Break;
                }
                turn.set((clock.frame_time() as f64 / 1_000_000.0 / WAIT_PERIOD).fract());
                ring.queue_draw();
                glib::ControlFlow::Continue
            });
        }
    }
}

/// The devices nearby, as a window or sheet lists them, kept as the engines find and lose them.
pub struct Peers {
    flow: gtk::FlowBox,
    tiles: RefCell<Vec<(String, Tile)>>,
    /// What shows while no device is found.
    empty: gtk::Widget,
    /// The sheet's files, sent with a click; the window asks for them instead.
    files: Option<Vec<String>>,
    shared: Weak<Shared>,
    /// What else the view shows of the state, changed with it.
    on_refresh: RefCell<Option<Box<dyn Fn(&Shared)>>>,
}

impl Peers {
    fn new(shared: &Rc<Shared>, files: Option<Vec<String>>, empty: gtk::Widget) -> Rc<Peers> {
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .max_children_per_line(5)
            .min_children_per_line(1)
            .column_spacing(6)
            .row_spacing(6)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .build();
        let peers = Rc::new(Peers {
            flow,
            tiles: RefCell::new(Vec::new()),
            empty,
            files,
            shared: Rc::downgrade(shared),
            on_refresh: RefCell::new(None),
        });
        shared.add_view(&peers);
        peers.refresh(shared);
        peers
    }

    pub fn refresh(&self, shared: &Shared) {
        let peers = shared.peers.borrow();
        let mut tiles = self.tiles.borrow_mut();
        tiles.retain(|(key, tile)| {
            let kept = peers.iter().any(|peer| &peer.key == key);
            if !kept {
                self.flow.remove(&tile.button);
            }
            kept
        });
        for peer in peers.iter() {
            if !tiles.iter().any(|(key, _)| key == &peer.key) {
                let tile = Tile::new();
                self.wire(&tile, &peer.key);
                self.flow.append(&tile.button);
                if let Some(child) = tile.button.parent() {
                    child.set_focusable(false);
                }
                tiles.push((peer.key.clone(), tile));
            }
            let (_, tile) = tiles.iter().find(|(key, _)| key == &peer.key).expect("added above");
            let sending = shared.sending_to(&peer.key);
            let shown = sending.as_ref().map(|(_, sending)| (sending.state, sending.fraction(), sending.pin.as_deref()));
            tile.show(&peer.name, peer.kind, peer.platform, shown);
        }
        self.empty.set_visible(peers.is_empty());
        drop(peers);
        if let Some(refresh) = self.on_refresh.borrow().as_ref() {
            refresh(shared);
        }
    }

    /// A tile's click and drop: files sent, or the send going on cancelled.
    fn wire(&self, tile: &Tile, key: &str) {
        let (shared, files, key_clicked) = (self.shared.clone(), self.files.clone(), key.to_owned());
        tile.button.connect_clicked(move |button| {
            let Some(shared) = shared.upgrade() else { return };
            let going = shared
                .sending_to(&key_clicked)
                .filter(|(_, sending)| !sending.state.is_over())
                .map(|(id, _)| id);
            if let Some(id) = going {
                shared.cancel(&id);
            } else if let Some(files) = &files {
                shared.send(&key_clicked, files);
            } else {
                choose_and_send(button, &shared, &key_clicked);
            }
        });
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let button = tile.button.clone();
        drop.connect_enter(move |_, _, _| {
            button.add_css_class("dropping");
            gdk::DragAction::COPY
        });
        let button = tile.button.clone();
        drop.connect_leave(move |_| button.remove_css_class("dropping"));
        let (shared, key_dropped, button) = (self.shared.clone(), key.to_owned(), tile.button.clone());
        drop.connect_drop(move |_, value, _, _| {
            button.remove_css_class("dropping");
            let (Some(shared), Ok(list)) = (shared.upgrade(), value.get::<gdk::FileList>()) else {
                return false;
            };
            let files: Vec<String> =
                list.files().iter().filter_map(FileExt::path).map(|path| path.to_string_lossy().into_owned()).collect();
            if files.is_empty() {
                return false;
            }
            shared.send(&key_dropped, &files);
            true
        });
        tile.button.add_controller(drop);
    }
}

impl Drop for Peers {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.remove_view();
        }
    }
}

/// A click on a device in the window: the files to send are chosen first.
fn choose_and_send(button: &gtk::Button, shared: &Rc<Shared>, key: &str) {
    let window = button.root().and_downcast::<gtk::Window>();
    let dialog = gtk::FileDialog::builder().title("選擇要傳送的檔案").accept_label("傳送").modal(true).build();
    let (shared, key) = (Rc::downgrade(shared), key.to_owned());
    dialog.open_multiple(window.as_ref(), gio::Cancellable::NONE, move |chosen| {
        let (Some(shared), Ok(chosen)) = (shared.upgrade(), chosen) else { return };
        let files: Vec<String> = (0..chosen.n_items())
            .filter_map(|index| chosen.item(index).and_downcast::<gio::File>())
            .filter_map(|file| file.path())
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if !files.is_empty() {
            shared.send(&key, &files);
        }
    });
}

/// The rings that go out from the icon at the bottom, as the Mac's AirDrop window draws them;
/// still, where animations are turned off.
fn radar(icon: &gtk::Image) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().hexpand(true).vexpand(true).can_target(false).build();
    let phase = Rc::new(Cell::new(0.0));
    let shown = phase.clone();
    let icon = icon.downgrade();
    area.set_draw_func(move |area, cr, width, height| {
        let color = area.color();
        let (width, height) = (f64::from(width), f64::from(height));
        // The middle of the icon, near the bottom of the window.
        let (x, y) = icon
            .upgrade()
            .and_then(|icon| icon.compute_bounds(area))
            .map_or((width / 2.0, height - 150.0), |bounds| (f64::from(bounds.center().x()), f64::from(bounds.center().y())));
        let reach = (width / 2.0).hypot(y).max(1.0);
        cr.set_line_width(1.2);
        for ring in 0..RADAR_RINGS {
            let t = (shown.get() + ring as f64 / RADAR_RINGS as f64).fract();
            let radius = 56.0 + t * (reach - 56.0);
            let alpha = 0.16 * (1.0 - t).powf(1.4);
            cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), alpha);
            cr.arc(x, y, radius, 0.0, 2.0 * PI);
            let _ = cr.stroke();
        }
    });
    if animated() {
        area.add_tick_callback(move |area, clock| {
            let seconds = clock.frame_time() as f64 / 1_000_000.0;
            phase.set((seconds / RADAR_PERIOD).fract());
            area.queue_draw();
            glib::ControlFlow::Continue
        });
    }
    area
}

/// KoukeDrop's mark as its icon draws it, without the disc, in the text's colour: the dot, two
/// rings fainter going out, and the two arcs, turned by `turn` of a full turn. The rings brighten
/// one after the other, outwards.
fn draw_mark(cr: &gtk::cairo::Context, color: gdk::RGBA, size: f64, turn: f64) {
    let (red, green, blue) = (color.red().into(), color.green().into(), color.blue().into());
    // The icon's 128 canvas, of which the mark takes 26 to 102.
    cr.scale(size / 76.0, size / 76.0);
    cr.translate(-26.0, -26.0);
    cr.set_line_width(4.5);
    for (index, (radius, alpha)) in [(15.0, 0.6), (24.5, 0.38)].into_iter().enumerate() {
        let wave = 0.75 + 0.25 * (2.0 * PI * (2.0 * turn - index as f64 * 0.25)).cos();
        cr.set_source_rgba(red, green, blue, alpha * wave);
        cr.arc(64.0, 64.0, radius, 0.0, 2.0 * PI);
        let _ = cr.stroke();
    }
    cr.set_line_width(5.5);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_source_rgba(red, green, blue, 0.95);
    let turned = 2.0 * PI * turn;
    // Gaps at the top left and bottom right, as on the icon.
    for (from, to) in [(250.0_f64, 380.0_f64), (70.0, 200.0)] {
        cr.new_sub_path();
        cr.arc(64.0, 64.0, 34.5, from.to_radians() + turned, to.to_radians() + turned);
        let _ = cr.stroke();
    }
    cr.set_source_rgba(red, green, blue, 1.0);
    cr.arc(64.0, 64.0, 6.5, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

/// The sheet before any device is found: the mark with its arcs going round, while it shows
/// only; what the other side has to do; and a way to Settings.
fn searching() -> gtk::Box {
    let mark = gtk::DrawingArea::builder().content_width(MARK).content_height(MARK).halign(gtk::Align::Center).build();
    let turn = Rc::new(Cell::new(0.0));
    let shown = turn.clone();
    mark.set_draw_func(move |area, cr, width, _| draw_mark(cr, area.color(), f64::from(width), shown.get()));
    if animated() {
        let ticking: Rc<RefCell<Option<gtk::TickCallbackId>>> = Rc::default();
        let started = ticking.clone();
        mark.connect_map(move |mark| {
            let turn = turn.clone();
            *started.borrow_mut() = Some(mark.add_tick_callback(move |mark, clock| {
                turn.set((clock.frame_time() as f64 / 1_000_000.0 / SEARCH_PERIOD).fract());
                mark.queue_draw();
                glib::ControlFlow::Continue
            }));
        });
        mark.connect_unmap(move |_| {
            if let Some(tick) = ticking.take() {
                tick.remove();
            }
        });
    }
    let title = gtk::Label::builder().label("正在尋找附近的裝置…").css_classes(["heading"]).margin_top(10).build();
    let blurb = gtk::Label::builder()
        .label("iPhone、iPad、Mac：請對方把 AirDrop 設成「所有人（10 分鐘）」\nAndroid：請對方打開「快速分享」")
        .css_classes(["koukedrop-hint"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .max_width_chars(48)
        .build();
    let settings = gtk::Button::builder().label("找不到？檢查 KoukeDrop 設定").halign(gtk::Align::Center).build();
    settings.connect_clicked(|_| open_settings());
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).valign(gtk::Align::Center).vexpand(true).build();
    column.append(&mark);
    column.append(&title);
    column.append(&blurb);
    column.append(&settings);
    column
}

fn open_settings() {
    let started = std::process::Command::new("nekoland-settings").env("NEKOLAND_SETTINGS_PAGE", SETTINGS_PAGE).spawn();
    if let Err(err) = started {
        eprintln!("nekoland-koukedrop: nekoland-settings: {err}");
    }
}

/// A line on what the radios can reach, with a way to Settings, where not everything is there.
fn radio_hint() -> (gtk::Box, gtk::Label) {
    let label = gtk::Label::builder().css_classes(["koukedrop-hint"]).wrap(true).justify(gtk::Justification::Center).max_width_chars(48).build();
    let settings = gtk::Button::with_label("設定…");
    settings.connect_clicked(|_| open_settings());
    let row = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).build();
    row.append(&label);
    row.append(&settings);
    (row, label)
}

/// With owly's `reason` when it said why iPhones, iPads and Macs cannot be reached.
fn hint_for(radio: &str, reason: Option<&str>) -> Option<String> {
    match (radio, reason) {
        ("lan", Some(reason)) => Some(format!("只能與 Android 裝置互傳：{reason}")),
        ("lan", None) => Some("只能與 Android 裝置互傳：要和 iPhone、iPad、Mac 互傳，需要支援 AWDL 的 Wi-Fi 網卡。".into()),
        ("none", Some(reason)) => Some(format!("無法與 iPhone、iPad、Mac 互傳：{reason}")),
        ("none", None) => Some("找不到可以用來互傳的網路或網卡。".into()),
        _ => None,
    }
}

/// Who may find this computer, as the Mac's "Allow me to be discovered by", with its menu.
fn discover_control(shared: &Rc<Shared>) -> (gtk::Box, gtk::MenuButton) {
    let label = gtk::Label::builder().label("允許下列對象探索我：").css_classes(["koukedrop-blurb"]).build();
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let popover = gtk::Popover::builder().child(&menu).build();
    let button = gtk::MenuButton::builder().popover(&popover).css_classes(["flat"]).build();
    for (title, on) in [("關閉", false), ("所有人（10 分鐘）", true)] {
        let item = gtk::Button::builder().label(title).css_classes(["flat"]).build();
        if let Some(child) = item.child() {
            child.set_halign(gtk::Align::Start);
        }
        let (shared, popover) = (Rc::downgrade(shared), popover.clone());
        item.connect_clicked(move |_| {
            popover.popdown();
            if let Some(shared) = shared.upgrade() {
                shared.set_discoverable(on);
            }
        });
        menu.append(&item);
    }
    let row = gtk::Box::builder().spacing(2).halign(gtk::Align::Center).build();
    row.append(&label);
    row.append(&button);
    (row, button)
}

fn discover_label(on: bool) -> &'static str {
    if on {
        "所有人（10 分鐘）"
    } else {
        "關閉"
    }
}

/// Esc closes it, as a sheet goes on the Mac.
fn close_on_escape(window: &adw::ApplicationWindow) {
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}

/// KoukeDrop's window, as AirDrop in Finder: the devices nearby over the radar, and under them
/// the icon, what it does and who may find this computer.
pub fn present_window(shared: &Rc<Shared>) {
    let app = &shared.app;
    if let Some(window) = app.windows().into_iter().find(|window| window.widget_name() == "koukedrop") {
        window.present();
        return;
    }
    // The radar going out from the icon says it is looking; this only says so in words.
    let empty = gtk::Label::builder()
        .label("正在尋找附近的裝置…")
        .css_classes(["koukedrop-hint"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .max_width_chars(40)
        .vexpand(true)
        .build();
    let peers = Peers::new(shared, None, empty.upcast());
    let column = gtk::Box::new(gtk::Orientation::Vertical, 10);
    column.set_margin_top(24);
    column.set_margin_bottom(24);
    column.set_margin_start(24);
    column.set_margin_end(24);
    let top = gtk::Box::new(gtk::Orientation::Vertical, 0);
    top.append(&peers.flow);
    top.append(&peers.empty);
    // The devices scroll when there are more than fit: what is below them always shows.
    let scroller = gtk::ScrolledWindow::builder().child(&top).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    column.append(&scroller);

    // The round form, as the Mac's AirDrop window has its icon; the tile is for the Dock.
    let icon = gtk::Image::builder().icon_name(format!("{APP_ID}.Hero")).pixel_size(84).build();
    column.append(&icon);
    let blurb = gtk::Label::builder()
        .label("KoukeDrop 讓你立即與附近的 iPhone、iPad、Mac 和 Android 裝置分享檔案。把檔案拖到對方身上，或按一下對方來挑選檔案。")
        .css_classes(["koukedrop-blurb"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .max_width_chars(46)
        .build();
    column.append(&blurb);
    let (discover, choice) = discover_control(shared);
    column.append(&discover);
    let (hint_row, hint) = radio_hint();
    column.append(&hint_row);

    *peers.on_refresh.borrow_mut() = Some(Box::new(move |shared: &Shared| {
        choice.set_label(discover_label(shared.discoverable()));
        let said = hint_for(shared.radio(), shared.airdrop_reason().as_deref());
        hint_row.set_visible(said.is_some());
        hint.set_text(&said.unwrap_or_default());
    }));
    peers.refresh(shared);

    // The radar and the column share one cell, the radar drawn first: unlike an overlay's, the
    // column's own height counts, so what is written at its foot is never cut off.
    let stack = gtk::Grid::new();
    stack.attach(&radar(&icon), 0, 0, 1, 1);
    stack.attach(&column, 0, 0, 1, 1);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&stack));
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("KoukeDrop")
        .default_width(680)
        .default_height(520)
        .content(&view)
        .build();
    window.set_widget_name("koukedrop");
    // The list lives as long as the window: closing it stops looking for devices.
    let kept = RefCell::new(Some(peers));
    window.connect_close_request(move |_| {
        kept.borrow_mut().take();
        glib::Propagation::Proceed
    });
    window.present();
}

/// What is being shared, at the top of the sheet: its picture, or its kind's icon, its name and
/// its size, as the Mac's share sheet heads itself.
fn sheet_header(files: &[String]) -> gtk::Box {
    let first = gio::File::for_path(&files[0]);
    let info = first.query_info("standard::content-type,standard::size,standard::icon", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE).ok();
    let content_type = info.as_ref().and_then(gio::FileInfo::content_type);
    let is_picture = content_type.as_ref().is_some_and(|kind| kind.starts_with("image/"));
    let thumb: gtk::Widget = if is_picture && files.len() == 1 {
        // An Image, not a Picture: it stays at its size whatever the photo's.
        let picture = gtk::Image::builder().file(first.path().unwrap_or_default().to_string_lossy()).pixel_size(56).build();
        picture.add_css_class("koukedrop-thumb");
        picture.upcast()
    } else {
        let image = gtk::Image::builder().pixel_size(48).build();
        match info.as_ref().and_then(gio::FileInfo::icon) {
            Some(icon) if files.len() == 1 => image.set_from_gicon(&icon),
            _ => image.set_icon_name(Some("folder-documents-symbolic")),
        }
        image.upcast()
    };
    let total: i64 = files
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .map(|meta| i64::try_from(meta.len()).unwrap_or(0))
        .sum();
    let (title, detail) = if files.len() == 1 {
        let name = first.basename().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let kind = content_type.map(|kind| gio::content_type_get_description(&kind).to_string()).unwrap_or_default();
        (name, format!("{kind}・{}", glib::format_size(total as u64)))
    } else {
        (format!("{} 個項目", files.len()), glib::format_size(total as u64).to_string())
    };
    let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
    words.set_valign(gtk::Align::Center);
    words.append(&gtk::Label::builder().label(title).css_classes(["heading"]).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build());
    words.append(&gtk::Label::builder().label(detail).css_classes(["koukedrop-hint"]).xalign(0.0).build());
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    header.append(&thumb);
    header.append(&words);
    header
}

/// The Mac's Copy in its share sheet: the files on the clipboard, to paste in Files. What is
/// copied goes with the program that copied it, so this one stays until something else is.
fn copy_files(shared: &Rc<Shared>, files: &[String]) {
    let Some(display) = gdk::Display::default() else { return };
    let list = gdk::FileList::from_array(&files.iter().map(gio::File::for_path).collect::<Vec<_>>());
    let clipboard = display.clipboard();
    if let Err(err) = clipboard.set_content(Some(&gdk::ContentProvider::for_value(&list.to_value()))) {
        eprintln!("nekoland-koukedrop: copy: {err}");
        return;
    }
    let hold = RefCell::new(Some(shared.app.hold()));
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let own = handler.clone();
    *handler.borrow_mut() = Some(clipboard.connect_changed(move |clipboard| {
        if !clipboard.is_local() {
            hold.borrow_mut().take();
            if let Some(handler) = own.take() {
                clipboard.disconnect(handler);
            }
        }
    }));
}

/// A new mail with the files attached, in the mail app chosen in Settings.
fn mail_files(files: &[String]) {
    let mut command = std::process::Command::new("xdg-email");
    for file in files {
        command.arg("--attach").arg(file);
    }
    if let Err(err) = command.spawn() {
        eprintln!("nekoland-koukedrop: xdg-email: {err}");
    }
}

/// The row at the foot of the sheet: the other ways to share, each closing it.
fn sheet_actions(shared: &Rc<Shared>, files: &[String]) -> gtk::Box {
    let row = gtk::Box::builder().spacing(8).homogeneous(true).build();
    let mut buttons = Vec::new();
    for (icon, label, tip) in [
        ("edit-copy-symbolic", "拷貝", "拷貝到剪貼簿，再貼到「檔案」裡"),
        ("mail-send-symbolic", "以郵件寄出", "附加到一封新郵件"),
        ("view-more-horizontal-symbolic", "其他 App", "用其他 App 開啟"),
    ] {
        let content = adw::ButtonContent::builder().icon_name(icon).label(label).build();
        let button = gtk::Button::builder().child(&content).tooltip_text(tip).build();
        row.append(&button);
        buttons.push(button);
    }
    // Another app opens one file, as the portal's chooser asks of it.
    buttons[2].set_sensitive(files.len() == 1);
    let (shared, files) = (Rc::downgrade(shared), files.to_vec());
    let close = |button: &gtk::Button| {
        if let Some(window) = button.root().and_downcast::<gtk::Window>() {
            window.close();
        }
    };
    let copied = (shared, files.clone());
    buttons[0].connect_clicked(move |button| {
        if let Some(shared) = copied.0.upgrade() {
            copy_files(&shared, &copied.1);
        }
        close(button);
    });
    let mailed = files.clone();
    buttons[1].connect_clicked(move |button| {
        mail_files(&mailed);
        close(button);
    });
    buttons[2].connect_clicked(move |button| {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&files[0])));
        launcher.set_always_ask(true);
        let window = button.root().and_downcast::<gtk::Window>();
        let closing = window.clone();
        launcher.launch(window.as_ref(), gio::Cancellable::NONE, move |opened| {
            if opened.is_ok() {
                if let Some(window) = &closing {
                    window.close();
                }
            }
        });
    });
    row
}

/// The sheet that sends `files`: what they are, then the devices nearby to click, and under them
/// the other ways to share.
pub fn present_sheet(shared: &Rc<Shared>, files: Vec<String>) {
    let header = sheet_header(&files);
    let actions = sheet_actions(shared, &files);
    let peers = Peers::new(shared, Some(files), searching().upcast());
    // Four to a row, as wide as what is above and below them, so all keep the same margins.
    peers.flow.set_halign(gtk::Align::Fill);
    peers.flow.set_min_children_per_line(4);
    peers.flow.set_max_children_per_line(4);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 14);
    column.set_margin_top(6);
    column.set_margin_bottom(18);
    column.set_margin_start(20);
    column.set_margin_end(20);
    column.append(&header);
    let section = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    section.set_margin_top(4);
    section.append(&gtk::Image::builder().icon_name(APP_ID).pixel_size(16).build());
    section.append(&gtk::Label::builder().label("附近的裝置").css_classes(["koukedrop-section"]).xalign(0.0).build());
    column.append(&section);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list.append(&peers.flow);
    list.append(&peers.empty);
    column.append(&gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build());
    let (hint_row, hint) = radio_hint();
    column.append(&hint_row);
    column.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    column.append(&actions);
    *peers.on_refresh.borrow_mut() = Some(Box::new(move |shared: &Shared| {
        let said = hint_for(shared.radio(), shared.airdrop_reason().as_deref());
        hint_row.set_visible(said.is_some());
        hint.set_text(&said.unwrap_or_default());
    }));
    peers.refresh(shared);

    let view = adw::ToolbarView::new();
    let bar = adw::HeaderBar::new();
    bar.set_title_widget(Some(&adw::WindowTitle::new("分享", "")));
    view.add_top_bar(&bar);
    view.set_content(Some(&column));
    let window = adw::ApplicationWindow::builder()
        .application(&shared.app)
        .title("分享")
        .default_width(460)
        .default_height(560)
        .content(&view)
        .build();
    close_on_escape(&window);
    let kept = RefCell::new(Some(peers));
    window.connect_close_request(move |_| {
        kept.borrow_mut().take();
        glib::Propagation::Proceed
    });
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_says_how_its_send_goes() {
        assert_eq!(status_text(SendState::Waiting, 0.0, None), "等待中…");
        assert_eq!(status_text(SendState::Waiting, 0.0, Some("1093")), "PIN 1093");
        assert_eq!(status_text(SendState::Sending, 0.426, None), "傳送中… 43%");
        assert_eq!(status_text(SendState::Declined, 0.0, None), "已拒絕");
        assert_eq!(status_text(SendState::Cancelled, 0.0, None), "");
        assert_eq!(status_class(SendState::Waiting, Some("1093")), Some("pin"));
        assert_eq!(status_class(SendState::Waiting, None), None);
        assert_eq!(status_class(SendState::Failed, None), Some("failed"));
        assert_eq!(hint_for("awdl", None), None);
        assert!(hint_for("lan", None).is_some_and(|hint| hint.contains("AWDL")));
        assert!(hint_for("lan", Some("Wrong channel.")).is_some_and(|hint| hint.ends_with("Wrong channel.")));
    }
}
