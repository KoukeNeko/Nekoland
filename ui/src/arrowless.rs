//! Lists to choose from, a drop-down's or a combo row's, open as Nekoland's menus do: with
//! no arrow pointing at what opened them. GTK draws that arrow whatever the look says, so
//! it is turned off on each such popover as it is first realized.

use gtk::glib::{self, gobject_ffi, subclass::signal::SignalId, translate::IntoGlib};
use gtk::prelude::*;

/// Called once, before any window is made.
pub fn drop_arrows() {
    let realize = SignalId::lookup("realize", gtk::Widget::static_type()).expect("GtkWidget::realize");
    // SAFETY: the hook is a plain function that lives as long as the program, with no data.
    unsafe {
        gobject_ffi::g_signal_add_emission_hook(realize.into_glib(), 0, Some(realized), std::ptr::null_mut(), None);
    }
}

unsafe extern "C" fn realized(
    _hint: *mut gobject_ffi::GSignalInvocationHint,
    count: u32,
    values: *const gobject_ffi::GValue,
    _data: glib::ffi::gpointer,
) -> glib::ffi::gboolean {
    // The first value is the widget being realized; glib::Value is a GValue.
    let Some(widget) = (count > 0).then(|| &*values.cast::<glib::Value>()).and_then(|value| value.get::<gtk::Widget>().ok())
    else {
        return glib::ffi::GTRUE;
    };
    if let Ok(popover) = widget.downcast::<gtk::Popover>() {
        let choices = [gtk::DropDown::static_type(), adw::ComboRow::static_type()];
        if popover.has_css_class("menu") && choices.iter().any(|kind| popover.ancestor(*kind).is_some()) {
            popover.set_has_arrow(false);
        }
    }
    // Kept for every later realize.
    glib::ffi::GTRUE
}
