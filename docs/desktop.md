# Desktop guide

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

See [shortcuts](commands.md) for keyboard controls and [configuration](configuration.md)
for the corresponding TOML options.

[Dock](#dock) ·
[Notifications](#notifications) ·
[Launcher](#launcher) ·
[Menu bar](#menu-bar) ·
[Desktop](#desktop) ·
[Overview](#overview) ·
[Motion](#motion) ·
[Touchpad gestures](#touchpad-gestures) ·
[Glass](#glass)

## Dock

The Dock starts with the applications button and pinned apps. Separators divide
them from other running apps, pinned folders, minimized windows and the Trash.
Icons use a consistent size with theme margins trimmed. A dot marks each running
app and a longer dot marks the active one.

- **Open or switch apps.** Click an icon to start the app or bring its windows
  forward, including minimized windows and windows on other desktops. The icon
  pulses until the new window appears. Hover for the app name and live window
  previews. Select a preview to switch to that window or close it.
- **Manage apps.** Right-click to list windows, open a new one, pin, hide or quit
  the app. Drag a running app into the pinned group to keep it there. Drag pinned
  icons to reorder them or drag them out to remove them.
- **Restore windows.** Minimized windows animate into the Dock beside the Trash
  with the Genie effect. Click a live thumbnail to restore the window.
- **Adjust the Dock.** Drag either separator to resize. Right-click it to open
  Settings, change the edge or toggle auto-hide and magnification. Magnification
  enlarges icons nearest the pointer and widens the Dock. With it disabled, the
  hovered icon lifts instead. A side Dock runs vertically and opens panels beside it.
- **Organize folders.** Drag folders from a file manager into the Dock. Drag to
  reorder or remove them. Right-click a folder to change sorting, show its icon or
  a stack of recent items, and open it as a fan, paged grid or list with submenus.
  Side Docks use the grid.
- **Drop files.** Drop files on an app to open them or on the Trash to discard
  them. Right-click the Trash to empty it after confirmation.

## Notifications

Nekoland serves `org.freedesktop.Notifications`. Banners appear under the menu bar.
Hover to keep a banner visible, click it to run the default action or use the
buttons on the right. Critical notifications stay visible until answered and
can bypass Do Not Disturb.

When an application offers KDE's `inline-reply`, choose 回覆 and type your reply.
The field supports Fcitx. Return sends `NotificationReplied`. Escape or a click
outside cancels the reply.

Click the bell or clock to toggle Notification Center. Click outside or press
Escape to close it. The center keeps up to 50 non-transient notifications until
the session ends. Programs can close or replace their own notifications.

Expand a stack to see each notification's timestamp, title and text. Click an
entry to run its default action and dismiss it. Use × to dismiss an entry or
stack, 清除 to clear one application's expanded group, or 清除全部 to clear all.
The list scrolls when it exceeds the available height.

## Launcher

Press **Super+Space** to toggle `nekoland-launcher`. Clicking outside closes it.
The launcher supports input methods and searches localized application names,
commands and files in your home folder. The best match appears first. Other
results are grouped by kind. The preview shows details such as the file type,
size, date and location, or the image itself.

| Keys | Action |
| --- | --- |
| Ctrl+↑ / ↓ | Move between result groups |
| → | Accept the suggested completion |
| Ctrl+B | Search the web for the query |
| Ctrl+Y | Expand a preview, including images and the beginning of text files. Browse with the arrows and return with Ctrl+Y or Escape |
| ↑ in an empty field | Recall previous searches |
| Tab | Enter a searchable result such as 剪貼簿 or a file category, or move to the next result |
| Ctrl+1 / 2 / 3 / 4 | Open the application grid, files, commands or clipboard from an empty field |
| Ctrl+K / Ctrl+Return | List actions for the selection or run its second action |

### Search examples

| Query | Result |
| --- | --- |
| `/` | List filters for apps, commands, files, folders, PDFs, images, documents, music and movies. Chinese names also work |
| `kind:pdf report` or `/pdf report` | Restrict results to PDF files |
| `author:wang budget` | Match the indexed author and search for budget |
| `5 km to mi` or `3 坪 換成 m2` | Convert units. The launcher also calculates sums and percentages |
| `200 eur in usd`, `nt$1500 to jpy` or `100 美元 換成 台幣` | Convert currencies |
| `time in Paris`, `Japan local time` or `東京時間` | Show the local date, time and offset using system time zones |

LocalSearch indexes home-folder contents at login. Matches under 檔案內容 include
surrounding text. Combine a filter such as `/pdf invoice` with `name:`, `contains:`,
`author:`, `title:` or `tag:` (檔名, 內容, 作者, 標題 or 標籤). Tags come from
`localsearch tag`. The launcher also offers file, web and menu-item searches.
For English words, 字典 shows local WordNet definitions by part of speech.
Press Return to copy them. The installer supplies `wn`.

### Search privacy

- When Google suggestions are enabled, the launcher sends the query to Google
  after typing pauses. Change this in **Settings › 隱私 › Spotlight** or use
  開啟或關閉 Google 建議. The command preview shows the current state.
- Currency conversion requests rates from [ExchangeRate-API](https://www.exchangerate-api.com).
  Only the base currency is sent. Rates are cached for half a day.
- Use 清除搜尋紀錄 or **Settings › 隱私 › 清除** to clear search history. Add
  folders under 不搜尋的位置 to exclude them.

### Commands and saved items

Launcher commands can lock, sleep, restart, shut down, toggle dark mode and
[arrange windows](commands.md#window-management). Layouts include halves,
quarters, thirds, fourths and sixths, resizing and edge placement. Assign an
alias to find an item by another name.

Open a view directly with `nekoland-launcher --open=VIEW`. Views include `apps`,
`commands`, `clipboard`, `emoji`, `files`, `windows`, `snippets`, `quicklinks` and `notes`.

Snippets expand `{date}`, `{time}` and `{clipboard}`. Quicklinks replace `{query}`
with text following the keyword, as in `g nekoland`. Snippets, quicklinks and
notes live in `$XDG_DATA_HOME/nekoland/launcher.json`. The adjacent `clipboard.json`
holds up to 300 copied texts collected by `wl-paste --watch`. Entries marked
secret by a password manager are excluded.

Drag the field or footer to move the launcher for the session. It moves up
to avoid the Dock. Drag the bottom edge to set the results height, or double-click
to restore automatic sizing. Dragging a file onto the desktop, a Dock folder or
a window copies it there.

## Menu bar

Nekoland draws the bar along the top itself, as the Mac does:

- The cat on the left opens the system menu: Settings, sleep, restart, shut down, lock
  the screen and log out. Restart, shut down and log out ask first, in a dialog (`nekoland-confirm`, from `crates/ui/`).
- Then the active application's menu, by its name, built from the actions it
  exports on D-Bus (About, Settings, Keyboard Shortcuts, Quit) and what Nekoland
  does for any program (hide, hide others, show all).
- Then the application's own menus, when it exports them: Qt programs over KDE's
  appmenu protocol, GTK programs over `gtk_shell1`, X11 programs through the
  `com.canonical.AppMenu.Registrar` service Nekoland provides (Qt needs it to
  export its menus at all). Their dialogs keep the menus of their program.
- For a program without menus, File, Edit, View and Help menus as the Mac gives
  every application: the Edit menu's entries press the usual shortcuts for it.
- The Window menu, from Nekoland: minimize, zoom, move and resize, move to another desktop,
  and the program's windows. The Help menu searches every other menu as you type.
- On the right: the status items programs register as StatusNotifierItems, with their
  menus, and the X11 tray icons Wine's programs put in Windows' notification area, which
  open their own menus with the right button; the sound (through `wpctl`, when PipeWire
  runs) and the network; the control center; the clock; and at the very end the bell. The
  clock and the bell each open the Notification Center, and the bell is lit while it is
  open.
- The control center, as the Mac's, opens a panel on the menus' glass. At its top, what is
  in use, in the colours of the island's icons. Then tiles: the network, whose list of
  Wi-Fi networks joins one or turns Wi-Fi on or off through `nmcli`; Bluetooth, whether
  there is an adapter (it lists no devices yet); Do Not Disturb, which keeps notifications
  from coming up (they are kept in the Notification Center); dark, which sets the GSetting
  `org.gnome.desktop.interface color-scheme`; Night Shift, warm gamma ramps on displays
  that take them (not in a window); and a screenshot of the whole screen into Pictures,
  through `grim`. Under them, the display's brightness, through `brightnessctl`, when
  there is a backlight; the volume and the microphone, each icon muting it; the sound
  output and input, lists of PipeWire's to choose the default from; and what plays, from
  the first MPRIS player, with its cover and buttons. A tile that is on is solid ink.

A click opens a menu; then moving across the bar opens the others without clicking. A
press dragged onto an entry and let go chooses it. Submenus open beside their entry,
and stay open while the pointer heads into them. Ctrl+F2 opens the first menu for the
keyboard: the arrows move, also into and out of submenus, Return chooses, Escape
closes. It follows the desktop's dark or light setting.

## Desktop

The files in the Desktop folder lie on the wallpaper, under the windows, in columns from
the top right corner down, as on the Mac: a click chooses one, a double click opens it.
Shift or Ctrl and a click adds to the choice, and dragging over the desktop draws a box
that chooses what it touches. What is chosen drags as files: into a folder on the
desktop, onto the Dock (the Trash, an application, a kept folder) or into a window.

With the desktop chosen, the arrows and a typed letter move the choice; Return or F2
renames in place (the name without its extension is chosen, and the input method
types into it); Super O opens, Delete or Super Backspace puts in the Trash, Super I
shows the file's properties in Files, and Super Shift N makes a new folder. Super C
copies the files for pasting in Files or a window, Super V pastes what was copied or
cut there into the Desktop folder, Super D makes a copy beside each, and Super A, with
something chosen, chooses everything; Ctrl does the same as Super. Space or Super Y shows the last
file chosen in Quick Look, a panel over the windows with the picture, the start of the
text or the kind, size and date, which follows the arrows and closes with Space or
Escape. A right click on a file opens its menu, with the same and the applications that
open it; on the desktop itself, to make a new folder, paste, sort the files or change
the wallpaper. Sorting by 無 keeps each file where it is dragged to, in the cell nearest,
remembered in `desktop-places.toml` beside the configuration.

### Live wallpapers

Settings › 桌布 › 動態桌布 plays the video, web and scene wallpapers of a Steam copy of
Wallpaper Engine as the desktop, through Paper Engine (`third_party/paper-engine`,
GPL-3.0-or-later), which install.sh installs with Nekoland: turned on, Paper Engine plays from
then and at login, and its picker, opened from there, chooses the wallpaper and browses the Steam
Workshop. Scene wallpapers follow the pointer for parallax over
the windows too, asking `nekoland msg cursor` where it is. A still of the wallpaper becomes
`wallpaper`, for the lock screen and the overview; turned off, the picture before comes back.

### File previews

Resting the pointer on a file on the desktop, in a stack opened from the Dock or in a
Nautilus window, shows
what is known of it on glass, as FinderHover does on the Mac: by kind, a photo's camera,
lens and exposure, a video's or song's streams, a document's pages, an archive's or
disk image's contents, a font's glyphs, a folder's git branch and changes, a program's
architecture, the lines of code, and so on; then where it was downloaded from, its
dates, its details, where it is with how full the disk is, its tags and a note, kept in
the `user.xdg.comment` attribute. Clicks go through the panel to what is under it;
holding Alt keeps it still to click a value and copy it, or the note to type in it. What is read comes from exiftool, ffprobe,
pdfinfo, bsdtar, sqlite3, git and file, and a font's sample from HarfBuzz's hb-view, each
left out when it is not installed. Which file in Nautilus is pointed at is read from its
accessibility tree, through at-spi2-core. Settings lists each kind's fields, beside the
panel as it would show, to leave any of them out.

## Overview

Super, or the overview's key, spreads the desktop's windows apart where they are, each
named under it, as Mission Control does. Where the menu bar was, a strip of the same
glass names the desktops, the current one marked, with a button at the right end that
adds one. Pointing at the strip grows it down, and the windows move down to make room:
each desktop is shown small, wallpaper and windows as they are, and the add button is a
smaller one of the wallpaper alone, under a plus. A desktop added comes out of that
button to the end of the row as the others move over for it. A click on a desktop
goes to it and leaves the overview. A window dragged onto a desktop goes there, onto the
add button to a new desktop; the bar opens up for it. A desktop pointed at shows a button at its corner
that takes it away, its windows going to the desktop before it.

### Applications

Super+A, the Dock's first button, or typing in the overview shows the applications in
place of the windows, as GNOME does: the desktops' bar stays open above them, a search
field under it, and every application a page at a time, turned with the wheel, the
arrows or the dots. Typing narrows them down by name, keyword or command, and Return
starts the first. A click starts one on the desktop shown; one dragged onto a desktop
starts there, onto the add button on a new desktop, and onto the Dock is kept in it,
where the Dock makes room for it. The windows stay where they are behind the
applications, blurred by the glass these are on.

The search field and a folder's name take an input method: with Fcitx5 running, what
is being composed shows underlined in the field and its candidates in a row under it,
as Nekoland draws them.

`apps_view` shows them other ways instead, without the desktops' bar: `launchpad`,
pages of icons over the whole screen with the search field above; `shelf`, one long
page, the latest started first and the rest under the name of their kind; `sidebar`,
the kinds in a list on glass at the left, with the latest started, and the icons of
the one chosen beside it. On the long page the wheel scrolls, the arrows move from one
application to the next and Return starts it. On a display with room for more than
seven by five icons, the pages are shown larger to fill it, icons, names and all, as
Launchpad is.

The applications are arranged by dragging, as on the Mac's Launchpad: one dropped
between others goes there, the others making room; onto another, the two make a folder
named after its kind; onto a folder, it goes in. A dragged icon held at the grid's side
turns the page. A folder opens under its row, the rows parting for it, in as many rows as there is room for over the Dock and pages turned by scrolling for the rest; its applications are reordered there or
dragged out, and a click on its name changes it. The arrangement is kept in
`app-grid.toml` beside `config.toml`. A right click on the grid opens a menu to arrange
it or put it back as it was, except on an application that came with the system:
Nekoland's own, or one that runs in a terminal.

## Motion

What is on screen moves to where it goes on springs, as iOS moves what it shows, and it is
Nekoland that moves it, so a program has it whatever drew its window: GTK, Qt or X11.

- The applications, however `apps_view` shows them, come in from a little larger than
  they are, as a phone's icons come home, and leave the way they came.
- On their pages each icon is a picture the GPU keeps, so that none of this is drawn
  again as it moves: an icon grows under the pointer and gives under a press; a dragged
  one comes to the pointer from its place and flies home from where it is let go; the
  others glide apart for it and close up behind it; the pages slide a screen apart; and
  the icons shake, each turned a little, while they are arranged. The icons are drawn
  ahead of time, a few a frame while nothing is shown, so showing them waits for none.
- A desktop picked in the overview is gone to as the overview closes, without the
  desktops sliding past each other as well.
- A new window grows a little as it fades in, as the Mac's do, and so does one brought
  back from being minimized other than from the Dock. One whose application was started
  from its icon among the applications opens out of that icon.
- A window that closes leaves its picture where it was for a moment, shrinking as it fades.
- A window maximized, made fullscreen, put in a half or another part of the display, or
  put back, glides from where it was to where it goes, stretched until its program has
  drawn it at the new size.
- Going to another desktop slides the one left out to the side as the other slides in.
- A menu or a popover, an application's own among them, grows out of what it was opened
  from, and its glass with it.

Minimizing a window draws it into the Dock. The overview spreads windows apart.
[GTK controls](appearance.md#gtk-4-and-libadwaita) also animate when pressed.
Set `animations = false` to disable compositor animations. In **Settings › 協助工具**,
減少動態效果 also updates GNOME's `enable-animations` for GTK applications.

## Touchpad gestures

As on the Mac's trackpad, what a gesture moves follows the fingers while they are down and
goes on from where they lift, at the speed they had, on the same springs as the rest:

- Three fingers (or four, `swipe_desktops`) swiped left or right take the desktops with them,
  the one coming in beside the one going, as far as the fingers go, at most one desktop a
  swipe. Lifted past halfway, or flicked however little, they go on to it; otherwise they go
  back. Past the first or last desktop the view gives a little, less the further it is
  pulled, and comes back. In the overview the same swipe goes to the next desktop as it lifts.
- Swiped up (`swipe_overview`), the overview opens as far as they go, the windows spreading
  apart and the desktops' bar coming down; swiped down in it, it closes the same way.
  Swiped down on the desktop (`swipe_app_windows`, off unless set, as App Exposé is on the
  Mac), only the application in front spreads its windows.
- The thumb and three fingers pinched bring the applications in (`pinch_apps`), as
  Launchpad, as far as the fingers have come together, and spread take them out the same
  way; let go, they go on in or out by how far they went and how fast. Spread on the
  desktop, they show it (`spread_desktop`): the windows go aside to the nearer edge of the
  screen as far as the fingers have spread, a strip of each left showing, and once let go
  stay aside or come back the same way. Pinched again, or a strip clicked, they come back;
  the desktop under them takes clicks meanwhile.
- Two fingers swiped left in from the touchpad's right edge bring the Notification Center
  in as far as they go, and swiped right take it out (`swipe_notification_center`); let go,
  it goes on in or out by how far it came and how fast. Where they landed is read from the
  touchpad itself, as libinput only begins the scroll some 150 ms on, when they are well in
  from the edge.
- With `three_finger_drag`, as the Mac's accessibility setting, three fingers drag what is
  under the pointer; lifted and put back within half a second, they drag on. The swipes set
  to three fingers then take four.

The fingers' movement is read before pointer acceleration, so that what follows them stays
under them however fast they go: about 35 mm across take the view a whole desktop over,
26 mm up open the overview, and fingers lifted faster than some 50 mm a second go on the
way they went, libadwaita's measures. Gestures Nekoland does not take, a two-finger pinch among
them and swipes of a number of fingers no gesture is set to, go to the window under the
pointer through `pointer-gestures`, for browsers and picture viewers to zoom and turn with.
With `animations = false` nothing follows the fingers: the overview opens or closes as soon as
the way they go is known, and the desktop changes as they lift. Settings' 滑鼠與觸控板 sets them
all under 手勢.

## Glass

Nekoland's glass is called Catseye（貓眼）. The menu bar and its menus, the Dock,
notifications, the overview's desktops and what `glass` names are drawn over a blur of what is behind it,
saturated to 180% as Apple's macOS design kits have the menu bar's glass, and faintly
lighter toward its top. What
`glass` names draws its own colour on top, so it has to be translucent for the glass to
show; the styles in `data/themes/` are. Nekoland's own surfaces take a tint. The menu bar and the
Dock have a tint and blur of their own; all other glass, GTK's menus and sidebars among it,
shares one, and Settings' 外觀 page sets both. In the dark, Nekoland's own glass keeps 60%
of its tint, and so do GTK's menus, sidebars and alerts in its style, as the Mac's dark menus let about half of what is behind them through, measured
on its screenshots from Monterey to Tahoe, where its light ones let about a fifth. Nekoland's
menus and panels have the Mac's edge since Big Sur, a dark line with a light one inside it,
and cast a shadow as a window with the focus does. Glass behind a bar that spans the whole output has square corners.
An input method's candidates that ask for a blur through `ext-background-effect-v1`, as
Project Key's do, get the same glass, with the corners its region gives.

Behind every window is glass of what is under it, blurred, as Windows' Acrylic is: what a
window leaves see-through, as sidebars and menus in Nekoland's GTK look, shows the windows
behind it and the wallpaper. Each window has a blur as large as itself, drawn again only
when what changes under it is near enough to show. An application's menus float over the
windows on the same glass.

GTK 4's menus are as the Mac's: a submenu opens beside its menu, on the right or, without
room there, on the left, instead of sliding in over it, and no popover has an arrow. GTK
leaves both to each program, so `libnekoland_menus.so`, from `crates/menus/`, is loaded into what
Nekoland starts through `LD_PRELOAD`, from beside the `nekoland` binary, and changes each
popover as it is made. A button a program opens a popover from itself, as a browser's site
menu, is solid ink while the popover shows, as GTK's own menu button is: the library marks
it, a plain button having no state a stylesheet could go by. It reaches programs linked with GTK 4.14 or later, not those that
load GTK while running, as Python and GJS programs do; others are left as they are.

Text is drawn as the Mac draws it on a dense display: unhinted, with grey edges, and
heavier than regular, where the Mac thickens every outline. Nekoland's own text, and
GTK's in Nekoland's look, is Ubuntu Sans, or the family `font` names, at Medium where it
names no weight; Noto Sans CJK, a CFF font, is thickened by 0.4px by FreeType, through
`FREETYPE_PROPERTIES` in what Nekoland starts, unless that is set already.

On a computer whose GPUs have no render node, such as a Hyper-V VM, GTK 4 programs that
Nekoland or D-Bus starts draw with Cairo, through `GSK_RENDERER=cairo`, unless that is set
already: GTK's OpenGL on llvmpipe costs each of them some 150 MB more.
