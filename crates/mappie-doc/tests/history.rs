//! Undo and redo, tried at random: whatever is done to a map, on whichever
//! level, taking steps back and making them again must give exactly the
//! map there was at each step, and one that can be saved and opened.
//!
//! Steps hold a level by its place in the list, which only stays right
//! while the history is strictly last in, first out. This is the test that
//! says so, for every kind of step at once.

use glam::Vec2;
use mappie_doc::area::MaskChange;
use mappie_doc::edit::{Edit, EditBuilder, Element, ElementRef, History, Kind};
use mappie_doc::levels::{self, Settings, Side};
use mappie_doc::resize::Margins;
use mappie_doc::smoke::SmokeChange;
use mappie_doc::water::WaterChange;
use mappie_doc::{
    Blocks, CELL_SIZE, Color, Document, Object, Roof, RoofKind, Smoke, Tiles, Transform, Wall,
    Water,
};

/// Xorshift: the same walk every run, with nothing to depend on.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn cells(&mut self, doc: &Document) -> Vec2 {
        let (w, h) = (doc.grid.width as usize, doc.grid.height as usize);
        Vec2::new(self.below(w * 4) as f32, self.below(h * 4) as f32) * CELL_SIZE / 4.0
    }
}

/// What undo must bring back: everything on every level, and the map's size.
fn snapshot(doc: &Document) -> String {
    serde_json::to_string(&(&doc.levels, &doc.grid)).unwrap()
}

/// Fails with where the map stopped being `want`, rather than with two
/// whole maps.
#[track_caller]
fn same(doc: &Document, want: &str, what: &str) {
    let got = snapshot(doc);
    if got != want {
        let at = got
            .bytes()
            .zip(want.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let near = |s: &str| {
            s.chars()
                .skip(at.saturating_sub(60))
                .take(160)
                .collect::<String>()
        };
        panic!(
            "{what}: the map isn't what it was.\n  now: …{}…\n  was: …{}…",
            near(&got),
            near(want)
        );
    }
}

fn object(at: Vec2) -> Element {
    Element::Object(Object {
        id: 0,
        transform: Transform {
            position: at,
            ..Transform::default()
        },
        mirror: false,
        texture: "res://chair.png".into(),
        layer: 100,
        shadow: true,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
        glow: None,
        in_water: false,
        wiggle: 0.0,
    })
}

fn square(at: Vec2) -> Vec<Vec2> {
    let s = CELL_SIZE;
    vec![
        at,
        at + Vec2::new(s, 0.0),
        at + Vec2::new(s, s),
        at + Vec2::new(0.0, s),
    ]
}

fn roof(at: Vec2, opening: bool) -> Element {
    Element::Roof(Roof {
        id: 0,
        outline: square(at),
        holes: Vec::new(),
        kind: if opening {
            RoofKind::Opening
        } else {
            RoofKind::Roof
        },
        height: Default::default(),
    })
}

/// A room: a wall, and a floor that points at it.
fn room(target: &mut EditBuilder, at: Vec2) {
    let wall = target.add(Element::Wall(Wall {
        id: 0,
        points: square(at),
        closed: true,
        texture: "res://wall.png".into(),
        color: Color::WHITE,
        kind: 0,
        joint: 1,
        normalize_uv: true,
        shadow: false,
        blocks: Blocks::LightAndVision,
        blocked_side: Default::default(),
    }));
    target.add(Element::Tiles(Tiles {
        id: 0,
        outline: square(at),
        holes: Vec::new(),
        tileset: "res://floor.png".into(),
        color: Color::WHITE,
        origin: at,
        rotation: 0.0,
        wall: Some(wall.id),
    }));
}

fn any_of(doc: &Document, level: usize, kind: Kind, rng: &mut Rng) -> Option<ElementRef> {
    let refs = doc.levels[level].refs(kind);
    (!refs.is_empty()).then(|| refs[rng.below(refs.len())])
}

/// One change to the map, as the app would make it. `None` when there was
/// nothing to do, which must leave the map alone.
fn change(doc: &mut Document, rng: &mut Rng) -> Option<Edit> {
    let level = rng.below(doc.levels.len());
    let at = rng.cells(doc);
    match rng.below(22) {
        0..=3 => {
            let mut b = EditBuilder::new(doc, level, "Add object");
            b.add(object(at));
            Some(b.finish())
        }
        4 => {
            let mut b = EditBuilder::new(doc, level, "Add room");
            room(&mut b, at);
            Some(b.finish())
        }
        5 => {
            let mut b = EditBuilder::new(doc, level, "Add roof");
            b.add(roof(at, rng.below(2) == 0));
            Some(b.finish())
        }
        6 | 7 => {
            let kinds = [Kind::Object, Kind::Wall, Kind::Tiles, Kind::Roof];
            let r = any_of(doc, level, kinds[rng.below(kinds.len())], rng)?;
            let mut b = EditBuilder::new(doc, level, "Delete");
            b.remove(r);
            Some(b.finish())
        }
        8 => {
            let r = any_of(doc, level, Kind::Object, rng)?;
            let e = doc.levels[level].element(r)?;
            let moved = e.transformed(&mappie_doc::edit::Similarity::translate(Vec2::splat(32.0)));
            let mut b = EditBuilder::new(doc, level, "Move");
            b.modify(moved);
            Some(b.finish())
        }
        9 => {
            let r = any_of(doc, level, Kind::Object, rng)?;
            let to = rng.below(doc.levels[level].objects.len());
            let mut b = EditBuilder::new(doc, level, "Arrange");
            b.move_to(r, to);
            Some(b.finish())
        }
        10 => Some(levels::add(
            doc,
            level,
            if rng.below(2) == 0 {
                Side::Above
            } else {
                Side::Below
            },
        )),
        11 => levels::duplicate(doc, level),
        12 => levels::remove(doc, level),
        13 => {
            let to = rng.below(doc.levels.len());
            levels::move_to(doc, level, to)
        }
        14 => levels::rename(doc, level, ["Attic", "Cellar", "Night", " "][rng.below(4)]),
        15 => levels::set_elevation(doc, level, rng.below(9) as f32 * 1.25 - 5.0),
        19 | 20 => {
            let synced = doc.levels[level].own_settings;
            levels::set_synced(doc, level, synced)
        }
        16 => {
            // Water coming, or going.
            let before = doc.levels[level].water.clone();
            let after = match before {
                Some(_) => None,
                None => Some(Water::new(&doc.grid)),
            };
            doc.levels[level].water = after.clone();
            Some(Edit::painted(
                "Water",
                level,
                WaterChange::Replaced { before, after },
            ))
        }
        17 => {
            let before = doc.levels[level].smoke.clone();
            let after = match before {
                Some(_) => None,
                None => Some(Smoke::new(&doc.grid)),
            };
            doc.levels[level].smoke = after.clone();
            Some(Edit::painted(
                "Smoke",
                level,
                SmokeChange::Replaced { before, after },
            ))
        }
        18 => {
            // A filled shape of smoke, kept as only the samples it reached.
            let cell = doc.grid.cell_size;
            let smoke = doc.levels[level].smoke.as_mut()?;
            let old = smoke.area.clone();
            let region = smoke.area.fill(&[square(at)], true, cell)?;
            let painted = MaskChange::between(&old, &smoke.area, region)?;
            Some(Edit::painted(
                "Paint smoke",
                level,
                SmokeChange::Painted {
                    part: (),
                    change: painted,
                },
            ))
        }
        _ => {
            let grow = |rng: &mut Rng| rng.below(3) as i32 - 1;
            let margins = Margins {
                top: grow(rng),
                bottom: grow(rng),
                left: grow(rng),
                right: grow(rng),
            };
            let size = margins.size(&doc.grid);
            if margins.is_zero() || size.x < 2 || size.y < 2 || size.x > 12 || size.y > 12 {
                return None;
            }
            Some(margins.resize_map(doc, level))
        }
    }
}

#[test]
fn every_step_comes_back_exactly_however_they_are_mixed() {
    for seed in 1..=24u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut doc = Document::new(6, 5);
        // And another level, lit in its own way.
        levels::duplicate(&mut doc, 0);
        doc.levels[0].sun.angle = 12.0;
        let mut history = History::default();
        // The map as it was after each step still on the books; `now` is
        // the one the map should match.
        let mut states = vec![snapshot(&doc)];
        let mut now = 0;
        for step in 0..250 {
            let what = format!("seed {seed}, step {step}");
            match rng.below(10) {
                0 | 1 => {
                    let undone = history.undo(&mut doc).is_some();
                    assert_eq!(undone, now > 0, "{what}: undo");
                    now -= usize::from(undone);
                }
                2 => {
                    let redone = history.redo(&mut doc).is_some();
                    assert_eq!(redone, now + 1 < states.len(), "{what}: redo");
                    now += usize::from(redone);
                }
                3 => {
                    // A tool records a step, then gives it up.
                    let Some(edit) = change(&mut doc, &mut rng) else {
                        same(&doc, &states[now], &format!("{what}: nothing to do"));
                        continue;
                    };
                    if edit.is_empty() {
                        continue;
                    }
                    history.push(edit);
                    history.retract(&mut doc);
                    states.truncate(now + 1);
                }
                _ => {
                    let Some(edit) = change(&mut doc, &mut rng) else {
                        same(&doc, &states[now], &format!("{what}: nothing to do"));
                        continue;
                    };
                    if edit.is_empty() {
                        same(&doc, &states[now], &format!("{what}: an empty step"));
                        continue;
                    }
                    history.push(edit);
                    states.truncate(now + 1);
                    states.push(snapshot(&doc));
                    now += 1;
                }
            }
            same(&doc, &states[now], &what.to_string());
            assert!(!doc.levels.is_empty(), "{what}: no levels left");
            let mut lit = doc.levels.iter().filter(|l| !l.own_settings);
            if let Some(first) = lit.next().map(Settings::of) {
                let alike = lit.all(|l| Settings::of(l) == first);
                assert!(alike, "{what}: synced levels differ");
            }
        }
        // All the way back, and all the way forward again.
        while history.undo(&mut doc).is_some() {
            now -= 1;
            same(&doc, &states[now], &format!("seed {seed}: undoing it all"));
        }
        assert_eq!(now, 0, "seed {seed}");
        while history.redo(&mut doc).is_some() {
            now += 1;
            same(&doc, &states[now], &format!("seed {seed}: redoing it all"));
        }
        assert_eq!(now, states.len() - 1, "seed {seed}");

        // What's left is a map that saves, opens with nothing to put
        // right, and has no id twice.
        let saved = doc.to_json().unwrap();
        let (opened, notes) = Document::load(&saved).unwrap();
        assert!(notes.is_empty(), "seed {seed}: {notes:?}");
        same(&opened, &snapshot(&doc), &format!("seed {seed}: reopened"));
        let mut ids: Vec<mappie_doc::ElementId> = doc
            .levels
            .iter()
            .flat_map(|l| Kind::ALL.into_iter().flat_map(|k| l.refs(k)))
            .map(|r| r.id)
            .collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "seed {seed}: an id is used twice");
        let mut level_ids: Vec<i32> = doc.levels.iter().map(|l| l.id).collect();
        level_ids.sort_unstable();
        level_ids.dedup();
        assert_eq!(level_ids.len(), doc.levels.len(), "seed {seed}: level ids");
    }
}
