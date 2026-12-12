//! The drag-to-Applications guide and the two ways to copy a downloaded AppImage.

use std::{
    ffi::{CStr, CString},
    fs::{self, File, Metadata, OpenOptions, Permissions},
    io::{self, ErrorKind},
    os::fd::AsRawFd,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
};

use adw::prelude::*;
use gio::prelude::FileExt as _;
use gtk::{gdk, gio, glib};
use nekoland_ui::style::{BUTTONS, BUTTON_GAP};

use crate::{
    browse::{self, EDGE, GAP},
    pane::{View, Where},
    undo::{self, Change},
    Window,
};

pub const FOLDER_TITLE: &str = "應用程式";
pub const FOLDER_ICON: &str = "view-app-grid-symbolic";
pub const OWNER_EXECUTE: u32 = 0o100;

const GUIDE: &str = "加入應用程式";
const PERMISSION: &str = "複製到「應用程式」";
const COPY: &str = "正在複製到「應用程式」";

pub const CSS: &str = "
.nf-import-tile {
    padding: 12px;
    min-height: 104px;
    border: 1px solid var(--border-color);
    border-radius: var(--nekoland-radius-well, 10px);
    background-color: var(--window-bg-color);
}
.nf-import-target {
    border-style: dashed;
    border-color: var(--nekoland-ink-3, currentColor);
}
.nf-import-target:drop(active) {
    border-style: solid;
    border-color: var(--accent-color);
    background-color: alpha(currentColor, .09);
}
";

pub fn directory() -> PathBuf {
    browse::home().join("Applications")
}

pub fn folder() -> gio::File {
    gio::File::for_path(directory())
}

/// Returns true for a local AppImage whose opening Files handles itself.
pub fn open(win: &Rc<Window>, file: &gio::File, info: &gio::FileInfo) -> bool {
    let Some(path) = file.path().filter(|path| looks_like_appimage(path, info)) else {
        return false;
    };
    let Ok((_, metadata)) = read_image(&path) else {
        return false;
    };
    let in_applications = path.starts_with(directory());
    if can_execute(file) {
        if !in_applications && file.query_default_handler(gio::Cancellable::NONE).is_ok() {
            return false;
        }
        launch(win, file, &path, &info.display_name());
    } else if in_applications {
        win.alert(
            "此 AppImage 缺少執行權限",
            Some("可在「取得資訊」的權限中允許擁有者執行。"),
        );
    } else {
        let icon = info
            .icon()
            .unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
        import_dialog(win, &path, &metadata, &icon, true);
    }
    true
}

fn looks_like_appimage(path: &Path, info: &gio::FileInfo) -> bool {
    has_appimage_extension(path)
        || matches!(
            info.content_type().as_deref(),
            Some("application/vnd.appimage" | "application/x-iso9660-appimage")
        )
}

fn has_appimage_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("AppImage"))
}

fn can_execute(file: &gio::File) -> bool {
    file.query_info(
        "access::can-execute",
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    )
    .is_ok_and(|access| access.boolean("access::can-execute"))
}

/// One AppImage brought from outside Applications, so a drag inside the folder
/// retains the ordinary Files behavior.
pub fn drop_source(files: &[gio::File]) -> Option<PathBuf> {
    let [file] = files else { return None };
    let path = file.path()?;
    (has_appimage_extension(&path) && !path.starts_with(directory())).then_some(path)
}

pub fn import_drop(win: &Rc<Window>, file: &gio::File, path: &Path) -> bool {
    let Ok((_, metadata)) = read_image(path) else {
        return false;
    };
    if can_execute(file) {
        crate::ops::transfer("copy", &directory(), &[path.to_owned()], true);
        return true;
    }
    let icon = file
        .query_info(
            "standard::icon",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .ok()
        .and_then(|info| info.icon())
        .unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
    let (win, path) = (Rc::downgrade(win), path.to_owned());
    // Let GTK finish the drag and release the pointer before opening a modal.
    glib::idle_add_local_once(move || {
        if let Some(win) = win.upgrade() {
            import_dialog(&win, &path, &metadata, &icon, false);
        }
    });
    true
}

/// The owner can grant or revoke execute access from Files' Get Info window.
pub fn is_appimage(path: &Path, info: &gio::FileInfo) -> bool {
    looks_like_appimage(path, info) && read_image(path).is_ok()
}

pub fn set_owner_execute(path: &Path, allow: bool) -> io::Result<u32> {
    let (file, metadata) = read_image(path)?;
    let mode = (metadata.mode() & 0o7777 & !OWNER_EXECUTE) | if allow { OWNER_EXECUTE } else { 0 };
    file.set_permissions(Permissions::from_mode(mode))?;
    Ok(mode)
}

fn launch(win: &Rc<Window>, file: &gio::File, path: &Path, name: &str) {
    let process = match gio::Subprocess::newv(&[path.as_os_str()], gio::SubprocessFlags::NONE) {
        Ok(process) => process,
        Err(err) => return win.alert(&format!("無法打開「{name}」"), Some(err.message())),
    };
    gtk::RecentManager::default().add_item(&file.uri());
    let weak = Rc::downgrade(win);
    let name = name.to_owned();
    process.wait_check_async(gio::Cancellable::NONE, move |result| {
        if let (Err(err), Some(win)) = (result, weak.upgrade()) {
            win.alert(&format!("「{name}」已結束"), Some(err.message()));
        }
    });
}

fn import_dialog(win: &Rc<Window>, path: &Path, metadata: &Metadata, icon: &gio::Icon, guided: bool) {
    let name = glib::filename_display_basename(path);
    let file = gio::File::for_path(path);
    let pages = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(150)
        .vhomogeneous(false)
        .interpolate_size(true)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&pages));
    let dialog = adw::Dialog::builder()
        .title(GUIDE)
        .content_width(448)
        .follows_content_size(true)
        .child(&toolbar)
        .build();

    let copy = gtk::Button::with_label("只複製檔案");
    let permit = gtk::Button::with_label("複製並允許執行");
    permit.add_css_class("suggested-action");
    pages.add_named(&permission_page(&name, icon, &copy, &permit), Some("permission"));
    pages.add_named(&copying_page(&name, icon), Some("copying"));

    let review = glib::clone!(
        #[weak]
        dialog,
        #[weak]
        pages,
        #[weak]
        copy,
        move || {
            pages.set_visible_child_name("permission");
            dialog.set_title(PERMISSION);
            dialog.set_can_close(false);
            dialog.set_focus(Some(&copy));
        }
    );
    if guided {
        connect_guide(&dialog, &pages, file, &name, icon, review);
    } else {
        review();
        dialog.connect_close_attempt(glib::clone!(
            #[weak]
            pages,
            move |dialog| {
                if pages.visible_child_name().as_deref() == Some("permission") {
                    dialog.force_close();
                }
            }
        ));
    }

    for (button, allow) in [(copy, false), (permit, true)] {
        let (win, path, metadata) = (Rc::downgrade(win), path.to_owned(), metadata.clone());
        button.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            #[weak]
            pages,
            move |_| {
                let Some(win) = win.upgrade() else { return };
                if pages.visible_child_name().as_deref() == Some("permission") {
                    place_copy(&win, &dialog, &pages, path.clone(), metadata.clone(), allow);
                }
            }
        ));
    }
    dialog.present(Some(&win.window));
}

fn connect_guide(
    dialog: &adw::Dialog,
    pages: &gtk::Stack,
    file: gio::File,
    name: &str,
    icon: &gio::Icon,
    review: impl Fn() + Clone + 'static,
) {
    let (guide, target) = guide_page(&file, name, icon);
    pages.add_named(&guide, Some("guide"));
    pages.set_visible_child_name("guide");
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    drop.connect_drop(move |_, value, _, _| {
        let Ok(list) = value.get::<gdk::FileList>() else {
            return false;
        };
        if !matches!(list.files().as_slice(), [one] if one.equal(&file)) {
            return false;
        }
        glib::idle_add_local_once(review.clone());
        true
    });
    target.add_controller(drop);
    dialog.connect_close_attempt(glib::clone!(
        #[weak]
        pages,
        move |dialog| {
            if pages.visible_child_name().as_deref() == Some("permission") {
                pages.set_visible_child_name("guide");
                dialog.set_title(GUIDE);
                dialog.set_can_close(true);
            }
        }
    ));
}

fn guide_page(file: &gio::File, name: &str, icon: &gio::Icon) -> (gtk::Box, gtk::Box) {
    let root = page();
    root.append(&paragraph(&format!("將 AppImage 拖到「{FOLDER_TITLE}」。")));

    let from = file.parent().map_or_else(String::new, |parent| {
        if glib::user_special_dir(glib::UserDirectory::Downloads)
            .is_some_and(|p| parent.equal(&gio::File::for_path(p)))
        {
            "來自「下載」".into()
        } else {
            format!("來自「{}」", crate::pane::folder_title(&parent))
        }
    });
    let (source, preview) = tile(icon, name, &from);
    let content =
        gdk::ContentProvider::for_value(&gdk::FileList::from_array(std::slice::from_ref(file)).to_value());
    // Only the icon and filename are handles. Keep the frame and origin in place.
    let mut child = preview.first_child();
    while let Some(handle) = child {
        child = handle.next_sibling();
        handle.set_cursor_from_name(Some("grab"));
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::COPY)
            .content(&content)
            .build();
        drag.connect_prepare(glib::clone!(
            #[weak]
            preview,
            #[upgrade_or]
            None,
            move |drag, x, y| {
                let point = drag
                    .widget()?
                    .compute_point(&preview, &gtk::graphene::Point::new(x as f32, y as f32))?;
                drag.set_icon(
                    Some(&gtk::WidgetPaintable::new(Some(&preview))),
                    point.x() as i32,
                    point.y() as i32,
                );
                drag.content()
            }
        ));
        handle.add_controller(drag);
    }

    let (target, _) = tile(&gio::ThemedIcon::new("folder").upcast(), FOLDER_TITLE, "拖到這裡");
    target.add_css_class("nf-import-target");
    let sizes = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    sizes.add_widget(&source);
    sizes.add_widget(&target);
    let transfer = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
    transfer.append(&source);
    transfer.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    transfer.append(&target);
    root.append(&transfer);
    (root, target)
}

fn permission_page(name: &str, icon: &gio::Icon, copy: &gtk::Button, permit: &gtk::Button) -> gtk::Box {
    let root = page();
    root.append(&paragraph("這個 AppImage 缺少執行權限。要替副本加上嗎？"));
    let row = adw::ActionRow::builder()
        .title(name)
        .use_markup(false)
        .subtitle("~/Applications")
        .build();
    row.add_prefix(&gtk::Image::builder().gicon(icon).pixel_size(32).build());
    root.append(&crate::alert::form(&[row.upcast_ref()]));
    root.append(&actions(copy, permit));
    root
}

fn copying_page(name: &str, icon: &gio::Icon) -> gtk::Box {
    let root = page();
    let row = adw::ActionRow::builder().title(name).use_markup(false).build();
    row.add_prefix(&gtk::Image::builder().gicon(icon).pixel_size(32).build());
    row.add_suffix(&gtk::Spinner::builder().spinning(true).build());
    root.append(&crate::alert::form(&[row.upcast_ref()]));
    root
}

fn page() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(EDGE)
        .margin_start(EDGE * 2)
        .margin_end(EDGE * 2)
        .margin_top(GAP)
        .margin_bottom(EDGE + GAP)
        .build()
}

fn paragraph(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build()
}

fn tile(icon: &gio::Icon, title: &str, detail: &str) -> (gtk::Box, gtk::Box) {
    let tile = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(GAP / 2)
        .hexpand(true)
        .tooltip_text(title)
        .css_classes(["nf-import-tile"])
        .build();
    let preview = gtk::Box::new(gtk::Orientation::Vertical, GAP / 2);
    preview.append(
        &gtk::Image::builder()
            .gicon(icon)
            .pixel_size(52)
            .vexpand(true)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .build(),
    );
    preview.append(
        &gtk::Label::builder()
            .label(title)
            .halign(gtk::Align::Center)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["heading"])
            .build(),
    );
    tile.append(&preview);
    tile.append(
        &gtk::Label::builder()
            .label(detail)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label"])
            .build(),
    );
    (tile, preview)
}

fn actions(secondary: &gtk::Button, primary: &gtk::Button) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(BUTTON_GAP)
        .halign(gtk::Align::End)
        .css_classes([BUTTONS])
        .build();
    row.append(secondary);
    row.append(primary);
    row
}

fn place_copy(
    win: &Rc<Window>,
    dialog: &adw::Dialog,
    pages: &gtk::Stack,
    source: PathBuf,
    metadata: Metadata,
    allow: bool,
) {
    pages.set_visible_child_name("copying");
    dialog.set_title(COPY);
    let hold = win.window.application().map(|app| app.hold());
    let (win, dialog, pages) = (Rc::downgrade(win), dialog.downgrade(), pages.downgrade());
    let task = gio::spawn_blocking(move || copy_image(&source, &metadata, &directory(), allow));
    glib::spawn_future_local(async move {
        let _hold = hold;
        let result = task
            .await
            .unwrap_or_else(|_| Err(io::Error::other("複製作業已中斷")));
        match result {
            Ok(path) => {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.force_close();
                }
                undo::record(Change::Made(vec![path.clone()]));
                if let Some(win) = win.upgrade() {
                    reveal_copy(&win, &path);
                }
            }
            Err(err) => {
                if let (Some(dialog), Some(pages)) = (dialog.upgrade(), pages.upgrade()) {
                    dialog.set_title(PERMISSION);
                    pages.set_visible_child_name("permission");
                }
                if let Some(win) = win.upgrade() {
                    win.alert("無法複製 AppImage", Some(&err.to_string()));
                }
            }
        }
    });
}

fn reveal_copy(win: &Rc<Window>, path: &Path) {
    if let Some(pane) = win.pane() {
        let folder = folder();
        browse::reload_listing_after_write(&folder);
        pane.set_view(View::Icons);
        pane.go(Where::Folder(folder), true);
        let file = gio::File::for_path(path);
        pane.select_when_listed(file, |pane| pane.reveal_selection());
    }
}

fn read_image(path: &Path) -> io::Result<(File, Metadata)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    let mut header = [0; 11];
    if !metadata.is_file()
        || file.read_exact_at(&mut header, 0).is_err()
        || &header[..4] != b"\x7fELF"
        || !matches!(&header[8..11], b"AI\x01" | b"AI\x02")
    {
        return Err(io::Error::new(ErrorKind::InvalidData, "檔案不是 AppImage"));
    }
    Ok((file, metadata))
}

fn copy_image(source: &Path, expected: &Metadata, folder: &Path, allow: bool) -> io::Result<PathBuf> {
    let (mut input, metadata) = read_image(source)?;
    if (metadata.dev(), metadata.ino()) != (expected.dev(), expected.ino()) {
        return Err(io::Error::other("來源檔案已更換，請重新打開後再複製。"));
    }
    fs::create_dir_all(folder)?;
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "來源檔名無效"))?;
    let wanted = folder.join(name);
    let mode = (metadata.mode() & 0o777) | if allow { OWNER_EXECUTE } else { 0 };
    // An unnamed file keeps the destination's monitor from seeing a temporary entry
    // that might be removed before GTK has looked up its file info.
    if let Ok(mut output) = OpenOptions::new()
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_TMPFILE)
        .open(folder)
    {
        write_image(&mut input, &mut output, &metadata, mode)?;
        let descriptor = CString::new(format!("/proc/self/fd/{}", output.as_raw_fd()))?;
        return publish(&wanted, |target| {
            // The open file is still owned by `output`. Follow its procfs descriptor
            // link to publish the inode, with linkat's no-replace semantics.
            file_result(unsafe {
                libc::linkat(
                    libc::AT_FDCWD,
                    descriptor.as_ptr(),
                    libc::AT_FDCWD,
                    target.as_ptr(),
                    libc::AT_SYMLINK_FOLLOW,
                )
            })
        });
    }

    // For filesystems without unnamed files, stage beside the folder where possible
    // so the monitored folder still only sees the completed copy.
    let device = fs::metadata(folder)?.dev();
    let parent = folder
        .canonicalize()?
        .parent()
        .filter(|parent| fs::metadata(parent).is_ok_and(|metadata| metadata.dev() == device))
        .and_then(|parent| glib::mkdtemp(parent.join(".nekoland-import-XXXXXX")));
    let staging = parent
        .or_else(|| glib::mkdtemp(folder.join(".nekoland-import-XXXXXX")))
        .ok_or_else(io::Error::last_os_error)?;
    let partial = staging.join("AppImage");
    let copied = (|| {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)?;
        write_image(&mut input, &mut output, &metadata, mode)?;
        let partial = CString::new(partial.as_os_str().as_bytes())?;
        publish(&wanted, |target| {
            // Both paths are live C strings. Renaming never replaces an existing entry.
            file_result(unsafe {
                libc::renameat2(
                    libc::AT_FDCWD,
                    partial.as_ptr(),
                    libc::AT_FDCWD,
                    target.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            })
        })
    })();
    if let Err(err) = fs::remove_dir_all(&staging) {
        eprintln!("nekoland-files: cannot remove {}: {err}", staging.display());
    }
    copied
}

fn write_image(input: &mut File, output: &mut File, metadata: &Metadata, mode: u32) -> io::Result<()> {
    io::copy(input, output)?;
    let current = input.metadata()?;
    if (current.len(), current.mtime(), current.mtime_nsec())
        != (metadata.len(), metadata.mtime(), metadata.mtime_nsec())
    {
        return Err(io::Error::other("來源檔案在複製期間已變更，請重新打開後再複製。"));
    }
    output.set_permissions(Permissions::from_mode(mode))
}

fn file_result(status: libc::c_int) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Publishes the completed copy under the first available name, even if another copy
/// or an existing link takes a name while this one is being written.
fn publish(wanted: &Path, place: impl Fn(&CStr) -> io::Result<()>) -> io::Result<PathBuf> {
    let mut to = wanted.to_owned();
    loop {
        let target = CString::new(to.as_os_str().as_bytes())?;
        match place(&target) {
            Ok(()) => return Ok(to),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => to = browse::free_name(wanted),
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &[u8] = b"\x7fELF\x02\x01\x01\x00AI\x02fixture";

    #[test]
    fn only_the_approved_copy_gets_execute_permission() {
        let dir = glib::mkdtemp(glib::tmp_dir().join("nekoland-appimage-XXXXXX")).unwrap();
        let source = dir.join("an app.AppImage");
        let folder = dir.join("Applications");
        fs::write(&source, IMAGE).unwrap();
        fs::set_permissions(&source, Permissions::from_mode(0o664)).unwrap();
        let (_, metadata) = read_image(&source).unwrap();

        let first = copy_image(&source, &metadata, &folder, false).unwrap();
        let second = copy_image(&source, &metadata, &folder, true).unwrap();
        let mode = |file: &Path| fs::metadata(file).unwrap().mode() & 0o777;
        assert_eq!(first, folder.join("an app.AppImage"));
        assert_eq!(second, folder.join("an app 2.AppImage"));
        assert_eq!(fs::read(&first).unwrap(), IMAGE);
        assert_eq!(fs::read(&second).unwrap(), IMAGE);
        assert_eq!(mode(&source), 0o664);
        assert_eq!(mode(&first), 0o664);
        assert_eq!(mode(&second), 0o764);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);

        set_owner_execute(&first, true).unwrap();
        assert_eq!(mode(&first), 0o764);
        set_owner_execute(&first, false).unwrap();
        assert_eq!(mode(&first), 0o664);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_replaced_source_does_not_import_another_file() {
        let dir = glib::mkdtemp(glib::tmp_dir().join("nekoland-appimage-XXXXXX")).unwrap();
        let source = dir.join("download.AppImage");
        let folder = dir.join("Applications");
        fs::write(&source, IMAGE).unwrap();
        let (_, metadata) = read_image(&source).unwrap();
        fs::rename(&source, dir.join("original.AppImage")).unwrap();
        fs::write(&source, IMAGE).unwrap();

        assert!(copy_image(&source, &metadata, &folder, true).is_err());
        assert!(!folder.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
