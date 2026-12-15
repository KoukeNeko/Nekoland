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
/// A drop-down or combo row whose list is `choices`', which the look marks by its own check.
pub const CHOICES: &str = "nk-choices";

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
    list_choices_as_menus();
}

/// Every drop-down and combo row of this program lists its choices with `choices` as it is
/// realized, unless it was given a list of its own. A hook on every widget's realize, as
/// there is no other way to reach each of them where they are built.
fn list_choices_as_menus() {
    use gtk::glib::{self, gobject_ffi, prelude::*, translate::*};
    unsafe extern "C" fn realized(
        _: *mut gobject_ffi::GSignalInvocationHint,
        _: u32,
        params: *const gobject_ffi::GValue,
        _: glib::ffi::gpointer,
    ) -> glib::ffi::gboolean {
        // The first of a signal's values is the widget it is emitted on.
        let value: glib::Value = unsafe { from_glib_none(params) };
        if let Ok(widget) = value.get::<gtk::Widget>() {
            use gtk::prelude::*;
            let pick = widget.is::<gtk::DropDown>() || widget.is::<adw::ComboRow>();
            if pick && widget.property::<Option<gtk::ListItemFactory>>("list-factory").is_none() {
                widget.add_css_class(CHOICES);
                widget.set_property("list-factory", choices(&widget));
            }
        }
        glib::ffi::GTRUE
    }
    // The signal exists once the widget class does, which nothing may have made yet.
    let _class = glib::Class::<gtk::Widget>::from_type(gtk::Widget::static_type());
    let realize = glib::subclass::signal::SignalId::lookup("realize", gtk::Widget::static_type())
        .expect("GTK's widgets are realized");
    unsafe {
        gobject_ffi::g_signal_add_emission_hook(realize.into_glib(), 0, Some(realized), std::ptr::null_mut(), None);
    }
}

/// A drop-down's or combo row's list, as a menu's entries: the check before the words, on
/// the choice made alone. GTK's own list puts its check after the words, and the rows'
/// :selected, which the look would mark, follows the pointer.
fn choices(owner: &gtk::Widget) -> gtk::SignalListItemFactory {
    use gtk::{glib, prelude::*};
    let factory = gtk::SignalListItemFactory::new();
    let chosen =
        gtk::PropertyExpression::new(owner.type_(), Some(gtk::ObjectExpression::new(owner)), "selected-item");
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list's item");
        let mark = gtk::Image::from_icon_name("nekoland-check-symbolic");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        row.append(&mark);
        row.append(&gtk::Label::builder().xalign(0.0).build());
        item.set_child(Some(&row));
        let shown = gtk::PropertyExpression::new(gtk::ListItem::static_type(), None::<gtk::Expression>, "item");
        // The values are the item's own, then the expressions'.
        gtk::ClosureExpression::with_callback([shown.upcast(), chosen.clone().upcast()], |values| {
            let shown = values[1].get::<Option<glib::Object>>().ok().flatten();
            let chosen = values[2].get::<Option<glib::Object>>().ok().flatten();
            if shown.is_some() && shown == chosen { 1.0 } else { 0.0 }
        })
        .bind(&mark, "opacity", Some(item));
    });
    let owner = owner.downgrade();
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list's item");
        let (Some(owner), Some(object)) = (owner.upgrade(), item.item()) else {
            return;
        };
        let label = item.child().and_then(|row| row.last_child()).and_downcast::<gtk::Label>().expect("set up above");
        // As GTK's own list: the owner's expression, or else the item's string.
        let text = match owner.property::<Option<gtk::Expression>>("expression") {
            Some(expression) => expression.evaluate(Some(&object)).and_then(|text| text.get::<String>().ok()),
            None => object.downcast_ref::<gtk::StringObject>().map(|text| text.string().into()),
        };
        label.set_label(text.as_deref().unwrap_or_default());
    });
    factory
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
        assert!(css.contains(&format!(".{CHOICES} popover.menu listview > row > box > image {{")), "choices");
    }
}
