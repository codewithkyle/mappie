//! Prefabs: pieces of maps kept to place again and again, on any map.
//!
//! The library is a folder of `.mappie_prefab` files, one per prefab, and
//! its subfolders are the categories. They're plain files, so they can be
//! backed up, synced or shared like any others. A placed prefab is a plain
//! copy: changing it on the map doesn't change the prefab.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, Color32, Rect};
use eframe::egui_wgpu::RenderState;
use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::clip::{Clip, PREFAB_EXTENSION, Prefab};
use mappie_doc::edit::{Element, Kind};
use mappie_doc::{Color, Document, DropShadow};
use mappie_render::{Camera, Renderer, ViewOptions};

use crate::browser::{self, GAP};
use crate::pick::{Shape, Sprites};
use crate::place::Placer;
use crate::select::{Changed, Target};
use crate::theme::{self, icon};
use crate::thumbs::Thumbnails;
use crate::tools::ToolState;
use crate::viewport::View;

/// Prefab pictures are at most this many pixels a side.
pub const THUMBNAIL_SIZE: f32 = 256.0;

/// A prefab in the library.
pub struct Entry {
    pub path: PathBuf,
    pub prefab: Arc<Prefab>,
    /// The subfolders it's in, `/` between them; empty at the top.
    pub folder: String,
    /// Its picture, decoded, until it's made a texture.
    image: Option<egui::ColorImage>,
    texture: Option<egui::TextureHandle>,
    /// Lowercase name, folder and the names of the assets in it, for searching.
    hay: String,
}

impl Entry {
    fn new(root: &Path, path: PathBuf, prefab: Prefab) -> Self {
        let folder = path
            .parent()
            .and_then(|p| p.strip_prefix(root).ok())
            .map(|p| {
                p.components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        let assets: Vec<String> = prefab
            .clip
            .elements
            .assets()
            .into_iter()
            .map(asset_name)
            .collect();
        let packs: Vec<&str> = prefab.clip.packs.iter().map(|p| p.name.as_str()).collect();
        let hay = format!(
            "{} {} {} {}",
            prefab.name,
            folder,
            assets.join(" "),
            packs.join(" ")
        )
        .to_lowercase();
        let image = decode(&prefab.thumbnail);
        Self {
            path,
            prefab: Arc::new(prefab),
            folder,
            image,
            texture: None,
            hay,
        }
    }

    pub fn name(&self) -> &str {
        &self.prefab.name
    }

    /// Its picture, made into a texture the first time it's wanted.
    fn texture(&mut self, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        if let Some(image) = self.image.take() {
            let name = self.path.to_string_lossy();
            self.texture = Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR));
        }
        self.texture.as_ref()
    }
}

/// An asset's file name as a person would say it.
fn asset_name(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.')
        .map_or(file, |(stem, _)| stem)
        .replace(['_', '-'], " ")
}

fn decode(png: &[u8]) -> Option<egui::ColorImage> {
    if png.is_empty() {
        return None;
    }
    let image = image::load_from_memory(png).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &image))
}

/// Every prefab in a folder and its subfolders.
pub struct Library {
    pub root: PathBuf,
    /// By folder, then name.
    pub entries: Vec<Entry>,
    /// Every subfolder, even empty ones, `/` between their parts.
    pub folders: Vec<String>,
    /// Files that couldn't be read.
    pub errors: Vec<String>,
}

impl Library {
    /// Reads every prefab under `root`. A folder that isn't there yet is an
    /// empty library.
    pub fn scan(root: &Path) -> Self {
        let mut library = Self {
            root: root.to_owned(),
            entries: Vec::new(),
            folders: Vec::new(),
            errors: Vec::new(),
        };
        let mut pending = vec![root.to_owned()];
        while let Some(dir) = pending.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in read.flatten() {
                let path = item.path();
                if path.is_dir() {
                    if let Ok(rel) = path.strip_prefix(root) {
                        library
                            .folders
                            .push(rel.to_string_lossy().replace('\\', "/"));
                    }
                    pending.push(path);
                } else if path.extension().is_some_and(|e| e == PREFAB_EXTENSION) {
                    match std::fs::read(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|b| Prefab::from_json(&b).map_err(|e| e.to_string()))
                    {
                        Ok(prefab) => library.entries.push(Entry::new(root, path, prefab)),
                        Err(e) => library.errors.push(format!("{}: {e}", path.display())),
                    }
                }
            }
        }
        library.entries.sort_by_cached_key(|e| {
            (
                e.folder.to_lowercase(),
                e.prefab.name.to_lowercase(),
                e.path.clone(),
            )
        });
        library.folders.sort_by_key(|f| f.to_lowercase());
        library
    }

    pub fn find(&self, path: &Path) -> Option<&Entry> {
        self.entries.iter().find(|e| e.path == path)
    }

    /// Entries with every word of `query`, in `folder` (or a folder inside
    /// it) if given.
    fn search(&self, query: &str, folder: Option<&str>) -> Vec<usize> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let in_folder = |e: &Entry| match folder {
            None => true,
            Some(f) => e.folder == f || e.folder.starts_with(&format!("{f}/")),
        };
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| in_folder(e) && words.iter().all(|w| e.hay.contains(w.as_str())))
            .map(|(i, _)| i)
            .collect()
    }
}

/// `name` made safe as a file name: no folder separators or characters
/// Windows refuses.
fn file_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ']).to_owned();
    if cleaned.is_empty() {
        "Prefab".to_owned()
    } else {
        cleaned
    }
}

/// `folder` as path parts under the library, without anything that would
/// leave it.
fn folder_parts(folder: &str) -> Vec<String> {
    folder
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
        .map(file_name)
        .collect()
}

/// `folder` tidied the way it'll be saved, e.g. `Furniture/Taverns`.
pub fn tidy_folder(folder: &str) -> String {
    folder_parts(folder).join("/")
}

/// Where a prefab called `name` in `folder` is kept.
pub fn file_for(root: &Path, folder: &str, name: &str) -> PathBuf {
    let mut path = root.to_owned();
    path.extend(folder_parts(folder));
    path.join(format!("{}.{PREFAB_EXTENSION}", file_name(name)))
}

/// Writes `prefab` to `path`, whole or not at all, making folders as needed.
pub fn write(path: &Path, prefab: &Prefab) -> std::io::Result<()> {
    mappie_doc::write_atomically(path, &prefab.to_json())
}

/// Gives the prefab at `path` a new name, which renames its file. Returns
/// where it went.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut prefab = Prefab::from_json(&bytes).map_err(|e| e.to_string())?;
    prefab.name = name.trim().to_owned();
    let folder = path.parent().unwrap_or(Path::new(""));
    let to = folder.join(format!("{}.{PREFAB_EXTENSION}", file_name(name)));
    if to != path && to.exists() {
        return Err(format!(
            "There's already a prefab called {} there.",
            name.trim()
        ));
    }
    write(&to, &prefab).map_err(|e| e.to_string())?;
    if to != path {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(to)
}

/// Moves the prefab at `path` into `folder` of the library at `root`.
pub fn move_to(root: &Path, path: &Path, folder: &str) -> Result<PathBuf, String> {
    let mut to = root.to_owned();
    to.extend(folder_parts(folder));
    let to = to.join(path.file_name().unwrap_or_default());
    if to == path {
        return Ok(to);
    }
    if to.exists() {
        return Err("There's already a prefab with that name in that folder.".to_owned());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::rename(path, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

/// Opens the file manager at `path`: the folder itself, or the folder a
/// file is in, with the file picked where that's possible.
pub fn reveal(path: &Path) {
    let folder = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let _ = std::fs::create_dir_all(folder);
    let result = if cfg!(windows) {
        if path.is_dir() {
            std::process::Command::new("explorer").arg(folder).spawn()
        } else {
            std::process::Command::new("explorer")
                .arg(format!("/select,{}", path.display()))
                .spawn()
        }
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
    } else {
        std::process::Command::new("xdg-open").arg(folder).spawn()
    };
    drop(result);
}

/// What became of the packs a prefab or paste uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackState {
    Loaded,
    /// Found, but turned off.
    Off,
    /// Not in any pack folder Mappie knows about.
    Missing,
}

/// Something the user asked of the library that the app has to do.
pub enum Action {
    Chose(PathBuf),
    Rename(PathBuf, String),
    Move(PathBuf, String),
    Delete(PathBuf),
    Reveal(PathBuf),
    Refresh,
    ChangeFolder,
    TurnOn(Vec<String>),
}

/// A question about one prefab, asked in a small window.
enum Question {
    Rename { path: PathBuf, name: String },
    Move { path: PathBuf, folder: String },
    Delete { path: PathBuf, name: String },
}

/// The prefab tool: find a prefab, then click the map to place it.
#[derive(Default)]
pub struct PrefabTool {
    query: String,
    /// Only show this folder (and the ones in it).
    folder: Option<String>,
    /// What clicking the map places.
    pub chosen: Option<PathBuf>,
    pub placer: Placer,
    question: Option<Question>,
    /// The folder last saved into, offered next time.
    pub last_folder: String,
}

impl ToolState for PrefabTool {
    /// A click puts a prefab down, whole.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {}

    fn forget_level(&mut self) {}

    /// Prefabs are kept in their own folder, not in the packs.
    fn assets_changed(&mut self, _: &AssetLibrary) {}
}

impl PrefabTool {
    /// Whether a question about a prefab is showing, so the map shouldn't react.
    pub fn is_asking(&self) -> bool {
        self.question.is_some()
    }

    /// The prefab chosen, if it's still in the library.
    pub fn chosen<'a>(&self, library: Option<&'a Library>) -> Option<&'a Entry> {
        library?.find(self.chosen.as_deref()?)
    }

    /// Takes Ctrl/Alt wheel notches for the prefab about to be placed.
    pub fn claim_wheel(&mut self, ui: &egui::Ui, library: Option<&Library>) -> bool {
        self.chosen(library).is_some() && self.placer.claim_wheel(ui)
    }

    /// The library: search, folders and pictures.
    pub fn assets_ui(
        &mut self,
        ui: &mut egui::Ui,
        library: Option<&mut Library>,
        loading: bool,
    ) -> Option<Action> {
        let mut action = None;
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text(format!(
                    "{} Search names, folders, assets",
                    icon::MAGNIFYING_GLASS
                ))
                .desired_width(f32::INFINITY),
        );
        let Some(library) = library else {
            if loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading prefabs…");
                });
            } else {
                ui.weak("There's nowhere to keep prefabs. Choose a folder in Properties.");
            }
            return None;
        };
        self.folder.take_if(|f| !library.folders.contains(f));
        let folder_name = |f: &Option<String>| match f {
            None => "All folders".to_owned(),
            Some(f) => f.replace('/', " › "),
        };
        egui::ComboBox::from_id_salt("prefab folder")
            .width(ui.available_width())
            .selected_text(format!("{} {}", icon::FOLDER, folder_name(&self.folder)))
            .height(400.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.folder, None, "All folders");
                for f in &library.folders {
                    let name = folder_name(&Some(f.clone()));
                    ui.selectable_value(&mut self.folder, Some(f.clone()), name);
                }
            });
        let matches = library.search(&self.query, self.folder.as_deref());
        ui.horizontal(|ui| {
            ui.weak(match matches.len() {
                1 => "1 prefab".to_owned(),
                n => format!("{n} prefabs"),
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon_button(ui, icon::ARROWS_CLOCKWISE, false, !loading, "Refresh")
                    .on_hover_text("Read the prefab folder again")
                    .clicked()
                {
                    action = Some(Action::Refresh);
                }
                if loading {
                    ui.spinner();
                }
            });
        });
        if library.entries.is_empty() {
            ui.add_space(8.0);
            ui.weak(
                "No prefabs yet. Select pieces on the map, then choose Save Selection as \
                 Prefab from the Edit menu.",
            );
            return action;
        }
        let ctx = ui.ctx().clone();
        let columns = browser::columns(ui);
        let scroll = egui::ScrollArea::vertical()
            .id_salt("prefabs")
            .auto_shrink([false, false]);
        browser::grid(ui, scroll, &matches, columns, |ui, &i| {
            let entry = &mut library.entries[i];
            let on = self.chosen.as_ref() == Some(&entry.path);
            let name = entry.prefab.name.clone();
            let texture = entry.texture(&ctx).cloned();
            let response = image_cell(ui, texture.as_ref(), &name, on);
            let entry = &library.entries[i];
            let picture = browser::Picture::Texture(texture.as_ref());
            browser::peek(ui, &response, picture, |ui| {
                ui.strong(&name);
                if !entry.folder.is_empty() {
                    ui.label(entry.folder.replace('/', " › "));
                }
                ui.label(contents(&entry.prefab.clip));
                for pack in &entry.prefab.clip.packs {
                    ui.weak(format!("{} {}", icon::PACKAGE, pack.name));
                }
            });
            if response.clicked() {
                action = Some(Action::Chose(entry.path.clone()));
            }
            response.context_menu(|ui| {
                if ui
                    .button(format!("{} Rename…", icon::PENCIL_SIMPLE))
                    .clicked()
                {
                    self.question = Some(Question::Rename {
                        path: entry.path.clone(),
                        name: name.clone(),
                    });
                }
                if ui
                    .button(format!("{} Move to Folder…", icon::FOLDER))
                    .clicked()
                {
                    self.question = Some(Question::Move {
                        path: entry.path.clone(),
                        folder: entry.folder.clone(),
                    });
                }
                if ui
                    .button(format!("{} Show in File Manager", icon::FOLDER_OPEN))
                    .clicked()
                {
                    action = Some(Action::Reveal(entry.path.clone()));
                }
                ui.separator();
                if ui.button(format!("{} Delete…", icon::TRASH)).clicked() {
                    self.question = Some(Question::Delete {
                        path: entry.path.clone(),
                        name: name.clone(),
                    });
                }
            });
        });
        if let Some(asked) = self.question_ui(ui.ctx(), &library.folders) {
            action = Some(asked);
        }
        action
    }

    /// Asks to rename, move or delete a prefab. Returns what to do once
    /// it's answered.
    fn question_ui(&mut self, ctx: &egui::Context, folders: &[String]) -> Option<Action> {
        let question = self.question.as_mut()?;
        let mut answer = None;
        let mut done = false;
        egui::Modal::new(egui::Id::unique("prefab question")).show(ctx, |ui| {
            ui.set_width(340.0);
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            match question {
                Question::Rename { path, name } => {
                    ui.heading("Rename Prefab");
                    let edit =
                        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    edit.request_focus();
                    let ok = !name.trim().is_empty();
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(ok, egui::Button::new("Rename")).clicked()
                            || (ok && enter)
                        {
                            answer = Some(Action::Rename(path.clone(), name.trim().to_owned()));
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
                Question::Move { path, folder } => {
                    ui.heading("Move to Folder");
                    folder_ui(ui, folder, folders);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Move").clicked() || enter {
                            answer = Some(Action::Move(path.clone(), tidy_folder(folder)));
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
                Question::Delete { path, name } => {
                    ui.heading("Delete Prefab");
                    ui.label(format!("Delete {name}? This can't be undone."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Delete").clicked() {
                            answer = Some(Action::Delete(path.clone()));
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
            }
            done |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if done || answer.is_some() {
            self.question = None;
        }
        answer
    }

    /// The prefab about to be placed, the packs it needs, how it'll be
    /// placed, and where the library is.
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        library: Option<&Library>,
        root: Option<&Path>,
        pack_state: impl Fn(&str) -> PackState,
    ) -> Option<Action> {
        let mut action = None;
        theme::section(ui, "Placing");
        match self.chosen(library) {
            Some(entry) => {
                ui.strong(entry.name());
                if !entry.folder.is_empty() {
                    ui.small(entry.folder.replace('/', " › "));
                }
                ui.label(contents(&entry.prefab.clip));
                action = packs_ui(ui, &entry.prefab.clip, pack_state);
            }
            None => {
                ui.weak("Nothing yet. Choose a prefab from the list.");
            }
        }
        placer_ui(ui, &mut self.placer);

        // Where prefabs are kept is set once, if ever.
        let note = if root.is_some() { "" } else { "no folder" };
        theme::fold(ui, LIBRARY, note, root.is_none(), |ui| {
            match root {
                Some(root) => {
                    ui.add(
                        egui::Label::new(egui::RichText::new(root.display().to_string()).small())
                            .truncate(),
                    )
                    .on_hover_text(root.display().to_string());
                }
                None => {
                    ui.weak("No folder chosen.");
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Change Folder…").clicked() {
                    action = Some(Action::ChangeFolder);
                }
                if let Some(root) = root
                    && ui.button("Open").clicked()
                {
                    action = Some(Action::Reveal(root.to_owned()));
                }
            });
        });
        action
    }

    /// Handles input over the map: shows the chosen prefab under the
    /// pointer and places a copy with each click.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        library: Option<&Library>,
        thumbs: &mut Thumbnails,
    ) -> Changed {
        let Some(entry) = self.chosen(library) else {
            return Changed::default();
        };
        let clip = &entry.prefab.clip;
        let cell = t.doc.grid.cell_size;
        match self
            .placer
            .ui(ui, response, view, panning, clip, cell, thumbs)
        {
            Some(place) => crate::place::paste(t, clip, &place, "Place prefab"),
            None => Changed::default(),
        }
    }
}

/// The group that folds away under the prefab tool's settings.
pub const LIBRARY: &str = "Prefab library";

/// Scale, turn and snapping for placing a paste or prefab.
pub fn placer_ui(ui: &mut egui::Ui, placer: &mut Placer) {
    theme::form(ui, "placing options", |ui| {
        ui.label("Scale");
        ui.add(
            egui::Slider::new(&mut placer.scale, 0.1..=8.0)
                .logarithmic(true)
                .max_decimals(2),
        );
        ui.end_row();
        ui.label("Rotation");
        let mut degrees = placer.rotation.to_degrees();
        if ui
            .add(
                egui::DragValue::new(&mut degrees)
                    .range(-theme::FAR..=theme::FAR)
                    .suffix("°")
                    .speed(1.0),
            )
            .changed()
        {
            placer.rotation = degrees.rem_euclid(360.0).to_radians();
        }
        ui.end_row();
    });
    ui.checkbox(&mut placer.snap, "Snap").on_hover_text(
        "Snap to half cells, or whole cells when there's floor in it, so its tiles stay on \
         the grid. Hold Ctrl while moving to invert.",
    );
}

/// The packs `clip` uses and whether they're there, with a button to turn
/// on any that are off.
pub fn packs_ui(
    ui: &mut egui::Ui,
    clip: &Clip,
    pack_state: impl Fn(&str) -> PackState,
) -> Option<Action> {
    if clip.packs.is_empty() {
        return None;
    }
    let warn = ui.visuals().warn_fg_color;
    let mut off = Vec::new();
    ui.add_space(4.0);
    for pack in &clip.packs {
        match pack_state(&pack.id) {
            PackState::Loaded => {
                ui.label(format!("{} {}", icon::PACKAGE, pack.name));
            }
            PackState::Off => {
                off.push(pack.id.clone());
                ui.colored_label(warn, format!("{} {} (off)", icon::WARNING, pack.name));
            }
            PackState::Missing => {
                ui.colored_label(
                    warn,
                    format!("{} {} (not installed)", icon::WARNING, pack.name),
                )
                .on_hover_text(
                    "None of the pack folders Mappie knows about has this pack, so what comes \
                     from it shows as missing. Add its folder in File > Asset Packs.",
                );
            }
        }
    }
    (!off.is_empty() && ui.button("Turn On Packs").clicked()).then_some(Action::TurnOn(off))
}

/// A text box for a folder in the library, with the folders already there
/// offered in a menu beside it.
fn folder_ui(ui: &mut egui::Ui, folder: &mut String, folders: &[String]) {
    ui.horizontal(|ui| {
        let width = ui.available_width() - 32.0;
        ui.add(
            egui::TextEdit::singleline(folder)
                .hint_text("Top level, or e.g. Furniture/Taverns")
                .desired_width(width),
        );
        ui.add_enabled_ui(!folders.is_empty(), |ui| {
            ui.menu_button(icon::CARET_DOWN, |ui| {
                ui.set_min_width(200.0);
                if ui.button("Top level").clicked() {
                    folder.clear();
                }
                for f in folders {
                    if ui.button(f.replace('/', " › ")).clicked() {
                        *folder = f.clone();
                    }
                }
            })
            .response
            .on_hover_text("Folders already in the library");
        });
    });
}

/// What's in a clip, e.g. "3 objects, 1 light".
pub fn contents(clip: &Clip) -> String {
    let parts: Vec<String> = Kind::ALL
        .iter()
        .filter_map(|&k| {
            let n = clip.elements.count(k);
            (n > 0).then(|| format!("{n} {}{}", k.name(), if n == 1 { "" } else { "s" }))
        })
        .collect();
    parts.join(", ")
}

/// A cell in the library's grid: the prefab's picture, or its initial
/// while it has none.
fn image_cell(
    ui: &mut egui::Ui,
    texture: Option<&egui::TextureHandle>,
    name: &str,
    on: bool,
) -> egui::Response {
    let response = browser::cell_response(ui);
    let rect = response.rect;
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    let fill = if on {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.extreme_bg_color
    };
    painter.rect_filled(rect, 3.0, fill);
    let inner = rect.shrink(4.0);
    match texture {
        Some(texture) => {
            let size = texture.size_vec2();
            let fit = (inner.width() / size.x).min(inner.height() / size.y);
            painter.image(
                texture.id(),
                Rect::from_center_size(inner.center(), size * fit),
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.text(
                inner.center(),
                egui::Align2::CENTER_CENTER,
                icon::PUZZLE_PIECE,
                egui::FontId::proportional(24.0),
                visuals.weak_text_color(),
            );
        }
    }
    // The name along the bottom, so cells without pictures can be told apart.
    let label = egui::WidgetText::from(name).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        rect.width() - 2.0 * GAP,
        egui::TextStyle::Small,
    );
    let band = Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - label.size().y - 2.0),
        rect.max,
    );
    painter.rect_filled(band, 0.0, Color32::from_black_alpha(150));
    painter.galley(
        egui::pos2(rect.center().x - label.size().x * 0.5, band.top() + 1.0),
        label,
        Color32::WHITE,
    );
    response
}

/// What the Save as Prefab window is saving and what it says.
pub struct SaveDialog {
    pub name: String,
    pub folder: String,
    pub clip: Clip,
    /// The name box is yet to be given the keyboard.
    focus: bool,
}

impl SaveDialog {
    pub fn new(name: String, folder: String, clip: Clip) -> Self {
        Self {
            name,
            folder,
            clip,
            focus: true,
        }
    }

    /// Shows the window. Returns `Some(true)` to save, `Some(false)` to
    /// cancel. `root` is the library's folder, `folders` the ones in it.
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        root: Option<&Path>,
        folders: &[String],
    ) -> Option<bool> {
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("save prefab")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Save as Prefab");
            ui.label(contents(&self.clip));
            ui.add_space(6.0);
            theme::form(ui, "save prefab form", |ui| {
                ui.label("Name");
                let name = ui.add(
                    egui::TextEdit::singleline(&mut self.name)
                        .hint_text("e.g. Tavern bar")
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut self.focus) {
                    name.request_focus();
                }
                ui.end_row();
                ui.label("Folder");
                folder_ui(ui, &mut self.folder, folders);
                ui.end_row();
            });
            let named = !self.name.trim().is_empty();
            let replacing =
                named && root.is_some_and(|root| file_for(root, &self.folder, &self.name).exists());
            if replacing {
                ui.add_space(4.0);
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!(
                        "{} There's already a prefab called {} there. Saving replaces it.",
                        icon::WARNING,
                        self.name.trim()
                    ),
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let save = if replacing { "Replace" } else { "Save" };
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui
                    .add_enabled(named && root.is_some(), egui::Button::new(save))
                    .clicked()
                    || (named && root.is_some() && enter && !replacing)
                {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(false);
                }
            });
        });
        choice
    }
}

/// A name to suggest for a new prefab: the asset's own if it's one object.
pub fn suggested_name(clip: &Clip) -> String {
    match clip.elements.all().as_slice() {
        [Element::Object(o)] => {
            let name = asset_name(&o.texture);
            let mut chars = name.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// Seconds since 1970, for when a prefab was saved.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Draws `clip` on its own, framed on what's in it, as a PNG at most
/// [`THUMBNAIL_SIZE`] a side. Lit by its own lights over `ambient` if it
/// has any; otherwise see-through around its pieces. `sprites` gives the
/// size of textures already loaded, to frame objects by their pictures.
#[allow(clippy::too_many_arguments)]
pub fn thumbnail(
    rs: &RenderState,
    renderer: &mut Option<Renderer>,
    assets: &AssetLibrary,
    clip: &Clip,
    sprites: &Sprites,
    ambient: Color,
    shadows: DropShadow,
) -> Result<Vec<u8>, String> {
    let cell = clip.cell_size.max(1.0);
    let elements = clip.elements.all();
    let mut points: Vec<Vec2> = Vec::new();
    for e in &elements {
        match e {
            Element::Light(l) => points.push(l.position),
            e => points.extend(Shape::of(e, cell, sprites).extent()),
        }
    }
    let Some((min, max)) = points
        .iter()
        .fold(None, |acc: Option<(Vec2, Vec2)>, &p| match acc {
            Some((lo, hi)) => Some((lo.min(p), hi.max(p))),
            None => Some((p, p)),
        })
    else {
        return Err("nothing to draw".to_owned());
    };
    let pad = cell * 0.25;
    let size = (max - min).max(Vec2::splat(cell * 0.5)) + Vec2::splat(pad * 2.0);
    let middle = (min + max) * 0.5;
    let cells = (size / cell).ceil().max(Vec2::ONE);
    let mut doc = Document::new(cells.x as u32, cells.y as u32);
    doc.grid.cell_size = cell;
    // Put the middle of what's drawn in the middle of the little map.
    let offset = doc.grid.world_size() * 0.5 - middle;
    let lit = !clip.elements.lights.is_empty();
    doc.lighting.enabled = lit;
    doc.object_shadows = shadows;
    doc.levels[0].ambient_light = if lit { ambient } else { Color::WHITE };
    let _ = clip.paste(&mut doc, 0, &clip.placement(cell, offset, 0.0, 1.0), "");

    let renderer =
        renderer.get_or_insert_with(|| Renderer::new(&rs.device, &rs.queue, rs.target_format));
    renderer.load_level(&rs.device, &rs.queue, &doc, 0, assets);
    let zoom = THUMBNAIL_SIZE / size.max_element();
    let pixels = (size * zoom).round().max(Vec2::ONE);
    let camera = Camera {
        center: doc.grid.world_size() * 0.5,
        zoom,
    };
    let px = UVec2::new(pixels.x as u32, pixels.y as u32);
    let view = ViewOptions {
        show_grid: false,
        show_lighting: lit,
        ..ViewOptions::default()
    };
    let image = if lit {
        renderer.render_image(&rs.device, &rs.queue, &camera, px, &view)?
    } else {
        renderer.set_background(Some([0.0; 3]));
        let black = renderer.render_image(&rs.device, &rs.queue, &camera, px, &view);
        renderer.set_background(Some([1.0; 3]));
        let white = renderer.render_image(&rs.device, &rs.queue, &camera, px, &view);
        renderer.set_background(None);
        matte(&black?, &white?)
    };
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

/// The picture drawn over black and over white, as one see-through image:
/// how much lighter it got over white says how see-through each pixel is.
fn matte(black: &image::RgbaImage, white: &image::RgbaImage) -> image::RgbaImage {
    let mut out = image::RgbaImage::new(black.width(), black.height());
    for ((b, w), o) in black.pixels().zip(white.pixels()).zip(out.pixels_mut()) {
        let through: f32 = (0..3)
            .map(|c| (w[c] as f32 - b[c] as f32).max(0.0))
            .sum::<f32>()
            / (3.0 * 255.0);
        let alpha = (1.0 - through).clamp(0.0, 1.0);
        let rgb = |c: usize| {
            if alpha > 0.0 {
                (b[c] as f32 / alpha).round().min(255.0) as u8
            } else {
                0
            }
        };
        *o = image::Rgba([rgb(0), rgb(1), rgb(2), (alpha * 255.0).round() as u8]);
    }
    out
}

/// What a pack id means here: loaded, found but off, or nowhere.
pub fn pack_state(
    assets: &AssetLibrary,
    available: &[crate::packs::Available],
    id: &str,
) -> PackState {
    let loaded = assets
        .packs()
        .iter()
        .any(|p| p.meta.as_ref().is_some_and(|m| m.id == id));
    if loaded {
        PackState::Loaded
    } else if available.iter().any(|a| a.id == id) {
        PackState::Off
    } else {
        PackState::Missing
    }
}

impl crate::app::App {
    /// Reads the prefab library again in the background. If that's already
    /// happening, it's done over once finished.
    pub(crate) fn scan_prefabs(&mut self) {
        let Some(root) = self.settings.prefabs() else {
            self.prefab_library = None;
            return;
        };
        if self.prefab_job.is_some() {
            self.prefab_rescan = true;
            return;
        }
        self.prefab_job = Some(std::thread::spawn(move || Library::scan(&root)));
    }

    /// Takes in the library once it's been read.
    pub(crate) fn collect_prefabs(&mut self) {
        let Some(job) = self.prefab_job.take_if(|j| j.is_finished()) else {
            return;
        };
        match job.join() {
            // One read before the folder changed is no use.
            Ok(library) if Some(&library.root) == self.settings.prefabs().as_ref() => {
                self.prefab_library = Some(library);
            }
            Ok(_) => {}
            Err(_) => self.error = Some("Reading the prefabs failed unexpectedly.".to_owned()),
        }
        if std::mem::take(&mut self.prefab_rescan) {
            self.scan_prefabs();
        }
    }

    /// Says what's missing from the packs `clip` needs: offers to turn on
    /// the ones that are off, and names the ones that aren't installed.
    /// `what` starts the sentence, e.g. "The prefab Bed".
    pub(crate) fn ask_about_clip_packs(&mut self, clip: &Clip, what: &str) {
        let state = |id: &str| pack_state(&self.assets, &self.packs_available, id);
        let off: Vec<String> = clip
            .packs
            .iter()
            .filter(|p| state(&p.id) == PackState::Off)
            .filter(|p| !self.declined_packs.contains(&p.id))
            .filter(|p| !self.settings.turned_on.contains(&p.id))
            .map(|p| p.id.clone())
            .collect();
        let missing: Vec<&str> = clip
            .packs
            .iter()
            .filter(|p| state(&p.id) == PackState::Missing)
            .map(|p| p.name.as_str())
            .collect();
        self.notice = match missing.as_slice() {
            [] => None,
            [one] => Some(format!(
                "{what} uses {one}, which isn't installed. What comes from it shows as missing."
            )),
            many => Some(format!(
                "{what} uses packs that aren't installed: {}. What comes from them shows as \
                 missing.",
                many.join(", ")
            )),
        };
        if !off.is_empty() {
            self.map_packs = off;
            self.packs_question = Some(what.to_owned());
        }
    }

    /// Copies the selection to the clipboard, and takes it off the map if
    /// `cut`.
    pub(crate) fn copy(&mut self, ctx: &egui::Context, cut: bool) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &self.doc else { return };
        let assets = &self.assets;
        let Some(clip) = Clip::from_selection(
            &open.doc,
            self.level,
            open.selection.iter().copied(),
            |id| crate::app::describe_pack(assets, id),
        ) else {
            return;
        };
        let text = clip.to_json();
        ctx.copy_text(text.clone());
        self.clip_text = Some(text);
        if cut {
            self.edit(|t| t.delete_as("Cut"));
        }
    }

    /// Pastes `text` if it's something copied from Mappie, and ignores it
    /// otherwise.
    pub(crate) fn paste_text(&mut self, text: &str, mode: crate::place::PasteMode) {
        use crate::place::{PasteMode, Pasting};
        if self.is_busy() {
            return;
        }
        let Some(open) = &self.doc else { return };
        let Some(clip) = Clip::from_json(text) else {
            return;
        };
        let cell = open.doc.grid.cell_size;
        self.ask_about_clip_packs(&clip, "What you pasted");
        let follow = match mode {
            PasteMode::AtMouse => self.viewport.cursor_world.is_some(),
            PasteMode::Follow => true,
            PasteMode::InPlace => false,
        };
        if follow {
            self.cancel_drawing();
            self.pasting = Some(Pasting {
                clip,
                placer: Placer::default(),
            });
        } else {
            let ratio = if clip.cell_size > 0.0 {
                cell / clip.cell_size
            } else {
                1.0
            };
            let place = clip.placement(cell, clip.anchor * ratio, 0.0, 1.0);
            self.edit(|t| crate::place::paste(t, &clip, &place, "Paste"));
        }
    }

    /// Opens the Save as Prefab window for what's selected.
    pub(crate) fn open_save_prefab(&mut self) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &self.doc else { return };
        if self.settings.prefabs().is_none() {
            self.error = Some(
                "There's nowhere to keep prefabs. Choose a folder in the Prefab tool's \
                 Properties."
                    .to_owned(),
            );
            return;
        }
        let assets = &self.assets;
        let Some(clip) = Clip::from_selection(
            &open.doc,
            self.level,
            open.selection.iter().copied(),
            |id| crate::app::describe_pack(assets, id),
        ) else {
            return;
        };
        let name = suggested_name(&clip);
        self.save_prefab = Some(SaveDialog::new(
            name,
            self.prefabs.last_folder.clone(),
            clip,
        ));
        if self.prefab_library.is_none() {
            self.scan_prefabs();
        }
    }

    pub(crate) fn save_prefab_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.save_prefab else {
            return;
        };
        let root = self.settings.prefabs();
        let folders = self
            .prefab_library
            .as_ref()
            .map_or(&[][..], |l| &l.folders[..]);
        match dialog.ui(ctx, root.as_deref(), folders) {
            Some(true) => {
                let SaveDialog {
                    name, folder, clip, ..
                } = self.save_prefab.take().unwrap();
                if let Err(e) = self.save_prefab(&name, &folder, clip) {
                    self.error = Some(format!("Saving the prefab: {e}"));
                }
            }
            Some(false) => self.save_prefab = None,
            None => {}
        }
    }

    /// Keeps `clip` in the library as `name` in `folder`, with a picture of
    /// it, replacing any prefab of that name there. Returns where it went.
    pub(crate) fn save_prefab(
        &mut self,
        name: &str,
        folder: &str,
        clip: Clip,
    ) -> Result<PathBuf, String> {
        let root = self
            .settings
            .prefabs()
            .ok_or("there's nowhere to keep prefabs")?;
        // Without a picture it's still a prefab; the browser shows its name.
        let png = self.prefab_thumbnail(&clip).unwrap_or_default();
        let prefab = Prefab::new(name.trim(), clip, png, now());
        let path = file_for(&root, folder, name);
        write(&path, &prefab).map_err(|e| e.to_string())?;
        self.prefabs.last_folder = tidy_folder(folder);
        self.notice = Some(format!("Saved the prefab {}", name.trim()));
        self.scan_prefabs();
        Ok(path)
    }

    /// A picture of `clip` for its prefab, lit like the level it's from.
    fn prefab_thumbnail(&mut self, clip: &Clip) -> Result<Vec<u8>, String> {
        let open = self.doc.as_ref().ok_or("no map")?;
        let ambient = open.doc.levels[self.level].ambient_light;
        let shadows = open.doc.object_shadows;
        let rs = self.render_state.clone();
        let guard = rs.renderer.read();
        let r = guard
            .callback_resources
            .get::<Renderer>()
            .ok_or("no renderer")?;
        let sprites = |p: &str| {
            r.sprite(p).map(|t| crate::pick::Sprite {
                size: t.size.as_vec2(),
                alpha: None,
            })
        };
        let made = thumbnail(
            &rs,
            &mut self.thumb_renderer,
            &self.assets,
            clip,
            &sprites,
            ambient,
            shadows,
        );
        // It holds its own copy of every texture it drew with; prefabs are
        // saved now and then, so they're loaded again next time.
        if let Some(r) = &mut self.thumb_renderer {
            r.unload();
        }
        made
    }

    /// Does what was asked of the library.
    pub(crate) fn prefab_action(&mut self, action: Action) {
        let moved = |chosen: &mut Option<PathBuf>, from: &Path, to: Option<PathBuf>| {
            if chosen.as_deref() == Some(from) {
                *chosen = to;
            }
        };
        match action {
            Action::Chose(path) => {
                let prefab = self
                    .prefab_library
                    .as_ref()
                    .and_then(|l| l.find(&path))
                    .map(|e| e.prefab.clone());
                self.prefabs.chosen = Some(path);
                if let Some(prefab) = prefab {
                    self.ask_about_clip_packs(&prefab.clip, &format!("The prefab {}", prefab.name));
                }
            }
            Action::Rename(path, name) => match rename(&path, &name) {
                Ok(to) => {
                    moved(&mut self.prefabs.chosen, &path, Some(to));
                    self.scan_prefabs();
                }
                Err(e) => self.error = Some(format!("Renaming the prefab: {e}")),
            },
            Action::Move(path, folder) => {
                let Some(root) = self.settings.prefabs() else {
                    return;
                };
                match move_to(&root, &path, &folder) {
                    Ok(to) => {
                        moved(&mut self.prefabs.chosen, &path, Some(to));
                        self.scan_prefabs();
                    }
                    Err(e) => self.error = Some(format!("Moving the prefab: {e}")),
                }
            }
            Action::Delete(path) => match std::fs::remove_file(&path) {
                Ok(()) => {
                    moved(&mut self.prefabs.chosen, &path, None);
                    self.scan_prefabs();
                }
                Err(e) => self.error = Some(format!("Deleting the prefab: {e}")),
            },
            Action::Reveal(path) => reveal(&path),
            Action::Refresh => self.scan_prefabs(),
            Action::ChangeFolder => {
                let mut dialog = rfd::FileDialog::new().set_title("Folder for prefabs");
                if let Some(root) = self.settings.prefabs() {
                    dialog = dialog.set_directory(root);
                }
                if let Some(folder) = dialog.pick_folder() {
                    self.settings.prefab_folder = Some(folder);
                    self.save_settings();
                    self.prefab_library = None;
                    self.prefabs.chosen = None;
                    self.scan_prefabs();
                }
            }
            Action::TurnOn(ids) => self.turn_packs(&ids, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_folders_stay_inside_the_library() {
        let root = Path::new("/lib");
        assert_eq!(
            file_for(root, "Furniture/Taverns", "Bar & stools"),
            Path::new("/lib/Furniture/Taverns/Bar & stools.mappie_prefab")
        );
        assert_eq!(
            file_for(root, "../../etc/", "a/b:c"),
            Path::new("/lib/etc/a-b-c.mappie_prefab")
        );
        assert_eq!(
            file_for(root, "", " .. "),
            Path::new("/lib/Prefab.mappie_prefab")
        );
        assert_eq!(tidy_folder(" Furniture // Taverns/ "), "Furniture/Taverns");
    }

    #[test]
    fn matting_recovers_see_through_pixels() {
        let mut black = image::RgbaImage::new(3, 1);
        let mut white = image::RgbaImage::new(3, 1);
        // Solid red, nothing, half-see-through black (a shadow).
        black.put_pixel(0, 0, image::Rgba([200, 0, 0, 255]));
        white.put_pixel(0, 0, image::Rgba([200, 0, 0, 255]));
        black.put_pixel(1, 0, image::Rgba([0, 0, 0, 255]));
        white.put_pixel(1, 0, image::Rgba([255, 255, 255, 255]));
        black.put_pixel(2, 0, image::Rgba([0, 0, 0, 255]));
        white.put_pixel(2, 0, image::Rgba([128, 128, 128, 255]));
        let out = matte(&black, &white);
        assert_eq!(out.get_pixel(0, 0).0, [200, 0, 0, 255]);
        assert_eq!(out.get_pixel(1, 0).0[3], 0);
        assert_eq!(out.get_pixel(2, 0).0, [0, 0, 0, 127]);
    }
}
