//! Chromium's menus, Electron's among them, on Nekoland's glass. Chromium takes a menu's
//! colour from GTK 3 by drawing the `menu` node over a `window.background` node of its own,
//! which is opaque, so its menus never let through the glass Nekoland lays under every
//! popup. GTK's own menus stand on their popup window's sheet instead, which Chromium
//! leaves out. So the `gtk_render_background` Chromium gets clears what is under a `menu`
//! node before drawing it: the colour is then the look's `menu` alone, see-through as
//! GTK 4's menus are.
//!
//! Chromium finds GTK's functions with `dlsym` on the library it opened, which looks past
//! this library, so `dlsym` itself is stood in front of. Only GTK's own calls stay GTK's:
//! they never come through it.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// `RTLD_NEXT` and `RTLD_DEFAULT`.
const NEXT: *mut c_void = -1isize as *mut c_void;
const EVERYWHERE: *mut c_void = std::ptr::null_mut();
/// `CAIRO_OPERATOR_CLEAR`.
const CLEAR: c_int = 0;

type Dlsym = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type Render = unsafe extern "C" fn(*mut c_void, *mut c_void, f64, f64, f64, f64);

extern "C" {
    fn dlvsym(handle: *mut c_void, symbol: *const c_char, version: *const c_char) -> *mut c_void;
}

/// The C library's `dlsym`, and GTK's `gtk_render_background` once Chromium has asked for it.
static REAL_DLSYM: AtomicUsize = AtomicUsize::new(0);
static REAL_RENDER: AtomicUsize = AtomicUsize::new(0);

/// `dlsym`: a jump to the C library's, which finds a symbol after its caller's library
/// (`RTLD_NEXT`) from where it was called, so the caller has to stay the one that called;
/// or, for `gtk_render_background`, `lookup`.
///
/// # Safety
/// As the C library's.
#[unsafe(naked)]
#[no_mangle]
pub unsafe extern "C" fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void {
    std::arch::naked_asm!(
        "push rdi",
        "push rsi",
        "sub rsp, 8", // the stack aligned for the call
        "call {route}",
        "add rsp, 8",
        "pop rsi",
        "pop rdi",
        "jmp rax",
        route = sym route,
    )
}

/// Where `dlsym(handle, symbol)` goes.
unsafe extern "C" fn route(handle: *mut c_void, symbol: *const c_char) -> usize {
    if handle != NEXT && !symbol.is_null() && CStr::from_ptr(symbol) == c"gtk_render_background" {
        return lookup as *const () as usize;
    }
    real_dlsym()
}

/// The C library's `dlsym`, found once; glibc 2.34 gave it a version of its own.
unsafe fn real_dlsym() -> usize {
    let mut real = REAL_DLSYM.load(Ordering::Acquire);
    if real == 0 {
        real = [c"GLIBC_2.34", c"GLIBC_2.2.5"]
            .iter()
            .map(|version| dlvsym(NEXT, c"dlsym".as_ptr(), version.as_ptr()) as usize)
            .find(|&found| found != 0)
            .unwrap_or_default();
        REAL_DLSYM.store(real, Ordering::Release);
    }
    real
}

unsafe fn find(name: &CStr) -> *mut c_void {
    std::mem::transmute::<usize, Dlsym>(real_dlsym())(EVERYWHERE, name.as_ptr())
}

/// `gtk_render_background` as `dlsym` would find it, with `render_background` in its place.
unsafe extern "C" fn lookup(handle: *mut c_void, symbol: *const c_char) -> *mut c_void {
    let found = std::mem::transmute::<usize, Dlsym>(real_dlsym())(handle, symbol);
    if found.is_null() {
        return found;
    }
    REAL_RENDER.store(found as usize, Ordering::Release);
    render_background as *mut c_void
}

/// GTK 3's and cairo's functions it needs; none where GTK 3 is not what was opened.
struct Gtk {
    get_parent: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    get_path: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    object_name: unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char,
    save: unsafe extern "C" fn(*mut c_void),
    set_operator: unsafe extern "C" fn(*mut c_void, c_int),
    paint: unsafe extern "C" fn(*mut c_void),
    restore: unsafe extern "C" fn(*mut c_void),
}

// The types are Gtk's fields.
#[allow(clippy::missing_transmute_annotations)]
unsafe fn gtk() -> Option<&'static Gtk> {
    static GTK: OnceLock<Option<Gtk>> = OnceLock::new();
    GTK.get_or_init(|| {
        let found = [
            c"gtk_style_context_get_parent",
            c"gtk_style_context_get_path",
            c"gtk_widget_path_iter_get_object_name",
            c"cairo_save",
            c"cairo_set_operator",
            c"cairo_paint",
            c"cairo_restore",
        ]
        .map(|name| find(name));
        if found.iter().any(|symbol| symbol.is_null()) {
            return None;
        }
        Some(Gtk {
            get_parent: std::mem::transmute(found[0]),
            get_path: std::mem::transmute(found[1]),
            object_name: std::mem::transmute(found[2]),
            save: std::mem::transmute(found[3]),
            set_operator: std::mem::transmute(found[4]),
            paint: std::mem::transmute(found[5]),
            restore: std::mem::transmute(found[6]),
        })
    })
    .as_ref()
}

/// GTK's, after clearing what is under a `menu` node of Chromium's: a node it made, as it
/// makes them all, with the nodes above it as its parent.
unsafe extern "C" fn render_background(context: *mut c_void, cr: *mut c_void, x: f64, y: f64, width: f64, height: f64) {
    if let Some(gtk) = gtk() {
        // -1: the path's last node, the context's own.
        let name = (gtk.object_name)((gtk.get_path)(context), -1);
        if !(gtk.get_parent)(context).is_null() && !name.is_null() && CStr::from_ptr(name) == c"menu" {
            (gtk.save)(cr);
            (gtk.set_operator)(cr, CLEAR);
            (gtk.paint)(cr);
            (gtk.restore)(cr);
        }
    }
    std::mem::transmute::<usize, Render>(REAL_RENDER.load(Ordering::Acquire))(context, cr, x, y, width, height);
}
