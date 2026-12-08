//! Loaded into each program Nekoland starts, through `LD_PRELOAD`, it makes GTK 4's menus
//! as the Mac's are: a submenu opens beside its menu, on the right or on the left where the
//! right has no room, instead of sliding in over it, and no popover has an arrow.
//!
//! GTK has no setting for either: each popover takes them from the program's own code, and
//! GTK's calls into itself cannot be caught from outside. So `GtkPopover`'s class is changed
//! before any popover is made, and the classes made from it, the menus' among them, take
//! the change from it: `constructed` takes a new popover's arrow away, and `notify` takes
//! it away again when the program puts it back, and sets a menu to open its submenus
//! beside it when it gets its menu. A class `notify` also makes GLib announce changes no
//! program is listening for, which it otherwise leaves out.
//!
//! It also gives a row of buttons that chooses one of a few a pill that slides to the
//! chosen one; see `segments`. And a button a popover was opened from looks chosen while
//! the popover shows; see `opened`.
//!
//! Nothing is linked: GTK's functions are looked up in the program, and a program without
//! GTK 4.14 or later is left as it is.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::sync::OnceLock;

#[allow(dead_code)]
#[path = "../../src/menu_size.rs"]
mod menu_size;
mod opened;
#[allow(dead_code)]
#[path = "../../src/radius.rs"]
mod radius;
mod segments;

type GType = usize;
type Notify = unsafe extern "C" fn(*mut c_void, *mut GParamSpec);
type Constructed = unsafe extern "C" fn(*mut c_void);

/// `GTK_POPOVER_MENU_NESTED`: submenus open as menus of their own, beside the one they are in.
const NESTED: c_uint = 1;

/// The start of GLib's `GParamSpec`, as far as its name.
#[allow(dead_code)]
#[repr(C)]
struct GParamSpec {
    g_type_instance: *mut c_void,
    name: *const c_char,
}

/// The start of GLib's `GObjectClass`, as far as `constructed`.
#[allow(dead_code)]
#[repr(C)]
struct GObjectClass {
    g_type: GType,
    construct_properties: *mut c_void,
    constructor: *mut c_void,
    set_property: *mut c_void,
    get_property: *mut c_void,
    dispose: *mut c_void,
    finalize: *mut c_void,
    dispatch_properties_changed: *mut c_void,
    notify: Option<Notify>,
    constructed: Option<Constructed>,
}

struct Gtk {
    menu_type: GType,
    is_a: unsafe extern "C" fn(*mut c_void, GType) -> c_int,
    get_flags: unsafe extern "C" fn(*mut c_void) -> c_uint,
    set_flags: unsafe extern "C" fn(*mut c_void, c_uint),
    set_has_arrow: unsafe extern "C" fn(*mut c_void, c_int),
    get_has_arrow: unsafe extern "C" fn(*mut c_void) -> c_int,
    get_parent: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    type_from_name: unsafe extern "C" fn(*const c_char) -> GType,
    compute_bounds: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut Bounds) -> c_int,
    set_pointing_to: unsafe extern "C" fn(*mut c_void, *const Rect),
    /// The class's own `notify` and `constructed`, if it had them, still called.
    notify: Option<Notify>,
    constructed: Option<Constructed>,
}

/// GDK's `GdkRectangle`.
#[repr(C)]
struct Rect {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

/// Graphene's `graphene_rect_t`.
#[repr(C)]
#[derive(Default)]
struct Bounds {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

/// The compositor's: a submenu's first row level with the row it opens from, and its edge
/// `SUBMENU_OVERLAP` over the menu's, on either side.
const MENU_PADDING: c_int = radius::MENU_GAP;
const SUBMENU_OVERLAP: c_int = menu_size::SUBMENU_OVERLAP;

/// GTK puts a submenu's edge at its row's and its top at the row's top; the row is
/// `MENU_PADDING` in from its menu's edge, so the rectangle it points to, the row's as GTK
/// takes it when none is given, is made larger. Only a submenu's: one a menu's own row opens,
/// a `GtkModelButton`, a type GTK keeps for those rows and makes before any is shown.
unsafe fn place_submenu(gtk: &Gtk, popover: *mut c_void) {
    let row = (gtk.get_parent)(popover);
    let row_type = (gtk.type_from_name)(c"GtkModelButton".as_ptr());
    if row.is_null() || row_type == 0 || (gtk.is_a)(row, row_type) == 0 {
        return;
    }
    let mut bounds = Bounds::default();
    if (gtk.compute_bounds)(row, row, &mut bounds) == 0 {
        return;
    }
    let side = MENU_PADDING - SUBMENU_OVERLAP;
    let rect = Rect {
        x: bounds.x.round() as c_int - side,
        y: bounds.y.round() as c_int - MENU_PADDING,
        width: bounds.width.round() as c_int + side * 2,
        height: bounds.height.round() as c_int + MENU_PADDING * 2,
    };
    (gtk.set_pointing_to)(popover, &rect);
}

static GTK: OnceLock<Gtk> = OnceLock::new();

extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// `RTLD_DEFAULT`: every object the program has loaded.
const EVERYWHERE: *mut c_void = std::ptr::null_mut();

unsafe fn find(name: &CStr) -> Option<*mut c_void> {
    let symbol = dlsym(EVERYWHERE, name.as_ptr());
    (!symbol.is_null()).then_some(symbol)
}

unsafe extern "C" fn constructed(popover: *mut c_void) {
    let Some(gtk) = GTK.get() else {
        return;
    };
    if let Some(constructed) = gtk.constructed {
        constructed(popover);
    }
    (gtk.set_has_arrow)(popover, 0);
    opened::watch(popover);
}

unsafe extern "C" fn notify(popover: *mut c_void, pspec: *mut GParamSpec) {
    let Some(gtk) = GTK.get() else {
        return;
    };
    let name = CStr::from_ptr((*pspec).name).to_bytes();
    if name == b"has-arrow" && (gtk.get_has_arrow)(popover) != 0 {
        (gtk.set_has_arrow)(popover, 0);
    }
    // A menu is given its model after its flags, and the flags can be set again later.
    if (name == b"menu-model" || name == b"flags") && (gtk.is_a)(popover, gtk.menu_type) != 0 {
        let flags = (gtk.get_flags)(popover);
        if flags & NESTED == 0 {
            (gtk.set_flags)(popover, flags | NESTED);
        }
    }
    if name == b"visible" && (gtk.is_a)(popover, gtk.menu_type) != 0 {
        place_submenu(gtk, popover);
    }
    if let Some(notify) = gtk.notify {
        notify(popover, pspec);
    }
}

// The types are Gtk's fields.
#[allow(clippy::missing_transmute_annotations)]
unsafe extern "C" fn init() {
    // Before any class is made, the popovers' below among them.
    segments::init();
    let (
        Some(popover_type),
        Some(menu_type),
        Some(class_ref),
        Some(is_a),
        Some(get_flags),
        Some(set_flags),
        Some(get_has_arrow),
        Some(set_has_arrow),
        Some(get_parent),
        Some(type_from_name),
        Some(compute_bounds),
        Some(set_pointing_to),
    ) = (
        find(c"gtk_popover_get_type"),
        find(c"gtk_popover_menu_get_type"),
        find(c"g_type_class_ref"),
        find(c"g_type_check_instance_is_a"),
        find(c"gtk_popover_menu_get_flags"),
        find(c"gtk_popover_menu_set_flags"),
        find(c"gtk_popover_get_has_arrow"),
        find(c"gtk_popover_set_has_arrow"),
        find(c"gtk_widget_get_parent"),
        find(c"g_type_from_name"),
        find(c"gtk_widget_compute_bounds"),
        find(c"gtk_popover_set_pointing_to"),
    )
    else {
        return;
    };
    let popover_type: unsafe extern "C" fn() -> GType = std::mem::transmute(popover_type);
    let menu_type: unsafe extern "C" fn() -> GType = std::mem::transmute(menu_type);
    let class_ref: unsafe extern "C" fn(GType) -> *mut GObjectClass = std::mem::transmute(class_ref);
    // Only GtkPopover's class is made here: the menus' is made later, from it as it is then.
    // Kept for as long as the program runs, so the change stays.
    let class = class_ref(popover_type());
    let _ = GTK.set(Gtk {
        menu_type: menu_type(),
        is_a: std::mem::transmute(is_a),
        get_flags: std::mem::transmute(get_flags),
        set_flags: std::mem::transmute(set_flags),
        get_has_arrow: std::mem::transmute(get_has_arrow),
        set_has_arrow: std::mem::transmute(set_has_arrow),
        get_parent: std::mem::transmute(get_parent),
        type_from_name: std::mem::transmute(type_from_name),
        compute_bounds: std::mem::transmute(compute_bounds),
        set_pointing_to: std::mem::transmute(set_pointing_to),
        notify: (*class).notify,
        constructed: (*class).constructed,
    });
    (*class).notify = Some(notify);
    (*class).constructed = Some(constructed);
}

/// Runs when the library is loaded, after the libraries the program was linked with.
#[used]
#[link_section = ".init_array"]
static INIT: unsafe extern "C" fn() = init;
