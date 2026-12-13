//! Saying how to use the app: the keyboard shortcuts window.

use eframe::egui::{self, Key, RichText};

use crate::theme;

/// A heading and the keys and what they do under it.
type Group = (&'static str, &'static [(&'static str, &'static str)]);

/// Every shortcut, grouped by when it works. Each column is laid out in turn.
const COLUMNS: [&[Group]; 3] = [
    &[
        (
            "Everywhere",
            &[
                ("V B A W D P O K L T C", "Switch tools"),
                ("Ctrl+N", "New map"),
                ("Ctrl+O", "Open a map"),
                ("Ctrl+S / Ctrl+Shift+S", "Save / save as"),
                ("Ctrl+E", "Export an image"),
                ("Ctrl+Z / Ctrl+Shift+Z", "Undo / redo"),
                ("Ctrl+C / Ctrl+X", "Copy / cut the selection"),
                ("Ctrl+V", "Paste under the mouse"),
                ("Ctrl+Shift+V", "Paste in place"),
                ("Esc", "Cancel, or go back to Select"),
                ("F1", "This window"),
            ],
        ),
        (
            "Moving around",
            &[
                ("Wheel", "Zoom"),
                ("Middle-drag, Space+drag", "Pan"),
                ("Home", "Fit the map"),
                ("G", "Show or hide the grid"),
            ],
        ),
        (
            "Editing points",
            &[
                (
                    "Double-click room, pattern, wall, path",
                    "Start editing its points",
                ),
                ("Drag a point", "Move it"),
                ("Ctrl+drag", "Snap a path's point, free a wall's"),
                ("Double-click an edge", "Add a point"),
                ("Del", "Remove the picked point"),
                ("Esc", "Finish"),
            ],
        ),
    ],
    &[
        (
            "Select",
            &[
                ("Click", "Select"),
                ("Shift+click", "Add or remove from selection"),
                ("Alt+click", "Select the next thing down"),
                ("Drag empty map", "Box-select (Shift adds)"),
                ("Drag", "Move (Ctrl toggles snapping)"),
                ("Alt+drag", "Move a copy"),
                ("Corner handles", "Scale (Alt: about the center)"),
                ("Round handle", "Rotate (Shift: 15° steps)"),
                ("Arrows", "Nudge ⅛ cell (Shift: 1 cell)"),
                ("R / Shift+R", "Rotate 90° / −90°"),
                ("F", "Flip objects and paths, turn portals around"),
                ("Ctrl+D", "Duplicate"),
                ("Del", "Delete"),
                ("Ctrl+A", "Select all"),
                ("Esc", "Cancel a drag, or deselect"),
            ],
        ),
        (
            "Room and Pattern",
            &[
                ("Drag", "Draw a rectangle"),
                ("Click corners", "Draw any shape"),
                ("Enter, double-click", "Finish the shape"),
                ("Alt when finishing", "Cut a room out instead"),
                ("Backspace", "Remove the last corner"),
                ("Esc", "Drop the shape"),
            ],
        ),
        (
            "Wall and Path",
            &[
                ("Drag", "Draw a straight run"),
                ("Click points", "Draw any shape"),
                ("Enter, double-click", "Finish the line"),
                ("Click the first point", "Close it into a loop"),
                ("F", "Swap a path's sides"),
                ("Backspace", "Remove the last point"),
                ("Esc", "Drop the line"),
            ],
        ),
    ],
    &[
        (
            "Object",
            &[
                ("Click", "Place the chosen object"),
                ("Drag", "Scatter it along the drag"),
                ("R / Shift+R", "Turn it 90° / −90°"),
                ("Ctrl+wheel", "Scale it by 0.1"),
                ("Alt+wheel", "Turn it 5°"),
                ("F", "Flip it"),
                ("Esc", "Take back a scatter"),
            ],
        ),
        (
            "Prefab and pasting",
            &[
                ("Click", "Put it down (prefabs: again for more)"),
                ("R / Shift+R", "Turn it 90° / −90°"),
                ("Ctrl/Alt+wheel", "Scale / turn it"),
                ("Ctrl", "Place it off the grid"),
                ("Esc", "Drop a paste"),
            ],
        ),
        (
            "Portal",
            &[
                ("Click a wall", "Set the chosen door or window there"),
                ("F", "Face it the other way"),
                ("Alt+click", "Pick up a portal from the map"),
            ],
        ),
        (
            "Light",
            &[
                ("Click", "Place the light"),
                ("Drag", "Place it, dragging out to set its range"),
                ("R / Shift+R", "Turn it 90° / −90°"),
                ("Alt+click", "Pick up a light from the map"),
                ("Esc", "Drop the drag"),
            ],
        ),
        (
            "Terrain",
            &[
                ("Drag", "Paint the chosen layer"),
                ("1-9", "Choose which layer to paint"),
                ("[ / ]", "Smaller / bigger brush"),
                ("Alt+click", "Pick the layer under the cursor"),
                ("Esc", "Take back the stroke"),
            ],
        ),
    ],
];

/// Shows the shortcuts. Returns whether they should stay open.
pub fn shortcuts(ctx: &egui::Context) -> bool {
    let mut open = true;
    egui::Modal::new(egui::Id::unique("shortcuts")).show(ctx, |ui| {
        let room = ctx.content_rect().size() - egui::vec2(60.0, 140.0);
        ui.set_width(room.x.min(1080.0));
        ui.heading("Keyboard Shortcuts");
        egui::ScrollArea::vertical()
            .max_height(room.y.max(120.0))
            .min_scrolled_height(room.y.clamp(120.0, 620.0))
            .show(ui, |ui| {
                ui.columns(COLUMNS.len(), |columns| {
                    for (ui, groups) in columns.iter_mut().zip(COLUMNS) {
                        for (title, keys) in groups {
                            group(ui, title, keys);
                        }
                    }
                });
            });
        ui.add_space(8.0);
        let keys = ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::F1));
        if ui.button("Close").clicked() || keys {
            open = false;
        }
    });
    open
}

fn group(ui: &mut egui::Ui, title: &str, keys: &[(&str, &str)]) {
    theme::section(ui, title);
    egui::Grid::new(title)
        .num_columns(2)
        .min_col_width(128.0)
        .spacing([12.0, 3.0])
        .show(ui, |ui| {
            for (key, what) in keys {
                ui.label(RichText::new(*key).weak());
                ui.label(*what);
                ui.end_row();
            }
        });
}
