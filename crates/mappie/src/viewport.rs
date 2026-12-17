//! The map view: camera controls plus the egui <-> renderer bridge.

use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};
use glam::{UVec2, Vec2};
use mappie_render::{Camera, Renderer, ViewOptions};

pub struct Viewport {
    pub camera: Camera,
    /// Re-frame the map on the next frame (after load, or on request).
    pub fit_pending: bool,
    /// World position under the cursor, if hovering.
    pub cursor_world: Option<Vec2>,
    /// The view is being panned (or Space is held for it), so tools should
    /// ignore the primary button.
    pub panning: bool,
    /// Where the map was drawn last frame.
    pub last_view: Option<View>,
    /// The map is framed to fit and hasn't been panned or zoomed since.
    fitted: bool,
}

/// Where the map is on screen this frame.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub rect: egui::Rect,
    camera: Camera,
    ppp: f32,
}

impl View {
    fn viewport_px(self) -> Vec2 {
        Vec2::new(self.rect.width(), self.rect.height()) * self.ppp
    }

    pub fn to_world(self, p: egui::Pos2) -> Vec2 {
        let px = Vec2::new(p.x - self.rect.min.x, p.y - self.rect.min.y) * self.ppp;
        self.camera.screen_to_world(px, self.viewport_px())
    }

    pub fn to_screen(self, w: Vec2) -> egui::Pos2 {
        let px = self.camera.world_to_screen(w, self.viewport_px()) / self.ppp;
        self.rect.min + egui::vec2(px.x, px.y)
    }

    /// World units per UI point, for sizing things in screen terms.
    pub fn world_per_point(self) -> f32 {
        self.ppp / self.camera.zoom
    }
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            camera: Camera {
                center: Vec2::ZERO,
                zoom: 0.1,
            },
            fit_pending: true,
            cursor_world: None,
            panning: false,
            last_view: None,
            fitted: false,
        }
    }
}

impl Viewport {
    /// Zooms in or out about the middle of the view.
    pub fn zoom_by(&mut self, factor: f32) {
        self.camera.zoom = (self.camera.zoom * factor).clamp(1e-3, 64.0);
        self.fitted = false;
    }

    /// Moves the view with a pointer that went `d` points.
    fn pan(&mut self, d: egui::Vec2, ppp: f32) {
        self.camera.center -= Vec2::new(d.x, d.y) * ppp / self.camera.zoom;
        self.fitted = false;
    }

    /// Zooms about `cursor` (in pixels from the view's corner) as the wheel
    /// or a pinch says to. Returns whether either did.
    fn wheel(&mut self, ctx: &egui::Context, cursor: Vec2, viewport_px: Vec2) -> bool {
        let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = (scroll * 0.002).exp() * pinch;
        if factor == 1.0 {
            return false;
        }
        self.camera.zoom_at(factor, cursor, viewport_px);
        self.fitted = false;
        true
    }

    /// Pans and zooms the map behind a dialog, through the backdrop that
    /// keeps everything else from being used. Any button drags it, as
    /// there's nothing else to do with it there.
    pub fn behind_dialog(&mut self, backdrop: &egui::Response) {
        let Some(view) = self.last_view else { return };
        let ctx = &backdrop.ctx;
        let pressed = ctx.input(|i| i.pointer.press_origin());
        let pan = pressed.is_some_and(|p| view.rect.contains(p))
            && (backdrop.dragged_by(egui::PointerButton::Primary)
                || backdrop.dragged_by(egui::PointerButton::Middle));
        let mut moved = false;
        if pan {
            self.pan(backdrop.drag_delta(), view.ppp);
            moved = backdrop.drag_delta() != egui::Vec2::ZERO;
        }
        let over = backdrop.hover_pos().filter(|p| view.rect.contains(*p));
        if let Some(p) = over {
            let cursor = Vec2::new(p.x - view.rect.min.x, p.y - view.rect.min.y) * view.ppp;
            moved |= self.wheel(ctx, cursor, view.viewport_px());
        }
        if pan {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if over.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        // The map was drawn before the dialog was.
        if moved {
            ctx.request_repaint();
        }
    }

    /// Draws the map into the remaining space and handles pan/zoom input:
    /// middle-drag or Space+drag pans, the wheel zooms unless `wheel_zooms`
    /// is off (a tool is using it).
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        world_size: Vec2,
        options: ViewOptions,
        wheel_zooms: bool,
    ) -> (egui::Response, View) {
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let viewport_px = Vec2::new(rect.width(), rect.height()) * ppp;
        let to_px = |p: egui::Pos2| Vec2::new(p.x - rect.min.x, p.y - rect.min.y) * ppp;

        // Panels opening beside the map shouldn't move it: a fitted map stays
        // fitted, and one the user has framed stays where it is on screen.
        if let Some(last) = self.last_view.filter(|v| v.rect != rect) {
            if self.fitted {
                self.fit_pending = true;
            } else {
                let moved = rect.center() - last.rect.center();
                self.camera.center += Vec2::new(moved.x, moved.y) * ppp / self.camera.zoom;
            }
        }
        if self.fit_pending && viewport_px.min_element() > 0.0 {
            self.camera = Camera::fit(world_size, viewport_px);
            self.fit_pending = false;
            self.fitted = true;
        }

        let space = ui.input(|i| i.key_down(egui::Key::Space)) && !ui.egui_wants_keyboard_input();
        let pan = response.dragged_by(egui::PointerButton::Middle)
            || (space && response.dragged_by(egui::PointerButton::Primary));
        if pan {
            self.pan(response.drag_delta(), ppp);
        }
        self.panning = pan || (space && response.hovered());
        if self.panning {
            ui.ctx().set_cursor_icon(if pan {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }

        self.cursor_world = None;
        if let Some(hover) = response.hover_pos() {
            let cursor = to_px(hover);
            if wheel_zooms {
                self.wheel(ui.ctx(), cursor, viewport_px);
            }
            self.cursor_world = Some(self.camera.screen_to_world(cursor, viewport_px));
        }

        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            rect,
            MapCallback {
                camera: self.camera,
                viewport_px: viewport_px.round().as_uvec2(),
                options,
            },
        ));
        let view = View {
            rect,
            camera: self.camera,
            ppp,
        };
        self.last_view = Some(view);
        (response, view)
    }
}

struct MapCallback {
    camera: Camera,
    viewport_px: UVec2,
    options: ViewOptions,
}

impl egui_wgpu::CallbackTrait for MapCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(renderer) = resources.get_mut::<Renderer>() {
            renderer.render(
                device,
                queue,
                encoder,
                &self.camera,
                self.viewport_px,
                &self.options,
            );
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(renderer) = resources.get::<Renderer>() {
            renderer.blit(pass);
        }
    }
}
