//! The smaller protocols clients expect from a desktop, each with little to decide.

use smithay::{
    delegate_alpha_modifier, delegate_data_control, delegate_fifo, delegate_fractional_scale, delegate_input_method_manager,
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
        fifo::FifoManagerState,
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
    // What SDL looks for before it draws on Wayland instead of XWayland; its barriers are let
    // go with the frame callbacks (Nekoland::finish_frame).
    _fifo: FifoManagerState,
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
            _fifo: FifoManagerState::new::<Nekoland>(dh),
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
delegate_fifo!(Nekoland);

impl InputMethodHandler for Nekoland {
    fn new_popup(&mut self, surface: ImePopupSurface) {
        self.place_input_popup(&surface, true);
        if let Err(err) = self.popups.track_popup(PopupKind::from(surface)) {
            tracing::warn!("input method popup: {err}");
        }
    }

    // smithay has updated the popup's cursor rectangle; place_input_popup computes and sends popup-relative coords.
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
        let focus = pointer.current_focus_with_origin();
        self.hold_pointer(pointer, focus.as_ref().filter(|(focused, _)| focused == surface));
    }

    // Where a game says the pointer is, which is where it shows again once it is let go.
    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        let Some((focused, origin)) = pointer.current_focus_with_origin() else {
            return;
        };
        if &focused != surface {
            return;
        }
        let region = with_pointer_constraint(surface, pointer, |constraint| {
            constraint.filter(|c| c.is_active()).map(|c| c.region().cloned())
        });
        if let Some(region) = region {
            let target = origin + location;
            if self.pointer_target_allowed(surface, origin, target, region.as_ref()) {
                pointer.set_location(target);
            }
        }
    }
}
delegate_pointer_constraints!(Nekoland);
delegate_relative_pointer!(Nekoland);

delegate_viewporter!(Nekoland);
delegate_single_pixel_buffer!(Nekoland);

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        io::{ErrorKind, Read, Write},
        os::unix::net::UnixStream,
        sync::Arc,
    };

    use smithay::{
        delegate_compositor, delegate_input_method_manager, delegate_seat, delegate_text_input_manager,
        input::{keyboard::XkbConfig, pointer::CursorImageStatus, Seat, SeatHandler, SeatState},
        reexports::wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
            Client, Display,
        },
        utils::{Logical, Rectangle, SERIAL_COUNTER},
        wayland::{
            compositor::{CompositorClientState, CompositorHandler, CompositorState},
            input_method::{InputMethodHandler, InputMethodManagerState, PopupSurface as ImePopupSurface},
            text_input::TextInputManagerState,
        },
    };

    struct TestClientData(CompositorClientState);

    impl ClientData for TestClientData {
        fn initialized(&self, _client_id: ClientId) {}
        fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
    }

    struct TestState {
        compositor_state: CompositorState,
        seat_state: SeatState<Self>,
        surfaces: Vec<WlSurface>,
        new_popups: Vec<Rectangle<i32, Logical>>,
        repositioned_popups: Vec<Rectangle<i32, Logical>>,
        dismissed_count: usize,
        last_popup: Option<ImePopupSurface>,
    }

    impl CompositorHandler for TestState {
        fn compositor_state(&mut self) -> &mut CompositorState {
            &mut self.compositor_state
        }

        fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
            &client.get_data::<TestClientData>().unwrap().0
        }

        fn new_surface(&mut self, surface: &WlSurface) {
            self.surfaces.push(surface.clone());
        }

        fn commit(&mut self, _surface: &WlSurface) {}
    }

    impl SeatHandler for TestState {
        type KeyboardFocus = WlSurface;
        type PointerFocus = WlSurface;
        type TouchFocus = WlSurface;

        fn seat_state(&mut self) -> &mut SeatState<Self> {
            &mut self.seat_state
        }

        fn focus_changed(&mut self, _seat: &Seat<Self>, _focused: Option<&WlSurface>) {}
        fn cursor_image(&mut self, _seat: &Seat<Self>, _image: CursorImageStatus) {}
    }

    impl InputMethodHandler for TestState {
        fn new_popup(&mut self, surface: ImePopupSurface) {
            self.new_popups.push(surface.text_input_rectangle());
            self.last_popup = Some(surface);
        }

        fn dismiss_popup(&mut self, _surface: ImePopupSurface) {
            self.dismissed_count += 1;
        }

        fn popup_repositioned(&mut self, surface: ImePopupSurface) {
            self.repositioned_popups.push(surface.text_input_rectangle());
            self.last_popup = Some(surface);
        }

        fn parent_geometry(&self, _parent: &WlSurface) -> Rectangle<i32, Logical> {
            Rectangle::default()
        }
    }

    delegate_compositor!(TestState);
    delegate_seat!(TestState);
    delegate_text_input_manager!(TestState);
    delegate_input_method_manager!(TestState);

    enum WireArg<'a> {
        U32(u32),
        I32(i32),
        Str(&'a str),
    }

    #[derive(Debug, PartialEq, Eq)]
    struct WireEvent {
        object_id: u32,
        opcode: u16,
        payload: Vec<u8>,
    }

    impl WireEvent {
        fn u32_at(&self, offset: usize) -> u32 {
            u32::from_ne_bytes(self.payload[offset..offset + 4].try_into().unwrap())
        }

        fn string_at(&self, offset: usize) -> String {
            let len = self.u32_at(offset) as usize;
            if len == 0 {
                return String::new();
            }
            let bytes = &self.payload[offset + 4..offset + 4 + len - 1];
            String::from_utf8(bytes.to_vec()).unwrap()
        }
    }

    fn encode_message(object_id: u32, opcode: u16, args: &[WireArg<'_>]) -> Vec<u8> {
        let mut msg = Vec::with_capacity(32);
        msg.extend_from_slice(&object_id.to_ne_bytes());
        msg.extend_from_slice(&0u32.to_ne_bytes());
        for arg in args {
            match arg {
                WireArg::U32(value) => msg.extend_from_slice(&value.to_ne_bytes()),
                WireArg::I32(value) => msg.extend_from_slice(&value.to_ne_bytes()),
                WireArg::Str(text) => {
                    let len = u32::try_from(text.len() + 1).unwrap();
                    msg.extend_from_slice(&len.to_ne_bytes());
                    msg.extend_from_slice(text.as_bytes());
                    msg.push(0);
                    while !msg.len().is_multiple_of(4) {
                        msg.push(0);
                    }
                }
            }
        }
        let header_word = ((u32::try_from(msg.len()).unwrap()) << 16) | u32::from(opcode);
        msg[4..8].copy_from_slice(&header_word.to_ne_bytes());
        msg
    }

    struct WireClient {
        stream: UnixStream,
        next_id: u32,
        registry_id: u32,
        globals: HashMap<String, (u32, u32)>,
        rx_buf: Vec<u8>,
        events: Vec<WireEvent>,
    }

    impl WireClient {
        fn connect(display: &Display<TestState>) -> Self {
            let (server_stream, client_stream) = UnixStream::pair().unwrap();
            display
                .handle()
                .insert_client(server_stream, Arc::new(TestClientData(CompositorClientState::default())))
                .unwrap();
            let mut client = Self {
                stream: client_stream,
                next_id: 2,
                registry_id: 0,
                globals: HashMap::new(),
                rx_buf: Vec::new(),
                events: Vec::new(),
            };
            let registry_id = client.alloc_id();
            client.registry_id = registry_id;
            // wl_display.get_registry
            client.send(1, 1, &[WireArg::U32(registry_id)]);
            client
        }

        fn alloc_id(&mut self) -> u32 {
            let id = self.next_id;
            self.next_id += 1;
            id
        }

        fn send(&mut self, object_id: u32, opcode: u16, args: &[WireArg<'_>]) {
            let bytes = encode_message(object_id, opcode, args);
            self.stream.write_all(&bytes).unwrap();
        }

        fn read_available(&mut self) -> Vec<WireEvent> {
            self.stream.set_nonblocking(true).unwrap();
            let mut chunk = [0u8; 4096];
            loop {
                match self.stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(count) => self.rx_buf.extend_from_slice(&chunk[..count]),
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                    Err(err) => panic!("failed reading wire events: {err}"),
                }
            }
            self.stream.set_nonblocking(false).unwrap();

            let mut parsed = Vec::new();
            let mut cursor = 0;
            while self.rx_buf.len().saturating_sub(cursor) >= 8 {
                let object_id = u32::from_ne_bytes(self.rx_buf[cursor..cursor + 4].try_into().unwrap());
                let size_opcode =
                    u32::from_ne_bytes(self.rx_buf[cursor + 4..cursor + 8].try_into().unwrap());
                let size = (size_opcode >> 16) as usize;
                let opcode = (size_opcode & 0xffff) as u16;
                if size < 8 || self.rx_buf.len() - cursor < size {
                    break;
                }
                let payload = self.rx_buf[cursor + 8..cursor + size].to_vec();
                cursor += size;
                if object_id == 1 && opcode == 0 {
                    let event = WireEvent {
                        object_id,
                        opcode,
                        payload,
                    };
                    let target = event.u32_at(0);
                    let code = event.u32_at(4);
                    let msg = event.string_at(8);
                    panic!("wl_display.error on object {target} (code {code}): {msg}");
                }
                parsed.push(WireEvent {
                    object_id,
                    opcode,
                    payload,
                });
            }
            self.rx_buf.drain(..cursor);
            parsed
        }

        fn roundtrip(&mut self, display: &mut Display<TestState>, state: &mut TestState) {
            let sync_id = self.alloc_id();
            // wl_display.sync
            self.send(1, 0, &[WireArg::U32(sync_id)]);
            for _ in 0..100 {
                display.dispatch_clients(state).unwrap();
                display.flush_clients().unwrap();
                let mut seen_sync = false;
                for event in self.read_available() {
                    if event.object_id == sync_id && event.opcode == 0 {
                        seen_sync = true;
                        continue;
                    }
                    if event.object_id == 1 && event.opcode == 1 {
                        continue;
                    }
                    if event.object_id == self.registry_id && event.opcode == 0 {
                        let name = event.u32_at(0);
                        let iface = event.string_at(4);
                        let aligned_len = ((event.u32_at(4) as usize) + 3) & !3;
                        let version = event.u32_at(8 + aligned_len);
                        self.globals.insert(iface, (name, version));
                        continue;
                    }
                    self.events.push(event);
                }
                if seen_sync {
                    return;
                }
            }
            panic!("roundtrip did not complete within 100 iterations");
        }

        fn bind(&mut self, interface: &str, max_version: u32) -> u32 {
            let (name, offered_version) = *self
                .globals
                .get(interface)
                .unwrap_or_else(|| panic!("missing global {interface}"));
            let version = offered_version.min(max_version);
            let new_id = self.alloc_id();
            // wl_registry.bind(name, iface, version, new_id)
            self.send(
                self.registry_id,
                0,
                &[
                    WireArg::U32(name),
                    WireArg::Str(interface),
                    WireArg::U32(version),
                    WireArg::U32(new_id),
                ],
            );
            new_id
        }

        fn take_events(&mut self) -> Vec<WireEvent> {
            std::mem::take(&mut self.events)
        }
    }

    struct Harness {
        display: Display<TestState>,
        state: TestState,
        seat: Seat<TestState>,
    }

    impl Harness {
        fn new() -> Self {
            let display: Display<TestState> = Display::new().unwrap();
            let dh = display.handle();
            let compositor_state = CompositorState::new::<TestState>(&dh);
            let mut seat_state = SeatState::<TestState>::new();
            let mut seat = seat_state.new_wl_seat(&dh, "seat0");
            seat.add_keyboard(XkbConfig::default(), 200, 25).unwrap();
            TextInputManagerState::new::<TestState>(&dh);
            InputMethodManagerState::new::<TestState, _>(&dh, |_| true);
            let state = TestState {
                compositor_state,
                seat_state,
                surfaces: Vec::new(),
                new_popups: Vec::new(),
                repositioned_popups: Vec::new(),
                dismissed_count: 0,
                last_popup: None,
            };
            Self {
                display,
                state,
                seat,
            }
        }

        fn connect(&mut self) -> WireClient {
            let mut client = WireClient::connect(&self.display);
            client.roundtrip(&mut self.display, &mut self.state);
            client
        }

        fn roundtrip(&mut self, client: &mut WireClient) {
            client.roundtrip(&mut self.display, &mut self.state);
        }

        fn sync_both(&mut self, a: &mut WireClient, b: &mut WireClient) {
            self.roundtrip(a);
            self.roundtrip(b);
        }

        fn setup_app_and_ime(&mut self) -> (WireClient, u32, WireClient, u32, u32, WlSurface) {
            let mut app = self.connect();
            let compositor = app.bind("wl_compositor", 4);
            let app_seat = app.bind("wl_seat", 5);
            let ti_mgr = app.bind("zwp_text_input_manager_v3", 1);
            let surface_id = app.alloc_id();
            app.send(compositor, 0, &[WireArg::U32(surface_id)]);
            let ti_id = app.alloc_id();
            app.send(ti_mgr, 1, &[WireArg::U32(ti_id), WireArg::U32(app_seat)]);
            self.roundtrip(&mut app);

            let app_surface = self.state.surfaces.pop().unwrap();
            self.seat
                .get_keyboard()
                .unwrap()
                .set_focus(&mut self.state, Some(app_surface.clone()), SERIAL_COUNTER.next_serial());

            let mut ime = self.connect();
            let ime_compositor = ime.bind("wl_compositor", 4);
            let ime_seat = ime.bind("wl_seat", 5);
            let im_mgr = ime.bind("zwp_input_method_manager_v2", 1);
            let im_id = ime.alloc_id();
            ime.send(im_mgr, 0, &[WireArg::U32(ime_seat), WireArg::U32(im_id)]);
            let popup_surface_id = ime.alloc_id();
            ime.send(ime_compositor, 0, &[WireArg::U32(popup_surface_id)]);
            let popup_id = ime.alloc_id();
            ime.send(im_id, 4, &[WireArg::U32(popup_id), WireArg::U32(popup_surface_id)]);

            self.sync_both(&mut app, &mut ime);
            app.take_events();
            ime.take_events();
            (app, ti_id, ime, im_id, popup_id, app_surface)
        }
    }

    fn ti_done_serials(events: &[WireEvent], ti_id: u32) -> Vec<u32> {
        events
            .iter()
            .filter(|ev| ev.object_id == ti_id && ev.opcode == 5)
            .map(|ev| ev.u32_at(0))
            .collect()
    }

    fn im_opcodes(events: &[WireEvent], im_id: u32) -> Vec<u16> {
        events
            .iter()
            .filter(|ev| ev.object_id == im_id)
            .map(|ev| ev.opcode)
            .collect()
    }

    #[test]
    fn active_ime_grab_receives_repeat_changes() {
        let mut harness = Harness::new();
        let (_app, _, mut ime, im_id, _, _surface) = harness.setup_app_and_ime();
        let grab = ime.alloc_id();
        ime.send(im_id, 5, &[WireArg::U32(grab)]);
        harness.roundtrip(&mut ime);
        ime.take_events();

        let keyboard = harness.seat.get_keyboard().unwrap();
        keyboard.change_repeat_info(0, 400);
        keyboard.change_repeat_info(15, 350);
        harness.roundtrip(&mut ime);
        let repeats: Vec<_> = ime
            .take_events()
            .iter()
            .filter(|event| event.object_id == grab && event.opcode == 3)
            .map(|event| (event.u32_at(0), event.u32_at(4)))
            .collect();
        assert_eq!(repeats, [(0, 400), (15, 350)]);
    }

    #[test]
    fn ime_glass_and_candidates_follow_the_same_cursor_until_destroyed() {
        let mut h = Harness::new();
        let (mut app, ti, mut ime, im, glass, _) = h.setup_app_and_ime();
        let compositor = ime.bind("wl_compositor", 4);
        let surface = ime.alloc_id();
        ime.send(compositor, 0, &[WireArg::U32(surface)]);
        let candidates = ime.alloc_id();
        ime.send(im, 4, &[WireArg::U32(candidates), WireArg::U32(surface)]);
        h.roundtrip(&mut ime);

        app.send(ti, 1, &[]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        let text = h.state.last_popup.clone().unwrap();
        for (x, count) in [(390, 2), (412, 1)] {
            h.state.repositioned_popups.clear();
            app.send(ti, 6, &[WireArg::I32(x), WireArg::I32(780), WireArg::I32(1), WireArg::I32(16)]);
            app.send(ti, 7, &[]);
            h.sync_both(&mut app, &mut ime);
            let rect = Rectangle::new((x, 780).into(), (1, 16).into());
            assert_eq!(h.state.repositioned_popups, vec![rect; count]);
            assert_eq!(text.text_input_rectangle(), rect);
            if count == 2 {
                ime.send(glass, 0, &[]);
                h.roundtrip(&mut ime);
            }
        }
    }

    #[test]
    fn enable_and_cursor_rect_commits_ack_serial_without_bumping_im_done() {
        let mut h = Harness::new();
        let (mut app, ti, mut ime, im, popup, _) = h.setup_app_and_ime();

        // Chromium 152 Activate(): enable + set_content_type + commit (without cursor rect).
        app.send(ti, 1, &[]);
        app.send(ti, 5, &[WireArg::U32(0), WireArg::U32(0)]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);

        assert_eq!(ti_done_serials(&app.take_events(), ti), vec![1]);
        assert_eq!(im_opcodes(&ime.take_events(), im), vec![0, 4, 5]);

        h.state.repositioned_popups.clear();

        // Follow-up cursor rectangle update: updates popup, acks serial 2, sends no IM done
        // and no raw app-relative `zwp_input_popup_surface_v2.text_input_rectangle`.
        app.send(ti, 6, &[WireArg::I32(390), WireArg::I32(395), WireArg::I32(1), WireArg::I32(16)]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);

        assert_eq!(ti_done_serials(&app.take_events(), ti), vec![2]);
        let ime_ev = ime.take_events();
        assert!(im_opcodes(&ime_ev, im).is_empty());
        assert!(!ime_ev.iter().any(|ev| ev.object_id == popup && ev.opcode == 0));
        assert_eq!(
            h.state.repositioned_popups,
            vec![Rectangle::new((390, 395).into(), (1, 16).into())]
        );
        assert_eq!(
            h.state.last_popup.as_ref().unwrap().text_input_rectangle(),
            Rectangle::new((390, 395).into(), (1, 16).into())
        );
    }

    #[test]
    fn cursor_rect_commit_during_preedit_does_not_wipe_preedit_with_bare_done() {
        let mut h = Harness::new();
        let (mut app, ti, mut ime, im, _, _) = h.setup_app_and_ime();

        app.send(ti, 1, &[]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        app.take_events();
        ime.take_events();

        // IM sets active preedit with current serial = 1.
        ime.send(im, 1, &[WireArg::Str("ㄅ"), WireArg::I32(0), WireArg::I32(3)]);
        ime.send(im, 3, &[WireArg::U32(1)]);
        h.sync_both(&mut ime, &mut app);

        let app_ev = app.take_events();
        assert!(app_ev
            .iter()
            .any(|ev| ev.object_id == ti && ev.opcode == 2 && ev.string_at(0) == "ㄅ"));
        assert_eq!(ti_done_serials(&app_ev, ti), vec![1]);

        // Cursor rect update while preedit is active must move popup without bare `done`.
        app.send(ti, 6, &[WireArg::I32(406), WireArg::I32(395), WireArg::I32(1), WireArg::I32(16)]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);

        assert!(ti_done_serials(&app.take_events(), ti).is_empty());
        assert!(im_opcodes(&ime.take_events(), im).is_empty());
        assert_eq!(
            h.state.last_popup.as_ref().unwrap().text_input_rectangle(),
            Rectangle::new((406, 395).into(), (1, 16).into())
        );

        // IM commits string (clearing preedit) using serial 1 (unbumped by cursor rect).
        ime.send(im, 0, &[WireArg::Str("八")]);
        ime.send(im, 3, &[WireArg::U32(1)]);
        h.sync_both(&mut ime, &mut app);

        let commit_ev = app.take_events();
        assert!(commit_ev
            .iter()
            .any(|ev| ev.object_id == ti && ev.opcode == 3 && ev.string_at(0) == "八"));
        assert_eq!(ti_done_serials(&commit_ev, ti), vec![2]);

        // Once preedit is cleared, subsequent cursor rect commits resume `done`.
        app.send(ti, 6, &[WireArg::I32(420), WireArg::I32(395), WireArg::I32(1), WireArg::I32(16)]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        assert_eq!(ti_done_serials(&app.take_events(), ti), vec![3]);
    }

    #[test]
    fn clearing_preedit_with_empty_string_resumes_cursor_rect_done() {
        let mut h = Harness::new();
        let (mut app, ti, mut ime, im, _, _) = h.setup_app_and_ime();

        app.send(ti, 1, &[]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        app.take_events();

        ime.send(im, 1, &[WireArg::Str("ㄅ"), WireArg::I32(0), WireArg::I32(3)]);
        ime.send(im, 3, &[WireArg::U32(1)]);
        h.sync_both(&mut ime, &mut app);
        app.take_events();

        // IM clears preedit via empty preedit_string.
        ime.send(im, 1, &[WireArg::Str(""), WireArg::I32(0), WireArg::I32(0)]);
        ime.send(im, 3, &[WireArg::U32(1)]);
        h.sync_both(&mut ime, &mut app);
        assert_eq!(ti_done_serials(&app.take_events(), ti), vec![1]);

        // Cursor rect commits must receive `done` again.
        app.send(ti, 6, &[WireArg::I32(50), WireArg::I32(60), WireArg::I32(2), WireArg::I32(14)]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        assert_eq!(ti_done_serials(&app.take_events(), ti), vec![2]);
    }

    #[test]
    fn stale_im_commit_discards_buffered_edits_and_never_sends_done_zero() {
        let mut h = Harness::new();
        let (mut app, ti, mut ime, im, _, _) = h.setup_app_and_ime();

        app.send(ti, 1, &[]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        app.take_events();

        // Send edits followed by wrong serial 0 (current IM serial is 1).
        ime.send(im, 1, &[WireArg::Str("stale"), WireArg::I32(0), WireArg::I32(5)]);
        ime.send(im, 0, &[WireArg::Str("x")]);
        ime.send(im, 3, &[WireArg::U32(0)]);
        h.sync_both(&mut ime, &mut app);

        let app_ev = app.take_events();
        assert!(app_ev.is_empty(), "expected discarded IM commit to emit nothing, got {app_ev:?}");

        // Valid empty commit(1) must not leak the previously discarded "stale" / "x" edits.
        ime.send(im, 3, &[WireArg::U32(1)]);
        h.sync_both(&mut ime, &mut app);

        let follow_up = app.take_events();
        assert!(!follow_up
            .iter()
            .any(|ev| ev.object_id == ti && (ev.opcode == 2 || ev.opcode == 3)));
        assert_eq!(ti_done_serials(&follow_up, ti), vec![1]);
    }

    #[test]
    fn deactivate_and_reactivate_clears_stale_popup_rectangle() {
        let mut h = Harness::new();
        let (mut app, ti, mut ime, im, _, _) = h.setup_app_and_ime();

        app.send(ti, 1, &[]);
        app.send(ti, 6, &[WireArg::I32(390), WireArg::I32(780), WireArg::I32(1), WireArg::I32(16)]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        app.take_events();
        ime.take_events();

        assert_eq!(
            h.state.last_popup.as_ref().unwrap().text_input_rectangle(),
            Rectangle::new((390, 780).into(), (1, 16).into())
        );

        // Disable resets popup rect and notifies IM deactivate + done.
        app.send(ti, 2, &[]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        assert_eq!(im_opcodes(&ime.take_events(), im), vec![1, 5]);
        assert!(ti_done_serials(&app.take_events(), ti).is_empty());
        assert_eq!(
            h.state.last_popup.as_ref().unwrap().text_input_rectangle(),
            Rectangle::default()
        );

        // Reactivate without cursor rect: `new_popup` sees zero rect, not stale (390, 780).
        h.state.new_popups.clear();
        app.send(ti, 1, &[]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        assert_eq!(h.state.new_popups, vec![Rectangle::default()]);

        // Reactivate WITH cursor rect in the same commit: `new_popup` gets it directly, no extra reposition.
        app.send(ti, 2, &[]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        h.state.new_popups.clear();
        h.state.repositioned_popups.clear();

        app.send(ti, 1, &[]);
        app.send(ti, 6, &[WireArg::I32(120), WireArg::I32(240), WireArg::I32(2), WireArg::I32(18)]);
        app.send(ti, 7, &[]);
        h.sync_both(&mut app, &mut ime);

        let expected = Rectangle::new((120, 240).into(), (2, 18).into());
        assert_eq!(h.state.new_popups, vec![expected]);
        assert!(h.state.repositioned_popups.is_empty());
    }

    #[test]
    fn multiple_text_input_instances_receive_enter_leave_and_survive_active_destroy() {
        let mut h = Harness::new();
        let (mut app, ti1, mut ime, im, _, surface) = h.setup_app_and_ime();
        let app_seat = app.bind("wl_seat", 5);
        let ti_mgr = app.bind("zwp_text_input_manager_v3", 1);

        // Creating a second text_input while focused enters only ti2, not ti1 again.
        let ti2 = app.alloc_id();
        app.send(ti_mgr, 1, &[WireArg::U32(ti2), WireArg::U32(app_seat)]);
        h.sync_both(&mut app, &mut ime);

        let ev = app.take_events();
        assert_eq!(
            ev.iter().filter(|e| e.object_id == ti1 && e.opcode == 0).count(),
            0
        );
        assert_eq!(
            ev.iter().filter(|e| e.object_id == ti2 && e.opcode == 0).count(),
            1
        );

        // Focus out then back in delivers `leave` and `enter` to both instances.
        let keyboard = h.seat.get_keyboard().unwrap();
        keyboard.set_focus(&mut h.state, None, SERIAL_COUNTER.next_serial());
        h.sync_both(&mut app, &mut ime);
        let leave_ev = app.take_events();
        assert_eq!(
            leave_ev.iter().filter(|e| e.object_id == ti1 && e.opcode == 1).count(),
            1
        );
        assert_eq!(
            leave_ev.iter().filter(|e| e.object_id == ti2 && e.opcode == 1).count(),
            1
        );

        keyboard.set_focus(&mut h.state, Some(surface), SERIAL_COUNTER.next_serial());
        h.sync_both(&mut app, &mut ime);
        let enter_ev = app.take_events();
        assert_eq!(
            enter_ev.iter().filter(|e| e.object_id == ti1 && e.opcode == 0).count(),
            1
        );
        assert_eq!(
            enter_ev.iter().filter(|e| e.object_id == ti2 && e.opcode == 0).count(),
            1
        );

        // Enable ti1, then destroy ti1: IM deactivates and ti2 can activate afterwards.
        app.send(ti1, 1, &[]);
        app.send(ti1, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        ime.take_events();
        app.take_events();

        app.send(ti1, 0, &[]);
        h.sync_both(&mut app, &mut ime);
        assert_eq!(im_opcodes(&ime.take_events(), im), vec![1, 5]);

        app.send(ti2, 1, &[]);
        app.send(ti2, 7, &[]);
        h.sync_both(&mut app, &mut ime);
        assert_eq!(ti_done_serials(&app.take_events(), ti2), vec![1]);
        assert_eq!(im_opcodes(&ime.take_events(), im), vec![0, 5]);
    }
}
