#!/bin/sh
# Sets up the login window, as root, from install.sh: greetd on the first console showing
# Nekoland's, which logs people in, and for 切換使用者 a login window greetd starts on the next
# free console beside the session switched from. Autologin, which Settings' 自動登入 set for
# the first console's getty, becomes greetd's initial session. It takes over the first
# console as the computer next starts, not now, which would end a session there.
# Usage: install-login-window.sh SOURCE
set -eu
src=$1

install -m 755 "$src/data/programs/nekoland-session" "$src/data/programs/nekoland-greeter" /usr/local/bin/
install -Dm 644 "$src/data/system/greetd/nekoland-switch.toml" /etc/greetd/nekoland-switch.toml
install -Dm 644 "$src/data/system/greetd/nekoland-login@.service" /etc/systemd/system/nekoland-login@.service
install -Dm 644 "$src/data/system/polkit/50-nekoland-login.rules" /etc/polkit-1/rules.d/50-nekoland-login.rules

config=/etc/greetd/config.toml
getty_autologin=/etc/systemd/system/getty@tty1.service.d/nekoland-autologin.conf
autologin=
if [ -e "$getty_autologin" ]; then
    autologin=$(sed -n "s/.*--autologin '\([^']*\)' .*/\1/p" "$getty_autologin" | tail -n 1)
    rm -f "$getty_autologin"
elif grep -q '^# Nekoland' "$config" 2>/dev/null; then
    # Written before: its autologin stays.
    autologin=$(sed -n '/^\[initial_session\]/,$ s/^user = "\(.*\)"$/\1/p' "$config")
fi
{
    echo "# Nekoland's login window on the first console. install.sh writes it; Settings' 自動登入"
    echo "# adds or takes away [initial_session]."
    echo "[terminal]"
    echo "vt = 1"
    echo
    echo "[general]"
    echo "# nekoland-session reads it."
    echo "source_profile = false"
    echo
    echo "[default_session]"
    echo 'command = "/usr/local/bin/nekoland-greeter"'
    echo 'user = "_greetd"'
    if [ -n "$autologin" ]; then
        echo
        echo "[initial_session]"
        echo 'command = "/usr/local/bin/nekoland-session --automatic"'
        echo "user = \"$autologin\""
    fi
} >"$config.new"
mv "$config.new" "$config"

# The first console is the login window's, not getty's. With the boot splash, it takes the
# display over from Plymouth as GDM does, once Plymouth lets go of it (plymouth/install-splash.sh).
install -d /etc/systemd/system/greetd.service.d
cat >/etc/systemd/system/greetd.service.d/nekoland.conf <<EOF
[Unit]
Conflicts=getty@tty1.service
After=getty@tty1.service plymouth-quit.service
# Should greetd itself give up starting, the text login has the first console again.
OnFailure=getty@tty1.service
EOF
systemctl disable getty@tty1.service >/dev/null 2>&1 || true
systemctl daemon-reload
# As the display manager, which another one installed would have been.
systemctl enable --force greetd.service >/dev/null
# greetd's unit is only display-manager.service's alias, which graphical.target alone pulls in:
# a computer that boots to multi-user.target, as Ubuntu Server does, would start no login
# window, and with getty off the first console would stay black. It boots to graphical.target
# then, which is multi-user.target with the display manager, as a desktop's install sets.
[ "$(systemctl get-default)" = graphical.target ] || systemctl set-default graphical.target >/dev/null 2>&1
