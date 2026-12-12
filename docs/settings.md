# Settings

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

Open **Settings** from the system menu or run `nekoland-settings`. The application
uses GTK and libadwaita. For a manual installation, copy the
[desktop entry](../data/applications/io.github.koukeneko.Nekoland.Settings.desktop)
to `~/.local/share/applications/` to make it appear in the application list.
See the [configuration reference](configuration.md) to edit settings directly.

[Desktop and displays](#desktop-and-displays) ·
[Networking](#networking) ·
[Fonts and sound](#fonts-and-sound) ·
[System administration](#system-administration) ·
[Backups](#backups) ·
[Windows apps](#windows-apps) ·
[Device Manager](#device-manager)

## Desktop and displays

| Page or group | Controls |
| --- | --- |
| Desktop | Four application views, Dock, menu bar, notification duration, hot corners and wallpaper |
| Windows | GTK title bar actions, edge tiling, window gap, pointer focus and arrangement shortcuts |
| Appearance | Light and dark styles, icons, cursor theme and a [GTK widget preview](appearance.md) |
| Displays | Display order, EDID name, resolution, brightness, refresh rate, rotation, frame counter, color profile and Night Shift scheduling |
| Input | Keyboard, mouse, touchpad, middle-click paste and text cursor blinking |
| Accessibility | Cursor size, high contrast, reduced motion, Orca and screen zoom |
| Privacy | Recent files and portal permissions for camera, microphone, speakers, location, screenshots, background activity and notifications |
| Applications | GIO defaults for links and file types, terminal and login items |
| Remote access | [RDP access and session selection](sessions.md#remote-desktop) |
| System information | Computer details and battery health |

## Networking

The Wi-Fi and 網路 pages use NetworkManager through `nmcli`. Connect or disconnect
Ethernet ports and inspect their IPv4 and IPv6 addresses. Connection details
include automatic connection, metered mode (低數據模式), IPv4 via DHCP or manual
configuration, DHCP renewal, IPv6, DNS servers, search domains and MTU. You can
also disable IPv4, set a private Wi-Fi address and copy a saved network password.

For a port managed by systemd-networkd via netplan, 改用 NetworkManager runs
`nekoland-hand-over-network`. See [network changes during installation](installation.md#system-changes).

### VPN

The VPN page has the OpenVPN and WireGuard profiles of Nekoland's VPN helper,
`nekoland-vpnd.service` (Plaitway's daemon, built from `third_party/plaitway`), through
its `nekoland-vpn` command: each turned on and off, dragged into the order that
decides which holds a route, set, edited as text, removed, with its traffic, routes and
log, and the helper's routing and diagnostics; the passwords profiles ask for are asked
while Settings is open and kept in the keyring, under the Plaitway app's items. The
installer moves an installed Plaitway's profiles into it once and turns Plaitway's helper
off. Below them, NetworkManager's VPNs are turned on and off and removed; without the
helper, a WireGuard `.conf` or OpenVPN `.ovpn` is added to NetworkManager there. Changes take effect immediately.

## Fonts and sound

The fonts page sets `font` and GNOME's interface font together. It also controls
the monospace font, text size and antialiasing for GTK and other applications.

The sound page selects input and output devices. Each sound card can use a
different sample rate and bit depth. Changing a rule in
`~/.config/wireplumber/wireplumber.conf.d/` restarts WirePlumber and briefly
interrupts audio. 裝置模式 selects stereo, surround, Pro Audio or off for each card.

Multi-output devices use a PipeWire combine stream in
`~/.config/pipewire/pipewire.conf.d/`. Creating one restarts PipeWire. PipeWire
can also follow the source sample rate from 44.1 to 192 kHz.

## System administration

Settings uses `sudo -A` with Nekoland's password prompt for privileged changes.

- **使用者** manages full names (`usermod`), passwords (`chpasswd`), account
  pictures (`~/.face` and AccountsService), users and administrator access.
  Changing the login keyring password requires the current password. Automatic
  login on tty1 uses greetd's `[initial_session]` or a getty drop-in.
- **語言與地區** uses `localectl` for language and regional formats, previews dates,
  times, numbers and currencies, and adds languages with `locale-gen`.
- **印表機** lists CUPS printers and discovered network printers. Set the default
  with `lpoptions`, print a test page, cancel jobs or add an IPP Everywhere printer.
- **軟體更新** counts apt updates, opens [Market](applications.md#market) and toggles
  unattended upgrades. **關於** changes the hostname with `hostnamectl`.
- **通知** controls Do Not Disturb schedules, banner duration and per-app notifications.
  The power page changes 電源模式 through power-profiles-daemon.

## Backups

備份 uses rsync to copy the home folder to a dated folder at another location.
Unchanged files are hard-linked to the previous backup. Run a backup immediately
or schedule `nekoland-settings --backup` daily with a systemd user timer.

## Windows apps

### Wine bottles

Windows App installs Wine and keeps bottles of it, each a
prefix with its own Windows folders and programs: it runs a Windows program in the one
chosen, turns DXVK and VKD3D-Proton (Direct3D 8 to 12 on Vulkan) on and off and installs fonts and runtimes there through winetricks,
has its programs open their windows on Wayland itself rather than through XWayland
(Wine's Wayland driver), sets the Windows it says it is, and opens Wine's settings, registry editor, task manager
and uninstaller for it; a bottle made there can run with the newest of Kron4ek's builds
of Wine, which the page downloads, in place of Ubuntu's, and does unless told otherwise, and which uses the kernel's
ntsync that `install.sh` loads at boot (Ubuntu's Wine 10.0 is too old for it). A bottle follows Nekoland's
appearance: dark, it goes without Wine's theme, in Nekoland's colours or libadwaita's,
and its programs are told Windows is dark; its DPI is set to X11's as that changes
(`nekoland-settings --wine-dpi`), so that Wine draws at the display's scale; a Windows program opened from Files
(`nekoland-settings --wine`) is given the look first.

### Windows 11 and RemoteApp

Windows App also installs Windows 11 Enterprise's
90-day evaluation in a dockur/windows container under rootless podman with KVM, and adds
a program of it as an application that opens as its own window through FreeRDP's
RemoteApp (`nekoland-settings --windows-app`), at the display's scale: the page has Windows list the programs in
its Start menu, with their icons and the types of file they open, so that such a file
opens in Windows from Files. One connection is kept for all of them, in which an agent
of Nekoland's (`crates/ui/src/settings/windows/agent.ps1`) starts the programs and tells their windows
apart, so that each is its own application in the Dock under Nekoland's title bar.
Microsoft Store and what is installed from it are among the programs listed, known by
their names there (`shell:AppsFolder\…`) rather than by paths that change as they update.

### Windows installers

A `.exe` or `.msi` opened in Files runs with Wine, which is asked to be installed first
when it is not, in the bottle it is in if it is in one made there. LINE's installer
(`LineInst.exe`) gets a bottle named LINE made for it first:
Kron4ek's Wine 10.13 or later, Windows 10, CJK fonts, Visual C++ 2015–2022 and
`d3dcompiler_47`, and Wine's DLLs there signed with a self-signed certificate named
"Microsoft Windows", made on the computer and trusted nowhere, as LINE loads no DLL not
signed by one so named; they are signed again when a new Wine writes them. LINE is then
among the applications.

### File context menus

Files' right-click menu has a
Windows submenu (`nekoland-settings --windows-menu`) with what Windows' programs add to
the file's menu there, as Windows last listed it for files of the kind, and the
programs installed in Wine's bottles to open the file with, and what those add to the
menu themselves, as 7-Zip does, which a Windows program built with MinGW
(`crates/ui/src/settings/windows/shellmenu.c`) asks them for.

## Device Manager

Settings › 裝置管理員 is Windows' Device Manager: the devices udev knows of, read again every
three seconds while it is shown, under the kinds Windows sorts them into (顯示卡, 網路介面卡,
磁碟機, 鍵盤, 通用序列匯流排控制器…), or 依連線 as a tree of what each is connected to, from the
computer through ACPI, the PCI buses and the USB hubs. A card over them says whether all of them
work, and those without their driver or disabled are listed first, under 需要注意. A kind opens
one level down, with devices alike, as a processor's threads are, in one row. 顯示隱藏的裝置
adds what is software or the firmware's own: virtual interfaces, loop drives, input made by
programs, ACPI and platform devices. A device's page shows its 一般, its 驅動程式 from
`modinfo`, its 詳細資料 property by property as udev keeps them, the IRQs and memory and I/O
ranges a PCI device uses, the 電源管理 switches of runtime suspend and wakeup, and its 事件 from
the kernel's log since the computer started. 停用裝置 lets go of it, or keeps a USB device off
the bus, and a rule in `/etc/udev/rules.d/61-nekoland-disabled.rules` keeps it so across
restarts until 啟用裝置; 解除安裝裝置 takes it off its bus until 掃描硬體變更 rescans PCI, or a
USB device is plugged in again. These are done as root through `sudo -A`, as 磁碟 does them; the
controller of the drive the system runs from is not disabled or uninstalled. It is in the
Super+X menu.
