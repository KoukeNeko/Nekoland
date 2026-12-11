//! What the design language asks of Nekoland's own programs that the look does not ask of
//! every program: the look is over all of them, and another program's buttons keep the size
//! it made them.

use gtk::gdk;

/// A button with words, as an alert's: this high, its words this far from either side; and
/// the buttons of a row this far apart.
pub const BUTTON_HEIGHT: i32 = 32;
pub const BUTTON_SIDE: i32 = 14;
pub const BUTTON_GAP: i32 = 12;
/// A row of such buttons, in which the look makes a pick as high as they are.
pub const BUTTONS: &str = "nk-buttons";

/// Gives this program's buttons with words the design language's size, under the program's
/// own stylesheet, which still has the last word on its own buttons when added after this.
/// GTK marks a button `text-button` as its label is set; style classes set after the label,
/// as a builder's css_classes, drop the mark.
pub fn load() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&format!(
        "button.text-button:not(.pill):not(.circular), \
         button.image-text-button:not(.pill):not(.circular) \
         {{ min-height: {BUTTON_HEIGHT}px; padding: 0 {BUTTON_SIDE}px; }}"
    ));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The look, which draws every program's alerts, sizes and spaces their buttons as this.
    #[test]
    fn the_look_says_the_same() {
        let css = include_str!("../../../data/themes/gtk/nekoland.css");
        let rule = |selector: &str| {
            let rule = &css[css.find(selector).expect("the look has the rule")..];
            &rule[..rule.find('}').expect("the rule ends")]
        };
        let buttons = rule("dialog.alert .response-area > button,");
        assert!(buttons.contains(&format!("min-height: {BUTTON_HEIGHT}px;")), "height");
        assert!(buttons.contains(&format!("padding: 0 {BUTTON_SIDE}px;")), "sides");
        assert!(rule("dialog.alert .response-area,").contains(&format!("border-spacing: {BUTTON_GAP}px;")), "gap");
        // A pick's button has 5 above and below its content.
        let pick = rule(&format!(".{BUTTONS} > dropdown > button"));
        assert!(pick.contains(&format!("min-height: {}px;", BUTTON_HEIGHT - 10)), "pick");
    }
}
