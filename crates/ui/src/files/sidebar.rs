//! The sidebar: recent files, the home folders and the trash, bookmarks, drives, servers and
//! tags. Each folder in it takes what is dropped on it, and springs open under a drag.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::{Rc, Weak},
};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::{
    appimage,
    browse::{self, places, Location, Server, EDGE, GAP},
    hamasen, ops,
    pane::{trash, Where},
    tags, Window,
};

thread_local! {
    static BOOKMARKS: Rc<browse::Bookmarks> = Rc::default();
}

/// Where between two bookmarks a drop over one goes.
#[derive(Clone, Copy)]
enum Edge {
    Above,
    Below,
}

/// How much of a bookmark's height, at its top and at its bottom, a drop goes between
/// bookmarks rather than into it.
const EDGE_SHARE: f64 = 0.3;

/// A bookmark being dragged, of a type only the sidebar takes: dropped on a folder, the folder
/// itself is not moved there, and let go anywhere else, nothing takes it and it comes off.
#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "NekolandBookmarkDrag")]
struct BookmarkDrag(gio::File);

/// What a bookmark's drag offers: on Wayland a drop is taken by what its offer names, so the
/// drag needs a type of its own there too.
const BOOKMARK_MIME: &str = "application/x-nekoland-bookmark";

/// What tells Nekoland that a drag comes off where nothing takes it, so that its icon goes
/// there rather than back.
const VANISHES_MIME: &str = "application/x-nekoland-vanishes";

/// Lets the sidebar's drop targets take `BOOKMARK_MIME`. The drag is read from its source in
/// this process, so nothing is ever read from another.
pub fn register_bookmark_drag() {
    gdk::content_register_deserializer(BOOKMARK_MIME, BookmarkDrag::static_type(), |deserializer, _: &mut Option<()>| {
        deserializer.return_error(glib::Error::new(gio::IOErrorEnum::NotSupported, "a bookmark is moved only within Files"));
    });
}

/// How many folders the Dock keeps, as Nekoland's settings list them. Nekoland writes them
/// before telling Files that nothing took a drag, so a bookmark let go on the Dock is counted.
fn dock_folders() -> usize {
    let config = std::fs::read_to_string(glib::user_config_dir().join("nekoland/config.toml")).unwrap_or_default();
    config
        .parse::<toml::Table>()
        .ok()
        .and_then(|table| Some(table.get("stacks")?.as_array()?.len()))
        .unwrap_or(0)
}

/// Whether a drop is a bookmark being moved.
fn is_reorder(drop: &gdk::Drop) -> bool {
    drop.formats().contain_mime_type(BOOKMARK_MIME)
}

/// What 設定's 側邊欄 can leave out, by key: the places above the bookmarks one by one, and the
/// sections below them whole, as the Finder's sidebar settings list them.
pub const ITEMS: [(&str, &str); 15] = [
    ("koukedrop", "KoukeDrop"),
    ("recent", "最近使用"),
    ("home", ""),
    ("desktop", "桌面"),
    ("documents", "文件"),
    ("downloads", "下載"),
    ("applications", appimage::FOLDER_TITLE),
    ("pictures", "圖片"),
    ("music", "音樂"),
    ("videos", "影片"),
    ("trash", "垃圾桶"),
    ("drives", "裝置"),
    ("network", "網路"),
    ("servers", "伺服器"),
    ("tags", "標籤"),
];

/// The key in `ITEMS` of a place above the bookmarks.
fn place_key(location: &Location) -> Option<&'static str> {
    let file = match location {
        Location::Recent => return Some("recent"),
        Location::Folder(file) => file,
        Location::Tag(_) => return None,
    };
    if file.equal(&trash()) {
        return Some("trash");
    }
    if file.equal(&appimage::folder()) {
        return Some("applications");
    }
    let path = file.path()?;
    if path == browse::home() {
        return Some("home");
    }
    [
        (glib::UserDirectory::Desktop, "desktop"),
        (glib::UserDirectory::Documents, "documents"),
        (glib::UserDirectory::Downloads, "downloads"),
        (glib::UserDirectory::Pictures, "pictures"),
        (glib::UserDirectory::Music, "music"),
        (glib::UserDirectory::Videos, "videos"),
    ]
    .into_iter()
    .find(|(dir, _)| glib::user_special_dir(*dir).as_deref() == Some(path.as_path()))
    .map(|(_, key)| key)
}

/// The key in `ITEMS` of a section below the bookmarks.
fn section_key(title: &str) -> Option<&'static str> {
    match title {
        "裝置" => Some("drives"),
        "網路" => Some("network"),
        "伺服器" => Some("servers"),
        "標籤" => Some("tags"),
        _ => None,
    }
}

/// What the sidebar leaves out and which of its sections are folded, kept apart from the
/// window's own settings, which each window writes whole.
#[derive(Default, PartialEq, Debug)]
pub struct Shown {
    /// Keys of `ITEMS`.
    pub hidden: Vec<String>,
    /// Titles of sections.
    pub folded: Vec<String>,
}

impl Shown {
    fn path() -> PathBuf {
        glib::user_config_dir().join("nekoland/files-sidebar.ini")
    }

    pub fn load() -> Shown {
        let file = glib::KeyFile::new();
        if file.load_from_file(Self::path(), glib::KeyFileFlags::NONE).is_err() {
            return Shown::default();
        }
        let list = |key: &str| {
            file.string_list("sidebar", key)
                .map(|items| items.iter().map(ToString::to_string).filter(|i| !i.is_empty()).collect())
                .unwrap_or_default()
        };
        Shown { hidden: list("hidden"), folded: list("folded") }
    }

    pub fn save(&self) {
        let file = glib::KeyFile::new();
        // KeyFile's own list form, which `string_list` reads.
        file.set_string("sidebar", "hidden", &self.hidden.join(";"));
        file.set_string("sidebar", "folded", &self.folded.join(";"));
        let path = Self::path();
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .map_err(|err| err.to_string())
            .and_then(|()| file.save_to_file(&path).map_err(|err| err.to_string()));
        if let Err(err) = written {
            eprintln!("nekoland-files: cannot save {}: {err}", path.display());
        }
    }

    pub fn hides(&self, key: &str) -> bool {
        self.hidden.iter().any(|k| k == key)
    }

    fn folds(&self, title: &str) -> bool {
        self.folded.iter().any(|t| t == title)
    }

    /// `list` with `item` in it or out of it.
    pub fn set(list: &mut Vec<String>, item: &str, on: bool) {
        list.retain(|i| i != item);
        if on {
            list.push(item.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_goes_in_once_and_comes_out() {
        let mut list = vec!["tags".to_string()];
        Shown::set(&mut list, "recent", true);
        Shown::set(&mut list, "recent", true);
        assert_eq!(list, ["tags", "recent"]);
        Shown::set(&mut list, "tags", false);
        assert_eq!(list, ["recent"]);
        assert_eq!(section_key("網路"), Some("network"));
        assert_eq!(section_key("書籤"), None);
        assert_eq!(place_key(&Location::Recent), Some("recent"));
        assert_eq!(place_key(&Location::Folder(trash())), Some("trash"));
        assert_eq!(place_key(&Location::Folder(gio::File::for_path(browse::home()))), Some("home"));
    }
}

/// Every window's sidebar filled again, after what it shows changed.
pub fn refresh_all() {
    let windows = crate::WINDOWS.with_borrow(Vec::clone);
    for win in windows {
        if let Some(sidebar) = win.sidebar.borrow().as_ref() {
            sidebar.fill();
        }
    }
}

/// Folds a section, or unfolds it, in every window.
fn fold(title: &str) {
    let mut shown = Shown::load();
    let folded = !shown.folds(title);
    Shown::set(&mut shown.folded, title, folded);
    shown.save();
    refresh_all();
}

/// A section's heading, with the button that folds it, shown while the pointer is over it, as
/// the Finder's are.
fn heading(title: &'static str, folded: bool) -> gtk::Widget {
    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["caption", "dim-label"])
        .build();
    let toggle = gtk::Button::builder()
        .icon_name(if folded { "pan-end-symbolic" } else { "pan-down-symbolic" })
        .tooltip_text(if folded { "顯示" } else { "隱藏" })
        .css_classes(["flat", "circular", "nf-fold"])
        .valign(gtk::Align::Center)
        .build();
    toggle.connect_clicked(move |_| fold(title));
    let heading = gtk::Box::builder()
        .css_classes(["nf-heading"])
        .margin_top(EDGE)
        .margin_start(GAP)
        .margin_bottom(GAP / 2)
        .build();
    heading.append(&label);
    heading.append(&toggle);
    heading.upcast()
}

#[derive(Clone)]
enum Target {
    /// What carries a folded section's heading, and goes nowhere.
    Nothing,
    /// A file or an application among the bookmarks.
    Open(gio::File),
    Go(Where),
    /// A drive not mounted yet: clicking it mounts it.
    Volume(gio::Volume),
    /// A Hamasen server not mounted yet: clicking mounts it.
    Hamasen(Server),
    /// KoukeDrop, which opens in its own window rather than in the tab.
    KoukeDrop,
}

pub struct Sidebar {
    win: Weak<Window>,
    pub root: gtk::ScrolledWindow,
    list: gtk::ListBox,
    targets: RefCell<Vec<Target>>,
    bookmarks: RefCell<Vec<gio::File>>,
    /// The bookmarks that are files or applications, which open rather than take a drop.
    items: RefCell<Vec<gio::File>>,
    here: RefCell<Option<Where>>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    /// Held, as GIO lets the volume monitor and its signals go with its last holder.
    volumes: gio::VolumeMonitor,
    refilling: Cell<bool>,
    rings: RefCell<Vec<Ring>>,
    /// The Hamasen server clicked while not mounted, opened once it is.
    opening: RefCell<Option<String>>,
}

/// A drive's ring, which takes its eject button's place while something is copied or moved
/// onto it.
struct Ring {
    root: PathBuf,
    /// The files rclone still has to upload, when it serves the folder.
    uploads: gtk::Label,
    eject: Option<gtk::Button>,
    area: gtk::DrawingArea,
    done: Rc<Cell<f64>>,
}

impl Sidebar {
    pub fn new(win: &Rc<Window>) -> Rc<Sidebar> {
        if let Err(err) = std::fs::create_dir_all(appimage::directory()) {
            eprintln!("nekoland-files: cannot create the Applications folder: {err}");
        }
        let list = gtk::ListBox::builder()
            .css_classes(["navigation-sidebar"])
            .margin_top(GAP)
            .margin_bottom(EDGE)
            .margin_start(GAP)
            .margin_end(GAP)
            .build();
        let root = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        let sidebar = Rc::new(Sidebar {
            win: Rc::downgrade(win),
            root,
            list,
            targets: RefCell::new(Vec::new()),
            bookmarks: RefCell::new(Vec::new()),
            items: RefCell::new(Vec::new()),
            here: RefCell::new(None),
            monitors: RefCell::new(Vec::new()),
            volumes: gio::VolumeMonitor::get(),
            refilling: Cell::new(false),
            rings: RefCell::new(Vec::new()),
            opening: RefCell::new(None),
        });
        sidebar
            .list
            .connect_row_activated(on!(&sidebar, |s, _l, row| s.activate(row.index() as usize)));
        // The row chosen is where the tab is and no other: the focus going down the list, by
        // the keys or as the window crosses a width of its layout, chose each row it came to.
        sidebar.list.connect_row_selected(on!(&sidebar, |s, _l, _row| {
            let here = s.here.borrow().clone();
            if let Some(here) = here {
                s.sync(&here);
            }
        }));
        let monitor = &sidebar.volumes;
        monitor.connect_mount_added(on!(&sidebar, |s, _m, _x| s.refresh_places()));
        monitor.connect_mount_removed(on!(&sidebar, |s, _m, _x| s.refresh_places()));
        monitor.connect_mount_changed(on!(&sidebar, |s, _m, _x| s.refresh_places()));
        monitor.connect_volume_added(on!(&sidebar, |s, _m, _x| s.fill()));
        monitor.connect_volume_removed(on!(&sidebar, |s, _m, _x| s.fill()));
        // The bookmarks file, the servers and the trash change from elsewhere too.
        let watched = [
            gio::File::for_path(crate::browse::bookmarks_path())
                .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE),
            gio::File::for_path(crate::browse::hamasen_servers_path())
                .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE),
            trash().monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE),
        ];
        for monitor in watched.into_iter().flatten() {
            monitor.connect_changed(on!(&sidebar, |s, _m, _a, _b, _e| s.refresh_places()));
            sidebar.monitors.borrow_mut().push(monitor);
        }
        // Dropped on no folder of the sidebar: kept last among its bookmarks.
        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
        drop.set_types(&[gdk::FileList::static_type(), BookmarkDrag::static_type()]);
        let weak = Rc::downgrade(&sidebar);
        drop.connect_drop(move |_, value, _, _| weak.upgrade().is_some_and(|s| s.place(value, None)));
        sidebar.root.add_controller(drop);
        let weak = Rc::downgrade(&sidebar);
        ops::watch_transfers(move || weak.upgrade().map(|s| s.show_transfers()).is_some());
        sidebar.refresh_places();
        sidebar
    }

    fn show_transfers(&self) {
        for ring in self.rings.borrow().iter() {
            let running = ops::transfer_into(&ring.root);
            let uploads = hamasen::uploads_into(&ring.root);
            ring.uploads.set_visible(uploads > 0);
            ring.uploads.set_label(&format!("上傳中 {uploads}"));
            ring.area.set_visible(running.is_some());
            if let Some(eject) = &ring.eject {
                eject.set_visible(running.is_none());
            }
            if let Some(fraction) = running {
                ring.done.set(fraction);
                ring.area.queue_draw();
            }
        }
    }

    pub fn refresh_places(self: &Rc<Self>) {
        BOOKMARKS.with(|bookmarks| bookmarks.reload(refresh_all));
        self.fill();
    }

    fn fill(self: &Rc<Self>) {
        // Signals arrive in bursts as a drive mounts; one refill for them.
        if self.refilling.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.refilling.set(false);
                sidebar.refill();
            }
        });
    }

    fn refill(self: &Rc<Self>) {
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        self.rings.borrow_mut().clear();
        let mut targets = Vec::new();
        let mut headers: Vec<(i32, &'static str)> = Vec::new();
        let mut bookmarks = Vec::new();
        let mut items = Vec::new();
        let shown = Shown::load();
        let sections = BOOKMARKS.with(|bookmarks| places(bookmarks));
        let weak = Rc::downgrade(self);
        browse::ask_trash(move || {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.fill();
            }
        });
        let servers = browse::hamasen_servers();
        for (title, section) in sections {
            if title.and_then(section_key).is_some_and(|key| shown.hides(key)) {
                continue;
            }
            match title {
                None => self.add_places(section, &shown, &mut targets, &mut headers),
                Some("書籤") => {
                    // Folded, they are still bookmarks, which stay where they are.
                    for place in &section {
                        if let Location::Folder(file) = &place.location {
                            bookmarks.push(file.clone());
                        }
                    }
                    if section.is_empty() || !self.open_section("書籤", &shown, &mut targets, &mut headers) {
                        continue;
                    }
                    for place in section {
                        if let Location::Folder(file) = place.location {
                            let to = Where::Folder(file.clone());
                            self.add_row(&place.icon, &place.label, None, &to);
                            targets.push(if place.opens {
                                items.push(file.clone());
                                Target::Open(file)
                            } else {
                                Target::Go(to)
                            });
                        }
                    }
                }
                Some("伺服器") => self.add_servers(section, &servers, &shown, &mut targets, &mut headers),
                Some(title) => {
                    if section.is_empty() || !self.open_section(title, &shown, &mut targets, &mut headers) {
                        continue;
                    }
                    for place in section {
                        if let Some(volume) = place.volume {
                            self.add_plain_row(&place.icon, &place.label);
                            targets.push(Target::Volume(volume));
                            continue;
                        }
                        let Location::Folder(file) = place.location else {
                            continue;
                        };
                        let to = Where::Folder(file);
                        self.add_row(&place.icon, &place.label, place.mount.as_ref(), &to);
                        targets.push(Target::Go(to));
                    }
                }
            }
        }
        let tagged = !shown.hides("tags") && self.open_section("標籤", &shown, &mut targets, &mut headers);
        // All seven, as the Finder's sidebar shows them by default.
        for (tag, _) in tags::TAGS.iter().filter(|_| tagged) {
            let line = row_line();
            // In an icon's width, so the dot and name line up with the rows above.
            let slot = gtk::CenterBox::builder().width_request(16).build();
            slot.set_center_widget(Some(&tags::dot(tag)));
            line.append(&slot);
            line.append(&row_label(tag));
            self.list.append(&line);
            targets.push(Target::Go(Where::Tag(tag.to_string())));
        }
        let folded = shown.folded;
        self.list.set_header_func(move |row, _| {
            let title = headers
                .iter()
                .find(|(index, _)| *index == row.index())
                .map(|(_, t)| *t);
            row.set_header(title.map(|title| heading(title, folded.iter().any(|f| f == title))).as_ref());
        });
        *self.targets.borrow_mut() = targets;
        *self.bookmarks.borrow_mut() = bookmarks;
        *self.items.borrow_mut() = items;
        self.show_transfers();
        let here = self.here.borrow().clone();
        if let Some(here) = here {
            self.sync(&here);
        }
    }

    /// The places' section: recent files above its heading, then the home folders and the trash.
    fn add_places(
        self: &Rc<Self>,
        mut section: Vec<browse::Place>,
        shown: &Shown,
        targets: &mut Vec<Target>,
        headers: &mut Vec<(i32, &'static str)>,
    ) {
        // KoukeDrop first, where the Finder has AirDrop, and Recent under it above the places'
        // heading.
        if !shown.hides("koukedrop") {
            self.add_koukedrop_row();
            targets.push(Target::KoukeDrop);
        }
        let after_downloads = section
            .iter()
            .position(|place| place_key(&place.location) == Some("downloads"))
            .map_or_else(|| section.len().saturating_sub(1), |index| index + 1);
        section.insert(
            after_downloads,
            browse::Place {
                icon: gio::ThemedIcon::new(appimage::FOLDER_ICON).upcast(),
                label: appimage::FOLDER_TITLE.into(),
                location: Location::Folder(appimage::folder()),
                mount: None,
                hamasen: None,
                volume: None,
                opens: false,
            },
        );
        let mut headed = false;
        for place in section {
            if place_key(&place.location).is_some_and(|key| shown.hides(key)) {
                continue;
            }
            if !matches!(place.location, Location::Recent) {
                if !headed {
                    headed = true;
                    self.open_section("位置", shown, targets, headers);
                }
                if shown.folds("位置") {
                    continue;
                }
            }
            let to = match place.location {
                Location::Recent => Where::Recent,
                Location::Folder(file) => Where::Folder(file),
                Location::Tag(tag) => Where::Tag(tag),
            };
            self.add_row(&place.icon, &place.label, None, &to);
            targets.push(Target::Go(to));
        }
    }

    /// The servers' section: each server mounted, or a row that connects it while it is not.
    fn add_servers(
        self: &Rc<Self>,
        section: Vec<browse::Place>,
        servers: &[Server],
        shown: &Shown,
        targets: &mut Vec<Target>,
        headers: &mut Vec<(i32, &'static str)>,
    ) {
        if section.is_empty() || !self.open_section("伺服器", shown, targets, headers) {
            return;
        }
        for place in section {
            let (Location::Folder(file), Some(id)) = (place.location, place.hamasen) else {
                continue;
            };
            let Some(server) = servers.iter().find(|s| s.id == id) else {
                continue;
            };
            if place.mount.is_none() {
                let line = self.add_plain_row(&place.icon, &place.label);
                if hamasen::connecting(&id) {
                    line.append(&gtk::Spinner::builder().spinning(true).build());
                    let cancel = gtk::Button::builder()
                        .icon_name("process-stop-symbolic")
                        .tooltip_text("取消")
                        .css_classes(["flat", "circular", "nf-eject"])
                        .valign(gtk::Align::Center)
                        .build();
                    cancel.connect_clicked(move |_| hamasen::cancel(&id));
                    line.append(&cancel);
                }
                self.add_server_menu(server);
                targets.push(Target::Hamasen(server.clone()));
                continue;
            }
            let to = Where::Folder(file);
            self.add_row(&place.icon, &place.label, place.mount.as_ref(), &to);
            self.add_server_menu(server);
            if self.opening.borrow().as_ref() == Some(&id) {
                self.opening.take();
                if let Some(pane) = self.win.upgrade().and_then(|w| w.pane()) {
                    pane.go(to.clone(), true);
                }
            }
            targets.push(Target::Go(to));
        }
    }


    /// A row that goes somewhere: taking drops when it is a folder, with its drive's eject
    /// button, and its own menu when it is a bookmark.
    fn add_row(self: &Rc<Self>, icon: &gio::Icon, label: &str, mount: Option<&gio::Mount>, to: &Where) {
        let line = row_line();
        line.append(&gtk::Image::from_gicon(icon));
        line.append(&row_label(label));
        let uploads = gtk::Label::builder()
            .css_classes(["caption", "dim-label"])
            .visible(false)
            .build();
        line.append(&uploads);
        let eject = mount.filter(|m| m.can_eject() || m.can_unmount()).map(|mount| {
            let eject = gtk::Button::builder()
                .icon_name("media-eject-symbolic")
                .tooltip_text("退出")
                .css_classes(["flat", "circular", "nf-eject"])
                .valign(gtk::Align::Center)
                .build();
            let (mount, win) = (mount.clone(), self.win.clone());
            eject.connect_clicked(move |_| eject_mount(&win, &mount));
            line.append(&eject);
            eject
        });
        if let Some(root) = mount.and_then(|m| m.root().path()) {
            let (area, done) = progress_ring();
            line.append(&area);
            self.rings.borrow_mut().push(Ring {
                root,
                uploads,
                eject,
                area,
                done,
            });
        }
        self.list.append(&line);
        let Some(row) = line.parent() else { return };
        if let Where::Folder(folder) = to {
            // Mapping the network browser to a local path would start discovery and wait for it.
            if folder.uri_scheme().as_deref() != Some("network") && folder.path().is_some() {
                let (drop, edge) = self.folder_drop(folder, &row);
                self.add_bookmark_drag(folder, &row);
                let (to, win, near) = (to.clone(), self.win.clone(), edge);
                crate::pane::spring(
                    &drop,
                    &row,
                    move || near.get().is_none().then(|| to.clone()),
                    move |to| {
                        if let Some(pane) = win.upgrade().and_then(|w| w.pane()) {
                            pane.go(to, true);
                        }
                    },
                );
                row.add_controller(drop);
            }
            // A bookmark's menu takes it off the sidebar.
            let folder = folder.clone();
            let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
            let (weak, row_weak) = (Rc::downgrade(self), row.downgrade());
            click.connect_pressed(move |_, _, x, y| {
                let (Some(sidebar), Some(row)) = (weak.upgrade(), row_weak.upgrade()) else {
                    return;
                };
                if sidebar.bookmarks.borrow().iter().any(|b| b.equal(&folder)) {
                    sidebar.bookmark_menu(&row, &folder, x, y);
                }
            });
            row.add_controller(click);
        }
    }

    /// What a folder's row takes: drops into the folder, or between bookmarks over a bookmark's
    /// edges; with where between them a drop is headed.
    fn folder_drop(self: &Rc<Self>, folder: &gio::File, row: &gtk::Widget) -> (gtk::DropTarget, Rc<Cell<Option<Edge>>>) {
        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY | gdk::DragAction::MOVE);
        drop.set_types(&[gdk::FileList::static_type(), BookmarkDrag::static_type()]);
        let edge: Rc<Cell<Option<Edge>>> = Rc::default();
        {
            let (weak, folder, edge, row) = (Rc::downgrade(self), folder.clone(), edge.clone(), row.downgrade());
            drop.connect_motion(move |target, _, y| {
                let (Some(sidebar), Some(row)) = (weak.upgrade(), row.upgrade()) else {
                    return gdk::DragAction::empty();
                };
                let is_bookmark = sidebar.bookmarks.borrow().iter().any(|b| b.equal(&folder));
                let opens = sidebar.items.borrow().iter().any(|b| b.equal(&folder));
                let reordering = target.current_drop().is_some_and(|drop| is_reorder(&drop));
                let height = f64::from(row.height().max(1));
                // Over a bookmark's top or bottom, or anywhere on it for a bookmark
                // being moved or one that is a file, goes between bookmarks; the rest
                // of it, into the folder.
                let between = reordering || opens;
                let near = match y / height {
                    at if at < EDGE_SHARE || (between && at < 0.5) => Some(Edge::Above),
                    _ if between => Some(Edge::Below),
                    at if at > 1.0 - EDGE_SHARE => Some(Edge::Below),
                    _ => None,
                }
                .filter(|_| is_bookmark);
                edge.set(near);
                row.remove_css_class("nf-insert-above");
                row.remove_css_class("nf-insert-below");
                match near {
                    Some(Edge::Above) => row.add_css_class("nf-insert-above"),
                    Some(Edge::Below) => row.add_css_class("nf-insert-below"),
                    None => {}
                }
                match (near, reordering) {
                    (Some(_), _) => gdk::DragAction::COPY,
                    (None, true) => gdk::DragAction::empty(),
                    (None, false) => ops::folder_drop_action(target, Some(&folder)),
                }
            });
        }
        {
            let (edge, row) = (edge.clone(), row.downgrade());
            drop.connect_leave(move |_| {
                edge.set(None);
                if let Some(row) = row.upgrade() {
                    row.remove_css_class("nf-insert-above");
                    row.remove_css_class("nf-insert-below");
                }
            });
        }
        {
            let (weak, into, edge) = (Rc::downgrade(self), folder.clone(), edge.clone());
            drop.connect_drop(move |target, value, _, _| {
                let Some(sidebar) = weak.upgrade() else { return false };
                match edge.take() {
                    Some(at) => {
                        // The bookmark after where it goes, as a bookmark goes before one.
                        let before = match at {
                            Edge::Above => Some(into.clone()),
                            Edge::Below => {
                                let bookmarks = sidebar.bookmarks.borrow();
                                let here = bookmarks.iter().position(|b| b.equal(&into));
                                here.and_then(|i| bookmarks.get(i + 1)).cloned()
                            }
                        };
                        sidebar.place(value, before.as_ref())
                    }
                    None => {
                        let (Ok(list), Some(win)) = (value.get::<gdk::FileList>(), sidebar.win.upgrade()) else {
                            return false;
                        };
                        ops::drop_into(&win, &list.files(), &into, target)
                    }
                }
            });
        }
        (drop, edge)
    }

    /// A bookmark: dragged to another place among them, or out of the sidebar to take it off, as
    /// the Finder's are.
    fn add_bookmark_drag(self: &Rc<Self>, folder: &gio::File, row: &gtk::Widget) {
        let source = gtk::DragSource::builder().actions(gdk::DragAction::COPY).build();
        // How many folders the Dock kept as the drag began: one more after it, and the
        // Dock took the bookmark, which then stays.
        let docked = Rc::new(Cell::new(0));
        {
            let (weak, folder, row, docked) = (Rc::downgrade(self), folder.clone(), row.downgrade(), docked.clone());
            source.connect_prepare(move |source, x, y| {
                let (sidebar, row) = (weak.upgrade()?, row.upgrade()?);
                if !sidebar.bookmarks.borrow().iter().any(|b| b.equal(&folder)) {
                    return None;
                }
                docked.set(dock_folders());
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), x as i32, y as i32);
                // The folder, for the Dock, under a type only it and the sidebar read.
                let uri = format!("{}\r\n", folder.uri());
                Some(gdk::ContentProvider::new_union(&[
                    gdk::ContentProvider::for_value(&BookmarkDrag(folder.clone()).to_value()),
                    gdk::ContentProvider::for_bytes(BOOKMARK_MIME, &glib::Bytes::from_owned(uri.into_bytes())),
                    gdk::ContentProvider::for_bytes(VANISHES_MIME, &glib::Bytes::from_static(b"")),
                ]))
            });
        }
        {
            let (win, folder) = (self.win.clone(), folder.clone());
            // Nothing but the sidebar takes a bookmark, so a drag let go elsewhere is
            // cancelled; Wayland says so as an error, never as no target.
            source.connect_drag_cancel(move |_, _, reason| {
                if reason != gdk::DragCancelReason::UserCancelled && dock_folders() <= docked.get() {
                    if let Some(win) = win.upgrade() {
                        ops::remove_bookmark(&win, &folder);
                    }
                }
                false
            });
        }
        row.add_controller(source);
    }

    /// Puts what a drop between bookmarks brought before `before`: a bookmark moved, or the
    /// folders, files and applications dropped added there, as the Finder takes them.
    fn place(&self, value: &glib::Value, before: Option<&gio::File>) -> bool {
        let Some(win) = self.win.upgrade() else { return false };
        if let Ok(list) = value.get::<gdk::FileList>() {
            // Only what is on this computer, which the sidebar shows.
            let kept: Vec<gio::File> = list.files().into_iter().filter(|file| file.path().is_some()).collect();
            for file in &kept {
                ops::place_bookmark(&win, file, before);
            }
            return !kept.is_empty();
        }
        let Ok(BookmarkDrag(moved)) = value.get::<BookmarkDrag>() else {
            return false;
        };
        ops::place_bookmark(&win, &moved, before);
        true
    }

    /// Heads a section with `title`; folded, a row with nothing in it carries the heading and
    /// false is returned, for the section's rows to be left out.
    fn open_section(
        &self,
        title: &'static str,
        shown: &Shown,
        targets: &mut Vec<Target>,
        headers: &mut Vec<(i32, &'static str)>,
    ) -> bool {
        headers.push((targets.len() as i32, title));
        if !shown.folds(title) {
            return true;
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        self.list.append(&line);
        if let Some(row) = line.parent().and_downcast::<gtk::ListBoxRow>() {
            row.set_activatable(false);
            row.set_selectable(false);
            row.set_can_focus(false);
            row.add_css_class("nf-folded");
        }
        targets.push(Target::Nothing);
        false
    }

    /// KoukeDrop's row: files dropped on it go to its share sheet, as dropping on the Finder's
    /// AirDrop opens it with them.
    fn add_koukedrop_row(&self) {
        let icon = gio::ThemedIcon::new("koukedrop-symbolic").upcast::<gio::Icon>();
        let line = self.add_plain_row(&icon, "KoukeDrop");
        let Some(row) = line.parent() else { return };
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let win = self.win.clone();
        drop.connect_drop(move |_, value, _, _| {
            let (Some(win), Ok(list)) = (win.upgrade(), value.get::<gdk::FileList>()) else {
                return false;
            };
            let files: Vec<gio::File> = list.files().into_iter().filter(|file| file.path().is_some()).collect();
            if !files.is_empty() {
                ops::koukedrop(&win, &files);
            }
            !files.is_empty()
        });
        row.add_controller(drop);
    }

    fn add_plain_row(&self, icon: &gio::Icon, label: &str) -> gtk::Box {
        let line = row_line();
        line.append(&gtk::Image::from_gicon(icon));
        line.append(&row_label(label));
        self.list.append(&line);
        line
    }

    /// The menu of the row just added for a server: changing it or taking it off the list.
    fn add_server_menu(&self, server: &Server) {
        let Some(row) = self.list.last_child() else { return };
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (win, server, row_weak) = (self.win.clone(), server.clone(), row.downgrade());
        click.connect_pressed(move |_, _, x, y| {
            let Some(row) = row_weak.upgrade() else { return };
            let (edit_win, edited) = (win.clone(), server.clone());
            let (delete_win, deleted) = (win.clone(), server.clone());
            let items: Vec<(&str, Box<dyn Fn()>)> = vec![
                (
                    "編輯",
                    Box::new(move || {
                        if let Some(win) = edit_win.upgrade() {
                            hamasen::edit(&win, Some(&edited));
                        }
                    }),
                ),
                (
                    "刪除",
                    Box::new(move || {
                        if let Some(win) = delete_win.upgrade() {
                            hamasen::delete(&win, deleted.clone());
                        }
                    }),
                ),
            ];
            row_menu(&row, x, y, items);
        });
        row.add_controller(click);
    }

    fn bookmark_menu(self: &Rc<Self>, row: &gtk::Widget, folder: &gio::File, x: f64, y: f64) {
        let (win, folder) = (self.win.clone(), folder.clone());
        let remove: Box<dyn Fn()> = Box::new(move || {
            if let Some(win) = win.upgrade() {
                ops::remove_bookmark(&win, &folder);
            }
        });
        row_menu(row, x, y, vec![("從側欄移除", remove)]);
    }

    fn activate(self: &Rc<Self>, index: usize) {
        let Some(target) = self.targets.borrow().get(index).cloned() else {
            return;
        };
        let Some(win) = self.win.upgrade() else { return };
        match target {
            Target::Nothing => {}
            // Its own window; the row chosen stays the tab's, as `connect_row_selected` keeps it.
            Target::KoukeDrop => ops::koukedrop(&win, &[]),
            Target::Open(file) => open_item(&win, &file),
            Target::Go(to) => {
                if let Some(pane) = win.pane() {
                    pane.go(to, true);
                    pane.focus_content();
                }
            }
            Target::Hamasen(server) => {
                if hamasen::connecting(&server.id) {
                    return;
                }
                self.opening.replace(Some(server.id.clone()));
                let mounting = hamasen::mount(&server, Some(win.window.clone().upcast()));
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    let mounted = mounting.await;
                    let Some(sidebar) = weak.upgrade() else { return };
                    // Cancelled or dismissed, it is not opened when mounted later.
                    if !hamasen::is_mounted(&server) {
                        sidebar.opening.take();
                    }
                    if let Err(why) = mounted {
                        if let Some(win) = sidebar.win.upgrade() {
                            win.alert(&format!("無法掛載「{}」", server.name), Some(&why));
                        }
                    }
                    sidebar.fill();
                });
                // Shows it connecting.
                self.fill();
            }
            Target::Volume(volume) => {
                let operation = gtk::MountOperation::new(Some(&win.window));
                let weak = Rc::downgrade(&win);
                let kept = volume.clone();
                volume.mount(
                    gio::MountMountFlags::NONE,
                    Some(&operation),
                    gio::Cancellable::NONE,
                    move |mounted| {
                        let Some(win) = weak.upgrade() else { return };
                        match mounted {
                            Ok(()) => {
                                if let (Some(mount), Some(pane)) = (kept.get_mount(), win.pane()) {
                                    pane.go(Where::Folder(mount.root()), true);
                                }
                            }
                            Err(err) if err.matches(gio::IOErrorEnum::FailedHandled) => {}
                            Err(err) => {
                                win.alert(&format!("無法掛載「{}」", kept.name()), Some(err.message()))
                            }
                        }
                    },
                );
            }
        }
    }

    /// Chooses the row of where the tab is, or none.
    pub fn sync(&self, here: &Where) {
        self.here.replace(Some(here.clone()));
        let index = self
            .targets
            .borrow()
            .iter()
            .position(|t| matches!(t, Target::Go(to) if to == here));
        match index.and_then(|i| self.list.row_at_index(i as i32)) {
            Some(row) => self.list.select_row(Some(&row)),
            None => self.list.unselect_all(),
        }
    }
}

/// Opens a file kept in the sidebar, or starts the application it is.
fn open_item(win: &Rc<Window>, file: &gio::File) {
    let context = gtk::prelude::WidgetExt::display(&win.window).app_launch_context();
    let app = file.path().as_deref().and_then(crate::browse::kept_app);
    let opened = match &app {
        Some(app) => app.launch(&[], Some(&context)),
        None => {
            gtk::RecentManager::default().add_item(&file.uri());
            gio::AppInfo::launch_default_for_uri(&file.uri(), Some(&context))
        }
    };
    if let Err(err) = opened {
        let name = app.map_or_else(
            || file.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_default(),
            |app| app.display_name().into(),
        );
        win.alert(&format!("無法打開「{name}」"), Some(err.message()));
    }
}

/// A pie, filled in ink as far as the work is, on the line colour.
fn progress_ring() -> (gtk::DrawingArea, Rc<Cell<f64>>) {
    let done = Rc::new(Cell::new(0.0));
    let ring = gtk::DrawingArea::builder()
        .content_width(14)
        .content_height(14)
        .valign(gtk::Align::Center)
        .margin_end(GAP / 2)
        .visible(false)
        .build();
    let fraction = done.clone();
    ring.set_draw_func(move |ring, cr, width, height| {
        let ink = ring.color();
        let (x, y) = (width as f64 / 2.0, height as f64 / 2.0);
        let radius = x.min(y);
        let start = -std::f64::consts::FRAC_PI_2;
        cr.set_source_rgba(
            ink.red().into(),
            ink.green().into(),
            ink.blue().into(),
            ink.alpha() as f64 * 0.18,
        );
        cr.arc(x, y, radius, 0.0, std::f64::consts::TAU);
        // A failed fill leaves the ring blank, with nothing better to show.
        let _ = cr.fill();
        cr.set_source_rgba(
            ink.red().into(),
            ink.green().into(),
            ink.blue().into(),
            ink.alpha().into(),
        );
        cr.move_to(x, y);
        cr.arc(
            x,
            y,
            radius,
            start,
            start + std::f64::consts::TAU * fraction.get(),
        );
        cr.close_path();
        let _ = cr.fill();
    });
    (ring, done)
}

fn row_line() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, GAP)
}

fn row_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build()
}

/// A menu at a point of a row, each item a button that closes it.
fn row_menu(row: &gtk::Widget, x: f64, y: f64, items: Vec<(&str, Box<dyn Fn()>)>) {
    let popover = gtk::Popover::builder().has_arrow(false).build();
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for (label, run) in items {
        let button = gtk::Button::builder().label(label).css_classes(["flat"]).build();
        button.connect_clicked(glib::clone!(
            #[weak]
            popover,
            move |_| {
                popover.popdown();
                run();
            }
        ));
        column.append(&button);
    }
    popover.set_child(Some(&column));
    popover.set_parent(row);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
}

fn eject_mount(win: &Weak<Window>, mount: &gio::Mount) {
    let Some(window) = win.upgrade() else { return };
    // A folder rclone serves waits for the uploads still on their way, and loses its
    // bookmark with it.
    let all = [mount.clone()];
    let server = browse::hamasen_servers().into_iter().find(|s| s.mount(&all).is_some());
    if let Some(server) = server.clone().filter(|s| !s.gvfs) {
        hamasen::unmount(&window, server);
        return;
    }
    let id = server.map(|s| s.id);
    if let Some(id) = &id {
        hamasen::releasing(id, true);
    }
    let operation = gtk::MountOperation::new(Some(&window.window));
    let (win, name) = (win.clone(), mount.name());
    let done = move |result: Result<(), glib::Error>| {
        if let (Err(_), Some(id)) = (&result, &id) {
            hamasen::releasing(id, false);
        }
        if let (Err(err), Some(win)) = (result, win.upgrade()) {
            if !err.matches(gio::IOErrorEnum::FailedHandled) {
                win.alert(&format!("無法退出「{name}」"), Some(err.message()));
            }
        }
    };
    if mount.can_eject() {
        mount.eject_with_operation(
            gio::MountUnmountFlags::NONE,
            Some(&operation),
            gio::Cancellable::NONE,
            done,
        );
    } else {
        mount.unmount_with_operation(
            gio::MountUnmountFlags::NONE,
            Some(&operation),
            gio::Cancellable::NONE,
            done,
        );
    }
}
