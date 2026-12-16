# Smithay in Nekoland

Nekoland's compositor is built on this copy of Smithay, which `[patch.crates-io]` in the
workspace's `Cargo.toml` puts in place of the 0.7.0 on crates.io. Only the `nekoland` crate
uses it.

- Source: https://github.com/Smithay/smithay. The copy began as the 0.7.0 crate
  (`.cargo_vcs_info.json` still names that release's commit, `a166cf4`) and was moved in
  Nekoland's commit `6e5a1d6` to upstream's master at commit `0d3d212` (November 2025, drag
  and drop between Wayland and X11).
- License: MIT (`LICENSE`, and `licenses/SMITHAY-MIT.txt` at the top).
- `compile_wlcs.sh` and upstream's 72 tests are upstream's; Nekoland's CI does not run them.

## What Nekoland changed

Each line is one of Nekoland's commits that touched this folder; `git show <commit> --
third_party/smithay` gives the change itself.

| Commit | Files under `src/` | Why |
|---|---|---|
| `ace21a5` | the whole crate | The 0.7.0 crate brought in, with the DRM compositor's damage clips turned with the output (`backend/drm/compositor/mod.rs`). |
| `650d439` | `wayland/session_lock/lock.rs` | A locker that is refused, and windows posing as one, are kept off the lock. |
| `d26fc2a` | seven files, a line each | Warnings of newer compilers: unused error imports and a function cast. |
| `d09f26d` | `input/keyboard/mod.rs` | Key filters, for the display and keyboard settings. |
| `c265526` | `backend/allocator/swapchain.rs` | The `fetch_update` deprecation warning. |
| `6e5a1d6` | 125 files | The move to upstream `0d3d212`, together with Nekoland's own drag and drop with X11 and drawing X11 windows at the display's scale. The two are not apart in this commit: see below. |
| `ab06581` | `xwayland/xwm/dnd.rs`, `xwayland/xwm/mod.rs` | A drag over an X11 window's surface handed to XDND. |
| `82252ee` | `backend/renderer/utils/wayland.rs` | A program's own drag icon sunk or flown back. |
| `7bb3d0a` | `wayland/selection/mod.rs`, `wayland/selection/offer.rs` | Asking before a program reads the clipboard in the background. |
| `b7c0a13` | `wayland/pointer_constraints.rs` | A locked pointer put where X11 games warp it. |
| `ce51f25` | `backend/drm/compositor/mod.rs` | No cursor buffer made for a cursor that cannot be copied into one. |
| `f6d4653` | `backend/renderer/gles/mod.rs` | Nothing drawn that nobody sees. |
| `0acd690` | `backend/renderer/gles/` (three files), `backend/winit/mod.rs` | Less memory held where the GPU cannot be used: shader variants linked when first drawn with, no depth or stencil buffer. |
| `0cd18e5` | `backend/input/mod.rs`, `backend/libinput/mod.rs` | What touchpad gestures need of libinput's events. |
| pending | `wayland/input_method/input_method_handle.rs`, `wayland/input_method/input_method_popup_surface.rs` | Track all live popup roles per input method so separate candidates and blur surfaces follow the same caret and focus changes. |
| pending | `xwayland/xwm/surface.rs` | `X11Surface::set_x11_input_focus` and `clear_x11_input_focus` for background key delivery without moving the Wayland seat focus. |
| pending | `wayland/text_input/mod.rs`, `wayland/text_input/text_input_handle.rs`, `wayland/input_method/input_method_handle.rs` | Send `zwp_text_input_v3.done` on enable and non-preedit commits so Chromium/Electron send updated cursor rectangles, avoid `im.done` on pure cursor moves, buffer IM edits and drop mismatched `im.commit` instead of sending `done(0)`, clear stale popup rectangles across activations, omit the raw app-relative `text_input_rectangle` wire event before `popup_repositioned`, and deliver `enter`/`leave` to all client text-input instances. |
| pending | `input/dnd/grab.rs`, `wayland/selection/data_device/mod.rs` | A drop is taken only when the target chose an action, as in 0.7.0, and only from a source still there; otherwise the target is sent `leave`, not left holding the offer into the next drag (a failed check in Chromium). |
| pending | `input/keyboard/mod.rs`, `wayland/input_method/input_method_handle.rs` | Forward repeat rate and delay changes to the active input method keyboard grab and avoid taking the two keyboard locks in opposite order. |

Some of the changes are marked `// Nekoland:` in the source; the others are not.

## Moving to a newer Smithay

`6e5a1d6` holds upstream's changes between 0.7.0 and `0d3d212` and Nekoland's of that day
in one commit, so Nekoland's whole patch is read against upstream, not from the history:

1. Clone upstream and check out `0d3d212`.
2. `diff -ru <upstream> third_party/smithay` (leaving out this file, `.cargo_vcs_info.json`,
   `Cargo.toml.orig` and what the crate's packaging left out) is everything Nekoland
   changed. Keep it as a patch.
3. Replace this folder with the newer upstream, apply the patch, and settle what does not
   apply: the X11 window manager (`xwayland/xwm`), the selection and the session lock are
   where upstream moves most.
4. Add the commit to the table above and change the commit named at the top, in the
   workspace's `Cargo.toml` and in the README's Origin.

A change that upstream has taken, or that a release fixes, is dropped from the patch then.
