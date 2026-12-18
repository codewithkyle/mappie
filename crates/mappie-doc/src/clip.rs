//! Copies of elements to paste somewhere else: on the same map, another
//! level, another map, or kept in a file as a prefab.
//!
//! A [`Clip`] holds its elements relative to an anchor (the middle of what
//! was copied, on the grid), so placing it under the mouse is a move, turn
//! and scale about the origin. It's plain JSON so it can go through the
//! system clipboard between Mappie windows.

use std::collections::{BTreeMap, BTreeSet};

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::edit::{Edit, EditBuilder, Element, ElementRef, Kind, Similarity};
use crate::portals::{self, Search};
use crate::{
    Document, ElementId, Layer, Level, Light, Object, PackRef, PathElement, Pattern, Portal, Roof,
    Tiles, Wall,
};

/// The clip format's version, saved in `mappie_clip`.
pub const CLIP_VERSION: u32 = 1;
/// The prefab file format's version, saved in `mappie_prefab`.
pub const PREFAB_VERSION: u32 = 1;
/// Prefab files end in this.
pub const PREFAB_EXTENSION: &str = "mappie_prefab";

/// Copied elements, ready to paste.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub mappie_clip: u32,
    /// Where the copy came from: the middle of its bounds, on the grid.
    /// Elements are kept relative to it.
    pub anchor: Vec2,
    /// The cell size of the map it came from, so it can be resized to fit
    /// a map with another.
    pub cell_size: f32,
    /// The packs its assets come from.
    #[serde(default)]
    pub packs: Vec<PackRef>,
    /// The named layers its elements were on.
    #[serde(default)]
    pub layers: Vec<Layer>,
    pub elements: Elements,
}

/// Elements by kind, each in the stacking order they had.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Elements {
    pub tiles: Vec<Tiles>,
    pub patterns: Vec<Pattern>,
    pub walls: Vec<Wall>,
    pub portals: Vec<Portal>,
    pub paths: Vec<PathElement>,
    pub objects: Vec<Object>,
    pub lights: Vec<Light>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roofs: Vec<Roof>,
}

impl Elements {
    fn push(&mut self, e: Element) {
        match e {
            Element::Tiles(v) => self.tiles.push(v),
            Element::Pattern(v) => self.patterns.push(v),
            Element::Path(v) => self.paths.push(v),
            Element::Object(v) => self.objects.push(v),
            Element::Wall(v) => self.walls.push(v),
            Element::Portal(v) => self.portals.push(v),
            Element::Light(v) => self.lights.push(v),
            Element::Roof(v) => self.roofs.push(v),
        }
    }

    /// Every element, kind by kind in [`Kind`] order.
    pub fn all(&self) -> Vec<Element> {
        let mut out = Vec::with_capacity(self.len());
        for kind in Kind::ALL {
            self.extend_with(kind, &mut out);
        }
        out
    }

    /// Adds its elements of `kind` to `out`.
    fn extend_with(&self, kind: Kind, out: &mut Vec<Element>) {
        match kind {
            Kind::Tiles => out.extend(self.tiles.iter().cloned().map(Element::Tiles)),
            Kind::Pattern => out.extend(self.patterns.iter().cloned().map(Element::Pattern)),
            Kind::Path => out.extend(self.paths.iter().cloned().map(Element::Path)),
            Kind::Object => out.extend(self.objects.iter().cloned().map(Element::Object)),
            Kind::Wall => out.extend(self.walls.iter().cloned().map(Element::Wall)),
            Kind::Portal => out.extend(self.portals.iter().cloned().map(Element::Portal)),
            Kind::Light => out.extend(self.lights.iter().cloned().map(Element::Light)),
            Kind::Roof => out.extend(self.roofs.iter().cloned().map(Element::Roof)),
        }
    }

    pub fn len(&self) -> usize {
        Kind::ALL.iter().map(|&k| self.count(k)).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn count(&self, kind: Kind) -> usize {
        match kind {
            Kind::Tiles => self.tiles.len(),
            Kind::Pattern => self.patterns.len(),
            Kind::Path => self.paths.len(),
            Kind::Object => self.objects.len(),
            Kind::Wall => self.walls.len(),
            Kind::Portal => self.portals.len(),
            Kind::Light => self.lights.len(),
            Kind::Roof => self.roofs.len(),
        }
    }

    /// Every asset the elements draw with, once each.
    pub fn assets(&self) -> BTreeSet<&str> {
        let tiles = self.tiles.iter().map(|t| &t.tileset);
        tiles
            .chain(self.patterns.iter().map(|p| &p.texture))
            .chain(self.walls.iter().map(|w| &w.texture))
            .chain(self.portals.iter().map(|p| &p.texture))
            .chain(self.paths.iter().map(|p| &p.texture))
            .chain(self.objects.iter().map(|o| &o.texture))
            .chain(self.lights.iter().map(|l| &l.texture))
            .map(String::as_str)
            .collect()
    }

    /// Whether there's floor or pattern among them, whose tiles should stay
    /// on the grid.
    pub fn has_ground(&self) -> bool {
        !self.tiles.is_empty() || !self.patterns.is_empty()
    }
}

impl Clip {
    /// Copies the elements `refs` names from `doc`'s level `level`, with
    /// what goes where they go: the walls built around copied floors, and
    /// the doors and windows set in copied walls. `describe` gives a pack's
    /// details from its id, if it's loaded. `None` if nothing's copied.
    pub fn from_selection(
        doc: &Document,
        level: usize,
        refs: impl IntoIterator<Item = ElementRef>,
        describe: impl Fn(&str) -> Option<PackRef>,
    ) -> Option<Clip> {
        let level = doc.levels.get(level)?;
        let mut wanted: BTreeSet<ElementRef> = refs
            .into_iter()
            .filter(|&r| level.index_of(r).is_some())
            .collect();
        let room_walls: Vec<ElementId> = wanted
            .iter()
            .filter_map(|&r| match level.element(r)? {
                Element::Tiles(t) => t.wall,
                _ => None,
            })
            .collect();
        wanted.extend(room_walls.into_iter().map(|id| ElementRef {
            kind: Kind::Wall,
            id,
        }));
        let walls: BTreeSet<ElementId> = wanted
            .iter()
            .filter(|r| r.kind == Kind::Wall && level.index_of(**r).is_some())
            .map(|r| r.id)
            .collect();
        for p in &level.portals {
            if p.wall.is_some_and(|at| walls.contains(&at.wall)) {
                wanted.insert(ElementRef {
                    kind: Kind::Portal,
                    id: p.id,
                });
            }
        }

        // Collection order, so the copies stack as the originals did.
        let mut picked = Vec::new();
        for kind in Kind::ALL {
            for i in 0..level.len_of(kind) {
                if let Some(e) = level.element_at(kind, i)
                    && wanted.contains(&e.reference())
                {
                    picked.push(e);
                }
            }
        }
        if picked.is_empty() {
            return None;
        }

        let cell = doc.grid.cell_size;
        let ground = picked
            .iter()
            .any(|e| matches!(e.kind(), Kind::Tiles | Kind::Pattern));
        let step = if ground { cell } else { cell * 0.5 };
        let (min, max) = bounds(picked.iter().flat_map(extent)).unwrap_or_default();
        let anchor = ((min + max) * 0.5 / step).round() * step;

        let mut elements = Elements::default();
        let to_origin = Similarity::translate(-anchor);
        for e in &picked {
            elements.push(e.transformed(&to_origin));
        }

        let packs = elements
            .assets()
            .into_iter()
            .filter_map(dd_format::map::pack_id)
            .collect::<BTreeSet<&str>>()
            .into_iter()
            .map(|id| {
                describe(id)
                    .or_else(|| doc.packs.iter().find(|p| p.id == id).cloned())
                    .unwrap_or_else(|| PackRef {
                        id: id.to_owned(),
                        name: id.to_owned(),
                        version: String::new(),
                        author: String::new(),
                    })
            })
            .collect();
        let used: BTreeSet<i32> = elements
            .patterns
            .iter()
            .map(|p| p.layer)
            .chain(elements.paths.iter().map(|p| p.layer))
            .chain(elements.objects.iter().map(|o| o.layer))
            .collect();
        let layers = level
            .layers
            .iter()
            .filter(|l| used.contains(&l.z))
            .cloned()
            .collect();

        Some(Clip {
            mappie_clip: CLIP_VERSION,
            anchor,
            cell_size: cell,
            packs,
            layers,
            elements,
        })
    }

    /// How the clip lands on a map whose cells are `cell_size`: its anchor
    /// at `at`, turned by `rotation` and scaled by `scale`, and scaled to
    /// the map's cells so a bed two cells long stays two cells long.
    pub fn placement(&self, cell_size: f32, at: Vec2, rotation: f32, scale: f32) -> Similarity {
        Similarity {
            pivot: Vec2::ZERO,
            offset: at,
            rotation,
            scale: scale * self.cell_ratio(cell_size),
        }
    }

    /// How much bigger the map's cells are than the cells it was copied on.
    fn cell_ratio(&self, cell_size: f32) -> f32 {
        if self.cell_size > 0.0 && cell_size > 0.0 {
            cell_size / self.cell_size
        } else {
            1.0
        }
    }

    /// Each element as it would land with `place`, keeping its old id and
    /// references: what a preview draws.
    pub fn placed(&self, cell_size: f32, place: &Similarity) -> Vec<Element> {
        let ratio = self.cell_ratio(cell_size);
        self.elements
            .all()
            .iter()
            .map(|e| land(e, place, ratio))
            .collect()
    }

    /// Adds a copy of every element to `doc`'s level `level`, placed with
    /// `place` (from [`Clip::placement`]), and returns it as one undo step.
    /// The copies get new ids, and references between them follow. A door
    /// whose wall wasn't copied is set into a wall where it lands if one's
    /// there, and stands free otherwise; a floor whose wall wasn't copied
    /// has none. Layers the level hasn't got are added.
    pub fn paste(&self, doc: &mut Document, level: usize, place: &Similarity, label: &str) -> Edit {
        let cell = doc.grid.cell_size;
        let ratio = self.cell_ratio(cell);
        add_layers(&mut doc.levels[level], &self.layers);

        let mut b = EditBuilder::new(doc, level, label);
        let mut walls: BTreeMap<ElementId, ElementId> = BTreeMap::new();
        for w in &self.elements.walls {
            let r = b.add(land(&Element::Wall(w.clone()), place, ratio));
            walls.insert(w.id, r.id);
        }
        for p in &self.elements.portals {
            let Element::Portal(mut p) = land(&Element::Portal(p.clone()), place, ratio) else {
                continue;
            };
            match p.wall.and_then(|at| walls.get(&at.wall)) {
                Some(&id) => p.wall.as_mut().unwrap().wall = id,
                None => seat_or_free(b.level(), &mut p, cell),
            }
            b.add(Element::Portal(p));
        }
        for t in &self.elements.tiles {
            let Element::Tiles(mut t) = land(&Element::Tiles(t.clone()), place, ratio) else {
                continue;
            };
            t.wall = t.wall.and_then(|w| walls.get(&w).copied());
            b.add(Element::Tiles(t));
        }
        // Everything else refers to nothing, and goes in as it is.
        let mut rest = Vec::new();
        for kind in Kind::ALL {
            match kind {
                Kind::Wall | Kind::Portal | Kind::Tiles => {}
                Kind::Pattern | Kind::Path | Kind::Object | Kind::Light | Kind::Roof => {
                    self.elements.extend_with(kind, &mut rest);
                }
            }
        }
        for e in rest {
            b.add(land(&e, place, ratio));
        }
        b.finish()
    }

    /// The clip as JSON text, for the clipboard.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("clips always serialize")
    }

    /// Reads a clip from `text`, or `None` if it isn't one this build
    /// understands. Any other text on the clipboard is ignored this way.
    pub fn from_json(text: &str) -> Option<Clip> {
        let clip: Clip = serde_json::from_str(text.trim()).ok()?;
        (clip.mappie_clip <= CLIP_VERSION).then_some(clip)
    }
}

/// `e` moved by `place` from the clip onto a map whose cells are `ratio`
/// times the size of the clip's. A light's range is in cells, so it only
/// follows the user's scale; a door's opening is in world units, so it
/// follows the map's cells but not the user's scale.
fn land(e: &Element, place: &Similarity, ratio: f32) -> Element {
    let mut out = e.transformed(place);
    match &mut out {
        Element::Light(l) => l.range /= ratio,
        Element::Portal(p) => {
            p.radius *= ratio;
            if p.wall.is_some() {
                p.transform.scale *= ratio;
            }
        }
        _ => {}
    }
    out
}

/// Sets `p` into a wall within a quarter cell of where it is, if one has
/// room for it there; otherwise it stands free where it is.
fn seat_or_free(level: &Level, p: &mut Portal, cell: f32) {
    p.wall = None;
    let search = Search {
        reach: cell * 0.25,
        radius: p.radius,
        snap: None,
        ignore: None,
    };
    if let Some(spot) = portals::find_spot(level, p.transform.position, search).filter(|s| s.fits) {
        let facing = p
            .direction
            .unwrap_or_else(|| Vec2::from_angle(p.transform.rotation));
        spot.seat(p, facing.dot(spot.along) < 0.0);
    }
}

/// Adds the named layers `level` hasn't got, keeping its layers in order.
fn add_layers(level: &mut Level, layers: &[Layer]) {
    let mut added = false;
    for l in layers {
        if !level.layers.iter().any(|have| have.z == l.z) {
            level.layers.push(l.clone());
            added = true;
        }
    }
    if added {
        level.layers.sort_by_key(|l| l.z);
    }
}

/// Points that outline where an element is, roughly: corners and centres,
/// not sprite sizes.
fn extent(e: &Element) -> Vec<Vec2> {
    match e {
        Element::Tiles(t) => t.outline.clone(),
        Element::Roof(r) => r.outline.clone(),
        Element::Pattern(p) => p.outline(),
        Element::Wall(w) => w.points.clone(),
        Element::Path(p) => p.transform.apply_all(&p.points),
        Element::Object(_) | Element::Portal(_) | Element::Light(_) => vec![e.position()],
    }
}

fn bounds(points: impl IntoIterator<Item = Vec2>) -> Option<(Vec2, Vec2)> {
    points
        .into_iter()
        .fold(None, |acc: Option<(Vec2, Vec2)>, p| match acc {
            Some((lo, hi)) => Some((lo.min(p), hi.max(p))),
            None => Some((p, p)),
        })
}

/// A clip kept in a file to place again and again: a prefab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prefab {
    pub mappie_prefab: u32,
    pub name: String,
    /// When it was saved, in seconds since 1970.
    #[serde(default)]
    pub created: u64,
    /// A picture of it: a PNG, up to 256 pixels a side.
    #[serde(
        default,
        with = "crate::base64_bytes",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub thumbnail: Vec<u8>,
    #[serde(flatten)]
    pub clip: Clip,
}

impl Prefab {
    pub fn new(name: impl Into<String>, clip: Clip, thumbnail: Vec<u8>, created: u64) -> Self {
        Self {
            mappie_prefab: PREFAB_VERSION,
            name: name.into(),
            created,
            thumbnail,
            clip,
        }
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, crate::Error> {
        let prefab: Prefab = serde_json::from_slice(bytes)?;
        if prefab.mappie_prefab > PREFAB_VERSION {
            return Err(crate::Error::TooNew(prefab.mappie_prefab));
        }
        Ok(prefab)
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("prefabs always serialize")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocks, Color, Transform, WallAttachment};

    fn doc() -> Document {
        let mut doc = Document::new(20, 20);
        doc.next_id = 100;
        doc
    }

    fn wall(id: ElementId, points: &[(f32, f32)], closed: bool) -> Wall {
        Wall {
            id,
            points: points.iter().map(|&(x, y)| Vec2::new(x, y)).collect(),
            closed,
            texture: "res://packs/WALLS/textures/walls/stone.png".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 1,
            normalize_uv: true,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        }
    }

    fn door(id: ElementId, wall: Option<ElementId>, at: Vec2) -> Portal {
        Portal {
            id,
            transform: Transform {
                position: at,
                ..Default::default()
            },
            direction: Some(Vec2::X),
            texture: "res://textures/portals/door.png".into(),
            radius: 100.0,
            closed: true,
            kind: None,
            wall: wall.map(|wall| WallAttachment {
                wall,
                segment: 0,
                t: 0.5,
            }),
        }
    }

    fn object(id: ElementId, at: Vec2, layer: i32) -> Object {
        Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id,
            transform: Transform {
                position: at,
                ..Default::default()
            },
            mirror: false,
            texture: "res://packs/FURN/textures/objects/bed.png".into(),
            layer,
            shadow: true,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
        }
    }

    fn square(x: f32, y: f32, side: f32) -> Vec<Vec2> {
        vec![
            Vec2::new(x, y),
            Vec2::new(x + side, y),
            Vec2::new(x + side, y + side),
            Vec2::new(x, y + side),
        ]
    }

    fn r(kind: Kind, id: ElementId) -> ElementRef {
        ElementRef { kind, id }
    }

    fn no_packs(_: &str) -> Option<PackRef> {
        None
    }

    #[test]
    fn a_wall_and_its_doors_paste_with_new_ids() {
        let mut d = doc();
        let level = &mut d.levels[0];
        level
            .walls
            .push(wall(1, &[(512.0, 512.0), (1536.0, 512.0)], false));
        level
            .portals
            .push(door(2, Some(1), Vec2::new(768.0, 512.0)));
        level
            .portals
            .push(door(3, Some(1), Vec2::new(1280.0, 512.0)));
        level.portals.push(door(4, None, Vec2::new(3000.0, 3000.0)));

        let clip = Clip::from_selection(&d, 0, [r(Kind::Wall, 1)], no_packs).unwrap();
        assert_eq!(clip.elements.walls.len(), 1);
        assert_eq!(clip.elements.portals.len(), 2, "only the wall's own doors");
        assert_eq!(clip.anchor, Vec2::new(1024.0, 512.0));

        let place = clip.placement(256.0, Vec2::new(1024.0, 2048.0), 0.0, 1.0);
        let mut edit = clip.paste(&mut d, 0, &place, "Paste");
        let level = &d.levels[0];
        assert_eq!(level.walls.len(), 2);
        let new_wall = &level.walls[1];
        assert_ne!(new_wall.id, 1);
        assert_eq!(new_wall.points[0], Vec2::new(512.0, 2048.0));
        let doors: Vec<&Portal> = level.portals[3..].iter().collect();
        assert_eq!(doors.len(), 2);
        for p in &doors {
            assert!(p.id >= 100);
            assert_eq!(p.wall.unwrap().wall, new_wall.id);
        }
        assert_eq!(doors[0].transform.position, Vec2::new(768.0, 2048.0));
        assert_eq!(edit.touched(true).len(), 3);

        edit.undo(&mut d);
        assert_eq!(d.levels[0].walls.len(), 1);
        assert_eq!(d.levels[0].portals.len(), 3);
    }

    #[test]
    fn a_room_floor_brings_its_wall() {
        let mut d = doc();
        let level = &mut d.levels[0];
        let outline = square(0.0, 0.0, 1024.0);
        let mut w = wall(5, &[], true);
        w.points = outline.clone();
        level.walls.push(w);
        level.tiles.push(Tiles {
            id: 6,
            outline,
            holes: Vec::new(),
            tileset: "res://textures/tilesets/simple/wood.png".into(),
            color: Color::WHITE,
            origin: Vec2::ZERO,
            rotation: 0.0,
            wall: Some(5),
        });

        let clip = Clip::from_selection(&d, 0, [r(Kind::Tiles, 6)], no_packs).unwrap();
        assert_eq!(clip.elements.walls.len(), 1);
        assert_eq!(clip.anchor, Vec2::new(512.0, 512.0));

        let place = clip.placement(256.0, Vec2::new(2560.0, 512.0), 0.0, 1.0);
        clip.paste(&mut d, 0, &place, "Paste");
        let level = &d.levels[0];
        let (floor, wall) = (&level.tiles[1], &level.walls[1]);
        assert_eq!(floor.wall, Some(wall.id));
        assert_eq!(floor.origin, Vec2::new(2048.0, 0.0));
        assert_eq!(wall.points[0], Vec2::new(2048.0, 0.0));
    }

    #[test]
    fn a_door_without_its_wall_stands_free_or_finds_a_wall() {
        let mut d = doc();
        let level = &mut d.levels[0];
        level
            .walls
            .push(wall(1, &[(0.0, 512.0), (2048.0, 512.0)], false));
        level
            .portals
            .push(door(2, Some(1), Vec2::new(1024.0, 512.0)));
        let clip = Clip::from_selection(&d, 0, [r(Kind::Portal, 2)], no_packs).unwrap();
        assert!(clip.elements.walls.is_empty());

        // Nowhere near a wall.
        let place = clip.placement(256.0, Vec2::new(1024.0, 3072.0), 0.0, 1.0);
        clip.paste(&mut d, 0, &place, "Paste");
        let free = d.levels[0].portals.last().unwrap();
        assert_eq!(free.wall, None);
        assert_eq!(free.transform.position, Vec2::new(1024.0, 3072.0));

        // On a wall, beside the first door.
        let place = clip.placement(256.0, Vec2::new(1536.0, 520.0), 0.0, 1.0);
        clip.paste(&mut d, 0, &place, "Paste");
        let seated = d.levels[0].portals.last().unwrap();
        assert_eq!(seated.wall.map(|at| at.wall), Some(1));
        assert_eq!(seated.transform.position, Vec2::new(1536.0, 512.0));
    }

    #[test]
    fn missing_layers_are_added() {
        let mut from = doc();
        from.levels[0].layers.push(Layer {
            z: 150,
            name: "Rugs".into(),
        });
        from.levels[0]
            .objects
            .push(object(1, Vec2::new(256.0, 256.0), 150));
        from.levels[0]
            .objects
            .push(object(2, Vec2::new(512.0, 256.0), 100));
        let clip =
            Clip::from_selection(&from, 0, [r(Kind::Object, 1), r(Kind::Object, 2)], no_packs)
                .unwrap();
        let names: Vec<&str> = clip.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["User Layer 1", "Rugs"]);

        let mut to = doc();
        let before = to.levels[0].layers.len();
        let place = clip.placement(256.0, Vec2::splat(1024.0), 0.0, 1.0);
        clip.paste(&mut to, 0, &place, "Paste");
        let layers = &to.levels[0].layers;
        assert_eq!(layers.len(), before + 1);
        assert!(layers.windows(2).all(|w| w[0].z < w[1].z));
        assert!(layers.iter().any(|l| l.z == 150 && l.name == "Rugs"));
    }

    #[test]
    fn smaller_cells_shrink_the_paste() {
        let mut from = doc();
        from.levels[0]
            .objects
            .push(object(1, Vec2::new(256.0, 256.0), 100));
        from.levels[0]
            .objects
            .push(object(2, Vec2::new(768.0, 256.0), 100));
        from.levels[0].lights.push(Light {
            id: 3,
            position: Vec2::new(512.0, 256.0),
            rotation: 0.0,
            range: 5.0,
            intensity: 1.0,
            color: Color::WHITE,
            texture: "res://textures/lights/point.png".into(),
            shadows: true,
            height: Default::default(),
        });
        let refs = [r(Kind::Object, 1), r(Kind::Object, 2), r(Kind::Light, 3)];
        let clip = Clip::from_selection(&from, 0, refs, no_packs).unwrap();

        let mut to = doc();
        to.grid.cell_size = 128.0;
        let place = clip.placement(128.0, Vec2::new(256.0, 128.0), 0.0, 1.0);
        clip.paste(&mut to, 0, &place, "Paste");
        let level = &to.levels[0];
        let xs: Vec<f32> = level
            .objects
            .iter()
            .map(|o| o.transform.position.x)
            .collect();
        assert_eq!(xs, [128.0, 384.0], "two cells apart, at half the size");
        assert_eq!(level.objects[0].transform.scale, Vec2::splat(0.5));
        assert_eq!(level.lights[0].range, 5.0, "range is in cells already");
    }

    #[test]
    fn turning_and_scaling_about_the_anchor() {
        let mut d = doc();
        d.levels[0]
            .objects
            .push(object(1, Vec2::new(256.0, 512.0), 100));
        d.levels[0]
            .objects
            .push(object(2, Vec2::new(768.0, 512.0), 100));
        let clip = Clip::from_selection(&d, 0, [r(Kind::Object, 1), r(Kind::Object, 2)], no_packs)
            .unwrap();
        let place = clip.placement(
            256.0,
            Vec2::new(2048.0, 2048.0),
            std::f32::consts::FRAC_PI_2,
            2.0,
        );
        let placed = clip.placed(256.0, &place);
        let at: Vec<Vec2> = placed.iter().map(Element::position).collect();
        assert!(at[0].distance(Vec2::new(2048.0, 1536.0)) < 1e-3, "{at:?}");
        assert!(at[1].distance(Vec2::new(2048.0, 2560.0)) < 1e-3, "{at:?}");
    }

    #[test]
    fn clips_and_prefabs_survive_json() {
        let mut d = doc();
        d.levels[0]
            .objects
            .push(object(1, Vec2::new(256.0, 256.0), 100));
        let describe = |id: &str| {
            Some(PackRef {
                id: id.to_owned(),
                name: "Furniture".into(),
                version: "1".into(),
                author: "Someone".into(),
            })
        };
        let clip = Clip::from_selection(&d, 0, [r(Kind::Object, 1)], describe).unwrap();
        assert_eq!(clip.packs.len(), 1);
        assert_eq!(clip.packs[0].name, "Furniture");

        let text = clip.to_json();
        assert_eq!(Clip::from_json(&text), Some(clip.clone()));
        assert_eq!(Clip::from_json("hello"), None);
        assert_eq!(Clip::from_json(r#"{"format": "mappie"}"#), None);
        let newer = text.replace("\"mappie_clip\":1", "\"mappie_clip\":99");
        assert_eq!(Clip::from_json(&newer), None);

        let prefab = Prefab::new("Bed", clip, vec![1, 2, 3], 1_700_000_000);
        let back = Prefab::from_json(&prefab.to_json()).unwrap();
        assert_eq!(back, prefab);
        assert!(Clip::from_json(std::str::from_utf8(&prefab.to_json()).unwrap()).is_some());
    }

    #[test]
    fn nothing_selected_is_no_clip() {
        let d = doc();
        assert!(Clip::from_selection(&d, 0, [r(Kind::Object, 42)], no_packs).is_none());
    }
}
