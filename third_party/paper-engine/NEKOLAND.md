# Paper Engine in Nekoland

Paper Engine plays the wallpapers of a Steam copy of Wallpaper Engine as Nekoland's desktop: a
daemon draws them on the bottom layer, under the windows, and a picker chooses them and browses
the Steam Workshop. Settings › 桌布 › 動態桌布 turns it on and off.

- Source: https://github.com/KoukeNeko/GNOME-Paper-Engine at commit
  `9ad0b0ab31855885cf473e798316129d6be85160` (`VERSION`).
- License: GPL-3.0-or-later (`LICENSE`). It runs as programs of its own beside Nekoland, which
  only runs its `install.sh` and `uninstall.sh`.
- Left out: `docs/` (the project's web page) and `.github/`.
- Changed: `patches/linux-wallpaperengine.patch` has scene wallpapers follow the pointer over
  windows too, for parallax: the scene renderer forgets its surface when the pointer leaves it
  and asks `nekoland msg cursor` where the pointer is instead, and takes where the pointer enters
  it as its position. Before, it kept where the pointer last left the desktop. The README says so.
- Changed: `install.sh` starts the daemon in a systemd scope of its own, so that it outlives
  whatever ran the script (an agent, a terminal, Settings' update); before, it was stopped with
  that. Its `pkill` and `uninstall.sh`'s also find the daemon systemd-run started, as `/usr/bin/gjs`.

Nekoland's `install.sh` puts this folder in `/usr/local/share/nekoland/paper-engine`. Turning
動態桌布 on runs its `install.sh` as the person, which installs the packages it runs with that
are missing (sudo asking through Nekoland's askpass), puts the program in
`~/.local/share/nekoland-paper-engine/app` and adds its daemon to `autostart`; turning it off
runs `uninstall.sh`, which also puts back the wallpaper the still image replaced. While it is
on, Nekoland's `install.sh` runs its `install.sh` again, so that an update of this folder reaches
the program. The scene renderer is built apart, from the picker, which offers to build it again
when the patches change.
