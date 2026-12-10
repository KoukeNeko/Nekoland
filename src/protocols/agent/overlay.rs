//! Per-window Agent cursor, click ripple, and target highlight ring drawn on the scene.

use std::time::{Duration, Instant};

use smithay::{
    backend::renderer::{
        element::{memory::MemoryRenderBufferRenderElement, Kind},
        gles::GlesRenderer,
    },
    desktop::Window,
    utils::{IsAlive, Logical, Point, Size},
};

use crate::{
    motion::Pose,
    privacy,
    render::SceneElement,
    text::{self, Picture},
    Nekoland,
};

const OVERLAY_HOLD: Duration = Duration::from_millis(2600);
const FADE_DURATION: f64 = 0.6;
const RING_DURATION: f64 = 0.35;
const RING_CANVAS: i32 = 36;
const CURSOR_HOTSPOT_X: f64 = 2.0;
const CURSOR_HOTSPOT_Y: f64 = 2.0;
const BORDER_PAD: i32 = 4;

pub(crate) struct TargetVisual {
    pub window: Window,
    pub label: String,
    pub cursor_local: Point<f64, Logical>,
    pub last_action: Instant,
    pub click_at: Option<(Point<f64, Logical>, Instant)>,
    border: Option<((i32, i32), Picture)>,
    cursor: Option<(String, Picture)>,
    ring: Option<Picture>,
}

impl TargetVisual {
    pub(crate) fn new(window: Window, cursor_local: Point<f64, Logical>, label: &str) -> Self {
        Self {
            window,
            label: label.to_string(),
            cursor_local,
            last_action: Instant::now(),
            click_at: None,
            border: None,
            cursor: None,
            ring: None,
        }
    }

    pub(crate) fn alpha(&self, animations: bool) -> f32 {
        let elapsed = self.last_action.elapsed();
        if elapsed >= OVERLAY_HOLD {
            return 0.0;
        }
        if !animations {
            return 1.0;
        }
        let fade_start = OVERLAY_HOLD.as_secs_f64() - FADE_DURATION;
        let secs = elapsed.as_secs_f64();
        if secs <= fade_start {
            1.0
        } else {
            ((OVERLAY_HOLD.as_secs_f64() - secs) / FADE_DURATION).clamp(0.0, 1.0) as f32
        }
    }

    pub(crate) fn is_animating(&self, animations: bool) -> bool {
        if !animations {
            return false;
        }
        let fade_start = OVERLAY_HOLD.as_secs_f64() - FADE_DURATION;
        self.last_action.elapsed().as_secs_f64() >= fade_start
            || self
                .click_at
                .is_some_and(|(_, at)| at.elapsed().as_secs_f64() < RING_DURATION)
    }
}

impl Nekoland {
    /// Renders the independent Agent border, click ring, and cursor directly above `window`
    /// in its scene layer so foreground human windows naturally occlude background targets.
    pub(crate) fn agent_window_elements(
        &self,
        renderer: &mut GlesRenderer,
        window: &Window,
        pose: Pose,
        output_loc: Point<i32, Logical>,
        scale: f64,
    ) -> Vec<SceneElement> {
        if !self.config.agent_visual_overlay || self.agent.paused {
            return Vec::new();
        }
        let Some(visual) = self.agent.visual_for(window) else {
            return Vec::new();
        };
        let fade = visual.alpha(self.config.animations) * pose.alpha;
        if fade <= 0.01 {
            return Vec::new();
        }

        let mut elements = Vec::new();
        let origin = pose.shown.loc - output_loc;

        // Front-to-back order: cursor on top, then click ripple, then border outline.
        if let Some((_, pic)) = &visual.cursor {
            let at = origin.to_f64() + visual.cursor_local - Point::from((CURSOR_HOTSPOT_X, CURSOR_HOTSPOT_Y));
            push_picture(&mut elements, renderer, at, scale, pic, fade);
        }
        if let (Some((click_pos, at_time)), Some(ring_pic)) = (visual.click_at, &visual.ring) {
            let t = at_time.elapsed().as_secs_f64() / RING_DURATION;
            if t < 1.0 {
                let ring_alpha = fade * (1.0 - t as f32);
                let half = f64::from(RING_CANVAS) / 2.0;
                let at = origin.to_f64() + click_pos - Point::from((half, half));
                push_picture(&mut elements, renderer, at, scale, ring_pic, ring_alpha);
            }
        }
        if let Some((_, border_pic)) = &visual.border {
            let at = Point::from((origin.x - BORDER_PAD, origin.y - BORDER_PAD)).to_f64();
            push_picture(&mut elements, renderer, at, scale, border_pic, fade);
        }
        elements
    }

    pub(crate) fn refresh_agent_visuals(&mut self) {
        let animations = self.config.animations;
        self.agent.visuals.retain(|v| v.window.alive() && v.alpha(animations) > 0.0);
        for visual in &mut self.agent.visuals {
            if visual
                .click_at
                .is_some_and(|(_, t)| t.elapsed().as_secs_f64() >= RING_DURATION)
            {
                visual.click_at = None;
            }
            let size = visual.window.geometry().size;
            let dims = (size.w, size.h);
            if dims.0 > 0 && dims.1 > 0 && visual.border.as_ref().is_none_or(|(d, _)| *d != dims) {
                if let Some(pic) = draw_border_picture(size) {
                    visual.border = Some((dims, pic));
                }
            }
            if visual.cursor.as_ref().is_none_or(|(l, _)| *l != visual.label) {
                if let Some(pic) = draw_cursor_picture(&visual.label) {
                    visual.cursor = Some((visual.label.clone(), pic));
                }
            }
            if visual.ring.is_none() {
                visual.ring = draw_ring_picture();
            }
        }
        if self.agent.visuals.iter().any(|v| v.is_animating(animations)) {
            if let Some(redraw) = &self.redraw {
                redraw.ping();
            }
        }
    }
}

fn push_picture(
    elements: &mut Vec<SceneElement>,
    renderer: &mut GlesRenderer,
    at: Point<f64, Logical>,
    scale: f64,
    pic: &Picture,
    alpha: f32,
) {
    if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        at.to_physical(scale),
        &pic.buffer,
        Some(alpha),
        None,
        None,
        Kind::Unspecified,
    ) {
        elements.push(SceneElement::Picture(elem));
    }
}

fn draw_border_picture(size: Size<i32, Logical>) -> Option<Picture> {
    let w = size.w + BORDER_PAD * 2;
    let h = size.h + BORDER_PAD * 2;
    let surface = text::canvas(w, h).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let (r, g, b) = privacy::AGENT;
    let radius = f64::from(crate::radius::WINDOW);
    text::rounded_rectangle(
        &cr,
        f64::from(BORDER_PAD) - 1.0,
        f64::from(BORDER_PAD) - 1.0,
        f64::from(size.w) + 2.0,
        f64::from(size.h) + 2.0,
        radius,
    );
    cr.set_source_rgba(r, g, b, 0.22);
    cr.set_line_width(5.0);
    let _ = cr.stroke_preserve();
    cr.set_source_rgba(r, g, b, 0.88);
    cr.set_line_width(2.0);
    let _ = cr.stroke();
    drop(cr);
    text::picture(surface)
}

fn draw_cursor_picture(label: &str) -> Option<Picture> {
    let tag = if label.is_empty() { "Agent" } else { label };
    let font_desc = pango::FontDescription::from_string("Ubuntu Sans Medium 9");
    let measure_surface = text::canvas(160, 40).ok()?;
    let measure_cr = cairo::Context::new(&measure_surface).ok()?;
    let layout = text::new_layout(&measure_cr);
    layout.set_font_description(Some(&font_desc));
    layout.set_text(tag);
    let (tw, th) = layout.pixel_size();
    drop(measure_cr);

    let pill_w = tw.min(110) + 12;
    let pill_h = (th + 6).max(18);
    let total_w = 18 + pill_w;
    let total_h = 18 + pill_h;
    let surface = text::canvas(total_w, total_h).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;

    // Crisp pointer arrow with tip at (CURSOR_HOTSPOT_X, CURSOR_HOTSPOT_Y).
    let (ox, oy) = (CURSOR_HOTSPOT_X, CURSOR_HOTSPOT_Y);
    cr.move_to(ox, oy);
    cr.line_to(ox, oy + 15.0);
    cr.line_to(ox + 4.2, oy + 11.4);
    cr.line_to(ox + 7.2, oy + 16.5);
    cr.line_to(ox + 9.4, oy + 15.3);
    cr.line_to(ox + 6.4, oy + 10.2);
    cr.line_to(ox + 11.2, oy + 10.0);
    cr.close_path();
    let (r, g, b) = privacy::AGENT;
    cr.set_source_rgba(r, g, b, 0.96);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
    cr.set_line_width(1.4);
    let _ = cr.stroke();

    // Agent badge pill beside the cursor.
    let (px, py) = (14.0, 14.0);
    text::rounded_rectangle(&cr, px, py, f64::from(pill_w), f64::from(pill_h), f64::from(pill_h) / 2.0);
    cr.set_source_rgba(0.06, 0.11, 0.14, 0.86);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(r, g, b, 0.85);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    let text_layout = text::new_layout(&cr);
    text_layout.set_font_description(Some(&font_desc));
    text_layout.set_ellipsize(pango::EllipsizeMode::End);
    text_layout.set_width((pill_w - 10) * pango::SCALE);
    text_layout.set_text(tag);
    cr.move_to(px + 6.0, py + f64::from(pill_h - th) / 2.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    pangocairo::functions::show_layout(&cr, &text_layout);
    drop(cr);
    text::picture(surface)
}

fn draw_ring_picture() -> Option<Picture> {
    let surface = text::canvas(RING_CANVAS, RING_CANVAS).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let c = f64::from(RING_CANVAS) / 2.0;
    let (r, g, b) = privacy::AGENT;
    cr.arc(c, c, c - 4.0, 0.0, std::f64::consts::TAU);
    cr.set_source_rgba(r, g, b, 0.25);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(r, g, b, 0.95);
    cr.set_line_width(2.0);
    let _ = cr.stroke();
    drop(cr);
    text::picture(surface)
}
