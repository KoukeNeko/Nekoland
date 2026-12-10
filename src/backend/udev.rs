//! Runs the compositor on a display of its own, through DRM/KMS, with input from libinput.
//!
//! shortcut: one GPU; displays on a second one need per-device state as Smithay's anvil has.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
    sync::Mutex,
    time::{Duration, Instant},
};

use smithay::{
    backend::input::InputEvent,
    backend::{
        allocator::{
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Buffer, Fourcc,
        },
        drm::{
            compositor::{FrameFlags, PrimaryPlaneElement, RenderFrameResult},
            exporter::gbm::{GbmFramebufferExporter, NodeFilter},
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, Framebuffer, NodeType, VrrSupport,
        },
        egl::{EGLContext, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            element::{
                memory::MemoryRenderBufferRenderElement, surface::render_elements_from_surface_tree,
                utils::RescaleRenderElement, Kind, RenderElementStates,
            },
            gles::GlesRenderer,
            utils::with_renderer_surface_state,
            ImportDma, ImportMemWl,
        },
        session::{libseat::{LibSeatSession, LibSeatSessionNotifier}, Event as SessionEvent, Session},
        udev::{all_gpus, primary_gpu, UdevBackend, UdevEvent},
    },
    input::pointer::{CursorIcon, CursorImageAttributes, CursorImageStatus},
    output::{Mode, Output, PhysicalProperties, Scale},
    reexports::wayland_server::{backend::GlobalId, protocol::wl_surface::WlSurface, Resource},
    reexports::{
        calloop::{
            ping::make_ping,
            timer::{TimeoutAction, Timer},
            EventLoop, LoopHandle,
        },
        drm::control::{connector, crtc, Device as _, Mode as DrmMode, ModeFlags, ModeTypeFlags},
        input::{Libinput, SendEventsMode},
        rustix::fs::OFlags,
    },
    utils::{DeviceFd, IsAlive, Logical, Physical, Point, Size},
    wayland::{
        compositor::with_states,
        dmabuf::DmabufFeedbackBuilder,
        drm_syncobj::{supports_syncobj_eventfd, DrmSyncobjState},
    },
    xwayland::XWaylandClientData,
};
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};
use tracing::{info, warn};

use crate::{
    config::{Config, Projection, Rotation},
    cursor::Cursors,
    glass::Glass,
    render::{
        dnd_icon_elements, scene_elements, zoomed, OutputElement, SceneElement, SurfaceElement, CLEAR_COLOR,
    },
    touchpad::KeepOpened,
    Nekoland,
};

mod frames;
mod displays;

pub(crate) use frames::*;
pub(crate) use displays::*;

// How soon to look again when a frame had nothing new to show.
const IDLE_REDRAW: Duration = Duration::from_millis(16);
/// How long nothing new has to be drawn before the outputs are looked at less often, every
/// `QUIET_REDRAW`: input, clients' frames, IPC and D-Bus draw at once, so what waits for the
/// next look is what the compositor finds by itself, as the clock does.
// Well under a second, for the outputs to be quiet between the ticks of a clock showing seconds.
pub(crate) const QUIET_AFTER: Duration = Duration::from_millis(100);
pub(crate) const QUIET_REDRAW: Duration = Duration::from_millis(100);

type OutputManager =
    DrmOutputManager<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;
type Surface = DrmOutput<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

/// A display's connector, its modes and its size in millimetres.
type Display = (connector::Handle, Vec<DrmMode>, (u32, u32));

struct Udev {
    renderer: GlesRenderer,
    manager: OutputManager,
    surfaces: HashMap<crtc::Handle, (Surface, Output)>,
    cursors: Cursors,
    /// Each output's, as what it blurs is what that output shows; none when the GPU could
    /// not build the glass shaders, or draws too slowly with them.
    glass: HashMap<crtc::Handle, Glass>,
    /// How many frames in a row took longer than `SLOW_GLASS_FRAME` to draw with glass, and
    /// whether that went on long enough to draw without it from then on.
    slow_glass_frames: u32,
    glass_too_slow: bool,
    /// The outputs turned off while the screens are, to be drawn afresh when they come back.
    dark: HashSet<crtc::Handle>,
    /// The outputs with a frame on its way to the display, drawn next at its vblank.
    pending: HashSet<crtc::Handle>,
    /// The outputs with a timer set to look again for something new to draw.
    retrying: HashSet<crtc::Handle>,
    /// Another session has the display, as another user switched to; nothing is drawn until
    /// it comes back, which draws everything again.
    paused: bool,
    /// When each output last had nothing new to draw, and whether a draw is held back until
    /// a refresh after it.
    empty: HashMap<crtc::Handle, (Instant, bool)>,
    /// When a frame last had something new, for the outputs to be looked at less often after.
    last_drawn: Instant,
    /// The outputs whose frame on its way was drawn locked, for sleep to wait for.
    locked_pending: HashSet<crtc::Handle>,
    /// Screen captures being read back from the GPU, copied to their clients at the next draw.
    readings: Vec<crate::screencopy::Reading>,
    /// The outputs whose gamma can be set, by the length of their ramps.
    gamma: HashMap<crtc::Handle, u32>,
    /// The red, green and blue gains each output's ramps were last set to, and whether the
    /// colours are inverted.
    ramps: HashMap<crtc::Handle, (f64, f64, f64, bool)>,
    /// The `color_filter` each output's colour matrix was last set to; None for one that has
    /// no matrix.
    filters: HashMap<crtc::Handle, Option<String>>,
    /// The `color_profile` setting the ramps follow, and the calibration curves read from it.
    profile: (Option<String>, Option<crate::icc::Curves>),
    /// Each output's connector, modes and size in millimetres, to choose from again as the
    /// settings or the modes change.
    displays: HashMap<crtc::Handle, Display>,
    /// Each output's wl_output, taken away with it when its display is unplugged.
    globals: HashMap<crtc::Handle, GlobalId>,
    /// The connectors seen so far, to tell which were plugged in or out since.
    scanner: DrmScanner,
    /// The `mode`, `scale` and `rotation` settings the outputs were last set up with; none
    /// while an output is left without a mode, so they are set up again.
    applied: Option<DisplaySettings>,
    /// When setting them up last left an output without a mode, so that it is tried again
    /// once a second rather than at every frame.
    unset_tried: Option<Instant>,
    /// While it is open, the power button and the lid are Nekoland's.
    _power_keys: Option<zbus::zvariant::OwnedFd>,
}

type SharedUdev = Rc<RefCell<Udev>>;

/// The framebuffer formats tried, in order, for 8 bits a colour and for 10.
const EIGHT_BIT: [Fourcc; 2] = [Fourcc::Abgr8888, Fourcc::Argb8888];
const TEN_BIT: [Fourcc; 2] = [Fourcc::Abgr2101010, Fourcc::Argb2101010];

/// What a display and the card can do beyond a mode, for Settings to offer: kept on its output.
#[derive(Clone, Copy, Debug)]
pub struct Abilities {
    pub ten_bit: bool,
    pub variable_refresh: bool,
}

pub fn init_udev(
    event_loop: &EventLoop<'static, Nekoland>,
    data: &mut Nekoland,
) -> Result<(), Box<dyn std::error::Error>> {
    let handle = event_loop.handle();
    let state = &mut *data;

    let mut access = DeviceAccess::new()?;
    let seat = access.seat();

    let gpu_path = primary_gpu(&seat)?
        .or_else(|| all_gpus(&seat).ok()?.into_iter().next())
        .ok_or("no GPU found")?;
    info!("Using {}", gpu_path.display());

    let fd = DrmDeviceFd::new(DeviceFd::from(access.open(&gpu_path)?));
    if supports_syncobj_eventfd(&fd) {
        state.syncobj_state = Some(DrmSyncobjState::new::<Nekoland>(&state.display_handle, fd.clone()));
    }
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd)?;

    let egl_display = unsafe { EGLDisplay::new(gbm.clone())? };
    let renderer = unsafe { GlesRenderer::new(EGLContext::new(&egl_display)?)? };
    let render_formats = renderer.egl_context().dmabuf_render_formats().clone();

    let manager: OutputManager = DrmOutputManager::new(
        drm,
        GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        GbmFramebufferExporter::new(gbm.clone(), NodeFilter::None),
        Some(gbm),
        EIGHT_BIT,
        render_formats,
    );

    let power_keys = crate::power::take_power_keys()
        .inspect_err(|err| warn!("logind keeps the power button and the lid: {err}"))
        .ok();
    if let Some(events) = state.events.clone() {
        crate::power::watch_sleep(events);
    }
    let udev: SharedUdev = Rc::new(RefCell::new(Udev {
        dark: HashSet::new(),
        pending: HashSet::new(),
        retrying: HashSet::new(),
        paused: false,
        empty: HashMap::new(),
        last_drawn: Instant::now(),
        locked_pending: HashSet::new(),
        readings: Vec::new(),
        displays: HashMap::new(),
        globals: HashMap::new(),
        scanner: DrmScanner::new(),
        applied: Some(DisplaySettings::of(&state.config, state.stream_mode)),
        unset_tried: None,
        gamma: HashMap::new(),
        ramps: HashMap::new(),
        filters: HashMap::new(),
        profile: (None, None),
        _power_keys: power_keys,
        glass: HashMap::new(),
        slow_glass_frames: 0,
        glass_too_slow: false,
        renderer,
        manager,
        surfaces: HashMap::new(),
        cursors: Cursors::load(&state.config.cursor_theme),
    }));
    rescan(&mut udev.borrow_mut(), state)?;
    if udev.borrow().surfaces.is_empty() {
        return Err("no connected display".into());
    }

    share_renderer(&udev, state, &gpu_path)?;

    match access {
        DeviceAccess::Seat(session, session_notifier) => {
            watch_seat(&handle, session, session_notifier, &seat, &udev, data)?;
            watch_udev_displays(&handle, &seat, &udev, &gpu_path)?;
        }
        DeviceAccess::Direct => {
            crate::evdev::watch(&handle)?;
            watch_kernel_uevents(&handle, &udev, &gpu_path)?;
        }
    }
    let state = &mut *data;

    watch_vblanks(&handle, &udev, drm_notifier)?;

    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    // Input and clients' new frames draw at once, rather than when the output is next looked
    // at, up to `IDLE_REDRAW` later: two refreshes at 120 Hz before anything reacts.
    {
        let udev = udev.clone();
        let loop_handle = handle.clone();
        let (ping, source) = make_ping()?;
        handle.insert_source(source, move |_, _, data| render_all(&udev, data, &loop_handle))?;
        crate::text::redraw_on_decoded_icons(ping.clone());
        data.redraw = Some(ping);
    }

    let loop_handle = handle.clone();
    handle.insert_idle(move |data| render_all(&udev, data, &loop_handle));

    Ok(())
}

/// Clients that draw with the GPU hand their buffers over as dmabufs, and windows' pictures
/// are taken with the same renderer.
fn share_renderer(
    udev: &SharedUdev,
    state: &mut Nekoland,
    gpu_path: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let backend = udev.borrow();
    state.shm_state.update_formats(backend.renderer.shm_formats());
    let node = DrmNode::from_path(gpu_path)?;
    let node = node
        .node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(node);
    let feedback =
        DmabufFeedbackBuilder::new(node.dev_id(), backend.renderer.dmabuf_formats()).build()?;
    // The global lives as long as the compositor does.
    let _global = state
        .dmabuf_state
        .create_global_with_default_feedback::<Nekoland>(&state.display_handle, &feedback);
    let importer = udev.clone();
    state.dmabuf_import = Some(Box::new(move |dmabuf| {
        importer.borrow_mut().renderer.import_dmabuf(dmabuf, None).is_ok()
    }));
    let snapping = udev.clone();
    state.snapshooter = Some(Box::new(move |window, scale| {
        // Not while a frame is being drawn with it; the window then goes without its picture.
        let mut backend = snapping.try_borrow_mut().ok()?;
        crate::motion::snapshot(&mut backend.renderer, window, scale)
            .inspect_err(|err| warn!("window snapshot: {err}"))
            .ok()
            .flatten()
    }));
    Ok(())
}

/// At each vblank, the output's frame has reached the display, and its next one is drawn.
fn watch_vblanks(
    handle: &LoopHandle<'static, Nekoland>,
    udev: &SharedUdev,
    drm_notifier: smithay::backend::drm::DrmDeviceNotifier,
) -> Result<(), Box<dyn std::error::Error>> {
    let udev = udev.clone();
    let loop_handle = handle.clone();
    handle.insert_source(drm_notifier, move |event, _, data| match event {
        DrmEvent::VBlank(crtc) => {
            udev.borrow_mut().pending.remove(&crtc);
            if udev.borrow_mut().locked_pending.remove(&crtc) {
                let output = udev.borrow().surfaces.get(&crtc).map(|(_, output)| output.clone());
                if let Some(output) = output {
                    data.locked_frame_shown(&output);
                }
            }
            if let Some((surface, _)) = udev.borrow().surfaces.get(&crtc) {
                if let Err(err) = surface.frame_submitted() {
                    warn!("frame_submitted: {err}");
                }
            }
            render(&udev, crtc, data, &loop_handle);
        }
        DrmEvent::Error(err) => warn!("drm: {err}"),
    })?;
    Ok(())
}

/// Where udev runs, its daemon listens here.
const UDEV_CONTROL_SOCKET: &str = "/run/udev/control";
const SEATLESS_SEAT: &str = "seat0";
const DEVICE_FLAGS: OFlags = OFlags::RDWR
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOCTTY)
    .union(OFlags::NONBLOCK);

/// How the GPU and the input devices are opened.
enum DeviceAccess {
    /// Through logind or seatd, which pause the session for another on a VT switch.
    Seat(LibSeatSession, LibSeatSessionNotifier),
    /// Straight, as the user may (its groups video and input), where udev does not run and
    /// so neither does a seat manager, nor anything libinput would take: unkernel's guest,
    /// Linux built to WebAssembly, which has no VTs either.
    Direct,
}

impl DeviceAccess {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        if !std::path::Path::new(UDEV_CONTROL_SOCKET).exists() {
            info!("no udev: opening the devices directly");
            return Ok(Self::Direct);
        }
        let (session, notifier) = LibSeatSession::new()?;
        Ok(Self::Seat(session, notifier))
    }

    fn seat(&self) -> String {
        match self {
            Self::Seat(session, _) => session.seat(),
            Self::Direct => SEATLESS_SEAT.into(),
        }
    }

    fn open(&mut self, path: &std::path::Path) -> Result<std::os::fd::OwnedFd, Box<dyn std::error::Error>> {
        match self {
            Self::Seat(session, _) => Ok(session.open(path, DEVICE_FLAGS)?),
            Self::Direct => Ok(smithay::reexports::rustix::fs::open(path, DEVICE_FLAGS, smithay::reexports::rustix::fs::Mode::empty())?),
        }
    }
}

/// Looks again at the displays and their modes once the GPU says they changed: displays are
/// plugged in and out, and their modes change under them, as QEMU's and unkernel's follow the
/// size of their window.
fn displays_changed(udev: &SharedUdev, data: &mut Nekoland) {
    let mut backend = udev.borrow_mut();
    if let Err(err) = rescan(&mut backend, data) {
        warn!("could not look for displays: {err}");
    }
    reprobe_modes(&mut backend, data);
}

/// Hears of the GPU's changes from udevd.
fn watch_udev_displays(
    handle: &LoopHandle<'static, Nekoland>,
    seat: &str,
    udev: &SharedUdev,
    gpu_path: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let udev = udev.clone();
    let device = DrmNode::from_path(gpu_path)?.dev_id();
    handle.insert_source(UdevBackend::new(seat)?, move |event, _, data| {
        if matches!(event, UdevEvent::Changed { device_id } if device_id == device) {
            displays_changed(&udev, data);
        }
    })?;
    Ok(())
}

/// Hears of the GPU's changes and input devices plugged in from the kernel itself, where no
/// udevd passes them on.
fn watch_kernel_uevents(
    handle: &LoopHandle<'static, Nekoland>,
    udev: &SharedUdev,
    gpu_path: &std::path::Path,
) -> std::io::Result<()> {
    const DRM_SUBSYSTEM: &str = "drm";
    const INPUT_SUBSYSTEM: &str = "input";
    const ADDED: &str = "add";
    const CHANGED: &str = "change";
    let udev = udev.clone();
    // Uevents name a device by its node under /dev.
    const DEVICE_DIRECTORY: &str = "/dev";
    let gpu_devname = gpu_path.strip_prefix(DEVICE_DIRECTORY).unwrap_or(gpu_path).display().to_string();
    let loop_handle = handle.clone();
    crate::uevent::watch(handle, move |event, data| match (event.subsystem.as_str(), event.action.as_str()) {
        (DRM_SUBSYSTEM, CHANGED) if event.hotplug && event.devname == gpu_devname => {
            displays_changed(&udev, data);
        }
        (INPUT_SUBSYSTEM, ADDED) => crate::evdev::watch_devname(&loop_handle, &event.devname),
        _ => {}
    })
}

/// Takes input from libinput on the seat, and gives the displays and input up while another
/// session has the seat.
fn watch_seat(
    handle: &LoopHandle<'static, Nekoland>,
    mut session: LibSeatSession,
    notifier: LibSeatSessionNotifier,
    seat: &str,
    udev: &SharedUdev,
    data: &mut Nekoland,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut libinput = Libinput::new_with_udev::<KeepOpened<LibinputSessionInterface<LibSeatSession>>>(
        KeepOpened(session.clone().into()),
    );
    libinput
        .udev_assign_seat(seat)
        .map_err(|()| "libinput could not take the seat")?;
    crate::touchpad::watch(handle, &libinput);
    handle.insert_source(LibinputInputBackend::new(libinput.clone()), |event, _, data| {
        if let InputEvent::DeviceAdded { device } = &event {
            // Sunshine's mouse and keyboard belong to the session it streams.
            if crate::headless::is_sunshine_device(device.name()) && crate::headless::streams_own_session() {
                if let Err(err) = device.clone().config_send_events_set_mode(SendEventsMode::DISABLED) {
                    warn!("could not leave {} to the remote session: {err:?}", device.name());
                }
                return;
            }
            data.add_pointer_device(device.clone());
        }
        data.process_input_event(event)
    })?;

    let udev = udev.clone();
    let loop_handle = handle.clone();
    handle.insert_source(notifier, move |event, _, data| match event {
        SessionEvent::PauseSession => {
            libinput.suspend();
            let mut backend = udev.borrow_mut();
            backend.manager.pause();
            backend.paused = true;
        }
        SessionEvent::ActivateSession => {
            if libinput.resume().is_err() {
                warn!("libinput did not resume");
            }
            let mut backend = udev.borrow_mut();
            backend.paused = false;
            if let Err(err) = backend.manager.lock().activate(false) {
                warn!("could not take the display back: {err}");
            }
            // Whoever had the display meanwhile may have left ramps of their own.
            backend.ramps.clear();
            backend.filters.clear();
            backend.pending.clear();
            drop(backend);
            render_all(&udev, data, &loop_handle);
        }
    })?;

    // The state keeps the session alive, which has to outlive everything opened through it.
    data.switch_vt = Some(Box::new(move |vt| {
        if let Err(err) = session.change_vt(vt) {
            warn!("could not switch to VT {vt}: {err}");
        }
    }));
    Ok(())
}

type Matrix = [[f64; 3]; 3];

/// Machado, Oliveira and Fernandes' matrices for how a viewer without the red, green or blue
/// cones sees colours.
const PROTANOPIA: Matrix =
    [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]];
const DEUTERANOPIA: Matrix =
    [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]];
const TRITANOPIA: Matrix =
    [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]];
/// Rec. 709 luminance in each row.
const GRAYSCALE: Matrix = [[0.2126, 0.7152, 0.0722]; 3];

/// The matrix a `color_filter` is; None for none. A correction adds what the viewer misses,
/// the difference between a colour and how they see it, back in the channels they can tell.
// shortcut: worked on the encoded values, not linear light, which a CRTC's matrix is given.
fn filter_matrix(filter: &str) -> Option<Matrix> {
    let seen = match filter {
        "grayscale" => return Some(GRAYSCALE),
        "protanopia" => PROTANOPIA,
        "deuteranopia" => DEUTERANOPIA,
        "tritanopia" => TRITANOPIA,
        _ => return None,
    };
    // Moves what is missing into the green and blue channels.
    const SHIFT: Matrix = [[0.0, 0.0, 0.0], [0.7, 1.0, 0.0], [0.7, 0.0, 1.0]];
    let mut matrix = [[0.0; 3]; 3];
    for row in 0..3 {
        for column in 0..3 {
            let missing = |k: usize| f64::from(u8::from(k == column)) - seen[k][column];
            let shifted: f64 = (0..3).map(|k| SHIFT[row][k] * missing(k)).sum();
            matrix[row][column] = f64::from(u8::from(row == column)) + shifted;
        }
    }
    Some(matrix)
}

/// Sets a CRTC's colour matrix, or back to none; an error for a CRTC that has none.
fn set_colour_matrix(
    device: &impl smithay::reexports::drm::control::Device,
    crtc: crtc::Handle,
    matrix: Option<Matrix>,
) -> Result<(), String> {
    /// `struct drm_color_ctm`: nine S31.32 sign-magnitude numbers, a row after another.
    #[repr(C)]
    struct ColorMatrix([u64; 9]);
    let fixed = |number: f64| {
        let magnitude = (number.abs() * (1u64 << 32) as f64) as u64;
        if number < 0.0 { magnitude | 1 << 63 } else { magnitude }
    };

    let properties = device.get_properties(crtc).map_err(|err| err.to_string())?;
    let (handles, _) = properties.as_props_and_values();
    let property = handles
        .iter()
        .find(|handle| device.get_property(**handle).is_ok_and(|info| info.name().to_bytes() == b"CTM"))
        .ok_or("no CTM property")?;
    let value = match matrix {
        Some(matrix) => {
            let mut cells = [0u64; 9];
            for (cell, number) in cells.iter_mut().zip(matrix.iter().flatten()) {
                *cell = fixed(*number);
            }
            device.create_property_blob(&ColorMatrix(cells)).map_err(|err| err.to_string())?.into()
        }
        None => 0,
    };
    device.set_property(crtc, *property, value).map_err(|err| err.to_string())
}

/// The scale the Mac would give a display: twice for one dense enough to be Retina,
/// which a 4K desktop display and a laptop's high-resolution panel are, and none for one
/// as coarse as a 1080p or 1440p monitor, whose points would then be too big.
pub fn density_scale(width: i32, height: i32, width_mm: u32, height_mm: u32) -> f64 {
    const RETINA_PPI: f64 = 130.0;
    const RETINA_ROWS: i32 = 1600;
    // 4K and up is drawn at twice whatever size it claims: virtual displays, QEMU's
    // among them, claim 100 dpi at any resolution.
    const FOUR_K_ROWS: i32 = 2000;
    let ppi = (width_mm > 0 && height_mm > 0).then(|| {
        let diagonal_px = f64::from(width).hypot(f64::from(height));
        let diagonal_in = f64::from(width_mm).hypot(f64::from(height_mm)) / 25.4;
        diagonal_px / diagonal_in
    });
    let dense = height >= FOUR_K_ROWS || (height >= RETINA_ROWS && ppi.is_some_and(|ppi| ppi >= RETINA_PPI));
    if dense {
        2.0
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::{density_scale, filter_matrix, nearest_size};

    #[test]
    fn a_client_gets_its_own_size_else_the_smallest_that_holds_it() {
        let sizes = [(3840, 2160), (2560, 1440), (1920, 1080), (1680, 1050)];
        assert_eq!(nearest_size(&sizes, (1920, 1080)), Some((1920, 1080)));
        // A 16:10 Mac: no mode of its shape holds it, so the 4K one, scaled down.
        assert_eq!(nearest_size(&sizes, (2560, 1600)), Some((3840, 2160)));
        assert_eq!(nearest_size(&sizes, (1280, 800)), Some((1680, 1050)));
        // Larger than any mode: the largest.
        assert_eq!(nearest_size(&sizes, (5120, 2880)), Some((3840, 2160)));
        assert_eq!(nearest_size(&[], (1920, 1080)), None);
    }

    #[test]
    fn a_filter_keeps_white_white_and_none_is_no_matrix() {
        assert_eq!(filter_matrix("none"), None);
        assert_eq!(filter_matrix("nonsense"), None);
        for filter in ["grayscale", "protanopia", "deuteranopia", "tritanopia"] {
            let matrix = filter_matrix(filter).unwrap();
            for row in matrix {
                assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-3, "{filter}: {row:?}");
            }
        }
    }

    #[test]
    fn a_correction_leaves_the_red_channel_alone() {
        assert_eq!(filter_matrix("protanopia").unwrap()[0], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn dense_displays_are_drawn_at_twice() {
        // 27-inch and 32-inch 4K, a 13-inch 2560x1600 laptop, and a 4K of unknown size.
        assert_eq!(density_scale(3840, 2160, 597, 336), 2.0);
        assert_eq!(density_scale(3840, 2160, 708, 398), 2.0);
        assert_eq!(density_scale(2560, 1600, 286, 179), 2.0);
        assert_eq!(density_scale(3840, 2160, 0, 0), 2.0);
        // QEMU's virtual display at 4K, which it says is 100 dpi.
        assert_eq!(density_scale(3840, 2160, 975, 549), 2.0);
        // 27-inch 1440p, 24-inch 1080p, a 13-inch 1080p laptop, and a 1080p of unknown size.
        assert_eq!(density_scale(2560, 1440, 597, 336), 1.0);
        assert_eq!(density_scale(1920, 1080, 527, 296), 1.0);
        assert_eq!(density_scale(1920, 1080, 294, 165), 1.0);
        assert_eq!(density_scale(1920, 1080, 0, 0), 1.0);
    }
}
