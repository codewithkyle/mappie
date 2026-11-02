//! Property editor for a single selected element.

use eframe::egui;
use mappie_doc::edit::Element;
use mappie_doc::{Color, Transform};

/// An edited copy of the element, the undo label, and whether it continues
/// the previous frame's edit (a value being dragged), so it can be merged
/// into one undo step.
pub type Edited = (Element, &'static str, bool);

/// Shows `e`'s properties. Positions and ranges are in grid cells.
pub fn ui(ui: &mut egui::Ui, e: &Element, cell: f32) -> Option<Edited> {
    let mut out = e.clone();
    let mut n = Notes::default();

    let texture = match e {
        Element::Pattern(p) => &p.texture,
        Element::Path(p) => &p.texture,
        Element::Object(o) => &o.texture,
        Element::Portal(p) => &p.texture,
        Element::Light(l) => &l.texture,
    };
    let file = texture.rsplit('/').next().unwrap_or(texture);
    let kind = e.kind().name();
    ui.label(format!("1 {kind}: {file}")).on_hover_text(texture);

    egui::Grid::new("inspector").num_columns(2).show(ui, |ui| {
        match &mut out {
            Element::Light(l) => {
                position(ui, &mut l.position, cell, &mut n);
                rotation(ui, &mut l.rotation, &mut n);
                ui.label("Range");
                n.note(
                    ui.add(
                        egui::DragValue::new(&mut l.range)
                            .speed(0.05)
                            .range(0.1..=200.0)
                            .suffix(" cells"),
                    ),
                    "Edit range",
                );
                ui.end_row();
                ui.label("Intensity");
                n.note(
                    ui.add(
                        egui::DragValue::new(&mut l.intensity)
                            .speed(0.01)
                            .range(0.0..=10.0),
                    ),
                    "Edit intensity",
                );
                ui.end_row();
                ui.label("Color");
                let c = l.color;
                let mut rgb = [c.r, c.g, c.b];
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    l.color = Color::rgba(rgb[0], rgb[1], rgb[2], c.a);
                    // The picker changes the color every frame while open.
                    n.edit = Some(("Edit color", true));
                }
                ui.end_row();
                ui.label("Shadows");
                n.note(ui.checkbox(&mut l.shadows, ""), "Edit shadows");
                ui.end_row();
            }
            Element::Object(o) => {
                transform(ui, &mut o.transform, cell, &mut n);
                ui.label("Layer");
                n.note(
                    ui.add(egui::DragValue::new(&mut o.layer).speed(1.0)),
                    "Edit layer",
                );
                ui.end_row();
                ui.label("Flipped");
                n.note(ui.checkbox(&mut o.mirror, ""), "Flip");
                ui.end_row();
                ui.label("Shadow");
                n.note(ui.checkbox(&mut o.shadow, ""), "Edit shadow");
                ui.end_row();
                ui.label("Blocks light");
                n.note(ui.checkbox(&mut o.block_light, ""), "Edit light blocking");
                ui.end_row();
            }
            Element::Portal(p) => {
                transform(ui, &mut p.transform, cell, &mut n);
                ui.label("Closed");
                n.note(ui.checkbox(&mut p.closed, ""), "Edit closed");
                ui.end_row();
            }
            Element::Path(p) => {
                transform(ui, &mut p.transform, cell, &mut n);
                ui.label("Layer");
                n.note(
                    ui.add(egui::DragValue::new(&mut p.layer).speed(1.0)),
                    "Edit layer",
                );
                ui.end_row();
                ui.label("Width");
                n.note(
                    ui.add(
                        egui::DragValue::new(&mut p.width)
                            .speed(1.0)
                            .range(1.0..=4096.0),
                    ),
                    "Edit width",
                );
                ui.end_row();
                ui.label("Blocks light");
                n.note(ui.checkbox(&mut p.block_light, ""), "Edit light blocking");
                ui.end_row();
            }
            Element::Pattern(p) => {
                position(ui, &mut p.transform.position, cell, &mut n);
                ui.label("Layer");
                n.note(
                    ui.add(egui::DragValue::new(&mut p.layer).speed(1.0)),
                    "Edit layer",
                );
                ui.end_row();
            }
        }
    });

    // Portals face along `direction` when it's set; keep it in step with
    // an edited rotation.
    if let (Element::Portal(before), Element::Portal(after)) = (e, &mut out)
        && after.transform.rotation != before.transform.rotation
        && let Some(d) = &mut after.direction
    {
        *d = glam::Vec2::from_angle(after.transform.rotation) * d.length();
    }

    n.edit.map(|(label, merge)| (out, label, merge))
}

/// Which edit, if any, the widgets made this frame.
#[derive(Default)]
struct Notes {
    edit: Option<(&'static str, bool)>,
}

impl Notes {
    fn note(&mut self, r: egui::Response, label: &'static str) {
        if r.changed() {
            self.edit = Some((label, r.dragged() && !r.drag_started()));
        }
    }
}

fn position(ui: &mut egui::Ui, p: &mut glam::Vec2, cell: f32, note: &mut Notes) {
    ui.label("Position");
    ui.horizontal(|ui| {
        for v in [&mut p.x, &mut p.y] {
            let mut cells = *v / cell;
            let r = ui.add(egui::DragValue::new(&mut cells).speed(0.01).max_decimals(3));
            if r.changed() {
                *v = cells * cell;
            }
            note.note(r, "Edit position");
        }
    });
    ui.end_row();
}

fn rotation(ui: &mut egui::Ui, radians: &mut f32, note: &mut Notes) {
    ui.label("Rotation");
    let mut degrees = radians.to_degrees().rem_euclid(360.0);
    let r = ui.add(
        egui::DragValue::new(&mut degrees)
            .speed(1.0)
            .max_decimals(1)
            .suffix("°"),
    );
    if r.changed() {
        *radians = degrees.to_radians();
    }
    note.note(r, "Edit rotation");
    ui.end_row();
}

fn transform(ui: &mut egui::Ui, t: &mut Transform, cell: f32, note: &mut Notes) {
    position(ui, &mut t.position, cell, note);
    rotation(ui, &mut t.rotation, note);
    ui.label("Scale");
    // Uniform scale; non-uniform imported scales keep their aspect.
    let mut s = t.scale.x;
    let r = ui.add(
        egui::DragValue::new(&mut s)
            .speed(0.01)
            .range(0.01..=100.0)
            .max_decimals(3),
    );
    if r.changed() && t.scale.x != 0.0 {
        t.scale *= s / t.scale.x;
    }
    note.note(r, "Edit scale");
    ui.end_row();
}
