# Applications

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

The desktop applications live in [crates/ui](../crates/ui/). See also
[Settings](settings.md), the [launcher](desktop.md#launcher),
[screenshots](sessions.md#screenshots-and-screen-sharing) and [KoukeDrop](sessions.md#koukedrop).

[Files](#files) ·
[Terminal](#terminal) ·
[Market](#market) ·
[Calendar](#calendar) ·
[Preview](#preview) ·
[Task Manager](#task-manager) ·
[Disk Usage](#disk-usage) ·
[Disks](#disks)

## Files

`nekoland-files`, from `crates/ui/`, is a file manager after the Mac's Finder: tabs, the places on
glass at the left (最近使用, the home folders, 垃圾桶, the bookmarks, drives with an eject
button, the network and the tags), and a folder seen as icons, as a list with folders that
unfold, as columns or as a gallery, with a preview at the right. A search looks in the folder
or in the home folder and mounted drives, by name or by tag, and narrows by kind and date. Space opens 快速查看 on
what is chosen; Ctrl+I opens 取得資訊, where the name, the tags, the application that opens it
and the permissions change. Tags are seven colours kept in the `user.xdg.tags` attribute, so
other programs see them. Several files are renamed at once by replacing or adding text or by a
numbered name; files compress into a `.zip`, a picture turns or becomes the wallpaper, and
連接伺服器 (Ctrl+K) mounts smb, sftp, ftp or WebDAV through GVfs. The disks built into the
computer are mounted at `/mnt/<label>` at boot, for every user (see [Disks](#disks)); one opened
from the sidebar is mounted through udisks, which polkit lets the person at the computer do
without the administrator's password (`data/system/polkit/50-nekoland-disks.rules`). Copying and moving are
`nekoland-fileop`'s, a drag held over a folder opens it, and pictures, PDFs and videos show
thumbnails from Files' cache, made with `pdftoppm` and `ffmpeg` when missing. It answers
`org.freedesktop.FileManager1` when Nautilus does not hold it, so 在檔案中顯示 comes to it;
`install.sh` installs `data/services/org.freedesktop.FileManager1.service` and
`data/applications/io.github.koukeneko.Nekoland.Files.desktop`. It remembers the view, the preview, hidden
files and the icon size in `~/.config/nekoland/files.ini`. A fixed NTFS data volume needed before login can use the optional
[UDisks2 boot mount](../data/system/ntfs-automount/README.md).

### File operations

`nekoland-fileop copy|move <folder> <path>...`, from `crates/ui/`, copies or moves files and folders
into a folder; files dropped on a folder on the desktop or in the Dock are moved with it, or copied when the folder is on another drive, so it
must be on the `PATH`. Its window shows only when the work takes more than half a second, with
how far it is and the time left, and comes up at once when a name is taken there: 略過,
保留兩者 (「季報 2.pdf」) or 取代, which for two folders is 合併 and asks again for the files
inside, optionally for every later clash. A file and a folder of one name do not overwrite
each other; the one replaced goes to the trash. When something fails it says why and offers
略過 or 重試. Copy `data/applications/io.github.koukeneko.Nekoland.FileOperation.desktop` to
`~/.local/share/applications/` for its name and icon. Each piece of work has its own window.

### File chooser

`nekoland-filechooser`, from `crates/ui/`, is the window programs open and save files in when they
ask `xdg-desktop-portal`: browsers, Flatpak and Snap applications, GTK 4's file dialog,
Electron, and GTK 3's native one, as Nekoland sets `GTK_USE_PORTAL=1`; a GTK 3 program that
builds its own `GtkFileChooserDialog` keeps GTK's. The places are on the left (recent files, the home folders, the bookmarks Files
keeps and mounted drives), the folder as a list or as icons with Files' thumbnails, the
types the program asked for at the bottom, with what is not of the chosen type shown faded
rather than hidden. Saving shows only the name and the folder until it is unfolded into the
whole window, and asks before replacing a file. Ctrl+L, or `/` or `~`, types a path; Ctrl+H
shows hidden files. It remembers the view, hidden files and the unfolding in
`~/.config/nekoland/file-chooser.ini`.

For a manual portal installation, copy these files and restart the session.
Adjust the executable path in the service file if needed.

| File | Destination directory |
| --- | --- |
| `nekoland-filechooser` | `/usr/local/bin/` |
| [nekoland.portal](../data/system/nekoland.portal) | `/usr/share/xdg-desktop-portal/portals/` |
| [D-Bus service](../data/services/org.freedesktop.impl.portal.desktop.nekoland.service) | `~/.local/share/dbus-1/services/` |
| [Desktop entry](../data/applications/io.github.koukeneko.Nekoland.FileChooser.desktop) | `~/.local/share/applications/` |
| [Portal configuration](../data/system/nekoland-portals.conf) | `~/.config/xdg-desktop-portal/` |

The chooser opens in the center of the screen. Positioning it over the requesting
application requires xdg-foreign. Type-ahead, path completion and dropped files
are currently unsupported.

## Terminal

[`nekoland-terminal`](../crates/ui/src/terminal/main.rs) groups shell and coding
agent tabs by status in the sidebar. Press **Ctrl+Shift+U** or select the count
in the title bar to jump to the next tab waiting for input. Agents can report
their state via OSC 7501 and shells via OSC 133.

## Market

`nekoland-store`, from `crates/ui/`, is Market: an app store over apt, Snap, Flathub and Homebrew, and
over the vendors' own apt repositories. An app found in several shows once, with a row per
source giving its version, size, how it updates and how it is confined; the picked row is
the one 安裝 uses, and an installed one can be switched for another. It reads AppStream,
`apt-cache`, snapd's socket and the `flatpak` and `brew` commands, so a source whose
command is missing is left out. Flathub apps go to the user's installation; apt and Snap
need an administrator, which it asks for through `nekoland-askpass` and `sudo -A`, once
for all a change runs, so the user must be in the `sudo` group. Adding a vendor's
repository (Ookla, Microsoft, Google) asks first and writes its key to `/etc/apt/keyrings`
and a `.sources` file to `/etc/apt/sources.list.d`; it is then listed under 其他套件庫,
where it can be removed.

### Icon and cursor themes

Under 外觀 it lists icon and cursor themes, those installed and
the most downloaded on Pling (gnome-look.org), through Pling's OCS API. Installing one
unpacks its archive with `tar` (or Python's `zipfile`) into `~/.local/share/icons` and runs
nothing in it; what Market installed is kept in `~/.local/share/nekoland/market.json`, so
that it can be removed whole. A cursor theme's page fetches the pack to try its cursors on
before it is installed; an icon theme's page draws the Dock's applications in it. 套用 sets
`icon_theme` or `cursor_theme`, and GNOME's matching setting, as Settings does.

### Local Debian packages

`data/applications/io.github.koukeneko.Nekoland.Store.desktop` puts it among the applications, as the
program that opens `.deb` files, which it is also given on its command line
(`nekoland-store app.deb`). A package file's page (`crates/ui/src/store/deb.rs`) shows what
`dpkg-deb -f` reads from it, what `apt-get --simulate` would install or remove with it, and
whether the installed version is older, the same or newer; 安裝, 更新, 重新安裝 or 降級 runs
`apt-get install` on the file under the same `sudo -A`, so that its dependencies come from
the repositories. A package for another processor, or one whose dependencies apt cannot
find, says so in place of the button.

### Browsers

Nekoland comes with no web browser. Market's 瀏覽器 page lists the ones it can install on
this computer (`crates/ui/src/store/browsers.rs`): each from Flathub, the Snap Store, Ubuntu or its
vendor's repository, whichever this computer has, with its icon fetched from Flathub; the
first one installed becomes the default for web links. At each login the compositor runs
`nekoland-store --choose-browser`, which ends at once if there is a browser or the choice
was skipped (`~/.local/state/nekoland/browser-choice-skipped`), and otherwise asks for one:
the same browsers in a new order each time, none picked, the one picked installed, made the
default and opened. While there is none, Settings' 預設應用程式 shows 網頁瀏覽器 as 未安裝,
with 取得 opening Market's 瀏覽器 page.

## Calendar

`nekoland-calendar`, from `crates/ui/`, is a small calendar of GTK's and libadwaita's own widgets
with no styling of its own: a month, the chosen day's events, kept in
`~/.local/share/nekoland/calendar.tsv`, a search, a menu and a dialog to add one. It is
there to try the look on an application that knows nothing of it;
`data/applications/io.github.koukeneko.Nekoland.Calendar.desktop` puts it among the applications.

## Preview

`nekoland-preview`, from `crates/ui/`, is 預覽程式: PDFs and pictures, as the Mac's Preview opens
them, with its menus and keys (⌘ is Ctrl, ⌥ is Alt), one file or many in a window. The
sidebar shows thumbnails, a PDF's 目錄, its 標示重點和附註 and 書籤, or a 聯絡表 of them all;
pages are dragged in it to reorder them, and files dropped on it are added or inserted. A PDF
is drawn by poppler, scrolled as one column or shown a page or two at a time, sharp at any
zoom; its text is chosen, copied and found (Ctrl+F, Ctrl+G), its links and forms work, and
it is marked with 標示重點, 底線 and 刪除線, notes, text boxes, shapes, sketches and
signatures (drawn or made from a picture), and 塗黑, which takes the text under it out of
the file when it is saved. Pages are rotated, cropped, deleted, inserted from a file, a
scanner (`scanimage`) or as blank pages, and a PDF gets passwords and permissions or is made
smaller (`qpdf`). Pictures are turned, flipped, cropped, resized, colour-adjusted, given a
profile, chosen from with 矩形選取, 橢圓形選取, 套索, 智慧型套索 and 即時 Alpha, and drawn on.
Changes are saved when the window closes, the file kept first among 所有版本 to go back to;
輸出 writes PNG, JPEG, TIFF, BMP, PDF, HEIC (`heif-enc`), JPEG 2000 (`opj_compress`) or
OpenEXR (ImageMagick). 檢閱器 (Ctrl+I) shows a file's details, EXIF and keywords
(`exiftool`), a PDF's permissions and annotations. 從剪貼板新增, screenshots (`grim`,
`slurp`), 列印, the 放大鏡 and 幻燈片秀 are there too; formats gdk-pixbuf cannot read are
converted by ImageMagick, and an Illustrator `.ai` is read as the PDF it holds.

## Task Manager

`nekoland-tasks`, from `crates/ui/`, is the task manager, in five pages chosen in the header bar, or
at the bottom of a narrow window. 處理程序 has meters across the top, the CPU, memory, disks,
network and a GPU where there is one, over the last minute, and below them each application
with its processes, then the user's other processes, read from `/proc` every second. Pressing
the CPU, 記憶體 or 磁碟 meter sorts the table by it and draws each row's share as a bar. 結束
(Delete) asks an application to quit as the Dock does, or sends a process SIGTERM; 強制結束
kills it after asking. An application whose window does not answer the compositor's ping
within three seconds is marked 沒有回應. It asks the compositor through `nekoland msg tasks`,
which lists each window's process, application and whether it answers, and `quit-app` and
`force-quit-app`. 效能 shows one device at a time, its curve and what `/proc` and `/sys` tell
of it; 詳細資料 lists every process on the machine in columns to sort by; 啟動 switches the
`autostart` commands on and off, one switched off being kept in
`~/.config/nekoland/autostart-off.toml`; 服務 lists systemd's services, to stop, start and
restart. Ctrl+F searches a list, and `NEKOLAND_TASKS_PAGE=performance:gpu` opens on a page,
and on a device of 效能.

## Disk Usage

`nekoland-disk`, from `crates/ui/`, is 磁碟用量: where a folder's space went. A place in its sidebar,
a folder chosen or dropped on it, or a folder opened with it is scanned on a thread of its
own, staying on its disk, counting the blocks each file takes and a file with several names
once, and leaving out the places listed under 排除的位置. It is drawn as a sunburst or a
treemap, beside a list that sorts by name, date or size, searches the folder shown or the
whole scan and filters by kind and size, and an inspector of what the pointer is on. A
folder's many smallest files are drawn as one item. 快速查看, 在「檔案」中顯示, 複製路徑 and
丟到垃圾桶 act on one item; 清理清單 gathers several to put in the trash together. Each scan is
kept in `~/.local/state/nekoland/disk`, five of each folder, for 最近的掃描 and for comparing
with a later one; 儲存掃描檔 writes one as a gzipped `.nekoscan` to open elsewhere.

## Disks

`nekoland-disks`, from `crates/ui/`, is 磁碟: the drives and what is on them. `lsblk` and `losetup`
are read every three seconds, and each drive's partitions and free space are drawn side by
side as wide as they are large, with how full each is, beside a list of them. Choosing one
shows what can be done to it: 掛載 and 卸載, 停用 or 啟用 for swap, 調整大小
for ext4, Btrfs, XFS (larger only) and NTFS, 檢查檔案系統, 格式化 to ext4, Btrfs, XFS, exFAT, FAT32,
NTFS or swap, quick or written over with zeros, 新增分割區 in free space, and 建立分割表 on a
drive with none. The drives built into the computer are mounted at `/mnt/<label>`, as Windows
gives each a letter: `nekoland-mount` (`data/programs/nekoland-mount.sh`) mounts them at boot
for every user, and 掛載 and 格式化 mount one there too. Everyone may write to them: a new ext4,
Btrfs or XFS has a root folder anyone may add to, as `/tmp`; on exFAT and FAT, and on NTFS for
what Windows wrote, every file is everyone's, while what Linux writes to NTFS keeps its owner.
A partition `/etc/fstab` names is mounted where it says, and external drives through
`udisksctl`. What `udisksctl` may not do, and all the rest, is done as root through `sudo -A`, asking for the password with `nekoland-askpass`; the partition the system runs from
is not unmounted or formatted. An external drive can be 退出; the menu reads its SMART data
(with `smartmontools`), times it, writes it to a `.img` or `.img.zst` and writes one back, and
清除磁碟 wipes it. 開啟映像檔 makes a loop drive of an image, shown under 映像檔. A job's
progress is shown in the bar over the buttons, with 取消.
