# Appearance and widgets

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

Nekoland draws the [desktop shell](desktop.md) itself. Its applications use GTK
and libadwaita or Slint. Each toolkit has its own styling path.

[GTK 4 and libadwaita](#gtk-4-and-libadwaita) ·
[GTK 3 and X11](#gtk-3-and-x11) ·
[Desktop portals](#desktop-portals) ·
[Slint widgets](#slint-widgets)

## GTK 4 and libadwaita

Preview the GTK style in **Settings › 設計語言**. Enable it in **Settings › 外觀**.
Settings copies [nekoland.css](../data/themes/gtk/nekoland.css) into
`~/.config/gtk-4.0/nekoland/` and imports it from `~/.config/gtk-4.0/gtk.css`,
preserving other rules. Reopen running applications to pick up changes.
Settings previews them immediately. The stylesheet needs GTK 4.20 or later.

The stylesheet provides light and dark palettes, Ubuntu Sans and Noto Sans CJK TC,
translucent sidebars and press animations. It covers libadwaita surfaces and accents,
buttons, switches, sliders, fields, segmented controls, menus, calendars, tabs,
selections, cards, popovers, dialogs, toasts and tooltips. Nekoland's GTK apps share
[text button sizing](../crates/ui/src/style.rs).

The host GTK 4 stylesheet does not cover custom-drawn controls, Qt or Flatpak
applications using their runtime's own styles. GTK 3 has a separate theme.

### Corners and window controls

The compositor and applications share [radius constants](../crates/common/src/radius.rs).
A test checks that the CSS `--nekoland-radius-*` values match. Nested controls
share a corner center. Rows and segments have a 6 px radius. A 4 px inset gives
a 10 px container radius, an 8 px inset gives menus 14 px and a 12 px inset
around 10 px containers gives panels 22 px. Standalone buttons and fields use
8 px and windows use 14 px.

The installer sets the default GNOME `button-layout` to minimize, maximize and
close on the right, preserving user overrides. Settings can move the buttons to
the left and enable traffic lights with `window_buttons`.

## GTK 3 and X11

GTK 3 programs get the same look as a theme, `Nekoland`, which install.sh puts in
`/usr/local/share/themes`: `data/themes/gtk3/Nekoland/` holds its light and dark variants, on
Adwaita's, with the colours of `data/themes/gtk/nekoland.css`. Turning the look on in Settings
makes it GNOME's `gtk-theme`, which GTK 3 programs on Wayland read, and turning it off puts
the default back. X11 programs are given that setting, the icon and cursor themes, the
font, the buttons of the title bar, whether to be dark, and the DPI, GDK scale and cursor
size of the display's scale by `xsettingsd`, which the
compositor starts with XWayland and writes the file of, in `$XDG_RUNTIME_DIR`, again as
Settings or the dark switches change them. Qt, Wine and programs that draw their own
controls keep their own look. On a scaled display XWayland draws at the display's pixels,
not enlarged, so X11 programs that follow that DPI are sharp. Files dragged from a Wayland
window or the desktop drop into X11 programs, a Windows program in Wine among them, and
what X11 programs drag drops into Wayland's, through XDND.

X11 programs that do not draw their own title bar get one from Nekoland: the window's title,
and minimize, maximize and close at its right, above the window. Its edges and the bar's top
resize it, as an X11 program's own request to do so does. Maximized, it sits under the menu
bar; fullscreen, it is not drawn. It is drawn as GTK's header bar is: in Nekoland's look
while Settings has that on, in Adwaita's otherwise. A Windows App program's window, which
has Windows' title bar in it, has the bar over that one.

## Desktop portals

Programs learn whether to be dark from `xdg-desktop-portal`. With
`xdg-desktop-portal-gtk` installed, copy `data/system/nekoland-portals.conf` to
`~/.config/xdg-desktop-portal/`; the GSetting
`org.gnome.desktop.interface color-scheme` then switches them. The portal runs in a
graphical session only: Nekoland starts systemd's `graphical-session.target` through
`nekoland-session.target`, which `install.sh` puts in `/usr/local/lib/systemd/user`, and
stops it as it ends, so the person's units wanted by that target run with it too.

## Slint widgets

The [Slint](https://slint.dev) gallery demonstrates the shared
[widgets](../crates/ui/ui/widgets.slint) and [theme](../crates/ui/ui/theme.slint).
It follows the system appearance. Set `NEKOLAND_THEME=dark` or `NEKOLAND_THEME=light`
to preview a specific variant.

```sh
cargo run --locked -p nekoland-ui --bin nekoland-gallery
```
