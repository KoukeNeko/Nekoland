//! The layouts Super+Z offers at the top right of the window in front, as Windows' do: a
//! part of one chosen puts the window there.

use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::element::Id,
    desktop::Window,
    input::keyboard::Keysym,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    control::{draw_panel, ease_out, OPEN_TIME},
    glass::Tier,
    menubar::{colors, Overlay},
    radius,
    text::{self, Picture},
    windows::is_managed,
    Nekoland,
};

/// A rectangle as x, y, width and height.
type Frac = (f64, f64, f64, f64);

/// Each layout's parts, as fractions of the display, and the window command for each.
const LAYOUTS: [&[(Frac, &str)]; 6] = [
    &[((0.0, 0.0, 0.5, 1.0), "left"), ((0.5, 0.0, 0.5, 1.0), "right")],
    &[((0.0, 0.0, 2.0 / 3.0, 1.0), "first-two-thirds"), ((2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0), "last-third")],
    &[((0.0, 0.0, 1.0 / 3.0, 1.0), "first-third"), ((1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0), "last-two-thirds")],
    &[
        ((0.0, 0.0, 1.0 / 3.0, 1.0), "first-third"),
        ((1.0 / 3.0, 0.0, 1.0 / 3.0, 1.0), "center-third"),
        ((2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0), "last-third"),
    ],
    &[
        ((0.0, 0.0, 0.5, 1.0), "left"),
        ((0.5, 0.0, 0.5, 0.5), "top-right"),
        ((0.5, 0.5, 0.5, 0.5), "bottom-right"),
    ],
    &[
        ((0.0, 0.0, 0.5, 0.5), "top-left"),
        ((0.5, 0.0, 0.5, 0.5), "top-right"),
        ((0.0, 0.5, 0.5, 0.5), "bottom-left"),
        ((0.5, 0.5, 0.5, 0.5), "bottom-right"),
    ],
];
const COLUMNS: usize = 3;
const PADDING: i32 = 12;
/// Its layouts' parts are inner pieces, at the padding from its edge.
const RADIUS: i32 = radius::around(radius::INNER, PADDING);
const GAP: i32 = 12;
const THUMB_W: i32 = 88;
const THUMB_H: i32 = 56;
/// Between the parts of a layout.
const PART_GAP: f64 = 3.0;
/// From the window's right edge, and from the display's edges.
const INSET: i32 = 8;
/// Below the window's top, past its title bar and the buttons in it.
const BELOW_TITLE: i32 = 52;

/// How long the pointer rests on a window's maximize button before the layouts come.
const REST: Duration = Duration::from_millis(400);

/// The window whose maximize button the pointer is on, the button, and since when; no time
/// once the layouts were shown for it or it was pressed, until the pointer has left it.
pub type MaximizeRest = (Window, Rectangle<i32, Logical>, Option<Instant>);

pub struct SnapLayouts {
    /// The window they are for.
    window: Window,
    /// The maximize button they came from, when it was the pointer resting on one.
    button: Option<Rectangle<i32, Logical>>,
    /// The layout and the part of it chosen.
    selected: (usize, usize),
    id: Id,
    picture: Option<Picture>,
    drawn: Option<((usize, usize), bool)>,
    rect: Rectangle<i32, Logical>,
    opened: Instant,
}

/// Where each part of each layout is drawn, in the panel.
fn part_rects() -> Vec<((usize, usize), Frac)> {
    let mut rects = Vec::new();
    for (layout, parts) in LAYOUTS.iter().enumerate() {
        let (column, row) = ((layout % COLUMNS) as i32, (layout / COLUMNS) as i32);
        let x = f64::from(PADDING + column * (THUMB_W + GAP));
        let y = f64::from(PADDING + row * (THUMB_H + GAP));
        for (part, ((px, py, pw, ph), _)) in parts.iter().enumerate() {
            let (w, h) = (f64::from(THUMB_W), f64::from(THUMB_H));
            rects.push((
                (layout, part),
                (
                    x + px * w + PART_GAP / 2.0,
                    y + py * h + PART_GAP / 2.0,
                    pw * w - PART_GAP,
                    ph * h - PART_GAP,
                ),
            ));
        }
    }
    rects
}

fn panel_size() -> (i32, i32) {
    let rows = LAYOUTS.len().div_ceil(COLUMNS) as i32;
    (
        2 * PADDING + COLUMNS as i32 * THUMB_W + (COLUMNS as i32 - 1) * GAP,
        2 * PADDING + rows * THUMB_H + (rows - 1) * GAP,
    )
}

impl Nekoland {
    /// Shows the layouts over the window in front, or closes them.
    pub fn toggle_snap_layouts(&mut self) {
        if self.snap_layouts.take().is_some() {
            return;
        }
        if let Some(window) = self.focused_window().filter(is_managed) {
            self.open_snap_layouts(window, None);
        }
    }

    /// Shows the layouts for a window: by the maximize button the pointer rests on, as
    /// Windows shows them, or at the window's top right.
    fn open_snap_layouts(&mut self, window: Window, button: Option<Rectangle<i32, Logical>>) {
        let (Some(at), Some(output)) = (self.space.element_location(&window), self.output_of(&window)) else {
            return;
        };
        let Some(area) = self.space.output_geometry(&output) else {
            return;
        };
        let (w, h) = panel_size();
        let size = window.geometry().size;
        let (x, y) = match button {
            // Under the button and centred on it, touching it, so the pointer gets there.
            Some(button) => (button.loc.x + (button.size.w - w) / 2, button.loc.y + button.size.h),
            None => {
                // Above the window where there is room, so it covers none of it; else under its title bar.
                let above = at.y - h - INSET;
                let top = area.loc.y + crate::menubar::MENU_BAR_HEIGHT + INSET;
                (at.x + size.w - w - INSET, if above >= top { above } else { at.y + BELOW_TITLE })
            }
        };
        // min then max, not clamp, which panics on a display narrower or shorter than the panel.
        let x = x.min(area.loc.x + area.size.w - w - INSET).max(area.loc.x + INSET);
        let y = y.min(area.loc.y + area.size.h - h - INSET).max(area.loc.y + INSET);
        self.snap_layouts = Some(SnapLayouts {
            window,
            button,
            selected: (0, 0),
            id: Id::new(),
            picture: None,
            drawn: None,
            rect: Rectangle::new((x, y).into(), (w, h).into()),
            opened: Instant::now(),
        });
    }

    fn apply_snap_layout(&mut self, (layout, part): (usize, usize)) {
        let Some(snap) = self.snap_layouts.take() else {
            return;
        };
        // The layouts of a button are for its window, which need not be the one in front.
        self.focus_window(&snap.window);
        let Some(parts) = LAYOUTS.get(layout) else {
            return;
        };
        if let Some((_, command)) = parts.get(part) {
            let window = self.focused_window();
            self.window_command(command);
            // What is left of the layout chosen offers the other windows, part after part.
            let commands: Vec<&'static str> = parts.iter().map(|(_, command)| *command).collect();
            if let Some(window) = window {
                self.offer_snap_assist(&window, command, Some(&commands));
            }
        }
    }

    /// The arrows go from part to part, and a row up or down; Return puts the window in the
    /// part chosen, Esc closes. Returns whether the layouts are shown.
    pub fn snap_layouts_key(&mut self, sym: Keysym) -> bool {
        let Some(snap) = self.snap_layouts.as_mut() else {
            return false;
        };
        let parts: Vec<(usize, usize)> = part_rects().into_iter().map(|(at, _)| at).collect();
        let index = parts.iter().position(|at| *at == snap.selected).unwrap_or(0);
        let count = parts.len();
        match sym {
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                let selected = snap.selected;
                self.apply_snap_layout(selected);
            }
            Keysym::Right | Keysym::Tab => snap.selected = parts[(index + 1) % count],
            Keysym::Left => snap.selected = parts[(index + count - 1) % count],
            Keysym::Down | Keysym::Up => {
                let (layout, part) = snap.selected;
                let row = if sym == Keysym::Down { COLUMNS } else { LAYOUTS.len() - COLUMNS };
                let other = (layout + row) % LAYOUTS.len();
                snap.selected = (other, part.min(LAYOUTS[other].len() - 1));
            }
            // Esc, and any other key, closes them.
            _ => self.snap_layouts = None,
        }
        true
    }

    fn snap_part_at(&self, pos: Point<f64, Logical>) -> Option<(usize, usize)> {
        let snap = self.snap_layouts.as_ref()?;
        let at = pos - snap.rect.loc.to_f64();
        part_rects()
            .into_iter()
            .find(|(_, (x, y, w, h))| at.x >= *x && at.x < x + w && at.y >= *y && at.y < y + h)
            .map(|(part, _)| part)
    }

    /// Whether the layouts are at `pos`: what lies under them is not pointed at through them.
    pub fn snap_layouts_covers(&self, pos: Point<f64, Logical>) -> bool {
        self.snap_layouts
            .as_ref()
            .is_some_and(|snap| snap.rect.to_f64().contains(pos))
    }

    pub fn snap_layouts_motion(&mut self, pos: Point<f64, Logical>) {
        if self.snap_layouts.is_none() {
            // The button the pointer is on; one it stays on keeps its time.
            let held = self.seat.get_pointer().is_some_and(|pointer| pointer.is_grabbed());
            let on = self.maximize_button_at(pos).filter(|_| !held);
            let same = matches!((&self.maximize_rest, &on), (Some((was, ..)), Some((now, _))) if was == now);
            if !same {
                self.maximize_rest = on.map(|(window, button)| (window, button, Some(Instant::now())));
            }
            return;
        }
        if let Some(part) = self.snap_part_at(pos) {
            if let Some(snap) = self.snap_layouts.as_mut() {
                snap.selected = part;
            }
            return;
        }
        // Layouts that came from a button go once the pointer has left both, as Windows' do.
        let left = self.snap_layouts.as_ref().is_some_and(|snap| {
            snap.button.is_some_and(|button| !snap.rect.merge(button).to_f64().contains(pos))
        });
        if left {
            self.snap_layouts = None;
            self.maximize_rest = None;
        }
    }

    /// A press on a part puts the window there; anywhere else closes the layouts. Returns
    /// whether they took the press.
    pub fn snap_layouts_press(&mut self, pos: Point<f64, Logical>) -> bool {
        // A button pressed does what it does, and shows no layouts until pointed at again.
        if let Some(rest) = self.maximize_rest.as_mut() {
            rest.2 = None;
        }
        let Some(snap) = self.snap_layouts.as_ref() else {
            return false;
        };
        let on_button = snap.button.is_some_and(|button| button.to_f64().contains(pos));
        match self.snap_part_at(pos) {
            Some(part) => self.apply_snap_layout(part),
            None => self.snap_layouts = None,
        }
        // The button they came from still takes its press: the window maximizes.
        !on_button
    }

    pub fn refresh_snap_layouts(&mut self) {
        if let Some((window, button, since)) = self.maximize_rest.as_mut() {
            if since.is_some_and(|since| since.elapsed() >= REST) {
                *since = None;
                let (window, button) = (window.clone(), *button);
                self.open_snap_layouts(window, Some(button));
            }
        }
        let dark = self.menu_bar.dark;
        let Some(snap) = self.snap_layouts.as_mut() else {
            return;
        };
        if snap.drawn == Some((snap.selected, dark)) && snap.picture.is_some() {
            return;
        }
        let colors = colors(dark);
        let (w, h) = panel_size();
        let Some((surface, cr)) = draw_panel(w, h, dark, RADIUS) else {
            return;
        };
        // The part chosen is solid ink, as anything chosen is.
        for (part, (x, y, pw, ph)) in part_rects() {
            text::rounded_rectangle(&cr, x, y, pw, ph, f64::from(radius::INNER));
            let alpha = if part == snap.selected { 1.0 } else { 0.18 };
            cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, alpha);
            let _ = cr.fill();
        }
        drop(cr);
        snap.picture = text::picture(surface);
        snap.drawn = Some((snap.selected, dark));
    }

    pub fn snap_layouts_overlay(&self) -> Option<Overlay<'_>> {
        let snap = self.snap_layouts.as_ref()?;
        let picture = snap.picture.as_ref()?;
        Some(Overlay {
            id: &snap.id,
            rect: Rectangle::new(snap.rect.loc, picture.size),
            glass: Some((Tier::Menu, RADIUS)),
            alpha: 1.0,
            fade: ease_out(snap.opened.elapsed().as_secs_f64() / OPEN_TIME) as f32,
            picture,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{panel_size, part_rects, LAYOUTS, PART_GAP, THUMB_W};

    #[test]
    fn panel_size_fits_two_rows_of_three_layouts() {
        assert_eq!(panel_size(), (312, 148));
    }

    #[test]
    fn part_rects_remain_inside_panel_with_expected_counts() {
        let (pw, ph) = panel_size();
        let rects = part_rects();
        let expected_parts: usize = LAYOUTS.iter().map(|parts| parts.len()).sum();
        assert_eq!(rects.len(), expected_parts);

        for &((layout, _part), (x, y, w, h)) in &rects {
            assert!(layout < LAYOUTS.len());
            assert!(x > 0.0 && y > 0.0);
            assert!(w > 0.0 && h > 0.0);
            assert!(x + w < f64::from(pw));
            assert!(y + h < f64::from(ph));
        }

        // First layout splits the thumbnail horizontally into two equal halves separated by PART_GAP.
        let left = rects[0].1;
        let right = rects[1].1;
        assert!((left.0 + left.2 + PART_GAP - right.0).abs() < 1e-9);
        assert!((left.2 + right.2 + 2.0 * PART_GAP - f64::from(THUMB_W)).abs() < 1e-9);
    }
}
