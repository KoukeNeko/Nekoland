# Sessions and sharing

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

See [lock screen options](configuration.md#lock-screen), [power settings](configuration.md#power-and-battery)
and [background agent permissions](automation.md#permissions).

[Screen lock](#screen-lock) ·
[Login window and switching users](#login-window-and-switching-users) ·
[Power and idle behavior](#power-and-idle-behavior) ·
[Screenshots and screen sharing](#screenshots-and-screen-sharing) ·
[Privacy indicators](#privacy-indicators) ·
[KoukeDrop](#koukedrop) ·
[Remote desktop](#remote-desktop)

## Screen lock

The menu, Super+L and `nekoland msg lock` lock the screen, and so does sleeping and,
when Settings' 鎖定畫面 says so, or `lock_after` in seconds, a time without input, unless a
program such as a video player keeps the screen awake. A locker program locks it through
`ext-session-lock`, `nekoland-lock` unless `lock` names another, such as swaylock; while
it is locked only the locker is drawn and takes keys, except for switching virtual
terminals and quitting. A locker that goes away leaves the screen locked, and a key
starts it again.

`nekoland-lock` shows the wallpaper a little nearer and blurred, under ink, with the time,
the date, the user's name and a field for the password, in one of three styles — 靜, 海報
and 錶面 — with the clock's colour and weight, the widgets (the battery and what plays),
the notifications that came in while locked and a message as Settings' 鎖定畫面 makes
them, over a preview `nekoland-lock --preview FILE WIDTH HEIGHT` draws. The compositor
keeps those notifications in `$XDG_RUNTIME_DIR/nekoland-lock-notices` for it, emptied as
the screen locks. PAM checks the password through the
`nekoland-lock` service, `data/system/nekoland-lock.pam` in `/etc/pam.d`. Enter checks it,
Escape clears it; a wrong one shakes the field red. The right one lifts the ink off the
wallpaper before the desktop shows.

## Login window and switching users

greetd shows Nekoland's login window on the first console: `nekoland --greeter`, run as
greetd's own user, locks at once with `nekoland-lock --greeter`, which draws the lock's look
with the people who can log in (uid 1000 up to `UID_MAX`, with a shell to log in with), each
with their picture (AccountsService's, else `~/.face` where the login window can read it) or
initial and 已登入 under those with a session already. Choosing one asks for their password,
Escape or 取消 going back; greetd checks it through PAM (its `greetd` service, which unlocks
the login keyring) and starts `nekoland-session`, which reads the login's profile and runs
Nekoland, its log where a login on the console keeps it. Sleep, restart and shut down are
under it. Its look comes from `/etc/nekoland/greeter.toml`, the keys of the lock's in
`config.toml`, Ubuntu's wallpaper unless that names another. Should Nekoland or its login client fail to start
there, greetd's text login `agreety` takes its place.

The menu's 切換使用者⋯, the lock screen's button and `nekoland msg switch-user` lock the
session, then bring up a login window beside it: one waiting at the seat already, or greetd
started on the next free console by `nekoland-login@.service`, which polkit lets the person
at the computer start (`data/system/polkit/50-nekoland-login.rules`). Choosing someone who is
logged in switches to their session, where their own lock asks for the password; anyone else
logs in there. The session switched away from keeps running and draws nothing until it is
shown again. 登出 names the person whose session it ends. Settings' 自動登入 sets greetd's
initial session, logged in as the computer starts; a session that ended locked starts locked.
`install.sh` sets it all up; the first console's getty, and its autologin, give way to it.

## Power and idle behavior

Nekoland takes the power button and the lid from logind, through an inhibitor lock, and
does what `power_button` and `lid_close` say; closing the lid does nothing while another
display is connected. A time without input can also turn the displays off, until the next
input, and put the computer to sleep, locked as it wakes.

## Screenshots and screen sharing

Screenshots and screen sharing go through `wlr-screencopy` and `ext-image-copy-capture`:
`grim` takes pictures, of a display or of one window, `wf-recorder` records videos, in H.264
or HEVC on the GPU, with the system's sound, the microphone or both, paused in parts that
`ffmpeg` joins, and `xdg-desktop-portal-wlr`, which
`data/system/nekoland-portals.conf` picks, shares a display or a window for programs that ask
the portal, such as browsers and Discord. What to share is chosen in
`nekoland-screenshare`, a window of thumbnails of the windows and the displays; windows
are told apart by `ext-foreign-toplevel-list`. Copy and paste works
between X11 and Wayland programs.

## Privacy indicators

While a program uses the hardware, an island shows left of the clock, as the Mac's Dynamic
Island and the menu bar's indicators in macOS 27 do. It is a capsule on the bar's
glass, a little lighter on a dark bar and darker on a light one, as the capsule macOS 26
puts behind a chosen item of its bar, holding an icon for each thing in use, in that thing's
colour:

- green for a camera
- orange for a microphone
- purple for the screen shared
- blue for the keyboard and mouse, read from `/dev/input` or driven through `/dev/uinput`
- teal for an authorized background agent driving windows

The capsule stretches as uses come and go. When something starts being used, the island
grows out for a moment to say who uses what, as the iPhone's does, then goes back. That
moment takes no clicks.

Pressed, the capsule grows into a list of the programs using them, with a little spring,
and shrinks back once closed. Each row has the program's icon, its name and what it uses:

- A program's row goes to its window (or, for a background agent, the window it is driving).
- Its round button opens the privacy settings, or for screen sharing and background agents, stops them at once.

Who records is asked of `pactl`, and whose camera or screen share PipeWire carries is asked
of `pw-dump`. The rest is read from the files the user's processes hold open.

Programs in a sandbox such as Flatpak's connect through `security-context-v1` and are
kept from what reaches other programs: input methods, virtual keyboards, the clipboard
manager protocol, other programs' windows, screen capture and the lock.

## KoukeDrop

**Testing status.** The transfer flow has been tested in simulation.
[Testing on physical devices is pending](https://github.com/KoukeNeko/Nekoland/issues/1).

KoukeDrop (`nekoland-koukedrop`) sends files to nearby iPhones, iPads and Macs as AirDrop
does, and to and from Android phones as Quick Share does. Its window looks for devices
while it is open, rings going out from its icon behind them; a file dropped on a device,
or chosen after clicking it, is offered to that device, whose tile shows 等待中…, the PIN
an Android phone shows too, then a ring filling as it goes, 已傳送 or 已拒絕. Clicking a
tile while a file is going stops it. Files' 分享, its KoukeDrop row (a drop on it or a
click) and `nekoland-koukedrop --share FILE...` open a share sheet of the same tiles.
允許下列對象探索我, in the window, in Settings' KoukeDrop page and as the Control Center's
KoukeDrop tile, is 關閉 or 所有人 for ten minutes, as on the Mac. A device asking to send
shows a banner, 「Mika 的 iPhone」想要分享「IMG_0412.png」, with 拒絕 and 接受, and the PIN
to check for Android; it comes through Do Not Disturb, and dismissing it declines. What
comes is put in Downloads, with a notification that shows it in Files; a link sent is
opened and text is copied.

### Wireless connections

For the Apple devices it borrows the computer's Wi-Fi card while it looks for devices or
may be found, through [owly](https://github.com/t4t5/owly) (`third_party/owly`, MIT, at
b611c30 without its packet captures; its JSON gives devices' models, offers' sizes and
receiving's progress here, as `third_party/owly/docs/cli-json.md` says): owlyd, a system service D-Bus starts, runs Apple
Wireless Direct Link on the card, and `data/programs/koukedrop-engine.py` runs `owly radio up`,
`owly browse`, `owly receive` and `owly send` over it. Some cards stay on Wi-Fi meanwhile,
sharing the router's channel, which has to be 6, 44 or 149; others leave Wi-Fi until it is
given back. `owly doctor` says which, and owly's README lists the cards tried. A phone
finds the computer on TCP 8771 on `awdl0`, which the rules Settings keeps in ufw let in
(`nekoland-settings --firewall-sync`, as for 共享). Devices are told apart by their
address, so two of one name are two. Settings'
KoukeDrop page turns each kind of device off. Quick Share needs no card of its own: it
goes over the network the computer is on through
[rquickshare](https://github.com/Martichou/rquickshare)'s `core_lib`
(`third_party/rquickshare`, GPL-3.0) in `nekoland-koukedrop-quickshare` (`crates/quickshare/`).
Both run as programs of their own, which the app talks to in JSON lines. Received files'
names are kept to their last part, so a sender can't write outside Downloads.
`NEKOLAND_KOUKEDROP_SIMULATE=1`, or `simulate = true` in `~/.config/nekoland/koukedrop.toml`,
shows made-up devices instead, which take, decline and ask for a PIN as real ones do;
`nekoland-koukedrop --simulate-incoming` has one of them ask to send a photo.

## Remote desktop

Other computers come in over RDP through xrdp and xorgxrdp, whose X server Nekoland
covers as a window without a frame, following its size as the client's window changes.
Settings' 共享 page installs xrdp (with `xorgxrdp` and `pipewire-module-xrdp`, left off)
and removes it, its configuration too when that is chosen, turns the `xrdp` service on and off, through `sudo -A` and
`nekoland-askpass` (not from inside an xrdp session, which would end it), shows the
address and port to connect to, and gives xrdp sessions Nekoland by writing `~/.xsession`, which
xrdp's session script runs; one already there is kept in `~/.config/nekoland/xsession`
and put back when the session is set to the system's again.
The same page has 遠端登入, which turns OpenSSH's server on and off (`ssh.socket` where
there is one) and shows the `ssh` command to reach this computer with. 檔案共享 installs Samba
(left off) and removes it, with the share, the Samba password and what was set up for
them when that is chosen, and shares the Public folder over SMB as
`Public-USER`: turning it on asks for a Samba password, adds the person to `sambashare`,
turns on users' shares in `/etc/samba/smb.conf` and starts `smbd`.

### Firewall

As on a Mac, what is turned on there is let through the firewall (ufw, 網路's 防火牆)
from the LAN only, the private networks, on the ports its configuration has, and taken
out again as it is turned off or removed. A system path unit,
`nekoland-firewall-USER.path`, which `install.sh` and Settings set up, brings the rules
up to date (`nekoland-settings --firewall-sync USER`, as root) whenever SSH's, xrdp's or
Sunshine's configuration changes, a service is turned on or off, by hand too, or the
firewall is turned on, and at boot; ufw keeps them while it is off. A port changed in
`sshd_config` or `xrdp.ini` is put in effect then too, by restarting the service, and
the page shows the ports as they are each time it is shown.

### Sunshine and Moonlight

遠端登入 also has Sunshine, for Moonlight clients. Settings installs it from LizardByte's
newest release, the package built for this Ubuntu (its SHA-256 checked), with a udev rule
that gives the person its virtual input devices and lets its ports through the firewall
from the LAN (it turns on and off without a password), and removes it again, with its
settings, paired devices and login when that is chosen. Turned on, it runs as a user service, either streaming the
desktop at the computer (`nekoland-sunshine.service`) or a session of its own
(`nekoland-remote-session.service`): `nekoland --headless`, a compositor with no display
of its own whose screen, `HEADLESS-1` (1920×1080 unless the configuration gives it a mode),
is drawn only into the frames Sunshine asks for over wlr-screencopy, which starts locked,
takes input only from Sunshine's devices, and keeps running after logging out (lingering).
The desktop at the computer then ignores those devices. Each client gets a screen of its
own size: Settings gives Sunshine prep commands (`global_prep_cmd`, unless it has its own)
that run `nekoland msg stream-mode WIDTHxHEIGHT@HZ` with the client's size and rate as it
connects and `nekoland msg stream-mode` as it leaves. `HEADLESS-1` takes that size and
rate exactly; the desktop at the computer puts its main display in the mode nearest it,
the client's own size when it has one, else the smallest that holds it. The page sets Sunshine's web
login, pairs a device that is waiting with the PIN Moonlight shows, removes paired ones,
and edits `sunshine.conf`; the login is kept in the keyring.

### xrdp session behavior

Nekoland knows the session by xrdp's `XRDP_SESSION` and, as on a console, names itself
to the portals and to the services D-Bus starts. Sleep, from the menu, the power button
or idleness, only locks the screen there, since the computer is elsewhere. Frames are
drawn only when something in them changed, and only that is sent to the X server, so
that xrdp encodes no more. The cursor is xrdp's, drawn by the client: the cursors
programs name show as they are, and one a program draws itself as the arrow. With
`wl-clipboard` and `xclip` installed, text copied on either side can be pasted on the
other; other kinds of content stay where they were copied. Sound needs xrdp's PipeWire
module, `pipewire-module-xrdp`.

xrdp draws in software, so glass is slower than on a console. All of the client's
monitors are one display to Nekoland. The user's D-Bus services serve one session at a
time: logged in on the console and over RDP at once, the services started last follow the
session that started last.
