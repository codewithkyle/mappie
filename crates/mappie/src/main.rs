// A release build on Windows has no black console window behind it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assistant;
mod assistant_setup;
mod brand;
mod browser;
mod brush;
mod caves;
mod doors;
mod endless;
mod export;
mod help;
mod inspector;
mod keys;
mod levels;
mod lights;
mod line;
mod new_map;
mod objects;
mod packs;
mod panels;
mod paths;
mod patterns;
mod pick;
mod picker;
mod place;
mod polygon;
mod prefabs;
mod resize;
mod roofs;
mod room;
mod scatter;
mod select;
mod settings;
mod smoke;
mod terrain;
mod theme;
mod thumbs;
mod tint;
mod tools;
#[cfg(test)]
mod ui_tests;
mod viewport;
mod walls;
mod water;

use std::path::PathBuf;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(about = "Mappie map editor")]
pub struct Args {
    /// Map to open (.mappie or .dungeondraft_map).
    pub map: Option<PathBuf>,
    /// Dungeondraft's own assets (Dungeondraft.pck), on for this run as well
    /// as the packs turned on in the app.
    #[arg(long)]
    pub dd: Option<PathBuf>,
    /// Folders of .dungeondraft_pack files to use this run, as well as the
    /// ones added in the app.
    #[arg(long)]
    pub packs: Vec<PathBuf>,
    /// Where to keep settings, instead of the usual place.
    #[arg(long)]
    pub settings: Option<PathBuf>,
}

fn main() -> eframe::Result {
    let args = Args::parse();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Mappie")
            .with_icon(brand::icon())
            .with_inner_size([1400.0, 900.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Mappie",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, args)))),
    )
}
