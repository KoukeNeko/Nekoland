//! The panel under the bar's network item, as the Mac's Wi-Fi menu: Wi-Fi with its switch,
//! the networks it knows and the others it hears, each joined with a click, the wired
//! connections with their addresses, and the way to the settings.

use std::{sync::mpsc, time::Duration};

use smithay::{
    backend::renderer::element::Id,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    control::{
        draw_icon, draw_list_row, draw_panel, draw_switch, draw_well, rect, show_line, to_f64, Layout, GAP,
        ICON, INSET, LIST_ROW, PADDING, WIDTH,
    },
    glass::Tier,
    menubar::{
        colors, font, show_text, Colors, Command as MenuCommand, Overlay, Popup, GAP_BELOW_BAR,
        MENU_BAR_HEIGHT,
    },
    radius,
    system::{self, Wifi, Wired},
    text::{self, Picture},
    Nekoland,
};

/// How often what the panel shows is read again while it is open.
const READ_EVERY: Duration = Duration::from_secs(2);
/// The room a well's title takes at its top.
const TITLE: i32 = 26;
/// The Wi-Fi well, its name beside its switch.
const HEADER: i32 = 32;
/// A wired connection's row: its address over its interface.
const WIRED_ROW: i32 = 40;
/// The round mark at the start of a network's row.
const BADGE: f64 = 26.0;
const KNOWN: &str = "已知網路";
const OTHERS: &str = "其他網路";
const WIRED: &str = "乙太網路";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Power,
    /// A network of the Wi-Fi's, by its place among them.
    Wifi(usize),
    /// A wired connection, which shows and does nothing when clicked.
    Wired(usize),
    Settings,
}

/// What is read off the compositor's thread, when the panel opens and every `READ_EVERY`.
#[derive(Clone, Debug, Default, PartialEq)]
struct Found {
    wifi: Option<Wifi>,
    known: Vec<String>,
    wired: Vec<Wired>,
}

fn read_found() -> Found {
    Found {
        wifi: system::read_wifi(),
        known: system::read_known_wifi(),
        wired: system::read_wired(),
    }
}

/// What the panel shows; it is drawn again when any of it changes.
#[derive(Clone, PartialEq)]
struct Shown {
    dark: bool,
    found: Found,
    hovered: Option<Part>,
}

pub struct Panel {
    /// Its left edge, from the output's.
    x: i32,
    reader: Option<mpsc::Receiver<Found>>,
    /// None until the first reading comes, and the panel is not shown before.
    found: Option<Found>,
    pressed: Option<Part>,
    hovered: Option<Part>,
    shown: Option<Shown>,
    picture: Option<Picture>,
    id: Id,
}

impl Panel {
    fn new(x: i32) -> Self {
        let (send, reader) = mpsc::channel();
        // It stops once the panel closes and nobody takes what it reads.
        let spawned = std::thread::Builder::new()
            .name("nekoland-network-panel".into())
            .spawn(move || {
                let mut first = true;
                loop {
                    let found = read_found();
                    // What is heard is what the last scan heard, which may be minutes old.
                    if std::mem::take(&mut first) && found.wifi.as_ref().is_some_and(|wifi| wifi.on) {
                        system::run("nmcli", &["device", "wifi", "rescan"]);
                    }
                    if send.send(found).is_err() {
                        return;
                    }
                    std::thread::sleep(READ_EVERY);
                }
            });
        if let Err(err) = &spawned {
            tracing::warn!("network panel: {err}");
        }
        Self {
            x,
            reader: spawned.is_ok().then_some(reader),
            found: None,
            pressed: None,
            hovered: None,
            shown: None,
            picture: None,
            id: Id::new(),
        }
    }

    /// Wi-Fi's well with its switch; the networks it knows, then the others; the wired
    /// connections; and the settings.
    fn layout(found: &Found) -> Layout<Part> {
        let inner = WIDTH - PADDING * 2;
        let (mut groups, mut parts) = (Vec::new(), Vec::new());
        let mut y = PADDING;
        let row = |y, height| rect(PADDING + INSET, y, inner - INSET * 2, height);
        if let Some(wifi) = &found.wifi {
            groups.push((rect(PADDING, y, inner, HEADER), None));
            parts.push((Part::Power, rect(PADDING + inner - 50, y + 6, 38, 20)));
            y += HEADER + GAP;
            let networks = if wifi.on { wifi.networks.as_slice() } else { &[] };
            let known =
                |index: &usize| networks[*index].active || found.known.contains(&networks[*index].ssid);
            let (known, others): (Vec<usize>, Vec<usize>) = (0..networks.len()).partition(known);
            for (title, indexes) in [(KNOWN, known), (OTHERS, others)] {
                if indexes.is_empty() {
                    continue;
                }
                let height = TITLE + LIST_ROW * indexes.len() as i32 + INSET;
                groups.push((rect(PADDING, y, inner, height), Some(title)));
                for (place, index) in indexes.into_iter().enumerate() {
                    parts.push((
                        Part::Wifi(index),
                        row(y + TITLE + LIST_ROW * place as i32, LIST_ROW),
                    ));
                }
                y += height + GAP;
            }
        }
        if !found.wired.is_empty() {
            let height = TITLE + WIRED_ROW * found.wired.len() as i32 + INSET;
            groups.push((rect(PADDING, y, inner, height), Some(WIRED)));
            for index in 0..found.wired.len() {
                parts.push((
                    Part::Wired(index),
                    row(y + TITLE + WIRED_ROW * index as i32, WIRED_ROW),
                ));
            }
            y += height + GAP;
        }
        groups.push((rect(PADDING, y, inner, LIST_ROW + INSET * 2), None));
        parts.push((Part::Settings, row(y + INSET, LIST_ROW)));
        Layout {
            height: y + LIST_ROW + INSET * 2 + PADDING,
            groups,
            parts,
        }
    }

    fn part_at(layout: &Layout<Part>, at: Point<i32, Logical>) -> Option<Part> {
        layout
            .parts
            .iter()
            .find(|(part, area)| !matches!(part, Part::Wired(_)) && area.contains(at))
            .map(|(part, _)| *part)
    }

    fn draw(&mut self, shown: &Shown, layout: &Layout<Part>) {
        let colors = colors(shown.dark);
        let Some((surface, cr)) = draw_panel(WIDTH, layout.height, shown.dark, radius::PANEL) else {
            return;
        };
        let (small, label, bold) = (font("", 9.0), font("", 10.0), font("Bold", 10.0));
        for (group, title) in &layout.groups {
            draw_well(&cr, &colors, *group, f64::from(radius::WELL));
            if let Some(title) = title {
                let (x, y) = (f64::from(group.loc.x + 12), f64::from(group.loc.y + 18));
                show_text(&cr, title, &small, x, y, colors.ink_3);
            }
        }
        let found = &shown.found;
        for (part, area) in &layout.parts {
            let (x, y, w, h) = to_f64(*area);
            let center = y + h / 2.0;
            let lit = shown.hovered == Some(*part);
            match *part {
                Part::Power => {
                    show_text(&cr, "Wi-Fi", &bold, f64::from(PADDING + 12), center, colors.ink);
                    draw_switch(
                        &cr,
                        &colors,
                        (x, y, w, h),
                        found.wifi.as_ref().is_some_and(|wifi| wifi.on),
                    );
                }
                Part::Wifi(index) => {
                    let Some(network) = found.wifi.as_ref().and_then(|wifi| wifi.networks.get(index)) else {
                        continue;
                    };
                    let color = draw_list_row(&cr, &colors, *area, lit);
                    draw_badge(
                        &cr,
                        &colors,
                        (x + 4.0, center),
                        signal_icon(network.signal),
                        network.active,
                        lit,
                    );
                    let lock = if network.secure {
                        f64::from(ICON) + 8.0
                    } else {
                        0.0
                    };
                    let left = x + 4.0 + BADGE + 10.0;
                    show_line(
                        &cr,
                        &network.ssid,
                        &label,
                        (left, center, x + w - 8.0 - lock - left),
                        color,
                    );
                    if network.secure {
                        draw_icon(
                            &cr,
                            "changes-prevent-symbolic",
                            x + w - 8.0 - f64::from(ICON),
                            center,
                            color,
                        );
                    }
                }
                Part::Wired(index) => {
                    let Some(wired) = found.wired.get(index) else {
                        continue;
                    };
                    draw_badge(
                        &cr,
                        &colors,
                        (x + 4.0, center),
                        "network-wired-symbolic",
                        wired.connected,
                        false,
                    );
                    let left = x + 4.0 + BADGE + 10.0;
                    let width = x + w - 8.0 - left;
                    // Its address, or its state without one, over the interface it is on.
                    let state = match &wired.address {
                        Some(address) if wired.connected => address.as_str(),
                        _ if wired.connected => "已連線",
                        _ => "未連線",
                    };
                    show_line(&cr, state, &label, (left, center - 8.0, width), colors.ink);
                    show_line(&cr, &wired.interface, &small, (left, center + 9.0, width), colors.ink_3);
                }
                Part::Settings => {
                    let color = draw_list_row(&cr, &colors, *area, lit);
                    show_text(&cr, "網路設定…", &label, x + 8.0, center, color);
                }
            }
        }
        drop(cr);
        self.picture = text::picture(surface);
    }
}

fn signal_icon(signal: u32) -> &'static str {
    match signal {
        0..=24 => "network-wireless-signal-weak-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        _ => "network-wireless-signal-excellent-symbolic",
    }
}

/// A row's round mark with its icon, `(x, center)` its left edge and middle: filled in ink
/// for the connection in use, and the other way round on a row lit in ink.
fn draw_badge(
    cr: &cairo::Context,
    colors: &Colors,
    (x, center): (f64, f64),
    icon: &str,
    active: bool,
    lit: bool,
) {
    let (fill, alpha, ink) = match (active, lit) {
        (true, false) => (colors.ink, 1.0, colors.on_ink),
        (true, true) => (colors.on_ink, 1.0, colors.ink),
        (false, false) => (colors.ink, 0.1, colors.ink),
        (false, true) => (colors.on_ink, 0.2, colors.on_ink),
    };
    cr.arc(x + BADGE / 2.0, center, BADGE / 2.0, 0.0, std::f64::consts::TAU);
    cr.set_source_rgba(fill.0, fill.1, fill.2, alpha);
    let _ = cr.fill();
    draw_icon(cr, icon, x + (BADGE - f64::from(ICON)) / 2.0, center, ink);
}

impl Nekoland {
    /// Opens the network's panel under the bar's network item, or closes it.
    pub(crate) fn toggle_network_panel(&mut self) {
        if self.menu_bar.network_panel().is_some() {
            self.close_menu();
            return;
        }
        let Some(anchor) = self.network_anchor() else {
            return;
        };
        let width = self.bar_area().map_or(0, |area| area.size.w);
        let x = (anchor.loc.x + anchor.size.w / 2 - WIDTH / 2)
            .min(width - WIDTH - 6)
            .max(6);
        self.menu_bar.show(Popup::Network(Panel::new(x)));
    }

    /// Takes in what was read, and draws the panel again when anything it shows changed.
    pub(crate) fn refresh_network_panel(&mut self) {
        let dark = self.menu_bar.dark;
        let Some(panel) = self.menu_bar.network_panel_mut() else {
            return;
        };
        if let Some(found) = panel.reader.as_ref().and_then(|reader| reader.try_iter().last()) {
            panel.found = Some(found);
        }
        let Some(found) = panel.found.clone() else {
            return;
        };
        let shown = Shown {
            dark,
            found,
            hovered: panel.hovered,
        };
        if panel.shown.as_ref() == Some(&shown) && panel.picture.is_some() {
            return;
        }
        let waits = text::icon_waits();
        panel.draw(&shown, &Panel::layout(&shown.found));
        panel.shown = (text::icon_waits() == waits).then_some(shown);
    }

    pub(crate) fn network_panel_overlay(&self) -> Option<Overlay<'_>> {
        let output = self.bar_area()?;
        let panel = self.menu_bar.network_panel()?;
        let picture = panel.picture.as_ref()?;
        Some(Overlay {
            id: &panel.id,
            rect: Rectangle::new(
                output.loc + Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR)),
                picture.size,
            ),
            glass: Some((Tier::Menu, radius::PANEL)),
            alpha: 1.0,
            fade: self.menu_bar.popup_fade(self.config.animations),
            picture,
        })
    }

    /// The part of the panel at a point of the output, and whether the point is on the panel.
    fn network_part_at(&self, local: Point<i32, Logical>) -> (Option<Part>, bool) {
        let Some(panel) = self.menu_bar.network_panel() else {
            return (None, false);
        };
        let (Some(picture), Some(found)) = (&panel.picture, &panel.found) else {
            return (None, false);
        };
        let at = local - Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR));
        if !Rectangle::new((0, 0).into(), picture.size).contains(at) {
            return (None, false);
        }
        (Panel::part_at(&Panel::layout(found), at), true)
    }

    /// A press on the output, at `local`. Returns whether it was on the panel.
    pub(crate) fn network_press(&mut self, local: Point<i32, Logical>) -> bool {
        let (part, inside) = self.network_part_at(local);
        if let Some(panel) = self.menu_bar.network_panel_mut() {
            panel.pressed = part;
        }
        inside
    }

    pub(crate) fn network_motion(&mut self, local: Point<i32, Logical>) {
        let (hovered, _) = self.network_part_at(local);
        if let Some(panel) = self.menu_bar.network_panel_mut() {
            panel.hovered = hovered;
        }
    }

    pub(crate) fn network_release(&mut self, local: Point<i32, Logical>) {
        let (under, _) = self.network_part_at(local);
        let Some(panel) = self.menu_bar.network_panel_mut() else {
            return;
        };
        match panel.pressed.take().filter(|&part| Some(part) == under) {
            Some(Part::Power) => {
                let Some(wifi) = panel.found.as_mut().and_then(|found| found.wifi.as_mut()) else {
                    return;
                };
                wifi.on = !wifi.on;
                if !wifi.on {
                    wifi.networks.clear();
                }
                system::run("nmcli", &["radio", "wifi", if wifi.on { "on" } else { "off" }]);
            }
            Some(Part::Wifi(index)) => {
                let wifi = panel.found.as_ref().and_then(|found| found.wifi.as_ref());
                let Some(network) = wifi.and_then(|wifi| wifi.networks.get(index)) else {
                    return;
                };
                if !network.active {
                    system::join_wifi(&network.ssid);
                }
                self.close_menu();
            }
            Some(Part::Settings) => {
                self.close_menu();
                self.run_menu_command(MenuCommand::SettingsPage("網路"));
            }
            Some(Part::Wired(_)) | None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::WifiNetwork;

    fn network(ssid: &str, active: bool) -> WifiNetwork {
        WifiNetwork {
            ssid: ssid.into(),
            signal: 60,
            active,
            secure: true,
        }
    }

    #[test]
    fn known_networks_come_before_the_others_and_wired_ones_after() {
        let found = Found {
            wifi: Some(Wifi {
                on: true,
                networks: vec![
                    network("Home", true),
                    network("Cafe", false),
                    network("Office", false),
                ],
            }),
            known: vec!["Office".into()],
            wired: vec![Wired {
                interface: "eno1".into(),
                connected: true,
                address: None,
            }],
        };
        let layout = Panel::layout(&found);
        let titles: Vec<_> = layout.groups.iter().map(|(_, title)| *title).collect();
        assert_eq!(titles, [None, Some(KNOWN), Some(OTHERS), Some(WIRED), None]);
        let order: Vec<_> = layout.parts.iter().map(|(part, _)| *part).collect();
        assert_eq!(
            order,
            [
                Part::Power,
                Part::Wifi(0),
                Part::Wifi(2),
                Part::Wifi(1),
                Part::Wired(0),
                Part::Settings
            ]
        );
        // Off, Wi-Fi lists nothing but its switch.
        let off = Found {
            wifi: Some(Wifi {
                on: false,
                networks: vec![network("Home", true)],
            }),
            ..found
        };
        assert_eq!(
            Panel::layout(&off)
                .parts
                .iter()
                .filter(|(part, _)| matches!(part, Part::Wifi(_)))
                .count(),
            0
        );
    }
}
