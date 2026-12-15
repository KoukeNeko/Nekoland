#!/bin/sh
# Installs Nekoland on an Ubuntu without a desktop, from its console or over SSH: the
# packages it runs with, the compositor and its programs in /usr/local (CI's build of them
# where there is one for this Ubuntu and processor, else built here), the
# portal files, an example configuration, and a login on the first console (tty1) that
# starts it. Run it again to update. From a checkout:
#   ./install.sh
# or from nothing, which clones into ~/.local/src/nekoland:
#   curl -fsSL https://raw.githubusercontent.com/KoukeNeko/Nekoland/main/install.sh | sh
set -eu

# All of it is in main, run on the last line, so that a download cut short runs nothing.
main() {

say() { printf '\033[1m==> %s\033[0m\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" != 0 ] || die "run it as the user who will use Nekoland, not as root; it asks sudo when it needs to"
command -v apt-get >/dev/null || die "it needs apt-get, as Ubuntu and Debian have"
# The system's name and release, as ubuntu-26.10 or debian-13, which CI's builds are named for.
system=$(. /etc/os-release && echo "$ID-$VERSION_ID")
# Without systemd running, as in unkernel's guest, there are no services to start.
booted_with_systemd() { [ -d /run/systemd/system ]; }

# Build tools and the development files of what the compositor and crates/ui link to.
build_packages="build-essential pkg-config clang libclang-dev git curl ca-certificates cargo rustc golang-go
    libwayland-dev libxkbcommon-dev libinput-dev libudev-dev libseat-dev libgbm-dev libdrm-dev
    libegl-dev libgles-dev libcairo2-dev libpango1.0-dev libgdk-pixbuf-2.0-dev libgtk-4-dev
    libadwaita-1-dev libvte-2.91-gtk4-dev libpoppler-glib-dev libfontconfig-dev libfreetype-dev libpam0g-dev
    gcc-mingw-w64-x86-64 protobuf-compiler libdbus-1-dev"
# What it runs with: Mesa to draw, with Vulkan and video decoding on the GPU, Xwayland, the
# wallpaper, terminal, portals, the network, sound, printing, languages, clipboard, fonts and
# icons, Kvantum for Qt programs to take the look, the input method, the applications the
# example configuration keeps in the Dock, what Files mounts servers with: GVfs, rclone
# and the keyring their passwords are kept in, notify-send, which programs that have no
# window of their own say what they are doing with, WordNet, which the launcher defines
# English words from, and what Paper Engine plays the live wallpaper with (gettext to install it).
run_packages="libgl1-mesa-dri libegl-mesa0 libgbm1 mesa-vulkan-drivers mesa-va-drivers
    libseat1 libinput10 xwayland xsettingsd swaylock swaybg foot grim wf-recorder
    wl-clipboard xclip dbus-user-session dconf-gsettings-backend gsettings-desktop-schemas
    xdg-desktop-portal xdg-desktop-portal-gtk xdg-desktop-portal-wlr
    network-manager wpasupplicant network-manager-openvpn openvpn bluez cups locales rsync
    pipewire pipewire-pulse pulseaudio-utils wireplumber brightnessctl power-profiles-daemon orca
    grub-common plymouth plymouth-label python3-fonttools fonts-ubuntu fonts-noto-cjk fonts-noto-color-emoji adwaita-icon-theme yaru-theme-icon
    qt-style-kvantum ubuntu-wallpapers fcitx5 fcitx5-chewing nautilus gnome-text-editor gnome-calculator
    file libimage-exiftool-perl ffmpeg poppler-utils libheif-examples libopenjp2-tools imagemagick libarchive-tools sqlite3 desktop-file-utils
    libharfbuzz-bin at-spi2-core python3-gi python3-pil gir1.2-gdkpixbuf-2.0 librsvg2-common
    libvte-2.91-gtk4-0 libpoppler-glib8t64 qpdf sane-utils slurp fonts-jetbrains-mono
    tesseract-ocr tesseract-ocr-chi-tra tesseract-ocr-eng zbar-tools libnotify-bin wordnet
    udisks2 parted e2fsprogs btrfs-progs xfsprogs exfatprogs ntfs-3g dosfstools smartmontools zstd
    gvfs-backends gnome-keyring libpam-gnome-keyring rclone fuse3 flatpak
    iw hostapd
    gjs gettext gir1.2-gtk-3.0 gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-webkit2-4.1 gir1.2-soup-3.0
    gir1.2-gtklayershell-0.1 gir1.2-gstreamer-1.0 gstreamer1.0-plugins-good gstreamer1.0-pulseaudio"
# Intel's video decoding, for the GPUs Intel makes, which are on amd64 only; Mesa's covers the rest.
[ "$(dpkg --print-architecture)" != amd64 ] || run_packages="$run_packages intel-media-va-driver"
# The login window, greetd's, and AccountsService, which keeps the pictures it shows; not under
# WSL, whose consoles are never shown.
login_window_possible() { booted_with_systemd && [ -e /dev/tty1 ] && ! grep -qi microsoft /proc/sys/kernel/osrelease; }
! login_window_possible || run_packages="$run_packages greetd accountsservice"

# dbus-user-session needs systemd to be what boots, which starts the session's bus; without
# it the bus is started with Nekoland by dbus-run-session, which dbus-daemon has.
if ! booted_with_systemd; then
    # shellcheck disable=SC2086
    run_packages="$(printf '%s\n' $run_packages | grep -vx dbus-user-session | tr '\n' ' ') dbus-daemon"
fi

say "Installing packages"
sudo true
# Market shows apt's apps with the icons AppStream has for them, which apt fetches only for a
# store that asks: appstream leaves them off, and GNOME Software and Discover turn them on. On
# before the update, so that it fetches them; `appstreamcli refresh` then unpacks them.
printf 'Acquire::IndexTargets::deb::%s::DefaultEnabled "true";\n' DEP-11-icons DEP-11-icons-large |
    sudo tee /etc/apt/apt.conf.d/60nekoland-appstream-icons >/dev/null
sudo apt-get update -q
# What this system's apt does not have, as Ubuntu's font and wallpapers on Debian, is left out.
known=$(mktemp)
apt-cache pkgnames >"$known"
# shellcheck disable=SC2086 # the lists are meant to split into words
unavailable=$(printf '%s\n' $run_packages | grep -Fxv -f "$known" | tr '\n' ' ' || true)
# shellcheck disable=SC2086
run_packages=$(printf '%s\n' $run_packages | grep -Fx -f "$known" | tr '\n' ' ')
rm "$known"
[ -z "$unavailable" ] || say "Leaving out what this system does not have: $unavailable"
# shellcheck disable=SC2086
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends \
    git curl ca-certificates $run_packages

# The source: this checkout, or a clone of its own.
case $0 in
*install.sh) src=$(cd "$(dirname "$0")" && pwd) ;;
*) src= ;;
esac
if [ -z "$src" ] || ! grep -q '^name = "nekoland"' "$src/Cargo.toml" 2>/dev/null; then
    src=${NEKOLAND_SRC:-$HOME/.local/src/nekoland}
    if [ -d "$src/.git" ]; then
        say "Updating $src"
        git -C "$src" pull --ff-only
    else
        say "Cloning into $src"
        git clone https://github.com/KoukeNeko/Nekoland.git "$src"
    fi
fi

# What CI built of this very commit for this system and processor, as $target, if it published
# one and the checkout is unchanged; NEKOLAND_BUILD=1 builds here regardless.
prebuilt() {
    [ -z "${NEKOLAND_BUILD:-}" ] || return 1
    [ -z "$(git -C "$src" status --porcelain --untracked-files=no 2>/dev/null)" ] || return 1
    name=nekoland-$system-$(dpkg --print-architecture).tar.gz
    url=https://github.com/KoukeNeko/Nekoland/releases/download/continuous/$name
    download=$(mktemp -d)
    trap 'rm -rf "$download"' EXIT
    curl -fsSL -o "$download/$name" "$url" || return 1
    curl -fsSL -o "$download/$name.sha256" "$url.sha256" || return 1
    (cd "$download" && sha256sum -c --quiet "$name.sha256") || return 1
    tar -xzf "$download/$name" -C "$download" || return 1
    [ "$(cat "$download/COMMIT")" = "$(git -C "$src" rev-parse HEAD 2>/dev/null)" ] || return 1
    target=$download
}

if prebuilt; then
    say "Using the build CI made of $(cut -c1-7 "$target/COMMIT")"
else
    say "Installing what it is built with"
    # shellcheck disable=SC2086
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends $build_packages

    # Cargo.toml's rust-version; rustup's when the system's is older, as on Ubuntu 24.04.
    minimum_rust=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' "$src/Cargo.toml")
    cargo=cargo
    [ -x "$HOME/.cargo/bin/cargo" ] && cargo=$HOME/.cargo/bin/cargo
    if ! dpkg --compare-versions "$($cargo --version | cut -d' ' -f2)" ge "$minimum_rust"; then
        say "Installing Rust with rustup, the system's being older than $minimum_rust"
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
        cargo=$HOME/.cargo/bin/cargo
    fi

    say "Building (the first build takes a while)"
    target=${CARGO_TARGET_DIR:-$src/target}
    (cd "$src" && CARGO_TARGET_DIR=$target "$cargo" build --release --locked --workspace)
    sh "$src/scripts/build-shellmenu.sh" "$target/release"
    sh "$src/scripts/build-vpn.sh" "$target/release"
    sh "$src/scripts/build-koukedrop.sh" "$target/release"
fi

say "Installing into /usr/local"
sudo true
# Next to each other: the compositor finds its programs and libnekoland_menus.so where it is.
for program in "$target/release/nekoland" "$target/release/nekoland-"*; do
    # owly's go where its packages put them, below.
    case $program in *.d | */nekoland-owly | */nekoland-owlyd) continue ;; esac
    sudo install -m 755 "$program" /usr/local/bin/
done
sudo install -m 644 "$target/release/libnekoland_menus.so" /usr/local/bin/
# What is shared from Settings is let through the firewall from the LAN, and kept so as it
# and its ports change, by hand too.
! booted_with_systemd || sudo /usr/local/bin/nekoland-settings --firewall-sync "$USER"
# A first console that logs this user in by itself is written again as Settings writes it now:
# an older one logs in a session that ended locked too, until 自動登入 is turned off and on.
if booted_with_systemd && [ -e /etc/systemd/system/getty@tty1.service.d/nekoland-autologin.conf ]; then
    sudo /usr/local/bin/nekoland-settings --autologin-refresh "$USER" \
        "${XDG_STATE_HOME:-$HOME/.local/state}/nekoland/locked" ||
        echo "The first console's autologin was not updated: turn 自動登入 off and on in Settings." >&2
fi
# Nekoland's login window on the first console, with 切換使用者, from the next start on; its
# autologin is the one above.
login_window=false
if login_window_possible && [ -x /usr/sbin/greetd ]; then
    say "Installing the login window"
    sudo sh "$src/scripts/install-login-window.sh" "$src"
    login_window=true
fi
# The commit installed and the checkout it came from, which Settings and Market update from.
sudo install -d /usr/local/share/nekoland
git -C "$src" rev-parse HEAD | sudo tee /usr/local/share/nekoland/COMMIT >/dev/null
printf '%s\n' "$src" | sudo tee /usr/local/share/nekoland/SOURCE >/dev/null
# Paper Engine, which plays Settings' 動態桌布: run from here, with its schemas and
# translations made next to it. Its daemon running now carries on with the old code until it
# is started again, in a scope of its own: in this one's it would end with whatever ran this.
paper_engine=/usr/local/share/nekoland/paper-engine
sudo rm -rf "$paper_engine"
sudo cp -r "$src/third_party/paper-engine" "$paper_engine"
# Readable by everyone whatever the checkout's modes are, as 700 on an NTFS or exFAT drive.
sudo chmod -R u=rwX,go=rX "$paper_engine"
sudo glib-compile-schemas --strict "$paper_engine/src/schemas"
for catalogue in "$paper_engine"/po/*.po; do
    language=$(basename "$catalogue" .po)
    sudo install -d "$paper_engine/src/locale/$language/LC_MESSAGES"
    sudo msgfmt --check -o "$paper_engine/src/locale/$language/LC_MESSAGES/nekoland-paper-engine.mo" "$catalogue"
done
sudo install -Dm 644 -t /usr/local/share/icons/hicolor/scalable/apps "$paper_engine/icons/nekoland-paper-engine.svg"
paper_engine_daemon="gjs -m $paper_engine/src/daemon.js"
if pkill -f "^([^ ]*/)?$paper_engine_daemon"; then
    # shellcheck disable=SC2086 # the command is meant to split into words
    setsid systemd-run --user --scope --quiet --collect $paper_engine_daemon >/dev/null 2>&1 </dev/null &
fi
sudo install -Dm 644 -t /usr/local/share/applications "$src"/data/applications/*.desktop
# Folders and archives open in Files and 3D models in Preview, not in whichever installed
# program also lists them first, unless the person picked another (GIO reads this for
# XDG_CURRENT_DESKTOP=Nekoland).
sudo install -Dm 644 -t /usr/local/share/applications "$src"/data/applications/nekoland-mimeapps.list
# GIO finds which program opens a kind of file from the folder's cache, not the files themselves.
sudo update-desktop-database -q /usr/local/share/applications
# Icons Files uses that Adwaita lacks; a theme that has its own still draws its own.
sudo install -Dm 644 -t /usr/local/share/icons/hicolor/scalable/actions "$src"/data/themes/icons/*.svg
# Nekoland's applications keep their icons under any theme; the other applications' icons it
# draws are its own theme, the one used until the person picks another.
sudo install -Dm 644 -t /usr/local/share/icons/hicolor/scalable/apps "$src"/data/themes/icons/apps/io.github.koukeneko.Nekoland.*.svg
sudo install -Dm 644 -t /usr/local/share/icons/Nekoland "$src/data/themes/icons/Nekoland/index.theme"
# The look's theme for GTK 3 programs, light and dark.
sudo install -Dm 644 -t /usr/local/share/themes/Nekoland "$src/data/themes/gtk3/Nekoland/index.theme"
sudo install -Dm 644 -t /usr/local/share/themes/Nekoland/gtk-3.0 "$src"/data/themes/gtk3/Nekoland/gtk-3.0/*.css
# And for Qt programs, drawn by Kvantum, which looks for themes in /usr/share only.
kvantum=$(mktemp -d)
python3 "$src/data/themes/kvantum/make-theme.py" "$kvantum"
sudo install -Dm 644 -t /usr/share/Kvantum/Nekoland "$kvantum"/*
rm -r "$kvantum"
sudo install -Dm 644 -t /usr/local/share/icons/Nekoland/scalable/apps "$src"/data/themes/icons/apps/*.svg
# Those drawn again, simpler, for 32 pixels and less: in Nekoland's theme, and hicolor's sizes.
sudo install -Dm 644 -t /usr/local/share/icons/Nekoland/small/apps "$src"/data/themes/icons/Nekoland/small/apps/*.svg
for size in 16 24 32; do
    sudo install -Dm 644 -t "/usr/local/share/icons/hicolor/${size}x$size/apps" "$src"/data/themes/icons/Nekoland/small/apps/*.svg
done
sudo install -m 755 "$src/data/programs/conform-icons.py" /usr/local/bin/nekoland-conform-icons
# Electron apps are set as Nekoland's by libnekoland_menus.so as they start, not on disk.
sudo rm -f /usr/local/bin/nekoland-conform-electron
sudo install -m 755 "$src/data/programs/hand-over-network.sh" /usr/local/bin/nekoland-hand-over-network
# KoukeDrop's AirDrop engine, which runs owly, and owly as its own packages lay it out, in /usr:
# owlyd, the service that lends the Wi-Fi card's AWDL link to whoever sits at the computer,
# started by D-Bus when asked, with its D-Bus, polkit, NetworkManager and udev files, which
# are not read from /usr/local.
sudo install -Dm 755 "$src/data/programs/koukedrop-engine.py" /usr/local/libexec/nekoland-koukedrop-engine
owly=$(mktemp -d)
install -Dm 755 "$target/release/nekoland-owly" "$owly/release/owly"
install -Dm 755 "$target/release/nekoland-owlyd" "$owly/release/owlyd"
sudo TARGET="$owly" sh "$src/third_party/owly/packaging/install.sh" owly
rm -r "$owly"
if booted_with_systemd; then
    sudo nmcli general reload conf || true
    # OWL's links, which owly replaced, and what OpenDrop was installed in.
    sudo systemctl stop 'nekoland-owl@*.service'
fi
sudo rm -rf /etc/systemd/system/*.wants/nekoland-owl@*.service /usr/local/lib/systemd/system/nekoland-owl@.service \
    /usr/local/bin/nekoland-owl /etc/polkit-1/rules.d/50-nekoland-owl.rules /usr/local/lib/nekoland/koukedrop
# The sensors' panel sets the fans through it as root, polkit asking for the password.
sudo install -Dm 755 "$src/data/programs/nekoland-fan.sh" /usr/local/libexec/nekoland-fan
sudo install -Dm 644 -t /usr/share/polkit-1/actions "$src/data/system/polkit/io.github.koukeneko.Nekoland.fan.policy"
# Opening a built-in disk in Files mounts it through udisks, which would ask the administrator's
# password for it; this lets whoever sits at the computer.
sudo install -Dm 644 "$src/data/system/polkit/50-nekoland-disks.rules" /etc/polkit-1/rules.d/50-nekoland-disks.rules
# The keyring's prompters too, ahead of gcr-prompter's in /usr/share.
sudo install -Dm 644 -t /usr/local/share/dbus-1/services \
    "$src/data/services/org.freedesktop.impl.portal.desktop.nekoland.service" \
    "$src/data/services/org.freedesktop.FileManager1.service" \
    "$src/data/services/org.gnome.keyring.SystemPrompter.service" \
    "$src/data/services/org.gnome.keyring.PrivatePrompter.service"
sudo install -Dm 644 -t /usr/local/lib/systemd/user "$src/data/services/nekoland-session.target"
# xdg-desktop-portal reads its backends from its own folder only, not from /usr/local.
sudo install -Dm 644 -t /usr/share/xdg-desktop-portal/portals "$src/data/system/nekoland.portal" \
    "$src/data/system/nekoland-shell.portal"
sudo install -Dm 644 -t /usr/share/xdg-desktop-portal "$src/data/system/nekoland-portals.conf"
# xdg-desktop-portal-wlr reads its settings per desktop, by XDG_CURRENT_DESKTOP.
sudo install -Dm 644 "$src/data/system/xdpw-nekoland.ini" /etc/xdg/xdg-desktop-portal-wlr/Nekoland
sudo install -Dm 644 "$src/data/system/nekoland-lock.pam" /etc/pam.d/nekoland-lock
# Logging in on the console unlocks the keyring with the login's password, as a desktop's
# login screen does, and makes it on the first login; otherwise the first program after each
# boot to need a kept password asks for the keyring's own.
grep -q '^auth.*pam_gnome_keyring' /etc/pam.d/login ||
    sudo sed -i '/^@include common-auth$/a auth       optional   pam_gnome_keyring.so' /etc/pam.d/login
grep -q '^session.*pam_gnome_keyring' /etc/pam.d/login ||
    sudo sed -i '/^@include common-session$/a session    optional   pam_gnome_keyring.so auto_start' /etc/pam.d/login
# An override changes only the schemas compiled beside it, and GNOME's are in /usr/share.
sudo install -Dm 644 -t /usr/share/glib-2.0/schemas "$src/data/config/90_nekoland.gschema.override"
sudo glib-compile-schemas /usr/share/glib-2.0/schemas

# The boot menu and splash in Nekoland's look, where GRUB is what boots the computer; a board that boots
# some other way has no /etc/default/grub and is left as it is, as is one without Ubuntu's
# font, which the menu is drawn in.
case " $unavailable " in *" fonts-ubuntu "*) has_ubuntu_font=false ;; *) has_ubuntu_font=true ;; esac
if [ -f /etc/default/grub ] && $has_ubuntu_font; then
    say "Installing the GRUB theme and boot splash"
    sh "$src/data/themes/grub/install-theme.sh"
fi

# Waiting for the network to come up holds the boot back by up to two minutes on Ubuntu Server
# where a port is unplugged or has no address. It waits ten seconds at most instead; not at all,
# as masking the waits did before, would start what needs the network before it is there.
if booted_with_systemd; then
    say "Waiting at most 10 seconds for the network at boot"
    sudo systemctl unmask systemd-networkd-wait-online.service NetworkManager-wait-online.service
    sudo install -d /etc/systemd/system/systemd-networkd-wait-online.service.d \
        /etc/systemd/system/NetworkManager-wait-online.service.d
    printf '[Service]\nExecStart=\nExecStart=/usr/lib/systemd/systemd-networkd-wait-online --timeout=10 --any\n' |
        sudo tee /etc/systemd/system/systemd-networkd-wait-online.service.d/nekoland.conf >/dev/null
    printf '[Service]\nExecStart=\nExecStart=/usr/bin/nm-online -s -q --timeout=10\n' |
        sudo tee /etc/systemd/system/NetworkManager-wait-online.service.d/nekoland.conf >/dev/null
    sudo systemctl daemon-reload

    # The VPN page's helper, restarted so that an update runs the new one. Plaitway's own helper,
    # where it was installed, hands its profiles over once and is turned off: the two cannot both
    # own the routes, and the logins kept in the keyring go with the profiles' ids.
    say "Starting the VPN helper"
    sudo install -Dm 644 -t /usr/local/lib/systemd/system "$src/data/services/nekoland-vpnd.service"
    sudo systemctl daemon-reload
    if ! sudo test -e /var/lib/nekoland-vpn && sudo test -d /var/lib/plaitway; then
        say "Moving Plaitway's VPN profiles to Nekoland"
        if systemctl cat plaitwayd.service >/dev/null 2>&1; then
            sudo systemctl disable --now plaitwayd.service
        fi
        sudo cp -a /var/lib/plaitway /var/lib/nekoland-vpn
    fi
    sudo systemctl enable nekoland-vpnd.service
    sudo systemctl restart nekoland-vpnd.service
fi

# Wine 10.16 and later wait on Windows programs' locks in the kernel, much faster, where its
# ntsync module is loaded; Linux leaves it unloaded until asked.
if modinfo ntsync >/dev/null 2>&1; then
    say "Loading ntsync for Wine at boot"
    echo ntsync | sudo tee /etc/modules-load.d/nekoland-ntsync.conf >/dev/null
    sudo modprobe ntsync
fi

# What the menu bar's power and disk readings need root for, published for all to read.
say "Starting the sensor readings"
sudo install -Dm 755 "$src/data/programs/nekoland-sensors.sh" /usr/local/libexec/nekoland-sensors
sudo install -Dm 644 -t /usr/local/lib/systemd/system "$src/data/services/nekoland-sensors.service"
if booted_with_systemd; then
    sudo systemctl daemon-reload
    sudo systemctl enable nekoland-sensors.service
    sudo systemctl restart nekoland-sensors.service
fi

# The built-in disks at /mnt/<label> from boot, for every user, as Windows gives each a letter;
# the Disks app mounts them there too.
say "Mounting the built-in disks at boot"
sudo install -Dm 755 "$src/data/programs/nekoland-mount.sh" /usr/local/libexec/nekoland-mount
sudo install -Dm 644 -t /usr/local/lib/systemd/system "$src/data/services/nekoland-mount.service"
if booted_with_systemd; then
    sudo systemctl daemon-reload
    sudo systemctl enable nekoland-mount.service
fi

# The fans of boards whose Super I/O chip nct6775 drives, for the sensors' panel to set; Linux
# leaves it unloaded until asked, and it declines a board without one.
if sudo modprobe -q nct6775 2>/dev/null; then
    say "Loading nct6775 for the fans at boot"
    echo nct6775 | sudo tee /etc/modules-load.d/nekoland-fan.conf >/dev/null
fi

# The lights of boards, memory, fans and strips, which Settings' 燈光 sets through OpenRGB's
# server: Flathub's, which keeps up with the boards OpenRGB knows where the system's package lags
# behind, and which is taken away for it. Flathub's cannot add the udev rules that give the
# session the devices, so it writes them here. The boards' and memory's are on I²C, which Linux
# leaves unloaded until asked, and the server is kept to this computer, where OpenRGB's own unit
# listens on every network. It loads what Settings last set as it starts. Settings writes the
# same unit when it starts the server.
say "Starting the lighting service"
if sudo flatpak remote-add --system --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo &&
    sudo flatpak install --system -y --noninteractive flathub org.openrgb.OpenRGB; then
    openrgb="/usr/bin/flatpak run --die-with-parent --no-documents-portal --command=openrgb org.openrgb.OpenRGB"
    $openrgb --print-udev-rules | sudo tee /etc/udev/rules.d/60-openrgb.rules >/dev/null
    { sudo udevadm control --reload && sudo udevadm trigger; } || true
    ! dpkg -s openrgb >/dev/null 2>&1 || sudo DEBIAN_FRONTEND=noninteractive apt-get remove -y -q openrgb
    echo i2c-dev | sudo tee /etc/modules-load.d/nekoland-i2c.conf >/dev/null
    sudo modprobe -q i2c-dev || true
    units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
    mkdir -p "$units"
    printf '[Unit]\nDescription=OpenRGB SDK Server\nAfter=network.target\n\n[Service]\nExecStart=%s --server --server-host 127.0.0.1 --profile Nekoland\nRestart=always\n\n[Install]\nWantedBy=default.target\n' \
        "$openrgb" > "$units/openrgb.service"
    rm -f "$units/openrgb.service.d/nekoland.conf"
    if booted_with_systemd && systemctl --user daemon-reload 2>/dev/null; then
        systemctl --user enable openrgb.service
        systemctl --user restart openrgb.service
    fi
fi

# Other apps' icons on Nekoland's tile, for this user; Settings runs it again on request.
say "Restyling app icons"
nekoland-conform-icons

config=${XDG_CONFIG_HOME:-$HOME/.config}/nekoland/config.toml
if [ ! -e "$config" ]; then
    say "Writing $config"
    install -Dm 644 "$src/data/config/config.toml" "$config"
    # Ubuntu's wallpaper is not in Debian's apt: a colour then, where there would be black.
    [ -e /usr/share/backgrounds/warty-final-ubuntu.png ] ||
        sed -i -e '/^wallpaper = /d' -e 's|^autostart = \[|autostart = [\n    "swaybg -c 3a4a5c",|' "$config"
fi

# Logging in on the first console starts Nekoland and logs out once it ends, so that quitting
# it, or its ending while the screen is locked, leaves no shell behind the lock. Ending with an
# error, it first shows the end of its log for a moment, as a login that only flickers back
# tells nothing; Ctrl+C cannot stop that into a shell. The last session's log is kept beside
# the new one. An older block is replaced: its last line is the only "fi" not indented.
marker="# Nekoland: started by logging in on the first console"
# A zsh login reads ~/.zprofile, not ~/.profile.
profiles="$HOME/.profile"
[ "$(basename "$(getent passwd "$(id -un)" | cut -d: -f7)")" != zsh ] || profiles="$profiles $HOME/.zprofile"
# The login window's session reads it too, and starts Nekoland itself (data/programs/nekoland-session).
for profile in $profiles; do
say "Starting Nekoland from $profile on tty1"
touch "$profile"
sed -i "/^$marker\$/,/^fi\$/d" "$profile"
cat >>"$profile" <<EOF
$marker
if [ -z "\${WAYLAND_DISPLAY:-}" ] && [ -z "\${DISPLAY:-}" ] && [ -z "\${NEKOLAND_SESSION:-}" ] && [ "\$(tty)" = /dev/tty1 ]; then
    mkdir -p "\$HOME/.local/state"
    mv -f "\$HOME/.local/state/nekoland.log" "\$HOME/.local/state/nekoland.log.old" 2>/dev/null
    if ! nekoland >"\$HOME/.local/state/nekoland.log" 2>&1; then
        trap '' INT QUIT TSTP
        tail -n 20 "\$HOME/.local/state/nekoland.log"
        echo "Nekoland ended with an error. Ctrl+Alt+F2 gives a console."
        sleep 10
    fi
    exit
fi
EOF
done

# Settings' 網路 page is NetworkManager's, but Ubuntu Server's netplan leaves the Ethernet
# ports to systemd-networkd. Over SSH, applying it at once could cut the connection this runs
# over, and NetworkManager may be given another address, so then it waits for the next boot.
# Settings' 改用 NetworkManager runs the same.
network_note=
if command -v netplan >/dev/null && [ "$(sudo netplan get renderer)" != NetworkManager ]; then
    say "Handing the network to NetworkManager"
    if [ -n "${SSH_CONNECTION:-}" ]; then
        sudo nekoland-hand-over-network --at-next-boot
        network_note=" NetworkManager takes over the network as the computer starts next."
    else
        sudo nekoland-hand-over-network
    fi
fi

if $login_window; then
    say "Done. Nekoland's login window shows on the first console from the next start on.$network_note"
elif [ -e /dev/tty1 ]; then
    say "Done. Log in on the first console (Ctrl+Alt+F1) to start Nekoland, or run nekoland there.$network_note"
else
    # As in unkernel's guest, which has no consoles to switch to, and whose shells name the
    # page's own Wayland display, which nekoland would open a window on.
    say "Done. Start Nekoland with: env -u WAYLAND_DISPLAY -u DISPLAY dbus-run-session nekoland"
fi
}

main "$@"
