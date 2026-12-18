//! The colours chosen for things on the map. An object made for it takes
//! one where its art is red, and so do a few floors and patterns; the rest
//! of those, and walls, are tinted all over.

use eframe::egui;
use mappie_assets::AssetLibrary;
use mappie_doc::Color;
use mappie_doc::edit::Element;

use crate::theme;

pub const COLOUR: &str = "Colour";
pub const TINT: &str = "Tint";
pub const UNDO: &str = "Edit colour";
pub const UNDO_RESET: &str = "Reset colour";
pub const RESET: &str = "Reset";

const COLOUR_HINT: &str = "Goes where its art is red.";
const TINT_HINT: &str = "Colours all of it. White leaves it as it is.";

/// What red art is drawn with until a colour is chosen: as it is.
const RED: Color = {
    let [r, g, b] = mappie_assets::RED;
    Color::rgba(r, g, b, 255)
};

/// The colour the wall, floor or pattern `path` has until one is chosen.
pub fn own(assets: &AssetLibrary, path: &str) -> Color {
    let [r, g, b] = assets.surface_color(path);
    Color::rgba(r, g, b, 255)
}

/// `color` as a choice made for the wall, floor or pattern `path`: none if
/// it's what it has anyway.
pub fn chosen(assets: &AssetLibrary, path: &str, color: Color) -> Option<Color> {
    (color != own(assets, path)).then_some(color)
}

/// What to call the colour of the wall, floor or pattern `path`.
fn surface_label(assets: &AssetLibrary, path: &str) -> (&'static str, &'static str) {
    if assets.recolors(path) {
        (COLOUR, COLOUR_HINT)
    } else {
        (TINT, TINT_HINT)
    }
}

/// A form's row for the colour of the next wall, floor or pattern, drawn
/// with `path`, called `name` if a plain "Tint" won't do.
pub fn surface_row(
    ui: &mut egui::Ui,
    assets: &AssetLibrary,
    path: &str,
    name: Option<&str>,
    color: &mut Option<Color>,
) {
    let (label, hint) = surface_label(assets, path);
    row(
        ui,
        name.unwrap_or(label),
        hint,
        color,
        own(assets, path),
        false,
    );
}

/// The same for the colour of the next object, for one that takes one.
pub fn object_row(ui: &mut egui::Ui, color: &mut Option<Color>) {
    row(ui, COLOUR, COLOUR_HINT, color, RED, false);
}

/// A colour picker that shows `own` until a colour is chosen, and a button
/// to go back to that; `mixed` if it's for several that don't agree. Returns
/// the undo label of a change, and whether it continues the last frame's.
fn row(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    color: &mut Option<Color>,
    own: Color,
    mixed: bool,
) -> Option<(&'static str, bool)> {
    let mut edit = None;
    let label = ui.label(label).on_hover_text(hint);
    ui.horizontal(|ui| {
        let mut shown = color.unwrap_or(own);
        if theme::color_button(ui, &mut shown)
            .labelled_by(label.id)
            .on_hover_text(hint)
            .changed()
        {
            *color = Some(shown);
            // The picker changes the colour every frame while open.
            edit = Some((UNDO, true));
        }
        if mixed {
            ui.weak("mixed");
        }
        if (color.is_some() || mixed)
            && ui
                .button(RESET)
                .on_hover_text("Back to the colour it comes in.")
                .clicked()
        {
            *color = None;
            edit = Some((UNDO_RESET, false));
        }
    });
    ui.end_row();
    edit
}

/// The colour of `group`, all of one kind, for those that take one. What
/// they don't agree on shows as mixed, and changing it sets it for all of
/// them. `tags_ready` is whether the packs' tags have been read, as reading
/// them takes a while. Returns the edited copies, the undo label and whether
/// to fold it into the last step.
pub fn rows(
    ui: &mut egui::Ui,
    group: &[Element],
    assets: &AssetLibrary,
    tags_ready: bool,
) -> Option<(Vec<Element>, &'static str, bool)> {
    let kind = group.first()?.kind();
    if group.iter().any(|e| e.kind() != kind) {
        return None;
    }
    let owns: Vec<Option<Color>> = group
        .iter()
        .map(|e| own_of(e, assets, tags_ready))
        .collect();
    let with_color = || {
        group
            .iter()
            .zip(&owns)
            .filter_map(|(e, o)| Some((e, (*o)?)))
    };
    let (first, own) = with_color().next()?;
    let shown = shown_by(first, own);
    let mixed = with_color().any(|(e, o)| shown_by(e, o) != shown);
    let (label, hint) = match first {
        Element::Tiles(t) => surface_label(assets, &t.tileset),
        Element::Pattern(p) => surface_label(assets, &p.texture),
        Element::Wall(w) => surface_label(assets, &w.texture),
        _ => (COLOUR, COLOUR_HINT),
    };
    let mut color = match first {
        Element::Object(o) => o.custom_color,
        _ => (shown != own).then_some(shown),
    };
    let mut edit = None;
    theme::form(ui, "colour", |ui| {
        edit = row(ui, label, hint, &mut color, own, mixed);
    });
    let (label, merge) = edit?;
    let mut out = group.to_vec();
    for (e, own) in out.iter_mut().zip(&owns) {
        if let Some(own) = own {
            set(e, color, *own, assets);
        }
    }
    Some((out, label, merge))
}

/// The colour `e` has until one is chosen, if it's something that takes one.
fn own_of(e: &Element, assets: &AssetLibrary, tags_ready: bool) -> Option<Color> {
    match e {
        // Maps can have a colour on ones that aren't made for it.
        Element::Object(o) => (o.custom_color.is_some()
            || tags_ready && assets.is_colorable(&o.texture))
        .then_some(RED),
        Element::Tiles(t) => Some(own(assets, &t.tileset)),
        Element::Pattern(p) => Some(own(assets, &p.texture)),
        Element::Wall(w) => Some(own(assets, &w.texture)),
        _ => None,
    }
}

/// The colour `e` shows.
fn shown_by(e: &Element, own: Color) -> Color {
    match e {
        Element::Object(o) => o.custom_color.unwrap_or(own),
        Element::Tiles(t) => t.color,
        Element::Pattern(p) => p.color,
        Element::Wall(w) => w.color,
        _ => own,
    }
}

/// Gives `e` the colour `color`, or else its `own`. A glow of the old
/// colour becomes one of the new, as it would go out otherwise.
fn set(e: &mut Element, color: Option<Color>, own: Color, assets: &AssetLibrary) {
    let before = shown_by(e, own);
    let after = color.unwrap_or(own);
    let glow = match e {
        Element::Object(o) => {
            o.custom_color = color;
            &mut o.glow
        }
        Element::Pattern(p) => {
            p.color = after;
            if !assets.recolors(&p.texture) {
                return;
            }
            &mut p.glow
        }
        Element::Tiles(t) => {
            t.color = after;
            return;
        }
        Element::Wall(w) => {
            w.color = after;
            return;
        }
        _ => return,
    };
    let Some(glow) = glow else { return };
    let rgb = |c: Color| [c.r, c.g, c.b];
    // Art's own red isn't always the purest.
    let red = |c: Color| c.r / 2 > c.g.max(c.b);
    if rgb(glow.color) == rgb(before) || before == RED && red(glow.color) {
        glow.color = Color::rgba(after.r, after.g, after.b, 255);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mappie_doc::{Glow, Object};

    const BLUE: Color = Color::rgba(0, 0, 255, 255);

    fn object(glow: Option<Glow>) -> Element {
        Element::Object(Object {
            in_water: false,
            wiggle: 0.0,
            glow,
            id: 1,
            transform: Default::default(),
            mirror: false,
            texture: "circle".into(),
            layer: 100,
            shadow: false,
            blocks: Default::default(),
            custom_color: None,
            height: Default::default(),
        })
    }

    fn look(e: &Element) -> (Option<Color>, Option<Color>) {
        match e {
            Element::Object(o) => (o.custom_color, o.glow.map(|g| g.color)),
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_glow_keeps_to_the_colour_it_was_made_for() {
        let assets = AssetLibrary::new();
        let dull = Color::rgba(230, 20, 10, 255);
        let mut e = object(Some(Glow::of(dull)));
        set(&mut e, Some(BLUE), RED, &assets);
        assert_eq!(look(&e), (Some(BLUE), Some(BLUE)));
        set(&mut e, None, RED, &assets);
        assert_eq!(look(&e), (None, Some(RED)));
        // One for some other part of the art stays.
        let gold = Color::rgba(250, 200, 40, 255);
        let mut e = object(Some(Glow::of(gold)));
        set(&mut e, Some(BLUE), RED, &assets);
        assert_eq!(look(&e), (Some(BLUE), Some(gold)));
    }
}
