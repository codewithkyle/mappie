//! A map's levels: choosing one, adding, naming, ordering and removing
//! them, and how high each stands.

use eframe::egui::{self, Align, Layout, RichText};
use mappie_doc::edit::{Edit, Kind};
use mappie_doc::levels::{self, MAX_ELEVATION, Side};
use mappie_doc::{Document, Level};
use mappie_render::Renderer;

use crate::app::App;
use crate::select::Changed;
use crate::theme::{self, icon};

/// The name of the group on the Global page.
pub(crate) const LEVELS: &str = "Levels";

const SHOW_BELOW: &str = "Show the level below faintly, to line this one up with it";
const ROW_HINT: &str = "Click to edit this level. Double-click to rename it.";
const NONE_BELOW: &str = "No level is lower than this one";

/// What levels share when they're synced, as the hints list it.
const SYNCED: &str = "ambient light, sun and moon, clouds, sky light, look and bloom";

/// A level being given another name, by its id.
pub(crate) struct Renaming {
    id: i32,
    name: String,
    /// The box is yet to be given the keyboard.
    starting: bool,
}

/// How high `level` is, as the list says it.
fn height(level: &Level) -> String {
    match level.elevation {
        0.0 => "ground".to_owned(),
        e if e > 0.0 => format!("{e} up"),
        e => format!("{} down", -e),
    }
}

impl App {
    pub(crate) fn level_picker(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else { return };
        let below = levels::below(&open.doc, self.level);
        ui.separator();
        // Right to left: the switch goes beside the picker.
        let on = !self.settings.hide_below && below.is_some();
        let hint = match below {
            Some(i) => format!("{SHOW_BELOW} ({})", open.doc.levels[i].name),
            None => NONE_BELOW.to_owned(),
        };
        let toggled = theme::icon_button(
            ui,
            icon::STACK_SIMPLE,
            on,
            below.is_some(),
            "Show level below",
        )
        .on_hover_text(hint.as_str())
        .on_disabled_hover_text(hint.as_str())
        .clicked();
        let mut switch_to = None;
        egui::ComboBox::from_id_salt("level")
            .selected_text(format!(
                "{} {}",
                icon::STACK,
                open.doc.levels[self.level].name
            ))
            .show_ui(ui, |ui| {
                for (i, level) in open.doc.levels.iter().enumerate() {
                    if ui.selectable_label(i == self.level, &level.name).clicked() {
                        switch_to = Some(i);
                    }
                }
            })
            .response
            .on_hover_text("The level being edited  (Page Up / Page Down)");
        if toggled {
            self.toggle_below();
        }
        if let Some(i) = switch_to {
            self.switch_level(i);
        }
    }

    /// Whether there's a level below this one to show.
    pub(crate) fn has_below(&self) -> bool {
        let doc = self.doc.as_ref().map(|o| &o.doc);
        doc.is_some_and(|d| levels::below(d, self.level).is_some())
    }

    pub(crate) fn toggle_below(&mut self) {
        self.settings.hide_below ^= true;
        self.save_settings();
        self.load_below();
    }

    /// Loads the level below the one showing, or lets go of it, going by
    /// whether it's to be shown.
    pub(crate) fn load_below(&mut self) {
        let Some(open) = &self.doc else { return };
        self.view.show_below = !self.settings.hide_below;
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        if self.view.show_below {
            // Art of its that's missing is listed when it's being edited.
            let _ = r.load_below(&rs.device, &rs.queue, &open.doc, self.level, &self.assets);
        } else {
            r.unload_below();
        }
    }

    /// Shows level `index`, if it's another one.
    pub(crate) fn switch_level(&mut self, index: usize) {
        let count = self.doc.as_ref().map_or(0, |o| o.doc.levels.len());
        if index != self.level && index < count && !self.is_busy() {
            self.load_level(index);
        }
    }

    /// Switches to the next level up or down the list.
    pub(crate) fn step_level(&mut self, up: bool) {
        let next = match up {
            true => self.level.checked_sub(1),
            false => Some(self.level + 1),
        };
        if let Some(i) = next {
            self.switch_level(i);
        }
    }

    /// Changes the list of levels as one undo step, then shows the level
    /// that was made, if one was, or stays on the one that's showing.
    fn change_levels(&mut self, f: impl FnOnce(&mut Document) -> Option<Edit>) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &mut self.doc else { return };
        let was = open.doc.levels[self.level].id;
        let Some(edit) = f(&mut open.doc) else { return };
        let (index, brought) = (edit.level, edit.brought_level());
        open.history.push(edit);
        self.after_levels_change(was, index, brought);
    }

    /// Shows the right level after the list of them changes: `brought`, one
    /// that's just been put into it, or the one whose id is `was`, or if
    /// that's gone the one now at `index`.
    pub(crate) fn after_levels_change(&mut self, was: i32, index: usize, brought: Option<usize>) {
        let Some(open) = &self.doc else { return };
        let levels = &open.doc.levels;
        let same = || levels.iter().position(|l| l.id == was);
        let show = brought.or_else(same).unwrap_or(index);
        let show = show.min(levels.len() - 1);
        if levels[show].id == was {
            // What's selected on it stays that way, wherever it is now.
            self.level = show;
        } else if let Some(open) = &mut self.doc {
            open.selection.clear();
        }
        self.load_level(show);
    }

    /// Removes the level that's showing, asking first if anything's on it.
    pub(crate) fn ask_to_delete_level(&mut self) {
        let Some(open) = &self.doc else { return };
        if open.doc.levels.len() < 2 || self.is_busy() {
            return;
        }
        if levels::is_blank(&open.doc.levels[self.level]) {
            self.delete_level();
        } else {
            self.deleting_level = true;
        }
    }

    fn delete_level(&mut self) {
        let index = self.level;
        self.change_levels(|doc| levels::remove(doc, index));
    }

    pub(crate) fn delete_level_dialog(&mut self, ctx: &egui::Context) {
        if !self.deleting_level {
            return;
        }
        let Some(open) = &self.doc else {
            self.deleting_level = false;
            return;
        };
        let level = &open.doc.levels[self.level];
        let counts = Kind::ALL.into_iter().map(|k| (k, level.len_of(k)));
        let counts = counts.filter(|&(_, n)| n > 0).collect();
        let holds = crate::resize::counted(&counts);
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("delete level")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading("Delete Level");
            ui.label(format!("Delete {} and everything on it?", level.name));
            if !holds.is_empty() {
                ui.weak(format!("It has {holds}."));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Delete level").clicked() {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(false);
                }
            });
        });
        if let Some(delete) = choice {
            self.deleting_level = false;
            if delete {
                self.delete_level();
            }
        }
    }

    pub(crate) fn levels_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else { return };
        let note = match open.doc.levels.len() {
            1 => "1 level".to_owned(),
            n => format!("{n} levels"),
        };
        theme::fold(ui, LEVELS, &note, true, |ui| {
            self.level_rows(ui);
            self.level_buttons(ui);
            self.level_height(ui);
            self.level_sync(ui);
        });
    }

    /// The list of levels, each with its name and how high it is.
    fn level_rows(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else { return };
        let mut switch_to = None;
        let mut rename = None;
        for (i, level) in open.doc.levels.iter().enumerate() {
            if let Some(r) = self.renaming.as_mut().filter(|r| r.id == level.id) {
                let edit = egui::TextEdit::singleline(&mut r.name).desired_width(f32::INFINITY);
                let response = ui.add(edit);
                if std::mem::take(&mut r.starting) {
                    response.request_focus();
                } else if response.lost_focus() || !response.has_focus() {
                    let kept = !ui.input(|i| i.key_pressed(egui::Key::Escape));
                    rename = Some((i, kept.then(|| r.name.clone())));
                }
                continue;
            }
            let own = level.own_settings && open.doc.levels.len() > 1;
            let about = match own {
                true => format!("{}  {}", icon::LINK_BREAK, height(level)),
                false => height(level),
            };
            let hint = match own {
                true => format!("{ROW_HINT}\n{} It isn't synced.", icon::LINK_BREAK),
                false => ROW_HINT.to_owned(),
            };
            let button = egui::Button::selectable(i == self.level, level.name.as_str())
                .shortcut_text(RichText::new(about).weak())
                .min_size(egui::vec2(ui.available_width(), 24.0))
                .truncate();
            let r = ui
                .push_id(level.id, |ui| ui.add(button))
                .inner
                .on_hover_text(hint);
            if r.double_clicked() {
                self.renaming = Some(Renaming {
                    id: level.id,
                    name: level.name.clone(),
                    starting: true,
                });
            }
            if r.clicked() {
                switch_to = Some(i);
            }
        }
        if let Some((i, name)) = rename {
            self.renaming = None;
            if let Some(name) = name {
                self.change_levels(|doc| levels::rename(doc, i, &name));
            }
        }
        if let Some(i) = switch_to {
            self.switch_level(i);
        }
    }

    fn level_buttons(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else { return };
        let (here, count) = (self.level, open.doc.levels.len());
        let wall = open.doc.lighting.wall_height;
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} Add above", icon::PLUS))
                .on_hover_text(format!(
                    "A new, empty level a floor higher than this one ({wall} cells, the \
                     height of the walls), lit the same way and synced if this one is."
                ))
                .clicked()
            {
                self.change_levels(|doc| Some(levels::add(doc, here, Side::Above)));
            }
            if ui
                .button(format!("{} Add below", icon::PLUS))
                .on_hover_text(format!(
                    "A new, empty level a floor lower than this one ({wall} cells), for a \
                     cellar or a lower storey. It's lit the same way, and synced if \
                     this one is."
                ))
                .clicked()
            {
                self.change_levels(|doc| Some(levels::add(doc, here, Side::Below)));
            }
        });
        ui.horizontal(|ui| {
            let mut button = |glyph, enabled, label: &str, hint: &str| {
                theme::icon_button(ui, glyph, false, enabled, label)
                    .on_hover_text(hint)
                    .clicked()
            };
            let up = button(
                icon::ARROW_UP,
                here > 0,
                "Move level up",
                "Move it up the list. Only its height above ground changes how it's lit.",
            );
            let down = button(
                icon::ARROW_DOWN,
                here + 1 < count,
                "Move level down",
                "Move it down the list. Only its height above ground changes how it's lit.",
            );
            let rename = button(icon::PENCIL_SIMPLE, true, "Rename level", "Rename it");
            let copy = button(
                icon::COPY,
                true,
                "Duplicate level",
                "Copy it, at the same height: for another version of the same place, like \
                 by day and by night. The copy isn't synced, so it can be lit \
                 differently.",
            );
            let delete = button(
                icon::TRASH,
                count > 1,
                "Delete level",
                "Delete it and everything on it",
            );
            if up {
                self.change_levels(|doc| levels::move_to(doc, here, here - 1));
            }
            if down {
                self.change_levels(|doc| levels::move_to(doc, here, here + 1));
            }
            if rename && let Some(open) = &self.doc {
                let level = &open.doc.levels[here];
                self.renaming = Some(Renaming {
                    id: level.id,
                    name: level.name.clone(),
                    starting: true,
                });
            }
            if copy {
                self.change_levels(|doc| levels::duplicate(doc, here));
            }
            if delete {
                self.ask_to_delete_level();
            }
        });
    }

    /// How high the level that's showing stands.
    fn level_height(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else { return };
        let mut elevation = open.doc.levels[self.level].elevation;
        let hint = "How high this level's floor is. A level throws its shadow on lower \
                    ones and keeps the sky off them. Levels at the same height are \
                    versions of one place, and don't affect each other.";
        ui.add_space(2.0);
        let response = theme::form(ui, "level height", |ui| {
            let label = ui.label("Height above ground").on_hover_text(hint);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    egui::DragValue::new(&mut elevation)
                        .speed(0.05)
                        .max_decimals(2)
                        .range(-MAX_ELEVATION..=MAX_ELEVATION)
                        .suffix(" cells"),
                )
                .labelled_by(label.id)
                .on_hover_text(hint)
            })
            .inner
        });
        if response.changed() {
            let merge = response.dragged() && !response.drag_started();
            self.set_elevation(elevation, merge);
        }
    }

    /// Whether the level that's showing shares its settings with the others.
    fn level_sync(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else { return };
        let levels = &open.doc.levels;
        if levels.len() < 2 {
            return;
        }
        let here = self.level;
        let mut synced = !levels[here].own_settings;
        let with: Vec<&str> = levels::sharing_with(&open.doc, here)
            .into_iter()
            .map(|i| levels[i].name.as_str())
            .collect();
        let note = match (synced, with.is_empty()) {
            (true, false) => format!("With {}", with.join(", ")),
            (true, true) => "No other level is synced".to_owned(),
            (false, _) => "This level has settings of its own".to_owned(),
        };
        ui.add_space(2.0);
        let changed = ui
            .checkbox(&mut synced, "Sync settings with other levels")
            .on_hover_text(format!(
                "Synced levels share their {SYNCED}: change one's and they all change. \
                 Untick it to set this level's apart; tick it again and it takes the \
                 others'. The rest of this page is always the same for every level."
            ))
            .changed();
        ui.weak(note);
        if changed {
            self.change_levels(|doc| levels::set_synced(doc, here, synced));
        }
    }

    /// Puts the level that's showing at `elevation`, as part of the last
    /// undo step if `merge`.
    pub(crate) fn set_elevation(&mut self, elevation: f32, merge: bool) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &mut self.doc else { return };
        let Some(edit) = levels::set_elevation(&mut open.doc, self.level, elevation) else {
            return;
        };
        open.history.push_merging(edit, merge);
        // Which levels are over it and under it may be others now, and one
        // under ground gets no sun.
        self.load_below();
        self.refresh(Changed {
            geometry: true,
            lighting: true,
            ..Changed::default()
        });
    }
}
