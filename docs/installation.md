# Installation and updates

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

For a local test, [run Nekoland in a window](../README.md#try-it-locally).
For a dedicated desktop, use [`install.sh`](../install.sh) on an Ubuntu or Debian
machine with `apt-get` and `sudo`. Ubuntu Server is one example.

[Build dependencies](#build-dependencies) ·
[System changes](#system-changes) ·
[Install and update](#install-and-update) ·
[Start a session](#start-a-session) ·
[Try it in a browser](#try-it-in-a-browser)

## Build dependencies

Use Rust 1.92 or newer, as specified in [Cargo.toml](../Cargo.toml). The compositor
needs a C toolchain, `pkg-config` and development libraries for Wayland, libinput,
libseat, libudev, DRM, GBM, EGL, GLES, xkbcommon, Cairo, Pango and gdk-pixbuf.

The full workspace includes GTK 4 and libadwaita applications, a VTE terminal,
PDF tools and a PAM lock screen. See `build_packages` in [install.sh](../install.sh)
for the complete package list and [CI](../.github/workflows/ci.yml) for the build environment.

At runtime, X11 clients require Xwayland, `nekoland-lock` uses PAM to check
passwords and the menu bar uses the session D-Bus. A standalone `cargo run --locked`
starts the configured terminal (`foot` by default) when the autostart list is empty.
Use `-c COMMAND` to select the startup application. Building the compositor alone
does not install the companion applications, portals or services.

## System changes

- **Login.** The installer adds startup code to `~/.profile` and, for zsh logins,
  `~/.zprofile`. Logging in on tty1 starts Nekoland and quitting ends the session.
  On systemd hosts with tty1 outside WSL, the [login setup script](../scripts/install-login-window.sh)
  configures [greetd](sessions.md#login-window-and-switching-users) for the next boot.
  PAM uses `pam_gnome_keyring` to create or unlock the login keyring.
- **Networking.** If netplan uses another renderer, the installer hands network
  management to NetworkManager so Settings can manage connections. Over SSH,
  the change waits until the next boot. The machine may receive a different IP address.
  On systemd, the network startup wait is limited to ten seconds.
- **Boot.** On systems with the required GRUB configuration and Ubuntu font,
  the installer adds a [GRUB theme](../data/themes/grub/) with a five-second menu
  and a [Plymouth splash](../data/themes/plymouth/).
- **Desktop.** The installer places binaries in `/usr/local/bin` and installs
  desktop entries, services, themes and portal files. It copies the
  [example configuration](../data/config/config.toml) only if no user configuration exists.

## Install and update

Run one of the following as the user who will log in to Nekoland. The script
requests `sudo` for system changes.

**From a checkout**, run

```sh
./install.sh
```

This uses the current working tree. To update, pull the desired revision and
run the script again.

**Without a checkout**, run

```sh
curl -fsSL https://raw.githubusercontent.com/KoukeNeko/Nekoland/main/install.sh | sh
```

This clones into `~/.local/src/nekoland` or `$NEKOLAND_SRC`. Repeating the command
updates that clone with `git pull --ff-only` before installing.

CI builds for Ubuntu 26.10 and Debian 13 on amd64 and arm64. With no tracked
changes, the installer looks for a matching build in the `continuous` release.
It checks the SHA-256 checksum and commit ID. If no matching build is available,
it installs build dependencies and compiles locally, using rustup when the
system Rust is too old. To force a local build from your checkout, run

```sh
NEKOLAND_BUILD=1 ./install.sh
```

## Start a session

Follow the installer's final message. With greetd, reboot to reach the login window.
For a console login, switch to tty1 with Ctrl+Alt+F1 and sign in. If startup fails,
switch to a second console with Ctrl+Alt+F2 and inspect `~/.local/state/nekoland.log`.
The previous log is `~/.local/state/nekoland.log.old`.

## Try it in a browser

[unkernel](https://github.com/pithings/unkernel) runs Linux in WebAssembly and
can expose a WebGL2 GPU. Open the [Debian guest](https://unkernel.dev/?distro=debian)
and run these commands **inside the guest terminal**.

```sh
sudo apt-get update && sudo apt-get install -y curl ca-certificates
curl -fsSL https://raw.githubusercontent.com/KoukeNeko/Nekoland/main/install.sh | sh
env -u WAYLAND_DISPLAY -u DISPLAY dbus-run-session nekoland
```

The Debian 13 arm64 guest stores its files in the browser. Allow roughly 25 minutes
and 500 MB for packages. Clearing the display variables lets Nekoland take over
the guest display. `dbus-run-session` supplies its session bus. Running `nekoland`
alone opens a nested window on the guest desktop.

To start unkernel locally, use `npx unkernel --distro debian --display=1280x720 --gpu`.
To embed it in a page, pass `gpu: true` to `createKernel`.

### Minimal guest runtime

If you already have the compositor binary and want to skip the full installer,
install these packages inside the guest.

```sh
sudo apt-get install -y --no-install-recommends libseat1 libinput10 libgbm1 libegl-mesa0 \
    libgles2 libgl1-mesa-dri libcairo2 libcairo-gobject2 libpangocairo-1.0-0 \
    libgdk-pixbuf-2.0-0 libxkbcommon0 fonts-noto-cjk adwaita-icon-theme xwayland foot
```

The guest has no udev, logind or virtual terminals. When `/run/udev/control` is
missing, Nekoland opens `/dev/dri/card0` and reads devices in `/dev/input` directly.
The user needs access to the `video` and `input` groups. The kernel reports display
size changes. With GPU acceleration, a frame can take about 11 ms. Software
rendering on the emulated CPU can take nearly a second per frame with glass
enabled, so Nekoland disables glass after several slow frames to keep input responsive.
