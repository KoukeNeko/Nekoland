//! The smaller protocols clients expect from a desktop, each with little to decide.

use smithay::{
    delegate_alpha_modifier, delegate_data_control, delegate_fractional_scale, delegate_input_method_manager,
    delegate_primary_selection, delegate_single_pixel_buffer, delegate_text_input_manager,
    delegate_keyboard_shortcuts_inhibit, delegate_viewporter, delegate_virtual_keyboard_manager,
    delegate_pointer_constraints, delegate_pointer_gestures, delegate_relative_pointer,
    delegate_xdg_activation,
    delegate_xdg_decoration,
    desktop::{PopupKind, PopupManager},
    input::{pointer::PointerHandle, Seat},
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
        wayland_server::{backend::ClientId, protocol::wl_surface::WlSurface, DisplayHandle, Resource},
    },
    utils::{Logical, Point, Rectangle},
    wayland::{
        alpha_modifier::AlphaModifierState,
        compositor::with_states,
        fractional_scale::{with_fractional_scale, FractionalScaleHandler, FractionalScaleManagerState},
        idle_inhibit::IdleInhibitManagerState,
        keyboard_shortcuts_inhibit::{
            KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
        },
        pointer_constraints::{with_pointer_constraint, PointerConstraintsHandler, PointerConstraintsState},
        pointer_gestures::PointerGesturesState,
        relative_pointer::RelativePointerManagerState,
        seat::WaylandFocus,
        security_context::SecurityContextState,
        session_lock::SessionLockManagerState,
        input_method::{InputMethodHandler, InputMethodManagerState, PopupSurface as ImePopupSurface},
        selection::{
            primary_selection::{PrimarySelectionHandler, PrimarySelectionState},
            wlr_data_control::{DataControlHandler, DataControlState},
        },
        shell::xdg::{
            decoration::{XdgDecorationHandler, XdgDecorationState},
            ToplevelSurface,
        },
        single_pixel_buffer::SinglePixelBufferState,
        text_input::TextInputManagerState,
        viewporter::ViewporterState,
        virtual_keyboard::VirtualKeyboardManagerState,
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
    },
};

use crate::{config, state::unsandboxed, Nekoland};

/// How long after it was made a client may still use a token to bring a window forward.
pub(crate) const ACTIVATION_TOKEN_LIFETIME_SECS: u64 = 10;

/// The state of these protocols; most of it only has to stay alive.
pub struct Protocols {
    pub primary_selection: PrimarySelectionState,
    pub data_control: DataControlState,
    pub xdg_activation: XdgActivationState,
    _xdg_decoration: XdgDecorationState,
    _fractional_scale: FractionalScaleManagerState,
    _viewporter: ViewporterState,
    // What fades a whole surface, an input method's candidates with the glass behind them.
    _alpha_modifier: AlphaModifierState,
    _single_pixel_buffer: SinglePixelBufferState,
    _security_context: SecurityContextState,
    pub session_lock: SessionLockManagerState,
    _idle_inhibit: IdleInhibitManagerState,
    shortcuts_inhibit: KeyboardShortcutsInhibitState,
    _pointer_constraints: PointerConstraintsState,
    _relative_pointer: RelativePointerManagerState,
    // The touchpad's pinches and the swipes Nekoland does not take, for windows to zoom with.
    _pointer_gestures: PointerGesturesState,
}

impl Protocols {
    pub fn new(dh: &DisplayHandle) -> Self {
        // Input methods: the globals are all there is to keep. A sandboxed client cannot be
        // one, nor type into or read the clipboard of other programs.
        TextInputManagerState::new::<Nekoland>(dh);
        InputMethodManagerState::new::<Nekoland, _>(dh, unsandboxed);
        VirtualKeyboardManagerState::new::<Nekoland, _>(dh, unsandboxed);

        let primary_selection = PrimarySelectionState::new::<Nekoland>(dh);
        Self {
            data_control: DataControlState::new::<Nekoland, _>(dh, Some(&primary_selection), unsandboxed),
            primary_selection,
            xdg_activation: XdgActivationState::new::<Nekoland>(dh),
            _xdg_decoration: XdgDecorationState::new::<Nekoland>(dh),
            _fractional_scale: FractionalScaleManagerState::new::<Nekoland>(dh),
            _viewporter: ViewporterState::new::<Nekoland>(dh),
            _alpha_modifier: AlphaModifierState::new::<Nekoland>(dh),
            _single_pixel_buffer: SinglePixelBufferState::new::<Nekoland>(dh),
            // A sandbox inside a sandbox would shed the outer one's limits.
            _security_context: SecurityContextState::new::<Nekoland, _>(dh, unsandboxed),
            session_lock: SessionLockManagerState::new::<Nekoland, _>(dh, unsandboxed),
            _idle_inhibit: IdleInhibitManagerState::new::<Nekoland>(dh),
            shortcuts_inhibit: KeyboardShortcutsInhibitState::new::<Nekoland>(dh),
            _pointer_constraints: PointerConstraintsState::new::<Nekoland>(dh),
            _relative_pointer: RelativePointerManagerState::new::<Nekoland>(dh),
            _pointer_gestures: PointerGesturesState::new::<Nekoland>(dh),
        }
    }
}

impl PrimarySelectionHandler for Nekoland {
    fn primary_selection_state(&mut self) -> &mut PrimarySelectionState {
        &mut self.protocols.primary_selection
    }
}
delegate_primary_selection!(Nekoland);

impl DataControlHandler for Nekoland {
    fn data_control_state(&mut self) -> &mut DataControlState {
        &mut self.protocols.data_control
    }
}
delegate_data_control!(Nekoland);

// Windows draw their own title bars, as on GNOME.
// shortcut: a client that cannot is left without one; drawing borders for it needs server-side decorations.
impl XdgDecorationHandler for Nekoland {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| state.decoration_mode = Some(DecorationMode::ClientSide));
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        self.unset_mode(toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| state.decoration_mode = Some(DecorationMode::ClientSide));
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
}
delegate_xdg_decoration!(Nekoland);

impl XdgActivationHandler for Nekoland {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.xdg_activation
    }

    // A program in the background may not take the keyboard from the one being typed into:
    // only the program with it hands a token on, made from input it had since it got it. One
    // without it comes forward only when the user just had Nekoland ask a program to show
    // something, and then once.
    fn token_created(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData) -> bool {
        self.forget_old_tokens();
        let Some(client) = data.surface.as_ref().and_then(smithay::reexports::wayland_server::Resource::client) else {
            return false;
        };
        if !self.client_has_keyboard(&client.id()) {
            return config::take_started(ACTIVATION_TOKEN_LIFETIME_SECS);
        }
        let keyboard = self.seat.get_keyboard();
        let (Some((serial, seat)), Some(keyboard)) = (data.serial, keyboard) else {
            return false;
        };
        Seat::<Self>::from_resource(&seat).is_some_and(|seat| seat == self.seat)
            && keyboard.last_enter().is_some_and(|entered| serial.is_no_older_than(&entered))
    }

    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // A token brings one window forward once.
        self.protocols.xdg_activation.remove_token(&token);
        self.forget_old_tokens();
        if data.timestamp.elapsed().as_secs() >= ACTIVATION_TOKEN_LIFETIME_SECS {
            return;
        }
        if let Some(window) = self.window_for_surface(&surface) {
            self.focus_window(&window);
        }
    }
}
delegate_xdg_activation!(Nekoland);

impl Nekoland {
    /// Lets go of the tokens no longer young enough to be used, as those never used stay.
    fn forget_old_tokens(&mut self) {
        self.protocols
            .xdg_activation
            .retain_tokens(|_, data| data.timestamp.elapsed().as_secs() < ACTIVATION_TOKEN_LIFETIME_SECS);
    }

    /// Whether the window with the keyboard is `client`'s, which may then bring its others forward.
    pub fn client_has_keyboard(&self, client: &ClientId) -> bool {
        self.seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
            .and_then(|focus| focus.wl_surface().and_then(|surface| surface.client()))
            .is_some_and(|focused| focused.id() == *client)
    }
}

impl FractionalScaleHandler for Nekoland {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.display_scale();
        with_states(&surface, |states| {
            with_fractional_scale(states, |fractional| fractional.set_preferred_scale(scale));
        });
    }
}

impl Nekoland {
    /// Puts an input method's popup under the caret or, where the screen ends, above it, inside
    /// the screen's width, as wlroots does; and tells the input method where the caret is from
    /// the popup, so it knows which side the text is on. `told` makes it tell even when the popup
    /// stays where it was.
    pub fn place_input_popup(&self, popup: &ImePopupSurface, told: bool) {
        let Some(parent) = popup.get_parent() else { return };
        let Some(window) = self.window_for_surface(&parent.surface) else {
            return;
        };
        let Some(window_loc) = self.space.element_location(&window) else {
            return;
        };
        let Some(output) = (self.space.outputs_for_element(&window).into_iter().next())
            .or_else(|| self.space.outputs().next().cloned())
        else {
            return;
        };
        let Some(screen) = self.space.output_geometry(&output) else {
            return;
        };
        // The caret is in the window's surface, which starts before its geometry by its shadow.
        let surface_loc = window_loc - window.geometry().loc;
        let caret = popup.text_input_rectangle();
        let size = smithay::desktop::utils::bbox_from_surface_tree(popup.wl_surface(), (0, 0)).size;

        let caret_top = surface_loc.y + caret.loc.y;
        let caret_bottom = caret_top + caret.size.h;
        let fits_below = caret_bottom + size.h <= screen.loc.y + screen.size.h;
        let fits_above = caret_top - size.h >= screen.loc.y;
        let top = if fits_below || !fits_above {
            caret_bottom
        } else {
            caret_top - size.h
        };
        let screen_right = screen.loc.x + screen.size.w;
        let left = (surface_loc.x + caret.loc.x)
            .min(screen_right - size.w)
            .max(screen.loc.x);

        let location = Point::from((left, top)) - surface_loc;
        if !told && location == popup.location() {
            return;
        }
        popup.set_location(location);
        let from_popup = caret.loc - location;
        popup
            .surface_role
            .text_input_rectangle(from_popup.x, from_popup.y, caret.size.w, caret.size.h);
    }

    pub fn display_scale(&self) -> f64 {
        (self.space.outputs().next()).map_or(1.0, |output| output.current_scale().fractional_scale())
    }

    /// Tells the windows and panels there are the display's scale, after it changed: one
    /// that was open would go on drawing for the old one, and be shown stretched.
    pub fn tell_surfaces_the_scale(&self) {
        let scale = self.display_scale();
        let tell = |_: &WlSurface, states: &smithay::wayland::compositor::SurfaceData| {
            with_fractional_scale(states, |fractional| fractional.set_preferred_scale(scale));
        };
        for window in self.all_windows() {
            window.with_surfaces(tell);
        }
        for output in self.space.outputs() {
            for layer in smithay::desktop::layer_map_for_output(output).layers() {
                layer.with_surfaces(tell);
            }
        }
        self.scale_x11();
    }
}
delegate_fractional_scale!(Nekoland);
delegate_pointer_gestures!(Nekoland);
delegate_alpha_modifier!(Nekoland);

impl InputMethodHandler for Nekoland {
    fn new_popup(&mut self, surface: ImePopupSurface) {
        self.place_input_popup(&surface, true);
        if let Err(err) = self.popups.track_popup(PopupKind::from(surface)) {
            tracing::warn!("input method popup: {err}");
        }
    }

    // smithay has just moved the popup to the caret and sent the input method the caret as is.
    fn popup_repositioned(&mut self, surface: ImePopupSurface) {
        self.place_input_popup(&surface, true);
    }

    fn dismiss_popup(&mut self, surface: ImePopupSurface) {
        if let Some(parent) = surface.get_parent().map(|parent| parent.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.window_for_surface(parent)
            .map(|window| window.geometry())
            .unwrap_or_default()
    }
}
delegate_input_method_manager!(Nekoland);
delegate_text_input_manager!(Nekoland);
delegate_virtual_keyboard_manager!(Nekoland);

// A window that asks for every key gets them, Nekoland's shortcuts too, while it has the
// keyboard: a virtual machine, a remote desktop, or Settings taking a shortcut's new keys.
impl KeyboardShortcutsInhibitHandler for Nekoland {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.protocols.shortcuts_inhibit
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        inhibitor.activate();
    }
}
delegate_keyboard_shortcuts_inhibit!(Nekoland);

// Games lock the pointer in place to look around with the mouse, or keep it in their window;
// Xwayland does both for X11 games that grab and warp the pointer.
impl PointerConstraintsHandler for Nekoland {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            let under = self.surface_under(pointer.current_location());
            self.hold_pointer(pointer, under.as_ref());
        }
    }

    // Where a game says the pointer is, which is where it shows again once it is let go.
    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        let active = with_pointer_constraint(surface, pointer, |constraint| {
            constraint.is_some_and(|constraint| constraint.is_active())
        });
        if let Some((_, origin)) = self
            .surface_under(pointer.current_location())
            .filter(|(under, _)| active && under == surface)
        {
            pointer.set_location(origin + location);
        }
    }
}
delegate_pointer_constraints!(Nekoland);
delegate_relative_pointer!(Nekoland);

delegate_viewporter!(Nekoland);
delegate_single_pixel_buffer!(Nekoland);
