//! A ring where the mouse is clicked while 截圖 records with 顯示滑鼠點按 on, as the Mac's
//! screen recording shows clicks.

use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::element::Id,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    menubar::Overlay,
    text::{self, Picture},
    Nekoland,
};

const SHOWN_FOR: Duration = Duration::from_millis(500);
const SIZE: i32 = 44;

#[derive(Default)]
pub struct Clicks {
    ring: Option<Picture>,
    /// Where each click still shown was, and when.
    shown: Vec<(Point<f64, Logical>, Instant, Id)>,
}

impl Nekoland {
    /// Notes a click at `at`, when the recording going on shows them.
    pub fn show_click(&mut self, at: Point<f64, Logical>) {
        let bar = &self.menu_bar;
        if !(bar.recording && !bar.recording_paused && bar.recording_clicks) {
            return;
        }
        if self.clicks.ring.is_none() {
            self.clicks.ring = draw_ring();
        }
        self.clicks
            .shown
            .retain(|(_, when, _)| when.elapsed() < SHOWN_FOR);
        self.clicks.shown.push((at, Instant::now(), Id::new()));
    }

    pub fn click_overlays(&self) -> Vec<Overlay<'_>> {
        let Some(ring) = &self.clicks.ring else {
            return Vec::new();
        };
        let overlays: Vec<Overlay<'_>> = self
            .clicks
            .shown
            .iter()
            .filter(|(_, when, _)| when.elapsed() < SHOWN_FOR)
            .map(|(at, when, id)| {
                let half = f64::from(SIZE) / 2.0;
                let loc = Point::from(((at.x - half).round() as i32, (at.y - half).round() as i32));
                Overlay {
                    id,
                    rect: Rectangle::new(loc, ring.size),
                    glass: None,
                    alpha: 1.0 - (when.elapsed().as_secs_f32() / SHOWN_FOR.as_secs_f32()),
                    fade: 1.0,
                    picture: ring,
                }
            })
            .collect();
        // Frames keep coming while a ring fades.
        if !overlays.is_empty() {
            if let Some(redraw) = &self.redraw {
                redraw.ping();
            }
        }
        overlays
    }
}

/// A dark disc with a light edge, seen on light and dark windows alike.
fn draw_ring() -> Option<Picture> {
    let surface = text::canvas(SIZE, SIZE).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        let c = f64::from(SIZE) / 2.0;
        cr.arc(c, c, c - 2.0, 0.0, std::f64::consts::TAU);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.8);
        cr.set_line_width(2.0);
        let _ = cr.stroke();
    }
    text::picture(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_drawn_at_its_size() {
        let ring = draw_ring().expect("ring");
        assert_eq!((ring.size.w, ring.size.h), (SIZE, SIZE));
    }
}
