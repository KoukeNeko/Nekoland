//! What the windows that browse files share: the file chooser, the file manager and the
//! window that copies and moves. One padding for all of them, the sidebar's places, and
//! how a date or a free name is said.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};

use gtk::prelude::*;
use gtk::{gio, glib};

/// One padding for every window that browses files: their edges and around each bar, and
/// one gap between the controls in them.
pub const EDGE: i32 = 12;
pub const GAP: i32 = 8;

/// Set for nekoland-fileop, it writes `<done> <total>` bytes on stdout as it works, for the
/// sidebar of Files that started it, and `PLACED <from> <to>` as URIs for each item it put
/// in a place nothing was in, for Files to undo.
pub const REPORT_PROGRESS: &str = "NEKOLAND_FILEOP_REPORT";
pub const PLACED: &str = "placed";

/// How many folders stay read and watched: every folder row a list shows is read ahead.
const KEPT_FOLDERS: usize = 32;
/// How long the folder before stays in view while the next one is read.
pub const READ_WAIT: Duration = Duration::from_millis(100);

pub fn home() -> PathBuf {
    glib::home_dir()
}

/// Bytes in a file, or in everything in a folder; links are not followed.
pub fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| size_of(&entry.path()))
                .sum()
        })
        .unwrap_or(0)
}

pub fn is_dir(info: &gio::FileInfo) -> bool {
    info.file_type() == gio::FileType::Directory
}

pub fn info_file(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file").and_downcast()
}

/// The lines of GTK's bookmarks file as (URI, label), for local folders only.
pub fn parse_bookmarks(text: &str) -> Vec<(String, Option<String>)> {
    text.lines()
        .filter(|line| line.starts_with("file://"))
        .map(|line| match line.split_once(' ') {
            Some((uri, label)) => (
                uri.to_owned(),
                Some(label.trim().to_owned()).filter(|l| !l.is_empty()),
            ),
            None => (line.trim().to_owned(), None),
        })
        .collect()
}

pub fn bookmarks_path() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0/bookmarks")
}

/// The bookmarks file's text, empty when there is none yet.
pub fn bookmarks_text(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        read => read,
    }
}

pub fn save_bookmarks(path: &Path, text: &str) -> std::io::Result<()> {
    common::atomic_write::write_atomic(path, text)
}

/// Where the servers GVfs has no backend for are mounted, each a FUSE folder rclone serves.
pub fn hamasen_root() -> PathBuf {
    home().join("Hamasen")
}

/// A mount of a server rather than of a drive: one by GVfs, or a folder rclone mounted.
pub fn is_server(mount: &gio::Mount) -> bool {
    let root = mount.root();
    !root.is_native() || root.path().is_some_and(|path| path.starts_with(hamasen_root()))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Mounted through GIO.
    Gvfs,
    /// An rclone remote signed in to in the browser.
    Oauth,
    /// An rclone remote the server's record describes in full.
    S3,
}

pub struct Protocol {
    pub label: &'static str,
    pub scheme: &'static str,
    pub port: u64,
    pub kind: Kind,
    pub rclone_type: &'static str,
}

/// The kinds of server Hamasen and Files set up, in the order they are offered.
pub const PROTOCOLS: [Protocol; 10] = [
    Protocol { label: "SFTP", scheme: "sftp", port: 22, kind: Kind::Gvfs, rclone_type: "" },
    Protocol { label: "FTP", scheme: "ftp", port: 21, kind: Kind::Gvfs, rclone_type: "" },
    Protocol { label: "SMB", scheme: "smb", port: 445, kind: Kind::Gvfs, rclone_type: "" },
    Protocol { label: "WebDAV", scheme: "dav", port: 80, kind: Kind::Gvfs, rclone_type: "" },
    Protocol { label: "WebDAV (HTTPS)", scheme: "davs", port: 443, kind: Kind::Gvfs, rclone_type: "" },
    Protocol { label: "NFS", scheme: "nfs", port: 2049, kind: Kind::Gvfs, rclone_type: "" },
    Protocol { label: "Google Drive", scheme: "gdrive", port: 0, kind: Kind::Oauth, rclone_type: "drive" },
    Protocol { label: "OneDrive", scheme: "onedrive", port: 0, kind: Kind::Oauth, rclone_type: "onedrive" },
    Protocol { label: "Dropbox", scheme: "dropbox", port: 0, kind: Kind::Oauth, rclone_type: "dropbox" },
    Protocol { label: "Amazon S3", scheme: "s3", port: 0, kind: Kind::S3, rclone_type: "s3" },
];

pub fn protocol(scheme: &str) -> Option<&'static Protocol> {
    PROTOCOLS.iter().find(|p| p.scheme == scheme)
}

/// A server set up in the list Files carries on from Hamasen.
#[derive(Clone)]
pub struct Server {
    pub id: String,
    pub name: String,
    /// The folder it opens on, once mounted.
    pub location: gio::File,
    /// GVfs mounts it, rather than rclone in a folder of its own.
    pub gvfs: bool,
    /// Everything Hamasen keeps of it, the fields neither program reads included.
    pub record: serde_json::Map<String, serde_json::Value>,
}

impl Server {
    pub fn mount(&self, mounts: &[gio::Mount]) -> Option<gio::Mount> {
        mounts
            .iter()
            .find(|mount| {
                let root = mount.root();
                if self.gvfs {
                    // GVfs mounts a host once, whichever folder on it a server opens on.
                    !root.is_native() && self.location.uri().starts_with(root.uri().as_str())
                } else {
                    root.equal(&self.location)
                }
            })
            .cloned()
    }

    pub fn field(&self, key: &str) -> &str {
        self.record.get(key).and_then(|v| v.as_str()).unwrap_or("")
    }

    pub fn protocol(&self) -> Option<&'static Protocol> {
        protocol(self.field("scheme"))
    }
}

/// Files keeps the list itself: in Hamasen's folder it went to the trash with Hamasen.
pub fn hamasen_servers_path() -> PathBuf {
    glib::user_config_dir().join("nekoland/servers.json")
}

/// The list as it is kept, Hamasen's own until Files first saves one; empty when there is
/// none yet.
pub fn hamasen_records() -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    let path = Some(hamasen_servers_path())
        .filter(|path| path.exists())
        .unwrap_or_else(|| glib::user_config_dir().join("hamasen/servers.json"));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))
}

/// The servers set up in Hamasen's list, in its order.
pub fn hamasen_servers() -> Vec<Server> {
    hamasen_records()
        .unwrap_or_else(|err| {
            eprintln!("nekoland: cannot read {err}");
            Vec::new()
        })
        .into_iter()
        .filter_map(hamasen_server)
        .collect()
}

/// A server as Hamasen keeps it: where it mounts it is its `server_uri` and `mount_path`.
pub fn hamasen_server(record: serde_json::Map<String, serde_json::Value>) -> Option<Server> {
    let field = |key: &str| record.get(key)?.as_str().filter(|value| !value.is_empty());
    let (id, name, scheme) = (
        field("id")?.to_owned(),
        field("name")?.to_owned(),
        field("scheme")?,
    );
    let Some(protocol) = protocol(scheme).filter(|p| p.kind == Kind::Gvfs) else {
        // The rest rclone mounts on a folder named after the server.
        let location = gio::File::for_path(hamasen_root().join(name.replace('/', "_")));
        return Some(Server { id, name, location, gvfs: false, record });
    };
    let user = field("user")
        .map(|user| format!("{}@", glib::Uri::escape_string(user, None, false)))
        .unwrap_or_default();
    let port = record
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .filter(|port| *port != 0 && *port != protocol.port)
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    let path = glib::Uri::escape_string(
        field("path").unwrap_or("").trim_start_matches('/'),
        Some("/"),
        false,
    );
    let host = field("host")?;
    let location = gio::File::for_uri(&format!("{scheme}://{user}{host}{port}/{path}"));
    Some(Server { id, name, location, gvfs: true, record })
}

/// When a file was changed, as short as it can be said: the time today or yesterday, the
/// day this year, the date before.
pub fn modified_label(when: &glib::DateTime, now: &glib::DateTime) -> String {
    let (year, month, day) = when.ymd();
    let time = format!("{:02}:{:02}", when.hour(), when.minute());
    if (year, month, day) == now.ymd() {
        format!("今天 {time}")
    } else if now
        .add_days(-1)
        .is_ok_and(|yesterday| yesterday.ymd() == (year, month, day))
    {
        format!("昨天 {time}")
    } else if year == now.year() {
        format!("{month}月{day}日")
    } else {
        format!("{year}年{month}月{day}日")
    }
}

/// A name in `path`'s folder no file has yet: `path` with a number before its extension,
/// counting up from 2, as Files and the Finder name a second copy.
// The count ends: a folder cannot hold a file for every number.
#[allow(clippy::maybe_infinite_iter)]
pub fn free_name(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = path.extension().map(|e| format!(".{}", e.to_string_lossy()));
    (2..)
        .map(|n| path.with_file_name(format!("{stem} {n}{}", extension.as_deref().unwrap_or(""))))
        .find(|candidate| std::fs::symlink_metadata(candidate).is_err())
        .expect("some number is free")
}

/// Whether a PNG has frames after its first, which gdk-pixbuf would leave out: an animated
/// one says so in an acTL chunk before its picture.
pub fn is_animated_png(bytes: &[u8]) -> bool {
    let mut rest = bytes.get(8..).unwrap_or_default();
    while let (Some(length), Some(kind)) = (rest.get(..4), rest.get(4..8)) {
        match kind {
            b"acTL" => return true,
            b"IDAT" => return false,
            _ => {}
        }
        let length = u32::from_be_bytes([length[0], length[1], length[2], length[3]]) as usize;
        rest = rest.get(12 + length..).unwrap_or_default();
    }
    false
}

/// Whether a TIFF has pages after its first, which gdk-pixbuf would leave out: its first
/// directory ends with where the next one is, or 0.
pub fn is_multipage_tiff(bytes: &[u8]) -> bool {
    next_tiff_page(bytes).is_some_and(|next| next != 0)
}

fn next_tiff_page(bytes: &[u8]) -> Option<u64> {
    let little = match bytes.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read = |at: u64, size: usize| -> Option<u64> {
        let at = usize::try_from(at).ok()?;
        let field = bytes.get(at..at.checked_add(size)?)?;
        let field = field.iter().enumerate();
        Some(field.fold(0, |n, (i, &b)| n | u64::from(b) << (8 * if little { i } else { size - 1 - i })))
    };
    // A BigTIFF's offsets and counts are 8 bytes, and each entry 20.
    let (offset, count, entry) = match read(2, 2)? {
        42 => (4, 2, 12),
        43 => (8, 8, 20),
        _ => return None,
    };
    let first = read(offset as u64, offset)?;
    let entries = read(first, count)?;
    let next = first.checked_add(count as u64)?.checked_add(entries.checked_mul(entry)?)?;
    read(next, offset)
}

#[derive(Clone, Debug)]
pub enum Location {
    Recent,
    Folder(gio::File),
    /// The files given a tag.
    Tag(String),
}

impl PartialEq for Location {
    fn eq(&self, other: &Location) -> bool {
        match (self, other) {
            (Location::Recent, Location::Recent) => true,
            (Location::Folder(a), Location::Folder(b)) => a.equal(b),
            (Location::Tag(a), Location::Tag(b)) => a == b,
            _ => false,
        }
    }
}

/// A sidebar place.
pub struct Place {
    pub icon: gio::Icon,
    pub label: String,
    pub location: Location,
    /// The drive's mount, for a place that is one.
    pub mount: Option<gio::Mount>,
    /// The id of the Hamasen server it is, mounted or not.
    pub hamasen: Option<String>,
    /// The drive plugged in but not mounted yet, which choosing the place mounts; it has no
    /// location until then.
    pub volume: Option<gio::Volume>,
    /// A file or an application kept among the bookmarks, which choosing opens rather than
    /// goes into; its location is the file.
    pub opens: bool,
}

pub fn trash() -> gio::File {
    gio::File::for_uri("trash:///")
}

thread_local! {
    /// Whether the trash of any disk held anything when gvfsd-trash last answered.
    static TRASH_FULL: Cell<bool> = const { Cell::new(false) };
}

/// Asks gvfsd-trash whether the trash holds anything, and runs `changed` when the answer is
/// not the one before. Not waited for: its count waits on every mount's trash, for minutes
/// while a network mount is slow to answer, and the window waiting for it stood still.
pub fn ask_trash(changed: impl FnOnce() + 'static) {
    trash().query_info_async(
        "trash::item-count",
        gio::FileQueryInfoFlags::NONE,
        glib::Priority::DEFAULT,
        gio::Cancellable::NONE,
        move |asked| {
            let full = asked.is_ok_and(|info| info.attribute_uint32("trash::item-count") > 0);
            if TRASH_FULL.replace(full) != full {
                changed();
            }
        },
    );
}

/// The volumes that can be mounted and are not: the sidebar's rows that mount one.
pub fn unmounted_volumes() -> Vec<gio::Volume> {
    gio::VolumeMonitor::get()
        .volumes()
        .into_iter()
        .filter(|volume| volume.get_mount().is_none() && volume.can_mount())
        .collect()
}

/// The last bookmark scan and at most one scan in progress. A bookmark may be on a mount
/// that has stopped answering, so the rest of the places are shown from the last scan.
#[derive(Default)]
pub struct Bookmarks {
    entries: RefCell<Vec<Bookmark>>,
    loading: Cell<bool>,
    reload: Cell<bool>,
}

impl Bookmarks {
    pub fn reload(self: &Rc<Self>, changed: impl FnOnce() + 'static) {
        if self.loading.replace(true) {
            self.reload.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            loop {
                let mounts: Vec<_> = gio::VolumeMonitor::get()
                    .mounts()
                    .into_iter()
                    .filter(|mount| !mount.is_shadowed())
                    .map(|mount| mount.root())
                    .collect();
                let scanned = gio::spawn_blocking(move || read_bookmarks(&mounts)).await;
                let Some(bookmarks) = weak.upgrade() else { return };
                if bookmarks.reload.replace(false) {
                    continue;
                }
                bookmarks.loading.set(false);
                if let Ok(entries) = scanned {
                    if *bookmarks.entries.borrow() != entries {
                        bookmarks.entries.replace(entries);
                        changed();
                    }
                }
                break;
            }
        });
    }
}

/// The places the sidebar lists, in sections: recent, the home folders and the trash, the
/// GTK bookmarks Files keeps too, drives, network shares, and the servers set up in Hamasen.
pub fn places(bookmarks: &Bookmarks) -> Vec<(Option<&'static str>, Vec<Place>)> {
    let themed = |name: &str| gio::ThemedIcon::new(name).upcast::<gio::Icon>();
    let place = |icon: gio::Icon, label: &str, location: Location| Place {
        icon,
        label: label.to_owned(),
        location,
        mount: None,
        hamasen: None,
        volume: None,
        opens: false,
    };
    let folder =
        |icon: &str, label: &str, path: PathBuf| place(themed(icon), label, Location::Folder(gio::File::for_path(path)));
    let mut first = vec![
        place(themed("document-open-recent-symbolic"), "最近使用", Location::Recent),
        folder("user-home-symbolic", &glib::user_name().to_string_lossy(), home()),
    ];
    for (dir, icon, label) in [
        (glib::UserDirectory::Desktop, "user-desktop-symbolic", "桌面"),
        (
            glib::UserDirectory::Documents,
            "folder-documents-symbolic",
            "文件",
        ),
        (glib::UserDirectory::Downloads, "folder-download-symbolic", "下載"),
        (glib::UserDirectory::Pictures, "folder-pictures-symbolic", "圖片"),
        (glib::UserDirectory::Music, "folder-music-symbolic", "音樂"),
        (glib::UserDirectory::Videos, "folder-videos-symbolic", "影片"),
    ] {
        // xdg-user-dirs points one it has no folder for at home.
        if let Some(path) = glib::user_special_dir(dir).filter(|p| p.is_dir() && *p != home()) {
            first.push(folder(icon, label, path));
        }
    }
    // What gvfsd-trash last answered `ask_trash`, which knows every disk's trash, or the home
    // trash read here, which is known at once and while gvfsd-trash is slow to answer.
    let full = TRASH_FULL.get()
        || std::fs::read_dir(glib::user_data_dir().join("Trash/files"))
            .is_ok_and(|mut entries| entries.next().is_some());
    let trash_icon = if full { "user-trash-full-symbolic" } else { "user-trash-symbolic" };
    first.push(place(themed(trash_icon), "垃圾桶", Location::Folder(trash())));
    let all: Vec<gio::Mount> = gio::VolumeMonitor::get()
        .mounts()
        .into_iter()
        .filter(|mount| !mount.is_shadowed())
        .collect();
    let mut claimed = Vec::new();
    let servers = server_places(&all, &mut claimed);
    let (mut drives, mut network): (Vec<Place>, Vec<Place>) = all
        .iter()
        .filter(|mount| !claimed.contains(mount))
        .map(|mount| Place {
            icon: if mount.root().is_native() && is_server(mount) {
                themed("network-server-symbolic")
            } else {
                mount.symbolic_icon()
            },
            label: mount.name().into(),
            location: Location::Folder(mount.root()),
            mount: Some(mount.clone()),
            hamasen: None,
            volume: None,
            opens: false,
        })
        .partition(|place| place.mount.as_ref().is_some_and(|m| !is_server(m)));
    // GIO hides disks mounted under /mnt that fstab does not mark x-gvfs-show; Nekoland's
    // disk views count /mnt as the person's, so they are listed here too.
    let shown: Vec<PathBuf> = all.iter().filter_map(|mount| mount.root().path()).collect();
    let table = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    drives.extend(mnt_drives(&table, &shown).into_iter().map(|point| {
        let label = volume_label(&point)
            .unwrap_or_else(|| point.file_name().unwrap_or_default().to_string_lossy().into_owned());
        place(themed("drive-harddisk-symbolic"), &label, Location::Folder(gio::File::for_path(point)))
    }));
    drives.extend(unmounted_volumes().into_iter().map(|volume| Place {
        volume: Some(volume.clone()),
        ..place(volume.symbolic_icon(), &volume.name(), Location::Recent)
    }));
    network.push(place(
        themed("network-workgroup-symbolic"),
        "網路",
        Location::Folder(gio::File::for_uri("network:///")),
    ));
    let bookmarks = bookmarks
        .entries
        .borrow()
        .iter()
        .filter_map(|bookmark| {
            let file = gio::File::for_uri(&bookmark.uri);
            if all.iter().any(|mount| mount.root().equal(&file)) {
                return None;
            }
            let location = Location::Folder(file);
            // GTK can also keep bookmarks for the home folders listed above.
            if first.iter().any(|place| place.location == location) {
                return None;
            }
            let fallback = if bookmark.opens { "text-x-generic-symbolic" } else { "folder-symbolic" };
            let icon = bookmark
                .icon
                .as_ref()
                .and_then(gio::Icon::deserialize)
                .unwrap_or_else(|| themed(fallback));
            Some(Place { opens: bookmark.opens, ..place(icon, &bookmark.label, location) })
        })
        .collect();
    vec![
        (None, first),
        (Some("書籤"), bookmarks),
        (Some("裝置"), drives),
        (Some("網路"), network),
        (Some("伺服器"), servers),
    ]
}

/// The servers set up in Hamasen, each with its mount among `all` when it is mounted, which
/// is added to `claimed` so the drives and network shares leave it out.
fn server_places(all: &[gio::Mount], claimed: &mut Vec<gio::Mount>) -> Vec<Place> {
    hamasen_servers()
        .into_iter()
        .map(|server| {
            let mount = server.mount(all);
            claimed.extend(mount.clone());
            Place {
                icon: gio::ThemedIcon::new("network-server-symbolic").upcast(),
                label: server.name,
                location: Location::Folder(server.location),
                mount,
                hamasen: Some(server.id),
                volume: None,
                opens: false,
            }
        })
        .collect()
}

#[derive(PartialEq)]
struct Bookmark {
    uri: String,
    label: String,
    icon: Option<glib::Variant>,
    opens: bool,
}

/// Resolves bookmark files and application icons off the GTK thread.
fn read_bookmarks(mounts: &[gio::File]) -> Vec<Bookmark> {
    std::fs::read_to_string(bookmarks_path())
        .map(|text| parse_bookmarks(&text))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(uri, label)| {
            let file = gio::File::for_uri(&uri);
            // Hamasen bookmarks the folders it mounts, which its section lists already.
            let path = file.path().filter(|_| !mounts.iter().any(|root| root.equal(&file)))?;
            let opens = !std::fs::metadata(&path).ok()?.is_dir();
            // An application by its own name and icon, as the Finder's sidebar shows one.
            let app = opens.then(|| kept_app(&path)).flatten();
            let label = label
                .or_else(|| app.as_ref().map(|app| app.display_name().into()))
                .or_else(|| file.basename().map(|b| b.to_string_lossy().into_owned()))?;
            let icon = match (&app, opens) {
                (Some(app), _) => Some(
                    app.icon()
                        .unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable-symbolic").upcast()),
                ),
                (None, true) => file
                    .query_info("standard::symbolic-icon", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                    .ok()
                    .and_then(|info| info.symbolic_icon()),
                (None, false) => None,
            };
            Some(Bookmark { uri, label, icon: icon.and_then(|icon| icon.serialize()), opens })
        })
        .collect()
}

/// The application a file kept in the sidebar is, when it may be started as one: a `.desktop`
/// file among the applications installed, or one marked runnable. Any other file opens as a
/// file, so one downloaded that reads as an application does not start a program when chosen.
pub fn kept_app(path: &Path) -> Option<gio::DesktopAppInfo> {
    let installed: Vec<PathBuf> = std::iter::once(glib::user_data_dir())
        .chain(glib::system_data_dirs())
        .map(|dir| dir.join("applications"))
        .collect();
    may_start(path, &installed).then(|| gio::DesktopAppInfo::from_filename(path)).flatten()
}

fn may_start(path: &Path, installed: &[PathBuf]) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.extension().is_some_and(|extension| extension == "desktop")
        && (installed.iter().any(|folder| path.starts_with(folder))
            || std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0))
}

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .css_classes(["flat"])
        .build()
}

pub fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(child)
        .build()
}

thread_local! {
    /// Folders read lately, still watched, oldest first, each with when it last changed.
    static KEPT: RefCell<VecDeque<(gtk::DirectoryList, Option<SystemTime>)>> =
        const { RefCell::new(VecDeque::new()) };
}

/// A folder's files, read with the program's `attributes`, as kept from a moment ago when
/// the folder has not changed since, so that opening it again, going back to it or
/// unfolding it shows them at once. Folders elsewhere than this computer, a network
/// mount's among them, are read anew each time.
pub fn listing(folder: &gio::File, attributes: &str) -> gtk::DirectoryList {
    // Asking a network mount for the folder's time waits on the network, on the window's
    // thread, and forever when the mount is stale.
    let local = folder.path().filter(|path| !on_network_mount(path));
    // A watch misses what another computer changes on a shared drive; its time does not.
    let changed = local
        .as_ref()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok());
    let kept = KEPT.with_borrow_mut(|kept| {
        let at = kept
            .iter()
            .position(|(list, _)| list.file().is_some_and(|f| f.equal(folder)))?;
        let (list, when) = kept.remove(at)?;
        (when == changed && list.error().is_none()).then(|| {
            kept.push_back((list.clone(), when));
            list
        })
    });
    if let Some(list) = kept {
        return list;
    }
    let list = gtk::DirectoryList::new(Some(attributes), Some(folder));
    list.set_monitored(true);
    if local.is_some() {
        KEPT.with_borrow_mut(|kept| {
            kept.push_back((list.clone(), changed));
            if kept.len() > KEPT_FOLDERS {
                kept.pop_front();
            }
        });
    }
    list
}

/// Reads a directory again after Files writes into it, keeping the monitored model
/// alive while GTK finishes handling notifications about the write.
pub fn reload_listing_after_write(folder: &gio::File) {
    let listing = KEPT.with_borrow_mut(|kept| {
        let (list, when) = kept
            .iter_mut()
            .find(|(list, _)| list.file().is_some_and(|file| file.equal(folder)))?;
        *when = folder
            .path()
            .and_then(|path| std::fs::metadata(path).ok())
            .and_then(|metadata| metadata.modified().ok());
        Some(list.clone())
    });
    if let Some(list) = listing {
        list.set_file(gio::File::NONE);
        list.set_file(Some(folder));
    }
}

/// Whether `path` is under a FUSE or network file system's mount, as the kernel's mount
/// table says, which is read without asking the mount anything.
fn on_network_mount(path: &Path) -> bool {
    let Ok(table) = std::fs::read("/proc/self/mountinfo") else {
        return false;
    };
    mount_is_network(&table, path)
}

/// A mount can still be registered with the kernel when its server stops answering.
pub(crate) fn is_mount_point(path: &Path) -> bool {
    std::fs::read("/proc/self/mountinfo")
        .is_ok_and(|table| mount_entries(&table).any(|(point, _)| point == path))
}

pub fn mount_entries(table: &[u8]) -> impl Iterator<Item = (PathBuf, &str)> {
    table.split(|&byte| byte == b'\n').filter_map(|line| {
        let mut fields = line.split(|&byte| byte == b' ');
        let point = PathBuf::from(unescape_mount(fields.nth(4)?));
        fields.find(|&field| field == b"-")?;
        let kind = std::str::from_utf8(fields.next()?).ok()?;
        Some((point, kind))
    })
}

/// The local disks mounted right under /mnt that are not among `shown`, in table order.
fn mnt_drives(table: &[u8], shown: &[PathBuf]) -> Vec<PathBuf> {
    mount_entries(table)
        .filter(|(point, _)| point.parent() == Some(Path::new("/mnt")) && !shown.contains(point))
        .filter(|(point, _)| !mount_is_network(table, point))
        .map(|(point, _)| point)
        .collect()
}

/// The label of the file system mounted at `point`, from udev's /dev/disk/by-label, whose
/// link is to the device the mount point's files are on.
fn volume_label(point: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    let device = std::fs::metadata(point).ok()?.dev();
    std::fs::read_dir("/dev/disk/by-label")
        .ok()?
        .filter_map(Result::ok)
        .find(|link| std::fs::metadata(link.path()).is_ok_and(|node| node.rdev() == device))
        .map(|link| unescape_udev(link.file_name().as_encoded_bytes()))
}

/// udev writes the bytes it will not put in a link's name, such as `/` and spaces, as `\xNN`.
fn unescape_udev(name: &[u8]) -> String {
    let mut label = Vec::with_capacity(name.len());
    let mut i = 0;
    while i < name.len() {
        let hex = name
            .get(i + 2..i + 4)
            .filter(|_| name[i..].starts_with(b"\\x"))
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        if let Some(byte) = hex {
            label.push(byte);
            i += 4;
        } else {
            label.push(name[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&label).into_owned()
}

fn mount_is_network(table: &[u8], path: &Path) -> bool {
    let mount = mount_entries(table)
        .filter(|(point, _)| path.starts_with(point))
        .max_by_key(|(point, _)| point.as_os_str().len());
    mount.is_some_and(|(_, kind)| {
        kind.starts_with("fuse.")
            || [
                "fuse", "nfs", "nfs4", "cifs", "smb3", "9p", "ceph", "afs", "sshfs",
            ]
            .contains(&kind)
    })
}

/// The kernel escapes spaces, tabs, newlines and backslashes, and writes other bytes as-is.
fn unescape_mount(field: &[u8]) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;

    let mut point = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        let octal = field
            .get(i + 1..i + 4)
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match octal {
            Some(byte) if field[i] == b'\\' => {
                point.push(byte);
                i += 4;
            }
            _ => {
                point.push(field[i]);
                i += 1;
            }
        }
    }
    std::ffi::OsString::from_vec(point)
}

/// Reads a folder anew the next time it is listed.
pub fn forget(folder: &gio::File) {
    KEPT.with_borrow_mut(|kept| kept.retain(|(list, _)| !list.file().is_some_and(|f| f.equal(folder))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hamasen_servers_mount_where_hamasen_does() {
        let sftp = serde_json::json!({"id": "a", "name": "NAS", "scheme": "sftp", "host": "nas",
            "port": 2222, "user": "ko ke", "path": "/srv/共用"});
        let record = |v: serde_json::Value| v.as_object().unwrap().clone();
        let server = hamasen_server(record(sftp)).unwrap();
        assert!(server.gvfs);
        assert_eq!(
            server.location.uri(),
            "sftp://ko%20ke@nas:2222/srv/%E5%85%B1%E7%94%A8"
        );
        let smb = serde_json::json!({"id": "b", "name": "S", "scheme": "smb", "host": "h", "port": 445});
        assert_eq!(hamasen_server(record(smb)).unwrap().location.uri(), "smb://h/");
        let drive = serde_json::json!({"id": "c", "name": "a/b", "scheme": "gdrive", "port": 0});
        let drive = hamasen_server(record(drive)).unwrap();
        assert!(!drive.gvfs);
        assert_eq!(drive.location.path().unwrap(), home().join("Hamasen/a_b"));
    }

    #[test]
    fn local_disks_under_mnt_are_listed_once() {
        let table = b"46 1 259:5 / / rw - ext4 /dev/nvme0n1p5 rw\n\
50 46 259:7 / /mnt/Github rw - ext4 /dev/nvme1n1p1 rw\n\
51 46 0:60 / /mnt/Data rw - fuseblk /dev/nvme2n1p1 rw\n\
52 46 259:3 / /mnt/My\\040Disk rw - ntfs3 /dev/nvme0n1p3 rw\n\
53 46 0:61 / /mnt/nas rw - cifs //nas/share rw\n\
54 50 259:8 / /mnt/Github/inner rw - ext4 /dev/sda1 rw\n";
        assert_eq!(
            mnt_drives(table, &[PathBuf::from("/mnt/Data")]),
            [PathBuf::from("/mnt/Github"), PathBuf::from("/mnt/My Disk")]
        );
    }

    #[test]
    fn udev_label_links_are_unescaped() {
        assert_eq!(unescape_udev(b"My\\x20Disk\\x2f\xE8\xB3\x87\xE6\x96\x99"), "My Disk/資料");
        assert_eq!(unescape_udev(b"a\\xZZ"), "a\\xZZ");
    }

    #[test]
    fn network_mounts_are_told_by_the_innermost_mount() {
        let table = b"46 1 259:5 / / rw - ext4 /dev/nvme1n1p5 rw\n\
3445 260 0:91 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw\n\
3446 46 0:92 / /home/neko/My\\040NAS rw - fuse.rclone nas: rw\n\
3447 3446 259:6 / /home/neko/My\\040NAS/disk rw - ext4 /dev/sda1 rw\n\
3448 46 0:93 / /tmp/\xFF rw - tmpfs tmpfs rw\n";
        assert!(!mount_is_network(table, Path::new("/home/neko/Documents")));
        assert!(mount_is_network(
            table,
            Path::new("/run/user/1000/gvfs/sftp:host=a")
        ));
        assert!(mount_is_network(table, Path::new("/home/neko/My NAS/x")));
        assert!(!mount_is_network(table, Path::new("/home/neko/My NAS/disk/x")));
        assert!(mount_entries(table).any(|(point, _)| point == Path::new("/home/neko/My NAS")));
        assert!(!mount_entries(table).any(|(point, _)| point == Path::new("/home/neko/My NAS/x")));
    }

    #[test]
    fn bookmarks_keep_their_labels() {
        let text = "file:///home/neko/Nekoland\nfile:///home/neko/Documents/%E5%A0%B1%E5%91%8A 報告\nsftp://host/x\n";
        assert_eq!(
            parse_bookmarks(text),
            vec![
                ("file:///home/neko/Nekoland".into(), None),
                (
                    "file:///home/neko/Documents/%E5%A0%B1%E5%91%8A".into(),
                    Some("報告".into())
                ),
            ]
        );
    }

    #[test]
    fn only_a_desktop_file_installed_or_runnable_starts_as_an_application() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nekoland-may-start-{}", std::process::id()));
        let installed = [dir.join("applications")];
        std::fs::create_dir_all(&installed[0]).unwrap();
        let entry = "[Desktop Entry]\nType=Application\nName=x\nExec=true\n";
        for name in ["report.pdf", "app.desktop", "applications/app.desktop"] {
            std::fs::write(dir.join(name), entry).unwrap();
        }
        assert!(!may_start(&dir.join("report.pdf"), &installed));
        assert!(!may_start(&dir.join("app.desktop"), &installed));
        assert!(may_start(&dir.join("applications/app.desktop"), &installed));
        std::fs::set_permissions(dir.join("app.desktop"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(may_start(&dir.join("app.desktop"), &installed));
        std::fs::set_permissions(dir.join("report.pdf"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!may_start(&dir.join("report.pdf"), &installed));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_animated_png_is_told_by_its_actl_chunk() {
        let chunk = |kind: &[u8], data: &[u8]| {
            let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
            bytes.extend_from_slice(kind);
            bytes.extend_from_slice(data);
            bytes.extend_from_slice(&[0; 4]);
            bytes
        };
        let png = |chunks: &[Vec<u8>]| [b"\x89PNG\r\n\x1a\n".to_vec(), chunks.concat()].concat();
        let header = chunk(b"IHDR", &[0; 13]);
        assert!(is_animated_png(&png(&[header.clone(), chunk(b"acTL", &[0; 8]), chunk(b"IDAT", &[])])));
        assert!(!is_animated_png(&png(&[header.clone(), chunk(b"IDAT", &[]), chunk(b"acTL", &[0; 8])])));
        assert!(!is_animated_png(&png(&[header])));
        assert!(!is_animated_png(b"\x89PNG"));
    }

    #[test]
    fn a_tiff_of_two_pages_is_told_by_its_second_directory() {
        // Header, then a directory of one entry at 8 and an empty one after it at 26.
        let mut two = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        two.extend_from_slice(&[1, 0]);
        two.extend_from_slice(&[0; 12]);
        two.extend_from_slice(&26u32.to_le_bytes());
        two.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        assert!(is_multipage_tiff(&two));
        let mut one = two.clone();
        one[22..26].copy_from_slice(&[0; 4]);
        assert!(!is_multipage_tiff(&one));
        // The same in big-endian order.
        let mut big = b"MM\x00\x2a\x00\x00\x00\x08\x00\x01".to_vec();
        big.extend_from_slice(&[0; 12]);
        big.extend_from_slice(&26u32.to_be_bytes());
        big.extend_from_slice(&[0; 6]);
        assert!(is_multipage_tiff(&big));
        assert!(!is_multipage_tiff(&two[..20]));
        assert!(!is_multipage_tiff(b"\x89PNG"));
    }

    #[test]
    fn dates_are_said_as_short_as_they_can_be() {
        let tz = glib::TimeZone::utc();
        let at = |y, mo, d, h, mi| glib::DateTime::new(&tz, y, mo, d, h, mi, 0.0).unwrap();
        let now = at(2026, 11, 17, 14, 30);
        assert_eq!(modified_label(&at(2026, 11, 17, 9, 5), &now), "今天 09:05");
        assert_eq!(modified_label(&at(2026, 11, 16, 22, 40), &now), "昨天 22:40");
        assert_eq!(modified_label(&at(2026, 3, 18, 8, 0), &now), "3月18日");
        assert_eq!(modified_label(&at(2024, 1, 5, 8, 0), &now), "2024年1月5日");
    }
}
