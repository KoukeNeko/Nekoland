//! Hot corners: pointing into a corner of a display does what the configuration says.

use smithay::utils::{Logical, Point};

use crate::{config::HotCorner, state::Nekoland};

/// Returns which monitor corner `0..=3` contains `pos`, or `None` outside the 1px corner zones.
fn corner_at(pos: Point<f64, Logical>, geometry: smithay::utils::Rectangle<f64, Logical>) -> Option<u8> {
    if !geometry.contains(pos) {
        return None;
    }
    let left = pos.x < geometry.loc.x + 1.0;
    let right = pos.x >= geometry.loc.x + geometry.size.w - 1.0;
    let top = pos.y < geometry.loc.y + 1.0;
    let bottom = pos.y >= geometry.loc.y + geometry.size.h - 1.0;
    match (top, bottom, left, right) {
        (true, _, true, _) => Some(0),
        (true, _, _, true) => Some(1),
        (_, true, true, _) => Some(2),
        (_, true, _, true) => Some(3),
        _ => None,
    }
}

impl Nekoland {
    /// Acts once as the pointer comes into a corner, and again only after it has left it,
    /// which a jump straight from one corner to another does too. Not while a button is
    /// held: a window dragged into a corner goes into that quarter of the display instead.
    pub fn corner_motion(&mut self, pos: Point<f64, Logical>) {
        let corner = self
            .space
            .outputs()
            .filter_map(|output| self.space.output_geometry(output))
            .find(|geometry| geometry.to_f64().contains(pos))
            .and_then(|geometry| {
                let index = corner_at(pos, geometry.to_f64())?;
                let action = match index {
                    0 => self.config.hot_corner_top_left,
                    1 => self.config.hot_corner_top_right,
                    2 => self.config.hot_corner_bottom_left,
                    3 => self.config.hot_corner_bottom_right,
                    _ => return None,
                };
                Some((index, action))
            });
        let entered = corner.map(|(which, _)| which);
        if entered == self.in_hot_corner {
            return;
        }
        self.in_hot_corner = entered;
        if self.seat.get_pointer().is_some_and(|pointer| pointer.is_grabbed()) {
            return;
        }
        match corner.map(|(_, action)| action) {
            Some(HotCorner::Overview) => self.toggle_overview(),
            Some(HotCorner::Apps) => self.show_apps(""),
            Some(HotCorner::Lock) => self.lock_screen(),
            Some(HotCorner::None) | None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::corner_at;
    use smithay::utils::{Logical, Point, Rectangle};

    #[test]
    fn corner_at_detects_all_four_edges_and_rejects_interior() {
        let monitor = Rectangle::<f64, Logical>::new((0.0, 0.0).into(), (1920.0, 1080.0).into());
        assert_eq!(corner_at(Point::from((0.0, 0.0)), monitor), Some(0));
        assert_eq!(corner_at(Point::from((0.9, 0.9)), monitor), Some(0));
        assert_eq!(corner_at(Point::from((1919.5, 0.5)), monitor), Some(1));
        assert_eq!(corner_at(Point::from((0.5, 1079.5)), monitor), Some(2));
        assert_eq!(corner_at(Point::from((1919.5, 1079.5)), monitor), Some(3));

        // Edges between corners and monitor center do not trigger hot corners.
        assert_eq!(corner_at(Point::from((960.0, 0.5)), monitor), None);
        assert_eq!(corner_at(Point::from((0.5, 540.0)), monitor), None);
        assert_eq!(corner_at(Point::from((960.0, 540.0)), monitor), None);
        assert_eq!(corner_at(Point::from((-0.1, 0.0)), monitor), None);
        assert_eq!(corner_at(Point::from((1920.0, 0.0)), monitor), None);
    }

    #[test]
    fn corner_at_handles_offset_secondary_monitor() {
        let secondary =
            Rectangle::<f64, Logical>::new((1920.0, 100.0).into(), (1280.0, 720.0).into());
        assert_eq!(corner_at(Point::from((1920.2, 100.2)), secondary), Some(0));
        assert_eq!(corner_at(Point::from((3199.5, 100.2)), secondary), Some(1));
        assert_eq!(corner_at(Point::from((1920.2, 819.5)), secondary), Some(2));
        assert_eq!(corner_at(Point::from((3199.5, 819.5)), secondary), Some(3));
        assert_eq!(corner_at(Point::from((0.0, 0.0)), secondary), None);
    }
}
