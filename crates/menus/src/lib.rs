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
//! Electron's window buttons and menus are made Nekoland's too; see `electron` and `chromium`.
//!
//! It also gives a row of buttons that chooses one of a few a pill that slides to the
//! chosen one; see `segments`. And a button a popover was opened from looks chosen while
//! the popover shows; see `opened`.
//!
//! Nothing is linked: GTK's functions are looked up in the program, and a program without
//! GTK 4.14 or later is left as it is. A program that opens GTK itself once it runs, as
//! Python's and GJS's do, is changed as GTK comes in, through GLib's `g_module_open`.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

// Measures alone are taken from it: nothing else of the crate is linked in.
use common::{menu_size, radius};
#[cfg(target_arch = "x86_64")]
mod chromium;
#[cfg(target_arch = "x86_64")]
mod electron;
mod opened;
mod segments;

type GType = usize;
type Notify = unsafe extern "C" fn(*mut c_void, *mut GParamSpec);
type Constructed = unsafe extern "C" fn(*mut c_void);

/// `GTK_POPOVER_MENU_NESTED`: submenus open as menus of their own, beside the one they are in.
const NESTED: c_uint = 1;

/// The start of GLib's `GParamSpec`, as far as its name.
#[repr(C)]
struct GParamSpec {
    _g_type_instance: *mut c_void,
    name: *const c_char,
}

/// The start of GLib's `GObjectClass`, as far as `constructed`.
#[repr(C)]
struct GObjectClass {
    _g_type: GType,
    _construct_properties: *mut c_void,
    _constructor: *mut c_void,
    _set_property: *mut c_void,
    _get_property: *mut c_void,
    _dispose: *mut c_void,
    _finalize: *mut c_void,
    _dispatch_properties_changed: *mut c_void,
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
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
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

/// Whether GTK has been found and changed; until then each library the program opens is
/// looked at, as Python's and GJS's programs open GTK only once they run.
/// Not a lock: changing the classes can open libraries, which comes back here.
static CHANGED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn init() {
    // GTK 4's own, which GTK 3 does not have.
    if CHANGED.load(Ordering::Acquire) || find(c"gtk_popover_menu_get_flags").is_none() {
        return;
    }
    if CHANGED.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        change_gtk();
    }
}

/// `RTLD_NEXT`: the next object after this one that has the symbol, the C library's here.
const NEXT: *mut c_void = -1isize as *mut c_void;

/// GLib's own function of a name, the one this library stands in front of: from GModule as
/// it is loaded, which Python loads where only what it loads with it can see.
unsafe fn glib_own(name: &CStr, kept: &OnceLock<usize>) -> usize {
    *kept.get_or_init(|| {
        let gmodule = dlopen(c"libgmodule-2.0.so.0".as_ptr(), LAZY | NO_LOAD);
        if gmodule.is_null() {
            return dlsym(NEXT, name.as_ptr()) as usize;
        }
        let found = dlsym(gmodule, name.as_ptr()) as usize;
        dlclose(gmodule);
        found
    })
}

/// `RTLD_LAZY` and `RTLD_NOLOAD`: a library already loaded, not loaded again.
const LAZY: c_int = 1;
const NO_LOAD: c_int = 4;

/// GLib's `g_module_open`, through which GObject Introspection opens GTK for Python and GJS,
/// and then GTK changed if it has just come in, before the program makes any of its classes.
/// Not `dlopen`: the C library finds a library by the RUNPATH of whatever calls it, which
/// would be this library for every program; GLib still calls it here.
///
/// # Safety
/// As GLib's: `file` is NULL or a string that ends with NUL.
#[no_mangle]
pub unsafe extern "C" fn g_module_open(file: *const c_char, flags: c_int) -> *mut c_void {
    type Open = unsafe extern "C" fn(*const c_char, c_int) -> *mut c_void;
    static REAL: OnceLock<usize> = OnceLock::new();
    let real = glib_own(c"g_module_open", &REAL);
    if real == 0 {
        return std::ptr::null_mut();
    }
    let module = std::mem::transmute::<usize, Open>(real)(file, flags);
    if !module.is_null() {
        init();
    }
    module
}

/// The same for GLib 2.76's `g_module_open_full`, which takes a place for an error.
///
/// # Safety
/// As GLib's: `file` is NULL or a string that ends with NUL, `error` NULL or a place for one.
#[no_mangle]
pub unsafe extern "C" fn g_module_open_full(file: *const c_char, flags: c_int, error: *mut *mut c_void) -> *mut c_void {
    type Open = unsafe extern "C" fn(*const c_char, c_int, *mut *mut c_void) -> *mut c_void;
    static REAL: OnceLock<usize> = OnceLock::new();
    let real = glib_own(c"g_module_open_full", &REAL);
    if real == 0 {
        return std::ptr::null_mut();
    }
    let module = std::mem::transmute::<usize, Open>(real)(file, flags, error);
    if !module.is_null() {
        init();
    }
    module
}

// The types are Gtk's fields.
#[allow(clippy::missing_transmute_annotations)]
unsafe fn change_gtk() {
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
