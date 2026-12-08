//! Sidebars as the Mac's: every program's starts as wide as every other's, its edge can be
//! dragged wider or narrower, and the program keeps the width it was left at.
//!
//! libadwaita's split views have no edge to drag and size a sidebar by a fraction of the
//! window instead; here the smallest and largest width they may take are both set to the one
//! asked for, and the edge is found where the sidebar ends.

// Each program uses part of this.
#![allow(dead_code)]

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

/// How wide a sidebar starts. shortcut: AppKit publishes no number for its "standard sidebar
/// size"; these three are guesses, to be measured against a Mac's Finder when one is at hand.
pub const WIDTH: f64 = 240.0;
/// How narrow and how wide its edge can be dragged.
pub const MIN_WIDTH: f64 = 150.0;
pub const MAX_WIDTH: f64 = 400.0;
/// How far either side of the edge a press takes hold of it.
const GRIP: f64 = 4.0;

/// Makes the sidebar of `split`, an `adw::OverlaySplitView` or `adw::NavigationSplitView`,
/// as wide as it was last left in the program `name`, or `WIDTH`, and its edge draggable.
pub fn sidebar(split: &impl IsA<gtk::Widget>, name: &'static str) {
    let view = split.as_ref().clone();
    let set = move |width: f64| {
        // The largest first when it grows, the smallest first when it shrinks, so the two
        // never cross.
        let (first, second) = if width > view.property::<f64>("max-sidebar-width") {
            ("max-sidebar-width", "min-sidebar-width")
        } else {
            ("min-sidebar-width", "max-sidebar-width")
        };
        view.set_property(first, width);
        view.set_property(second, width);
    };
    let split = split.as_ref().clone();
    resizable(&split.clone(), move || split.property::<Option<gtk::Widget>>("sidebar"), name, set);
}

/// Makes `sidebar()`'s widget, inside `area`, as wide as it was last left in `name`, or
/// `WIDTH`, through `set`, and its edge, within `area`, draggable.
pub fn resizable(
    area: &impl IsA<gtk::Widget>,
    sidebar: impl Fn() -> Option<gtk::Widget> + 'static,
    name: &'static str,
    set: impl Fn(f64) + 'static,
) {
    let area = area.as_ref().clone();
    let width = Rc::new(Cell::new(load(name)));
    set(width.get());
    let set = Rc::new(set);
    let sidebar = Rc::new(sidebar);

    // Where the edge is in `area`, and whether the sidebar is on its left.
    let edge = {
        let area = area.clone();
        let sidebar = sidebar.clone();
        move || -> Option<(f64, bool)> {
            let sidebar = sidebar().filter(|sidebar| sidebar.is_mapped())?;
            let bounds = sidebar.compute_bounds(&area)?;
            let (left, right) = (f64::from(bounds.x()), f64::from(bounds.x() + bounds.width()));
            // Not when it fills the window, as a split view shows it when it is narrow.
            if right - left >= f64::from(area.width()) - 1.0 {
                return None;
            }
            Some(if left <= 0.5 { (right, true) } else { (left, false) })
        }
    };
    let near = {
        let edge = edge.clone();
        move |x: f64| edge().filter(|(at, _)| (x - at).abs() <= GRIP)
    };

    let start = Rc::new(Cell::new(None::<(f64, bool)>));
    let drag = gtk::GestureDrag::new();
    // Before what is under the edge, a list's row or a scroll bar, takes the press.
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    drag.connect_drag_begin({
        let near = near.clone();
        let start = start.clone();
        let width = width.clone();
        move |drag, x, _| match near(x) {
            Some((_, left)) => {
                start.set(Some((width.get(), left)));
                drag.set_state(gtk::EventSequenceState::Claimed);
            }
            None => {
                drag.set_state(gtk::EventSequenceState::Denied);
            }
        }
    });
    drag.connect_drag_update({
        let start = start.clone();
        let width = width.clone();
        let set = set.clone();
        move |_, dx, _| {
            if let Some((from, left)) = start.get() {
                let to = (if left { from + dx } else { from - dx }).clamp(MIN_WIDTH, MAX_WIDTH).round();
                if to != width.get() {
                    width.set(to);
                    set(to);
                }
            }
        }
    });
    drag.connect_drag_end({
        let start = start.clone();
        let width = width.clone();
        move |_, _, _| {
            if start.take().is_some() {
                save(name, width.get());
            }
        }
    });
    area.add_controller(drag);

    let motion = gtk::EventControllerMotion::new();
    motion.connect_motion({
        let area = area.clone();
        let start = start.clone();
        move |_, x, _| {
            let over = start.get().is_some() || near(x).is_some();
            area.set_cursor_from_name(over.then_some("col-resize"));
        }
    });
    motion.connect_leave({
        let area = area.clone();
        move |_| {
            if start.get().is_none() {
                area.set_cursor_from_name(None);
            }
        }
    });
    area.add_controller(motion);
}

fn path(name: &str) -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| glib::home_dir().join(".local/state"))
        .join("nekoland/sidebar")
        .join(name)
}

fn load(name: &str) -> f64 {
    parse(&std::fs::read_to_string(path(name)).unwrap_or_default())
}

fn parse(text: &str) -> f64 {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|width| width.is_finite())
        .map_or(WIDTH, |width| width.clamp(MIN_WIDTH, MAX_WIDTH))
}

fn save(name: &str, width: f64) {
    let path = path(name);
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, format!("{width}\n")));
    if let Err(err) = written {
        eprintln!("sidebar width: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_width_is_read_within_bounds() {
        assert_eq!(parse("260\n"), 260.0);
        assert_eq!(parse(""), WIDTH);
        assert_eq!(parse("wide"), WIDTH);
        assert_eq!(parse("10"), MIN_WIDTH);
        assert_eq!(parse("9000"), MAX_WIDTH);
        assert_eq!(parse("NaN"), WIDTH);
    }
}
