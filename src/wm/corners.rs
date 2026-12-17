//! Hot corners: pointing into a corner of a display does what the configuration says.

use smithay::utils::{Logical, Point};

use crate::{config::HotCornerAction, state::Nekoland};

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
        let Some((_, hot_corner)) = corner else {
            return;
        };
        if hot_corner.action == HotCornerAction::None || !hot_corner.modifiers.matches(self.modifiers()) {
            return;
        }
        if hot_corner.modifiers.logo {
            // Do not fire the Super-alone shortcut when the modifier is released after triggering.
            self.super_tap = false;
        }
        match hot_corner.action {
            HotCornerAction::Overview => self.toggle_overview(),
            HotCornerAction::Apps => self.show_apps(""),
            HotCornerAction::Lock => self.lock_screen(),
            HotCornerAction::None => {}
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

    #[test]
    fn hot_corner_parses_and_formats_modifiers() {
        use crate::config::{HotCorner, HotCornerAction, HotCornerModifiers};

        let plain = HotCorner::try_from("overview".to_string()).unwrap();
        assert_eq!(plain.action, HotCornerAction::Overview);
        assert!(plain.modifiers.is_empty());
        assert_eq!(String::from(plain), "overview");

        let with_cmd_alt = HotCorner::try_from("Cmd+Option+lock".to_string()).unwrap();
        assert_eq!(
            with_cmd_alt,
            HotCorner {
                action: HotCornerAction::Lock,
                modifiers: HotCornerModifiers {
                    logo: true,
                    alt: true,
                    ..Default::default()
                },
            }
        );
        assert_eq!(String::from(with_cmd_alt), "Super+Alt+lock");

        let none = HotCorner::try_from("Super+none".to_string()).unwrap();
        assert_eq!(none, HotCorner::NONE);
        assert_eq!(String::from(none), "none");

        assert!(HotCorner::try_from("Bogus+overview".to_string()).is_err());
        assert!(HotCorner::try_from("Super+unknown".to_string()).is_err());
    }

    #[test]
    fn hot_corner_modifiers_match_held_keys() {
        use crate::config::HotCornerModifiers;
        use smithay::input::keyboard::ModifiersState;

        let any = HotCornerModifiers::default();
        let none_held = ModifiersState::default();
        let super_held = ModifiersState { logo: true, ..Default::default() };
        let super_alt_held = ModifiersState { logo: true, alt: true, ..Default::default() };

        // Unmodified hot corner triggers regardless of held modifiers.
        assert!(any.matches(none_held));
        assert!(any.matches(super_held));

        // Modified hot corner requires the exact modifier set.
        let need_super = HotCornerModifiers { logo: true, ..Default::default() };
        assert!(!need_super.matches(none_held));
        assert!(need_super.matches(super_held));
        assert!(!need_super.matches(super_alt_held));

        let need_super_alt = HotCornerModifiers { logo: true, alt: true, ..Default::default() };
        assert!(!need_super_alt.matches(super_held));
        assert!(need_super_alt.matches(super_alt_held));
    }
}
