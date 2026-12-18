//! Property editor for the selected element, or the settings a group of
//! same-kind elements share.

use eframe::egui;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{Element, Kind};
use mappie_doc::{
    BlockedSide, Blocks, Color, Glow, Height, Layer, Lighting, Object, PathShadow, PortalKind,
    Roof, RoofKind, ShadowSide, Transform,
};

use crate::objects::layer_ui;
use crate::roofs;
use crate::theme;

/// An edited copy of the element, the undo label, and whether it continues
/// the previous frame's edit (a value being dragged), so it can be merged
/// into one undo step.
pub type Edited = (Element, &'static str, bool);

/// The art of `e`, if it's something that can be swapped for other art.
pub fn art(e: &Element) -> Option<&str> {
    match e {
        Element::Tiles(t) => Some(&t.tileset),
        Element::Pattern(p) => Some(&p.texture),
        Element::Wall(w) => Some(&w.texture),
        Element::Path(p) => Some(&p.texture),
        _ => None,
    }
}

/// `e` drawn with `texture` instead. A path as wide as its old art is tall
/// stays that way with the new art; one set to another width keeps it. In the
/// same way, what has the colour its old art comes in takes the new art's:
/// `own` gives that for a wall, floor or pattern.
pub fn with_art(
    e: &Element,
    texture: &str,
    height: impl Fn(&str) -> Option<f32>,
    own: impl Fn(&str) -> Color,
) -> Element {
    let mut out = e.clone();
    let swap = |art: &mut String, color: &mut Color| {
        if *color == own(art) {
            *color = own(texture);
        }
        *art = texture.to_owned();
    };
    match &mut out {
        Element::Tiles(t) => swap(&mut t.tileset, &mut t.color),
        Element::Pattern(p) => swap(&mut p.texture, &mut p.color),
        Element::Wall(w) => swap(&mut w.texture, &mut w.color),
        Element::Path(p) => {
            if let (Some(old), Some(new)) = (height(&p.texture), height(texture))
                && (p.width - old).abs() < 0.5
            {
                p.width = new;
            }
            p.texture = texture.to_owned();
        }
        _ => {}
    }
    out
}

/// Shows the properties of `e` that are changed most: where it is, how big,
/// which layer it's on. The rest folds away under them ([`more_ui`]).
/// Positions and ranges are in grid cells; `layers` are its level's named
/// layers.
///
/// `water` is whether the level has any, for objects to stand in.
pub fn ui(
    ui: &mut egui::Ui,
    e: &Element,
    cell: f32,
    layers: &[Layer],
    water: bool,
) -> Option<Edited> {
    // Its rows are the same for one as for several ([`roof_rows`]).
    if e.kind() == Kind::Roof {
        return None;
    }
    let mut out = e.clone();
    let mut n = Notes::default();

    let texture: &str = match e {
        Element::Tiles(t) => &t.tileset,
        Element::Pattern(p) => &p.texture,
        Element::Path(p) => &p.texture,
        Element::Object(o) => &o.texture,
        Element::Wall(w) => &w.texture,
        Element::Portal(p) => &p.texture,
        Element::Light(l) => &l.texture,
        Element::Roof(r) => r.kind.name(),
    };
    let file = texture.rsplit('/').next().unwrap_or(texture);
    let name = file
        .rsplit_once('.')
        .map_or(file, |(s, _)| s)
        .replace('_', " ");
    // Floors, patterns, walls and paths have the button for changing their
    // art instead.
    if art(e).is_none() {
        ui.add(egui::Label::new(name).truncate())
            .on_hover_text(texture);
    }

    theme::form(ui, "inspector", |ui| {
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
                if theme::color_button(ui, &mut l.color).changed() {
                    // The picker changes the color every frame while open.
                    n.edit = Some(("Edit color", true));
                }
                ui.end_row();
            }
            Element::Object(o) => {
                transform(ui, &mut o.transform, cell, &mut n);
                layer_row(ui, &mut o.layer, layers, &mut n);
                ui.label("Flipped");
                n.note(ui.checkbox(&mut o.mirror, ""), "Flip");
                ui.end_row();
                ui.label("Shadow");
                n.note(ui.checkbox(&mut o.shadow, ""), "Edit shadow");
                ui.end_row();
                if water || o.in_water {
                    let label = ui.label(IN_WATER).on_hover_text(IN_WATER_HINT);
                    n.note(
                        ui.checkbox(&mut o.in_water, "")
                            .labelled_by(label.id)
                            .on_hover_text(IN_WATER_HINT),
                        IN_WATER_UNDO,
                    );
                    ui.end_row();
                }
            }
            // Their colour comes after (`tint::rows`), and what a wall blocks
            // is with the rest that folds away.
            Element::Tiles(_) | Element::Wall(_) | Element::Roof(_) => {}
            Element::Portal(p) => {
                // Ones in walls go where their wall says; drag to slide them.
                if p.wall.is_none() {
                    transform(ui, &mut p.transform, cell, &mut n);
                }
                let label = ui.label("Closed");
                n.note(
                    ui.checkbox(&mut p.closed, "").labelled_by(label.id),
                    "Edit closed",
                );
                ui.end_row();
                let label = ui.label("Kind");
                if let Some(k) = kind_ui(ui, p.kind(), label.id) {
                    p.kind = Some(k);
                    n.edit = Some(("Edit kind", false));
                }
                ui.end_row();
            }
            Element::Path(p) => {
                transform(ui, &mut p.transform, cell, &mut n);
                layer_row(ui, &mut p.layer, layers, &mut n);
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
                let mut shadows = [p.shadow];
                if let Some(edit) = path_shadow_rows(ui, &mut shadows) {
                    [p.shadow] = shadows;
                    n.edit = Some(edit);
                }
            }
            Element::Pattern(p) => {
                position(ui, &mut p.transform.position, cell, &mut n);
                layer_row(ui, &mut p.layer, layers, &mut n);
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

/// Chooses what a portal is; gives the choice if it changed.
/// The undo label for moving something to another layer.
const LAYER_UNDO: &str = "Edit layer";

fn layer_row(ui: &mut egui::Ui, layer: &mut i32, layers: &[Layer], n: &mut Notes) {
    let label = ui.label("Layer");
    if let Some((z, merge)) = layer_ui(ui, "layer", Some(*layer), layers, label.id) {
        *layer = z;
        n.edit = Some((LAYER_UNDO, merge));
    }
    ui.end_row();
}

/// The layer `e` draws on, if its kind has them.
fn layer_of(e: &mut Element) -> Option<&mut i32> {
    match e {
        Element::Pattern(p) => Some(&mut p.layer),
        Element::Path(p) => Some(&mut p.layer),
        Element::Object(o) => Some(&mut o.layer),
        _ => None,
    }
}

fn kind_ui(ui: &mut egui::Ui, current: PortalKind, label: egui::Id) -> Option<PortalKind> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt("portal kind")
        .selected_text(current.name())
        .show_ui(ui, |ui| {
            for k in PortalKind::ALL {
                if ui.selectable_label(current == k, k.name()).clicked() && current != k {
                    chosen = Some(k);
                }
            }
        })
        .response
        .labelled_by(label)
        .on_hover_text(
            "For tabletop apps: a door opens and shuts, a window can be seen \
             through, an archway is an opening with nothing in it. Guessed from \
             the picture until chosen.",
        );
    chosen
}

/// The undo label for changing what something blocks.
pub const BLOCKS_UNDO: &str = "Edit blocking";

/// A dropdown of what something blocks: nothing, vision only, or light and
/// vision. `None` shows as mixed, for a group that doesn't agree. Returns
/// the choice when one is made. `label` names it for screen readers.
pub fn blocks_ui(
    ui: &mut egui::Ui,
    id: &str,
    current: Option<Blocks>,
    label: egui::Id,
) -> Option<Blocks> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(current.map_or("Mixed", Blocks::name))
        .show_ui(ui, |ui| {
            for b in Blocks::ALL {
                if ui.selectable_label(current == Some(b), b.name()).clicked() && current != Some(b)
                {
                    chosen = Some(b);
                }
            }
        })
        .response
        .labelled_by(label)
        .on_hover_text(
            "Light and vision: casts shadows, and players can't see past it.\n\
             Vision only: light goes through, but players can't see past it \
             in tabletop apps.",
        );
    chosen
}

/// The undo label for changing how tall something is.
pub const HEIGHT_UNDO: &str = "Edit height";

/// How tall something that blocks light is, in cells: "Full" (as tall as
/// the walls, `wall_height`) until it's changed, with a button to go back
/// to that. `None` shows as mixed, for a group that doesn't agree. Off
/// unless `usable`. Returns the new height when it's changed, and whether
/// it's a drag going on (to fold into one undo step). `label` names it for
/// screen readers.
pub fn height_ui(
    ui: &mut egui::Ui,
    id: &str,
    current: Option<Height>,
    usable: bool,
    wall_height: f32,
    label: egui::Id,
) -> Option<(Height, bool)> {
    let about = format!(
        "How tall it is. Full is as tall as the walls ({wall_height} \
         cells, Map › Lighting) and blocks light completely, as \
         walls do. Lower, its shadows end, shorter the lower it is \
         and the higher the light, and bounced light passes over \
         it. Taller, it stands over the walls, in the way of the sun \
         and of lights hung above the walls."
    );
    let off = "Only for what blocks light both ways: set Blocks to Light \
               and vision, and Direction to Both ways.";
    height_row(ui, id, current, usable, wall_height, label, &about, off)
}

/// [`height_ui`] saying `about` when it's pointed at, or `off` when it
/// isn't usable.
#[allow(clippy::too_many_arguments)]
pub fn height_row(
    ui: &mut egui::Ui,
    id: &str,
    current: Option<Height>,
    usable: bool,
    wall_height: f32,
    label: egui::Id,
    about: &str,
    off: &str,
) -> Option<(Height, bool)> {
    let mut chosen = None;
    ui.add_enabled_ui(usable, |ui| {
        ui.horizontal(|ui| {
            ui.push_id(id, |ui| {
                let mut value = current.map_or(wall_height, |h| h.cells_with(wall_height));
                let drag = egui::DragValue::new(&mut value)
                    .speed(0.05)
                    .range(Height::MIN..=Height::MAX);
                let drag = match current {
                    None => drag.custom_formatter(|_, _| "Mixed".to_owned()),
                    Some(Height::Full) => drag.custom_formatter(|_, _| "Full".to_owned()),
                    Some(Height::Cells(_)) => drag.suffix(" cells"),
                };
                let r = ui
                    .add(drag)
                    .labelled_by(label)
                    .on_hover_text(about)
                    .on_disabled_hover_text(off);
                if r.changed() {
                    chosen = Some((Height::cells_tall(value), r.dragged() && !r.drag_started()));
                }
                if current != Some(Height::Full)
                    && ui
                        .button("Full")
                        .on_hover_text(format!(
                            "As tall as the walls ({wall_height} cells), whatever \
                             they're set to."
                        ))
                        .clicked()
                {
                    chosen = Some((Height::Full, false));
                }
            });
        });
    });
    chosen
}

/// What roofs and openings have to set, for `group`, if it's only those.
/// What they don't agree on shows as mixed, and changing it sets it for
/// all. Returns the edited copies, the undo label and whether to fold it
/// into the last step.
pub fn roof_rows(
    ui: &mut egui::Ui,
    group: &[Element],
    wall_height: f32,
) -> Option<(Vec<Element>, &'static str, bool)> {
    let mut roofs: Vec<Roof> = group
        .iter()
        .map(|e| match e {
            Element::Roof(r) => Some(r.clone()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let first = roofs.first()?.clone();
    let mut edit = None;
    theme::form(ui, "roof inspector", |ui| {
        ui.label("Kind");
        let same = roofs.iter().all(|r| r.kind == first.kind);
        if let Some(kind) = roofs::kind_ui(ui, same.then_some(first.kind)) {
            roofs.iter_mut().for_each(|r| r.kind = kind);
            edit = Some((roofs::UNDO_KIND, false));
        }
        ui.end_row();
        let label = ui.label("Height");
        let same = roofs.iter().all(|r| r.height == first.height);
        let usable = roofs.iter().any(|r| r.kind == RoofKind::Roof);
        let height = same.then_some(first.height);
        let chosen = roofs::height_ui(ui, "height", height, usable, wall_height, label.id);
        if let Some((height, merge)) = chosen {
            roofs.iter_mut().for_each(|r| r.height = height);
            edit = Some((roofs::UNDO_HEIGHT, merge));
        }
        ui.end_row();
    });
    let (label, merge) = edit?;
    Some((roofs.into_iter().map(Element::Roof).collect(), label, merge))
}

/// The undo label for changing how high a light hangs.
pub const LIGHT_HEIGHT_UNDO: &str = "Edit light height";

/// The "Height" row of a light's form: the map's light height until it's
/// changed here, and a button to go back to it.
fn light_height_row(ui: &mut egui::Ui, height: &mut Option<f32>, map: f32, n: &mut Notes) {
    let label = ui.label("Height");
    ui.horizontal(|ui| {
        let mut value = height.unwrap_or(map);
        let r = ui
            .add(
                egui::DragValue::new(&mut value)
                    .speed(0.05)
                    .range(0.1..=20.0)
                    .suffix(" cells"),
            )
            .labelled_by(label.id)
            .on_hover_text(
                "How high it hangs. Higher lights shorten the shadows of what's \
                 lower than full height.",
            );
        if r.changed() {
            *height = Some(value);
        }
        n.note(r, LIGHT_HEIGHT_UNDO);
        if height.is_some()
            && ui
                .button("Reset")
                .on_hover_text(format!("Use the map's light height, {map} cells."))
                .clicked()
        {
            *height = None;
            n.edit = Some((LIGHT_HEIGHT_UNDO, false));
        }
    });
    ui.end_row();
}

/// The undo labels for changing which way something blocks.
pub const SIDE_UNDO: &str = "Edit direction";
pub const FLIP_SIDE_UNDO: &str = "Flip direction";

/// A change to which way walls or paths block.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SideChange {
    Both,
    OneWay,
    Flip,
}

impl SideChange {
    fn apply(self, side: &mut BlockedSide) {
        *side = match self {
            SideChange::Both => BlockedSide::Both,
            // Either side to start with; the arrows show which, and Flip
            // turns them round.
            SideChange::OneWay if side.is_both() => BlockedSide::Right,
            SideChange::OneWay => *side,
            SideChange::Flip => side.flipped(),
        };
    }

    fn undo_label(self) -> &'static str {
        match self {
            SideChange::Flip => FLIP_SIDE_UNDO,
            _ => SIDE_UNDO,
        }
    }
}

/// Both ways or one way, and a button turning one-way round. `one_way` is
/// `None` for a group that doesn't agree; `can_flip` is whether any is one
/// way. Off when what it's for blocks nothing. Returns the change when one
/// is made. `label` names it for screen readers.
fn side_ui(
    ui: &mut egui::Ui,
    id: &str,
    one_way: Option<bool>,
    can_flip: bool,
    usable: bool,
    label: egui::Id,
) -> Option<SideChange> {
    let mut chosen = None;
    let name = |one_way: bool| if one_way { "One way" } else { "Both ways" };
    ui.add_enabled_ui(usable, |ui| {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(one_way.map_or("Mixed", name))
                .show_ui(ui, |ui| {
                    for (v, change) in [(false, SideChange::Both), (true, SideChange::OneWay)] {
                        if ui.selectable_label(one_way == Some(v), name(v)).clicked()
                            && one_way != Some(v)
                        {
                            chosen = Some(change);
                        }
                    }
                })
                .response
                .labelled_by(label)
                .on_hover_text(
                    "One way: sight and light are stopped from one side only, \
                     as a cliff stops them from its foot but not its top. \
                     Arrows across the selected line show the way they get \
                     through.",
                )
                .on_disabled_hover_text("It blocks nothing.");
            let flip = ui
                .add_enabled(can_flip, egui::Button::new("Flip"))
                .on_hover_text("Turn round which way sight and light get through.");
            if flip.clicked() {
                chosen = Some(SideChange::Flip);
            }
        });
    });
    chosen
}

/// What `e` blocks and which way, if it's a wall or path.
fn side_of(e: &mut Element) -> Option<(Blocks, &mut BlockedSide)> {
    match e {
        Element::Path(p) => Some((p.blocks, &mut p.blocked_side)),
        Element::Wall(w) => Some((w.blocks, &mut w.blocked_side)),
        _ => None,
    }
}

/// Whether something blocking `blocks` on `side` is lit with its height:
/// one-way lines stop light as lines, however tall.
fn has_height(blocks: Blocks, side: BlockedSide) -> bool {
    blocks.light() && !side.one_way()
}

/// Whether `e`'s height counts ([`has_height`]), and its height, if it's
/// something that can be lower than full.
fn height_of(e: &mut Element) -> Option<(bool, &mut Height)> {
    match e {
        Element::Object(o) => Some((has_height(o.blocks, BlockedSide::Both), &mut o.height)),
        Element::Path(p) => Some((has_height(p.blocks, p.blocked_side), &mut p.height)),
        _ => None,
    }
}

/// What `e` blocks, if it's something that can block.
fn blocks_of(e: &mut Element) -> Option<&mut Blocks> {
    match e {
        Element::Object(o) => Some(&mut o.blocks),
        Element::Path(p) => Some(&mut p.blocks),
        Element::Wall(w) => Some(&mut w.blocks),
        _ => None,
    }
}

/// The tick that stands objects in the level's water.
pub const IN_WATER: &str = "In water";
pub const IN_WATER_HINT: &str = "The water stops at its outline, with foam and ripples around it, \
                                 as for a rock or a post. Leave it off for bridges and the like.";
pub const IN_WATER_UNDO: &str = "Edit in water";

/// How much an object sways ([`Object::wiggle`]).
pub const WIGGLE: &str = "Wiggle";
pub const WIGGLE_HINT: &str = "Sways its art a little, as if in a breeze, while View > Animation \
                               is on. For trees, plants, flags and the like.";
pub const WIGGLE_UNDO: &str = "Edit wiggle";

/// A slider for how much an object wiggles, as a percentage.
pub fn wiggle_slider(wiggle: &mut f32) -> egui::Slider<'_> {
    egui::Slider::new(wiggle, 0.0..=Object::MAX_WIGGLE)
        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
        .custom_parser(|s| {
            let n: f64 = s.trim().trim_end_matches('%').trim().parse().ok()?;
            Some(n / 100.0)
        })
}

/// An on/off setting that a group of elements can share.
#[derive(Clone, Copy)]
enum Toggle {
    Flipped,
    Shadow,
    InWater,
    Closed,
}

impl Toggle {
    /// The toggles elements of `kind` have, in inspector order.
    fn of(kind: Kind) -> &'static [Toggle] {
        match kind {
            Kind::Object => &[Toggle::Flipped, Toggle::Shadow, Toggle::InWater],
            Kind::Portal => &[Toggle::Closed],
            Kind::Path | Kind::Wall | Kind::Tiles | Kind::Pattern | Kind::Light | Kind::Roof => &[],
        }
    }

    fn label(self) -> &'static str {
        match self {
            Toggle::Flipped => "Flipped",
            Toggle::Shadow => "Shadow",
            Toggle::InWater => IN_WATER,
            Toggle::Closed => "Closed",
        }
    }

    fn undo_label(self) -> &'static str {
        match self {
            Toggle::Flipped => "Flip",
            Toggle::Shadow => "Edit shadow",
            Toggle::InWater => IN_WATER_UNDO,
            Toggle::Closed => "Edit closed",
        }
    }

    fn hint(self) -> Option<&'static str> {
        match self {
            Toggle::InWater => Some(IN_WATER_HINT),
            Toggle::Flipped | Toggle::Shadow | Toggle::Closed => None,
        }
    }

    fn field(self, e: &mut Element) -> Option<&mut bool> {
        match (self, e) {
            (Toggle::Flipped, Element::Object(o)) => Some(&mut o.mirror),
            (Toggle::Shadow, Element::Object(o)) => Some(&mut o.shadow),
            (Toggle::InWater, Element::Object(o)) => Some(&mut o.in_water),
            (Toggle::Closed, Element::Portal(p)) => Some(&mut p.closed),
            _ => None,
        }
    }
}

/// Shows the layer a group of elements is on (one of `layers`, or a
/// number) and, if they're all of one kind, the toggles they share. A
/// setting only some of them have shows as mixed; changing it sets it for
/// all. The rest folds away under these ([`more_ui`]). `water` is as for
/// [`ui`]. Returns the edited copies and the undo label.
pub fn group_ui(
    ui: &mut egui::Ui,
    group: &[Element],
    layers: &[Layer],
    water: bool,
) -> Option<(Vec<Element>, &'static str, bool)> {
    let kind = group.first()?.kind();
    let mut edited = None;
    theme::form(ui, "group inspector", |ui| {
        let mut copies = group.to_vec();
        let on: Vec<i32> = copies.iter_mut().filter_map(layer_of).map(|l| *l).collect();
        if let Some(&first) = on.first() {
            let shared = on.iter().all(|&l| l == first).then_some(first);
            let label = ui.label("Layer");
            if let Some((z, merge)) = layer_ui(ui, "group layer", shared, layers, label.id) {
                for e in &mut copies {
                    if let Some(l) = layer_of(e) {
                        *l = z;
                    }
                }
                edited = Some((copies, LAYER_UNDO, merge));
            }
            ui.end_row();
        }
        // The rest is for groups of one kind.
        if group.iter().any(|e| e.kind() != kind) {
            return;
        }
        for &toggle in Toggle::of(kind) {
            let mut copies = group.to_vec();
            let on = copies
                .iter_mut()
                .filter_map(|e| toggle.field(e))
                .filter(|v| **v)
                .count();
            if matches!(toggle, Toggle::InWater) && !water && on == 0 {
                continue;
            }
            let mut all = on == copies.len();
            let mut label = ui.label(toggle.label());
            let mixed = on > 0 && !all;
            let mut r = ui
                .add(egui::Checkbox::without_text(&mut all).indeterminate(mixed))
                .labelled_by(label.id);
            if let Some(hint) = toggle.hint() {
                label = label.on_hover_text(hint);
                r = r.on_hover_text(hint);
            }
            if r.changed() {
                for e in &mut copies {
                    if let Some(v) = toggle.field(e) {
                        *v = all;
                    }
                }
                edited = Some((copies, toggle.undo_label(), false));
            }
            ui.end_row();
        }
        let mut copies = group.to_vec();
        let mut shadows: Vec<Option<PathShadow>> = copies
            .iter_mut()
            .filter_map(path_shadow_of)
            .map(|s| *s)
            .collect();
        if !shadows.is_empty()
            && let Some((label, merge)) = path_shadow_rows(ui, &mut shadows)
        {
            for (v, s) in copies.iter_mut().filter_map(path_shadow_of).zip(shadows) {
                *v = s;
            }
            edited = Some((copies, label, merge));
        }
    });
    edited
}

/// The shade `e` throws, if it's a path.
fn path_shadow_of(e: &mut Element) -> Option<&mut Option<PathShadow>> {
    match e {
        Element::Path(p) => Some(&mut p.shadow),
        _ => None,
    }
}

/// The rows for the shade paths throw, as in [`path_shadow_rows`].
pub const PATH_SHADOW: &str = "Shadow";
pub const PATH_SHADOW_SIDE: &str = "Falls on";
pub const PATH_SHADOW_STRENGTH: &str = "Darkness";
pub const PATH_SHADOW_REACH: &str = "Reach";
pub const PATH_SHADOW_ON_ART: &str = "On the path";

/// Rows of a form for the shade paths throw (`shadows`, one for each):
/// whether they do, and if they all do, the side, darkness (beside the path
/// and on it) and reach of the first's, which changing sets for all. Returns the undo label and
/// whether it continues the last frame's edit.
pub fn path_shadow_rows(
    ui: &mut egui::Ui,
    shadows: &mut [Option<PathShadow>],
) -> Option<(&'static str, bool)> {
    let mut edit = None;
    let on = shadows.iter().flatten().count();
    let mut all = on > 0 && on == shadows.len();
    let label = ui.label(PATH_SHADOW);
    let r = ui
        .add(egui::Checkbox::without_text(&mut all).indeterminate(on > 0 && on < shadows.len()))
        .labelled_by(label.id)
        .on_hover_text(
            "Darkens what's beneath it along its outline, fading out, and the path itself \
             towards that side, to make it look tall: for cliffs and walls. The same in any \
             light. Only Mappie draws this.",
        );
    if r.changed() {
        for s in shadows.iter_mut() {
            *s = all.then(|| s.unwrap_or_default());
        }
        edit = Some((
            if all {
                "Turn shadow on"
            } else {
                "Turn shadow off"
            },
            false,
        ));
    }
    ui.end_row();
    let Some(&Some(first)) = shadows.first() else {
        return edit;
    };
    if shadows.iter().any(Option::is_none) {
        return edit;
    }

    let label = ui.label(PATH_SHADOW_SIDE);
    ui.horizontal(|ui| {
        let name = |one: bool| if one { "One side" } else { "Both sides" };
        let one = |s: &PathShadow| s.side != ShadowSide::Both;
        let same = shadows.iter().flatten().all(|s| one(s) == one(&first));
        egui::ComboBox::from_id_salt("path shadow side")
            .selected_text(if same { name(one(&first)) } else { "Mixed" })
            .show_ui(ui, |ui| {
                for v in [false, true] {
                    let chosen = same && one(&first) == v;
                    if ui.selectable_label(chosen, name(v)).clicked() && !chosen {
                        for s in shadows.iter_mut().flatten() {
                            s.side = match (v, s.side) {
                                (false, _) => ShadowSide::Both,
                                // Where a cliff's art has its foot.
                                (true, ShadowSide::Both) => ShadowSide::Right,
                                (true, side) => side,
                            };
                        }
                        edit = Some(("Edit shadow side", false));
                    }
                }
            })
            .response
            .labelled_by(label.id)
            .on_hover_text("One side suits a cliff, whose top shouldn't be in its own shadow.");
        let flip = ui
            .add_enabled(shadows.iter().flatten().any(one), egui::Button::new("Flip"))
            .on_hover_text("Put the shadow on the other side.");
        if flip.clicked() {
            for s in shadows.iter_mut().flatten() {
                s.side = s.side.flipped();
            }
            edit = Some(("Flip shadow", false));
        }
    });
    ui.end_row();

    let label = ui.label(PATH_SHADOW_STRENGTH);
    let mut percent = first.strength * 100.0;
    let r = ui
        .add(
            egui::Slider::new(&mut percent, 0.0..=100.0)
                .max_decimals(0)
                .suffix("%"),
        )
        .labelled_by(label.id)
        .on_hover_text("How dark it is right beside the path.");
    if r.changed() {
        for s in shadows.iter_mut().flatten() {
            s.strength = percent / 100.0;
        }
        edit = Some(("Edit shadow darkness", r.dragged() && !r.drag_started()));
    }
    ui.end_row();

    let label = ui.label(PATH_SHADOW_ON_ART);
    let mut percent = first.on_art * 100.0;
    let r = ui
        .add(
            egui::Slider::new(&mut percent, 0.0..=100.0)
                .max_decimals(0)
                .suffix("%"),
        )
        .labelled_by(label.id)
        .on_hover_text(
            "How dark the path itself gets towards its edge, on the side the shadow falls: \
             a cliff's face towards its foot. None at 0%.",
        );
    if r.changed() {
        for s in shadows.iter_mut().flatten() {
            s.on_art = percent / 100.0;
        }
        edit = Some(("Edit shadow on the path", r.dragged() && !r.drag_started()));
    }
    ui.end_row();

    let label = ui.label(PATH_SHADOW_REACH);
    let mut reach = first.reach;
    let r = ui
        .add(
            egui::Slider::new(&mut reach, PathShadow::MIN_REACH..=PathShadow::MAX_REACH)
                .logarithmic(true)
                .max_decimals(2)
                .suffix(" cells"),
        )
        .labelled_by(label.id)
        .on_hover_text(
            "How far from the path's edge it fades out, both ways. Further looks taller.",
        );
    if r.changed() {
        for s in shadows.iter_mut().flatten() {
            s.reach = reach;
        }
        edit = Some(("Edit shadow reach", r.dragged() && !r.drag_started()));
    }
    ui.end_row();
    edit
}

/// The groups of settings that fold away under a selection's.
pub const BLOCKING: &str = "Light blocking";
pub const SHADOWS: &str = "Shadows";
pub const GLOW: &str = "Glow";

/// The settings of one element, or of several of one kind, that are left
/// alone more often than not, each group folded away under its title:
/// what they block and how tall they stand, how a light casts shadows,
/// and how they glow. A group's title says how it's set while it's shut.
/// `lighting` is the map's, for the heights walls stand and lights hang
/// at; `glow_start` gives the colour a glow starts with ([`glow_start`]).
/// Returns the edited copies and the undo label.
pub fn more_ui(
    ui: &mut egui::Ui,
    group: &[Element],
    lighting: &Lighting,
    glow_start: &dyn Fn(&Element) -> Color,
) -> Option<(Vec<Element>, &'static str, bool)> {
    let kind = group.first()?.kind();
    if group.iter().any(|e| e.kind() != kind) {
        return None;
    }
    let mut edited = None;

    let mut copies = group.to_vec();
    let blocking: Vec<Blocks> = copies
        .iter_mut()
        .filter_map(blocks_of)
        .map(|b| *b)
        .collect();
    if let Some(&first) = blocking.first() {
        let shared = blocking.iter().all(|&b| b == first).then_some(first);
        let note = match shared {
            None => "mixed",
            Some(Blocks::None) => "nothing",
            Some(Blocks::Vision) => "vision only",
            Some(Blocks::LightAndVision) => "light and vision",
        };
        let rows = |ui: &mut egui::Ui| {
            theme::form(ui, "blocking", |ui| {
                blocking_rows(ui, group, shared, lighting.wall_height)
            })
        };
        // Blocking is most of what a wall is for, and it has little else to
        // set, so a wall's is never folded away.
        if kind == Kind::Wall {
            theme::section(ui, BLOCKING);
            edited = rows(ui).or(edited);
        } else {
            theme::fold(ui, BLOCKING, note, false, |ui| {
                edited = rows(ui).or(edited.take());
            });
        }
    }

    if let [Element::Light(light)] = group {
        let mut l = light.clone();
        let mut n = Notes::default();
        let note = if l.shadows { "" } else { "off" };
        theme::fold(ui, SHADOWS, note, false, |ui| {
            theme::form(ui, "light shadows", |ui| {
                let label = ui.label("Shadows");
                let shadows = ui
                    .checkbox(&mut l.shadows, "")
                    .labelled_by(label.id)
                    .on_hover_text("Walls and other blockers cast shadows from this light.");
                n.note(shadows, "Edit shadows");
                ui.end_row();
                light_height_row(ui, &mut l.height, lighting.light_height, &mut n);
            });
        });
        if let Some((label, merge)) = n.edit {
            edited = Some((vec![Element::Light(l)], label, merge));
        }
    }

    let mut copies = group.to_vec();
    let mut glows: Vec<Option<Glow>> = copies.iter_mut().filter_map(glow_of).map(|g| *g).collect();
    if glows.len() == group.len() {
        let glowing = glows.iter().filter(|g| g.is_some()).count();
        let note = match glowing {
            0 => "",
            n if n == glows.len() => "on",
            _ => "some",
        };
        theme::fold(ui, GLOW, note, false, |ui| {
            theme::form(ui, "glow", |ui| {
                let start = |i: usize| glow_start(&group[i]);
                if let Some((label, merge)) = glow_rows(ui, &mut glows, &start) {
                    for (e, g) in copies.iter_mut().zip(&glows) {
                        if let Some(v) = glow_of(e) {
                            *v = *g;
                        }
                    }
                    edited = Some((std::mem::take(&mut copies), label, merge));
                }
            });
        });
    }

    let mut copies = group.to_vec();
    let wiggles: Vec<f32> = copies
        .iter_mut()
        .filter_map(wiggle_of)
        .map(|w| *w)
        .collect();
    if let Some(&first) = wiggles.first() {
        let note = if wiggles.iter().all(|&w| w <= 0.0) {
            String::new()
        } else if wiggles.iter().all(|&w| w == first) {
            format!("{:.0}%", first * 100.0)
        } else {
            "mixed".to_owned()
        };
        theme::fold(ui, WIGGLE, &note, false, |ui| {
            theme::form(ui, "wiggle", |ui| {
                let mut wiggle = first;
                let label = ui.label("Amount").on_hover_text(WIGGLE_HINT);
                let r = ui
                    .add(wiggle_slider(&mut wiggle))
                    .labelled_by(label.id)
                    .on_hover_text(WIGGLE_HINT);
                if r.changed() {
                    for v in copies.iter_mut().filter_map(wiggle_of) {
                        *v = wiggle;
                    }
                    let merge = r.dragged() && !r.drag_started();
                    edited = Some((std::mem::take(&mut copies), WIGGLE_UNDO, merge));
                }
                ui.end_row();
            });
        });
    }
    edited
}

/// How much `e` wiggles, if it's an object.
fn wiggle_of(e: &mut Element) -> Option<&mut f32> {
    match e {
        Element::Object(o) => Some(&mut o.wiggle),
        _ => None,
    }
}

/// The rows of a form for what `group` blocks (`shared`, if they agree),
/// how tall they stand and which way they block.
fn blocking_rows(
    ui: &mut egui::Ui,
    group: &[Element],
    shared: Option<Blocks>,
    wall_height: f32,
) -> Option<(Vec<Element>, &'static str, bool)> {
    let mut edited = None;
    let mut copies = group.to_vec();
    let label = ui.label("Blocks");
    if let Some(b) = blocks_ui(ui, "blocks", shared, label.id) {
        for e in &mut copies {
            if let Some(v) = blocks_of(e) {
                *v = b;
            }
        }
        edited = Some((copies, BLOCKS_UNDO, false));
    }
    ui.end_row();

    let mut copies = group.to_vec();
    let heights: Vec<(bool, Height)> = copies
        .iter_mut()
        .filter_map(height_of)
        .map(|(b, h)| (b, *h))
        .collect();
    if let Some(&(_, first)) = heights.first() {
        let shared = heights.iter().all(|(_, h)| *h == first).then_some(first);
        let usable = heights.iter().any(|(usable, _)| *usable);
        let label = ui.label("Height");
        let chosen = height_ui(ui, "height", shared, usable, wall_height, label.id);
        if let Some((h, merge)) = chosen {
            for e in &mut copies {
                if let Some((_, v)) = height_of(e) {
                    *v = h;
                }
            }
            edited = Some((copies, HEIGHT_UNDO, merge));
        }
        ui.end_row();
    }

    let mut copies = group.to_vec();
    let sides: Vec<(Blocks, BlockedSide)> = copies
        .iter_mut()
        .filter_map(side_of)
        .map(|(b, s)| (b, *s))
        .collect();
    if let Some(&(_, first)) = sides.first() {
        let one_way = sides
            .iter()
            .all(|(_, s)| s.one_way() == first.one_way())
            .then_some(first.one_way());
        let can_flip = sides.iter().any(|(_, s)| s.one_way());
        let usable = sides.iter().any(|(b, _)| *b != Blocks::None);
        let label = ui.label("Direction");
        if let Some(change) = side_ui(ui, "blocked side", one_way, can_flip, usable, label.id) {
            for e in &mut copies {
                if let Some((_, side)) = side_of(e) {
                    change.apply(side);
                }
            }
            edited = Some((copies, change.undo_label(), false));
        }
        ui.end_row();
    }
    edited
}

/// What glows of `e`, if it can.
fn glow_of(e: &mut Element) -> Option<&mut Option<Glow>> {
    match e {
        Element::Object(o) => Some(&mut o.glow),
        Element::Path(p) => Some(&mut p.glow),
        Element::Pattern(p) => Some(&mut p.glow),
        _ => None,
    }
}

/// The brightest strong colour in `texture`, which means reading all of it.
pub fn art_color(assets: &AssetLibrary, texture: &str) -> Option<Color> {
    let img = assets.load_image(texture).ok()?;
    let small = mappie_assets::shrink(img, GLOW_SAMPLE_SIZE);
    Some(mappie_render::glow::color_of(&small))
}

/// The colour a glow on `e` starts with: its art's brightest strong
/// colour, tinted as it's drawn. An object recoloured shows its custom
/// colour where its art is red, so a red glow starts with that instead, and
/// so does one on a pattern whose art `recolors` the same way.
///
/// `art` gives a texture's own colour ([`art_color`]). It's asked once for
/// each element of a group, so it should remember its answers: the
/// selection is often many copies of one thing.
pub fn glow_start(
    art: &dyn Fn(&str) -> Option<Color>,
    recolors: &dyn Fn(&str) -> bool,
    e: &Element,
) -> Color {
    let (texture, tint) = match e {
        Element::Object(o) => (&o.texture, Color::WHITE),
        Element::Path(p) => (&p.texture, Color::WHITE),
        Element::Pattern(p) => (&p.texture, p.color),
        _ => return Color::WHITE,
    };
    let Some(art) = art(texture) else {
        // Built-in art is plain white.
        return Color::rgba(tint.r, tint.g, tint.b, 255);
    };
    let custom = match e {
        Element::Object(o) => o.custom_color,
        Element::Pattern(p) => recolors(&p.texture).then_some(p.color),
        _ => None,
    };
    if let Some(c) = custom {
        let c = if art.r > art.g.max(art.b) { c } else { art };
        return Color::rgba(c.r, c.g, c.b, 255);
    }
    let times = |a: u8, b: u8| ((u16::from(a) * u16::from(b) + 127) / 255) as u8;
    Color::rgba(
        times(art.r, tint.r),
        times(art.g, tint.g),
        times(art.b, tint.b),
        255,
    )
}

/// How big art is made before its glow's colour is chosen from it.
const GLOW_SAMPLE_SIZE: u32 = 256;

/// Rows of a form for how `glows` glow, one per element: whether they do,
/// and if they all do, the first's colour, brightness and match, which
/// changing sets for all. `start(i)` gives the colour element `i`'s glow
/// starts with. Returns the undo label and whether it continues the last
/// frame's edit.
pub fn glow_rows(
    ui: &mut egui::Ui,
    glows: &mut [Option<Glow>],
    start: &dyn Fn(usize) -> Color,
) -> Option<(&'static str, bool)> {
    let mut edit = None;
    let on = glows.iter().filter(|g| g.is_some()).count();
    let mut all = on > 0 && on == glows.len();
    let label = ui.label("Glow");
    let r = ui
        .add(egui::Checkbox::without_text(&mut all).indeterminate(on > 0 && on < glows.len()))
        .labelled_by(label.id)
        .on_hover_text(
            "Shows in its own colours even in the dark, and lights what's near it. \
             Only Mappie draws this.",
        );
    if r.changed() {
        for (i, g) in glows.iter_mut().enumerate() {
            *g = if all {
                g.or_else(|| Some(Glow::of(start(i))))
            } else {
                None
            };
        }
        edit = Some((if all { "Turn glow on" } else { "Turn glow off" }, false));
    }
    ui.end_row();
    let Some(&Some(first)) = glows.first() else {
        return edit;
    };
    if glows.iter().any(Option::is_none) {
        return edit;
    }
    let set = |glows: &mut [Option<Glow>], f: &dyn Fn(&mut Glow, usize)| {
        for (i, g) in glows.iter_mut().enumerate() {
            if let Some(g) = g {
                f(g, i);
            }
        }
    };

    ui.label("Glow colour")
        .on_hover_text("The colour of the art that glows. Brighter, paler parts of it glow too.");
    ui.horizontal(|ui| {
        let c = first.color;
        let mut rgb = [c.r, c.g, c.b];
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            set(glows, &|g, _| {
                g.color = Color::rgba(rgb[0], rgb[1], rgb[2], 255)
            });
            // The picker changes the colour every frame while open.
            edit = Some(("Edit glow colour", true));
        }
        if ui
            .small_button("From art")
            .on_hover_text("Choose the art's brightest colour again")
            .clicked()
        {
            set(glows, &|g, i| g.color = start(i));
            edit = Some(("Edit glow colour", false));
        }
    });
    ui.end_row();

    let label = ui.label("Brightness");
    let mut strength = first.strength;
    let r = ui
        .add(
            egui::Slider::new(&mut strength, 0.0..=Glow::MAX_STRENGTH)
                .logarithmic(true)
                .smallest_positive(0.1)
                .max_decimals(2),
        )
        .labelled_by(label.id)
        .on_hover_text("1 shows it in its own colours, as in full light; more is brighter still");
    if r.changed() {
        set(glows, &|g, _| g.strength = strength);
        edit = Some(("Edit glow brightness", r.dragged() && !r.drag_started()));
    }
    ui.end_row();

    let label = ui.label("Glow match");
    let mut matching = first.matching;
    let r = ui
        .add(egui::Slider::new(&mut matching, 0.0..=1.0).max_decimals(2))
        .labelled_by(label.id)
        .on_hover_text(
            "How far from the glow colour the art still glows. All the way right, all of it does.",
        );
    if r.changed() {
        set(glows, &|g, _| g.matching = matching);
        edit = Some(("Edit glow match", r.dragged() && !r.drag_started()));
    }
    ui.end_row();
    edit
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
        for (axis, v) in [("X ", &mut p.x), ("Y ", &mut p.y)] {
            let mut cells = *v / cell;
            let r = ui.add(
                egui::DragValue::new(&mut cells)
                    .range(-theme::FAR..=theme::FAR)
                    .speed(0.01)
                    .max_decimals(2)
                    .prefix(axis),
            );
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
            .range(-theme::FAR..=theme::FAR)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn path(width: f32) -> Element {
        Element::Path(mappie_doc::PathElement {
            shadow: None,
            glow: Default::default(),
            id: 1,
            transform: Transform::default(),
            points: vec![glam::Vec2::ZERO, glam::Vec2::X],
            closed: false,
            smoothness: 1.0,
            texture: "old".into(),
            width,
            layer: 100,
            fade_in: false,
            fade_out: false,
            grow: false,
            shrink: false,
            blocks: Blocks::None,
            blocked_side: Default::default(),
            height: Default::default(),
        })
    }

    fn swapped(width: f32, height: impl Fn(&str) -> Option<f32>) -> (String, f32) {
        match with_art(&path(width), "new", height, |_| Color::WHITE) {
            Element::Path(p) => (p.texture, p.width),
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_path_at_its_arts_height_takes_the_new_arts() {
        let height = |t: &str| Some(if t == "old" { 256.0 } else { 512.0 });
        assert_eq!(swapped(256.0, height), ("new".to_owned(), 512.0));
    }

    #[test]
    fn a_path_given_its_own_width_keeps_it() {
        let height = |t: &str| Some(if t == "old" { 256.0 } else { 512.0 });
        assert_eq!(swapped(300.0, height), ("new".to_owned(), 300.0));
    }

    #[test]
    fn a_path_keeps_its_width_when_art_cant_be_measured() {
        assert_eq!(swapped(256.0, |_| None), ("new".to_owned(), 256.0));
    }
    use egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use mappie_doc::Wall;

    fn wall(id: u64, blocks: Blocks) -> Element {
        Element::Wall(Wall {
            id,
            points: vec![glam::Vec2::ZERO, glam::Vec2::X],
            closed: false,
            texture: "wall".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks,
            blocked_side: Default::default(),
        })
    }

    fn blocking(group: &[Element]) -> Vec<Blocks> {
        group
            .iter()
            .filter_map(|e| match e {
                Element::Wall(w) => Some(w.blocks),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn mixed_blocking_sets_the_whole_group() {
        use Blocks::*;
        let group = vec![wall(1, LightAndVision), wall(2, None), wall(3, Vision)];
        let mut h = Harness::new_ui_state(
            |ui, group: &mut Vec<Element>| {
                let lighting = Lighting::default();
                if let Some((edited, label, _)) = more_ui(ui, group, &lighting, &|_| Color::WHITE) {
                    assert_eq!(label, BLOCKS_UNDO);
                    *group = edited;
                }
            },
            group,
        );
        // What walls block isn't folded away.
        assert!(h.query_by_label(BLOCKING).is_some());
        assert!(
            h.query_by_role_and_label(Role::DisclosureTriangle, BLOCKING)
                .is_none()
        );
        h.get_by_role_and_label(Role::ComboBox, "Blocks").click();
        h.run();
        h.get_by_label("Vision only").click();
        h.run();
        assert_eq!(blocking(h.state()), [Vision, Vision, Vision]);
        h.get_by_role_and_label(Role::ComboBox, "Blocks").click();
        h.run();
        h.get_by_label("Nothing").click();
        h.run();
        assert_eq!(blocking(h.state()), [None, None, None]);
    }

    #[test]
    fn one_element_chooses_what_it_blocks() {
        let mut h = Harness::new_ui_state(
            |ui, e: &mut Element| {
                assert!(super::ui(ui, e, 256.0, &[], false).is_none());
                let (one, lighting) = (std::slice::from_ref(e), Lighting::default());
                if let Some((mut edited, label, _)) = more_ui(ui, one, &lighting, &|_| Color::WHITE)
                {
                    assert_eq!(label, BLOCKS_UNDO);
                    *e = edited.remove(0);
                }
            },
            wall(1, Blocks::LightAndVision),
        );
        h.get_by_role_and_label(Role::ComboBox, "Blocks").click();
        h.run();
        h.get_by_label("Vision only").click();
        h.run();
        assert_eq!(blocking(&[h.state().clone()]), [Blocks::Vision]);
    }

    #[test]
    fn a_door_shows_its_guessed_kind_and_can_be_told() {
        let door = Element::Portal(mappie_doc::Portal {
            id: 3,
            transform: Transform::default(),
            direction: None,
            texture: "res://packs/x/textures/portals/Doors/Door_Frames/Door_Frame_A_2x1.webp"
                .into(),
            radius: 128.0,
            closed: false,
            wall: Some(mappie_doc::WallAttachment {
                wall: 1,
                segment: 0,
                t: 0.5,
            }),
            kind: None,
        });
        let mut h = Harness::new_ui_state(
            |ui, e: &mut Element| {
                if let Some((edited, label, _)) = super::ui(ui, e, 256.0, &[], false) {
                    assert_eq!(label, "Edit kind");
                    *e = edited;
                }
            },
            door,
        );
        let combo = h.get_by_role_and_label(Role::ComboBox, "Kind");
        assert_eq!(combo.value().as_deref(), Some("Archway"));
        combo.click();
        h.run();
        h.get_by_label("Window").click();
        h.run();
        let Element::Portal(p) = h.state() else {
            unreachable!()
        };
        assert_eq!(p.kind, Some(PortalKind::Window));
    }

    fn object(id: u64, layer: i32) -> Element {
        Element::Object(mappie_doc::Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id,
            transform: Transform::default(),
            mirror: false,
            texture: "crate".into(),
            layer,
            shadow: false,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
        })
    }

    fn layers() -> Vec<Layer> {
        [(100, "User Layer 1"), (700, "Above Walls")]
            .map(|(z, name)| Layer {
                z,
                name: name.to_owned(),
            })
            .to_vec()
    }

    fn layers_of(group: &[Element]) -> Vec<i32> {
        let mut group = group.to_vec();
        group.iter_mut().filter_map(layer_of).map(|l| *l).collect()
    }

    #[test]
    fn mixed_kinds_share_only_their_layer() {
        // The wall has no layer, and what it blocks isn't offered either.
        let group = vec![wall(1, Blocks::None), object(2, 100), object(3, 250)];
        let mut h = Harness::new_ui_state(
            |ui, group: &mut Vec<Element>| {
                if let Some((edited, label, _)) = group_ui(ui, group, &layers(), false) {
                    assert_eq!(label, LAYER_UNDO);
                    *group = edited;
                }
                let lighting = Lighting::default();
                assert!(more_ui(ui, group, &lighting, &|_| Color::WHITE).is_none());
            },
            group,
        );
        assert!(h.query_by_label(BLOCKING).is_none());
        let combo = h.get_by_role_and_label(Role::ComboBox, "Layer");
        assert_eq!(combo.value().as_deref(), Some("Mixed"));
        combo.click();
        h.run();
        // Walls are marked in the list, between the layers either side.
        assert!(h.query_by_label("Walls and doors").is_some());
        h.get_by_label("Above Walls").click();
        h.run();
        assert_eq!(layers_of(h.state()), [700, 700]);
        assert!(matches!(&h.state()[0], Element::Wall(_)));
        let combo = h.get_by_role_and_label(Role::ComboBox, "Layer");
        assert_eq!(combo.value().as_deref(), Some("Above Walls"));
    }

    #[test]
    fn a_layer_between_the_named_ones_can_be_typed() {
        let mut h = Harness::new_ui_state(
            |ui, e: &mut Element| {
                if let Some((edited, label, _)) = super::ui(ui, e, 256.0, &layers(), false) {
                    assert_eq!(label, LAYER_UNDO);
                    *e = edited;
                }
            },
            Element::Pattern(mappie_doc::Pattern {
                id: 2,
                transform: Transform::default(),
                shape_rotation: 0.0,
                points: Vec::new(),
                layer: 100,
                color: Color::WHITE,
                outline: false,
                texture: "rug".into(),
                glow: None,
            }),
        );
        let combo = h.get_by_role_and_label(Role::ComboBox, "Layer");
        assert_eq!(combo.value().as_deref(), Some("User Layer 1"));
        h.get_by_role_and_label(Role::SpinButton, "Layer")
            .set_value_accesskit(101.0);
        h.run_steps(3);
        assert_eq!(layers_of(std::slice::from_ref(h.state())), [101]);
        let combo = h.get_by_role_and_label(Role::ComboBox, "Layer");
        assert_eq!(combo.value().as_deref(), Some("Custom"));
    }
}
