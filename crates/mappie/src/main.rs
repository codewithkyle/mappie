mod app;
mod browser;
mod doors;
mod export;
mod help;
mod inspector;
mod lights;
mod objects;
mod panels;
mod pick;
mod room;
mod scatter;
mod select;
mod terrain;
mod theme;
mod thumbs;
#[cfg(test)]
mod ui_tests;
mod viewport;

use std::path::PathBuf;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(about = "Mappie map editor")]
pub struct Args {
    /// Map to open (.mappie or .dungeondraft_map).
    pub map: Option<PathBuf>,
    /// Dungeondraft's built-in assets.
    #[arg(long, default_value = "dd/Dungeondraft.pck")]
    pub dd: PathBuf,
    /// Folders containing .dungeondraft_pack files.
    #[arg(long, default_value = "samples")]
    pub packs: Vec<PathBuf>,
}

fn main() -> eframe::Result {
    let args = Args::parse();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Mappie")
            .with_inner_size([1400.0, 900.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Mappie",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, args)))),
    )
}
