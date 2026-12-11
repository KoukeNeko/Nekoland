# Paper Engine in Nekoland

Paper Engine plays the wallpapers of a Steam copy of Wallpaper Engine as Nekoland's desktop: a
daemon draws them on the bottom layer, under the windows, and a picker chooses them and browses
the Steam Workshop. Settings › 桌布 › 動態桌布 turns it on and off.

- Source: https://github.com/KoukeNeko/GNOME-Paper-Engine at commit
  `9ad0b0ab31855885cf473e798316129d6be85160` (`VERSION`).
- License: GPL-3.0-or-later (`LICENSE`). It runs as programs of its own beside Nekoland, which
  starts them.
- Left out: `docs/` (the project's web page) and `.github/`.
- Changed: `patches/linux-wallpaperengine.patch` has scene wallpapers follow the pointer over
  windows too, for parallax: the scene renderer forgets its surface when the pointer leaves it
  and asks `nekoland msg cursor` where the pointer is instead, and takes where the pointer enters
  it as its position. Before, it kept where the pointer last left the desktop. The README says so.
- Changed: `install.sh` starts the daemon in a systemd scope of its own, so that it outlives
  whatever ran the script (an agent, a terminal, Settings' update); before, it was stopped with
  that. Its `pkill` and `uninstall.sh`'s also find the daemon systemd-run started, as `/usr/bin/gjs`.

Nekoland's `install.sh` installs it with Nekoland: the packages it runs with are among
Nekoland's, this folder goes in `/usr/local/share/nekoland/paper-engine`, and its schemas and
translations are made next to `src`, which it runs from. Its picker has a launcher entry,
`data/applications/io.github.koukeneko.Nekoland.PaperEngine.desktop`, hidden from the apps.
Turning 動態桌布 on adds its daemon to autostart and starts it; turning it off takes it out,
stops it and puts back the wallpaper its still replaced. Its own `install.sh` and `uninstall.sh`,
which install it for one person, are not used. The scene renderer is built apart, from the
picker, which offers to build it again when the patches change; it needs git, cmake, ninja and
g++.
