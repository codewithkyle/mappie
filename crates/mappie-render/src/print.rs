//! Pictures of a level for printing ([`mappie_doc::print`]): without
//! what doesn't print well, on white where nothing's drawn.

use glam::UVec2;
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::Document;
use mappie_doc::print::{above_ground, printable, save_ink};

use crate::backdrop::Picture;
use crate::{Camera, Renderer, ViewOptions};

/// What a printed picture shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub pixels_per_cell: u32,
    pub grid: bool,
    /// Lit as the map is, rather than flat.
    pub lighting: bool,
    /// Shows the lower levels where this one is empty, blurred this much
    /// in cells.
    pub below: Option<f32>,
    /// Prints the ground light ([`save_ink`]).
    pub ink_saver: bool,
}

impl Renderer {
    /// `doc`'s level `level` for printing, in colour still
    /// ([`mappie_doc::print::grey`] makes it grey). The level is loaded and
    /// lit as it was afterwards, but the one [`Renderer::load_below`]
    /// loaded isn't.
    pub fn print(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        options: &Options,
    ) -> Result<RgbaImage, String> {
        let background = self.background;
        let printed = self.print_pictures(device, queue, doc, level, assets, options);
        self.background = background;
        // Even if that failed, as something else may be showing it.
        self.load_level(device, queue, doc, level, assets);
        printed
    }

    /// [`Renderer::print`], leaving the background and what's loaded as
    /// they come.
    fn print_pictures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        options: &Options,
    ) -> Result<RgbaImage, String> {
        let grid = &doc.grid;
        let ppc = options.pixels_per_cell.max(1);
        let camera = Camera {
            center: grid.world_size() * 0.5,
            zoom: ppc as f32 / grid.cell_size,
        };
        let size = UVec2::new(grid.width, grid.height) * ppc;
        let view = ViewOptions {
            show_grid: options.grid,
            show_lighting: options.lighting,
            // Water and swaying things at rest.
            time: 0.0,
            show_below: false,
            lower_blur: None,
        };
        let printed = printable(doc, options.lighting);
        self.load_level(device, queue, &printed, level, assets);
        // Where the level is empty and nothing's under it, it's paper.
        self.background = wgpu::Color::WHITE;
        let picture = self.picture(
            device,
            queue,
            &Picture {
                doc: &printed,
                level,
                assets,
                camera,
                size,
                options: view,
                tabletop: None,
                below: options.below,
            },
        )?;
        if !options.ink_saver {
            return Ok(picture);
        }
        // What stands on the ground, over white paper, lit as the rest.
        let above = above_ground(doc, options.lighting);
        self.load_level(device, queue, &above, level, assets);
        let bare = self.picture(
            device,
            queue,
            &Picture {
                doc: &above,
                level,
                assets,
                camera,
                size,
                options: view,
                tabletop: None,
                below: None,
            },
        )?;
        let mut picture = picture;
        save_ink(&mut picture, &bare);
        Ok(picture)
    }
}
