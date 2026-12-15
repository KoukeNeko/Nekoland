use std::{
    collections::HashSet,
    ffi::OsString,
    sync::{Arc, Mutex},
    time::Duration,
};

use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        renderer::element::{default_primary_scanout_output_compare, RenderElementStates},
    },
    desktop::{
        layer_map_for_output,
        utils::{
            send_frames_surface_tree, surface_primary_scanout_output, update_surface_primary_scanout_output,
            with_surfaces_surface_tree,
        },
        LayerSurface, PopupManager, Space, Window, WindowSurfaceType,
    },
    input::{keyboard::Keycode, pointer::{CursorImageStatus, MotionEvent}, Seat, SeatState},
    output::Output,
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction},
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
            Client, Display, DisplayHandle, Resource,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        compositor::{CompositorClientState, CompositorHandler, CompositorState, SurfaceData},
        cursor_shape::CursorShapeManagerState,
        dmabuf::DmabufState,
        fifo::FifoBarrierCachedState,
        output::OutputManagerState,
        security_context::{SecurityContext, SecurityContextHandler, SecurityContextListenerSource},
        selection::data_device::DataDeviceState,
        shell::{
            wlr_layer::{Layer, WlrLayerShellState},
            xdg::XdgShellState,
        },
        shm::ShmState,
        socket::ListeningSocketSource,
        xwayland_shell::XWaylandShellState,
    },
    xwayland::X11Wm,
};

use crate::{
    config::Config,
    dock::Dock,
    handlers::{foreign_toplevel::ForeignToplevelState, protocols::Protocols},
    menubar::MenuBar,
    notices::Notices,
    overview::Overview,
    text::Apps,
    workspaces::Workspaces,
};

/// Takes a client's GPU buffer; returns whether the renderer can use it.
pub type DmabufImport = Box<dyn FnMut(&Dmabuf) -> bool>;

pub const ABOVE_WINDOWS: [Layer; 2] = [Layer::Overlay, Layer::Top];
pub const BELOW_WINDOWS: [Layer; 2] = [Layer::Bottom, Layer::Background];
/// How often a window drawn nowhere is told a frame was shown, as Smithay's examples do for
/// surfaces hidden from every output.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);

pub struct Nekoland {
    pub start_time: std::time::Instant,
    pub config: Config,
    /// Every shortcut action with its keys, as the configuration gives them: looked up at
    /// every key press, so made once as it is read.
    pub shortcut_bindings: Vec<(&'static shortcuts::Action, Vec<shortcuts::Combo>)>,
    /// The programs listening through the GlobalShortcuts portal for the shortcuts they were
    /// allowed, which `config.global_shortcuts` keeps.
    pub global_shortcuts: crate::dbus::global_shortcuts::GlobalShortcuts,
    /// The swaybg drawing the configured wallpaper.
    pub wallpaper: Option<std::process::Child>,
    /// The swaybg of the wallpaper before, until the new one has drawn over it.
    pub old_wallpaper: Option<std::process::Child>,
    /// The pointing devices libinput gave, to set as the configuration says.
    pub pointer_devices: Vec<smithay::reexports::input::Device>,
    /// Where threads send what they learn; the input method starts when first typed into.
    pub events: Option<smithay::reexports::calloop::channel::Sender<crate::dbus::Event>>,
    pub ime: Option<crate::ime::Ime>,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_handle: LoopHandle<'static, Nekoland>,
    /// Set from when a locker locks the screen until it unlocks it.
    pub lock: Option<crate::lock::Lock>,
    /// Set from the start of a session that starts locked until a locker locks it: meanwhile
    /// nothing is drawn and no input reaches programs or shortcuts, as if locked.
    pub must_lock: bool,
    pub locker_started: Option<std::time::Instant>,
    /// The shell the last locker was started in, and whether it has ended: until it has been
    /// waited for its process id, and the group it leads, cannot go to another process.
    pub locker: Option<(u32, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// Whether the live wallpaper is drawn under the lock, which leaves its backdrop clear.
    pub lock_live: bool,
    /// When sleep was asked for, to sleep once a locker has locked the screen.
    pub sleep_asked: Option<std::time::Instant>,
    /// The displays yet to show a locked frame before the computer sleeps.
    pub unshown_locked: Option<std::collections::HashSet<String>>,
    pub last_input: std::time::Instant,
    /// Whether the displays are turned off, until there is input.
    pub screens_off: bool,
    /// When the battery's history was last written to.
    pub battery_recorded: Option<std::time::Instant>,
    /// Whether this is an xrdp session: drawn in the X server xrdp started, for a computer
    /// elsewhere, so this one is not put to sleep from it.
    pub remote: bool,
    /// Whether this is the session at the computer, which starts locked again when it ended
    /// locked.
    pub keeps_lock: bool,
    /// Whether this is the login window greetd shows (`nekoland --greeter`), which ends once
    /// its locker has logged someone in.
    pub greeter: bool,
    /// When 切換使用者 asked for the login window, to be shown once the lock covers the screen.
    pub switch_user_once_locked: Option<std::time::Instant>,
    /// The shells of Nekoland's own services that read the clipboard, such as the
    /// launcher's history, which need not ask.
    pub clipboard_services: Vec<u32>,
    /// Night Shift, as its setting, its schedule or the control center last said, and
    /// whether a display can show it.
    pub night_shift: bool,
    pub night_shift_available: bool,
    /// What the setting and schedule last said, for Night Shift to follow when it changes.
    pub night_shift_wanted: Option<bool>,
    /// The lights of the boards, strips and keyboards; see lighting.rs.
    pub lighting: crate::lighting::Lighting,
    /// Which corner the pointer is in, for a hot corner to act only as it comes in.
    pub in_hot_corner: Option<u8>,
    /// When a recorder last took a frame of the screen.
    pub screen_shared_at: Option<std::time::Instant>,
    /// Surfaces of programs that keep the screen from locking while it is idle.
    pub idle_inhibitors: Vec<WlSurface>,
    /// Screen captures waiting for their output to be drawn.
    pub screencopy: Vec<crate::screencopy::Frame>,
    /// Frames of windows, ext-image-copy-capture's, waiting for the next drawing.
    pub window_captures: Vec<crate::image_capture::WindowFrame>,

    pub space: Space<Window>,
    /// Minimized windows, with where they go back to.
    pub minimized: Vec<(Window, Point<i32, Logical>)>,
    /// The windows Show Desktop minimized, which it brings back when given again.
    pub desktop_shown: Vec<Window>,
    /// The windows Win+Home minimized, which it brings back when given again.
    pub others_minimized: Vec<Window>,
    pub keyboard_frame: Option<crate::windows::KeyboardFrame>,
    /// The window whose bar from Nekoland was last pressed, and when, to tell a double click.
    pub title_pressed: Option<(Window, std::time::Instant)>,
    /// Whether the windows are see-through, for as long as Super+, is held.
    pub peeking: bool,
    /// The touchpad's gesture under way, and what it was found to be.
    pub gestures: crate::gestures::Gestures,
    pub switcher: Option<crate::switcher::Switcher>,
    pub widgets: Option<crate::widgets::Widgets>,
    pub snap_layouts: Option<crate::snap_layouts::SnapLayouts>,
    pub maximize_rest: Option<crate::snap_layouts::MaximizeRest>,
    pub snap_assist: Option<crate::snap_assist::SnapAssist>,
    pub splits: crate::split::Splits,
    /// Which way up iio-sensor-proxy last said the computer is held.
    pub orientation: Option<String>,
    /// The turn last given the computer's own display for it, which the rotation lock holds.
    pub turned: Option<u16>,
    /// Every display plugged in, the main one first, shown or not; empty where the backend has
    /// only the outputs on the desktop.
    pub connected_outputs: Vec<Output>,
    /// The size and rate a Sunshine client asked for while it streams, as `nekoland msg
    /// stream-mode` set it: the remote screen takes it, and the main display the mode
    /// nearest it. Never kept in the settings, so a stream that ends uncleanly lasts only
    /// until Nekoland restarts.
    pub stream_mode: Option<((u16, u16), Option<u32>)>,
    /// Where the window being dragged goes if it is let go of now.
    pub snap: crate::windows::SnapPreview,
    /// Where the launcher was last dragged to, which it opens at again, as Spotlight does.
    // shortcut: kept while the session lasts; write it down once it should outlive a restart.
    pub launcher_place: Option<smithay::utils::Point<i32, smithay::utils::Logical>>,
    pub overview: Option<Overview>,
    /// The applications' icons and names, drawn once and kept from one showing to the next.
    pub app_stock: crate::appgrid::Stock,
    /// Windows on their way somewhere, and the pictures of those just closed.
    pub motion: crate::motion::Motion,
    /// Takes a window's picture as it closes; set by the backend, which has the renderer.
    pub snapshooter: Option<crate::motion::Snapshooter>,
    pub menu_bar: MenuBar,
    pub dock: Dock,
    pub desktop: crate::desktop::Desktop,
    pub hover: crate::hover::Hover,
    pub notices: Notices,
    pub fps: crate::fps::FpsMeter,
    /// Since it started: the times a display was looked at, the frames that had something
    /// new and were drawn, and how long those took; for `nekoland msg frames`.
    pub frames: (u64, u64, std::time::Duration),
    frame_started: std::time::Instant,
    shell_guard: ShellGuard,
    pub identify: crate::identify::Identify,
    pub clicks: crate::clicks::Clicks,
    pub workspaces: Workspaces,
    /// Names and icons of applications, for the overview.
    pub apps: Apps,
    /// Whether Super went down with nothing else pressed since.
    pub super_tap: bool,
    /// Keys whose press ran a shortcut, so their release is not sent to a client either.
    pub suppressed_keys: HashSet<Keycode>,
    pub sticky: crate::input::StickyKeys,
    /// When each key held back by `slow_keys_ms` was pressed.
    pub slow_pressed: std::collections::HashMap<Keycode, std::time::Instant>,
    /// When each key was last let go, for `bounce_keys_ms`.
    pub key_released_at: std::collections::HashMap<Keycode, std::time::Instant>,
    pub loop_signal: LoopSignal,

    // Smithay State
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Nekoland>,
    pub data_device_state: DataDeviceState,
    pub popups: PopupManager,
    pub cursor_shape_state: CursorShapeManagerState,
    pub protocols: Protocols,
    pub foreign_toplevels: ForeignToplevelState,
    pub agent: crate::agent::AgentState,
    pub dmabuf_state: DmabufState,
    /// Hands a client's GPU buffer to the renderer; set by a backend that takes them.
    pub dmabuf_import: Option<DmabufImport>,
    /// Draws what changed at once; set by a backend that otherwise draws only on its own clock.
    pub redraw: Option<smithay::reexports::calloop::ping::Ping>,
    /// Explicit sync for clients' GPU buffers; set by a backend whose GPU can wait on it.
    pub syncobj_state: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
    /// Switches to another virtual terminal; set by the backend that owns a session.
    pub switch_vt: Option<Box<dyn FnMut(i32)>>,
    pub xwayland_shell_state: XWaylandShellState,
    /// The X11 window manager, once XWayland is up.
    pub xwm: Option<X11Wm>,
    /// XWayland's connection, which is given the display's scale.
    pub xwayland_client: Option<smithay::reexports::wayland_server::Client>,
    /// XWayland's event source, and the display it took, to start it again on if it dies.
    pub xwayland: Option<(smithay::reexports::calloop::RegistrationToken, u32)>,
    /// The cursor the client under the pointer asked for.
    pub cursor_status: CursorImageStatus,
    /// What a client drags, drawn under the pointer, and where from the pointer it is.
    pub dnd_icon: Option<(WlSurface, Point<i32, Logical>)>,

    pub seat: Seat<Self>,
}

impl Nekoland {
    // Most of it is the one struct literal that names each field of the state once.
    #[allow(clippy::too_many_lines)]
    pub fn new(event_loop: &mut EventLoop<'static, Nekoland>, display: Display<Self>) -> Self {
        let start_time = std::time::Instant::now();

        let dh = display.handle();

        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        // Not to sandboxed programs: an overlay that takes the keyboard would read every key
        // and could pass for the lock screen.
        let layer_shell_state = WlrLayerShellState::new_with_filter::<Self, _>(&dh, unsandboxed);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let popups = PopupManager::default();
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&dh);
        let protocols = Protocols::new(&dh);
        crate::handlers::appmenu::create_globals(&dh);
        crate::handlers::background_effect::create_global(&dh);
        crate::screencopy::create_global(&dh);
        crate::image_capture::create_globals(&dh);
        let foreign_toplevels = ForeignToplevelState::new(&dh);
        let xwayland_shell_state = XWaylandShellState::new::<Self>(&dh);

        // A seat is a group of keyboards, pointer and touch devices.
        // A seat typically has a pointer and maintains a keyboard focus and a pointer focus.
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "winit");

        let config = Config::load().unwrap_or_else(|err| {
            tracing::warn!("configuration not read, the defaults taken: {err}");
            Config::default()
        });
        crate::text::set_family(&config.font);
        crate::text::set_icon_theme(&config.icon_theme);
        config.set_glass_look();
        // A layout XKB does not know is no reason to have no keyboard.
        let (delay, rate) = config.repeat();
        if let Err(err) = seat.add_keyboard(crate::config::xkb(&config.keyboard()), delay, rate) {
            tracing::warn!("keyboard layout {:?}: {err}", config.keyboard_layout);
            seat.add_keyboard(Default::default(), delay, rate)
                .expect("default XKB keymap");
        }

        // Notify clients that we have a pointer (mouse)
        // Here we assume that there is always pointer plugged in
        seat.add_pointer();

        // A space represents a two-dimensional plane. Windows and Outputs can be mapped onto it.
        //
        // Windows get a position and stacking order through mapping.
        // Outputs become views of a part of the Space and can be rendered via Space::render_output.
        let space = Space::default();

        let socket_name = Self::init_wayland_listener(display, event_loop);

        // Get the loop signal, used to stop the event loop
        let loop_signal = event_loop.get_signal();

        Self {
            start_time,
            shortcut_bindings: shortcuts::bindings(&config.shortcuts),
            global_shortcuts: Default::default(),
            config,
            wallpaper: None,
            old_wallpaper: None,
            pointer_devices: Vec::new(),
            events: None,
            ime: None,
            display_handle: dh,
            loop_handle: event_loop.handle(),
            lock: None,
            must_lock: false,
            locker_started: None,
            locker: None,
            lock_live: false,
            sleep_asked: None,
            unshown_locked: None,
            last_input: start_time,
            screens_off: false,
            battery_recorded: None,
            remote: std::env::var_os("XRDP_SESSION").is_some(),
            keeps_lock: false,
            greeter: false,
            switch_user_once_locked: None,
            clipboard_services: Vec::new(),
            night_shift: false,
            night_shift_available: false,
            night_shift_wanted: None,
            lighting: crate::lighting::Lighting::new(),
            in_hot_corner: None,
            screen_shared_at: None,
            idle_inhibitors: Vec::new(),
            screencopy: Vec::new(),
            window_captures: Vec::new(),

            space,
            minimized: Vec::new(),
            desktop_shown: Vec::new(),
            others_minimized: Vec::new(),
            keyboard_frame: None,
            title_pressed: None,
            peeking: false,
            gestures: Default::default(),
            switcher: None,
            widgets: None,
            snap_layouts: None,
            maximize_rest: None,
            snap_assist: None,
            splits: Default::default(),
            orientation: None,
            turned: None,
            connected_outputs: Vec::new(),
            stream_mode: None,
            snap: Default::default(),
            launcher_place: None,
            overview: None,
            app_stock: Default::default(),
            motion: Default::default(),
            snapshooter: None,
            menu_bar: MenuBar::default(),
            dock: Dock::new(),
            desktop: Default::default(),
            hover: Default::default(),
            notices: Notices::default(),
            fps: Default::default(),
            frames: Default::default(),
            frame_started: std::time::Instant::now(),
            shell_guard: ShellGuard::default(),
            identify: Default::default(),
            clicks: Default::default(),
            workspaces: Workspaces::new(),
            apps: Apps::default(),
            super_tap: false,
            suppressed_keys: HashSet::new(),
            sticky: Default::default(),
            slow_pressed: std::collections::HashMap::new(),
            key_released_at: std::collections::HashMap::new(),
            loop_signal,
            socket_name,

            compositor_state,
            xdg_shell_state,
            layer_shell_state,
            shm_state,
            output_manager_state,
            seat_state,
            data_device_state,
            popups,
            cursor_shape_state,
            protocols,
            foreign_toplevels,
            agent: Default::default(),
            dmabuf_state: DmabufState::new(),
            dmabuf_import: None,
            syncobj_state: None,
            redraw: None,
            switch_vt: None,
            xwayland_shell_state,
            xwm: None,
            xwayland_client: None,
            xwayland: None,
            cursor_status: CursorImageStatus::default_named(),
            dnd_icon: None,
            seat,
        }
    }

    fn init_wayland_listener(
        display: Display<Nekoland>,
        event_loop: &EventLoop<Nekoland>,
    ) -> OsString {
        // Creates a new listening socket, automatically choosing the next available `wayland` socket name.
        let listening_socket =
            ListeningSocketSource::new_auto().expect("Wayland listening socket");

        // Get the name of the listening socket.
        // Clients will connect to this socket.
        let socket_name = listening_socket.socket_name().to_os_string();

        let loop_handle = event_loop.handle();

        loop_handle
            .insert_source(listening_socket, move |client_stream, _, state| {
                // Inside the callback, you should insert the client into the display.
                //
                // You may also associate some data with the client when inserting the client.
                if let Err(err) = state
                    .display_handle
                    .insert_client(client_stream, Arc::new(ClientState::default()))
                {
                    tracing::warn!("wayland client: {err}");
                }
            })
            .expect("Failed to init the wayland event source.");

        // You also need to add the display itself to the event loop, so that client events will be processed by wayland-server.
        loop_handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // Safety: we don't drop the display
                    if let Err(err) = unsafe { display.get_mut().dispatch_clients(state) } {
                        tracing::warn!("dispatch clients: {err}");
                    }
                    Ok(PostAction::Continue)
                },
            )
            .expect("Wayland display event source");

        socket_name
    }

    /// The layer surface of one of `layers` at a position, with where it is.
    pub fn layer_under(
        &self,
        pos: Point<f64, Logical>,
        layers: &[Layer],
    ) -> Option<(LayerSurface, Point<i32, Logical>)> {
        let output = self.space.output_under(pos).next()?;
        let output_loc = self.space.output_geometry(output)?.loc;
        let map = layer_map_for_output(output);
        let local = pos - output_loc.to_f64();
        let layer = layers.iter().find_map(|layer| map.layer_under(*layer, local))?;
        let layer_loc = map.layer_geometry(layer)?.loc;
        Some((layer.clone(), layer_loc + output_loc))
    }

    /// Whether the session is locked: by a locker, or, starting locked, before one has locked it.
    pub fn is_locked(&self) -> bool {
        self.lock.is_some() || self.must_lock
    }

    /// The surface at a position: overlay and top layers come before windows, the
    /// bottom and background layers after them.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.is_locked() {
            return self.lock_surface_under(pos);
        }
        // The menu bar and its menus are the compositor's own, above everything.
        if self.menu_bar_covers(pos)
            || self.dock_covers(pos)
            || self.notice_covers(pos)
            || self.hover_covers(pos)
            || self.snap_assist_covers(pos)
            || self.snap_layouts_covers(pos)
            || self.divider_covers(pos)
        {
            return None;
        }
        let layer_surface_under = |layers: &[Layer]| {
            let (layer, location) = self.layer_under(pos, layers)?;
            layer
                .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                .map(|(s, p)| (s, (p + location).to_f64()))
        };
        // Windows pushed aside to show the desktop are not pointed into; a click on what is
        // left of one showing brings them back.
        if self.windows_aside() && self.aside_window_at(pos) {
            return None;
        }
        let window_under = || {
            // In the overview, windows are thumbnails to pick, not something to point into.
            if self.overview.is_some() || self.windows_aside() || self.frame_hit(pos).is_some() {
                return None;
            }
            self.space.element_under(pos).and_then(|(window, location)| {
                window
                    .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + location).to_f64()))
            })
        };

        // A fullscreen window covers the panels; only the overlay layer stays above it.
        if self.overview.is_none() && self.fullscreen_window().is_some() {
            return layer_surface_under(&[Layer::Overlay]).or_else(window_under);
        }
        layer_surface_under(&ABOVE_WINDOWS)
            .or_else(window_under)
            .or_else(|| layer_surface_under(&BELOW_WINDOWS))
    }

    /// Points the pointer, where it stands, into whatever is under it now: once what it was
    /// over has gone, a click or scroll without moving it first reaches what is left.
    pub fn repick_pointer(&mut self) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        if pointer.is_grabbed() || self.pointer_held(&pointer).is_some() {
            return;
        }
        let location = pointer.current_location();
        let under = self.surface_under(location);
        let motion = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: 0,
        };
        pointer.motion(self, under.clone(), &motion);
        pointer.frame(self);
        self.hold_pointer(&pointer, under.as_ref());
    }

    /// A frame that had something new was drawn, in the time since it was prepared.
    pub fn count_drawn(&mut self) {
        self.frames.1 += 1;
        self.frames.2 += self.frame_started.elapsed();
    }

    /// What every backend does before it draws an output: moves what animates on, and
    /// brings what the compositor draws itself up to date.
    pub fn prepare_frame(&mut self) {
        self.frames.0 += 1;
        self.frame_started = std::time::Instant::now();
        // What Nekoland draws of its own does not take the windows with it: a part that
        // panics is left as it was for this frame, and the panic is in the log; three
        // consecutive panics pause that part for PANIC_BACKOFF before trying again.
        let parts: [(&str, fn(&mut Self)); SHELL_PARTS] = [
            ("tick_overview", Self::tick_overview),
            ("tick_motion", Self::tick_motion),
            ("refresh_corners", Self::refresh_corners),
            ("refresh_menu_bar", Self::refresh_menu_bar),
            ("dock_ids", Self::dock_ids),
            ("refresh_dock", Self::refresh_dock),
            ("refresh_desktop", Self::refresh_desktop),
            ("refresh_hover", Self::refresh_hover),
            ("refresh_apps", Self::refresh_apps),
            ("refresh_notices", Self::refresh_notices),
            ("refresh_fps", Self::refresh_fps),
            ("tick_agent", Self::tick_agent),
        ];
        let now = self.frame_started;
        for (idx, (name, part)) in parts.into_iter().enumerate() {
            if !self.shell_guard.should_run_at(idx, now) {
                continue;
            }
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| part(self))) {
                Ok(()) => self.shell_guard.record_ok(idx),
                Err(_) => self.shell_guard.record_panic_at(idx, name, now),
            }
        }
    }

    /// What every backend does once an output has been drawn: tell its surfaces that a
    /// frame was shown, and drop what has gone away. `shown` is what the frame showed of each
    /// element, where one was drawn: a surface nothing of which shows, as one behind a
    /// maximized or fullscreen window, is told as seldom as a minimized one, so its program
    /// stops drawing what nobody sees.
    pub fn finish_frame(&mut self, output: &Output, shown: Option<&RenderElementStates>) {
        let time = self.start_time.elapsed();
        let throttle = Some(Duration::ZERO);
        let hidden = Some(HIDDEN_FRAME_INTERVAL);
        // The live wallpaper under the lock shows through its blur alone, which is drawn apart.
        let layers_shown = shown.filter(|_| self.lock.is_none());
        self.space.elements().for_each(|window| {
            let active = self.lock.is_none() && self.agent.is_window_active(window);
            window.send_frame(
                output,
                time,
                if active { throttle } else { hidden },
                |surface, data| {
                    if active {
                        Some(output.clone())
                    } else {
                        shown_on(surface, data, output, shown)
                    }
                },
            );
        });
        layer_map_for_output(output).layers().for_each(|layer| {
            layer.send_frame(output, time, hidden, |surface, data| shown_on(surface, data, output, layers_shown))
        });
        // Minimized windows and those on other desktops are drawn nowhere, but still get a
        // frame now and then: Chromium's GPU process otherwise blocks waiting for one, and
        // the program stops answering.
        self.minimized
            .iter()
            .map(|(window, _)| window)
            .chain(self.workspaces.parked_windows())
            .for_each(|window| {
                let active = self.lock.is_none() && self.agent.is_window_active(window);
                let interval = if active { throttle } else { Some(HIDDEN_FRAME_INTERVAL) };
                window.send_frame(output, time, interval, |_, _| active.then(|| output.clone()));
            });
        layer_map_for_output(output).cleanup();
        if let Some(surface) = self.lock_surface(output) {
            send_frames_surface_tree(surface.wl_surface(), output, time, throttle, |_, _| Some(output.clone()));
        }
        if let Some((icon, _)) = &self.dnd_icon {
            send_frames_surface_tree(icon, output, time, throttle, |_, _| Some(output.clone()));
        }
        // XWayland sends its next cursor only once told this one was shown: without it, the
        // first picture an X11 program set stays for every X11 window after it.
        if let CursorImageStatus::Surface(surface) = &self.cursor_status {
            send_frames_surface_tree(surface, output, time, throttle, |_, _| Some(output.clone()));
        }
        self.release_fifo_barriers(output, time, shown);

        self.space.refresh();
        self.popups.cleanup();
        // Once a round of the outputs: taskbars need not hear of a change twice as fast with two.
        if self.space.outputs().next().is_none_or(|first| first == output) {
            self.refresh_foreign_toplevels();
        }
    }
}

impl Nekoland {
    /// Lets through the wp_fifo_v1 commits waiting on a surface's last one being shown, as its
    /// frame callbacks are told: at once where the frame just drawn on `output` showed it, and
    /// every `HIDDEN_FRAME_INTERVAL` where it shows nowhere, so a game nobody sees draws as seldom.
    fn release_fifo_barriers(&mut self, output: &Output, time: Duration, shown: Option<&RenderElementStates>) {
        let mut clients: Vec<Client> = Vec::new();
        let mut release = |surface: &WlSurface, states: &SurfaceData, visible: bool| {
            let mut cached = states.cached_state.get::<FifoBarrierCachedState>();
            if cached.current().barrier.is_none() {
                return;
            }
            let released = states.data_map.get_or_insert_threadsafe(|| FifoReleased(Mutex::new(None)));
            let mut last = released.0.lock().unwrap();
            if !visible && last.is_some_and(|last| time.saturating_sub(last) < HIDDEN_FRAME_INTERVAL) {
                return;
            }
            *last = Some(time);
            if let Some(barrier) = cached.current().barrier.take() {
                barrier.signal();
            }
            if let Some(client) = surface.client().filter(|c| !clients.iter().any(|known| known.id() == c.id())) {
                clients.push(client);
            }
        };
        // Without a record of what the frame showed, everything is taken as shown, as the
        // frame callbacks are.
        let on_output = |surface: &WlSurface, states: &SurfaceData| {
            shown.is_none() || surface_primary_scanout_output(surface, states).as_ref() == Some(output)
        };
        for window in self.space.elements() {
            let active = self.lock.is_none() && self.agent.is_window_active(window);
            window.with_surfaces(|surface, states| release(surface, states, active || on_output(surface, states)));
        }
        for layer in layer_map_for_output(output).layers() {
            layer.with_surfaces(|surface, states| release(surface, states, on_output(surface, states)));
        }
        for window in self.minimized.iter().map(|(window, _)| window).chain(self.workspaces.parked_windows()) {
            let active = self.lock.is_none() && self.agent.is_window_active(window);
            window.with_surfaces(|surface, states| release(surface, states, active));
        }
        if let Some(lock) = self.lock_surface(output) {
            with_surfaces_surface_tree(lock.wl_surface(), |surface, states| release(surface, states, true));
        }
        let dh = self.display_handle.clone();
        for client in clients {
            self.client_compositor_state(&client).blocker_cleared(self, &dh);
        }
    }
}

/// When a surface's fifo barrier was last let go, for one shown nowhere to wait its turn.
struct FifoReleased(Mutex<Option<Duration>>);

/// The output a surface is shown on, going by what the frame just drawn on `output` showed
/// of it; `output` itself where no frame says.
fn shown_on(surface: &WlSurface, data: &SurfaceData, output: &Output, shown: Option<&RenderElementStates>) -> Option<Output> {
    match shown {
        Some(states) => {
            update_surface_primary_scanout_output(surface, output, data, states, default_primary_scanout_output_compare)
        }
        None => Some(output.clone()),
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Set for a client a sandbox such as Flatpak connected through its own socket.
    pub security_context: Option<SecurityContext>,
}

/// Whether a client may use what reaches other programs: their input, their clipboard,
/// their windows. Clients without a `ClientState`, such as XWayland, are Nekoland's own.
pub fn unsandboxed(client: &Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_none_or(|data| data.security_context.is_none())
}

impl SecurityContextHandler for Nekoland {
    fn context_created(&mut self, source: SecurityContextListenerSource, context: SecurityContext) {
        let inserted = self.loop_handle.insert_source(source, move |stream, _, data| {
            let client = ClientState { security_context: Some(context.clone()), ..Default::default() };
            if let Err(err) = data.display_handle.insert_client(stream, Arc::new(client)) {
                tracing::warn!("sandboxed client: {err}");
            }
        });
        if let Err(err) = inserted {
            tracing::warn!("security context: {err}");
        }
    }
}
smithay::delegate_security_context!(Nekoland);

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

impl Nekoland {
    /// Reads the configuration again and applies what changed that is not read anew each
    /// time it is used: the wallpaper, the keyboard and the pointing devices.
    /// Goes on to the next of Windows' four projections, as its Win+P does, and keeps it.
    pub fn next_projection(&mut self) {
        let all = crate::config::Projection::ALL;
        let now = all.iter().position(|projection| *projection == self.config.projection()).unwrap_or(0);
        let next = all[(now + 1) % all.len()];
        let Some(name) = toml::Value::try_from(next).ok().and_then(|value| value.as_str().map(str::to_owned)) else {
            return;
        };
        // Left on, it would read the projection put back to extending as duplicating.
        let kept = crate::config::unset("mirror_displays").and_then(|()| crate::config::set(&format!("projection = {name:?}")));
        if let Err(err) = kept {
            tracing::warn!("could not keep the projection: {err}");
        }
        self.reload_config();
    }

    pub fn reload_config(&mut self) {
        let config = match Config::load() {
            Ok(config) => config,
            Err(err) => {
                tracing::warn!("configuration not read, the one in effect kept: {err}");
                return;
            }
        };
        let old_wallpaper = (self.desktop_wallpaper(self.workspaces.active), self.config.wallpaper_mode);
        let old_keyboard = self.config.keyboard();
        let old_font = std::mem::take(&mut self.config.font);
        let old_icon_theme = std::mem::take(&mut self.config.icon_theme);
        // How far the battery charges is set again at the next look, a few seconds away.
        if config.charging != self.config.charging {
            self.battery_recorded = None;
        }
        let old_grants = std::mem::replace(&mut self.config, config).global_shortcuts;
        self.shortcut_bindings = shortcuts::bindings(&self.config.shortcuts);
        if self.config.global_shortcuts != old_grants {
            self.global_shortcuts_reloaded(&old_grants);
        }
        self.turn_with_orientation();
        // What the bar and the Dock show may have changed with it.
        self.dock.drawn = None;
        self.menu_bar.drawn = None;
        // Finding every icon again walks the themes' folders for seconds, so only a new theme
        // does; Settings saves here at each change.
        if self.config.icon_theme != old_icon_theme {
            self.forget_icons();
        }
        // The desktop entries, as of an application installed since it was first seen.
        self.apps = Apps::default();
        self.draw_lock_shortcuts();
        if self.config.font != old_font {
            // shortcut: other text than the bar's, the Dock's and the applications' names keeps
            // the old font until it is next drawn.
            crate::text::set_family(&self.config.font);
            self.app_stock.clear();
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            let (delay, rate) = self.config.repeat();
            keyboard.change_repeat_info(rate, delay);
            let names = self.config.keyboard();
            if names != old_keyboard {
                self.agent.invalidate_keymap();
                if let Err(err) = keyboard.set_xkb_config(self, crate::config::xkb(&names)) {
                    tracing::warn!("keyboard layout {:?}: {err}", self.config.keyboard_layout);
                }
            }
        }
        // Menus and the like take the glass's new look as they next open.
        self.config.set_glass_look();
        if old_wallpaper != (self.desktop_wallpaper(self.workspaces.active), self.config.wallpaper_mode) {
            self.show_wallpaper();
        }
        let devices = std::mem::take(&mut self.pointer_devices);
        for device in devices {
            self.add_pointer_device(device);
        }
    }

    /// Draws icons anew from the theme, whose files may have changed, as the next ones shown.
    pub fn forget_icons(&mut self) {
        self.dock.icons.clear();
        self.dock.badges.clear();
        self.dock.file_icons.clear();
        self.menu_bar.icons.clear();
        self.app_stock.clear();
        crate::text::set_icon_theme(&self.config.icon_theme);
    }

    /// Magnifies the screen more or less, and keeps the level for next time, without reading
    /// the rest of the configuration again.
    pub fn zoom_by(&mut self, step: f64) {
        let zoom = (self.config.zoom + step).clamp(1.0, crate::render::ZOOM_MOST);
        if zoom == self.config.zoom {
            return;
        }
        self.config.zoom = zoom;
        if let Err(err) = crate::config::set(&format!("zoom = {zoom:?}")) {
            tracing::warn!("zoom: {err}");
        }
    }

    pub fn stop_old_wallpaper(&mut self) {
        if let Some(mut swaybg) = self.old_wallpaper.take() {
            if let Err(err) = swaybg.kill().and_then(|()| swaybg.wait().map(|_| ())) {
                tracing::warn!("swaybg: {err}");
            }
        }
    }

    /// Sets a pointing device as the configuration says, and keeps it for when that changes.
    pub fn add_pointer_device(&mut self, mut device: smithay::reexports::input::Device) {
        use smithay::reexports::input::{AccelProfile, DeviceCapability};
        if !device.has_capability(DeviceCapability::Pointer) {
            return;
        }
        // A device that cannot do one of these says so, and is left as it is.
        let _ = device.config_tap_set_enabled(self.config.tap_to_click);
        let _ = device.config_scroll_set_natural_scroll_enabled(self.config.natural_scroll);
        let _ = device.config_accel_set_speed(self.config.pointer_speed.clamp(-1.0, 1.0));
        let _ = device.config_accel_set_profile(if self.config.pointer_acceleration {
            AccelProfile::Adaptive
        } else {
            AccelProfile::Flat
        });
        let _ = device.config_left_handed_set(self.config.left_handed);
        let _ = device.config_dwt_set_enabled(self.config.disable_while_typing);
        // A touchpad is what taps can be set on.
        if device.config_tap_finger_count() > 0 {
            let _ = device.config_send_events_set_mode(if self.config.touchpad {
                smithay::reexports::input::SendEventsMode::ENABLED
            } else {
                smithay::reexports::input::SendEventsMode::DISABLED
            });
        }
        self.pointer_devices.retain(|known| *known != device);
        self.pointer_devices.push(device);
    }
}

const SHELL_PARTS: usize = 12;
const MAX_PANICS_BEFORE_BACKOFF: u32 = 3;
const PANIC_BACKOFF: std::time::Duration = std::time::Duration::from_secs(5);

/// Tracks consecutive panics per shell refresh step and pauses broken steps temporarily.
#[derive(Default)]
struct ShellGuard {
    consecutive_panics: [u32; SHELL_PARTS],
    backoff_until: [Option<std::time::Instant>; SHELL_PARTS],
}

impl ShellGuard {
    fn should_run_at(&mut self, index: usize, now: std::time::Instant) -> bool {
        let Some(until) = self.backoff_until[index] else {
            return true;
        };
        if now < until {
            return false;
        }
        self.backoff_until[index] = None;
        self.consecutive_panics[index] = 0;
        true
    }

    fn record_ok(&mut self, index: usize) {
        self.consecutive_panics[index] = 0;
        self.backoff_until[index] = None;
    }

    fn record_panic_at(&mut self, index: usize, name: &str, now: std::time::Instant) {
        self.consecutive_panics[index] = self.consecutive_panics[index].saturating_add(1);
        if self.consecutive_panics[index] >= MAX_PANICS_BEFORE_BACKOFF {
            self.backoff_until[index] = Some(now + PANIC_BACKOFF);
            tracing::error!(
                "shell part {name} panicked {} times in a row; pausing for {}s",
                self.consecutive_panics[index],
                PANIC_BACKOFF.as_secs()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ShellGuard, MAX_PANICS_BEFORE_BACKOFF, PANIC_BACKOFF};
    use std::time::{Duration, Instant};

    #[test]
    fn shell_guard_resets_streak_on_success_and_backs_off_after_threshold() {
        let mut guard = ShellGuard::default();
        let t0 = Instant::now();

        assert!(guard.should_run_at(0, t0));
        guard.record_panic_at(0, "refresh_dock", t0);
        guard.record_panic_at(0, "refresh_dock", t0);
        // A healthy frame resets the consecutive panic count.
        guard.record_ok(0);
        assert!(guard.should_run_at(0, t0));

        for _ in 0..MAX_PANICS_BEFORE_BACKOFF {
            guard.record_panic_at(0, "refresh_dock", t0);
        }
        assert!(!guard.should_run_at(0, t0 + Duration::from_secs(1)));
        // Unrelated shell parts keep running normally.
        assert!(guard.should_run_at(1, t0 + Duration::from_secs(1)));
        // Once the backoff window elapses, the part resumes cleanly.
        assert!(guard.should_run_at(0, t0 + PANIC_BACKOFF));
        assert!(guard.should_run_at(0, t0 + PANIC_BACKOFF + Duration::from_millis(1)));
    }
}
