// A menu's measures, in points: the compositor's menus are drawn by them, GTK's look
// (data/themes/gtk/nekoland.css) says the same, and the design page shows them. The gap around the
// rows and the menu's corners are radius.rs's MENU_GAP and MENU. The programs include this
// file as they include radius.rs.

/// An entry's row.
pub const ROW_HEIGHT: i32 = 32;
/// A separator's row, its line 1 tall across the middle.
pub const SEPARATOR_HEIGHT: i32 = 12;
/// The entries' words, Nekoland's font at this many points, medium.
pub const POINTS: f64 = 11.0;
pub const MIN_WIDTH: i32 = 220;
/// Room on the left of an entry for its check mark or icon, kept in every menu as the Mac's.
pub const CHECK_COLUMN: i32 = 22;
/// The check mark's size.
pub const CHECK_MARK: i32 = 14;
/// How far into its row the mark is: its ink is the middle 10 of its 14, so it has as much
/// room before it, 6, as between it and the words.
pub const CHECK_INSET: i32 = 4;
/// How far a submenu tucks under the menu it opens from.
pub const SUBMENU_OVERLAP: i32 = 4;

#[cfg(test)]
mod menu_size_tests {
    use super::*;

    /// GTK's look says the same as this file.
    #[test]
    fn gtk_says_the_same() {
        let css = include_str!("../../../data/themes/gtk/nekoland.css");
        let rows = &css[css.find("popover.menu modelbutton {").expect("the look's menu rows")..];
        let rows = &rows[..rows.find('}').expect("the rule ends")];
        assert!(rows.contains(&format!("min-height: {ROW_HEIGHT}px;")), "row height");
        assert!(rows.contains(&format!("font-size: {POINTS}pt;")), "points");
        let line = SEPARATOR_HEIGHT / 2;
        assert!(css.contains(&format!("margin: {line}px 4px {}px;", SEPARATOR_HEIGHT - line - 1)), "separator");
        let gap = crate::radius::MENU_GAP;
        assert!(css.contains(&format!("padding: {gap}px;")), "gap");
        assert!(css.contains(&format!("min-width: {}px;", MIN_WIDTH - gap * 2)), "width");
        assert!(css.contains(&format!("min-width: {CHECK_MARK}px;")), "check mark");
        assert!(css.contains(&format!("background-position: {CHECK_INSET}px center;")), "a list's check mark");
    }
}
