//! What an output shows, as render elements. Both backends draw the same scene.

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            damage::OutputDamageTracker,
            element::{
                memory::MemoryRenderBufferRenderElement,
                render_elements,
                solid::SolidColorRenderElement,
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                texture::{TextureBuffer, TextureRenderElement},
                utils::{CropRenderElement, Relocate, RelocateRenderElement, RescaleRenderElement},
                AsRenderElements, Element, Id, Kind,
            },
            gles::{element::PixelShaderElement, GlesRenderer, GlesTexture},
            utils::{CommitCounter, RendererSurfaceStateUserData},
            Bind, Color32F, Offscreen,
        },
    },
    desktop::{layer_map_for_output, LayerSurface, PopupKind, PopupManager, Window},
    output::Output,
    utils::{IsAlive, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::{
        alpha_modifier::AlphaModifierSurfaceCachedState,
        compositor::{with_states, SurfaceAttributes},
        shell::wlr_layer::Layer,
    },
};

use crate::{
    config::{DockPosition, MinimizeEffect},
    dock::Frame,
    glass::{Glass, Pane, Tier},
    appgrid::{Backdrop, Layer as AppsLayer},
    menubar::Overlay,
    sprite::Placed,
    motion::{self, GhostElement, Pose},
    overview::{Overview, Slot, ICON_SIZE},
    state::{ABOVE_WINDOWS, BELOW_WINDOWS},
    text::Picture,
    windows::{
        app_id, is_managed, is_x11_drawing_own_frame, ALERT_APP_IDS, CONFIRM_APP_ID,
        LAUNCHER_APP_ID,
    },
    Nekoland,
};

mod desktops;
mod genie;
mod layers;
mod backdrop;

use desktops::*;
use genie::*;
use layers::*;
pub(crate) use backdrop::*;

pub const CLEAR_COLOR: [f32; 4] = [0.1, 0.1, 0.1, 1.0];
/// The outline around the window under the pointer in the overview.
const OUTLINE: i32 = 4;
pub(crate) const OUTLINE_COLOR: [f32; 4] = [0.04, 0.52, 1.0, 1.0];
/// A layer surface at the top edge no taller than this is a panel.
const TOP_PANEL_MAX_HEIGHT: i32 = 96;

pub(crate) type SurfaceElement = WaylandSurfaceRenderElement<GlesRenderer>;
type Snapshot = TextureRenderElement<GlesTexture>;

render_elements! {
    pub SceneElement<=GlesRenderer>;
    Surface=SurfaceElement,
    Cursor=RescaleRenderElement<SurfaceElement>,
    Rounded=crate::rounded::RoundedSurface,
    Shadow=PixelShaderElement,
    Glass=Pane,
    Thumbnail=RelocateRenderElement<RescaleRenderElement<SurfaceElement>>,
    RoundedThumbnail=RelocateRenderElement<RescaleRenderElement<crate::rounded::RoundedSurface>>,
    Desktop=CropRenderElement<RelocateRenderElement<RescaleRenderElement<SurfaceElement>>>,
    BentGlass=CropRenderElement<RelocateRenderElement<RescaleRenderElement<Pane>>>,
    BentPicture=CropRenderElement<RelocateRenderElement<RescaleRenderElement<Snapshot>>>,
    Solid=SolidColorRenderElement,
    Ghost=GhostElement,
    ZoomedPicture=RescaleRenderElement<MemoryRenderBufferRenderElement<GlesRenderer>>,
    Picture=MemoryRenderBufferRenderElement<GlesRenderer>,
    Texture=Snapshot,
    Sprite=crate::sprite::SpriteElement,
}

render_elements! {
    pub OutputElement<=GlesRenderer>;
    Scene=SceneElement,
    Zoomed=RescaleRenderElement<SceneElement>,
}

/// The most the screen is magnified, and the step its shortcuts change it by.
pub const ZOOM_MOST: f64 = 8.0;
pub const ZOOM_STEP: f64 = 0.5;

/// The screen as the Mac's zoom shows it: magnified around the pointer, which so stays over
/// what it was over, and is where clicks land without being moved.
pub fn zoomed(elements: Vec<SceneElement>, around: Point<i32, Physical>, zoom: f64) -> Vec<OutputElement> {
    if zoom <= 1.0 {
        return elements.into_iter().map(OutputElement::Scene).collect();
    }
    elements
        .into_iter()
        .map(|element| OutputElement::Zoomed(RescaleRenderElement::from_element(element, around, zoom)))
        .collect()
}

/// What a client drags, under the pointer and over everything else.
pub fn dnd_icon_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
) -> Vec<SceneElement> {
    let Some((icon, offset)) = state.dnd_icon.as_ref().filter(|(icon, _)| icon.alive()) else {
        return Vec::new();
    };
    let (Some(pointer), Some(geometry)) = (state.seat.get_pointer(), state.space.output_geometry(output))
    else {
        return Vec::new();
    };
    let scale = output.current_scale().fractional_scale();
    let location = (pointer.current_location() - geometry.loc.to_f64() + offset.to_f64())
        .to_physical_precise_round(scale);
    render_elements_from_surface_tree(renderer, icon, location, scale, 1.0, Kind::Unspecified)
}

/// Everything on an output but the cursor, front to back.
pub fn scene_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    glass: Option<&mut Glass>,
) -> Result<Vec<SceneElement>, Box<dyn std::error::Error>> {
    let scale = output.current_scale().fractional_scale();
    // Locked, the locker's surface is all there is, under a shortcut opened over it; until
    // it has one, the clear colour. So too before a session that starts locked is locked.
    if state.is_locked() {
        return locked_elements(state, renderer, output, glass, scale);
    }
    let Some(overview) = &state.overview else {
        return desktop_scene(state, renderer, output, glass, scale);
    };
    overview_scene(state, renderer, output, glass, overview, scale)
}

/// What a locked output shows: the shortcuts opened over the lock, over the locker's surface,
/// over the live wallpaper, blurred when the settings ask for it.
fn locked_elements(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    glass: Option<&mut Glass>,
    scale: f64,
) -> Result<Vec<SceneElement>, Box<dyn std::error::Error>> {
    let output_loc = state.space.output_geometry(output).ok_or("output is not mapped")?.loc;
    let mut elements: Vec<SceneElement> = state
        .lock_guests()
        .iter()
        .rev()
        .flat_map(|window| window_elements(state, renderer, window, output_loc, scale))
        .collect();
    elements.extend(state
        .lock_surface(output)
        .map(|surface| {
            render_elements_from_surface_tree(
                renderer,
                surface.wl_surface(),
                (0, 0),
                scale,
                1.0,
                Kind::Unspecified,
            )
            .into_iter()
            .map(SceneElement::Surface)
            .collect::<Vec<_>>()
        })
        .unwrap_or_default());
    if state.lock_live {
        let live = layer_elements_where(renderer, output, &BELOW_WINDOWS, crate::lock::is_live_wallpaper);
        let blurred = match (glass, output.current_mode()) {
            (Some(glass), Some(mode)) if state.config.lock_blur => {
                if let Err(err) = glass.update_lock(renderer, (mode.size, scale), &live) {
                    tracing::warn!("lock glass: {err}");
                }
                glass.lock_pane(Rectangle::from_size(mode.size))
            }
            _ => None,
        };
        match blurred {
            Some(pane) => elements.push(SceneElement::Glass(pane)),
            None => elements.extend(live),
        }
    }
    Ok(elements)
}

/// What the desktop shows outside the overview: a fullscreen window alone, or the windows,
/// the panels and the bars over the wallpaper.
fn desktop_scene(
    state: &Nekoland,
    renderer: &mut GlesRenderer,
    output: &Output,
    mut glass: Option<&mut Glass>,
    scale: f64,
) -> Result<Vec<SceneElement>, Box<dyn std::error::Error>> {
    // A fullscreen window is all there is to see, under the overlay layer, once it has
    // grown to fill the output: on its way there the others still show around it.
    if let Some(window) = state.fullscreen_window().filter(|window| !state.motion_moves(window)) {
        let output_loc = state
            .space
            .output_geometry(output)
            .ok_or("output is not mapped")?
            .loc;
        let mut elements = layer_elements(renderer, output, &[Layer::Overlay]);
        // The system's alerts ask over a fullscreen window too, on its glass.
        let alerts: Vec<(Window, Pose)> = state
            .space
            .elements()
            .rev()
            .filter(|other| ALERT_APP_IDS.contains(&app_id(other).as_str()))
            .filter_map(|alert| Some((alert.clone(), state.window_pose(alert)?)))
            .collect();
        let fullscreen = window_elements(state, renderer, &window, output_loc, scale);
        elements.extend(windows_on_glass(state, renderer, output, glass.as_deref_mut(), &alerts, fullscreen));
        return Ok(elements);
    }
    let output_geometry = state
        .space
        .output_geometry(output)
        .ok_or("output is not mapped")?;
    // Windows the configuration puts on glass float over the rest, as the panels do.
    let floating: Vec<Window> = state
        .space
        .elements()
        .rev()
        .filter(|window| state.config.glass.contains_key(&app_id(window)))
        .cloned()
        .collect();
    let windows: Vec<Window> = state
        .space
        .elements()
        .rev()
        .filter(|window| !floating.contains(window) && !state.dock_draws(window))
        .cloned()
        .collect();
    // The desktop just left slides out under the windows of the one gone to.
    let posed: Vec<(Window, Pose)> = windows
        .iter()
        .filter_map(|window| Some((window.clone(), state.window_pose(window)?)))
        .chain(state.leaving_windows().into_iter().rev())
        .collect();
    // What a closed window leaves fades over the windows it was among.
    let mut under: Vec<SceneElement> = state
        .ghost_elements(output_geometry.loc, scale)
        .into_iter()
        .map(SceneElement::Ghost)
        .collect();
    let mut backdrop: Vec<SceneElement> = state
        .desktop_elements(renderer, output_geometry.loc, scale)
        .into_iter()
        .collect();
    backdrop.extend(layer_elements(renderer, output, &BELOW_WINDOWS));
    under.extend(windows_on_glass(state, renderer, output, glass.as_deref_mut(), &posed, backdrop));
    let mut overlays = state.fps_overlays();
    overlays.extend(state.identify_overlays());
    overlays.extend(state.click_overlays());
    overlays.extend(state.hover_overlays());
    overlays.extend(state.menu_bar_overlays());
    overlays.extend(state.notice_overlays());
    overlays.extend(state.dock_overlays());
    overlays.extend(state.notification_center_backdrop());
    let on_top = OnTop {
        overlays: &overlays,
        sprites: &[],
        backdrop: None,
        windows: &floating,
        popups_of: &windows,
        without_top_panel: false,
    };
    let mut elements = switcher_front(state, renderer, output_geometry.loc, scale);
    elements.extend(state.desktop_front_elements(renderer, output_geometry.loc, scale));
    elements.extend(dock_front(state, renderer, glass.as_deref(), output_geometry.loc, scale));
    elements.extend(menu_bar_sliding(state, renderer, output_geometry, scale));
    elements.extend(floating_elements(state, renderer, output, glass, &under, &on_top));
    elements.extend(under);
    Ok(elements)
}

/// How tall the bands a window is cut into for its Genie are, about: thin enough that its
/// sides look curved.
const GENIE_BAND: f64 = 5.0;
/// Of a Genie's time, how much goes to bending the window toward the Dock before it is
/// drawn in.
const GENIE_BEND: f64 = 0.4;

/// The corners GTK's windows have in Nekoland's look, as its `--window-radius` says.
pub const WINDOW_RADIUS: i32 = crate::radius::WINDOW;
/// How far past a window not GTK's its glass shows, in physical pixels, as GTK's shows at its
/// edge at any scale.
const RIM: i32 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_sides_insets_four_strips_within_outer_rect() {
        let outer = Rectangle::new((10, 20).into(), (100, 60).into());
        assert_eq!(
            outline_sides(outer, 4),
            [
                Rectangle::new((10, 20).into(), (100, 4).into()),
                Rectangle::new((10, 76).into(), (100, 4).into()),
                Rectangle::new((10, 20).into(), (4, 60).into()),
                Rectangle::new((106, 20).into(), (4, 60).into()),
            ]
        );
    }

    #[test]
    fn zoomed_empty_scene_returns_empty() {
        assert!(zoomed(Vec::new(), Point::from((0, 0)), 1.0).is_empty());
        assert!(zoomed(Vec::new(), Point::from((100, 100)), 2.5).is_empty());
    }
}
