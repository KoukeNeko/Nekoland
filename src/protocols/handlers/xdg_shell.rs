use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use smithay::{
    delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, PopupKeyboardGrab, PopupKind, PopupManager,
        PopupPointerGrab, PopupUngrabStrategy, Space, Window,
    },
    input::{
        dnd::DnDGrab,
        pointer::{Focus, GrabStartData as PointerGrabStartData},
        Seat,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            protocol::{wl_data_source::WlDataSource, wl_output, wl_seat, wl_surface::WlSurface},
            Resource,
        },
    },
    utils::{Rectangle, Serial, SERIAL_COUNTER},
    wayland::{
        input_method::InputMethodKeyboardGrab,
        compositor::{add_destruction_hook, with_states},

        shell::xdg::{
            PopupSurface, PositionerState, ShellClient, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
    },
};

/// How long a client may leave a ping unanswered before it counts as not responding, as
/// GNOME and the Mac wait about as long before saying so.
const PING_PATIENCE: Duration = Duration::from_secs(3);

/// When a client was sent the ping it has not answered yet.
#[derive(Default)]
struct PingSent(Mutex<Option<Instant>>);

fn ping_sent(client: &ShellClient) -> Option<Instant> {
    client
        .with_data(|data| {
            data.insert_if_missing_threadsafe(PingSent::default);
            *data
                .get::<PingSent>()
                .expect("inserted above")
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
        .ok()
        .flatten()
}

fn set_ping_sent(client: &ShellClient, sent: Option<Instant>) {
    let _ = client.with_data(|data| {
        data.insert_if_missing_threadsafe(PingSent::default);
        *data
            .get::<PingSent>()
            .expect("inserted above")
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = sent;
    });
}

/// Whether a client has answered its pings in time; one is sent when none is waiting.
pub fn answers_pings(client: &ShellClient) -> bool {
    let sent = ping_sent(client);
    if sent.is_none() && client.send_ping(SERIAL_COUNTER.next_serial()).is_ok() {
        set_ping_sent(client, Some(Instant::now()));
    }
    sent.is_none_or(|sent| sent.elapsed() < PING_PATIENCE)
}

use crate::{
    focus::KeyFocus,
    grabs::{MoveSurfaceGrab, ResizeSurfaceGrab},
    Nekoland,
};

impl XdgShellHandler for Nekoland {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn client_pong(&mut self, client: ShellClient) {
        set_ping_sent(&client, None);
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Off to the side of a panel for now; it is centered once its size is known.
        let origin = self.usable_area().map(|area| area.loc).unwrap_or_default();
        // A program that ends without closing its windows has their surfaces destroyed
        // before them, and what a surface showed is let go of with it: the picture the
        // window leaves as it closes is taken then, by a hook set before the renderer's own.
        add_destruction_hook(surface.wl_surface(), |state: &mut Nekoland, surface| {
            if let Some(window) = state.window_for_surface(surface) {
                state.motion_close(&window);
            }
        });
        self.space
            .map_element(Window::new_wayland_window(surface), origin, false);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.window_closed(surface.wl_surface());
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        match self.window_for_surface(surface.wl_surface()) {
            Some(window) => self.maximize(&window),
            // The protocol wants an answer either way.
            None => {
                surface.send_configure();
            }
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if dragging_data(&self.seat) {
            surface.send_configure();
            return;
        }
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.restore_on_request(&window);
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<wl_output::WlOutput>) {
        match self.window_for_surface(surface.wl_surface()) {
            Some(window) => self.fullscreen(&window),
            None => {
                surface.send_configure();
            }
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if dragging_data(&self.seat) {
            surface.send_configure();
            return;
        }
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.restore_on_request(&window);
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_surface(surface.wl_surface()) {
            self.minimize(&window);
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        crate::motion::popup_created(surface.wl_surface());
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    // The popup grab gives the keyboard back only at the next key; until then it would be on
    // a surface that is gone, and no window would have it.
    fn popup_destroyed(&mut self, surface: PopupSurface) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        if keyboard.current_focus() != Some(KeyFocus::Wayland(surface.wl_surface().clone())) {
            return;
        }
        if let Some(parent) = surface.get_parent_surface() {
            let focus = Some(KeyFocus::Wayland(parent));
            keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let Some(pointer) = seat.get_pointer() else {
                return;
            };

            // A window minimized or on another desktop while its title bar was held is not
            // in the space, and is left where it is.
            let Some(window) = self
                .space
                .elements()
                .find(|w| {
                    w.toplevel()
                        .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
                })
                .cloned()
            else {
                return;
            };
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };

            let grab = MoveSurfaceGrab::new(start_data, window, initial_window_location);
            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let Some(seat) = Seat::from_resource(&seat) else {
            return;
        };

        let wl_surface = surface.wl_surface();

        if let Some(start_data) = check_grab(&seat, wl_surface, serial) {
            let Some(pointer) = seat.get_pointer() else {
                return;
            };

            // A window minimized or on another desktop while its title bar was held is not
            // in the space, and is left where it is.
            let Some(window) = self
                .space
                .elements()
                .find(|w| {
                    w.toplevel()
                        .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
                })
                .cloned()
            else {
                return;
            };
            let Some(initial_window_location) = self.space.element_location(&window) else {
                return;
            };
            let initial_window_size = window.geometry().size;

            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Resizing);
            });

            surface.send_pending_configure();

            let grab = ResizeSurfaceGrab::start(
                start_data,
                window,
                edges.into(),
                Rectangle::new(initial_window_location, initial_window_size),
            );

            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let Some(seat) = Seat::<Self>::from_resource(&seat) else {
            return;
        };
        let popup = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&popup) else {
            return;
        };
        let mut grab = match self.popups.grab_popup(KeyFocus::from(root), popup, &seat, serial) {
            Ok(grab) => grab,
            Err(err) => {
                tracing::warn!("popup grab: {err:?}");
                return;
            }
        };

        // A grab is only taken over from the click that opened the menu, from the menu's
        // parent, or from the input method, which holds the keyboard for as long as it has a
        // text field and would close every menu; any other grab already running wins and the
        // menu closes.
        if let Some(keyboard) = seat.get_keyboard() {
            let input_method = keyboard.with_grab(|_, grab| grab.is::<InputMethodKeyboardGrab>()).unwrap_or(false);
            if keyboard.is_grabbed()
                && !input_method
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }
}

// Xdg Shell
delegate_xdg_shell!(Nekoland);

/// Whether a drag of data holds the pointer. GTK may still ask to move a window, and to take it
/// out of a half or the whole display first, with the press that started the drag, from a window
/// handle under what was dragged; doing so would drop what is being dragged.
fn dragging_data(seat: &Seat<Nekoland>) -> bool {
    seat.get_pointer()
        .and_then(|pointer| {
            pointer.with_grab(|_, grab| {
                grab.is::<DnDGrab<Nekoland, WlDataSource, WlSurface>>()
                    || grab.is::<DnDGrab<Nekoland, WlSurface, WlSurface>>()
            })
        })
        .unwrap_or(false)
}

fn check_grab(
    seat: &Seat<Nekoland>,
    surface: &WlSurface,
    serial: Serial,
) -> Option<PointerGrabStartData<Nekoland>> {
    let pointer = seat.get_pointer()?;

    // Check that this surface has a click grab.
    if !pointer.has_grab(serial) {
        return None;
    }
    if dragging_data(seat) {
        return None;
    }

    let start_data = pointer.grab_start_data()?;

    let (focus, _) = start_data.focus.as_ref()?;
    // If the focus was for a different surface, ignore the request.
    if !focus.id().same_client_as(&surface.id()) {
        return None;
    }

    Some(start_data)
}

/// Should be called on `WlSurface::commit`
pub fn handle_commit(popups: &mut PopupManager, space: &Space<Window>, surface: &WlSurface) {
    // Handle toplevel commits.
    if let Some(window) = space
        .elements()
        .find(|w| {
            w.toplevel()
                .is_some_and(|toplevel| toplevel.wl_surface() == surface)
        })
        .cloned()
    {
        let initial_configure_sent = with_states(surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .map(|data| {
                    data.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .initial_configure_sent
                })
                .unwrap_or(true)
        });

        if !initial_configure_sent {
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_configure();
            }
        }
    }

    // Handle popup commits.
    popups.commit(surface);
    if let Some(popup) = popups.find_popup(surface) {
        match popup {
            PopupKind::Xdg(ref xdg) => {
                if !xdg.is_initial_configure_sent() {
                    // NOTE: This should never fail as the initial configure is always
                    // allowed.
                    xdg.send_configure().expect("initial configure failed");
                }
            }
            PopupKind::InputMethod(ref _input_method) => {}
        }
    }
}

impl Nekoland {
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self.space.elements().find(|w| {
            w.toplevel()
                .is_some_and(|toplevel| toplevel.wl_surface() == &root)
        }) else {
            return;
        };

        // With no display connected there is nothing to keep it on: it stays where it asked.
        let Some(window_geo) = self.space.element_geometry(window) else {
            return;
        };
        // The popup stays on the output its window is on.
        let Some(output) = self
            .space
            .outputs_for_element(window)
            .into_iter()
            .next()
            .or_else(|| self.space.outputs().next().cloned())
        else {
            return;
        };
        // A menu stays off the menu bar and the Dock, which are drawn over it; a window that
        // fills the display has neither over it.
        let Some(mut target) = (if self.is_fullscreen(window) {
            self.space.output_geometry(&output)
        } else {
            self.usable_area_on(&output)
        }) else {
            return;
        };

        // The target geometry for the positioner should be relative to its parent's geometry, so
        // we will compute that here.
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;

        popup.with_pending_state(|state| {
            let mut geometry = state.positioner.get_unconstrained_geometry(target);
            // A menu with room neither under nor over what it came from, which its program
            // would have cut short, is moved to show whole instead, as macOS moves its own.
            let wanted = state.positioner.rect_size.h;
            if geometry.size.h < wanted && wanted <= target.size.h {
                geometry.size.h = wanted;
                geometry.loc.y = geometry.loc.y.clamp(target.loc.y, target.loc.y + target.size.h - wanted);
            }
            state.geometry = geometry;
        });
    }
}
