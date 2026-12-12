# Nekoland

Nekoland is a Wayland compositor and desktop for Linux, written in Rust on
[Smithay](https://github.com/Smithay/smithay). Its Mac-inspired desktop includes a
menu bar, Dock, window overview, launcher and Notification Center.

Run it in a window on an existing Wayland or X11 desktop, start it directly on a
Linux console with DRM/KMS and libinput, or connect over [RDP](docs/sessions.md#remote-desktop).

[Try it locally](#try-it-locally) · [Install](#install) · [Shortcuts](#shortcuts) ·
[Configuration](#configuration) · [Documentation](#documentation) · [Development](#development)

## Try it locally

From an existing Wayland or X11 session, install the
[build dependencies](docs/installation.md#build-dependencies) and `foot`, then run

```sh
git clone https://github.com/KoukeNeko/Nekoland.git
cd Nekoland
cargo run --locked -- -c foot
```

This opens the compositor in a window and starts a terminal inside it. Replace
`foot` with another installed application to try it instead. Press
**Ctrl+Alt+Backspace** inside Nekoland to quit.

You can also [try Nekoland in a browser](docs/installation.md#try-it-in-a-browser)
using a Debian guest.

## Install

For a full desktop on a machine or VM running Ubuntu or Debian, read
[what the installer changes](docs/installation.md#system-changes) first.
It configures login on the first console, can hand networking to NetworkManager
and may change the boot menu and splash screen.

From the checkout, run the installer as the user who will log in. It calls `sudo`
when needed.

```sh
./install.sh
```

Follow the final message to start your session. See the
[installation guide](docs/installation.md) for the one-line installer, updates,
local builds and session logs.

## Shortcuts

The full installation includes the launcher and lock screen used below.

| Action | Default keys |
| --- | --- |
| Open the window overview | Super |
| Browse applications | Super+A |
| Search apps, files and commands | Super+Space |
| Open a terminal | Super+Return or Ctrl+Alt+T |
| Switch windows | Alt+Tab |
| Switch desktops | Ctrl+Alt+Left / Right |
| Show snap layouts | Super+Z |
| Lock the screen | Super+L |

[Keyboard shortcuts and compositor commands](docs/commands.md)

## Configuration

Open **Settings** from the system menu or edit `~/.config/nekoland/config.toml`.
All keys are optional. For example, these settings select a terminal, enable
Dock auto-hide and disable animations.

```toml
terminal = "foot"
dock_autohide = true
animations = false
```

Run `nekoland msg reload` inside the session after editing the file.
Use `nekoland msg config` to inspect the active settings.

[Example configuration](data/config/config.toml) ·
[All settings](docs/configuration.md) · [Lock screen options](docs/configuration.md#lock-screen)

## Documentation

| Guide | Topics |
| --- | --- |
| [Installation](docs/installation.md) | Dependencies, system changes, updates and the browser guest |
| [Desktop](docs/desktop.md) | Dock, launcher, menu bar, overview, gestures and glass |
| [Applications](docs/applications.md) | Files, Terminal, Market, Calendar, Preview and system tools |
| [Settings](docs/settings.md) | Displays, networking, audio, accounts, backups and Windows apps |
| [Appearance](docs/appearance.md) | GTK themes, X11 integration, portals and Slint widgets |
| [Configuration](docs/configuration.md) | TOML keys grouped by feature |
| [Shortcuts and commands](docs/commands.md) | Key bindings, global shortcuts and `nekoland msg` |
| [Sessions and sharing](docs/sessions.md) | Login, locking, capture, privacy indicators, KoukeDrop and remote desktop |
| [Background agent automation](docs/automation.md) | Permissions, CLI, socket protocol and MCP |

## Development

Run these checks from the repository root with the [workspace dependencies](docs/installation.md#build-dependencies) installed.

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

| Directory | Contents |
| --- | --- |
| [`src/`](src/) | Compositor backends, rendering, window management, protocols, system integration and shell |
| [`crates/`](crates/) | Desktop applications, agent, lock screen, menus, shortcuts and shared libraries |
| [`data/`](data/) | Desktop entries, services, login and portal configuration, themes and defaults |
| [`scripts/`](scripts/) | Build helpers, login setup and integration tests |
| [`protocols/`](protocols/) | Wayland protocol definitions |
| [`third_party/`](third_party/) | Vendored projects with local changes |

## Known limitations

- The compositor uses a single GPU. Some X11 programs ignore DPI and scale settings
  and appear too small on scaled displays.
- Tall menus do not scroll. Help search accepts typed letters but lacks input method
  support. The sound menu changes volume in steps, and the network menu shows the
  current connection. Use Settings to choose a network.
- Notification actions and replies are available on banners. Press Return to send
  a reply. Notification Center history resets when the compositor restarts.
- Most screen capture paths copy through the CPU. Full-display `wlr-screencopy`
  can render directly into a client-provided DMA-BUF.
- [KoukeDrop](docs/sessions.md#koukedrop) has been tested in simulation.
  [Hardware testing is still pending](https://github.com/KoukeNeko/Nekoland/issues/1).

## Credits

Nekoland started from `smallvil`, the example compositor in Smithay 0.7.0,
under the [MIT license](licenses/SMITHAY-MIT.txt). The
[vendored Smithay](third_party/smithay/) builds on commit `0d3d212` from November 2025.
[Local changes](third_party/smithay/NEKOLAND.md) include fixes for drag and drop
between Wayland and X11 via XDND.

The [screenshot shutter sound](crates/ui/src/shot/shutter.raw) is a slower,
lower-pitched version of `camera-shutter` from the freedesktop sound theme.
It was recorded by horsthorstensen (Freesound 72714) and remains under CC BY-SA.
