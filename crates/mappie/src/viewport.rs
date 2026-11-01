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
        }
    }
}

impl Viewport {
    /// Draws the map into the remaining space and handles pan/zoom input.
    pub fn ui(&mut self, ui: &mut egui::Ui, world_size: Vec2, options: ViewOptions) {
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let viewport_px = Vec2::new(rect.width(), rect.height()) * ppp;
        let to_px = |p: egui::Pos2| Vec2::new(p.x - rect.min.x, p.y - rect.min.y) * ppp;

        if self.fit_pending && viewport_px.min_element() > 0.0 {
            self.camera = Camera::fit(world_size, viewport_px);
            self.fit_pending = false;
        }

        if response.dragged_by(egui::PointerButton::Primary)
            || response.dragged_by(egui::PointerButton::Middle)
        {
            let d = response.drag_delta();
            self.camera.center -= Vec2::new(d.x, d.y) * ppp / self.camera.zoom;
        }

        self.cursor_world = None;
        if let Some(hover) = response.hover_pos() {
            let cursor = to_px(hover);
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let factor = (scroll * 0.002).exp() * pinch;
            if factor != 1.0 {
                self.camera.zoom_at(factor, cursor, viewport_px);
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
