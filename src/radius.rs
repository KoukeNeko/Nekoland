// Nekoland's corners, in points. The small pieces inside anything, a menu's rows, what is lit,
// a segment, all have one radius; whatever holds them is rounder by the gap between them, so
// that corners one inside another share a centre. The gaps are here too, so that the two
// cannot part. The programs include this file as it is (ui/src/main.rs), and GTK's look,
// shell/gtk/nekoland.css, says the same as --nekoland-radius-*. An icon's own shape is the
// icon's, not one of these.

/// What is inside something else: rows, what is lit, segments, a picture in a row.
pub const INNER: i32 = 6;
/// A field or a button on its own, and a label.
pub const CONTROL: i32 = 8;
/// Windows, and the cards and sheets that stand alone as they do.
pub const WINDOW: i32 = 14;

/// Between a well's edge and its rows.
pub const WELL_GAP: i32 = 4;
/// A well: a group of rows, or a tile, set into a panel.
pub const WELL: i32 = around(INNER, WELL_GAP);
/// Between a menu's edge and its rows.
pub const MENU_GAP: i32 = 8;
/// A menu, its rows straight on its glass.
pub const MENU: i32 = around(INNER, MENU_GAP);
/// Between a panel's edge and its wells.
pub const PANEL_GAP: i32 = 12;
/// A panel of wells, as the control center.
pub const PANEL: i32 = around(WELL, PANEL_GAP);
/// Between a notification's edge and its picture and words.
pub const NOTICE_GAP: i32 = 12;
/// A notification, round about its picture.
pub const NOTICE: i32 = around(INNER, NOTICE_GAP);

/// The corners of what holds pieces with corners `inner` at `gap` from its edge.
pub const fn around(inner: i32, gap: i32) -> i32 {
    inner + gap
}

/// Each corner as GTK's look names it.
#[allow(dead_code)]
pub const NAMED: [(&str, i32); 6] = [
    ("inner", INNER),
    ("control", CONTROL),
    ("window", WINDOW),
    ("well", WELL),
    ("menu", MENU),
    ("panel", PANEL),
];

#[cfg(test)]
mod radius_tests {
    use super::*;

    /// GTK's look says the same as this file.
    #[test]
    fn gtk_says_the_same() {
        let css = include_str!("../shell/gtk/nekoland.css");
        for (name, value) in NAMED {
            assert!(css.contains(&format!("--nekoland-radius-{name}: {value}px;")), "nekoland.css: {name}");
        }
        assert_eq!((MENU, PANEL), (14, 22));
    }
}
