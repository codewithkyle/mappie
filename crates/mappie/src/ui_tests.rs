//! Drives the real app (wgpu rendering, simulated mouse and keyboard) on
//! the sample maps. Skipped when the sample data isn't present.
//!
//! Set `MAPPIE_SHOT_DIR` to also save screenshots of each step.

use std::path::{Path, PathBuf};

use eframe::egui::accesskit::Role;
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use glam::Vec2;
use mappie_doc::edit::{Element, ElementRef, Kind};
use mappie_doc::resize::Margins;
use mappie_doc::{BlockedSide, Blocks};
use mappie_render::Renderer;

use crate::app::App;
use crate::pick::{self, Sprite};
use crate::scatter::{Turn, Variation};
use crate::thumbs::Form;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn harness() -> Option<Harness<'static, App>> {
    harness_for("Dune Reavers Outpost - 328.dungeondraft_map")
}

fn harness_for(map: &str) -> Option<Harness<'static, App>> {
    let map = root().join("samples").join(map);
    let dd = root().join("dd/Dungeondraft.pck");
    if !map.exists() || !dd.exists() {
        eprintln!("sample data missing; skipping");
        return None;
    }
    Some(build(crate::Args {
        map: Some(map),
        dd: Some(dd),
        packs: vec![root().join("samples")],
        settings: None,
    }))
}

fn build(args: crate::Args) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_max_steps(20)
        // Close enough together for two clicks to make a double-click.
        .with_step_dt(1.0 / 30.0)
        // Settings sliders sit beside grid labels rather than owning one.
        .with_accessibility_check(false)
        .wgpu()
        .build_eframe(|cc| App::new(cc, args));
    h.run_steps(3);
    h
}

fn shot(h: &mut Harness<App>, name: &str) {
    let Ok(dir) = std::env::var("MAPPIE_SHOT_DIR") else {
        return;
    };
    let img = h.render().expect("render");
    img.save(Path::new(&dir).join(format!("{name}.png")))
        .unwrap();
}

fn press(h: &Harness<App>, p: Pos2, pressed: bool, modifiers: Modifiers) {
    h.event(Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    });
}

fn click(h: &mut Harness<App>, p: Pos2, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(p);
    h.step();
    press(h, p, true, modifiers);
    h.step();
    press(h, p, false, modifiers);
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

fn double_click(h: &mut Harness<App>, p: Pos2) {
    h.hover_at(p);
    h.step();
    for pressed in [true, false, true, false] {
        press(h, p, pressed, Modifiers::NONE);
    }
    h.step();
    h.step();
}

fn drag(h: &mut Harness<App>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.step();
    press(h, from, true, Modifiers::NONE);
    h.step();
    for i in 1..=8 {
        h.hover_at(from + (to - from) * (i as f32 / 8.0));
        h.step();
    }
    press(h, to, false, Modifiers::NONE);
    h.step();
    h.step();
}

/// Runs frames until `done`, for work that finishes in its own time.
fn wait_until(h: &mut Harness<App>, mut done: impl FnMut(&mut App) -> bool) {
    let start = std::time::Instant::now();
    while !done(h.state_mut()) {
        assert!(start.elapsed().as_secs() < 120, "gave up waiting");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn key(h: &mut Harness<App>, modifiers: Modifiers, k: Key) {
    h.key_press_modifiers(modifiers, k);
    h.step();
    h.step();
}

fn selection(h: &Harness<App>) -> Vec<ElementRef> {
    h.state()
        .doc
        .as_ref()
        .unwrap()
        .selection
        .iter()
        .copied()
        .collect()
}

fn position(h: &Harness<App>, r: ElementRef) -> Vec2 {
    let app = h.state();
    let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
    level.element(r).unwrap().position()
}

/// What a click at world point `p` would pick, topmost first, if no light
/// icon is near it on screen.
fn hits(h: &Harness<App>, p: Vec2) -> Vec<ElementRef> {
    let app = h.state();
    let open = app.doc.as_ref().unwrap();
    let level = &open.doc.levels[app.level];
    let view = app.viewport.last_view.unwrap();
    let guard = app.render_state.renderer.read();
    let r = guard.callback_resources.get::<Renderer>().unwrap();
    let sprites = |p: &str| {
        r.sprite(p).map(|t| Sprite {
            size: t.size.as_vec2(),
            alpha: t.alpha.as_ref(),
        })
    };
    let at = view.to_screen(p);
    if level
        .lights
        .iter()
        .any(|l| view.to_screen(l.position).distance(at) <= 20.0)
    {
        return Vec::new();
    }
    let cell = open.doc.grid.cell_size;
    let slop = 4.0 * view.world_per_point();
    pick::hits(level, app.select.filter, cell, &sprites, p, slop)
}

/// An object whose center shows the object itself on top, so clicking
/// there should pick it.
fn clickable_object(h: &Harness<App>) -> (ElementRef, Pos2) {
    let app = h.state();
    let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
    let view = app.viewport.last_view.unwrap();
    let mut objects: Vec<_> = level.objects.iter().collect();
    // Prefer middling sizes so a drag starting at the center grabs it easily.
    objects.sort_by_key(|o| (o.transform.scale.x * 1000.0) as i32);
    for o in objects.iter().rev() {
        let at = view.to_screen(o.transform.position);
        if !view.rect.shrink(100.0).contains(at) {
            continue;
        }
        let me = ElementRef {
            kind: Kind::Object,
            id: o.id,
        };
        if hits(h, o.transform.position).first() == Some(&me) {
            return (me, at);
        }
    }
    panic!("no clickable object");
}

#[test]
fn select_move_undo_deselect() {
    let Some(mut h) = harness() else { return };
    shot(&mut h, "0-opened");
    let (obj, at) = clickable_object(&h);
    let start = position(&h, obj);

    // Click selects exactly the object under the pointer.
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [obj]);
    shot(&mut h, "1-selected");

    // Dragging moves it, snapped to half cells, as one undo step.
    let delta = egui::vec2(160.0, 90.0);
    drag(&mut h, at, at + delta);
    let moved = position(&h, obj);
    assert_ne!(moved, start);
    let half = 128.0;
    let snapped = moved / half;
    assert!(
        (snapped - snapped.round()).abs().max_element() < 1e-3,
        "{moved}"
    );
    assert_eq!(selection(&h), [obj], "still selected after the drag");
    assert_eq!(
        h.state().doc.as_ref().unwrap().history.undo_label(),
        Some("Move")
    );
    shot(&mut h, "2-moved");

    // Undo puts it back and keeps it selected.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(position(&h, obj), start);
    assert_eq!(selection(&h), [obj]);
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(position(&h, obj), moved);
    key(&mut h, Modifiers::COMMAND, Key::Z);

    // The round handle rotates about the box center; Shift snaps to 15°.
    let (rot_before, knob, center) = {
        let app = h.state();
        let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
        let e = level.element(obj).unwrap();
        let view = app.viewport.last_view.unwrap();
        let guard = app.render_state.renderer.read();
        let r = guard.callback_resources.get::<Renderer>().unwrap();
        let sprites = |p: &str| {
            r.sprite(p).map(|t| Sprite {
                size: t.size.as_vec2(),
                alpha: t.alpha.as_ref(),
            })
        };
        let shape = pick::Shape::of(&e, 256.0, &sprites);
        let b = pick::selection_box(std::slice::from_ref(&shape)).unwrap();
        let (_, knob) = crate::select::rotate_knob(&view, &b);
        let Element::Object(o) = e else {
            unreachable!()
        };
        (o.transform.rotation, knob, view.to_screen(b.center))
    };
    // A quarter turn clockwise around the center, plus a little extra that snapping removes.
    let arm = knob - center;
    let turned = center + egui::vec2(-arm.y, arm.x) * 1.0 + egui::vec2(0.0, 6.0);
    h.event(Event::ModifiersChanged(Modifiers::SHIFT));
    drag(&mut h, knob, turned);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    let rot_after = match h.state().doc.as_ref().unwrap().doc.levels[0].element(obj) {
        Some(Element::Object(o)) => o.transform.rotation,
        _ => unreachable!(),
    };
    let turn = (rot_after - rot_before).to_degrees();
    assert!((turn - 90.0).abs() < 1e-3, "turned {turn}°");
    assert_eq!(position(&h, obj), start, "rotating about its own center");
    shot(&mut h, "2b-rotated");
    key(&mut h, Modifiers::COMMAND, Key::Z);

    // Clicking empty space (outside the map) deselects.
    let view = h.state().viewport.last_view.unwrap();
    let empty = view.rect.left_top() + egui::vec2(5.0, 5.0);
    click(&mut h, empty, Modifiers::NONE);
    assert!(selection(&h).is_empty());

    // So does Esc.
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [obj]);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(selection(&h).is_empty());

    // Box-select from empty space picks up whole elements inside the box.
    let to = view.rect.center();
    drag(&mut h, empty, to);
    let boxed = selection(&h);
    assert!(!boxed.is_empty());
    shot(&mut h, "3-marquee");

    // Delete removes them in one step; undo brings them all back.
    let count = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level]
            .objects
            .len()
    };
    let before = count(&h);
    key(&mut h, Modifiers::NONE, Key::Delete);
    assert!(count(&h) < before);
    assert!(selection(&h).is_empty());
    shot(&mut h, "4-deleted");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(count(&h), before);
    assert_eq!(selection(&h), boxed);
}

#[test]
fn group_toggle_walls() {
    use egui_kittest::kittest::Queryable;

    let Some(mut h) = harness() else { return };
    let walls = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level]
            .walls
            .iter()
            .map(|w| w.blocks)
            .collect::<Vec<_>>()
    };
    let count = walls(&h).len();
    assert!(count > 1);

    // Pick only walls, then select them all.
    {
        let filter = &mut h.state_mut().select.filter;
        for kind in Kind::ALL {
            filter.set(kind, kind == Kind::Wall);
        }
    }
    key(&mut h, Modifiers::COMMAND, Key::A);
    assert_eq!(selection(&h).len(), count);
    assert!(selection(&h).iter().all(|r| r.kind == Kind::Wall));
    shot(&mut h, "5-walls-selected");

    // Their shared dropdown sets what every one blocks, as one step.
    h.get_by_role_and_label(Role::ComboBox, "Blocks").click();
    h.run_steps(2);
    h.get_by_label("Nothing").click();
    h.run_steps(2);
    assert!(walls(&h).iter().all(|b| *b == Blocks::None));
    assert_eq!(
        h.state().doc.as_ref().unwrap().history.undo_label(),
        Some(crate::inspector::BLOCKS_UNDO)
    );
    shot(&mut h, "6-walls-unblocked");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(walls(&h).iter().all(|b| *b == Blocks::LightAndVision));
    assert_eq!(selection(&h).len(), count, "undo reselects the walls");

    // Their shared direction makes them all one way, then flips them all.
    let sides = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level]
            .walls
            .iter()
            .map(|w| w.blocked_side)
            .collect::<Vec<_>>()
    };
    let undo_label = |h: &Harness<App>| {
        let label = h.state().doc.as_ref().unwrap().history.undo_label();
        label.map(str::to_owned)
    };
    assert!(sides(&h).iter().all(|s| *s == BlockedSide::Both));
    // Nothing to flip yet.
    let before = undo_label(&h);
    h.get_by_label("Flip").click();
    h.run_steps(2);
    assert!(sides(&h).iter().all(|s| *s == BlockedSide::Both));
    assert_eq!(undo_label(&h), before);
    h.get_by_role_and_label(Role::ComboBox, "Direction").click();
    h.run_steps(2);
    h.get_by_label("One way").click();
    h.run_steps(2);
    assert!(sides(&h).iter().all(|s| *s == BlockedSide::Right));
    assert_eq!(undo_label(&h).as_deref(), Some(crate::inspector::SIDE_UNDO));
    shot(&mut h, "7-walls-one-way");
    h.get_by_label("Flip").click();
    h.run_steps(2);
    assert!(sides(&h).iter().all(|s| *s == BlockedSide::Left));
    assert_eq!(
        undo_label(&h).as_deref(),
        Some(crate::inspector::FLIP_SIDE_UNDO)
    );
    shot(&mut h, "8-walls-flipped");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(sides(&h).iter().all(|s| *s == BlockedSide::Right));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(sides(&h).iter().all(|s| *s == BlockedSide::Both));
}

/// A spot inside `room` with nothing else on top.
fn bare_floor(h: &Harness<App>, room: &mappie_doc::Tiles) -> Vec2 {
    let me = ElementRef {
        kind: Kind::Tiles,
        id: room.id,
    };
    let (min, max) = room
        .outline
        .iter()
        .fold((Vec2::MAX, Vec2::MIN), |(lo, hi), &p| {
            (lo.min(p), hi.max(p))
        });
    (0..64)
        .flat_map(|i| {
            (0..64).map(move |j| min + (max - min) * Vec2::new(i as f32, j as f32) / 64.0)
        })
        .find(|&p| hits(h, p) == [me])
        .expect("bare floor in the room")
}

#[test]
fn room_floor_selects_moves_and_deletes() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let level = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level].clone()
    };
    let start = level(&h);
    let room = &start.tiles[0];
    let me = ElementRef {
        kind: Kind::Tiles,
        id: room.id,
    };
    let wall = room.wall.expect("the room has its wall");
    let doors = |l: &mappie_doc::Level| {
        l.portals
            .iter()
            .filter(|p| p.wall.is_some_and(|at| at.wall == wall))
            .count()
    };
    assert!(doors(&start) > 0);

    let floor = bare_floor(&h, room);
    let view = h.state().viewport.last_view.unwrap();
    let at = view.to_screen(floor);

    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [me]);
    shot(&mut h, "7-room-selected");

    // Dragging the selected floor moves the room's wall and doors along.
    let cell = 256.0 / view.world_per_point();
    drag(&mut h, at, at + egui::vec2(cell, 0.0));
    let moved = level(&h);
    let delta = moved.tiles[0].outline[0] - room.outline[0];
    assert!(delta.x > 128.0 && delta.y == 0.0, "{delta}");
    let wall_at = |l: &mappie_doc::Level| l.walls.iter().find(|w| w.id == wall).unwrap().points[0];
    assert_eq!(wall_at(&moved) - wall_at(&start), delta);
    // The room is off the grid, but its tiles snap onto it.
    let origin = moved.tiles[0].origin;
    assert_eq!(origin, (origin / 256.0).round() * 256.0, "{origin}");
    shot(&mut h, "8-room-moved");

    key(&mut h, Modifiers::NONE, Key::Delete);
    let gone = level(&h);
    assert!(gone.tiles.is_empty());
    assert!(gone.walls.iter().all(|w| w.id != wall));
    assert_eq!(doors(&gone), 0);
    shot(&mut h, "9-room-deleted");

    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    let back = level(&h);
    assert_eq!(back.tiles, start.tiles);
    assert_eq!(wall_at(&back), wall_at(&start));
    assert_eq!(doors(&back), doors(&start));
}

#[test]
fn room_points_edit_floor_and_walls_together() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let level = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level].clone()
    };
    let start = level(&h);
    let room = start.tiles[0].clone();
    let me = ElementRef {
        kind: Kind::Tiles,
        id: room.id,
    };
    let wall = room.wall.unwrap();
    let wall_of = |l: &mappie_doc::Level| l.walls.iter().find(|w| w.id == wall).unwrap().clone();
    let view = h.state().viewport.last_view.unwrap();
    let screen = |p: Vec2| view.to_screen(p);

    // Double-clicking bare floor selects the room and edits its points.
    let floor = bare_floor(&h, &room);
    double_click(&mut h, screen(floor));
    assert_eq!(selection(&h), [me]);
    assert_eq!(h.state().select.editing_points(), Some(me));
    shot(&mut h, "10-room-points");

    // Drag the bottom-left corner onto the grid: the wall's corner follows,
    // and the doors along the bottom stay in the wall.
    let corner = room.outline[1];
    assert_eq!(corner, Vec2::new(2890.0, 4992.0));
    let target = Vec2::new(2816.0, 5120.0);
    drag(&mut h, screen(corner), screen(target));
    let moved = level(&h);
    assert_eq!(moved.tiles[0].outline[1], target);
    assert_eq!(wall_of(&moved).points[1], target);
    assert_eq!(moved.tiles[0].origin, room.origin, "tiles stay on the grid");
    let w = wall_of(&moved);
    for p in &moved.portals {
        let Some(at) = p.wall.filter(|at| at.wall == wall) else {
            continue;
        };
        let i = at.segment as usize;
        let on = w.points[i].lerp(w.points[(i + 1) % 4], at.t);
        assert!(on.distance(p.transform.position) < 0.01, "{p:?}");
    }
    shot(&mut h, "11-corner-moved");

    // Double-click the top edge to add a point there, then delete it.
    let edge = (room.outline[2] + room.outline[3]) * 0.5 + Vec2::new(100.0, 0.0);
    double_click(&mut h, screen(edge));
    let added = level(&h);
    assert_eq!(added.tiles[0].outline.len(), 5);
    assert_eq!(wall_of(&added).points.len(), 5);
    key(&mut h, Modifiers::NONE, Key::Delete);
    let removed = level(&h);
    assert_eq!(removed.tiles[0].outline, moved.tiles[0].outline);
    assert_eq!(wall_of(&removed).points, wall_of(&moved).points);
    assert_eq!(
        selection(&h),
        [me],
        "Delete removed the point, not the room"
    );

    // Esc stops editing points but keeps the room selected.
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(h.state().select.editing_points(), None);
    assert_eq!(selection(&h), [me]);

    for _ in 0..3 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    let back = level(&h);
    assert_eq!(back.tiles, start.tiles);
    assert_eq!(back.walls, start.walls);
    assert_eq!(back.portals, start.portals);
}

#[test]
fn room_pickers_show_pictures() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    key(&mut h, Modifiers::NONE, Key::B);
    h.state_mut()
        .room
        .set_queries("marble tiles a black", "wall brick earthy a");
    h.run_steps(2);
    let find = |list: &[crate::room::Asset], name: &str| {
        list.iter().find(|a| a.name == name).unwrap().path.clone()
    };
    let tile = find(&h.state().tilesets, "Marble Tiles A Black");
    let wall = find(&h.state().wall_textures, "Wall Brick Earthy A");

    h.get_by_label("Marble Tiles A Black").click();
    h.get_by_label("Wall Brick Earthy A").click();
    h.run_steps(2);
    assert_eq!(h.state().room.tileset, tile);
    assert_eq!(h.state().room.wall, wall);

    // Pictures load in the background; walls come as readable strips.
    wait_until(&mut h, |app| {
        let tile_ready = app.thumbs.picture(&tile, Form::Thumb).is_some();
        tile_ready && app.thumbs.picture(&wall, Form::Strip).is_some()
    });
    h.step();
    let app = h.state_mut();
    assert!(app.thumbs.picture(&tile, Form::Thumb).is_some());
    let [w, h_px] = app.thumbs.picture(&wall, Form::Strip).unwrap().size();
    assert_eq!(w / h_px, crate::thumbs::STRIP_ASPECT as usize);
    h.state_mut().room.set_queries("", "");
    h.run_steps(30);
    shot(&mut h, "15-room-pickers");
}

#[test]
fn door_tool_sets_doors_in_walls() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let level = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level].clone()
    };
    let start = level(&h);
    key(&mut h, Modifiers::NONE, Key::D);
    assert_eq!(h.state().tool, crate::app::Tool::Door);
    wait_until(&mut h, |app| app.door_catalog.is_some());
    h.state_mut()
        .doors
        .browser
        .set_query("door wood dark k1 1x1");
    h.run_steps(2);
    let app = h.state_mut();
    let catalog = app.door_catalog.as_ref().unwrap();
    assert!(catalog.assets.len() > 500, "{}", catalog.assets.len());
    let matches = app.doors.browser.matches(catalog).to_vec();
    let name = matches
        .iter()
        .map(|&i| catalog.assets[i as usize].name.clone())
        .find(|n| n == "Door Wood Dark K1 1x1")
        .unwrap();
    h.get_by_label(&name).click();
    h.run_steps(2);
    let door = h.state().doors.chosen.clone().unwrap();
    assert!(h.state().doors.closed);

    // The clear stretch of the room's east wall, south of its door.
    let wall = start.walls[0].clone();
    let (a, b) = (wall.points[3], wall.points[0]);
    let spot = Vec2::new(a.x, 4770.0);
    let view = h.state().viewport.last_view.unwrap();
    let screen = view.to_screen(spot);
    h.hover_at(screen);
    wait_until(&mut h, |app| app.thumbs.preview(&door).is_some());
    h.run_steps(2);
    shot(&mut h, "16-door-preview");

    // Clicking sets it in the wall, as wide as its art, and selects it.
    click(&mut h, screen, Modifiers::NONE);
    let placed = level(&h);
    assert_eq!(placed.portals.len(), start.portals.len() + 1);
    let new = placed.portals.last().unwrap().clone();
    assert_eq!(new.texture, door);
    assert_eq!(new.radius, 128.0);
    assert!(new.closed);
    assert_eq!(new.wall.unwrap().wall, wall.id);
    let along = (b - a).normalize();
    assert!((new.transform.position - a).perp_dot(along).abs() < 0.01);
    let r = ElementRef {
        kind: Kind::Portal,
        id: new.id,
    };
    assert_eq!(selection(&h), [r]);

    // In the select tool, dragging it slides it along the wall, even when
    // the pointer wanders off the wall.
    key(&mut h, Modifiers::NONE, Key::V);
    let view = h.state().viewport.last_view.unwrap();
    let shift = along * 128.0 + along.perp() * 40.0;
    drag(
        &mut h,
        view.to_screen(new.transform.position),
        view.to_screen(new.transform.position + shift),
    );
    let slid = level(&h).portals.last().unwrap().clone();
    // It stops short of the corner.
    assert_eq!(slid.transform.position, Vec2::new(a.x, 4832.0));
    assert_eq!(selection(&h), [r]);
    shot(&mut h, "17-door-slid");

    // F turns it around where it is, and Delete takes only the door.
    key(&mut h, Modifiers::NONE, Key::F);
    let turned = level(&h).portals.last().unwrap().clone();
    assert_eq!(turned.transform.position, slid.transform.position);
    assert_eq!(turned.direction, slid.direction.map(|d| -d));
    key(&mut h, Modifiers::NONE, Key::Delete);
    let gone = level(&h);
    assert_eq!(gone.portals, start.portals);
    assert_eq!(gone.walls, start.walls);
}

#[test]
fn light_tool_places_and_picks_up_lights() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let lights = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level]
            .lights
            .clone()
    };
    let start = lights(&h);
    key(&mut h, Modifiers::NONE, Key::L);
    assert_eq!(h.state().tool, crate::app::Tool::Light);
    wait_until(&mut h, |app| app.light_catalog.is_some());
    let catalog = h.state().light_catalog.as_ref().unwrap();
    assert!(catalog.assets.len() > 50, "{}", catalog.assets.len());
    let shape = h.state().lights.chosen.clone().unwrap();
    assert!(catalog.assets.iter().any(|a| a.path == shape));

    // The preview loads in the background.
    let view = h.state().viewport.last_view.unwrap();
    let spot = Pos2::new(900.0, 450.0);
    h.hover_at(spot);
    wait_until(&mut h, |app| app.thumbs.preview(&shape).is_some());
    h.run_steps(2);
    shot(&mut h, "18-light-preview");

    // Clicking places one with the tool's settings, and selects it.
    click(&mut h, spot, Modifiers::NONE);
    let placed = lights(&h);
    assert_eq!(placed.len(), start.len() + 1);
    let first = placed.last().unwrap().clone();
    assert!(first.position.distance(view.to_world(spot)) < 0.01);
    assert_eq!((first.range, first.intensity), (5.0, 1.0));
    assert_eq!(first.texture, shape);
    assert!(first.shadows);
    assert_eq!(
        selection(&h),
        [ElementRef {
            kind: Kind::Light,
            id: first.id,
        }]
    );
    // With the pointer off the map, what shows is the real lighting.
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "19-light-placed");

    // Dragging places one at the start of the drag, reaching the end.
    let (from, to) = (Pos2::new(700.0, 300.0), Pos2::new(800.0, 300.0));
    drag(&mut h, from, to);
    let dragged = lights(&h).last().unwrap().clone();
    assert_eq!(lights(&h).len(), start.len() + 2);
    assert!(dragged.position.distance(view.to_world(from)) < 0.01);
    let cell = 256.0;
    let reach = view.to_world(from).distance(view.to_world(to)) / cell;
    assert!((dragged.range - reach).abs() < 0.2, "{}", dragged.range);

    // Alt+click picks up an existing light's settings.
    let old = &start[0];
    click(&mut h, view.to_screen(old.position), Modifiers::ALT);
    assert_eq!(lights(&h).len(), start.len() + 2);
    let tool = &h.state().lights;
    assert_eq!((tool.range, tool.color), (old.range, old.color));
    assert_eq!(tool.chosen.as_ref(), Some(&old.texture));

    // Undo takes each one back off.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(lights(&h), start);
}

#[test]
fn room_tool_joins_and_cuts_rooms() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let level = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level].clone()
    };
    let area = |ring: &[Vec2]| {
        let n = ring.len();
        (0..n)
            .map(|i| ring[i].perp_dot(ring[(i + 1) % n]))
            .sum::<f32>()
            .abs()
            * 0.5
    };
    let start = level(&h);
    let room = start.tiles[0].clone();
    let wall = room.wall.unwrap();
    let wall_of = |l: &mappie_doc::Level| l.walls.iter().find(|w| w.id == wall).unwrap().clone();

    // B picks the room tool, offering more of the room that's there.
    key(&mut h, Modifiers::NONE, Key::B);
    let view = h.state().viewport.last_view.unwrap();
    let screen = |p: Vec2| view.to_screen(p);
    assert_eq!(h.state().tool, crate::app::Tool::Room);
    assert_eq!(h.state().room.tileset, room.tileset);
    assert_eq!(h.state().room.wall, wall_of(&start).texture);

    // A rectangle over the room's bottom-right corner joins it: one floor,
    // one wall around both, and every door still in it where it was.
    drag(
        &mut h,
        screen(Vec2::new(3840.0, 4608.0)),
        screen(Vec2::new(4864.0, 5376.0)),
    );
    let joined = level(&h);
    let [floor] = joined.tiles.as_slice() else {
        panic!("{:?}", joined.tiles)
    };
    let w = wall_of(&joined);
    assert_eq!(joined.walls.len(), start.walls.len());
    assert_eq!(floor.wall, Some(wall));
    assert_eq!(w.points.len(), 8);
    let added = 1024.0 * 768.0 - (4042.0 - 3840.0) * (4992.0 - 4608.0);
    let both = area(&room.outline) + added;
    assert!((area(&floor.outline) - both).abs() < 1.0);
    assert!((area(&w.points) - both).abs() < 1.0);
    assert_eq!(joined.portals.len(), start.portals.len());
    for (before, after) in start.portals.iter().zip(&joined.portals) {
        assert!(before.transform.position.distance(after.transform.position) < 0.01);
        assert_eq!(before.transform.rotation, after.transform.rotation);
        let at = after.wall.unwrap();
        let i = at.segment as usize;
        let on = w.points[i].lerp(w.points[(i + 1) % w.points.len()], at.t);
        assert!(on.distance(after.transform.position) < 0.01, "{after:?}");
    }
    assert_eq!(
        selection(&h),
        [ElementRef {
            kind: Kind::Tiles,
            id: floor.id
        }]
    );
    shot(&mut h, "12-room-joined");

    // Click a notch out of the top wall, finishing with Alt to cut: the
    // door that was there goes with it.
    let notch = [
        Vec2::new(3200.0, 3712.0),
        Vec2::new(3712.0, 3712.0),
        Vec2::new(3712.0, 4096.0),
        Vec2::new(3200.0, 4096.0),
    ];
    for &c in &notch {
        click(&mut h, screen(c), Modifiers::NONE);
    }
    click(&mut h, screen(notch[0]), Modifiers::ALT);
    let cut = level(&h);
    let [floor] = cut.tiles.as_slice() else {
        panic!("{:?}", cut.tiles)
    };
    let w = wall_of(&cut);
    assert_eq!(w.points.len(), 12);
    let less = both - 512.0 * 256.0;
    assert!((area(&floor.outline) - less).abs() < 1.0);
    assert!((area(&w.points) - less).abs() < 1.0);
    let door = Vec2::new(3456.0, 3840.0);
    assert!(
        cut.portals
            .iter()
            .all(|p| p.transform.position.distance(door) > 1.0)
    );
    assert_eq!(cut.portals.len(), start.portals.len() - 1);
    shot(&mut h, "13-room-cut");

    // Esc goes back to selecting, and undo takes both steps back.
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(h.state().tool, crate::app::Tool::Select);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    let back = level(&h);
    assert_eq!(back.tiles, start.tiles);
    assert_eq!(back.walls, start.walls);
    assert_eq!(back.portals, start.portals);
}

#[test]
fn several_tags_can_be_ticked_at_once() {
    let Some(mut h) = harness() else {
        return;
    };
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    let shown = |h: &mut Harness<App>| {
        let app = h.state_mut();
        let catalog = app.catalog.as_ref().unwrap();
        app.objects.browser.matches(catalog).to_vec()
    };
    let everything = shown(&mut h);
    let (tags, label) = {
        let catalog = h.state().catalog.as_ref().unwrap();
        assert!(catalog.tags.len() > 2, "{}", catalog.tags.len());
        let label = |t: usize| format!("{} ({})", catalog.tags[t].0, catalog.tags[t].1.len());
        (catalog.tags.clone(), [label(0), label(1)])
    };

    // Ticking two tags shows what's in either, and the list stays open.
    h.get_by_value("Any tag").click();
    h.run_steps(2);
    h.get_by_label(&label[0]).click();
    h.run_steps(2);
    h.get_by_label(&label[1]).click();
    h.run_steps(2);
    assert_eq!(
        h.state()
            .objects
            .browser
            .ticked_tags()
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        [0, 1]
    );
    let mut either: Vec<u32> = tags[0].1.iter().chain(&tags[1].1).copied().collect();
    either.sort_unstable();
    either.dedup();
    assert_eq!(shown(&mut h), either);
    assert!(either.len() < everything.len());
    shot(&mut h, "tags-ticked");

    // Finding tags by name, then ticking all of them.
    h.get_by_label("Uncheck all").click();
    h.run_steps(2);
    assert!(h.state().objects.browser.ticked_tags().is_empty());
    assert_eq!(shown(&mut h), everything);
    let word = tags[0].0.split_whitespace().next().unwrap().to_lowercase();
    // The tag finder is the box after the search.
    h.get_all_by_role(Role::TextInput).nth(1).unwrap().click();
    h.run_steps(1);
    h.get_all_by_role(Role::TextInput)
        .nth(1)
        .unwrap()
        .type_text(&word);
    h.run_steps(2);
    h.get_by_label("Check all shown").click();
    h.run_steps(2);
    let named: Vec<usize> = (0..tags.len())
        .filter(|&t| tags[t].0.to_lowercase().contains(&word))
        .collect();
    assert_eq!(
        h.state()
            .objects
            .browser
            .ticked_tags()
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        named
    );

    // Uncheck all clears the filter.
    h.get_by_label("Uncheck all").click();
    h.run_steps(2);
    assert!(h.state().objects.browser.ticked_tags().is_empty());
    assert_eq!(shown(&mut h), everything);
}

#[test]
fn object_tool_finds_and_places() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let objects = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level]
            .objects
            .clone()
    };
    let start = objects(&h);

    // O picks the object tool; a search narrows the browser to one asset.
    key(&mut h, Modifiers::NONE, Key::O);
    let (_, on_original) = clickable_object(&h);
    let view = h.state().viewport.last_view.unwrap();
    assert_eq!(h.state().tool, crate::app::Tool::Object);
    // The catalog of every pack's objects is gathered in the background.
    wait_until(&mut h, |app| app.catalog.is_some());
    h.state_mut()
        .objects
        .browser
        .set_query("barrel wood light water clear a1");
    h.run_steps(2);
    let app = h.state_mut();
    let catalog = app.catalog.as_ref().unwrap();
    assert!(catalog.assets.len() > 100_000, "{}", catalog.assets.len());
    let matches = app.objects.browser.matches(catalog).to_vec();
    let [barrel] = matches.as_slice() else {
        panic!("{matches:?}")
    };
    let (barrel, name) = {
        let a = &catalog.assets[*barrel as usize];
        (a.path.clone(), a.name.clone())
    };
    h.get_by_label(&name).click();
    h.run_steps(2);
    assert_eq!(h.state().objects.chosen.as_ref(), Some(&barrel));

    // Thumbnails and the preview load in the background.
    let spot = Pos2::new(900.0, 450.0);
    h.hover_at(spot);
    wait_until(&mut h, |app| {
        app.thumbs.preview(&barrel).is_some() && app.thumbs.picture(&barrel, Form::Thumb).is_some()
    });
    h.step();
    assert!(h.state_mut().thumbs.preview(&barrel).is_some());
    shot(&mut h, "14-object-browser");

    // Clicking places it where the cursor is, on DD's usual layer, and
    // selects it.
    click(&mut h, spot, Modifiers::NONE);
    let placed = objects(&h);
    assert_eq!(placed.len(), start.len() + 1);
    let o = placed.last().unwrap();
    assert_eq!(o.texture, barrel);
    assert!(o.transform.position.distance(view.to_world(spot)) < 0.01);
    assert_eq!((o.layer, o.shadow, o.mirror), (100, true, false));
    assert_eq!(o.transform.scale, Vec2::ONE);
    assert_eq!(
        selection(&h),
        [ElementRef {
            kind: Kind::Object,
            id: o.id
        }]
    );

    // R turns and F flips the next one.
    key(&mut h, Modifiers::NONE, Key::R);
    key(&mut h, Modifiers::NONE, Key::F);
    let spot2 = spot + egui::vec2(120.0, 0.0);
    click(&mut h, spot2, Modifiers::NONE);
    let o = objects(&h).last().unwrap().clone();
    assert!((o.transform.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    assert!(o.mirror);

    // Alt is only for turning: Alt+click on another object places one
    // more, rather than picking that one up.
    click(&mut h, on_original, Modifiers::ALT);
    assert_eq!(objects(&h).len(), start.len() + 3);
    assert_eq!(objects(&h).last().unwrap().texture, barrel);
    assert_eq!(h.state().objects.chosen.as_ref(), Some(&barrel));
    h.hover_at(spot2 + egui::vec2(0.0, 150.0));
    h.run_steps(3);
    shot(&mut h, "15-object-placed");

    // Esc goes back to selecting; undo takes them all away.
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(h.state().tool, crate::app::Tool::Select);
    for _ in 0..3 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    assert_eq!(objects(&h), start);
}

#[test]
fn terrain_tool_paints_and_undoes() {
    let Some(mut h) = harness() else {
        return;
    };
    let weights = |h: &Harness<App>| {
        let app = h.state();
        let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
        level.terrain.as_ref().unwrap().weights.clone()
    };
    let slots = |h: &Harness<App>| {
        let app = h.state();
        let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
        level.terrain.as_ref().unwrap().slots.clone()
    };
    let start = weights(&h);
    let start_slots = slots(&h);
    key(&mut h, Modifiers::NONE, Key::T);
    assert_eq!(h.state().tool, crate::app::Tool::Terrain);
    wait_until(&mut h, |app| app.terrain_catalog.is_some());
    let catalog = h.state().terrain_catalog.as_ref().unwrap();
    assert!(catalog.assets.len() > 13, "{}", catalog.assets.len());

    // The swatches load in the background.
    let wanted = start_slots[0].clone().unwrap();
    wait_until(&mut h, |app| {
        app.thumbs.picture(&wanted, Form::Swatch).is_some()
    });
    h.run_steps(3);
    shot(&mut h, "21-terrain-panel");

    // Key 4 chooses the snow, which shows up well on this desert map.
    key(&mut h, Modifiers::NONE, Key::Num4);
    assert_eq!(h.state().terrain.slot, 3);
    let (from, to) = (Pos2::new(650.0, 300.0), Pos2::new(1000.0, 500.0));
    let view = h.state().viewport.last_view.unwrap();
    drag(&mut h, from, to);
    let painted = weights(&h);
    assert_ne!(painted, start);
    let app = h.state();
    let doc = &app.doc.as_ref().unwrap().doc;
    let terrain = doc.levels[app.level].terrain.as_ref().unwrap();
    let mid = view.to_world(from + (to - from) * 0.5);
    assert_eq!(terrain.strongest_slot(&doc.grid, mid), Some(3));
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "22-terrain-painted");

    // One stroke, one undo; the picture goes back too.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(weights(&h), start);
    h.run_steps(3);
    shot(&mut h, "23-terrain-undone");
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(weights(&h), painted);

    // Esc in the middle of a stroke takes it back and stays in the tool.
    h.hover_at(from);
    h.step();
    press(&h, from, true, Modifiers::NONE);
    h.step();
    h.hover_at(Pos2::new(700.0, 600.0));
    h.step();
    assert_ne!(weights(&h), painted);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(weights(&h), painted);
    assert_eq!(h.state().tool, crate::app::Tool::Terrain);
    press(&h, Pos2::new(700.0, 600.0), false, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(weights(&h), painted);

    // Alt+click picks up what's on the map.
    click(&mut h, from + (to - from) * 0.5, Modifiers::ALT);
    assert_eq!(h.state().terrain.slot, 3);
    assert_eq!(weights(&h), painted);

    // Clicking a texture in the browser swaps the chosen slot's, as one undo.
    h.state_mut().terrain.browser.set_query("grass terrain");
    h.run_steps(3);
    let app = h.state_mut();
    let catalog = app.terrain_catalog.as_ref().unwrap();
    let first = app.terrain.browser.matches(catalog)[0] as usize;
    let grass = (
        catalog.assets[first].path.clone(),
        catalog.assets[first].name.clone(),
    );
    // Swatches come from the packs' own small thumbnails, so they're quick.
    let started = std::time::Instant::now();
    while h
        .state_mut()
        .thumbs
        .picture(&grass.0, Form::Swatch)
        .is_none()
    {
        assert!(started.elapsed().as_secs() < 3, "swatch too slow");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    h.get_by_label(&grass.1).click();
    h.run_steps(3);
    assert_eq!(slots(&h)[3].as_deref(), Some(grass.0.as_str()));
    assert_eq!(weights(&h), painted);
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "24-terrain-swapped");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(slots(&h), start_slots);

    // Terrain can be switched off, and painting then does nothing.
    assert!(h.query_by_label("Terrain on").is_none(), "folded away");
    fold(&mut h, crate::terrain::TERRAIN);
    h.get_by_label("Terrain on").click();
    h.run_steps(3);
    let enabled = |h: &Harness<App>| {
        let app = h.state();
        let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
        level.terrain.as_ref().map(|t| t.enabled)
    };
    assert_eq!(enabled(&h), Some(false));
    drag(&mut h, from, to);
    assert_eq!(weights(&h), painted);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(enabled(&h), Some(true));

    // A level with no terrain gets one untextured layer when it's turned on.
    let app = h.state_mut();
    let level = app.level;
    app.doc.as_mut().unwrap().doc.levels[level].terrain = None;
    h.run_steps(2);
    h.get_by_label("Terrain on").click();
    h.run_steps(3);
    assert_eq!(enabled(&h), Some(true));
    assert_eq!(slots(&h), [None]);
    assert_eq!(h.state().terrain.slot, 0);
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "25-terrain-new");
}

/// The terrain of the level showing.
fn terrain_of(h: &Harness<App>) -> mappie_doc::Terrain {
    let app = h.state();
    let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
    level.terrain.clone().unwrap()
}

/// Searches the terrain browser and clicks the first match, once its
/// swatch has loaded. Returns its path and name.
fn pick_terrain(h: &mut Harness<App>, query: &str) -> (String, String) {
    h.state_mut().terrain.browser.set_query(query);
    h.run_steps(3);
    let app = h.state_mut();
    let catalog = app.terrain_catalog.as_ref().unwrap();
    let first = app.terrain.browser.matches(catalog)[0] as usize;
    let asset = &catalog.assets[first];
    let (path, name) = (asset.path.clone(), asset.name.clone());
    wait_until(h, |app| app.thumbs.picture(&path, Form::Swatch).is_some());
    h.run_steps(2);
    // The browser is below the list of layers, which may show the same name.
    let lowest = h
        .query_all_by_label(&name)
        .map(|n| n.rect())
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap();
    click(h, lowest.center(), Modifiers::NONE);
    h.run_steps(2);
    (path, name)
}

/// Where the row of the list of layers named `name` is.
fn layer_row(h: &Harness<App>, name: &str) -> egui::Rect {
    h.query_all_by_label(name)
        .map(|n| n.rect())
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap()
}

#[test]
fn terrain_layers_can_be_added_moved_and_removed() {
    let Some(mut h) = bare_app() else { return };
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    // New maps start with one untextured layer.
    assert_eq!(terrain_of(&h).slots, [None]);
    key(&mut h, Modifiers::NONE, Key::T);
    wait_until(&mut h, |app| app.terrain_catalog.is_some());
    h.run_steps(2);

    // Its texture can be chosen.
    let (sand, sand_name) = pick_terrain(&mut h, "sand");
    assert_eq!(terrain_of(&h).slots, [Some(sand.clone())]);

    // Layers can be added, more than Dungeondraft's four or eight.
    for _ in 0..9 {
        button(&mut h, "Add layer");
    }
    assert_eq!(terrain_of(&h).slots.len(), 10);
    assert_eq!(h.state().terrain.slot, 9);
    let (dirt, dirt_name) = pick_terrain(&mut h, "dirt");
    assert_eq!(terrain_of(&h).slots[9], Some(dirt.clone()));
    assert!(terrain_of(&h).slots[1..9].iter().all(Option::is_none));

    // The tenth layer paints and shows.
    let (from, to) = (Pos2::new(650.0, 300.0), Pos2::new(1000.0, 500.0));
    drag(&mut h, from, to);
    let view = h.state().viewport.last_view.unwrap();
    let mid = view.to_world(from + (to - from) * 0.5);
    let grid = h.state().doc.as_ref().unwrap().doc.grid.clone();
    assert_eq!(terrain_of(&h).strongest_slot(&grid, mid), Some(9));
    assert!(h.state().doc.as_ref().unwrap().report.failed.is_empty());
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "terrain-ten-layers");

    // Dragging a layer's row moves it, along with what's painted with it.
    let dirt_row = layer_row(&h, &dirt_name);
    let sand_row = layer_row(&h, &sand_name);
    let (from, to) = (
        dirt_row.center(),
        sand_row.center_top() + egui::vec2(0.0, 3.0),
    );
    h.hover_at(from);
    h.step();
    press(&h, from, true, Modifiers::NONE);
    for i in 1..=8 {
        h.hover_at(from + (to - from) * (i as f32 / 8.0));
        h.step();
    }
    // Nothing moves until it's let go.
    assert_eq!(terrain_of(&h).slots[9], Some(dirt.clone()));
    shot(&mut h, "terrain-layer-dragging");
    press(&h, to, false, Modifiers::NONE);
    h.run_steps(2);
    let moved = terrain_of(&h);
    assert_eq!(moved.slots[0], Some(dirt.clone()));
    assert_eq!(moved.slots[1], Some(sand.clone()));
    assert_eq!(moved.strongest_slot(&grid, mid), Some(0));
    assert_eq!(h.state().terrain.slot, 0);
    shot(&mut h, "terrain-layer-moved");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(terrain_of(&h).slots[9], Some(dirt.clone()));
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(terrain_of(&h).slots[0], Some(dirt.clone()));

    // Removing it gives the ground it covered to the first layer left.
    button(&mut h, "Remove layer");
    let removed = terrain_of(&h);
    assert_eq!(removed.slots.len(), 9);
    assert_eq!(removed.slots[0], Some(sand.clone()));
    assert_eq!(removed.strongest_slot(&grid, mid), Some(0));
    assert!(removed.weights.chunks(9).all(|w| w[0] == 255));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(terrain_of(&h).slots[0], Some(dirt));

    // Keys choose the first nine.
    key(&mut h, Modifiers::NONE, Key::Num3);
    assert_eq!(h.state().terrain.slot, 2);
}

#[test]
fn object_tool_scatters_along_a_drag() {
    let Some(mut h) = harness() else {
        return;
    };
    let objects = |h: &Harness<App>| {
        let app = h.state();
        let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
        level.objects.clone()
    };
    let start = objects(&h);
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    let app = h.state_mut();
    let barrel = app
        .catalog
        .as_ref()
        .unwrap()
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().contains("barrel"))
        .map(|a| a.path.clone())
        .unwrap();
    app.objects.chosen = Some(barrel.clone());
    app.objects.variation = Variation {
        turn: Turn::Any,
        size: 40.0,
        flip: true,
    };
    let (from, to) = (Pos2::new(450.0, 440.0), Pos2::new(1050.0, 470.0));
    let view = h.state().viewport.last_view.unwrap();
    drag(&mut h, from, to);

    let after = objects(&h);
    let added = &after[start.len()..];
    assert!(added.len() >= 10, "{}", added.len());
    assert!(added.iter().all(|o| o.texture == barrel));
    let first = added[0].transform.position;
    assert!(first.distance(view.to_world(from)) <= 0.5 * 256.0 + 0.01);
    // They differ from each other, within the limits set.
    let scales: Vec<f32> = added.iter().map(|o| o.transform.scale.x).collect();
    assert!(
        scales.iter().all(|s| (0.59..=1.41).contains(s)),
        "{scales:?}"
    );
    assert!(scales.iter().any(|&s| s != scales[0]));
    assert!(
        added
            .iter()
            .any(|o| o.transform.rotation != added[0].transform.rotation)
    );
    assert!(added.iter().any(|o| o.mirror) && added.iter().any(|o| !o.mirror));
    // They don't pile up.
    for (i, a) in added.iter().enumerate() {
        for b in &added[i + 1..] {
            let apart = a.transform.position.distance(b.transform.position);
            assert!(apart >= 0.7 * 256.0 - 0.01, "{apart}");
        }
    }
    assert_eq!(selection(&h).len(), added.len());
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "26-scattered");

    // All of it is one undo.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(objects(&h).len(), start.len());
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(objects(&h).len(), after.len());
    key(&mut h, Modifiers::COMMAND, Key::Z);

    // Esc partway takes it back and stays in the tool.
    h.hover_at(from);
    h.step();
    press(&h, from, true, Modifiers::NONE);
    h.step();
    for x in [500.0, 700.0, 900.0] {
        h.hover_at(Pos2::new(x, 620.0));
        h.step();
    }
    assert!(objects(&h).len() > start.len());
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(objects(&h).len(), start.len());
    assert_eq!(h.state().tool, crate::app::Tool::Object);
    press(&h, Pos2::new(900.0, 620.0), false, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(objects(&h).len(), start.len());
    assert!(
        h.state()
            .doc
            .as_ref()
            .unwrap()
            .history
            .undo_label()
            .is_none()
    );

    // A click still places just one.
    click(&mut h, Pos2::new(800.0, 640.0), Modifiers::NONE);
    assert_eq!(objects(&h).len(), start.len() + 1);
    let one = objects(&h).last().unwrap().clone();
    assert!((0.59..=1.41).contains(&one.transform.scale.x));
}

fn wait_for_export(h: &mut Harness<App>) {
    while h.state().export_job.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.step();
    }
    assert_eq!(h.state().error, None);
}

#[test]
fn export_dialog_shows_the_size_and_keeps_keys_from_the_map() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::COMMAND, Key::A);
    let selected = selection(&h).len();
    assert!(selected > 0);

    key(&mut h, Modifiers::COMMAND, Key::E);
    assert!(
        h.query_by_label_contains("makes 5120 × 2560 pixels")
            .is_some()
    );
    key(&mut h, Modifiers::NONE, Key::Delete);
    assert_eq!(selection(&h).len(), selected, "Delete reached the map");

    h.get_by_label("256").click();
    h.step();
    h.step();
    assert!(
        h.query_by_label_contains("makes 10240 × 5120 pixels")
            .is_some()
    );
    shot(&mut h, "export_dialog");

    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.query_by_label("Export…").is_none());
    assert_eq!(selection(&h).len(), selected, "Esc reached the map");
}

#[test]
fn export_writes_the_whole_map_to_a_file() {
    let Some(mut h) = harness() else { return };
    let dir = std::env::temp_dir().join(format!("mappie-ui-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("map.webp");

    // Bigger than one tile, so the pieces have to join up.
    h.state_mut().export_to(path.clone());
    wait_for_export(&mut h);
    h.step();
    h.step();
    assert!(h.query_by_label("Exported map.webp").is_some());
    assert_eq!(h.state().export.format, crate::export::Format::Png);
    let lit = image::open(&path).unwrap().to_rgba8();
    assert_eq!(lit.dimensions(), (5120, 2560));
    assert!(lit.pixels().all(|p| p[3] == 255), "should be opaque");
    if let Ok(shots) = std::env::var("MAPPIE_SHOT_DIR") {
        lit.save(Path::new(&shots).join("export.png")).unwrap();
    }
    // The view of the map comes back after drawing at another size.
    shot(&mut h, "after_export");

    let settings = crate::export::Settings {
        pixels_per_cell: 16,
        lighting: false,
        ..Default::default()
    };
    h.state_mut().export = settings;
    let path = dir.join("small");
    h.state_mut().export_to(path);
    wait_for_export(&mut h);
    let plain = image::open(dir.join("small.png")).unwrap().to_rgba8();
    assert_eq!(plain.dimensions(), (640, 320));

    h.state_mut().export = crate::export::Settings {
        lighting: true,
        ..settings
    };
    h.state_mut().export_to(dir.join("small lit.png"));
    wait_for_export(&mut h);
    let small_lit = image::open(dir.join("small lit.png")).unwrap().to_rgba8();
    assert_ne!(plain, small_lit, "lighting option made no difference");

    let open = h.state().doc.as_ref().unwrap();
    assert!(open.doc.lighting.enabled, "exporting changed the map");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What's exported is what the window shows, colour for colour.
#[test]
fn an_exports_colours_are_the_windows() {
    let Some(mut h) = harness() else { return };
    let dir = std::env::temp_dir().join(format!("mappie-ui-colours-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    key(&mut h, Modifiers::NONE, Key::T);
    let app = h.state_mut();
    app.view.show_grid = false;
    app.export = crate::export::Settings {
        pixels_per_cell: 16,
        ..Default::default()
    };
    let grid = app.doc.as_ref().unwrap().doc.grid.clone();
    h.hover_at(Pos2::new(5.0, 890.0));
    h.run_steps(2);
    let rect = h.state().viewport.last_view.unwrap().rect;
    let settings = h.state().export;
    // On whole pixels of the window, as the picture is.
    let size = settings.size(&grid);
    let corner = (rect.center() - egui::vec2(size.x as f32, size.y as f32) * 0.5).floor();
    let off = corner + egui::vec2(size.x as f32, size.y as f32) * 0.5 - rect.center();
    let mut camera = settings.camera(&grid);
    camera.center -= Vec2::new(off.x, off.y) / camera.zoom;
    h.state_mut().viewport.camera = camera;
    h.run_steps(2);
    let window = h.render().expect("render");

    h.state_mut().export_to(dir.join("map.png"));
    wait_for_export(&mut h);
    let picture = image::open(dir.join("map.png")).unwrap().to_rgba8();
    std::fs::remove_dir_all(&dir).unwrap();
    let (mut worst, mut total) = (0, 0u64);
    for (x, y, p) in picture.enumerate_pixels() {
        let w = window.get_pixel(corner.x as u32 + x, corner.y as u32 + y);
        for c in 0..3 {
            let d = p[c].abs_diff(w[c]);
            worst = worst.max(d);
            total += u64::from(d);
        }
    }
    let mean = total as f64 / (picture.width() * picture.height() * 3) as f64;
    assert!(
        worst <= 1,
        "a colour is off by {worst}, {mean:.3} on average"
    );
}

#[test]
fn exports_mappie_vtt_files_for_tabletopper() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    h.get_by_label("Mappie VTT").click();
    h.run_steps(2);
    assert_eq!(h.state().export.format, crate::export::Format::Mvtt);
    assert!(h.query_by_label("Export for Tabletop").is_some());
    assert!(
        h.query_by_label_contains("Tabletopper lights it live")
            .is_some()
    );
    // What only Universal VTT files need is gone.
    assert!(h.query_by_label("Bake lighting into the picture").is_none());
    // Its lines are looked over for gaps too.
    let check = h.state().tabletop_check.as_ref().unwrap();
    assert_eq!((check.sealed, check.gaps.len()), (0, 0));
    assert!(check.options.vision_only && check.options.paths_and_objects);
    shot(&mut h, "mvtt_dialog");
    key(&mut h, Modifiers::NONE, Key::Escape);
    // Pictures in between don't make it forget.
    key(&mut h, Modifiers::COMMAND, Key::E);
    assert!(h.query_by_label("Export Image").is_some());
    key(&mut h, Modifiers::NONE, Key::Escape);
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    assert_eq!(h.state().export.format, crate::export::Format::Mvtt);
    key(&mut h, Modifiers::NONE, Key::Escape);

    let dir = std::env::temp_dir().join(format!("mappie-ui-mvtt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    h.state_mut().export.tabletop.pixels_per_cell = 16;
    let before = h.render().expect("render");
    h.state_mut().export_to(dir.join("map"));
    wait_for_export(&mut h);
    h.step();
    h.step();
    let read = std::fs::File::open(dir.join("map.mvtt")).unwrap();
    let file = mappie_doc::mvtt::File::read(std::io::BufReader::new(read)).unwrap();
    let map = &file.map;
    assert_eq!(map.pixels_per_cell, 16);
    assert_eq!((map.openings.len(), map.lights.len()), (6, 10));
    let ground = image::load_from_memory(&file.parts[&map.art.ground.picture]).unwrap();
    assert_eq!((ground.width(), ground.height()), (640, 320));
    let said = format!(
        "Exported map.mvtt: {} wall lines, 6 doors and windows, 10 lights",
        map.lines.len()
    );
    assert!(h.query_by_label(&said).is_some(), "{said}");
    // Making it loads the level again; the map looks as it did.
    let after = h.render().expect("render");
    let rect = h.state().viewport.last_view.unwrap().rect;
    let map = |shot: &image::RgbaImage| {
        let (x, y) = (rect.left() as u32, rect.top() as u32);
        let (w, h) = (rect.width() as u32, rect.height() as u32);
        image::imageops::crop_imm(shot, x, y, w, h).to_image()
    };
    assert!(map(&after) == map(&before), "the map changed");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn exports_black_and_white_prints_at_the_maps_real_size() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::COMMAND, Key::P);
    assert!(h.query_by_label("Export for Print").is_some());
    assert_eq!(h.state().export.format, crate::export::Format::Pdf);
    // An inch a cell, on Letter sheets.
    assert!(h.query_by_label("40 × 20 cells makes 40 × 20 in").is_some());
    assert!(
        h.query_by_label("on 12 Letter sheets, 6 across and 2 down.")
            .is_some()
    );
    // It has a size on paper rather than in pixels.
    assert!(h.query_by_label("Pixels per cell").is_none());
    // And saves ink unless told not to.
    assert!(h.query_by_label("Ink saver").is_some());
    assert!(h.state().export.print.ink_saver);
    h.get_by_label("A4").click();
    h.run_steps(2);
    assert!(
        h.query_by_label("40 × 20 cells makes 1016 × 508 mm")
            .is_some()
    );
    shot(&mut h, "print_dialog");
    h.get_by_label("One page, the map's size").click();
    h.run_steps(2);
    assert!(!h.state().export.print.split);
    assert!(h.query_by_label_contains("Letter sheets").is_none());
    key(&mut h, Modifiers::NONE, Key::Escape);
    // Pictures go back to their own format.
    key(&mut h, Modifiers::COMMAND, Key::E);
    assert!(h.query_by_label("Export Image").is_some());
    assert_eq!(h.state().export.format, crate::export::Format::Png);
    key(&mut h, Modifiers::NONE, Key::Escape);
    key(&mut h, Modifiers::COMMAND, Key::P);
    key(&mut h, Modifiers::NONE, Key::Escape);

    let dir = std::env::temp_dir().join(format!("mappie-ui-print-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Small, to be quick.
    h.state_mut().export.print.cell_mm = 5.0;
    h.state_mut().export.print.dpi = 150;
    let before = h.render().expect("render");
    h.state_mut().export_to(dir.join("map"));
    wait_for_export(&mut h);
    h.step();
    h.step();
    let pdf = std::fs::read(dir.join("map.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(
        h.query_by_label("Exported map.pdf: one page, 7.87 × 3.94 in (200 × 100 mm)")
            .is_some()
    );
    // Drawing it loads the level again; the map looks as it did.
    let after = h.render().expect("render");
    let rect = h.state().viewport.last_view.unwrap().rect;
    let map = |shot: &image::RgbaImage| {
        let (x, y) = (rect.left() as u32, rect.top() as u32);
        let (w, h) = (rect.width() as u32, rect.height() as u32);
        image::imageops::crop_imm(shot, x, y, w, h).to_image()
    };
    assert!(map(&after) == map(&before), "the map changed");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn exports_for_tabletops_with_walls_doors_and_lights() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    assert!(h.query_by_label("Export for Tabletop").is_some());
    assert!(
        h.query_by_label_contains("makes 5600 × 2800 pixels")
            .is_some(),
        "tabletop files start at 140 pixels per cell"
    );
    assert!(h.query_by_label("Bake lighting into the picture").is_some());
    // Some walls block only vision, which shows on the map while exporting.
    {
        let app = h.state_mut();
        let level = app.level;
        let doc = &mut app.doc.as_mut().unwrap().doc;
        doc.levels[level].walls[0].blocks = Blocks::Vision;
    }
    h.run_steps(2);
    // Dungeondraft's walls meet where they should.
    let check = h.state().tabletop_check.as_ref().unwrap();
    assert_eq!((check.sealed, check.gaps.len()), (0, 0));
    // Two walls side by side, a cell apart, in a corner: each pair of ends
    // is a gap, ringed on the map.
    {
        let app = h.state_mut();
        let level = app.level;
        let doc = &mut app.doc.as_mut().unwrap().doc;
        let cell = doc.grid.cell_size;
        let walls = &mut doc.levels[level].walls;
        for (id, x) in [(90001, 1.0), (90002, 2.0)] {
            let mut w = walls[1].clone();
            w.id = id;
            w.closed = false;
            w.points = vec![Vec2::new(x, 1.0) * cell, Vec2::new(x, 3.0) * cell];
            walls.push(w);
        }
        // The map can't change under the dialog; this one is made again.
        app.tabletop_check = None;
    }
    h.run_steps(2);
    assert_eq!(h.state().tabletop_check.as_ref().unwrap().gaps.len(), 2);
    assert!(
        h.query_by_label_contains("2 gaps where a line stops short of another")
            .is_some()
    );
    shot(&mut h, "tabletop_dialog");
    key(&mut h, Modifiers::NONE, Key::Escape);
    // Ctrl+E is for pictures again.
    key(&mut h, Modifiers::COMMAND, Key::E);
    assert!(h.query_by_label("Export Image").is_some());
    key(&mut h, Modifiers::NONE, Key::Escape);

    let dir = std::env::temp_dir().join(format!("mappie-ui-vtt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    h.state_mut().export.tabletop.pixels_per_cell = 16;
    h.state_mut().export_to(dir.join("map.uvtt"));
    wait_for_export(&mut h);
    h.step();
    h.step();
    let file = std::fs::read_to_string(dir.join("map.uvtt")).unwrap();
    let file = mappie_doc::vtt::Uvtt::read(&file).unwrap();
    assert_eq!(file.resolution.pixels_per_grid, 16);
    // Four windows, a door and a portcullis; the open door frame is only a
    // gap in its wall.
    let doors = file.portals.iter().filter(|p| p.closed).count();
    assert_eq!((doors, file.portals.len()), (2, 6));
    assert_eq!(file.lights.len(), 10);
    assert!(!file.environment.baked_lighting);
    let picture =
        image::load_from_memory_with_format(&file.picture().unwrap(), image::ImageFormat::Png)
            .unwrap();
    assert_eq!((picture.width(), picture.height()), (640, 320));
    let said = format!(
        "Exported map.uvtt: {} wall lines, 2 doors, 4 windows, 10 lights",
        file.line_of_sight.len()
    );
    assert!(h.query_by_label(&said).is_some(), "{said}");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn map_rect(h: &Harness<App>) -> egui::Rect {
    h.state().viewport.last_view.unwrap().rect
}

#[test]
fn panels_follow_the_tool() {
    let Some(mut h) = harness() else { return };
    use crate::app::Tool;

    // Selecting needs no assets, so the map gets the room.
    let wide = map_rect(&h).width();
    assert!(h.query_by_label("Clicks can select").is_some());

    // The rail picks tools, and placing tools get the asset column.
    h.get_by_label("Object").click();
    h.run_steps(2);
    assert_eq!(h.state().tool, Tool::Object);
    assert!(map_rect(&h).width() < wide - 200.0);
    wait_until(&mut h, |app| app.catalog.is_some());
    h.run_steps(2);
    assert!(h.query_by_label("Placing").is_some());
    shot(&mut h, "panels-object");

    // Map-wide settings live on their own page, not under every tool.
    assert!(h.query_by_label("Lighting on").is_none());
    h.get_by_label("Global").click();
    h.run_steps(2);
    assert!(h.query_by_label("Lighting on").is_some());
    assert!(h.query_by_label("Placing").is_none());
    shot(&mut h, "panels-map");

    // Picking a tool comes back to its settings.
    key(&mut h, Modifiers::NONE, Key::V);
    assert!(h.query_by_label("Lighting on").is_none());
    assert_eq!(map_rect(&h).width(), wide);
}

/// The mouse wheel turned over `p`, up (`notches` > 0) or down, with
/// `modifiers` held and then let go.
fn wheel(h: &mut Harness<App>, p: Pos2, modifiers: Modifiers, notches: f32) {
    wheel_holding(h, p, modifiers, notches);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

/// The mouse wheel turned over `p` with `modifiers` held, and still held.
fn wheel_holding(h: &mut Harness<App>, p: Pos2, modifiers: Modifiers, notches: f32) {
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(p);
    h.step();
    h.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, notches),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers,
    });
    h.step();
}

#[test]
fn the_wheel_scales_and_turns_the_object_to_place() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    let app = h.state_mut();
    let barrel = app
        .catalog
        .as_ref()
        .unwrap()
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().contains("barrel"))
        .map(|a| a.path.clone())
        .unwrap();
    app.objects.chosen = Some(barrel);
    let at = h.state().viewport.last_view.unwrap().rect.center();
    let zoom = |h: &Harness<App>| h.state().viewport.camera.zoom;
    let before = zoom(&h);

    for _ in 0..3 {
        wheel(&mut h, at, Modifiers::COMMAND, 1.0);
    }
    assert_eq!(h.state().objects.scale, 1.3);
    wheel(&mut h, at, Modifiers::COMMAND, -1.0);
    assert_eq!(h.state().objects.scale, 1.2);

    wheel(&mut h, at, Modifiers::ALT, 1.0);
    wheel(&mut h, at, Modifiers::ALT, 1.0);
    assert!((h.state().objects.rotation.to_degrees() - 10.0).abs() < 1e-3);
    wheel(&mut h, at, Modifiers::ALT, -3.0);
    assert!((h.state().objects.rotation.to_degrees() - 355.0).abs() < 1e-3);
    assert_eq!(zoom(&h), before, "the map didn't zoom");
    assert_eq!(h.state().objects.scale, 1.2, "Alt doesn't scale");
    shot(&mut h, "object-wheel");

    // Without them the wheel still zooms.
    wheel(&mut h, at, Modifiers::NONE, 1.0);
    h.run_steps(5);
    assert!(zoom(&h) > before);
    assert_eq!(h.state().objects.scale, 1.2);
}

/// Holding Ctrl to scale with the wheel also flipped Snap, which threw the
/// preview onto the grid: half a screen from the cursor, zoomed in close.
#[test]
fn scaling_with_ctrl_keeps_the_object_under_the_cursor() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    let app = h.state_mut();
    let barrel = app
        .catalog
        .as_ref()
        .unwrap()
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().contains("barrel"))
        .map(|a| a.path.clone())
        .unwrap();
    app.objects.chosen = Some(barrel);
    assert!(!app.objects.snap);

    // Zoomed in close, pointing a quarter of a cell off the half-cell grid
    // each way.
    let step = app.doc.as_ref().unwrap().doc.grid.cell_size * 0.5;
    let camera = &mut app.viewport.camera;
    camera.zoom = 8.0;
    camera.center = (camera.center / step).round() * step + Vec2::splat(step * 0.5);
    h.run_steps(2);
    let view = h.state().viewport.last_view.unwrap();
    let at = view.rect.center();
    let (under, on_grid) = (view.to_world(at), |p: Vec2| (p / step).round() * step);
    assert!(view.to_screen(on_grid(under)).distance(at) > 200.0);

    // A click with the keys as they are lands where the preview is.
    let place = |h: &mut Harness<App>, p: Pos2| {
        press(h, p, true, Modifiers::COMMAND);
        h.step();
        press(h, p, false, Modifiers::COMMAND);
        h.step();
        let placed = current_level(h).objects.last().unwrap().transform;
        h.state_mut().doc.as_mut().unwrap().selection.clear();
        placed
    };
    let near = |a: Vec2, b: Vec2| a.distance(b) < 0.5;

    // Ctrl alone doesn't move it, nor does turning the wheel, nor the hand
    // drifting while it turns.
    h.hover_at(at);
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::COMMAND));
    h.run_steps(2);
    assert!(near(place(&mut h, at).position, under));
    wheel_holding(&mut h, at, Modifiers::COMMAND, 1.0);
    let placed = place(&mut h, at);
    assert!(near(placed.position, under));
    assert_eq!(placed.scale, Vec2::splat(1.1));
    let drifted = at + egui::vec2(30.0, 0.0);
    h.hover_at(drifted);
    h.step();
    shot(&mut h, "object-wheel-close");
    assert!(near(
        place(&mut h, drifted).position,
        view.to_world(drifted)
    ));

    // Let go and held again, moving with it still snaps.
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(2);
    h.event(Event::ModifiersChanged(Modifiers::COMMAND));
    h.step();
    h.hover_at(at);
    h.step();
    assert!(near(place(&mut h, at).position, on_grid(under)));

    // Snapped already, it stays on the grid while it's scaled.
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(2);
    h.state_mut().objects.snap = true;
    wheel_holding(&mut h, at, Modifiers::COMMAND, 1.0);
    assert!(near(place(&mut h, at).position, on_grid(under)));
}

#[test]
fn the_wheel_sets_the_range_of_the_light_to_place() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::NONE, Key::L);
    wait_until(&mut h, |app| app.light_catalog.is_some());
    let shape = h.state().lights.chosen.clone().unwrap();
    let view = h.state().viewport.last_view.unwrap();
    // Off the middle, so that the map would move if it zoomed.
    let at = view.rect.center() + egui::vec2(37.0, 23.0);
    let zoom = |h: &Harness<App>| h.state().viewport.camera.zoom;
    let before = zoom(&h);
    h.hover_at(at);
    wait_until(&mut h, |app| app.thumbs.preview(&shape).is_some());

    assert_eq!(h.state().lights.range, 5.0);
    for _ in 0..3 {
        wheel(&mut h, at, Modifiers::COMMAND, 1.0);
    }
    assert_eq!(h.state().lights.range, 8.0);
    wheel_holding(&mut h, at, Modifiers::COMMAND, -1.0);
    assert_eq!(h.state().lights.range, 7.0);
    shot(&mut h, "light-wheel");

    // Clicked with Ctrl still held, it goes under the cursor with that
    // range, not onto the grid.
    press(&h, at, true, Modifiers::COMMAND);
    h.step();
    press(&h, at, false, Modifiers::COMMAND);
    h.step();
    let placed = current_level(&h).lights.last().unwrap().clone();
    assert_eq!(placed.range, 7.0);
    assert!(placed.position.distance(view.to_world(at)) < 0.5);

    // A range too big for the window still says what it is.
    wheel_holding(&mut h, at, Modifiers::COMMAND, 30.0);
    assert_eq!(h.state().lights.range, 37.0);
    shot(&mut h, "light-wheel-far");
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(5);
    assert_eq!(zoom(&h), before, "the map didn't zoom");

    // Without Ctrl the wheel still zooms.
    wheel(&mut h, at, Modifiers::NONE, 1.0);
    h.run_steps(5);
    assert!(zoom(&h) > before);
    assert_eq!(h.state().lights.range, 37.0);
}

#[test]
fn q_and_the_button_reroll_the_object_to_place() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    let app = h.state_mut();
    let barrel = app
        .catalog
        .as_ref()
        .unwrap()
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().contains("barrel"))
        .map(|a| a.path.clone())
        .unwrap();
    app.objects.chosen = Some(barrel);
    app.objects.variation = Variation {
        turn: Turn::Any,
        size: 40.0,
        flip: true,
    };
    let at = h.state().viewport.last_view.unwrap().rect.center();
    h.hover_at(at);
    h.run_steps(2);
    let roll = |h: &Harness<App>| h.state().objects.roll;

    let first = roll(&h);
    key(&mut h, Modifiers::NONE, Key::Q);
    let second = roll(&h);
    assert_ne!(first, second, "Q rolls again");
    assert!(h.query_by_label("Re-roll").is_none(), "folded away");
    fold(&mut h, crate::objects::VARIATION);
    h.get_by_label("Re-roll").click();
    h.run_steps(2);
    assert_ne!(roll(&h), second, "so does the button");
    shot(&mut h, "object-reroll");

    // What's shown is what lands.
    let shown = roll(&h);
    let placed_before = current_level(&h).objects.len();
    click(&mut h, at, Modifiers::NONE);
    let objects = current_level(&h).objects;
    assert_eq!(objects.len(), placed_before + 1);
    let placed = objects.last().unwrap();
    let look = Variation {
        turn: Turn::Any,
        size: 40.0,
        flip: true,
    }
    .apply(
        crate::scatter::Look {
            rotation: 0.0,
            scale: 1.0,
            mirror: false,
        },
        shown,
    );
    assert!((placed.transform.rotation - look.rotation).abs() < 1e-5);
    assert!((placed.transform.scale.x - look.scale).abs() < 1e-5);
    assert_eq!(placed.mirror, look.mirror);
}

#[test]
fn alt_only_turns_the_object_to_place() {
    let Some(mut h) = harness() else { return };
    let (_, spot) = clickable_object(&h);
    let objects = |h: &Harness<App>| current_level(h).objects;
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    let app = h.state_mut();
    let barrel = app
        .catalog
        .as_ref()
        .unwrap()
        .assets
        .iter()
        .find(|a| a.name.to_lowercase().contains("barrel"))
        .map(|a| a.path.clone())
        .unwrap();
    app.objects.chosen = Some(barrel.clone());
    let start = objects(&h).len();

    // Turned with Alt still down, a click places it, turned, over an object
    // already there.
    wheel_holding(&mut h, spot, Modifiers::ALT, 1.0);
    click(&mut h, spot, Modifiers::ALT);
    let after = objects(&h);
    assert_eq!(after.len(), start + 1);
    let placed = after.last().unwrap();
    assert_eq!(placed.texture, barrel);
    assert!((placed.transform.rotation.to_degrees() - 5.0).abs() < 1e-3);

    // A plain Alt+click places too, and keeps what was chosen.
    click(&mut h, spot, Modifiers::ALT);
    assert_eq!(objects(&h).len(), start + 2);
    assert_eq!(h.state().objects.chosen.as_ref(), Some(&barrel));
}

#[test]
fn a_fitted_map_stays_whole_as_panels_open() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::NONE, Key::O);
    let view = h.state().viewport.last_view.unwrap();
    let size = h.state().doc.as_ref().unwrap().doc.grid.world_size();
    for corner in [Vec2::ZERO, size] {
        assert!(view.rect.expand(1.0).contains(view.to_screen(corner)));
    }
}

#[test]
fn a_framed_map_stays_still_as_panels_open() {
    let Some(mut h) = harness() else { return };
    h.get_by_label("Zoom in").click();
    h.run_steps(2);
    let spot = Vec2::new(5000.0, 2500.0);
    let (before, zoom) = {
        let v = &h.state().viewport;
        (v.last_view.unwrap().to_screen(spot), v.camera.zoom)
    };
    key(&mut h, Modifiers::NONE, Key::O);
    let v = &h.state().viewport;
    assert_eq!(v.camera.zoom, zoom);
    assert!(v.last_view.unwrap().to_screen(spot).distance(before) < 0.5);
}

#[test]
fn selection_stays_editable_in_other_tools() {
    let Some(mut h) = harness() else { return };
    let (object, at) = clickable_object(&h);
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [object]);
    key(&mut h, Modifiers::NONE, Key::O);
    assert_eq!(h.state().tool, crate::app::Tool::Object);
    assert!(h.query_by_label("Selected object").is_some());

    // The top bar's undo works like the shortcut.
    let count = |h: &Harness<App>| {
        let app = h.state();
        app.doc.as_ref().unwrap().doc.levels[app.level]
            .objects
            .len()
    };
    key(&mut h, Modifiers::NONE, Key::V);
    key(&mut h, Modifiers::NONE, Key::Delete);
    let gone = count(&h);
    h.get_by_label("Undo").click();
    h.run_steps(2);
    assert_eq!(count(&h), gone + 1);
}

#[test]
fn shortcuts_window_keeps_keys_from_the_map() {
    let Some(mut h) = harness() else { return };
    key(&mut h, Modifiers::COMMAND, Key::A);
    let selected = selection(&h).len();
    assert!(selected > 0);

    key(&mut h, Modifiers::NONE, Key::F1);
    assert!(h.query_by_label("Keyboard Shortcuts").is_some());
    shot(&mut h, "shortcuts");
    key(&mut h, Modifiers::NONE, Key::Delete);
    key(&mut h, Modifiers::NONE, Key::O);
    assert_eq!(selection(&h).len(), selected, "Delete reached the map");
    assert_eq!(h.state().tool, crate::app::Tool::Select);

    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.query_by_label("Keyboard Shortcuts").is_none());
    assert_eq!(selection(&h).len(), selected, "Esc reached the map");
}

#[test]
fn with_no_map_it_offers_to_open_one() {
    let dd = root().join("dd/Dungeondraft.pck");
    if !dd.exists() {
        return;
    }
    let mut h = build(crate::Args {
        map: None,
        dd: Some(dd),
        packs: vec![root().join("samples")],
        settings: None,
    });
    assert!(h.query_by_label("Open Map…").is_some());
    assert!(h.query_by_label("New Map…").is_some());
    assert!(h.query_by_label("Select").is_none());
    shot(&mut h, "welcome");
}

#[test]
fn the_about_window_says_which_version_it_is() {
    let Some(mut h) = bare_app() else { return };
    button(&mut h, "Help");
    button(&mut h, "About Mappie");
    h.run_steps(2);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    assert!(h.query_by_label(&version).is_some());
    shot(&mut h, "about");
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.query_by_label(&version).is_none());
}

/// In a small window with a long list of recent maps the pictures get
/// smaller, then give way, so that everything can still be reached.
#[test]
fn the_welcome_screen_fits_a_small_window() {
    let Some(mut h) = bare_app() else { return };
    let recent = |n: usize| (0..n).map(|i| PathBuf::from(format!("/maps/Map {i}.mappie")));
    for (size, maps) in [
        ((1400.0, 900.0), 10),
        ((900.0, 620.0), 4),
        ((800.0, 600.0), 10),
    ] {
        h.set_size(egui::vec2(size.0, size.1));
        h.state_mut().settings.recent = recent(maps).collect();
        h.run_steps(3);
        let packs = h.get_by_label("Manage Packs…").rect();
        assert!(packs.bottom() < size.1, "{size:?} with {maps}: {packs:?}");
        shot(&mut h, &format!("welcome-{}x{}", size.0, size.1));
    }
}

/// The app with Dungeondraft's own assets and no packs or map.
fn bare_app() -> Option<Harness<'static, App>> {
    let dd = root().join("dd/Dungeondraft.pck");
    if !dd.exists() {
        eprintln!("sample data missing; skipping");
        return None;
    }
    Some(build(crate::Args {
        map: None,
        dd: Some(dd),
        packs: vec![],
        settings: None,
    }))
}

/// Runs frames until the packs have finished being read again.
fn wait_for_packs(h: &mut Harness<App>) {
    wait_until(h, |app| app.packs_job.is_none());
    h.run_steps(2);
}

fn button(h: &mut Harness<App>, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run_steps(3);
}

/// Opens the group of settings called `name`, or closes it.
fn fold(h: &mut Harness<App>, name: &str) {
    h.get_by_role_and_label(Role::DisclosureTriangle, name)
        .click();
    h.run_steps(3);
}

fn scratch_file(name: &str) -> PathBuf {
    let dir = root().join("target/ui-tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn a_new_map_starts_untitled_and_clean() {
    let Some(mut h) = bare_app() else { return };
    button(&mut h, "New Map…");
    assert!(h.query_by_label("Width").is_some());
    wait_until(&mut h, |app| {
        crate::terrain::STARTING_TEXTURES
            .iter()
            .all(|p| app.thumbs.picture(p, Form::Swatch).is_some())
    });
    h.run_steps(2);
    shot(&mut h, "new-map");
    button(&mut h, "Sand");
    button(&mut h, "Create");

    let app = h.state();
    let open = app.doc.as_ref().unwrap();
    assert_eq!(open.name(), "Untitled");
    assert_eq!((open.doc.grid.width, open.doc.grid.height), (20, 20));
    let terrain = open.doc.levels[0].terrain.as_ref().unwrap();
    assert_eq!(
        terrain.slots[0].as_deref(),
        Some("res://textures/terrain/terrain_sand.png")
    );
    assert!(open.report.failed.is_empty(), "{:?}", open.report.failed);
    assert_eq!(app.title_for_tests(), "Untitled — Mappie");
    // It starts in daylight.
    let level = &open.doc.levels[0];
    let mut day = mappie_doc::Level::default();
    mappie_doc::sun::TimeOfDay::Day.apply(&mut day);
    assert!(level.sun.enabled);
    assert_eq!(
        (level.sun, level.sky, level.ambient_light),
        (day.sun, day.sky, day.ambient_light)
    );
    assert!(!app.is_dirty());
    assert!(h.query_by_label("Unsaved changes").is_none());
    shot(&mut h, "new-map-created");
}

#[test]
fn a_new_map_can_start_at_night() {
    let Some(mut h) = bare_app() else { return };
    h.state_mut().open_new_map();
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Time of day")
        .click();
    h.run_steps(2);
    h.get_by_label("Moonlight").click();
    h.run_steps(2);
    shot(&mut h, "new-map-moonlight");
    button(&mut h, "Create");
    h.run_steps(3);
    let level = &h.state().doc.as_ref().unwrap().doc.levels[0];
    assert!(level.sun.enabled, "the moon is up");
    assert!(level.sun.intensity < 0.5);
    let dark = |c: mappie_doc::Color| c.r < 60 && c.g < 60 && c.b < 80;
    assert!(dark(level.ambient_light), "{:?}", level.ambient_light);

    h.state_mut().new_map.time = mappie_doc::sun::TimeOfDay::NoMoon;
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    h.run_steps(3);
    let level = &h.state().doc.as_ref().unwrap().doc.levels[0];
    assert!(!level.sun.enabled);
    assert!(dark(level.ambient_light));
}

#[test]
fn a_map_can_start_with_no_ground() {
    let Some(mut h) = bare_app() else { return };
    h.state_mut().new_map.ground = crate::new_map::Ground::None;
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    let open = h.state().doc.as_ref().unwrap();
    assert!(open.doc.levels[0].terrain.is_none());
    h.run_steps(3);
}

#[test]
fn the_biggest_new_map_works() {
    let Some(mut h) = bare_app() else { return };
    h.state_mut().new_map.width = 1000;
    h.state_mut().new_map.height = 1000;
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    h.run_steps(3);
    assert!(h.state().doc.as_ref().unwrap().report.failed.is_empty());
}

#[test]
fn a_new_map_asks_before_replacing_unsaved_work() {
    let Some(mut h) = harness() else { return };
    h.state_mut().doc.as_mut().unwrap().settings_changed = true;
    key(&mut h, Modifiers::COMMAND, Key::N);
    button(&mut h, "Create");
    assert!(h.query_by_label("Unsaved changes").is_some());
    // Still the old map until that's answered.
    assert_ne!(h.state().doc.as_ref().unwrap().name(), "Untitled");
    button(&mut h, "Don't save");
    assert_eq!(h.state().doc.as_ref().unwrap().name(), "Untitled");
}

#[test]
fn saving_a_new_map_names_it_and_remembers_it() {
    let Some(mut h) = bare_app() else { return };
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    let path = scratch_file("saved-new.mappie");
    assert!(h.state_mut().save_to(path.clone()));
    h.run_steps(2);

    let app = h.state();
    assert_eq!(app.doc.as_ref().unwrap().name(), "saved-new.mappie");
    assert_eq!(app.settings.recent[0], path.canonicalize().unwrap());
    let back = mappie_doc::Document::open(&path).unwrap();
    assert_eq!(back.grid.width, 20);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn recent_maps_open_from_the_welcome_screen() {
    let Some(mut h) = bare_app() else { return };
    let map = root()
        .join("samples/Dune Reavers Hideout.dungeondraft_map")
        .canonicalize();
    let Ok(map) = map else { return };
    let gone = Path::new("/nonexistent/lost map.mappie").to_owned();
    h.state_mut().settings.recent = vec![gone.clone(), map.clone()];
    h.run_steps(3);
    shot(&mut h, "welcome-recent");

    h.get_by_label_contains("lost map.mappie").click();
    h.run_steps(3);
    assert!(h.state().doc.is_none());
    assert!(h.state().error.is_some());
    assert_eq!(h.state().settings.recent.len(), 1);
    assert_eq!(h.state().settings.recent[0], map);

    h.get_by_label_contains("Dune Reavers Hideout").click();
    h.run_steps(3);
    assert!(h.state().doc.is_some());
    assert_eq!(h.state().settings.recent[0], map);
}

/// Ids of every pack that can be turned on.
fn all_packs(h: &Harness<App>) -> Vec<String> {
    let app = h.state();
    app.packs_available.iter().map(|p| p.id.clone()).collect()
}

#[test]
fn a_new_maps_size_can_be_typed() {
    let Some(mut h) = bare_app() else { return };
    button(&mut h, "New Map…");
    assert!(h.query_by_label("Small").is_none());
    h.get_all_by_role(Role::SpinButton).next().unwrap().click();
    h.run_steps(3);
    h.event(egui::Event::Text("137".to_owned()));
    h.run_steps(2);
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(h.state().new_map.width, 137);
    assert_eq!(h.state().new_map.height, 20);
}

#[test]
fn the_map_grows_and_shrinks_on_any_side() {
    let Some(mut h) = bare_app() else { return };
    h.state_mut().create(crate::new_map::NewMap::default());
    h.run_steps(3);
    let object = |x: f32| mappie_doc::Object {
        in_water: false,
        wiggle: 0.0,
        glow: Default::default(),
        id: x as u64 + 1000,
        transform: mappie_doc::Transform {
            position: Vec2::new(x, 256.0),
            ..Default::default()
        },
        mirror: false,
        texture: "res://missing.png".into(),
        layer: 100,
        shadow: false,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
    };
    h.state_mut().doc.as_mut().unwrap().doc.levels[0]
        .objects
        .extend([object(256.0), object(4096.0)]);

    button(&mut h, "Edit");
    h.get_by_label_contains("Resize Map").click();
    h.run_steps(3);
    assert!(h.state().resize.is_some());
    shot(&mut h, "resize-empty");

    button(&mut h, "Top one more");
    button(&mut h, "Top one more");
    button(&mut h, "Bottom one less");
    // In the order they're laid out: top, left, right, bottom.
    h.get_all_by_role(Role::SpinButton).nth(2).unwrap().click();
    h.run_steps(3);
    h.event(egui::Event::Text("-6".to_owned()));
    h.run_steps(2);
    key(&mut h, Modifiers::NONE, Key::Enter);
    h.run_steps(3);
    assert_eq!(
        h.state().resize,
        Some(Margins {
            top: 2,
            bottom: -1,
            left: 0,
            right: -6
        })
    );
    h.get_by_label_contains("1 object");
    shot(&mut h, "resize-set");
    button(&mut h, "Resize");
    h.run_steps(3);

    let app = h.state();
    let doc = &app.doc.as_ref().unwrap().doc;
    assert!(app.resize.is_none());
    assert_eq!((doc.grid.width, doc.grid.height), (14, 21));
    assert_eq!(doc.levels[0].objects.len(), 1);
    assert_eq!(doc.levels[0].objects[0].transform.position.y, 256.0 * 3.0);
    let terrain = doc.levels[0].terrain.as_ref().unwrap();
    assert_eq!(terrain.weights.len(), 14 * 21 * 16);
    assert!(app.is_dirty());
    shot(&mut h, "resize-done");

    key(&mut h, Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    let doc = &h.state().doc.as_ref().unwrap().doc;
    assert_eq!((doc.grid.width, doc.grid.height), (20, 20));
    assert_eq!(doc.levels[0].objects.len(), 2);
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    h.run_steps(3);
    let doc = &h.state().doc.as_ref().unwrap().doc;
    assert_eq!((doc.grid.width, doc.grid.height), (14, 21));
    assert_eq!(doc.levels[0].objects.len(), 1);
}

#[test]
fn a_side_cannot_take_the_map_below_one_cell() {
    let Some(mut h) = bare_app() else { return };
    let new = crate::new_map::NewMap {
        width: 2,
        ..Default::default()
    };
    h.state_mut().create(new);
    h.state_mut().side_tab = crate::panels::SideTab::Global;
    h.run_steps(3);
    shot(&mut h, "resize-map-tab");
    button(&mut h, "Resize…");
    button(&mut h, "Left one less");
    assert_eq!(h.state().resize.unwrap().left, -1);
    button(&mut h, "Left one less");
    assert_eq!(h.state().resize.unwrap().left, -1, "stops at one cell wide");
    button(&mut h, "Cancel");
    let doc = &h.state().doc.as_ref().unwrap().doc;
    assert_eq!(doc.grid.width, 2);
    assert!(!h.state().is_dirty());
}

#[test]
fn a_real_map_resizes_and_comes_back() {
    let Some(mut h) = harness() else { return };
    h.run_steps(3);
    let before = h.state().doc.as_ref().unwrap().doc.to_json().unwrap();
    let grid = h.state().doc.as_ref().unwrap().doc.grid.clone();
    let margins = Margins {
        top: 3,
        bottom: -2,
        left: -4,
        right: 5,
    };
    h.state_mut().resize_map(margins);
    h.run_steps(3);
    let open = h.state().doc.as_ref().unwrap();
    assert_eq!(open.doc.grid.width, grid.width + 1);
    assert_eq!(open.doc.grid.height, grid.height + 1);
    shot(&mut h, "resize-outpost");

    key(&mut h, Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert_eq!(
        h.state().doc.as_ref().unwrap().doc.to_json().unwrap(),
        before
    );
}

#[test]
fn packs_stay_off_until_they_are_ticked() {
    let Some(mut h) = bare_app() else { return };
    let map = root().join("samples/Dune Reavers Outpost - 328.dungeondraft_map");
    if !map.exists() {
        return;
    }
    h.run_steps(2);
    h.state_mut().open(&map);
    h.run_steps(3);
    let missing = h.state().doc.as_ref().unwrap().report.failed.len();
    assert!(missing > 0, "without packs this map should lack textures");

    let samples = root().join("samples");
    h.state_mut().set_tool(crate::app::Tool::Object);
    h.state_mut().open_packs();
    h.run_steps(3);
    shot(&mut h, "packs-window-empty");
    h.state_mut().add_pack_sources(vec![samples.clone()]);
    h.state_mut().add_pack_sources(vec![samples.clone()]);
    wait_for_packs(&mut h);
    shot(&mut h, "packs-window");

    // Finding packs doesn't load them.
    let app = h.state();
    assert_eq!(app.settings.packs.len(), 1, "adding it twice keeps one");
    assert_eq!(app.assets.packs().len(), 1);
    assert!(app.packs_available.len() > 1);
    assert!(app.packs_found[&app.settings.packs[0]] > 0);
    assert_eq!(app.doc.as_ref().unwrap().report.failed.len(), missing);

    // Ticking one loads just that one, and the window stays usable.
    let name = app.packs_available[0].name.clone();
    h.get_by_role_and_label(Role::CheckBox, &name).click();
    h.run_steps(2);
    assert_eq!(h.state().settings.turned_on.len(), 1);
    assert!(h.state().packs_job.is_some());
    wait_for_packs(&mut h);
    assert_eq!(h.state().assets.packs().len(), 2);
    assert_eq!(h.state().assets.packs()[1].name(), name);
    shot(&mut h, "packs-window-ticked");

    // A change made while packs are loading isn't lost.
    let ids = all_packs(&h);
    h.state_mut().turn_packs(&ids[..2], true);
    h.state_mut().turn_packs(&ids, true);
    wait_for_packs(&mut h);
    let app = h.state();
    // Dungeondraft's own assets are among them.
    assert_eq!(app.assets.packs().len(), ids.len());
    assert!(app.doc.as_ref().unwrap().report.failed.is_empty());
    assert!(app.catalog.as_ref().unwrap().assets.len() > 1000);

    // What's chosen from a pack goes when the pack does.
    let asset = app
        .catalog
        .as_ref()
        .unwrap()
        .assets
        .iter()
        .find(|a| a.path.starts_with("res://packs/"))
        .unwrap()
        .path
        .clone();
    h.state_mut().objects.chosen = Some(asset);
    h.state_mut().turn_packs(&ids, false);
    wait_for_packs(&mut h);
    let app = h.state();
    assert_eq!(app.assets.packs().len(), 1);
    assert_eq!(app.doc.as_ref().unwrap().report.failed.len(), missing);
    assert!(app.objects.chosen.is_none());
    assert_eq!(app.packs_available.len(), ids.len());

    // Removing the folder takes its packs out of the list.
    let source = h.state().settings.packs[0].clone();
    h.state_mut().remove_pack_source(&source);
    wait_for_packs(&mut h);
    assert!(h.state().settings.packs.is_empty());
    // Only Dungeondraft's own assets, from the command line, are left.
    assert_eq!(all_packs(&h), ["Dungeondraft"]);
}

#[test]
fn the_pack_list_can_be_searched_and_turned_on_together() {
    let Some(mut h) = bare_app() else { return };
    let samples = root().join("samples");
    if !samples.exists() {
        return;
    }
    h.state_mut().add_pack_sources(vec![samples]);
    wait_for_packs(&mut h);
    h.state_mut().open_packs();
    h.state_mut().packs_search = h.state().packs_available[0].name.to_uppercase();
    h.run_steps(3);
    assert_eq!(h.get_all_by_role(Role::CheckBox).count(), 1);
    button(&mut h, "Turn All On");
    assert_eq!(h.state().settings.turned_on.len(), 1);
    wait_for_packs(&mut h);

    h.state_mut().packs_search = "nothing is called this".to_owned();
    h.run_steps(3);
    assert!(h.query_by_label("No packs match that search.").is_some());
    h.state_mut().packs_search.clear();
    h.run_steps(3);
    button(&mut h, "Turn All Off");
    assert!(h.state().settings.turned_on.is_empty());
    wait_for_packs(&mut h);
    button(&mut h, "Done");
    assert!(!h.state().packs_open);
}

#[test]
fn a_map_asks_for_the_packs_it_needs() {
    let Some(mut h) = bare_app() else { return };
    let samples = root().join("samples");
    let map = samples.join("Dune Reavers Outpost - 328.dungeondraft_map");
    if !map.exists() {
        return;
    }
    h.state_mut().add_pack_sources(vec![samples]);
    wait_for_packs(&mut h);

    h.state_mut().open(&map);
    h.run_steps(3);
    assert!(h.query_by_label("Turn on this map's packs?").is_some());
    let asked = h.state().map_packs.len();
    assert!(asked > 0);
    shot(&mut h, "map-packs");
    button(&mut h, "Leave Off");
    assert!(h.state().settings.turned_on.is_empty());
    assert!(h.state().packs_job.is_none());
    assert!(!h.state().doc.as_ref().unwrap().report.failed.is_empty());

    h.state_mut().open(&map);
    h.run_steps(3);
    button(&mut h, "Turn On");
    wait_for_packs(&mut h);
    let app = h.state();
    assert_eq!(app.settings.turned_on.len(), asked);
    assert_eq!(app.assets.packs().len(), asked + 1);
    assert!(app.doc.as_ref().unwrap().report.failed.is_empty());

    // Now they're on, it doesn't ask again.
    h.state_mut().open(&map);
    h.run_steps(3);
    assert!(h.state().map_packs.is_empty());
}

#[test]
fn a_folder_without_packs_says_so() {
    let Some(mut h) = bare_app() else { return };
    let empty = scratch_file("no-packs-here");
    std::fs::create_dir_all(&empty).unwrap();
    h.state_mut().open_packs();
    h.run_steps(3);
    h.state_mut().add_pack_sources(vec![empty.clone()]);
    wait_for_packs(&mut h);
    assert!(h.query_by_label("no packs found").is_some());
    std::fs::remove_dir(empty).unwrap();
}

#[test]
fn packs_and_recent_maps_are_there_next_time() {
    let dd = root().join("dd/Dungeondraft.pck");
    let map = root().join("samples/Dune Reavers Hideout.dungeondraft_map");
    if !dd.exists() || !map.exists() {
        return;
    }
    let settings = scratch_file("remembered.json");
    let args = || crate::Args {
        map: None,
        dd: Some(dd.clone()),
        packs: vec![],
        settings: Some(settings.clone()),
    };

    let mut first = build(args());
    assert_eq!(first.state().assets.packs().len(), 1);
    first
        .state_mut()
        .add_pack_sources(vec![root().join("samples")]);
    wait_for_packs(&mut first);
    // The first pack that's not Dungeondraft's own, which is always on.
    let id = (first.state().packs_available.iter())
        .find(|p| !p.always)
        .unwrap()
        .id
        .clone();
    first.state_mut().turn_packs(&[id], true);
    first.state_mut().open(&map);
    wait_for_packs(&mut first);
    drop(first);

    let mut second = build(args());
    assert_eq!(second.state().assets.packs().len(), 2);
    assert!(second.state().packs_available.len() > 1);
    assert_eq!(
        second.state().settings.recent[0],
        map.canonicalize().unwrap()
    );
    second.run_steps(2);
    assert!(
        second
            .query_by_label_contains("Dune Reavers Hideout")
            .is_some()
    );
    std::fs::remove_file(settings).unwrap();
}

#[test]
fn settings_that_cant_be_read_are_left_alone() {
    let settings = scratch_file("damaged.json");
    std::fs::write(&settings, "not settings").unwrap();
    let mut h = build(crate::Args {
        map: None,
        dd: Some(root().join("no-such-dungeondraft.pck")),
        packs: vec![],
        settings: Some(settings.clone()),
    });
    assert!(h.state().error.as_ref().unwrap().contains("settings"));
    h.state_mut()
        .settings
        .add_recent(Path::new("/maps/a.mappie"));
    h.state_mut().save_settings();
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "not settings");
    std::fs::remove_file(settings).unwrap();
}

#[test]
fn without_dungeondraft_a_map_can_still_be_started() {
    let mut h = build(crate::Args {
        map: None,
        dd: None,
        packs: vec![],
        settings: None,
    });
    // Nothing asks for Dungeondraft's own assets.
    assert!(h.state().asset_errors.is_empty());
    assert!(h.query_by_label_contains("Dungeondraft's own").is_none());
    h.state_mut().open_packs();
    h.run_steps(3);
    assert!(h.query_by_label_contains("Dungeondraft's own").is_none());
    h.state_mut().packs_open = false;
    h.run_steps(2);
    button(&mut h, "New Map…");
    // Dungeondraft's grounds aren't there, but an untextured one is.
    assert!(h.query_by_label("Grass").is_none());
    assert!(h.query_all_by_label("Untextured").next().is_some());
    button(&mut h, "Create");
    let open = h.state().doc.as_ref().unwrap();
    assert_eq!(open.doc.levels[0].terrain.as_ref().unwrap().slots, [None]);
    h.run_steps(2);
}

#[test]
fn dungeondraft_is_turned_on_like_any_other_pack() {
    let dd = root().join("dd");
    if !dd.join("Dungeondraft.pck").exists() {
        return;
    }
    let mut h = build(crate::Args {
        map: None,
        dd: None,
        packs: vec![],
        settings: None,
    });
    h.state_mut().add_pack_sources(vec![dd]);
    wait_for_packs(&mut h);
    assert_eq!(all_packs(&h), ["Dungeondraft"]);
    assert!(h.state().assets.packs().is_empty());
    h.state_mut().turn_packs(&["Dungeondraft".into()], true);
    wait_for_packs(&mut h);
    assert_eq!(h.state().assets.packs().len(), 1);
    assert!(h.state().asset_errors.is_empty());
    button(&mut h, "New Map…");
    assert!(h.query_all_by_label("Grass").next().is_some());
}

/// Whole cells around the middle of the map, on screen. `cells` count from
/// a spot near its center.
fn around_middle(h: &Harness<App>, cells: Vec2) -> (Vec2, Pos2) {
    let app = h.state();
    let grid = &app.doc.as_ref().unwrap().doc.grid;
    let middle = (grid.world_size() / grid.cell_size * 0.5).floor();
    let world = (middle + cells) * grid.cell_size;
    (world, app.viewport.last_view.unwrap().to_screen(world))
}

fn current_level(h: &Harness<App>) -> mappie_doc::Level {
    let app = h.state();
    app.doc.as_ref().unwrap().doc.levels[app.level].clone()
}

#[test]
fn the_portals_are_called_portals() {
    let Some(mut h) = harness() else { return };
    h.run_steps(2);
    assert!(h.query_by_label("Portal").is_some(), "the tool");
    assert!(h.query_by_label("Portals").is_some(), "the select filter");
    assert!(h.query_by_label("Doors").is_none());
    assert!(h.query_by_label("Door").is_none());
}

#[test]
fn the_wall_tool_draws_walls_that_portals_go_in() {
    let Some(mut h) = harness() else { return };
    let start = current_level(&h);
    key(&mut h, Modifiers::NONE, Key::W);
    assert_eq!(h.state().tool, crate::app::Tool::Wall);
    h.run_steps(2);
    assert!(!h.state().walls.texture.is_empty(), "something's chosen");

    // Click by click, finishing with Enter.
    let (a, at_a) = around_middle(&h, Vec2::new(0.0, 0.0));
    let (b, at_b) = around_middle(&h, Vec2::new(4.0, 0.0));
    let (c, at_c) = around_middle(&h, Vec2::new(4.0, 3.0));
    click(&mut h, at_a, Modifiers::NONE);
    click(&mut h, at_b, Modifiers::NONE);
    h.hover_at(at_c);
    h.run_steps(2);
    shot(&mut h, "wall-drawing");
    click(&mut h, at_c, Modifiers::NONE);
    assert!(h.state().walls.is_drawing());
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert!(!h.state().walls.is_drawing());
    let level = current_level(&h);
    assert_eq!(level.walls.len(), start.walls.len() + 1);
    let wall = level.walls.last().unwrap().clone();
    assert_eq!(wall.points, [a, b, c]);
    assert!(!wall.closed);
    assert_eq!(wall.texture, h.state().walls.texture);
    assert_eq!(selection(&h).len(), 1, "the new wall is selected");

    // A door goes in it like any other wall.
    let spot = mappie_doc::portals::find_spot(
        &level,
        a.lerp(b, 0.5),
        mappie_doc::portals::Search {
            reach: 256.0,
            radius: 128.0,
            snap: None,
            ignore: None,
        },
    );
    assert!(spot.is_some_and(|s| s.fits));

    // Clicking the first point closes it.
    let (d, at_d) = around_middle(&h, Vec2::new(0.0, 3.0));
    click(&mut h, at_a, Modifiers::NONE);
    click(&mut h, at_b, Modifiers::NONE);
    click(&mut h, at_d, Modifiers::NONE);
    click(&mut h, at_a, Modifiers::NONE);
    let closed = current_level(&h).walls.last().unwrap().clone();
    assert_eq!(closed.points, [a, b, d]);
    assert!(closed.closed);

    // A drag is one straight run.
    drag(&mut h, at_b, at_c);
    let straight = current_level(&h).walls.last().unwrap().clone();
    assert_eq!(straight.points, [b, c]);
    assert!(!straight.closed);

    // So is a double-click on the last point, leaving it open.
    click(&mut h, at_a, Modifiers::NONE);
    click(&mut h, at_b, Modifiers::NONE);
    click(&mut h, at_c, Modifiers::NONE);
    click(&mut h, at_c, Modifiers::NONE);
    assert!(!h.state().walls.is_drawing());
    let finished = current_level(&h).walls.last().unwrap().clone();
    assert_eq!(finished.points, [a, b, c]);
    assert!(!finished.closed);
    assert_eq!(finished.blocks, Blocks::LightAndVision);

    // Glass walls block nothing. The tool's choice comes before the
    // selected wall's.
    let mut blocks = h.get_all_by_role_and_label(Role::ComboBox, "Blocks");
    blocks.next().unwrap().click();
    drop(blocks);
    h.run_steps(2);
    h.get_by_label("Nothing").click();
    h.run_steps(2);
    drag(&mut h, at_a, at_c);
    let glass = current_level(&h).walls.last().unwrap().clone();
    assert_eq!(glass.points, [a, c]);
    assert_eq!(glass.blocks, Blocks::None);

    // Backspace takes a point back; Esc drops the rest, then leaves the tool.
    click(&mut h, at_a, Modifiers::NONE);
    click(&mut h, at_b, Modifiers::NONE);
    key(&mut h, Modifiers::NONE, Key::Backspace);
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert!(h.state().walls.is_drawing(), "one point isn't a wall");
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!h.state().walls.is_drawing());
    assert_eq!(h.state().tool, crate::app::Tool::Wall);
    assert_eq!(current_level(&h).walls.len(), start.walls.len() + 5);

    for _ in 0..5 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    assert_eq!(current_level(&h).walls, start.walls);
}

#[test]
fn the_path_tool_draws_a_cliff_edge() {
    let Some(mut h) = harness() else { return };
    let start = current_level(&h);
    key(&mut h, Modifiers::NONE, Key::P);
    assert_eq!(h.state().tool, crate::app::Tool::Path);
    h.run_steps(2);
    let (a, at_a) = around_middle(&h, Vec2::new(-3.0, 0.0));
    let (b, at_b) = around_middle(&h, Vec2::new(0.0, -1.0));
    let (c, at_c) = around_middle(&h, Vec2::new(3.0, 0.0));

    // Nothing happens until a path is chosen.
    click(&mut h, at_a, Modifiers::NONE);
    assert!(!h.state().paths.is_drawing());

    const NAME: &str = "Desert Cliff Stone Volcanic Path B 15x2";
    h.state_mut().paths.set_query(NAME);
    h.run_steps(2);
    let cliff = h
        .state()
        .path_textures
        .iter()
        .find(|a| a.name == NAME)
        .unwrap()
        .path
        .clone();
    h.get_by_label(NAME).click();
    h.run_steps(2);
    assert_eq!(h.state().paths.texture, cliff);
    wait_until(&mut h, |app| app.thumbs.preview(&cliff).is_some());
    h.state_mut().paths.set_query("");

    click(&mut h, at_a, Modifiers::NONE);
    click(&mut h, at_b, Modifiers::NONE);
    h.hover_at(at_c);
    h.run_steps(3);
    shot(&mut h, "path-preview");
    key(&mut h, Modifiers::NONE, Key::F);
    h.hover_at(at_c);
    h.run_steps(3);
    shot(&mut h, "path-preview-flipped");
    key(&mut h, Modifiers::NONE, Key::F);
    click(&mut h, at_c, Modifiers::NONE);
    key(&mut h, Modifiers::NONE, Key::Enter);

    let level = current_level(&h);
    assert_eq!(level.paths.len(), start.paths.len() + 1);
    let path = level.paths.last().unwrap().clone();
    let world = |p: &mappie_doc::PathElement| -> Vec<Vec2> {
        p.points.iter().map(|&v| p.transform.position + v).collect()
    };
    // Paths don't snap unless asked to, so these are only as exact as a click.
    let same = |got: Vec<Vec2>, want: [Vec2; 3]| {
        assert!(
            got.iter().zip(want).all(|(g, w)| g.abs_diff_eq(w, 0.01)),
            "{got:?} {want:?}"
        );
    };
    same(world(&path), [a, b, c]);
    assert_eq!(path.width, 512.0, "the art's own height");
    assert_eq!(path.smoothness, 1.0);
    assert_eq!(path.texture, cliff);
    assert_eq!(
        selection(&h),
        [ElementRef {
            kind: Kind::Path,
            id: path.id
        }]
    );
    h.run_steps(3);
    shot(&mut h, "path-drawn");

    // F in the select tool swaps the finished path's sides.
    key(&mut h, Modifiers::NONE, Key::V);
    key(&mut h, Modifiers::NONE, Key::F);
    let flipped = current_level(&h).paths.last().unwrap().clone();
    same(world(&flipped), [c, b, a]);
    shot(&mut h, "path-flipped");

    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).paths, start.paths);
}

#[test]
fn paths_throw_shadows() {
    use crate::inspector::{PATH_SHADOW, PATH_SHADOW_ON_ART, PATH_SHADOW_REACH};
    use mappie_doc::{PathShadow, ShadowSide};
    let Some(mut h) = harness() else { return };
    let start = current_level(&h);
    let shadows = |h: &Harness<App>| -> Vec<Option<PathShadow>> {
        current_level(h).paths.iter().map(|p| p.shadow).collect()
    };
    let tick = |h: &mut Harness<App>| {
        h.get_by_role_and_label(Role::CheckBox, PATH_SHADOW).click();
        h.run_steps(3);
    };
    let one = ElementRef {
        kind: Kind::Path,
        id: start.paths[0].id,
    };
    h.state_mut().doc.as_mut().unwrap().selection = [one].into_iter().collect();
    h.run_steps(2);
    assert!(
        h.query_by_label(PATH_SHADOW_REACH).is_none(),
        "off, so away"
    );
    tick(&mut h);
    assert_eq!(shadows(&h), [Some(PathShadow::default()), None]);
    assert!(h.query_all_by_label(PATH_SHADOW_REACH).next().is_some());

    // How dark the path itself gets is its own setting.
    h.get_by_role_and_label(Role::Slider, PATH_SHADOW_ON_ART)
        .set_value_accesskit(30.0);
    h.run_steps(3);
    let on_art = PathShadow {
        on_art: 0.3,
        ..PathShadow::default()
    };
    assert_eq!(shadows(&h)[0], Some(on_art));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(shadows(&h)[0], Some(PathShadow::default()));

    // One side, then the other.
    let side = |h: &Harness<App>| shadows(h)[0].unwrap().side;
    h.get_by_value("Both sides").click();
    h.run_steps(2);
    h.get_by_label("One side").click();
    h.run_steps(3);
    assert_eq!(side(&h), ShadowSide::Right);
    h.get_by_label("Flip").click();
    h.run_steps(3);
    assert_eq!(side(&h), ShadowSide::Left);
    shot(&mut h, "path-shadow");

    // Many at once: those that have one keep theirs.
    select_kind(&mut h, Kind::Path);
    tick(&mut h);
    assert_eq!(side(&h), ShadowSide::Left);
    assert_eq!(shadows(&h)[1], Some(PathShadow::default()));
    h.get_by_value("Mixed").click();
    h.run_steps(2);
    h.get_by_label("Both sides").click();
    h.run_steps(3);
    assert_eq!(shadows(&h), [Some(PathShadow::default()); 2]);
    tick(&mut h);
    assert_eq!(shadows(&h), [None; 2]);
    for _ in 0..6 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    assert_eq!(current_level(&h).paths, start.paths);

    // New paths ask the same.
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    key(&mut h, Modifiers::NONE, Key::P);
    h.state_mut().paths.texture = h.state().path_textures[0].path.clone();
    h.run_steps(2);
    tick(&mut h);
    for at in [Vec2::new(-3.0, 0.0), Vec2::new(3.0, 0.0)] {
        let (_, at) = around_middle(&h, at);
        click(&mut h, at, Modifiers::NONE);
    }
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(shadows(&h), [None, None, Some(PathShadow::default())]);
}

#[test]
fn a_paths_points_can_be_edited() {
    let Some(mut h) = harness() else { return };
    let start = current_level(&h);
    key(&mut h, Modifiers::NONE, Key::P);
    h.state_mut().paths.texture = h.state().path_textures[0].path.clone();
    h.run_steps(2);
    let (a, at_a) = around_middle(&h, Vec2::new(-4.0, 0.0));
    let (b, at_b) = around_middle(&h, Vec2::new(0.0, -2.0));
    let (c, at_c) = around_middle(&h, Vec2::new(4.0, 0.0));
    click(&mut h, at_a, Modifiers::NONE);
    click(&mut h, at_b, Modifiers::NONE);
    click(&mut h, at_c, Modifiers::NONE);
    key(&mut h, Modifiers::NONE, Key::Enter);
    let path = current_level(&h).paths.last().unwrap().clone();
    assert_eq!(path.points.len(), 3);
    let me = ElementRef {
        kind: Kind::Path,
        id: path.id,
    };
    let world = |h: &Harness<App>| -> Vec<Vec2> {
        let level = current_level(h);
        let e = level.element(me).unwrap();
        mappie_doc::points::rings(&e).swap_remove(0).0
    };
    let near = |got: Vec2, want: Vec2| assert!(got.abs_diff_eq(want, 1.0), "{got:?} {want:?}");
    near(world(&h)[1], b);

    // Double-clicking the path, in the Select tool, starts editing it.
    key(&mut h, Modifiers::NONE, Key::V);
    let curve = mappie_render::mesh::path_centerline(&path);
    let view = h.state().viewport.last_view.unwrap();
    let on_curve = curve[curve.len() / 4];
    h.state_mut().select.edit_points(None);
    h.run_steps(2);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(selection(&h).is_empty());
    double_click(&mut h, view.to_screen(on_curve));
    assert_eq!(selection(&h), [me]);
    assert_eq!(h.state().select.editing_points(), Some(me));
    h.run_steps(2);
    shot(&mut h, "path-points");

    // Dragging a point moves it there, off the half-cell grid.
    let (target, _) = around_middle(&h, Vec2::new(0.3, -3.3));
    drag(&mut h, view.to_screen(b), view.to_screen(target));
    near(world(&h)[1], target);
    near(world(&h)[0], a);
    near(world(&h)[2], c);

    // Double-clicking the curve itself, well off the straight line between
    // two points, adds a point where it was clicked.
    let moved = current_level(&h).paths.last().unwrap().clone();
    let curve = mappie_render::mesh::path_centerline(&moved);
    let on_curve = curve[curve.len() / 4];
    let points = world(&h);
    let chord = points[1] - points[0];
    let off = (on_curve - points[0]).perp_dot(chord.normalize()).abs();
    assert!(off > 8.0 * view.world_per_point(), "curve hugs its chord");
    double_click(&mut h, view.to_screen(on_curve));
    assert_eq!(world(&h).len(), 4, "added");
    near(world(&h)[1], on_curve);

    // Delete takes the point away, not the path.
    key(&mut h, Modifiers::NONE, Key::Delete);
    assert_eq!(world(&h).len(), 3);
    assert_eq!(selection(&h), [me]);

    // Esc stops editing, and undo goes back through it all.
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(h.state().select.editing_points(), None);
    for _ in 0..4 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    assert_eq!(current_level(&h).paths, start.paths);
}

fn select_kind(h: &mut Harness<App>, kind: Kind) -> Vec<ElementRef> {
    let app = h.state_mut();
    let open = app.doc.as_mut().unwrap();
    let refs = open.doc.levels[app.level].refs(kind);
    open.selection = refs.iter().copied().collect();
    h.run_steps(2);
    refs
}

fn no_art_failed(h: &Harness<App>) {
    let failed = &h.state().doc.as_ref().unwrap().report.failed;
    assert!(failed.is_empty(), "{failed:?}");
}

fn open_art_menu(h: &mut Harness<App>) {
    assert!(!h.state().art_menu_open);
    h.get_by_label_contains("Artwork:").click();
    h.run_steps(3);
    assert!(h.state().art_menu_open, "the menu opened");
}

#[test]
fn a_selected_walls_art_can_be_changed() {
    let Some(mut h) = harness() else { return };
    const NAME: &str = "Wall Brick Earthy A";
    let start = current_level(&h);
    let wall = start.walls[0].clone();

    let me = ElementRef {
        kind: Kind::Wall,
        id: wall.id,
    };
    h.state_mut().doc.as_mut().unwrap().selection = [me].into_iter().collect();
    h.run_steps(2);
    assert!(h.query_by_label(NAME).is_none(), "no list in the panel");

    open_art_menu(&mut h);
    h.state_mut().art_query = NAME.to_owned();
    h.run_steps(3);
    shot(&mut h, "art-menu");
    h.get_by_label(NAME).click();
    h.run_steps(3);
    assert!(!h.state().art_menu_open, "picking closes the menu");
    shot(&mut h, "art-wall-changed");

    let new = h
        .state()
        .wall_textures
        .iter()
        .find(|a| a.name == NAME)
        .unwrap()
        .path
        .clone();
    let changed = current_level(&h);
    assert_eq!(changed.walls[0].texture, new);
    assert_eq!(changed.walls[0].points, wall.points);
    assert_eq!(changed.walls[1].texture, start.walls[1].texture);
    assert_eq!(selection(&h), [me], "still selected");
    no_art_failed(&h);

    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).walls, start.walls);

    // Every wall at once.
    let walls = select_kind(&mut h, Kind::Wall);
    assert!(walls.len() > 1);
    open_art_menu(&mut h);
    assert_eq!(h.state().art_query, "", "each opening starts a new search");
    h.state_mut().art_query = NAME.to_owned();
    h.run_steps(3);
    h.get_by_label(NAME).click();
    h.run_steps(3);
    assert!(current_level(&h).walls.iter().all(|w| w.texture == new));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).walls, start.walls);
}

#[test]
fn a_selected_floors_art_can_be_changed() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let start = current_level(&h);
    let room = &start.tiles[0];
    let me = ElementRef {
        kind: Kind::Tiles,
        id: room.id,
    };
    let new = h
        .state()
        .tilesets
        .iter()
        .find(|a| a.path != room.tileset && a.name.to_lowercase().contains("marble tiles a"))
        .map(|a| (a.name.clone(), a.path.clone()))
        .expect("a marble tileset");
    let (name, path) = new;

    let view = h.state().viewport.last_view.unwrap();
    let at = view.to_screen(bare_floor(&h, room));
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [me]);
    assert!(h.query_by_label(&name).is_none(), "no list in the panel");

    open_art_menu(&mut h);
    h.state_mut().art_query = name.clone();
    h.run_steps(3);
    shot(&mut h, "art-floor-menu");
    h.get_by_label(&name).click();
    h.run_steps(3);
    assert!(!h.state().art_menu_open, "picking closes the menu");
    shot(&mut h, "art-floor-changed");

    let changed = current_level(&h);
    assert_eq!(changed.tiles[0].tileset, path);
    assert_eq!(changed.tiles[0].outline, room.outline);
    assert_eq!(changed.tiles[0].origin, room.origin);
    assert_eq!(changed.tiles[0].wall, room.wall);
    assert_eq!(changed.walls, start.walls, "the room's wall is left alone");
    assert_eq!(selection(&h), [me], "still selected");
    no_art_failed(&h);

    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).tiles, start.tiles);
}

/// How tall the open art menu is.
fn art_menu_height(h: &Harness<App>) -> f32 {
    h.ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|l| l.order == egui::Order::Foreground)
            .filter_map(|l| m.area_rect(l.id))
            .map(|r| r.height())
            .fold(0.0, f32::max)
    })
}

#[test]
fn the_art_menu_grows_back_after_a_narrow_search() {
    let Some(mut h) = harness() else { return };
    select_kind(&mut h, Kind::Wall);
    open_art_menu(&mut h);
    h.state_mut().art_query = "wall".to_owned();
    h.run_steps(3);
    let full = art_menu_height(&h);

    h.state_mut().art_query = "no such wall anywhere".to_owned();
    h.run_steps(3);
    let empty = art_menu_height(&h);
    assert!(
        empty < full - 100.0,
        "it fits fewer results: {empty} vs {full}"
    );

    h.state_mut().art_query = "wall".to_owned();
    h.run_steps(3);
    assert_eq!(art_menu_height(&h), full, "and grows back for more");
}

#[test]
fn the_art_menu_gets_out_of_the_way() {
    let Some(mut h) = harness() else { return };
    let start = current_level(&h);
    let chosen = select_kind(&mut h, Kind::Path);

    // The search box is ready for typing, and keys don't reach the tools.
    open_art_menu(&mut h);
    h.event(Event::Text("v".to_owned()));
    h.run_steps(2);
    assert_eq!(h.state().art_query, "v");
    assert_eq!(h.state().tool, crate::app::Tool::Select);

    // Esc closes the menu and nothing else.
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!h.state().art_menu_open);
    assert_eq!(selection(&h).len(), chosen.len(), "still selected");

    // So does clicking the map.
    open_art_menu(&mut h);
    let (_, spot) = around_middle(&h, Vec2::new(0.0, 0.0));
    click(&mut h, spot, Modifiers::NONE);
    assert!(!h.state().art_menu_open);
    assert_eq!(selection(&h).len(), chosen.len(), "still selected");
    assert_eq!(current_level(&h).paths, start.paths, "nothing changed");

    // If the selection goes while it's open, the map isn't left blocked.
    open_art_menu(&mut h);
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    h.run_steps(3);
    assert!(!h.state().art_menu_open);
    let (object, at) = clickable_object(&h);
    let view = h.state().viewport.last_view.unwrap();
    assert!(view.rect.contains(at));
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [object]);
}

#[test]
fn a_selected_paths_art_can_be_changed() {
    let Some(mut h) = harness() else { return };
    const NAME: &str = "Desert Cliff Stone Volcanic Path B 15x2";
    let start = current_level(&h);
    assert!(start.paths.len() >= 2);
    assert!(start.paths.iter().all(|p| p.width == 256.0));

    select_kind(&mut h, Kind::Path);
    open_art_menu(&mut h);
    h.state_mut().art_query = NAME.to_owned();
    h.run_steps(3);
    h.get_by_label(NAME).click();
    h.run_steps(3);
    shot(&mut h, "art-path-changed");

    let changed = current_level(&h);
    for (new, old) in changed.paths.iter().zip(&start.paths) {
        assert!(new.texture.ends_with("Path_B_15x2.webp"), "{}", new.texture);
        assert_eq!(new.width, 512.0, "the art's own height, as before");
        assert_eq!(new.points, old.points);
        assert_eq!(new.layer, old.layer);
    }
    no_art_failed(&h);

    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).paths, start.paths);
}

#[test]
fn only_floors_walls_or_paths_offer_a_change_of_art() {
    let Some(mut h) = harness() else { return };
    assert!(h.query_by_label_contains("Artwork:").is_none());
    select_kind(&mut h, Kind::Object);
    assert!(h.query_by_label_contains("Artwork:").is_none());
    select_kind(&mut h, Kind::Path);
    assert!(h.query_by_label_contains("Artwork:").is_some());
}

#[test]
fn the_pattern_tool_offers_the_packs_patterns() {
    let Some(mut h) = harness() else { return };
    let offered = &h.state().fill_textures;
    let cobble = offered
        .iter()
        .find(|a| {
            a.path
                .ends_with("/Stone_Floor_Pattern/Cobblestone_A_Earthy.webp")
        })
        .map(|a| (a.name.clone(), a.path.clone()))
        .expect("FA's cobblestone pattern is offered");
    assert!(
        h.state()
            .tilesets
            .iter()
            .all(|t| offered.iter().any(|a| a.path == t.path)),
        "floor tiles are still offered"
    );
    assert!(
        offered
            .iter()
            .all(|a| !a.path.contains("/textures/terrain/")),
        "terrain isn't"
    );

    key(&mut h, Modifiers::NONE, Key::A);
    h.state_mut().patterns.set_query(&cobble.0);
    h.run_steps(3);
    h.get_by_label(&cobble.0).click();
    h.run_steps(3);
    assert_eq!(h.state().patterns.tileset, cobble.1);
    let before = current_level(&h).patterns.len();
    let (_, at_a) = around_middle(&h, Vec2::new(-2.0, -2.0));
    let (_, at_b) = around_middle(&h, Vec2::new(2.0, 1.0));
    drag(&mut h, at_a, at_b);
    let level = current_level(&h);
    assert_eq!(level.patterns.len(), before + 1);
    assert_eq!(level.patterns[before].texture, cobble.1);
    h.state_mut().viewport.zoom_by(4.0);
    h.run_steps(2);
    shot(&mut h, "pattern-cobblestone");

    // Its artwork can be swapped for another pattern.
    let (name, other) = h
        .state()
        .fill_textures
        .iter()
        .find(|a| a.path.ends_with("/Cobblestone_A_Slate.webp"))
        .map(|a| (a.name.clone(), a.path.clone()))
        .expect("another cobblestone");
    open_art_menu(&mut h);
    h.state_mut().art_query = name.clone();
    h.run_steps(3);
    h.get_by_label(&name).click();
    h.run_steps(3);
    assert_eq!(current_level(&h).patterns[before].texture, other);
    no_art_failed(&h);
}

#[test]
fn a_selection_is_arranged_and_moved_between_layers() {
    let Some(mut h) = bare_app() else { return };
    wait_until(&mut h, |app| app.catalog.is_some());
    let art = |h: &Harness<App>, i: usize| {
        let assets = &h.state().catalog.as_ref().unwrap().assets;
        assets[i * assets.len() / 4].path.clone()
    };
    // Three things piled on one spot and a fourth far off, all on the
    // usual layer.
    let object = |id: u64, cell: f32, texture: String| mappie_doc::Object {
        in_water: false,
        wiggle: 0.0,
        glow: Default::default(),
        id,
        transform: mappie_doc::Transform {
            position: Vec2::splat(cell * 256.0),
            ..Default::default()
        },
        mirror: false,
        texture,
        layer: 100,
        shadow: false,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
    };
    let mut doc = mappie_doc::Document::new(10, 10);
    doc.levels[0].objects = vec![
        object(1, 5.0, art(&h, 0)),
        object(2, 5.1, art(&h, 1)),
        object(3, 5.2, art(&h, 2)),
        object(4, 1.0, art(&h, 3)),
    ];
    doc.next_id = 10;
    h.state_mut().show_document(doc, None, Vec::new());
    h.run_steps(3);
    no_art_failed(&h);
    let order =
        |h: &Harness<App>| -> Vec<u64> { current_level(h).objects.iter().map(|o| o.id).collect() };
    let one = ElementRef {
        kind: Kind::Object,
        id: 1,
    };
    h.state_mut().doc.as_mut().unwrap().selection = [one].into();
    h.run_steps(2);
    shot(&mut h, "arrange-start");

    // A step forward goes over the next thing on top of it.
    button(&mut h, "Bring Forward");
    assert_eq!(order(&h), [2, 1, 3, 4]);
    assert_eq!(undo_label(&h).as_deref(), Some("Bring Forward"));
    assert_eq!(selection(&h), [one]);
    // And the keys do the same. The one far off isn't in its way.
    key(&mut h, Modifiers::COMMAND, Key::CloseBracket);
    assert_eq!(order(&h), [2, 3, 1, 4]);
    shot(&mut h, "arrange-forward");
    assert!(h.state().notice.is_none());
    key(&mut h, Modifiers::COMMAND, Key::CloseBracket);
    assert_eq!(order(&h), [2, 3, 1, 4]);
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.starts_with("Already in front"), "{notice}");

    // All the way back, and the notice goes once something moves.
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    key(&mut h, shift, Key::OpenBracket);
    assert_eq!(order(&h), [1, 2, 3, 4]);
    assert!(h.state().notice.is_none());
    // With Shift the key arrives as a curly bracket on most keyboards.
    key(&mut h, shift, Key::CloseCurlyBracket);
    assert_eq!(order(&h), [2, 3, 4, 1]);
    key(&mut h, Modifiers::COMMAND, Key::OpenBracket);
    assert_eq!(order(&h), [2, 1, 3, 4]);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(order(&h), [2, 3, 4, 1]);
    assert_eq!(selection(&h), [one]);

    // The Edit menu has them too.
    button(&mut h, "Edit");
    button(&mut h, "Send to Back");
    assert_eq!(order(&h), [1, 2, 3, 4]);

    // Several things go to another layer together, picked by its name.
    let three = ElementRef {
        kind: Kind::Object,
        id: 3,
    };
    h.state_mut().doc.as_mut().unwrap().selection = [one, three].into();
    h.run_steps(2);
    h.get_by_role_and_label(Role::ComboBox, "Layer").click();
    h.run_steps(2);
    shot(&mut h, "arrange-layers");
    h.get_by_label("Above Walls").click();
    h.run_steps(3);
    let layers: Vec<i32> = current_level(&h).objects.iter().map(|o| o.layer).collect();
    assert_eq!(layers, [700, 100, 700, 100]);
    assert_eq!(undo_label(&h).as_deref(), Some("Edit layer"));
    // Now on a layer of their own, the two have only each other to pass.
    h.state_mut().doc.as_mut().unwrap().selection = [three].into();
    h.run_steps(2);
    button(&mut h, "Send Backward");
    assert_eq!(order(&h), [3, 1, 2, 4]);
    shot(&mut h, "arrange-above-walls");
}

#[test]
fn the_room_tool_offers_the_packs_patterns_as_floors() {
    let Some(mut h) = harness() else { return };
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    let carpet = h
        .state()
        .fill_textures
        .iter()
        .find(|a| a.path.contains("/textures/patterns/") && a.name.contains("Carpet"))
        .map(|a| (a.name.clone(), a.path.clone()))
        .expect("a pack's carpet pattern is offered");

    key(&mut h, Modifiers::NONE, Key::B);
    h.run_steps(2);
    let start = h.state().room.tileset.clone();
    assert!(
        start.contains("/tilesets/simple/"),
        "the tool still starts with floor tiles, not {start}"
    );
    h.state_mut().room.set_queries(&carpet.0, "");
    h.run_steps(3);
    h.get_by_label(&carpet.0).click();
    h.run_steps(3);
    assert_eq!(h.state().room.tileset, carpet.1);

    let (_, at_a) = around_middle(&h, Vec2::new(-3.0, -2.0));
    let (_, at_b) = around_middle(&h, Vec2::new(3.0, 2.0));
    drag(&mut h, at_a, at_b);
    let level = current_level(&h);
    assert_eq!(level.tiles.len(), 1);
    assert_eq!(level.tiles[0].tileset, carpet.1);
    assert!(level.tiles[0].wall.is_some(), "with its wall");
    h.state_mut().room.set_queries("", "");
    h.state_mut().viewport.zoom_by(3.0);
    h.run_steps(30);
    shot(&mut h, "room-carpet");
    no_art_failed(&h);

    // A floor's artwork can be swapped for a pattern too, and back to tiles.
    let stone = &h.state().tilesets[0];
    let stone = (stone.name.clone(), stone.path.clone());
    select_kind(&mut h, Kind::Tiles);
    open_art_menu(&mut h);
    h.state_mut().art_query = stone.0.clone();
    h.run_steps(3);
    h.get_by_label(&stone.0).click();
    h.run_steps(3);
    assert_eq!(current_level(&h).tiles[0].tileset, stone.1);
}

#[test]
fn a_roofs_art_can_be_turned() {
    let Some(mut h) = harness() else { return };
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    let find = |h: &Harness<App>, file: &str| {
        let mut list = h.state().fill_textures.iter();
        let found = list.find(|a| a.path.ends_with(file));
        found.map(|a| a.path.clone()).expect("FA's roof is offered")
    };
    let art = find(&h, "/Roof_Texture_Tile_Red_A1.webp");
    key(&mut h, Modifiers::NONE, Key::A);
    h.state_mut().patterns.tileset = art.clone();

    // A hipped roof 10 cells by 13, a slope at a time, each turned to run
    // down to its own side. The art is 4 cells deep.
    let slopes: [(&[(f32, f32)], i32); 4] = [
        (&[(-5.0, 6.5), (5.0, 6.5), (0.0, 1.5)], 0),
        (&[(-5.0, -6.5), (-5.0, 6.5), (0.0, 1.5), (0.0, -1.5)], 1),
        (&[(-5.0, -6.5), (5.0, -6.5), (0.0, -1.5)], 2),
        (&[(5.0, -6.5), (5.0, 6.5), (0.0, 1.5), (0.0, -1.5)], -1),
    ];
    for (i, (corners, turns)) in slopes.into_iter().enumerate() {
        for &(x, y) in corners.iter().chain(&corners[..1]) {
            let (_, at) = around_middle(&h, Vec2::new(x, y));
            click(&mut h, at, Modifiers::NONE);
            h.run_steps(30);
        }
        let drawn = current_level(&h).patterns;
        assert_eq!(drawn.len(), i + 1, "slope {i} is drawn");
        assert_eq!(drawn[i].transform.rotation, 0.0);
        // It's selected, so it can be turned straight away.
        let name = if turns < 0 {
            "Turn art counterclockwise"
        } else {
            "Turn art clockwise"
        };
        for _ in 0..turns.abs() {
            button(&mut h, name);
            assert_eq!(undo_label(&h).as_deref(), Some("Turn artwork"));
        }
        let turned = current_level(&h).patterns;
        let quarter = std::f32::consts::FRAC_PI_2;
        let angle = turns.rem_euclid(4) as f32 * quarter;
        assert_eq!(turned[i].transform.rotation, angle);
        assert_eq!(turned[i].outline(), drawn[i].outline(), "the shape stays");
    }
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    h.state_mut().viewport.zoom_by(1.8);
    h.run_steps(5);
    shot(&mut h, "roof-turned");
    no_art_failed(&h);

    // Several turn at once, and back in one step.
    let before = current_level(&h).patterns;
    select_kind(&mut h, Kind::Pattern);
    button(&mut h, "Turn art clockwise");
    let after = current_level(&h).patterns;
    assert!((before.iter().zip(&after)).all(|(b, a)| a.transform != b.transform));
    shot(&mut h, "roof-turned-wrong");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).patterns, before);

    // Nothing that isn't laid out like this has the buttons.
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    h.run_steps(2);
    assert!(h.query_by_label("Turn art clockwise").is_none());
}

#[test]
fn the_pattern_tool_fills_a_shape_with_tiles() {
    let Some(mut h) = bare_app() else { return };
    h.state_mut().open_new_map();
    h.run_steps(3);
    button(&mut h, "Create");
    key(&mut h, Modifiers::NONE, Key::A);
    assert_eq!(h.state().tool, crate::app::Tool::Pattern);
    h.run_steps(2);
    let tiles = h.state().patterns.tileset.clone();
    assert!(!tiles.is_empty(), "floor tiles are chosen");
    let cell = h.state().doc.as_ref().unwrap().doc.grid.cell_size;

    // Corner by corner, with one slanted side, finishing on the first.
    let (a, at_a) = around_middle(&h, Vec2::new(-4.0, -4.0));
    let (b, at_b) = around_middle(&h, Vec2::new(1.0, -4.0));
    let (c, at_c) = around_middle(&h, Vec2::new(-4.0, 0.5));
    click(&mut h, at_a, Modifiers::NONE);
    click(&mut h, at_b, Modifiers::NONE);
    h.hover_at(at_c);
    h.run_steps(2);
    shot(&mut h, "pattern-drawing");
    click(&mut h, at_c, Modifiers::NONE);
    assert!(h.state().patterns.is_busy());
    click(&mut h, at_a, Modifiers::NONE);
    assert!(!h.state().patterns.is_busy());
    let level = current_level(&h);
    assert_eq!(level.patterns.len(), 1);
    let pattern = level.patterns[0].clone();
    assert_eq!(pattern.outline(), [a, b, c]);
    assert_eq!(pattern.texture, tiles);
    let me = ElementRef {
        kind: Kind::Pattern,
        id: pattern.id,
    };
    assert_eq!(selection(&h), [me], "the new pattern is selected");
    h.run_steps(2);
    shot(&mut h, "pattern-drawn");

    // A drag is a rectangle.
    let (d, at_d) = around_middle(&h, Vec2::new(2.0, 0.0));
    let (e, at_e) = around_middle(&h, Vec2::new(5.0, 3.0));
    drag(&mut h, at_d, at_e);
    let rect = current_level(&h).patterns[1].outline();
    assert_eq!(rect, [d, Vec2::new(e.x, d.y), e, Vec2::new(d.x, e.y)]);

    // In Select, a click picks the pattern and its tiles can be swapped.
    key(&mut h, Modifiers::NONE, Key::V);
    let inside = a + Vec2::splat(cell);
    let view = h.state().viewport.last_view.unwrap();
    click(&mut h, view.to_screen(inside), Modifiers::NONE);
    assert_eq!(selection(&h), [me]);
    let (name, other) = h
        .state()
        .tilesets
        .iter()
        .find(|t| t.path != tiles)
        .map(|t| (t.name.clone(), t.path.clone()))
        .expect("another tileset");
    open_art_menu(&mut h);
    h.state_mut().art_query = name.clone();
    h.run_steps(3);
    h.get_by_label(&name).click();
    h.run_steps(3);
    let swapped = current_level(&h).patterns[0].clone();
    assert_eq!(swapped.texture, other);
    assert_eq!(swapped.outline(), pattern.outline());
    no_art_failed(&h);

    // Dragging it moves it by whole cells, its tiles with it.
    let nudge = Vec2::new(1.4, 0.3) * cell;
    drag(
        &mut h,
        view.to_screen(inside),
        view.to_screen(inside + nudge),
    );
    let moved = current_level(&h).patterns[0].clone();
    let step = Vec2::new(cell, 0.0);
    assert_eq!(moved.transform.position, step);
    assert_eq!(moved.outline(), [a + step, b + step, c + step]);

    // Double-clicking it edits its points.
    let view = h.state().viewport.last_view.unwrap();
    double_click(&mut h, view.to_screen(inside + step));
    assert_eq!(h.state().select.editing_points(), Some(me));
    h.run_steps(2);
    shot(&mut h, "pattern-points");
    let (to, _) = around_middle(&h, Vec2::new(3.5, -2.5));
    drag(&mut h, view.to_screen(b + step), view.to_screen(to));
    let reshaped = current_level(&h).patterns[0].outline();
    assert_eq!(reshaped, [a + step, to, c + step]);
    key(&mut h, Modifiers::NONE, Key::Escape);
    h.run_steps(2);
    shot(&mut h, "pattern-reshaped");

    for _ in 0..5 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    assert!(current_level(&h).patterns.is_empty());
}

/// The cave of the level showing.
fn cave_of(h: &Harness<App>) -> Option<mappie_doc::Cave> {
    let app = h.state();
    app.doc.as_ref().unwrap().doc.levels[app.level].cave.clone()
}

/// Whether the cave covers screen point `p`.
fn in_cave(h: &Harness<App>, p: Pos2) -> bool {
    let app = h.state();
    let view = app.viewport.last_view.unwrap();
    let doc = &app.doc.as_ref().unwrap().doc;
    cave_of(h).is_some_and(|c| c.area.contains(view.to_world(p), doc.grid.cell_size))
}

fn undo_label(h: &Harness<App>) -> Option<String> {
    let open = h.state().doc.as_ref().unwrap();
    open.history.undo_label().map(str::to_owned)
}

/// Drags with the right button.
fn right_drag(h: &mut Harness<App>, from: Pos2, to: Pos2) {
    let button = |h: &Harness<App>, p: Pos2, pressed: bool| {
        h.event(Event::PointerButton {
            pos: p,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    };
    h.hover_at(from);
    h.step();
    button(h, from, true);
    h.step();
    for i in 1..=8 {
        h.hover_at(from + (to - from) * (i as f32 / 8.0));
        h.step();
    }
    button(h, to, false);
    h.step();
    h.step();
}

#[test]
fn cave_tool_paints_erases_fills_and_undoes() {
    let Some(mut h) = harness() else {
        return;
    };
    // The Outpost has no cave.
    assert!(cave_of(&h).is_none());
    key(&mut h, Modifiers::NONE, Key::C);
    assert_eq!(h.state().tool, crate::app::Tool::Cave);
    assert_eq!(
        h.state().caves.floor,
        "res://textures/caves/rocky/floor.png"
    );
    assert_eq!(h.state().caves.wall, "res://textures/caves/rocky/wall.png");

    // A stroke makes the cave, with the chosen floor and walls.
    let (from, to) = (Pos2::new(560.0, 330.0), Pos2::new(820.0, 420.0));
    let mid = from + (to - from) * 0.5;
    drag(&mut h, from, to);
    let painted = cave_of(&h).expect("a cave");
    assert_eq!(
        painted.texture.as_deref(),
        Some("res://textures/caves/rocky/floor.png")
    );
    assert!(in_cave(&h, mid));
    assert!(!in_cave(&h, Pos2::new(560.0, 700.0)));
    assert_eq!(undo_label(&h).as_deref(), Some("Paint cave"));
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "cave-painted");

    // Undo takes the whole cave away again, and redo brings it back.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(cave_of(&h).is_none());
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(cave_of(&h).unwrap().area, painted.area);

    // A second stroke is undone on its own.
    drag(&mut h, mid, Pos2::new(700.0, 600.0));
    assert!(in_cave(&h, Pos2::new(700.0, 590.0)));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(cave_of(&h).unwrap().area, painted.area);

    // Right-dragging erases.
    right_drag(&mut h, Pos2::new(690.0, 250.0), Pos2::new(690.0, 500.0));
    assert!(!in_cave(&h, Pos2::new(690.0, 375.0)));
    assert!(in_cave(&h, from + egui::vec2(20.0, 10.0)));
    assert_eq!(undo_label(&h).as_deref(), Some("Paint cave"));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(cave_of(&h).unwrap().area, painted.area);

    // Shape mode fills a dragged rectangle.
    h.state_mut().caves.mode = crate::caves::Mode::Shape;
    let corner = Pos2::new(900.0, 550.0);
    drag(&mut h, corner, corner + egui::vec2(150.0, 120.0));
    assert!(in_cave(&h, corner + egui::vec2(75.0, 60.0)));
    assert_eq!(undo_label(&h).as_deref(), Some("Fill cave"));

    // Entrances are painted on their own mask.
    h.state_mut().caves.mode = crate::caves::Mode::Entrance;
    drag(&mut h, Pos2::new(540.0, 360.0), Pos2::new(590.0, 380.0));
    assert!(!cave_of(&h).unwrap().entrances.is_blank());
    assert_eq!(undo_label(&h).as_deref(), Some("Paint cave entrance"));
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "cave-shapes");

    // Settings are undoable.
    h.get_by_role_and_label(Role::ComboBox, "Rock blocks")
        .click();
    h.run_steps(3);
    h.get_by_label("Vision only").click();
    h.run_steps(3);
    assert_eq!(cave_of(&h).unwrap().blocks, Blocks::Vision);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(cave_of(&h).unwrap().blocks, Blocks::LightAndVision);

    // It's all kept in the saved map.
    let cave = cave_of(&h).unwrap();
    let path = scratch_file("cave.mappie");
    assert!(h.state_mut().save_to(path.clone()));
    let back = mappie_doc::Document::open(&path).unwrap();
    let saved = back.levels[0].cave.as_ref().unwrap();
    assert_eq!(saved.area, cave.area);
    assert_eq!(saved.entrances, cave.entrances);

    // Removing the cave takes it away, as one step.
    button(&mut h, "\u{E4A6} Remove cave");
    assert!(cave_of(&h).is_none());
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(cave_of(&h).unwrap().area, cave.area);
}

/// The water of the level showing.
fn water_of(h: &Harness<App>) -> Option<mappie_doc::Water> {
    let app = h.state();
    app.doc.as_ref().unwrap().doc.levels[app.level]
        .water
        .clone()
}

/// Whether there's water at screen point `p`.
fn in_water(h: &Harness<App>, p: Pos2) -> bool {
    let app = h.state();
    let view = app.viewport.last_view.unwrap();
    let doc = &app.doc.as_ref().unwrap().doc;
    water_of(h).is_some_and(|w| w.area.contains(view.to_world(p), doc.grid.cell_size))
}

#[test]
fn water_tool_paints_changes_its_look_and_undoes() {
    use mappie_doc::water::Style;
    let Some(mut h) = harness() else {
        return;
    };
    assert!(water_of(&h).is_none());
    key(&mut h, Modifiers::NONE, Key::H);
    assert_eq!(h.state().tool, crate::app::Tool::Water);

    // A stroke makes the water, in the chosen look.
    let (from, to) = (Pos2::new(560.0, 330.0), Pos2::new(820.0, 420.0));
    let mid = from + (to - from) * 0.5;
    drag(&mut h, from, to);
    let painted = water_of(&h).expect("water");
    assert!(Style::POND.matches(&painted));
    assert!(in_water(&h, mid));
    assert!(!in_water(&h, Pos2::new(560.0, 700.0)));
    assert_eq!(undo_label(&h).as_deref(), Some("Paint water"));

    // Undo takes the whole of it away again, and redo brings it back.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(water_of(&h).is_none());
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(water_of(&h).unwrap().area, painted.area);

    // Right-dragging erases, as its own step.
    right_drag(&mut h, Pos2::new(690.0, 250.0), Pos2::new(690.0, 500.0));
    assert!(!in_water(&h, Pos2::new(690.0, 375.0)));
    assert!(in_water(&h, from + egui::vec2(20.0, 10.0)));
    assert_eq!(undo_label(&h).as_deref(), Some("Erase water"));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(water_of(&h).unwrap().area, painted.area);

    // Shape mode fills a dragged rectangle.
    h.state_mut().water.mode = crate::water::Mode::Shape;
    let corner = Pos2::new(900.0, 520.0);
    drag(&mut h, corner, corner + egui::vec2(220.0, 160.0));
    assert!(in_water(&h, corner + egui::vec2(110.0, 80.0)));
    assert_eq!(undo_label(&h).as_deref(), Some("Fill water"));
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "water-painted");

    // Choosing another look recolours it, as one step.
    let swamp = Style::ALL[3];
    h.get_by_label(swamp.name).click();
    h.run_steps(3);
    assert!(swamp.matches(&water_of(&h).unwrap()));
    assert_eq!(undo_label(&h).as_deref(), Some("Change water look"));
    h.run_steps(2);
    shot(&mut h, "water-swamp");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(Style::POND.matches(&water_of(&h).unwrap()));

    // Up close, and moving when asked to.
    let view = h.state().viewport.last_view.unwrap();
    let centre = view.to_world(corner + egui::vec2(60.0, 40.0));
    let cell = h.state().doc.as_ref().unwrap().doc.grid.cell_size;
    h.state_mut().viewport.camera = mappie_render::Camera {
        center: centre,
        zoom: 160.0 / cell,
    };
    h.run_steps(2);
    assert_eq!(h.state().view.time, 0.0, "still unless asked");
    shot(&mut h, "water-close");
    h.state_mut().settings.moving_water = true;
    h.run_steps(3);
    assert!(h.state().view.time > 0.0, "moving");
    h.state_mut().settings.moving_water = false;
    h.state_mut().viewport.fit_pending = true;
    h.run_steps(2);

    // Settings are undoable. The shore's are folded away.
    assert!(h.query_by_role_and_label(Role::CheckBox, "Foam").is_none());
    fold(&mut h, crate::water::FOAM);
    h.get_by_role_and_label(Role::CheckBox, "Foam").click();
    h.run_steps(3);
    assert!(!water_of(&h).unwrap().foam);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(water_of(&h).unwrap().foam);

    // It's all kept in the saved map.
    let water = water_of(&h).unwrap();
    let path = scratch_file("water.mappie");
    assert!(h.state_mut().save_to(path.clone()));
    let back = mappie_doc::Document::open(&path).unwrap();
    assert_eq!(back.levels[0].water.as_ref(), Some(&water));

    // Removing the water takes it away, as one step.
    button(&mut h, "\u{E4A6} Remove water");
    assert!(water_of(&h).is_none());
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(water_of(&h).unwrap().area, water.area);
}

#[test]
fn objects_stand_in_the_water_by_a_tick() {
    use crate::inspector::{IN_WATER, IN_WATER_UNDO};
    let Some(mut h) = harness() else { return };
    let standing = |h: &Harness<App>| objects_of(h).iter().filter(|o| o.in_water).count();
    let (object, at) = clickable_object(&h);
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [object]);
    // Nothing to stand in, so nothing to ask.
    assert!(h.query_by_label("Shadow").is_some());
    assert!(h.query_by_label(IN_WATER).is_none());

    key(&mut h, Modifiers::NONE, Key::H);
    drag(&mut h, Pos2::new(560.0, 330.0), Pos2::new(820.0, 420.0));
    key(&mut h, Modifiers::NONE, Key::V);
    let one: Vec<ElementRef> = vec![object];
    h.state_mut().doc.as_mut().unwrap().selection = one.into_iter().collect();
    h.run_steps(2);
    h.get_by_role_and_label(Role::CheckBox, IN_WATER).click();
    h.run_steps(3);
    assert_eq!(standing(&h), 1);
    assert_eq!(undo_label(&h).as_deref(), Some(IN_WATER_UNDO));
    shot(&mut h, "in-water");

    // With many selected, one tick stands them all in it, as one step.
    let all = select_kind(&mut h, Kind::Object);
    h.get_by_role_and_label(Role::CheckBox, IN_WATER).click();
    h.run_steps(3);
    assert_eq!(standing(&h), all.len());
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(standing(&h), 1);

    // New objects ask the same.
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    h.run_steps(2);
    assert!(!h.state().objects.in_water);
    h.get_by_role_and_label(Role::CheckBox, IN_WATER).click();
    h.run_steps(2);
    assert!(h.state().objects.in_water);
    let texture = objects_of(&h)[0].texture.clone();
    h.state_mut().objects.chosen = Some(texture);
    h.run_steps(2);
    let before = objects_of(&h).len();
    click(&mut h, Pos2::new(690.0, 375.0), Modifiers::NONE);
    let objects = objects_of(&h);
    assert_eq!(objects.len(), before + 1);
    assert!(objects.last().unwrap().in_water);
}

#[test]
fn objects_wiggle_by_a_slider() {
    use crate::inspector::{WIGGLE, WIGGLE_UNDO};
    let Some(mut h) = harness() else { return };
    let wiggle_of = |h: &Harness<App>, r: ElementRef| {
        let objects = objects_of(h);
        objects.iter().find(|o| o.id == r.id).unwrap().wiggle
    };
    let (object, at) = clickable_object(&h);
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [object]);
    // Nothing moves on this map until something wiggles.
    h.state_mut().settings.moving_water = true;
    h.run_steps(2);
    assert_eq!(h.state().view.time, 0.0, "still until something wiggles");

    // It's folded away.
    assert!(h.query_by_role_and_label(Role::Slider, "Amount").is_none());
    fold(&mut h, WIGGLE);
    h.get_by_role_and_label(Role::Slider, "Amount")
        .set_value_accesskit(0.5);
    h.run_steps(3);
    assert_eq!(wiggle_of(&h, object), 0.5);
    assert_eq!(undo_label(&h).as_deref(), Some(WIGGLE_UNDO));
    assert!(h.state().view.time > 0.0, "moving");
    shot(&mut h, "wiggle");
    h.state_mut().settings.moving_water = false;
    h.run_steps(2);
    assert_eq!(h.state().view.time, 0.0, "still unless asked");

    // With many selected, it sets them all, as one step.
    let all = select_kind(&mut h, Kind::Object);
    h.get_by_role_and_label(Role::Slider, "Amount")
        .set_value_accesskit(0.25);
    h.run_steps(3);
    assert!(all.iter().all(|&r| wiggle_of(&h, r) == 0.25));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(wiggle_of(&h, object), 0.5);
    assert!(
        all.iter()
            .filter(|&&r| r != object)
            .all(|&r| wiggle_of(&h, r) == 0.0)
    );

    // New objects take it from the object tool.
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    h.run_steps(2);
    assert_eq!(h.state().objects.wiggle, 0.0);
    h.get_by_role_and_label(Role::Slider, WIGGLE)
        .set_value_accesskit(0.75);
    h.run_steps(2);
    assert_eq!(h.state().objects.wiggle, 0.75);
    let texture = objects_of(&h)[0].texture.clone();
    h.state_mut().objects.chosen = Some(texture);
    h.run_steps(2);
    let before = objects_of(&h).len();
    click(&mut h, Pos2::new(690.0, 375.0), Modifiers::NONE);
    let objects = objects_of(&h);
    assert_eq!(objects.len(), before + 1);
    assert_eq!(objects.last().unwrap().wiggle, 0.75);
}

fn smoke_of(h: &Harness<App>) -> Option<mappie_doc::Smoke> {
    current_level(h).smoke
}

/// How much smoke is painted at screen point `p`, 0 to 1.
fn smoke_at(h: &Harness<App>, p: Pos2) -> f32 {
    let app = h.state();
    let view = app.viewport.last_view.unwrap();
    let cell = app.doc.as_ref().unwrap().doc.grid.cell_size;
    smoke_of(h).map_or(0.0, |s| s.area.value_at(view.to_world(p), cell) / 255.0)
}

#[test]
fn smoke_tool_paints_covers_the_map_and_undoes() {
    use mappie_doc::smoke::Style;
    let Some(mut h) = harness() else {
        return;
    };
    assert!(smoke_of(&h).is_none());
    key(&mut h, Modifiers::NONE, Key::S);
    assert_eq!(h.state().tool, crate::app::Tool::Smoke);

    // A stroke makes the smoke, in the chosen look.
    let (from, to) = (Pos2::new(560.0, 330.0), Pos2::new(820.0, 420.0));
    let mid = from + (to - from) * 0.5;
    drag(&mut h, from, to);
    let painted = smoke_of(&h).expect("smoke");
    assert!(Style::SMOKE.matches(&painted));
    assert!(smoke_at(&h, mid) > 0.95);
    assert_eq!(smoke_at(&h, Pos2::new(560.0, 700.0)), 0.0);
    assert_eq!(undo_label(&h).as_deref(), Some("Paint smoke"));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(smoke_of(&h).is_none());
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(smoke_of(&h).unwrap().area, painted.area);

    // A weaker brush takes only some of it away, or lays down only some.
    h.state_mut().smoke.brush.strength = 0.5;
    right_drag(&mut h, Pos2::new(690.0, 250.0), Pos2::new(690.0, 500.0));
    let left = smoke_at(&h, Pos2::new(690.0, 375.0));
    assert!((left - 0.5).abs() < 0.05, "{left}");
    assert_eq!(undo_label(&h).as_deref(), Some("Erase smoke"));
    let faint = Pos2::new(1000.0, 330.0);
    drag(&mut h, faint, faint + egui::vec2(60.0, 0.0));
    let little = smoke_at(&h, faint + egui::vec2(30.0, 0.0));
    assert!((little - 0.5).abs() < 0.05, "{little}");
    h.hover_at(Pos2::new(1390.0, 12.0));
    h.run_steps(3);
    shot(&mut h, "smoke-painted");

    // Another look changes what it's made of, as one step.
    let before = smoke_of(&h).unwrap();
    let fog = Style::ALL.iter().find(|s| s.name == "Fog").unwrap();
    h.get_by_label(fog.name).click();
    h.run_steps(3);
    assert!(fog.matches(&smoke_of(&h).unwrap()));
    assert_eq!(undo_label(&h).as_deref(), Some("Change smoke look"));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(smoke_of(&h).unwrap(), before);

    // It drifts only when asked to.
    assert_eq!(h.state().view.time, 0.0, "still unless asked");
    h.state_mut().settings.moving_water = true;
    h.run_steps(3);
    assert!(h.state().view.time > 0.0, "moving");
    h.state_mut().settings.moving_water = false;

    // Wind and the pattern are folded away.
    assert!(h.query_by_label("New billows").is_none());
    fold(&mut h, crate::smoke::WIND);
    fold(&mut h, crate::smoke::PATTERN);
    h.get_by_role_and_label(Role::SpinButton, "Offset X")
        .click();
    h.run_steps(2);
    h.event(egui::Event::Text("3.5".into()));
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(smoke_of(&h).unwrap().offset, Vec2::new(3.5, 0.0));
    shot(&mut h, "smoke-settings");
    h.get_by_label("New billows").click();
    h.run_steps(3);
    assert_eq!(undo_label(&h).as_deref(), Some("Change smoke seed"));

    // It's all kept in the saved map.
    let smoke = smoke_of(&h).unwrap();
    let path = scratch_file("smoke.mappie");
    assert!(h.state_mut().save_to(path.clone()));
    let back = mappie_doc::Document::open(&path).unwrap();
    assert_eq!(back.levels[0].smoke.as_ref(), Some(&smoke));

    // Removing it takes it away, as one step, and the whole map can be
    // covered without painting.
    button(&mut h, "\u{E4A6} Remove smoke");
    assert!(smoke_of(&h).is_none());
    let whole = h
        .get_by_role_and_label(Role::Slider, "Whole map")
        .rect()
        .center();
    click(&mut h, whole, Modifiers::NONE);
    let covered = smoke_of(&h).expect("smoke over the map");
    assert!(covered.everywhere > 0.2 && covered.area.is_blank());
    shot(&mut h, "smoke-whole-map");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert!(smoke_of(&h).is_none());
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(smoke_of(&h).unwrap(), smoke);
}

fn objects_of(h: &Harness<App>) -> Vec<mappie_doc::Object> {
    current_level(h).objects
}

#[test]
fn copy_and_paste_follows_the_mouse_until_clicked() {
    let Some(mut h) = harness() else { return };
    let (obj, at) = clickable_object(&h);
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [obj]);
    let original = objects_of(&h).into_iter().find(|o| o.id == obj.id).unwrap();

    h.event(Event::Copy);
    h.run_steps(2);
    let text = h.state().clip_text.clone().expect("copied");
    assert!(text.contains("mappie_clip"));
    let before = objects_of(&h).len();

    // Somewhere else on the map, then paste: it follows the mouse.
    let (target, screen) = around_middle(&h, Vec2::new(3.0, 2.0));
    h.hover_at(screen);
    h.step();
    h.event(Event::Paste(text));
    h.run_steps(2);
    assert!(h.state().pasting.is_some(), "waits to be put down");
    assert_eq!(objects_of(&h).len(), before, "nothing added yet");
    shot(&mut h, "paste-preview");

    click(&mut h, screen, Modifiers::NONE);
    assert!(h.state().pasting.is_none());
    let objects = objects_of(&h);
    assert_eq!(objects.len(), before + 1);
    let copy = objects.last().unwrap();
    assert_ne!(copy.id, obj.id);
    assert_eq!(copy.texture, original.texture);
    assert!(
        copy.transform.position.distance(target) < 256.0,
        "{:?} landed near {target:?}",
        copy.transform.position
    );
    let pasted = ElementRef {
        kind: Kind::Object,
        id: copy.id,
    };
    assert_eq!(selection(&h), [pasted], "the paste is selected");
    assert_eq!(undo_label(&h).as_deref(), Some("Paste"));

    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(objects_of(&h).len(), before, "one undo takes it away");

    // Esc drops a paste that's following the mouse.
    h.event(Event::Paste(h.state().clip_text.clone().unwrap()));
    h.run_steps(2);
    assert!(h.state().pasting.is_some());
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.state().pasting.is_none());
    assert_eq!(objects_of(&h).len(), before);
}

#[test]
fn paste_in_place_and_cut() {
    let Some(mut h) = harness() else { return };
    let (obj, at) = clickable_object(&h);
    click(&mut h, at, Modifiers::NONE);
    let original = position(&h, obj);
    let before = objects_of(&h).len();

    key(&mut h, Modifiers::COMMAND, Key::C);
    assert!(h.state().clip_text.is_some());
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::V);
    assert!(h.state().pasting.is_none(), "goes straight down");
    let objects = objects_of(&h);
    assert_eq!(objects.len(), before + 1);
    assert_eq!(objects.last().unwrap().transform.position, original);

    // Cutting takes the selection (the copy) away and keeps it to paste.
    let copy = selection(&h);
    assert_eq!(copy.len(), 1);
    h.event(Event::Cut);
    h.run_steps(2);
    assert_eq!(objects_of(&h).len(), before);
    assert!(selection(&h).is_empty());
    assert_eq!(undo_label(&h).as_deref(), Some("Cut"));
}

#[test]
fn a_copy_pastes_into_another_map() {
    let Some(mut h) = harness() else { return };
    let (obj, at) = clickable_object(&h);
    click(&mut h, at, Modifiers::NONE);
    let original = objects_of(&h).into_iter().find(|o| o.id == obj.id).unwrap();
    h.event(Event::Copy);
    h.run_steps(2);
    let text = h.state().clip_text.clone().unwrap();

    let other = root().join("samples/Dune Reavers Hideout.dungeondraft_map");
    if !other.exists() {
        return;
    }
    h.state_mut().open(&other);
    h.run_steps(3);
    let before = objects_of(&h).len();
    // With the mouse off the map, it goes where it was copied from.
    h.hover_at(Pos2::new(5.0, 450.0));
    h.step();
    h.event(Event::Paste(text));
    h.run_steps(2);
    assert!(h.state().pasting.is_none());
    let objects = objects_of(&h);
    assert_eq!(objects.len(), before + 1);
    let copy = objects.last().unwrap();
    assert_eq!(copy.texture, original.texture);
    assert_eq!(copy.transform.position, original.transform.position);

    // Text that isn't a Mappie copy is ignored.
    h.event(Event::Paste("just some words".into()));
    h.run_steps(2);
    assert_eq!(objects_of(&h).len(), before + 1);
}

#[test]
fn a_paste_asks_for_the_packs_it_needs() {
    let Some(mut h) = bare_app() else { return };
    let samples = root().join("samples");
    if !samples.exists() {
        return;
    }
    h.state_mut().add_pack_sources(vec![samples]);
    wait_for_packs(&mut h);
    let (pack_id, pack_name) = {
        let p = &h.state().packs_available[0];
        (p.id.clone(), p.name.clone())
    };
    h.state_mut()
        .show_document(mappie_doc::Document::new(10, 10), None, Vec::new());
    h.run_steps(2);

    let object = |pack: &str| mappie_doc::Object {
        in_water: false,
        wiggle: 0.0,
        glow: Default::default(),
        id: 1,
        transform: mappie_doc::Transform {
            position: Vec2::splat(512.0),
            ..Default::default()
        },
        mirror: false,
        texture: format!("res://packs/{pack}/textures/objects/thing.png"),
        layer: 100,
        shadow: true,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
    };
    let pack_ref = |id: &str, name: &str| mappie_doc::PackRef {
        id: id.to_owned(),
        name: name.to_owned(),
        version: String::new(),
        author: String::new(),
    };
    let clip = mappie_doc::clip::Clip {
        mappie_clip: 1,
        anchor: Vec2::splat(512.0),
        cell_size: 256.0,
        packs: vec![
            pack_ref(&pack_id, &pack_name),
            pack_ref("NOWHERE", "Long Lost Pack"),
        ],
        layers: Vec::new(),
        elements: mappie_doc::clip::Elements {
            objects: vec![object(&pack_id), object("NOWHERE")],
            ..Default::default()
        },
    };
    h.state_mut()
        .paste_text(&clip.to_json(), crate::place::PasteMode::InPlace);
    h.run_steps(3);
    assert_eq!(objects_of(&h).len(), 2, "pasted anyway");
    assert!(h.query_by_label("Turn on the pack it needs?").is_some());
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.contains("Long Lost Pack"), "{notice}");
    shot(&mut h, "paste-packs");
    button(&mut h, "Turn On");
    wait_for_packs(&mut h);
    assert_eq!(h.state().settings.turned_on, [pack_id]);
}

#[test]
fn a_prefab_is_saved_found_and_placed_again_and_again() {
    let Some(mut h) = harness() else { return };
    let library = scratch_file("prefabs");
    let _ = std::fs::remove_dir_all(&library);
    h.state_mut().settings.prefab_folder = Some(library.clone());
    h.state_mut().scan_prefabs();
    wait_until(&mut h, |app| {
        app.prefab_job.is_none() && app.prefab_library.is_some()
    });
    assert!(
        h.state()
            .prefab_library
            .as_ref()
            .unwrap()
            .entries
            .is_empty()
    );

    // Two objects near each other.
    let (first, _) = clickable_object(&h);
    let at = position(&h, first);
    let level = current_level(&h);
    let second = level
        .objects
        .iter()
        .filter(|o| o.id != first.id)
        .min_by(|a, b| {
            let d = |o: &mappie_doc::Object| o.transform.position.distance(at);
            d(a).total_cmp(&d(b))
        })
        .unwrap();
    let second = ElementRef {
        kind: Kind::Object,
        id: second.id,
    };
    h.state_mut().doc.as_mut().unwrap().selection = [first, second].into_iter().collect();
    h.run_steps(2);

    h.state_mut().open_save_prefab();
    h.run_steps(2);
    assert!(h.query_by_label("Save as Prefab").is_some());
    {
        let dialog = h.state_mut().save_prefab.as_mut().unwrap();
        dialog.name = "Two Things".into();
        dialog.folder = "Furniture/ Test ".into();
    }
    h.run_steps(2);
    shot(&mut h, "save-prefab");
    button(&mut h, "Save");
    assert!(h.state().save_prefab.is_none());
    let file = library.join("Furniture/Test/Two Things.mappie_prefab");
    let prefab =
        mappie_doc::clip::Prefab::from_json(&std::fs::read(&file).expect("saved")).unwrap();
    assert_eq!(prefab.name, "Two Things");
    assert_eq!(prefab.clip.elements.objects.len(), 2);
    assert!(!prefab.clip.packs.is_empty(), "notes the packs it needs");

    // Its picture is see-through around the pieces.
    let picture = image::load_from_memory(&prefab.thumbnail)
        .expect("a picture")
        .to_rgba8();
    assert!(picture.width().max(picture.height()) == 256);
    assert_eq!(picture.get_pixel(0, 0).0[3], 0, "a clear corner");
    assert!(picture.pixels().any(|p| p.0[3] == 255), "something solid");
    if let Ok(dir) = std::env::var("MAPPIE_SHOT_DIR") {
        picture
            .save(Path::new(&dir).join("prefab-picture.png"))
            .unwrap();
    }

    wait_until(&mut h, |app| {
        app.prefab_job.is_none()
            && app
                .prefab_library
                .as_ref()
                .is_some_and(|l| l.entries.len() == 1)
    });

    // The prefab tool finds it by what's in it.
    key(&mut h, Modifiers::NONE, Key::K);
    assert_eq!(h.state().tool, crate::app::Tool::Prefab);
    h.run_steps(3);
    shot(&mut h, "prefab-tool");
    h.get_by_role_and_label(Role::Button, "Two Things").click();
    h.run_steps(3);
    assert_eq!(h.state().prefabs.chosen.as_deref(), Some(file.as_path()));

    let before = objects_of(&h).len();
    // Close enough to see the preview.
    h.state_mut().viewport.zoom_by(4.0);
    h.run_steps(2);
    let (_, a) = around_middle(&h, Vec2::new(-3.0, 3.0));
    let (_, b) = around_middle(&h, Vec2::new(3.0, 3.0));
    h.hover_at(a);
    // Its pictures load in the background.
    for _ in 0..30 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    shot(&mut h, "prefab-preview");
    click(&mut h, a, Modifiers::NONE);
    click(&mut h, b, Modifiers::NONE);
    let objects = objects_of(&h);
    assert_eq!(objects.len(), before + 4, "placed twice");
    assert_eq!(selection(&h).len(), 2, "the last one placed is selected");
    assert_eq!(undo_label(&h).as_deref(), Some("Place prefab"));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(objects_of(&h).len(), before + 2);

    // Renamed, it's still the one chosen.
    h.state_mut()
        .prefab_action(crate::prefabs::Action::Rename(file.clone(), "Pair".into()));
    let renamed = library.join("Furniture/Test/Pair.mappie_prefab");
    assert!(renamed.exists() && !file.exists());
    assert_eq!(h.state().prefabs.chosen.as_deref(), Some(renamed.as_path()));
    h.state_mut()
        .prefab_action(crate::prefabs::Action::Delete(renamed.clone()));
    assert!(!renamed.exists());
    assert!(h.state().prefabs.chosen.is_none());
}

#[test]
fn a_room_with_a_light_is_a_lit_prefab_that_stays_a_room() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let library = scratch_file("prefabs-room");
    let _ = std::fs::remove_dir_all(&library);
    h.state_mut().settings.prefab_folder = Some(library.clone());
    h.state_mut().scan_prefabs();

    let level = current_level(&h);
    let room = level
        .tiles
        .iter()
        .find(|t| t.wall.is_some())
        .expect("a room");
    if level.lights.is_empty() {
        let light = mappie_doc::Light {
            id: 999_999,
            position: room.outline[0] + Vec2::splat(300.0),
            rotation: 0.0,
            range: 4.0,
            intensity: 1.0,
            color: mappie_doc::Color::WHITE,
            texture: "res://textures/lights/point.png".into(),
            shadows: true,
            height: Default::default(),
        };
        let app = h.state_mut();
        let level = app.level;
        app.doc.as_mut().unwrap().doc.levels[level]
            .lights
            .push(light);
    }
    let level = current_level(&h);
    let room = level.tiles.iter().find(|t| t.wall.is_some()).unwrap();
    let wall = room.wall.unwrap();
    let doors = level
        .portals
        .iter()
        .filter(|p| p.wall.is_some_and(|at| at.wall == wall))
        .count();
    let light = &level.lights[0];
    let picked = [
        ElementRef {
            kind: Kind::Tiles,
            id: room.id,
        },
        ElementRef {
            kind: Kind::Light,
            id: light.id,
        },
    ];
    h.state_mut().doc.as_mut().unwrap().selection = picked.into_iter().collect();
    h.state_mut().open_save_prefab();
    h.run_steps(2);
    h.state_mut().save_prefab.as_mut().unwrap().name = "Lit room".into();
    button(&mut h, "Save");
    let file = library.join("Lit room.mappie_prefab");
    let prefab = mappie_doc::clip::Prefab::from_json(&std::fs::read(&file).unwrap()).unwrap();
    let elements = &prefab.clip.elements;
    assert_eq!(elements.tiles.len(), 1);
    assert_eq!(elements.walls.len(), 1, "the room's wall comes along");
    assert_eq!(elements.portals.len(), doors, "and the wall's doors");
    let picture = image::load_from_memory(&prefab.thumbnail)
        .unwrap()
        .to_rgba8();
    assert!(picture.pixels().all(|p| p.0[3] == 255), "lit, so solid");
    if let Ok(dir) = std::env::var("MAPPIE_SHOT_DIR") {
        picture
            .save(Path::new(&dir).join("prefab-room.png"))
            .unwrap();
    }

    // On a new map, it's still a room with its doors in its wall.
    h.state_mut()
        .show_document(mappie_doc::Document::new(40, 30), None, Vec::new());
    h.run_steps(2);
    wait_until(&mut h, |app| {
        app.prefab_job.is_none()
            && app
                .prefab_library
                .as_ref()
                .is_some_and(|l| l.entries.len() == 1)
    });
    h.state_mut().set_tool(crate::app::Tool::Prefab);
    h.state_mut()
        .prefab_action(crate::prefabs::Action::Chose(file.clone()));
    h.run_steps(2);
    let (_, at) = around_middle(&h, Vec2::ZERO);
    click(&mut h, at, Modifiers::NONE);
    let level = current_level(&h);
    assert_eq!(level.tiles.len(), 1);
    assert_eq!(level.walls.len(), 1);
    assert_eq!(level.lights.len(), 1);
    assert_eq!(level.portals.len(), doors);
    let wall = level.walls[0].id;
    assert_eq!(level.tiles[0].wall, Some(wall));
    let kinds: Vec<Kind> = selection(&h).iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        [Kind::Tiles, Kind::Light],
        "the wall and doors go along"
    );
    assert!(level.portals.iter().all(|p| p.wall.unwrap().wall == wall));
    // Floors snap to whole cells, so the tiles stay on the grid.
    let cell = 256.0;
    let origin = level.tiles[0].origin - prefab.clip.elements.tiles[0].origin;
    assert_eq!((origin / cell).round() * cell, origin);
    shot(&mut h, "prefab-room-placed");
}

#[test]
fn heights_are_set_on_what_blocks_light_and_on_lights() {
    use mappie_doc::Height;

    let Some(mut h) = harness() else { return };
    // A small dark map, a light, and a crate two cells to its right that
    // blocks nothing yet.
    let crate_art = current_level(&h)
        .objects
        .iter()
        .find(|o| o.texture.contains("Crate"))
        .expect("a crate")
        .texture
        .clone();
    let mut doc = mappie_doc::Document::new(12, 8);
    let cell = doc.grid.cell_size;
    let (object, light) = (1, 2);
    doc.next_id = 3;
    let level = &mut doc.levels[0];
    level.terrain = Some(mappie_doc::Terrain::new(
        &doc.grid,
        vec![Some(crate::terrain::STARTING_TEXTURES[1].to_owned())],
    ));
    level.ambient_light = mappie_doc::Color::rgba(40, 40, 50, 255);
    level.objects.push(mappie_doc::Object {
        in_water: false,
        wiggle: 0.0,
        glow: Default::default(),
        id: object,
        transform: mappie_doc::Transform {
            position: Vec2::new(5.0, 4.0) * cell,
            ..Default::default()
        },
        mirror: false,
        texture: crate_art,
        layer: 100,
        shadow: true,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
    });
    level.lights.push(mappie_doc::Light {
        id: light,
        position: Vec2::new(3.0, 4.0) * cell,
        rotation: 0.0,
        range: 9.0,
        intensity: 1.0,
        color: mappie_doc::Color::rgba(0xff, 0xad, 0x58, 0xff),
        texture: "res://textures/lights/point.png".to_owned(),
        shadows: true,
        height: None,
    });
    h.state_mut().show_document(doc, None, Vec::new());
    h.run_steps(3);
    let object_of = |h: &Harness<App>| {
        let level = current_level(h);
        level.objects.into_iter().find(|o| o.id == object).unwrap()
    };
    let light_of = |h: &Harness<App>| {
        let level = current_level(h);
        level.lights.into_iter().find(|l| l.id == light).unwrap()
    };
    let undo_label = |h: &Harness<App>| {
        let label = h.state().doc.as_ref().unwrap().history.undo_label();
        label.map(str::to_owned)
    };
    let select = |h: &mut Harness<App>, r: ElementRef| {
        h.state_mut().doc.as_mut().unwrap().selection = [r].into_iter().collect();
        h.run_steps(2);
    };
    select(
        &mut h,
        ElementRef {
            kind: Kind::Object,
            id: object,
        },
    );

    // Until it blocks light, it has no height to set.
    assert!(h.query_by_label("Height").is_none(), "folded away");
    fold(&mut h, crate::inspector::BLOCKING);
    let height = h.get_by_role_and_label(Role::SpinButton, "Height");
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&height).is_disabled());
    h.get_by_role_and_label(Role::ComboBox, "Blocks").click();
    h.run_steps(2);
    h.get_by_label("Light and vision").click();
    h.run_steps(3);
    assert_eq!(object_of(&h).blocks, Blocks::LightAndVision);
    assert_eq!(object_of(&h).height, Height::Full);
    // As tall as the walls until it's changed.
    let spin = h.get_by_role_and_label(Role::SpinButton, "Height");
    assert_eq!(spin.value().as_deref(), Some("Full"));
    assert!(h.query_by_label("Full").is_none());
    shot(&mut h, "height-full");

    // Lower, its shadow ends.
    h.get_by_role_and_label(Role::SpinButton, "Height")
        .set_value_accesskit(0.75);
    h.run_steps(3);
    assert_eq!(object_of(&h).height, Height::Cells(0.75));
    assert_eq!(
        undo_label(&h).as_deref(),
        Some(crate::inspector::HEIGHT_UNDO)
    );
    shot(&mut h, "height-half");
    // Close up on where its shadow ends.
    {
        let viewport = &mut h.state_mut().viewport;
        viewport.zoom_by(3.0);
        viewport.camera.center = Vec2::new(6.5, 4.0) * cell;
    }
    h.run_steps(2);
    shot(&mut h, "height-half-close");

    // A light hangs at the map's height until it's given its own.
    select(
        &mut h,
        ElementRef {
            kind: Kind::Light,
            id: light,
        },
    );
    assert_eq!(light_of(&h).height, None);
    assert!(h.query_by_label("Height").is_none(), "folded away");
    fold(&mut h, crate::inspector::SHADOWS);
    assert!(h.query_by_label("Reset").is_none());
    let spin = h.get_by_role_and_label(Role::SpinButton, "Height");
    assert_eq!(spin.value().as_deref(), Some("1.50 cells"));
    spin.set_value_accesskit(3.0);
    h.run_steps(3);
    assert_eq!(light_of(&h).height, Some(3.0));
    assert_eq!(
        undo_label(&h).as_deref(),
        Some(crate::inspector::LIGHT_HEIGHT_UNDO)
    );
    shot(&mut h, "height-half-high-light");
    h.get_by_label("Reset").click();
    h.run_steps(2);
    assert_eq!(light_of(&h).height, None);

    // The map's light height is on the Global page.
    h.get_by_label("Global").click();
    h.run_steps(2);
    fold(&mut h, "Heights");
    h.get_by_role_and_label(Role::Slider, "Light height")
        .set_value_accesskit(2.0);
    h.run_steps(3);
    assert_eq!(
        h.state().doc.as_ref().unwrap().doc.lighting.light_height,
        2.0
    );
    shot(&mut h, "height-half-map-light-2");

    // Undo goes back through each.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(light_of(&h).height, Some(3.0));
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(light_of(&h).height, None);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(object_of(&h).height, Height::Full);

    // Taller than the walls, then back to full with the button.
    h.get_by_label("Properties").click();
    h.run_steps(2);
    select(
        &mut h,
        ElementRef {
            kind: Kind::Object,
            id: object,
        },
    );
    h.get_by_role_and_label(Role::SpinButton, "Height")
        .set_value_accesskit(4.0);
    h.run_steps(3);
    assert_eq!(object_of(&h).height, Height::Cells(4.0));
    h.get_by_label("Full").click();
    h.run_steps(3);
    assert_eq!(object_of(&h).height, Height::Full);
    assert_eq!(
        undo_label(&h).as_deref(),
        Some(crate::inspector::HEIGHT_UNDO)
    );
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(object_of(&h).height, Height::Cells(4.0));
}

#[test]
fn the_sun_is_set_on_the_global_page() {
    let Some(mut h) = harness() else { return };
    // A small map with a walled room and crates outside, in daylight shade.
    let outpost = current_level(&h);
    let crate_art = outpost
        .objects
        .iter()
        .find(|o| o.texture.contains("Crate"))
        .expect("a crate")
        .texture
        .clone();
    let mut wall = outpost.walls[0].clone();
    let mut doc = mappie_doc::Document::new(14, 10);
    let cell = doc.grid.cell_size;
    let level = &mut doc.levels[0];
    level.terrain = Some(mappie_doc::Terrain::new(
        &doc.grid,
        vec![Some(crate::terrain::STARTING_TEXTURES[1].to_owned())],
    ));
    level.ambient_light = mappie_doc::Color::rgba(110, 118, 140, 255);
    wall.id = 1;
    wall.closed = true;
    wall.points = [(3.0, 3.0), (7.0, 3.0), (7.0, 7.0), (3.0, 7.0)]
        .map(|(x, y)| Vec2::new(x, y) * cell)
        .to_vec();
    level.walls = vec![wall];
    level.portals.clear();
    for (i, x) in [9.5_f32, 11.0].into_iter().enumerate() {
        level.objects.push(mappie_doc::Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id: 2 + i as u64,
            transform: mappie_doc::Transform {
                position: Vec2::new(x, 5.0) * cell,
                ..Default::default()
            },
            mirror: false,
            texture: crate_art.clone(),
            layer: 100,
            shadow: true,
            blocks: if i == 0 {
                Blocks::LightAndVision
            } else {
                Blocks::None
            },
            custom_color: None,
            height: mappie_doc::Height::Cells(0.75),
        });
    }
    doc.next_id = 4;
    h.state_mut().show_document(doc, None, Vec::new());
    h.run_steps(3);
    let sun = |h: &Harness<App>| current_level(h).sun;
    h.get_by_label("Global").click();
    h.run_steps(2);
    for group in ["Heights", "Sun and moon", "Sky light"] {
        fold(&mut h, group);
    }
    assert!(!sun(&h).enabled);
    shot(&mut h, "sun-off");

    h.get_by_label("Sun or moon on").click();
    h.run_steps(3);
    assert!(sun(&h).enabled);
    assert!(h.state().doc.as_ref().unwrap().settings_changed);
    shot(&mut h, "sun-on");

    // From the east, lower: shadows fall west, longer.
    h.get_by_role_and_label(Role::SpinButton, "Direction")
        .set_value_accesskit(90.0);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Slider, "Angle")
        .set_value_accesskit(25.0);
    h.run_steps(3);
    assert_eq!((sun(&h).direction, sun(&h).angle), (90.0, 25.0));
    shot(&mut h, "sun-east-low");

    h.get_by_role_and_label(Role::Slider, "Intensity")
        .set_value_accesskit(0.6);
    h.get_by_role_and_label(Role::Slider, "Wall height")
        .set_value_accesskit(4.0);
    h.run_steps(3);
    assert_eq!(sun(&h).intensity, 0.6);
    assert_eq!(
        h.state().doc.as_ref().unwrap().doc.lighting.wall_height,
        4.0
    );
    shot(&mut h, "sun-east-low-tall-walls");

    // Sky light is set apart from the sun.
    h.get_by_role_and_label(Role::Slider, "Sky light")
        .set_value_accesskit(0.4);
    h.run_steps(3);
    assert_eq!(current_level(&h).sky.intensity, 0.4);
    shot(&mut h, "sky-light");

    // With the map's lighting off there's no sun to set.
    h.get_by_label("Lighting on").click();
    h.run_steps(2);
    let toggle = h.get_by_label("Sun or moon on");
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&toggle).is_disabled());
}

#[test]
fn groups_on_the_global_page_fold_away_and_stay_that_way() {
    let Some(mut h) = harness() else { return };
    let exposure = |h: &Harness<App>| {
        h.query_by_role_and_label(Role::Slider, "Exposure")
            .is_some()
    };
    h.get_by_label("Global").click();
    h.run_steps(2);
    // Only the first few settings show to begin with.
    assert!(h.query_by_label("Lighting on").is_some());
    assert!(h.query_by_label("Bounce").is_none());
    assert!(!exposure(&h));
    shot(&mut h, "global-folded");

    fold(&mut h, "Look");
    assert!(exposure(&h));
    fold(&mut h, "Lighting");
    assert!(h.query_by_label("Lighting on").is_none());
    assert_eq!(
        h.state().settings.groups,
        [("Look".to_owned(), true), ("Lighting".to_owned(), false)].into()
    );
    shot(&mut h, "global-look-open");

    // Another page and back, and they're as they were left.
    h.get_by_label("Properties").click();
    h.run_steps(2);
    h.get_by_label("Global").click();
    h.run_steps(2);
    assert!(exposure(&h));
    assert!(h.query_by_label("Lighting on").is_none());

    // What was kept last time opens them the same way.
    crate::theme::set_fold(&h.ctx, "Bounced light", true);
    h.run_steps(3);
    assert!(h.query_by_label("Bounce").is_some());
    shot(&mut h, "global-bounce-open");
}

#[test]
fn water_effects_are_set_on_the_global_page() {
    let Some(mut h) = harness() else { return };
    let effects = |h: &Harness<App>| h.state().doc.as_ref().unwrap().doc.water_effects;
    h.get_by_label("Global").click();
    h.run_steps(2);
    fold(&mut h, "Water effects");
    assert_eq!(effects(&h), mappie_doc::WaterEffects::default());
    for (name, value) in [
        ("Refraction", 0.8),
        ("Caustic size", 2.0),
        ("Caustics", 0.0),
        ("Glints", 0.25),
    ] {
        h.get_by_role_and_label(Role::Slider, name)
            .set_value_accesskit(value);
        h.run_steps(3);
    }
    let set = mappie_doc::WaterEffects {
        refraction: 0.8,
        caustics: 0.0,
        caustic_size: 2.0,
        glints: 0.25,
    };
    assert_eq!(effects(&h), set);
    assert!(h.state().doc.as_ref().unwrap().settings_changed);
    // Without caustics there's no size to set.
    let size = h.get_by_role_and_label(Role::Slider, "Caustic size");
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&size).is_disabled());
    shot(&mut h, "water-effects");
}

#[test]
fn the_look_and_clouds_are_set_on_the_global_page() {
    let Some(mut h) = harness() else { return };
    let look = |h: &Harness<App>| current_level(h).look;
    h.get_by_label("Global").click();
    h.run_steps(2);
    // Folding Levels away makes room for the rest.
    for group in [crate::levels::LEVELS, "Look", "Bloom"] {
        fold(&mut h, group);
    }
    assert!(look(&h).is_default());

    h.get_by_role_and_label(Role::Slider, "Exposure")
        .set_value_accesskit(0.5);
    h.run_steps(3);
    assert_eq!(look(&h).exposure, 0.5);
    assert!(h.state().doc.as_ref().unwrap().settings_changed);
    shot(&mut h, "look-exposure");

    // Bloom's size and threshold wait for some bloom.
    let size = h.get_by_role_and_label(Role::Slider, "Bloom size");
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&size).is_disabled());
    h.get_by_role_and_label(Role::Slider, "Bloom")
        .set_value_accesskit(0.6);
    h.run_steps(3);
    assert_eq!(look(&h).bloom, 0.6);
    let size = h.get_by_role_and_label(Role::Slider, "Bloom size");
    assert!(!egui_kittest::kittest::NodeT::accesskit_node(&size).is_disabled());
    shot(&mut h, "look-bloom");

    // A preset sets everything at once.
    h.get_by_role_and_label(Role::ComboBox, "Preset").click();
    h.run_steps(2);
    h.get_by_label("Warm interior").click();
    h.run_steps(3);
    assert_eq!(look(&h), mappie_doc::look::Preset::Warm.look());
    shot(&mut h, "look-warm");

    // Clouds come with the sun.
    for group in ["Sun and moon", "Clouds"] {
        fold(&mut h, group);
    }
    let clouds = h.get_by_role_and_label(Role::Slider, "Clouds");
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&clouds).is_disabled());
    h.get_by_label("Sun or moon on").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Slider, "Clouds")
        .set_value_accesskit(0.5);
    h.run_steps(3);
    assert_eq!(current_level(&h).sun.clouds, 0.5);
    // They can be thinned out, moved and scattered afresh.
    h.get_by_role_and_label(Role::Slider, "Gaps")
        .set_value_accesskit(0.6);
    h.run_steps(3);
    assert_eq!(current_level(&h).sun.cloud_gaps, 0.6);
    for (name, value) in [("Seed", 123456.0), ("Offset X", 3.0), ("Offset Y", -2.5)] {
        h.get_by_role_and_label(Role::SpinButton, name)
            .set_value_accesskit(value);
        h.run_steps(3);
    }
    let sun = current_level(&h).sun;
    assert_eq!(sun.cloud_seed, 123456);
    assert_eq!(sun.cloud_offset, glam::Vec2::new(3.0, -2.5));
    shot(&mut h, "look-clouds");
    h.get_by_label("New clouds").click();
    h.run_steps(3);
    assert!(current_level(&h).sun.cloud_seed <= 9999);

    // They drift with the wind, and the map keeps moving only when asked to.
    h.get_by_role_and_label(Role::SpinButton, "Blows to")
        .set_value_accesskit(200.0);
    h.run_steps(3);
    assert_eq!(current_level(&h).sun.cloud_wind, 200.0);
    h.state_mut().settings.moving_water = true;
    h.run_steps(3);
    assert_eq!(h.state().view.time, 0.0, "still until they drift");
    h.get_by_role_and_label(Role::Slider, "Drift")
        .set_value_accesskit(1.5);
    h.run_steps(3);
    assert_eq!(current_level(&h).sun.cloud_drift, 1.5);
    assert!(h.state().view.time > 0.0, "drifting");
    h.state_mut().settings.moving_water = false;
    h.run_steps(2);
    assert_eq!(h.state().view.time, 0.0, "still unless asked");

    // With the map's lighting off there's no look to set.
    h.get_by_label("Lighting on").click();
    h.run_steps(2);
    let exposure = h.get_by_role_and_label(Role::Slider, "Exposure");
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&exposure).is_disabled());
}

/// Writes a 256 by 16 strip that turns colours to grey, darker by `dim`.
fn grey_lut(name: &str, dim: f32) -> PathBuf {
    let strip = image::RgbImage::from_fn(256, 16, |x, y| {
        let [r, g, b] = [x % 16, y, x / 16].map(|s| s as f32 * 17.0);
        image::Rgb([((0.3 * r + 0.6 * g + 0.1 * b) * dim) as u8; 3])
    });
    let path = scratch_file(name);
    strip.save(&path).unwrap();
    path
}

#[test]
fn luts_are_added_chosen_and_saved_with_the_map() {
    let Some(mut h) = harness() else { return };
    let look = |h: &Harness<App>| current_level(h).look;
    let names = |h: &Harness<App>| -> Vec<String> {
        let luts = &h.state().doc.as_ref().unwrap().doc.luts;
        luts.iter().map(|l| l.name.clone()).collect()
    };
    h.get_by_label("Global").click();
    h.run_steps(2);
    for group in [crate::levels::LEVELS, "Look"] {
        fold(&mut h, group);
    }
    let disabled = |h: &Harness<App>, role, name: &str| {
        let node = h.get_by_role_and_label(role, name);
        egui_kittest::kittest::NodeT::accesskit_node(&node).is_disabled()
    };
    assert!(disabled(&h, Role::Slider, "LUT strength"));
    assert!(disabled(&h, Role::Button, "Remove LUT"));
    shot(&mut h, "lut-none");

    // Adding one uses it.
    h.state_mut()
        .add_lut(&grey_lut("A film look with a long name.png", 1.0));
    h.run_steps(3);
    let film = look(&h).lut.expect("it's in use");
    assert!(h.state().doc.as_ref().unwrap().settings_changed);
    h.state_mut().add_lut(&grey_lut("Dim.png", 0.5));
    h.run_steps(3);
    assert_eq!(names(&h), ["A film look with a long name", "Dim"]);
    assert_ne!(look(&h).lut, Some(film));
    shot(&mut h, "lut-dim");
    h.get_by_role_and_label(Role::ComboBox, "LUT").click();
    h.run_steps(2);
    shot(&mut h, "lut-choosing");
    h.get_by_label("A film look with a long name").click();
    h.run_steps(3);
    assert_eq!(look(&h).lut, Some(film));
    h.get_by_role_and_label(Role::Slider, "LUT strength")
        .set_value_accesskit(0.75);
    h.run_steps(3);
    assert_eq!(look(&h).lut_strength, 0.75);
    shot(&mut h, "lut-film");

    // Presets leave it alone.
    h.get_by_role_and_label(Role::ComboBox, "Preset").click();
    h.run_steps(2);
    h.get_by_label("Cold crypt").click();
    h.run_steps(3);
    assert_eq!(look(&h).warmth, -0.35);
    assert_eq!((look(&h).lut, look(&h).lut_strength), (Some(film), 0.75));

    // The map's file has them, so the pictures aren't needed again.
    let path = scratch_file("luts.mappie");
    assert!(h.state_mut().save_to(path.clone()));
    let back = mappie_doc::Document::open(&path).unwrap();
    assert_eq!(back.luts, h.state().doc.as_ref().unwrap().doc.luts);
    assert_eq!(back.levels[h.state().level].look, look(&h));

    h.get_by_role_and_label(Role::Button, "Remove LUT").click();
    h.run_steps(3);
    assert_eq!(look(&h).lut, None);
    assert_eq!(names(&h), ["Dim"]);
    assert!(h.state().doc.as_ref().unwrap().settings_changed);

    // A picture that isn't one is turned down.
    let path = scratch_file("not a lut.png");
    image::RgbImage::new(30, 20).save(&path).unwrap();
    h.state_mut().add_lut(&path);
    let error = h.state_mut().error.take().unwrap();
    assert!(error.contains("30 × 20"), "{error}");
    assert_eq!(names(&h), ["Dim"]);
}

#[test]
fn glow_is_set_on_objects_and_terrain_textures() {
    let Some(mut h) = harness() else { return };
    let embers = "res://packs/FA35OB02/textures/objects/Lightsources/Bonfire_Pyres/\
                  Bonfire_Pyre_Wood_Embers_C1_2x2.webp";
    if !h.state().assets.contains(embers) {
        eprintln!("ember art missing; skipping");
        return;
    }
    // A dark map with a dying bonfire.
    let mut doc = mappie_doc::Document::new(10, 8);
    let cell = doc.grid.cell_size;
    let ground = crate::terrain::STARTING_TEXTURES[1];
    doc.next_id = 2;
    let level = &mut doc.levels[0];
    level.terrain = Some(mappie_doc::Terrain::new(
        &doc.grid,
        vec![Some(ground.to_owned())],
    ));
    level.ambient_light = mappie_doc::Color::rgba(20, 20, 28, 255);
    level.objects.push(mappie_doc::Object {
        in_water: false,
        wiggle: 0.0,
        id: 1,
        transform: mappie_doc::Transform {
            position: Vec2::new(5.0, 4.0) * cell,
            ..Default::default()
        },
        mirror: false,
        texture: embers.to_owned(),
        layer: 100,
        shadow: false,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
        glow: None,
    });
    h.state_mut().show_document(doc, None, Vec::new());
    h.run_steps(3);
    let undo_label = |h: &Harness<App>| {
        let label = h.state().doc.as_ref().unwrap().history.undo_label();
        label.map(str::to_owned)
    };
    let glow = |h: &Harness<App>| current_level(h).objects[0].glow;
    h.state_mut().doc.as_mut().unwrap().selection = [ElementRef {
        kind: Kind::Object,
        id: 1,
    }]
    .into_iter()
    .collect();
    h.run_steps(2);
    shot(&mut h, "glow-off");

    // Turned on, it glows in the embers' orange.
    assert!(h.query_by_role_and_label(Role::CheckBox, "Glow").is_none());
    fold(&mut h, crate::inspector::GLOW);
    assert!(h.query_by_label("Brightness").is_none());
    h.get_by_role_and_label(Role::CheckBox, "Glow").click();
    h.run_steps(3);
    let g = glow(&h).expect("glowing");
    let c = g.color;
    assert!(c.r > c.g && c.g > c.b && c.r > 150, "{c:?}");
    assert_eq!(
        (g.strength, g.matching),
        (1.0, mappie_doc::Glow::DEFAULT_MATCH)
    );
    assert_eq!(undo_label(&h).as_deref(), Some("Turn glow on"));
    shot(&mut h, "glow-on");

    h.get_by_role_and_label(Role::Slider, "Brightness")
        .set_value_accesskit(3.0);
    h.run_steps(3);
    assert_eq!(glow(&h).unwrap().strength, 3.0);
    assert_eq!(undo_label(&h).as_deref(), Some("Edit glow brightness"));
    shot(&mut h, "glow-brighter");
    h.get_by_role_and_label(Role::Slider, "Glow match")
        .set_value_accesskit(1.0);
    h.run_steps(3);
    assert_eq!(glow(&h).unwrap().matching, 1.0);
    shot(&mut h, "glow-all");

    // Undo goes back through each, to no glow.
    for _ in 0..3 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    h.run_steps(2);
    assert_eq!(glow(&h), None);

    // A terrain texture glows wherever it's painted.
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    h.state_mut().set_tool(crate::app::Tool::Terrain);
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::CheckBox, "Glow").is_none());
    fold(&mut h, crate::terrain::LAYER_GLOW);
    assert!(
        h.query_by_label("Wherever layer 1's texture is painted.")
            .is_some()
    );
    h.get_by_role_and_label(Role::CheckBox, "Glow").click();
    h.run_steps(3);
    let terrain = current_level(&h).terrain.unwrap();
    assert!(terrain.glow.contains_key(ground), "{:?}", terrain.glow);
    assert_eq!(undo_label(&h).as_deref(), Some("Turn glow on"));
    h.get_by_role_and_label(Role::Slider, "Brightness")
        .set_value_accesskit(0.5);
    h.run_steps(3);
    let terrain = current_level(&h).terrain.unwrap();
    assert_eq!(terrain.glow[ground].strength, 0.5);
    shot(&mut h, "glow-terrain");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    assert!(current_level(&h).terrain.unwrap().glow.is_empty());
}

#[test]
fn asset_cells_show_up_close_and_resize() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    h.state_mut()
        .objects
        .browser
        .set_query("barrel wood light water clear a1");
    h.run_steps(2);
    let app = h.state_mut();
    let catalog = app.catalog.as_ref().unwrap();
    let barrel = &catalog.assets[app.objects.browser.matches(catalog)[0] as usize];
    let (barrel, name) = (barrel.path.clone(), barrel.name.clone());
    let cell = h.get_by_role_and_label(Role::Button, &name).rect();
    let up_close = |h: &Harness<App>| h.query_by_label_contains(" cells").map(|n| n.rect());

    // Passing over a cell shows nothing; resting on it shows it up close,
    // beside the column, with how big it is on the map.
    h.hover_at(cell.center());
    h.run_steps(3);
    assert!(up_close(&h).is_none());
    wait_until(&mut h, |app| {
        app.thumbs.peek(&barrel, Form::Thumb).is_some()
    });
    h.run_steps(20);
    let shown = up_close(&h).expect("shown up close");
    assert!(shown.left() > cell.right(), "{shown:?} beside {cell:?}");
    let said =
        egui_kittest::kittest::NodeT::accesskit_node(&h.query_by_label_contains(" cells").unwrap())
            .value();
    // The barrel's texture is a cell across; the barrel in it is less.
    assert_eq!(said.as_deref(), Some("0.8 × 0.8 cells"));
    shot(&mut h, "peek-hover");

    // Leaving the grid puts it away.
    let map = map_rect(&h).center();
    h.hover_at(map);
    h.run_steps(3);
    assert!(up_close(&h).is_none());

    // Holding Space on the cell with the keyboard shows it at once, and
    // doesn't choose it.
    h.get_by_role_and_label(Role::Button, &name).focus();
    h.run_steps(2);
    h.key_down(Key::Space);
    h.run_steps(2);
    assert!(up_close(&h).is_some());
    assert_eq!(h.state().objects.chosen, None);
    h.key_up(Key::Space);
    h.run_steps(2);
    assert!(up_close(&h).is_none());

    // Ctrl+scroll over the grid makes the cells bigger, kept for next time.
    wheel(&mut h, cell.center(), Modifiers::COMMAND, 2.0);
    // The wheel turns smoothly, over a few frames.
    h.run_steps(20);
    let size = crate::browser::cell_size(&h.ctx);
    assert!(size > crate::browser::CELL, "{size}");
    assert_eq!(h.state().settings.cell_size, Some(size));
    let bigger = h.get_by_role_and_label(Role::Button, &name).rect();
    assert!((bigger.width() - size).abs() < 0.5, "{bigger:?}");
    h.hover_at(map);
    h.run_steps(3);
    shot(&mut h, "peek-bigger-cells");
}

/// Lets `seconds` go by with nobody touching anything, drawing only when the
/// app asked to, as its window does.
fn leave_alone(h: &mut Harness<App>, seconds: f64) {
    let mut now = h.ctx.input(|i| i.time);
    let end = now + seconds;
    loop {
        let asked = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        // A screen's worth, when it asked for a new frame straight away.
        now += asked.as_secs_f64().max(1.0 / 60.0);
        if now > end {
            break;
        }
        h.input_mut().time = Some(now);
        h.step();
    }
    h.input_mut().time = Some(end);
}

#[test]
fn close_ups_stay_while_the_pointer_rests() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    key(&mut h, Modifiers::NONE, Key::O);
    wait_until(&mut h, |app| app.catalog.is_some());
    h.state_mut().objects.browser.set_query("barrel wood");
    h.run_steps(2);
    let app = h.state_mut();
    let catalog = app.catalog.as_ref().unwrap();
    let found = app.objects.browser.matches(catalog);
    let [first, next] = [found[0], found[1]].map(|i| catalog.assets[i as usize].name.clone());
    let [cell, beside] =
        [&first, &next].map(|n| h.get_by_role_and_label(Role::Button, n).rect().center());

    // It comes up without the pointer moving, and whatever is drawn later,
    // such as when a picture has loaded, leaves it up.
    h.hover_at(cell);
    h.step();
    for _ in 0..5 {
        leave_alone(&mut h, 2.0);
        h.step();
        assert!(close_up(&h, &first).is_some());
    }

    // However long that was, the next cell shows straight away.
    leave_alone(&mut h, 2.0);
    h.hover_at(beside);
    h.run_steps(2);
    assert!(close_up(&h, &first).is_none());
    assert!(close_up(&h, &next).is_some());

    // Leaving puts it away, and coming back later waits again.
    let map = map_rect(&h).center();
    h.hover_at(map);
    h.step();
    assert!(close_up(&h, &next).is_none());
    leave_alone(&mut h, 2.0);
    h.hover_at(cell);
    h.run_steps(2);
    assert!(close_up(&h, &first).is_none());
}

/// Where `name` is written in a close-up: the rows and cells are buttons.
fn close_up(h: &Harness<App>, name: &str) -> Option<egui::Rect> {
    h.query_by_role_and_label(Role::Label, name)
        .map(|n| n.rect())
}

#[test]
fn walls_and_paths_show_up_close() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    const WALL: &str = "Wall Brick Earthy A";
    const PATH: &str = "Arctic Ice Cliff Top Path A";
    for (tool, name) in [(Key::W, WALL), (Key::P, PATH)] {
        key(&mut h, Modifiers::NONE, tool);
        let app = h.state_mut();
        app.walls.set_query(name);
        app.paths.set_query(name);
        h.run_steps(2);
        let list = if name == WALL {
            &h.state().wall_textures
        } else {
            &h.state().path_textures
        };
        let art = list.iter().find(|a| a.name == name).unwrap().path.clone();
        let row = h.get_by_role_and_label(Role::Button, name).rect();

        h.hover_at(row.center());
        h.run_steps(3);
        assert!(close_up(&h, name).is_none(), "not while passing over");
        wait_until(&mut h, |app| app.thumbs.peek(&art, Form::Strip).is_some());
        h.run_steps(40);
        let shown = close_up(&h, name).expect("shown up close");
        assert!(shown.left() > row.right(), "{shown:?} beside {row:?}");
        let (texture, _) = h.state_mut().thumbs.peek(&art, Form::Strip).unwrap();
        let [w, tall] = texture.size();
        assert!(w > 4 * tall, "more of its length than the row: {w}x{tall}");
        shot(&mut h, &format!("peek-{tool:?}"));

        let map = map_rect(&h).center();
        h.hover_at(map);
        h.run_steps(3);
        assert!(close_up(&h, name).is_none());

        // Space shows the row with the keyboard, and doesn't choose it.
        let before = h.state().walls.texture.clone();
        h.get_by_role_and_label(Role::Button, name).focus();
        h.run_steps(2);
        h.key_down(Key::Space);
        h.run_steps(2);
        assert!(close_up(&h, name).is_some());
        assert_eq!(h.state().walls.texture, before);
        h.key_up(Key::Space);
        h.run_steps(2);
        assert!(close_up(&h, name).is_none());
        // Or it would have the next tool's key.
        h.ctx.memory_mut(|m| m.stop_text_input());
    }
}

#[test]
fn the_art_menu_shows_art_up_close() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    for (kind, name) in [
        (Kind::Tiles, "Marble Tiles A Black"),
        (Kind::Wall, "Wall Brick Earthy A"),
        (Kind::Path, "Arctic Ice Cliff Top Path A"),
    ] {
        select_kind(&mut h, kind);
        open_art_menu(&mut h);
        h.state_mut().art_query = name.to_owned();
        h.run_steps(5);
        let row = h.get_by_role_and_label(Role::Button, name).rect();
        h.hover_at(row.center());
        h.run_steps(60);
        let shown = close_up(&h, name).expect("shown up close");
        assert!(shown.right() < row.left(), "{shown:?} beside {row:?}");
        // Right beside the menu, not at the window's edge.
        assert!(shown.left() > 60.0, "{kind:?}: {shown:?}");
        shot(&mut h, &format!("peek-menu-{kind:?}"));
        key(&mut h, Modifiers::NONE, Key::Escape);
        h.run_steps(5);
        assert!(!h.state().art_menu_open);
        assert!(close_up(&h, name).is_none());
    }
}

/// Presses on `from` with `modifiers` held and drags to `to`, without
/// letting go.
fn drag_and_hold(h: &mut Harness<App>, from: Pos2, to: Pos2, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(from);
    h.step();
    press(h, from, true, modifiers);
    h.step();
    for i in 1..=8 {
        h.hover_at(from + (to - from) * (i as f32 / 8.0));
        h.step();
    }
}

fn let_go(h: &mut Harness<App>, at: Pos2, modifiers: Modifiers) {
    press(h, at, false, modifiers);
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

#[test]
fn alt_dragging_a_copy_is_one_step() {
    let Some(mut h) = harness() else {
        return;
    };
    let start = objects_of(&h);
    let (original, at) = clickable_object(&h);
    let to = at + egui::vec2(160.0, 90.0);

    drag_and_hold(&mut h, at, to, Modifiers::ALT);
    let_go(&mut h, to, Modifiers::ALT);
    assert_eq!(objects_of(&h).len(), start.len() + 1);
    let [copy] = selection(&h)[..] else {
        panic!("the copy should be all that's selected");
    };
    assert_ne!(copy, original);
    assert_ne!(position(&h, copy), position(&h, original));
    // One undo takes back the copy and its move together.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(objects_of(&h), start);

    // Esc partway through leaves no copy behind, and the original selected.
    click(&mut h, at, Modifiers::NONE);
    assert_eq!(selection(&h), [original]);
    let dirty = h.state().is_dirty();
    drag_and_hold(&mut h, at, to, Modifiers::ALT);
    assert_eq!(objects_of(&h).len(), start.len() + 1);
    key(&mut h, Modifiers::ALT, Key::Escape);
    let_go(&mut h, to, Modifiers::ALT);
    assert_eq!(objects_of(&h), start);
    assert_eq!(selection(&h), [original]);
    assert_eq!(h.state().is_dirty(), dirty);
}

#[test]
fn another_map_opened_mid_drag_is_left_alone() {
    let Some(mut h) = harness() else {
        return;
    };
    let (_, at) = clickable_object(&h);
    let to = at + egui::vec2(160.0, 90.0);
    drag_and_hold(&mut h, at, to, Modifiers::NONE);
    assert!(h.state().is_busy());

    // Saving and opening wait for the drag: the map holds a preview.
    assert!(!h.state_mut().save());
    // If another map arrives anyway, the drag doesn't carry on into it.
    let mut fresh = mappie_doc::Document::new(6, 4);
    fresh.levels[0].objects = objects_of(&h)[..1].to_vec();
    let kept = fresh.levels[0].objects.clone();
    h.state_mut().show_document(fresh, None, Vec::new());
    assert!(!h.state().is_busy());
    h.hover_at(to + egui::vec2(40.0, 40.0));
    h.run_steps(3);
    let_go(&mut h, to, Modifiers::NONE);
    assert_eq!(objects_of(&h), kept);
    assert!(!h.state().is_dirty());
}

/// The levels' names down the list, and which is showing.
fn level_names(h: &Harness<App>) -> (Vec<String>, usize) {
    let app = h.state();
    let levels = &app.doc.as_ref().unwrap().doc.levels;
    (levels.iter().map(|l| l.name.clone()).collect(), app.level)
}

/// An empty map on the Global page.
fn levels_app() -> Option<Harness<'static, App>> {
    let mut h = bare_app()?;
    h.state_mut().create(crate::new_map::NewMap::default());
    h.state_mut().side_tab = crate::panels::SideTab::Global;
    h.run_steps(3);
    Some(h)
}

#[test]
fn levels_can_be_added_named_ordered_and_deleted() {
    let Some(mut h) = levels_app() else { return };
    let undo = |h: &mut Harness<App>| key(h, Modifiers::COMMAND, Key::Z);
    let names = |h: &Harness<App>| level_names(h).0.join(", ");
    let elevation = |h: &Harness<App>| current_level(h).elevation;
    assert_eq!(level_names(&h), (vec!["Ground".to_owned()], 0));

    // Above and below, lit as the level they're beside.
    let sun = current_level(&h).sun;
    button(&mut h, &format!("{} Add above", crate::theme::icon::PLUS));
    assert_eq!(names(&h), "Upper floor, Ground");
    assert_eq!((h.state().level, elevation(&h)), (0, 2.5));
    assert_eq!(current_level(&h).sun, sun);
    key(&mut h, Modifiers::NONE, Key::PageDown);
    assert_eq!(h.state().level, 1);
    button(&mut h, &format!("{} Add below", crate::theme::icon::PLUS));
    assert_eq!(names(&h), "Upper floor, Ground, Cellar");
    assert_eq!((h.state().level, elevation(&h)), (2, -2.5));
    shot(&mut h, "levels-1-list");

    // Off either end of the list there's nowhere to go.
    key(&mut h, Modifiers::NONE, Key::PageDown);
    assert_eq!(h.state().level, 2);
    key(&mut h, Modifiers::NONE, Key::PageUp);
    key(&mut h, Modifiers::NONE, Key::PageUp);
    key(&mut h, Modifiers::NONE, Key::PageUp);
    assert_eq!(h.state().level, 0);

    // A double-click on the name changes it.
    let row = h.get_by_label_contains("Upper floor").rect().center();
    double_click(&mut h, row);
    h.run_steps(2);
    key(&mut h, Modifiers::COMMAND, Key::A);
    h.event(Event::Text("Attic".into()));
    h.run_steps(2);
    shot(&mut h, "levels-2-renaming");
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(names(&h), "Attic, Ground, Cellar");
    // Esc leaves it as it was.
    let row = h.get_by_label_contains("Attic").rect().center();
    double_click(&mut h, row);
    h.run_steps(2);
    h.event(Event::Text("Nope".into()));
    h.run_steps(2);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(names(&h), "Attic, Ground, Cellar");
    undo(&mut h);
    assert_eq!(names(&h), "Upper floor, Ground, Cellar");

    // The order is only the list's, and the same level stays on show.
    button(&mut h, "Move level down");
    assert_eq!(names(&h), "Ground, Upper floor, Cellar");
    assert_eq!((h.state().level, elevation(&h)), (1, 2.5));
    undo(&mut h);
    assert_eq!(names(&h), "Upper floor, Ground, Cellar");
    assert_eq!(h.state().level, 0);

    button(&mut h, "Duplicate level");
    assert_eq!(names(&h), "Upper floor copy, Upper floor, Ground, Cellar");
    assert_eq!((h.state().level, elevation(&h)), (0, 2.5));
    undo(&mut h);
    assert_eq!(names(&h), "Upper floor, Ground, Cellar");
    assert_eq!(h.state().level, 0);

    // An empty level goes at once; one with ground on it asks first.
    button(&mut h, "Delete level");
    assert_eq!(names(&h), "Ground, Cellar");
    h.run_steps(2);
    button(&mut h, "Delete level");
    assert!(h.state().deleting_level);
    assert_eq!(names(&h), "Ground, Cellar", "not yet");
    shot(&mut h, "levels-3-delete");
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!h.state().deleting_level);
    h.state_mut().ask_to_delete_level();
    h.run_steps(2);
    // The dialog's button, over the list's of the same name.
    let buttons = h.get_all_by_role_and_label(Role::Button, "Delete level");
    let dialog = buttons.last().unwrap().rect().center();
    click(&mut h, dialog, Modifiers::NONE);
    assert_eq!(names(&h), "Cellar");
    // The last one stays.
    h.state_mut().ask_to_delete_level();
    h.run_steps(2);
    assert_eq!(names(&h), "Cellar");
    undo(&mut h);
    assert_eq!(names(&h), "Ground, Cellar");
    assert_eq!(h.state().level, 0, "what came back is shown");
    assert!(current_level(&h).terrain.is_some());
    undo(&mut h);
    assert_eq!(names(&h), "Upper floor, Ground, Cellar");
    for _ in 0..2 {
        undo(&mut h);
    }
    assert_eq!(names(&h), "Ground");
    assert!(!h.state().is_dirty());
    key(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(names(&h), "Upper floor, Ground");
}

#[test]
fn a_levels_height_drags_as_one_step_and_the_level_below_shows() {
    let Some(mut h) = levels_app() else { return };
    // Nothing is below the only level.
    h.get_by_label("Show level below").click();
    h.run_steps(2);
    assert!(!h.state().settings.hide_below, "it can't be clicked");
    button(&mut h, &format!("{} Add above", crate::theme::icon::PLUS));
    let steps = |h: &Harness<App>| {
        let label = h.state().doc.as_ref().unwrap().history.undo_label();
        label.map(str::to_owned)
    };
    for (i, e) in [2.6, 3.0, 4.0].into_iter().enumerate() {
        h.state_mut().set_elevation(e, i > 0);
        h.step();
    }
    assert_eq!(current_level(&h).elevation, 4.0);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).elevation, 2.5);
    assert_eq!(steps(&h).as_deref(), Some("Add level above"));

    // The upper floor is empty, so the ground shows all over, faintly.
    let middle = map_rect(&h).center();
    let at = |h: &mut Harness<App>| {
        let image = h.render().expect("render");
        let [r, g, b, _] = image.get_pixel(middle.x as u32, middle.y as u32).0;
        u32::from(r) + u32::from(g) + u32::from(b)
    };
    let shown = at(&mut h);
    shot(&mut h, "levels-4-below");
    button(&mut h, "Show level below");
    assert!(h.state().settings.hide_below && !h.state().view.show_below);
    let empty = at(&mut h);
    assert_ne!(empty, shown);
    // It can't be picked, and isn't in exports.
    assert!(!h.state().export.view().show_below);
    // On the ground there's none to show, until there's one again.
    key(&mut h, Modifiers::NONE, Key::PageDown);
    assert!(!h.state().has_below());
    key(&mut h, Modifiers::NONE, Key::PageUp);
    assert_eq!(at(&mut h), empty, "it stays off");
    button(&mut h, "Show level below");
    assert_eq!(at(&mut h), shown);
}

#[test]
fn levels_share_their_settings_until_theyre_unsynced() {
    let Some(mut h) = levels_app() else { return };
    const SYNC: &str = "Sync settings with other levels";
    let undo = |h: &mut Harness<App>| key(h, Modifiers::COMMAND, Key::Z);
    let suns = |h: &Harness<App>| {
        let levels = &h.state().doc.as_ref().unwrap().doc.levels;
        let on = levels.iter().map(|l| l.sun.enabled);
        on.collect::<Vec<_>>()
    };
    let exposures = |h: &Harness<App>| {
        let levels = &h.state().doc.as_ref().unwrap().doc.levels;
        levels.iter().map(|l| l.look.exposure).collect::<Vec<_>>()
    };
    let toggle = |h: &mut Harness<App>, name: &str| {
        h.get_by_role_and_label(Role::CheckBox, name).click();
        h.run_steps(3);
    };
    assert!(h.query_by_label(SYNC).is_none(), "there's only one level");
    button(&mut h, &format!("{} Add above", crate::theme::icon::PLUS));
    assert!(h.query_by_label("With Ground").is_some());
    fold(&mut h, "Lighting");
    fold(&mut h, "Sun and moon");
    let sunny = suns(&h)[0];
    toggle(&mut h, "Sun or moon on");
    assert_eq!(suns(&h), [!sunny; 2]);
    assert!(h.state().doc.as_ref().unwrap().settings_changed);
    shot(&mut h, "levels-6-synced");

    // Unsynced, each is changed alone.
    toggle(&mut h, SYNC);
    assert!(current_level(&h).own_settings);
    assert!(
        h.query_by_label("This level has settings of its own")
            .is_some()
    );
    toggle(&mut h, "Sun or moon on");
    assert_eq!(suns(&h), [sunny, !sunny]);
    shot(&mut h, "levels-7-own");
    key(&mut h, Modifiers::NONE, Key::PageDown);
    assert!(h.query_by_label("No other level is synced").is_some());
    key(&mut h, Modifiers::NONE, Key::PageUp);

    // Synced again, it takes the other's, until that's undone.
    toggle(&mut h, SYNC);
    assert_eq!(suns(&h), [!sunny; 2]);
    undo(&mut h);
    assert_eq!(suns(&h), [sunny, !sunny]);
    undo(&mut h);
    assert_eq!(suns(&h), [!sunny; 2]);

    // The other groups of settings are shared too.
    fold(&mut h, "Sun and moon");
    fold(&mut h, "Look");
    let was = exposures(&h);
    h.get_by_role_and_label(Role::Slider, "Exposure").focus();
    h.run_steps(2);
    key(&mut h, Modifiers::NONE, Key::ArrowRight);
    let now = exposures(&h);
    assert!(now[0] != was[0] && now[0] == now[1], "{was:?} {now:?}");
}

#[test]
fn exports_show_the_lower_levels_unless_told_not_to() {
    let Some(mut h) = levels_app() else { return };
    const BOX: &str = "Show lower levels";
    let open = |h: &mut Harness<App>| key(h, Modifiers::COMMAND, Key::E);
    let close = |h: &mut Harness<App>| key(h, Modifiers::NONE, Key::Escape);
    open(&mut h);
    assert!(h.query_by_label(BOX).is_none(), "there's only one level");
    close(&mut h);
    // Paving over all of the ground, and nothing upstairs.
    {
        let app = h.state_mut();
        let doc = &mut app.doc.as_mut().unwrap().doc;
        let size = doc.grid.world_size();
        doc.levels[0].terrain = None;
        doc.levels[0].tiles.push(mappie_doc::Tiles {
            id: 90001,
            outline: vec![
                Vec2::ZERO,
                Vec2::new(size.x, 0.0),
                size,
                Vec2::new(0.0, size.y),
            ],
            holes: Vec::new(),
            tileset: "mappie:white".to_owned(),
            color: mappie_doc::Color::rgba(200, 40, 40, 255),
            origin: Vec2::ZERO,
            rotation: 0.0,
            wall: None,
        });
    }
    button(&mut h, &format!("{} Add above", crate::theme::icon::PLUS));

    let dir = std::env::temp_dir().join(format!("mappie-ui-lower-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let export = |h: &mut Harness<App>, name: &str| {
        h.state_mut().export.pixels_per_cell = 16;
        h.state_mut().export_to(dir.join(name));
        wait_for_export(h);
        h.run_steps(3);
        let image = image::open(dir.join(name)).unwrap().to_rgba8();
        image.get_pixel(image.width() / 2, image.height() / 2).0
    };
    let middle = map_rect(&h).center();
    let window = |h: &mut Harness<App>| {
        let image = h.render().expect("render");
        image.get_pixel(middle.x as u32, middle.y as u32).0
    };
    let faint = window(&mut h);
    let ground = export(&mut h, "over.png");
    assert!(ground[0] > 150 && ground[1] < 60, "{ground:?}");
    assert_eq!(window(&mut h), faint, "the window shows what it did");

    open(&mut h);
    assert!(h.query_by_role_and_label(Role::Slider, "Blur").is_some());
    shot(&mut h, "export_lower_levels");
    h.get_by_label(BOX).click();
    h.run_steps(2);
    assert!(!h.state().export.lower_levels);
    close(&mut h);
    let grey = export(&mut h, "alone.png");
    assert!(grey[0].abs_diff(grey[1]) < 10, "{grey:?}");
    assert_eq!(window(&mut h), faint);

    // There's nothing to show under the ground.
    h.state_mut().export.lower_levels = true;
    key(&mut h, Modifiers::NONE, Key::PageDown);
    open(&mut h);
    h.get_by_label(BOX).click();
    h.run_steps(2);
    assert!(h.state().export.lower_levels, "it can't be clicked");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_export_dialog_shows_the_blur_on_the_map() {
    let Some(mut h) = levels_app() else { return };
    // Red and blue ground meeting in the middle, and nothing upstairs.
    {
        let app = h.state_mut();
        let doc = &mut app.doc.as_mut().unwrap().doc;
        let size = doc.grid.world_size();
        doc.levels[0].terrain = None;
        for (id, from, color) in [
            (90001, 0.0, mappie_doc::Color::rgba(200, 40, 40, 255)),
            (90002, 0.5, mappie_doc::Color::rgba(40, 40, 200, 255)),
        ] {
            let (x0, x1) = (size.x * from, size.x * (from + 0.5));
            doc.levels[0].tiles.push(mappie_doc::Tiles {
                id,
                outline: vec![
                    Vec2::new(x0, 0.0),
                    Vec2::new(x1, 0.0),
                    Vec2::new(x1, size.y),
                    Vec2::new(x0, size.y),
                ],
                holes: Vec::new(),
                tileset: "mappie:white".to_owned(),
                color,
                origin: Vec2::ZERO,
                rotation: 0.0,
                wall: None,
            });
        }
    }
    button(&mut h, &format!("{} Add above", crate::theme::icon::PLUS));
    h.state_mut().view.show_grid = false;
    h.run_steps(2);
    let size = h.state().doc.as_ref().unwrap().doc.grid.world_size();
    let cell = 256.0;
    // How red the map is some cells from where the colours meet.
    let red = |h: &mut Harness<App>, cells: f32| {
        let view = h.state().viewport.last_view.unwrap();
        let p = view.to_screen(size * 0.5 + Vec2::new(cells * cell, 0.0));
        h.render()
            .expect("render")
            .get_pixel(p.x as u32, p.y as u32)
            .0[0]
    };
    let faint = red(&mut h, -3.0);
    assert!(faint < 110, "{faint}");

    key(&mut h, Modifiers::COMMAND, Key::E);
    h.state_mut().export.lower_blur = 0.0;
    h.run_steps(2);
    let map = map_rect(&h);
    let near = h.state().viewport.last_view.unwrap();
    // The dialog leaves the middle of the map in view.
    let heading = h.get_by_label("Export Image").rect();
    assert!(heading.left() > map.center().x + 100.0, "{heading:?}");
    assert!(red(&mut h, -3.0) > 150, "as the export shows it, not faint");

    // It's zoomed and dragged behind the dialog, and nothing else is.
    let middle = near.to_screen(size * 0.5);
    let before = h.state().viewport.camera;
    for _ in 0..12 {
        wheel_holding(&mut h, middle, Modifiers::NONE, 2.0);
        h.run_steps(8);
    }
    let zoomed = h.state().viewport.camera;
    assert!(zoomed.zoom > before.zoom * 2.0, "{before:?} {zoomed:?}");
    let was = h.state().viewport.last_view.unwrap().to_screen(size * 0.5);
    drag(&mut h, was, was + egui::vec2(-60.0, 20.0));
    let now = h.state().viewport.last_view.unwrap().to_screen(size * 0.5);
    assert!(
        (now - was - egui::vec2(-60.0, 20.0)).length() < 12.0,
        "{was} {now}"
    );
    assert!(selection(&h).is_empty());

    // The slider blurs it as it's moved.
    let sharp = (red(&mut h, -0.1), red(&mut h, 0.1));
    assert!(sharp.0 > 150 && sharp.1 < 60, "{sharp:?}");
    shot(&mut h, "export-blur-1-none");
    h.state_mut().export.lower_blur = 0.25;
    h.run_steps(2);
    let soft = (red(&mut h, -0.1), red(&mut h, 0.1));
    assert!(soft.0 + 20 < sharp.0 && soft.1 > sharp.1 + 40, "{soft:?}");
    shot(&mut h, "export-blur-2-wide");

    // Without the lower levels it's plain, and closed, faint again.
    h.get_by_label("Show lower levels").click();
    h.run_steps(2);
    assert!(red(&mut h, -0.1) < 50);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(red(&mut h, -0.3).abs_diff(faint) < 4);
}

#[test]
fn the_roof_tool_draws_roofs_and_openings() {
    let Some(mut h) = levels_app() else { return };
    key(&mut h, Modifiers::NONE, Key::U);
    let (_, a) = around_middle(&h, Vec2::new(-3.0, -2.0));
    let (_, b) = around_middle(&h, Vec2::new(3.0, 2.0));
    drag(&mut h, a, b);
    let roofs = |h: &Harness<App>| current_level(h).roofs;
    assert_eq!(roofs(&h).len(), 1);
    let porch = roofs(&h)[0].clone();
    assert_eq!(porch.kind, mappie_doc::RoofKind::Roof);
    assert_eq!(porch.height, mappie_doc::Height::Full);
    let me = ElementRef {
        kind: Kind::Roof,
        id: porch.id,
    };
    assert_eq!(selection(&h), [me]);

    // An opening in the middle of it.
    h.state_mut().roofs.kind = mappie_doc::RoofKind::Opening;
    let (_, c) = around_middle(&h, Vec2::new(-1.0, -1.0));
    let (_, d) = around_middle(&h, Vec2::new(1.0, 1.0));
    drag(&mut h, c, d);
    assert_eq!(roofs(&h)[1].kind, mappie_doc::RoofKind::Opening);
    shot(&mut h, "roofs-1-drawn");
    {
        let app = h.state();
        let doc = &app.doc.as_ref().unwrap().doc;
        let areas = mappie_doc::roofs::covered_areas(doc, app.level);
        assert_eq!(areas.len(), 1);
        assert_eq!(areas[0].1.len(), 1, "a hole in it");
    }

    // With the select tool it's picked by its outline.
    key(&mut h, Modifiers::NONE, Key::Escape);
    key(&mut h, Modifiers::NONE, Key::V);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(selection(&h).is_empty());
    let (_, edge) = around_middle(&h, Vec2::new(-3.0, 0.3));
    click(&mut h, edge, Modifiers::NONE);
    assert_eq!(selection(&h), [me]);
    shot(&mut h, "roofs-2-selected");

    // It moves, and its kind changes, each undoable.
    drag(&mut h, edge, edge + (b - a) * 0.25);
    assert_ne!(roofs(&h)[0].outline, porch.outline);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(roofs(&h)[0].outline, porch.outline);
    h.get_by_role_and_label(Role::Button, "Opening").click();
    h.run_steps(2);
    assert_eq!(roofs(&h)[0].kind, mappie_doc::RoofKind::Opening);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(roofs(&h)[0].kind, mappie_doc::RoofKind::Roof);
    key(&mut h, Modifiers::COMMAND, Key::D);
    assert_eq!(roofs(&h).len(), 3);
    for _ in 0..3 {
        key(&mut h, Modifiers::COMMAND, Key::Z);
    }
    assert!(roofs(&h).is_empty());
}

#[test]
fn enter_and_esc_in_a_number_box_stay_in_the_box() {
    let Some(mut h) = levels_app() else { return };
    key(&mut h, Modifiers::NONE, Key::U);
    h.state_mut().side_tab = crate::panels::SideTab::Global;
    h.run_steps(2);
    // Three corners of a roof, not yet finished.
    for (x, y) in [(-3.0, -2.0), (3.0, -2.0), (3.0, 2.0)] {
        let (_, p) = around_middle(&h, Vec2::new(x, y));
        click(&mut h, p, Modifiers::NONE);
    }
    assert!(current_level(&h).roofs.is_empty());
    let type_into_a_box = |h: &mut Harness<App>, end: Key| {
        h.get_all_by_role(Role::SpinButton).next().unwrap().click();
        h.run_steps(3);
        h.event(egui::Event::Text("1".to_owned()));
        h.run_steps(2);
        key(h, Modifiers::NONE, end);
    };

    // Enter ends the typing. It doesn't also finish the roof.
    type_into_a_box(&mut h, Key::Enter);
    assert!(
        current_level(&h).roofs.is_empty(),
        "Enter in a box finished the shape being drawn"
    );
    // Nor does Esc there drop it, or put the tool away.
    type_into_a_box(&mut h, Key::Escape);
    assert_eq!(h.state().tool, crate::app::Tool::Roof);
    key(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(current_level(&h).roofs.len(), 1, "the corners were kept");
    // With nothing being typed, they mean what they did.
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert_eq!(h.state().tool, crate::app::Tool::Select);
}

#[test]
fn a_roofs_edge_doesnt_keep_what_lies_under_it_from_being_dragged() {
    let Some(mut h) = levels_app() else { return };
    // A wall, and a roof whose edge runs along it.
    let (from, a) = around_middle(&h, Vec2::new(-3.0, -2.0));
    let (to, b) = around_middle(&h, Vec2::new(3.0, 2.0));
    {
        let app = h.state_mut();
        let open = app.doc.as_mut().unwrap();
        let id = open.doc.next_id;
        open.doc.next_id += 1;
        open.doc.levels[app.level].walls.push(mappie_doc::Wall {
            id,
            points: vec![from, Vec2::new(to.x, from.y)],
            closed: false,
            texture: String::new(),
            color: mappie_doc::Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: mappie_doc::Blocks::LightAndVision,
            blocked_side: Default::default(),
        });
    }
    key(&mut h, Modifiers::NONE, Key::U);
    drag(&mut h, a, b);
    assert_eq!(current_level(&h).roofs.len(), 1);
    key(&mut h, Modifiers::NONE, Key::V);
    key(&mut h, Modifiers::NONE, Key::Escape);
    assert!(selection(&h).is_empty());

    let wall = current_level(&h).walls[0].clone();
    let (_, on_wall) = around_middle(&h, Vec2::new(0.0, -2.0));
    drag(&mut h, on_wall, on_wall + egui::vec2(0.0, -60.0));
    let moved = current_level(&h).walls[0].clone();
    assert_ne!(
        moved.points, wall.points,
        "the wall under the roof's edge moved"
    );
    assert_eq!(selection(&h).len(), 1);
    assert_eq!(selection(&h)[0].kind, Kind::Wall);
    // A click there still picks the roof, as its outline is all there is of it.
    key(&mut h, Modifiers::NONE, Key::Escape);
    let (_, on_edge) = around_middle(&h, Vec2::new(-3.0, 0.5));
    click(&mut h, on_edge, Modifiers::NONE);
    assert_eq!(selection(&h)[0].kind, Kind::Roof);
}

/// Stands in for a model: each request waits to be let go on, then puts up
/// a torch, says so, and is done.
struct Pretend {
    go: std::sync::Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    placed: usize,
}

impl mappie_assistant::Provider for Pretend {
    fn send(
        &mut self,
        _: &str,
        _: &[mappie_assistant::provider::Tool],
        next: mappie_assistant::provider::Next,
        _: &mappie_assistant::Stop,
    ) -> Result<mappie_assistant::provider::Reply, String> {
        use mappie_assistant::provider::{Call, Next, Reply};
        let Next::Prompt(prompt) = next else {
            // Told how it went. Wait before saying it's done.
            let _ = self.go.lock().unwrap().recv();
            return Ok(Reply {
                text: "Put up a torch.".into(),
                ..Default::default()
            });
        };
        if prompt.ends_with("fail") {
            return Err("the line went dead".into());
        }
        self.asked.lock().unwrap().push(prompt);
        self.placed += 1;
        let at = ["N", "S", "E"][self.placed - 1];
        Ok(Reply {
            calls: vec![Call {
                id: "1".into(),
                name: "place".into(),
                input: serde_json::json!({"things": [{"name": at, "light": "torch", "at": at}]}),
            }],
            usage: mappie_assistant::Usage {
                input: 1234,
                ..Default::default()
            },
            ..Default::default()
        })
    }

    fn clear(&mut self) {}
}

/// A map with two rooms side by side, the assistant's tab open, and a
/// [`Pretend`] model. Sending on the first lets a request go on; the second
/// is what was asked. Then the middles of the two rooms on screen.
#[allow(clippy::type_complexity)]
fn assistant_app() -> Option<(
    Harness<'static, App>,
    std::sync::mpsc::Sender<()>,
    std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    [Pos2; 2],
)> {
    let mut h = levels_app()?;
    let (left, _) = around_middle(&h, Vec2::new(-6.0, -3.0));
    let (right, _) = around_middle(&h, Vec2::new(6.0, 3.0));
    let middle = (left.x + right.x) * 0.5;
    let (go, wait) = std::sync::mpsc::channel();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let app = h.state_mut();
        let open = app.doc.as_mut().unwrap();
        for (a, b) in [(left.x, middle), (middle, right.x)] {
            let id = open.doc.next_id;
            open.doc.next_id += 1;
            open.doc.levels[app.level].walls.push(mappie_doc::Wall {
                id,
                points: vec![
                    Vec2::new(a, left.y),
                    Vec2::new(b, left.y),
                    Vec2::new(b, right.y),
                    Vec2::new(a, right.y),
                ],
                closed: true,
                texture: String::new(),
                color: mappie_doc::Color::WHITE,
                kind: 0,
                joint: 0,
                normalize_uv: false,
                shadow: false,
                blocks: mappie_doc::Blocks::LightAndVision,
                blocked_side: Default::default(),
            });
        }
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        let asked = std::sync::Arc::clone(&asked);
        app.assistant.pretend = Some(std::sync::Arc::new(move || {
            Box::new(Pretend {
                go: wait.clone(),
                asked: asked.clone(),
                placed: 0,
            })
        }));
    }
    let (_, a) = around_middle(&h, Vec2::new(-3.0, 0.0));
    let (_, b) = around_middle(&h, Vec2::new(3.0, 0.0));
    Some((h, go, asked, [a, b]))
}

/// Chooses Claude, with a key in the tests' own store.
fn set_up_assistant(h: &mut Harness<App>) {
    let app = h.state_mut();
    app.settings.assistant.maker = Some(crate::keys::Maker::Anthropic);
    let keys = &app.assistant.setup.keys;
    keys.store(crate::keys::Maker::Anthropic, "pretend-key")
        .unwrap();
    h.step();
}

fn ask(h: &mut Harness<App>, prompt: &str) {
    h.run_steps(2);
    h.event(Event::Text(prompt.into()));
    h.step();
    key(h, Modifiers::NONE, Key::Enter);
}

#[test]
fn the_assistant_is_off_until_its_set_up() {
    let Some((mut h, _go, _asked, [room, _])) = assistant_app() else {
        return;
    };
    button(&mut h, "Assistant");
    h.run_steps(2);
    shot(&mut h, "assistant-off");
    click(&mut h, room, Modifiers::NONE);
    assert_eq!(
        h.state().assistant.room,
        None,
        "there's nothing to pick for"
    );

    button(&mut h, "Set Up…");
    h.run_steps(2);
    assert!(h.state().assistant.setup.open);
    h.get_by_label("GPT").click();
    h.run_steps(3);
    h.get_by_label("Claude").click();
    h.run_steps(3);
    wait_until(&mut h, |app| {
        let ctx = egui::Context::default();
        let maker = crate::keys::Maker::Anthropic;
        app.assistant.setup.place(&ctx, maker).is_some()
    });
    h.run_steps(2);
    shot(&mut h, "assistant-setup");
    h.get_by_role(Role::PasswordInput).click();
    h.run_steps(2);
    h.event(Event::Text("pretend-key".into()));
    h.run_steps(2);
    button(&mut h, "Save Key");
    wait_until(&mut h, |app| {
        let ctx = egui::Context::default();
        let maker = crate::keys::Maker::Anthropic;
        app.assistant
            .setup
            .place(&ctx, maker)
            .is_some_and(crate::keys::Place::has_key)
    });
    h.run_steps(2);
    shot(&mut h, "assistant-setup-key");
    let saved = serde_json::to_string(&h.state().settings).unwrap();
    assert!(saved.contains("Anthropic") && !saved.contains("pretend-key"));
    button(&mut h, "Close");
    assert!(!h.state().assistant.setup.open);
    click(&mut h, room, Modifiers::NONE);
    assert!(h.state().assistant.room.is_some());
}

#[test]
fn the_assistant_furnishes_the_room_thats_picked() {
    let Some((mut h, go, asked, [a, b])) = assistant_app() else {
        return;
    };
    set_up_assistant(&mut h);
    button(&mut h, "Assistant");
    h.hover_at(a);
    h.run_steps(3);
    shot(&mut h, "assistant-pointing");
    assert_eq!(h.state().assistant.room, None);
    click(&mut h, a, Modifiers::NONE);
    let spots = |h: &Harness<App>| h.state().assistant.room.as_ref().unwrap().spots.len();
    assert_eq!(spots(&h), 1);
    // Shift+click adds the other room, and takes it out again.
    click(&mut h, b, Modifiers::SHIFT);
    assert_eq!(spots(&h), 2);
    shot(&mut h, "assistant-two-rooms");
    click(&mut h, b + egui::vec2(8.0, 8.0), Modifiers::SHIFT);
    assert_eq!(spots(&h), 1);
    click(&mut h, a, Modifiers::SHIFT);
    assert_eq!(spots(&h), 1, "there's always one");

    let before = h.state().doc.as_ref().unwrap().history.state();
    ask(&mut h, "light it up");
    wait_until(&mut h, |app| {
        let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
        level.lights.len() == 1
    });
    assert!(asked.lock().unwrap()[0].ends_with("light it up"));
    // It shows at once, and nothing else can be changed until it's done.
    assert!(h.state().is_busy());
    h.run_steps(2);
    shot(&mut h, "assistant-working");
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(current_level(&h).lights.len(), 1);
    go.send(()).unwrap();
    wait_until(&mut h, |app| !app.is_busy());
    h.run_steps(2);
    shot(&mut h, "assistant-done");

    // A follow-up is the same conversation, and a step of its own.
    ask(&mut h, "more");
    go.send(()).unwrap();
    wait_until(&mut h, |app| !app.is_busy());
    assert_eq!(current_level(&h).lights.len(), 2);
    assert_eq!(asked.lock().unwrap().len(), 2);
    h.state_mut().undo(false);
    assert_eq!(current_level(&h).lights.len(), 1);
    h.state_mut().undo(false);
    assert_eq!(current_level(&h).lights.len(), 0);
    assert_eq!(h.state().doc.as_ref().unwrap().history.state(), before);

    // Clear lets go of the room, and so does leaving the tab.
    button(&mut h, "Clear");
    assert_eq!(h.state().assistant.room, None);
    click(&mut h, a, Modifiers::NONE);
    assert_eq!(spots(&h), 1);
    button(&mut h, "Global");
    assert_eq!(h.state().assistant.room, None);
}

#[test]
fn leaving_the_assistants_tab_starts_afresh() {
    let Some((mut h, go, asked, [a, _])) = assistant_app() else {
        return;
    };
    set_up_assistant(&mut h);
    button(&mut h, "Assistant");
    click(&mut h, a, Modifiers::NONE);
    ask(
        &mut h,
        "light it up, with a torch on every wall, and make it feel like somewhere old",
    );
    go.send(()).unwrap();
    wait_until(&mut h, |app| !app.is_busy());
    for prompt in ["more", "and one more"] {
        ask(&mut h, prompt);
        go.send(()).unwrap();
        wait_until(&mut h, |app| !app.is_busy());
    }
    h.run_steps(3);
    shot(&mut h, "assistant-chat");
    h.get_by_label("and one more");

    // When there isn't the height for it all, the latest is what shows, and
    // the prompt box stays in view below it.
    h.set_size(egui::vec2(1400.0, 480.0));
    h.run_steps(5);
    shot(&mut h, "assistant-chat-short");
    let last = h.get_by_label("and one more").rect();
    let typing = h.get_by_role_and_label(Role::TextInput, "Request");
    assert!(last.bottom() < typing.rect().top() && typing.rect().bottom() < 480.0);
    h.set_size(egui::vec2(1400.0, 900.0));
    h.run_steps(3);

    // Choosing a tool leaves the tab too.
    h.state_mut().set_tool(crate::tools::Tool::Wall);
    h.run_steps(2);
    assert_eq!(h.state().assistant.room, None);
    button(&mut h, "Assistant");
    assert!(h.query_by_label("and one more").is_none());
    // What it did is still on the map.
    assert_eq!(current_level(&h).lights.len(), 3);

    // Left while it works, its answer is kept until it's been seen.
    click(&mut h, a, Modifiers::NONE);
    ask(&mut h, "again");
    wait_until(&mut h, |_| asked.lock().unwrap().len() == 4);
    button(&mut h, "Global");
    go.send(()).unwrap();
    wait_until(&mut h, |app| !app.is_busy());
    h.run_steps(2);
    assert!(h.state().assistant.room.is_some());
    button(&mut h, "Assistant");
    h.get_by_label("Put up a torch.");
    button(&mut h, "Properties");
    assert_eq!(h.state().assistant.room, None);
}

#[test]
fn cancelling_the_assistant_takes_back_what_it_did() {
    let Some((mut h, go, _asked, [a, _])) = assistant_app() else {
        return;
    };
    set_up_assistant(&mut h);
    button(&mut h, "Assistant");
    click(&mut h, a, Modifiers::NONE);
    let before = h.state().doc.as_ref().unwrap().history.state();
    ask(&mut h, "light it up");
    wait_until(&mut h, |app| {
        let level = &app.doc.as_ref().unwrap().doc.levels[app.level];
        level.lights.len() == 1
    });
    button(&mut h, "Cancel");
    h.run_steps(2);
    shot(&mut h, "assistant-cancelled");
    assert!(!h.state().is_busy());
    let history = &h.state().doc.as_ref().unwrap().history;
    assert_eq!((history.state(), history.redo_label()), (before, None));
    assert_eq!(current_level(&h).lights.len(), 0);
    assert_eq!(h.state().assistant.prompt, "light it up", "to try again");
    // The old thread going on changes nothing.
    go.send(()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    h.run_steps(3);
    assert_eq!(current_level(&h).lights.len(), 0);

    // It can be asked again, and a request that fails says why.
    h.state_mut().assistant.prompt = "fail".into();
    let ctx = h.ctx.clone();
    h.state_mut().send_request(&ctx);
    wait_until(&mut h, |app| !app.is_busy());
    h.run_steps(2);
    h.get_by_label("The line went dead.");
    h.state_mut().assistant.prompt = "again".into();
    h.state_mut().send_request(&ctx);
    go.send(()).unwrap();
    wait_until(&mut h, |app| !app.is_busy());
    assert_eq!(current_level(&h).lights.len(), 1);

    // Another map has nothing to do with this one's room.
    h.state_mut().create(Default::default());
    assert_eq!(h.state().assistant.room, None);
}

/// The whole way through with a real model, which costs a little. Run by
/// hand, with ANTHROPIC_API_KEY set:
/// `cargo test --release -p mappie real_model -- --ignored`
#[test]
#[ignore = "costs money"]
fn a_real_model_furnishes_a_room() {
    use mappie_assistant::{Anthropic, Stop, provider::Next};
    let Some(mut h) = harness_for("House with two floors.mappie") else {
        return;
    };
    let claude = || -> Box<dyn mappie_assistant::Provider> {
        let key = std::env::var("ANTHROPIC_API_KEY").expect("ANTHROPIC_API_KEY");
        Box::new(Anthropic::new(key, "claude-haiku-5-5", "medium"))
    };
    // What the Test button sends.
    let hello = Next::Prompt("Are you there?".into());
    let reply = claude().send("Answer with one word.", &[], hello, &Stop::default());
    assert!(!reply.unwrap().text.is_empty());

    set_up_assistant(&mut h);
    h.state_mut().assistant.pretend = Some(std::sync::Arc::new(claude));
    h.state_mut().load_level(1);
    button(&mut h, "Assistant");
    let view = h.state().viewport.last_view.unwrap();
    let room = view.to_screen(Vec2::new(14.5, 8.0) * 256.0);
    h.hover_at(room);
    h.run_steps(3);
    shot(&mut h, "real-pointing");
    click(&mut h, room, Modifiers::NONE);
    ask(&mut h, "a small bedroom with a writing desk");
    wait_until(&mut h, |app| !app.is_busy());
    h.run_steps(5);
    shot(&mut h, "real-done");
    ask(&mut h, "add a rug and a candle on the desk");
    wait_until(&mut h, |app| !app.is_busy());
    h.run_steps(5);
    shot(&mut h, "real-more");
}

/// Every kind of thing, Alt+clicked with the Select tool, brings out the
/// tool that makes it, set as it was made.
#[test]
fn alt_click_makes_more_of_whats_clicked() {
    use crate::app::Tool;
    use mappie_doc::edit::EditBuilder;
    use mappie_doc::{Color, Height, RoofKind, Transform};

    let Some(mut h) = levels_app() else { return };
    wait_until(&mut h, |app| {
        app.catalog.is_some() && app.door_catalog.is_some() && app.light_catalog.is_some()
    });
    let red = Color::rgba(200, 40, 30, 255);
    let (middle, _) = around_middle(&h, Vec2::ZERO);
    let at = |x: f32, y: f32| middle + Vec2::new(x, y) * 256.0;
    let app = h.state_mut();
    // Not the first of anything, which the tools would start with.
    let last = |c: &Option<crate::objects::Catalog>| {
        c.as_ref().unwrap().assets.last().unwrap().path.clone()
    };
    let object_art = last(&app.catalog);
    let door_art = last(&app.door_catalog);
    let light_art = last(&app.light_catalog);
    let floor_art = app.tilesets.last().unwrap().path.clone();
    let wall_art = app.wall_textures.last().unwrap().path.clone();
    let path_art = app.path_textures.last().unwrap().path.clone();
    let shadow = mappie_doc::PathShadow {
        strength: 0.3,
        ..Default::default()
    };
    app.edit(|t| {
        let mut b = EditBuilder::new(t.doc, t.level, "Set out");
        let style = mappie_doc::rooms::RoomStyle {
            tileset: floor_art.clone(),
            color: red,
            wall: Some(mappie_doc::rooms::WallStyle {
                texture: wall_art.clone(),
                color: Color::WHITE,
            }),
        };
        let square = |x: f32, y: f32| {
            vec![
                at(x, y),
                at(x + 2.0, y),
                at(x + 2.0, y + 2.0),
                at(x, y + 2.0),
            ]
        };
        mappie_doc::rooms::add(&mut b, &square(-5.0, -4.0), &style);
        let wall = b.level().walls[0].clone();
        // Against the way its wall runs.
        let spot = mappie_doc::portals::find_spot(
            b.level(),
            at(-4.0, -4.0),
            mappie_doc::portals::Search {
                reach: 256.0,
                radius: 64.0,
                snap: None,
                ignore: None,
            },
        )
        .unwrap();
        let mut door = mappie_doc::Portal {
            id: 0,
            transform: Transform::default(),
            direction: None,
            texture: door_art.clone(),
            radius: 64.0,
            closed: false,
            wall: None,
            kind: None,
        };
        spot.seat(&mut door, true);
        assert_eq!(door.wall.unwrap().wall, wall.id);
        b.add(Element::Portal(door));
        let mut pattern = crate::patterns::pattern(&floor_art, 300, square(-1.0, -4.0)).unwrap();
        pattern.color = red;
        b.add(Element::Pattern(pattern));
        b.add(Element::Path(mappie_doc::PathElement {
            id: 0,
            transform: Transform {
                position: at(2.0, -3.0),
                ..Default::default()
            },
            points: vec![Vec2::ZERO, Vec2::new(512.0, 0.0)],
            closed: false,
            smoothness: 0.0,
            texture: path_art.clone(),
            width: 77.0,
            layer: 200,
            fade_in: false,
            fade_out: false,
            grow: false,
            shrink: false,
            blocks: Blocks::None,
            blocked_side: Default::default(),
            height: Default::default(),
            glow: None,
            shadow: Some(shadow),
        }));
        b.add(Element::Light(mappie_doc::Light {
            id: 0,
            position: at(-4.0, 2.0),
            rotation: 1.0,
            // Further than the tool's slider goes.
            range: 60.0,
            intensity: 0.5,
            color: red,
            texture: light_art.clone(),
            shadows: false,
            height: None,
        }));
        b.add(Element::Roof(mappie_doc::Roof {
            id: 0,
            outline: square(2.0, 1.0),
            holes: Vec::new(),
            kind: RoofKind::Roof,
            height: Height::Cells(1.5),
        }));
        let edit = b.finish();
        t.commit(edit)
    });
    // Placed by the tool, so that its art is loaded before it's clicked.
    key(&mut h, Modifiers::NONE, Key::O);
    let tool = &mut h.state_mut().objects;
    tool.chosen = Some(object_art.clone());
    (tool.scale, tool.rotation, tool.mirror) = (1.5, 2.0, true);
    (tool.layer, tool.shadow) = (200, false);
    h.run_steps(2);
    let (_, spot) = around_middle(&h, Vec2::new(0.0, 2.0));
    click(&mut h, spot, Modifiers::NONE);
    let object = current_level(&h).objects[0].clone();
    let before = current_level(&h);
    h.state_mut().objects = Default::default();

    // What's clicked may not cover its middle.
    let on_object = (0..400)
        .map(|i| at(0.0, 2.0) + Vec2::new((i % 20) as f32 - 10.0, (i / 20) as f32 - 10.0) * 12.0)
        .find(|&p| hits(&h, p).first().is_some_and(|r| r.kind == Kind::Object))
        .expect("the object somewhere");
    let pick = |h: &mut Harness<App>, p: Vec2, tool: Tool| {
        h.state_mut().set_tool(Tool::Select);
        h.run_steps(3);
        let spot = h.state().viewport.last_view.unwrap().to_screen(p);
        click(h, spot, Modifiers::ALT);
        assert_eq!(h.state().tool, tool);
        assert!(selection(h).is_empty(), "{tool:?}");
        h.run_steps(2);
    };

    pick(&mut h, at(-4.2, -2.7), Tool::Room);
    let room = &h.state().room;
    assert_eq!((&room.tileset, &room.wall), (&floor_art, &wall_art));
    assert_eq!((room.tint, room.walls), (Some(red), true));
    // White isn't what Dungeondraft's walls come in.
    assert_eq!(room.wall_tint, Some(Color::WHITE));
    shot(&mut h, "more-1-room");

    pick(&mut h, at(-5.0, -2.6), Tool::Wall);
    assert_eq!(h.state().walls.texture, wall_art);

    pick(&mut h, at(-4.0, -4.0), Tool::Door);
    let doors = &h.state().doors;
    assert_eq!(doors.chosen.as_ref(), Some(&door_art));
    assert!(doors.flipped && !doors.closed);

    pick(&mut h, at(0.0, -3.0), Tool::Pattern);
    let patterns = &h.state().patterns;
    assert_eq!((&patterns.tileset, patterns.layer), (&floor_art, 300));
    assert_eq!(patterns.tint, Some(red));

    pick(&mut h, at(3.0, -3.0), Tool::Path);
    let paths = &h.state().paths;
    assert_eq!((&paths.texture, paths.width), (&path_art, Some(77.0)));
    assert_eq!((paths.layer, paths.smooth), (200, false));
    assert_eq!(paths.shadow, Some(shadow));

    pick(&mut h, at(-4.0, 2.0), Tool::Light);
    let lights = &h.state().lights;
    assert_eq!(lights.chosen.as_ref(), Some(&light_art));
    assert_eq!((lights.range, lights.intensity), (60.0, 0.5));
    assert_eq!((lights.color, lights.rotation), (red, 1.0));
    assert!(!lights.shadows);

    pick(&mut h, at(2.0, 2.1), Tool::Roof);
    let roofs = &h.state().roofs;
    assert_eq!(
        (roofs.kind, roofs.height),
        (RoofKind::Roof, Height::Cells(1.5))
    );

    pick(&mut h, on_object, Tool::Object);
    shot(&mut h, "more-2-object");
    // Nothing on the map changed, and the next one placed is just like it.
    assert_eq!(current_level(&h).objects, before.objects);
    assert_eq!(current_level(&h).walls, before.walls);
    let (_, spot) = around_middle(&h, Vec2::new(0.0, 4.0));
    click(&mut h, spot, Modifiers::NONE);
    let mut more = current_level(&h).objects[1].clone();
    (more.id, more.transform.position) = (object.id, object.transform.position);
    assert_eq!(more, object);
}

/// With nothing that can be selected there, it's what is painted.
#[test]
fn alt_click_paints_more_of_whats_painted() {
    use crate::app::Tool;
    use mappie_doc::{Cave, Smoke, Water};

    let Some(mut h) = levels_app() else { return };
    let (middle, _) = around_middle(&h, Vec2::ZERO);
    let at = |x: f32| middle + Vec2::new(x, 0.0) * 256.0;
    let square = |x: f32| {
        let half = 256.0;
        [(-half, -half), (half, -half), (half, half), (-half, half)]
            .map(|(dx, dy)| at(x) + Vec2::new(dx, dy))
            .to_vec()
    };
    let app = h.state_mut();
    let textures: Vec<_> = app.terrain_catalog.iter().flat_map(|c| &c.assets).collect();
    let second = textures.get(1).map(|a| a.path.clone());
    let grid = app.doc.as_ref().unwrap().doc.grid.clone();
    app.edit(|t| {
        let mut cave = Cave::new(&grid);
        cave.area.fill(&[square(-4.0)], true, 256.0);
        let mut water = Water::new(&grid);
        // Over the edge of the cave, and under that of the smoke.
        water.area.fill(&[square(-2.5), square(0.0)], true, 256.0);
        let mut smoke = Smoke::new(&grid);
        smoke.area.fill(&[square(1.5)], true, 256.0);
        let mut ground = t.level().terrain.clone().unwrap();
        ground.add_slot(second);
        let slots = ground.slots.len();
        let width = ground.size(&grid).x as usize;
        for (i, sample) in ground.weights.chunks_mut(slots).enumerate() {
            let x = (i % width) as f32 / ground.samples_per_cell as f32 * 256.0;
            if x > at(3.0).x {
                sample.fill(0);
                sample[slots - 1] = 255;
            }
        }
        let mut changed = t.set_painted(Some(cave), "Cave", false);
        changed.merge(t.set_painted(Some(water), "Water", false));
        changed.merge(t.set_painted(Some(smoke), "Smoke", false));
        changed.merge(t.set_terrain(ground, "Ground", false));
        changed
    });
    h.state_mut().water.mode = crate::water::Mode::Erase;
    let state = h.state().doc.as_ref().unwrap().history.state();
    let last = current_level(&h).terrain.unwrap().slots.len() - 1;
    for (x, tool) in [
        (-4.5, Tool::Cave),
        (-3.1, Tool::Water),
        (0.0, Tool::Water),
        (0.8, Tool::Smoke),
        (4.0, Tool::Terrain),
    ] {
        h.state_mut().set_tool(Tool::Select);
        h.run_steps(3);
        let spot = h.state().viewport.last_view.unwrap().to_screen(at(x));
        click(&mut h, spot, Modifiers::ALT);
        assert_eq!(h.state().tool, tool, "at {x}");
    }
    assert_eq!(h.state().terrain.slot, last);
    assert_eq!(h.state().water.mode, crate::water::Mode::Paint);
    let history = &h.state().doc.as_ref().unwrap().history;
    assert_eq!(history.state(), state, "nothing was painted");
}

#[test]
fn ctrl_click_selects_the_next_thing_down() {
    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    let view = h.state().viewport.last_view.unwrap();
    let level = current_level(&h);
    let stacked = level.objects.iter().find_map(|o| {
        let under = hits(&h, o.transform.position);
        (under.len() >= 2).then_some((o.transform.position, under))
    });
    let (p, under) = stacked.expect("things on top of each other");
    for i in 0..=under.len() {
        click(&mut h, view.to_screen(p), Modifiers::COMMAND);
        // Apart, so that they aren't double-clicks.
        h.run_steps(20);
        assert_eq!(selection(&h), [under[i % under.len()]]);
    }
}

/// Sets the colour called `label` with its picker.
fn pick_color(h: &mut Harness<App>, label: &str, [r, g, b]: [u8; 3]) {
    h.get_by_role_and_label(Role::ColorWell, label).click();
    h.run_steps(3);
    for (part, v) in ["R", "G", "B"].into_iter().zip([r, g, b]) {
        h.get_by_role_and_label(Role::SpinButton, part)
            .set_value_accesskit(v.into());
    }
    h.run_steps(2);
    shot(h, "colour-picker");
    // That's all Esc does: the tool and the selection stay.
    let before = (h.state().tool, selection(h));
    key(h, Modifiers::NONE, Key::Escape);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert_eq!((h.state().tool, selection(h)), before);
}

#[test]
fn colourable_things_take_a_chosen_colour() {
    use crate::app::Tool;
    use crate::tint;
    use mappie_doc::{Color, Glow};

    let Some(mut h) = harness_for("Dune Reavers Hideout.dungeondraft_map") else {
        return;
    };
    h.state_mut().create(crate::new_map::NewMap::default());
    wait_until(&mut h, |app| app.catalog.is_some());
    h.state_mut().viewport.zoom_by(3.0);
    h.run_steps(3);
    let fa = "res://packs/FA35OB01/textures/objects/";
    let sack = format!("{fa}Decor/Storage/Sacks/Sack_Colorable_Leaking_Soil_A1_1x1.png");
    let circle = format!(
        "{fa}Overlays_and_Effects/Magic/Magic_Circles/MagicCircle_Arcane_Colorable_A_2x2.png"
    );
    let plain = {
        let app = h.state();
        let all = &app.catalog.as_ref().unwrap().assets;
        assert!([&sack, &circle].iter().all(|p| app.assets.contains(p)));
        let a = all.iter().find(|a| a.name.starts_with("Barrel Wood"));
        a.unwrap().path.clone()
    };
    let colour = |h: &Harness<App>| {
        h.query_by_role_and_label(Role::ColorWell, tint::COLOUR)
            .is_some()
    };
    let rgb = |[r, g, b]: [u8; 3]| Some(Color::rgba(r, g, b, 255));

    // Only art made for it has a colour to choose, and the last one chosen
    // waits for the next that does.
    key(&mut h, Modifiers::NONE, Key::O);
    h.state_mut().objects.chosen = Some(plain.clone());
    h.run_steps(2);
    assert!(!colour(&h));
    h.state_mut().objects.chosen = Some(sack.clone());
    h.run_steps(2);
    assert!(colour(&h) && h.query_by_label(tint::RESET).is_none());
    let (_, red_spot) = around_middle(&h, Vec2::new(-3.0, -1.0));
    click(&mut h, red_spot, Modifiers::NONE);
    assert_eq!(current_level(&h).objects[0].custom_color, None);
    let blue = [40, 90, 220];
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    h.run_steps(2);
    pick_color(&mut h, tint::COLOUR, blue);
    assert_eq!(h.state().objects.color, rgb(blue));
    let (_, spot) = around_middle(&h, Vec2::new(-2.0, -1.0));
    h.hover_at(spot);
    wait_until(&mut h, |app| {
        app.thumbs.recolorable_preview(&sack).is_some()
    });
    h.run_steps(2);
    shot(&mut h, "colour-1-about-to-place");
    click(&mut h, spot, Modifiers::NONE);
    assert_eq!(current_level(&h).objects[1].custom_color, rgb(blue));
    h.state_mut().objects.chosen = Some(plain);
    let (_, spot) = around_middle(&h, Vec2::new(-1.0, -1.0));
    click(&mut h, spot, Modifiers::NONE);
    assert_eq!(current_level(&h).objects[2].custom_color, None);
    h.state_mut().objects.chosen = Some(circle);
    let (_, spot) = around_middle(&h, Vec2::new(1.0, -1.0));
    click(&mut h, spot, Modifiers::NONE);

    // Several at once: the barrel among them has none to set, and the
    // circle's glow follows its colour.
    h.state_mut().set_tool(Tool::Select);
    let app = h.state_mut();
    app.edit(|t| {
        let mut b = mappie_doc::edit::EditBuilder::new(t.doc, t.level, "Glow");
        let mut o = b.level().objects[3].clone();
        o.glow = Some(Glow::of(rgb(blue).unwrap()));
        b.modify(Element::Object(o));
        let edit = b.finish();
        t.commit(edit)
    });
    let open = app.doc.as_mut().unwrap();
    open.selection = open.doc.levels[0]
        .objects
        .iter()
        .map(|o| ElementRef {
            kind: Kind::Object,
            id: o.id,
        })
        .collect();
    h.run_steps(3);
    shot(&mut h, "colour-2-several");
    let green = [30, 160, 60];
    pick_color(&mut h, tint::COLOUR, green);
    let colors = |h: &Harness<App>| {
        let objects = current_level(h).objects;
        objects.iter().map(|o| o.custom_color).collect::<Vec<_>>()
    };
    let to_green = rgb(green);
    assert_eq!(colors(&h), [to_green, to_green, None, to_green]);
    assert_eq!(
        current_level(&h).objects[3].glow.unwrap().color,
        to_green.unwrap()
    );
    shot(&mut h, "colour-3-green");
    h.get_by_label(tint::RESET).click();
    h.run_steps(3);
    assert_eq!(colors(&h), [None; 4]);
    // However many colours the picker passed through, it's one step.
    key(&mut h, Modifiers::COMMAND, Key::Z);
    key(&mut h, Modifiers::COMMAND, Key::Z);
    assert_eq!(colors(&h), [None, rgb(blue), None, rgb(blue)]);

    // Floors, walls and patterns: in the colour they come in until told
    // otherwise.
    let diamond = "res://textures/tilesets/simple/tileset_diamond.png";
    let stone = "res://textures/walls/stone.png";
    h.state_mut().set_tool(Tool::Room);
    (h.state_mut().room.tileset, h.state_mut().room.wall) = (diamond.into(), stone.into());
    h.run_steps(2);
    let corners = |h: &Harness<App>, x: f32, y: f32| {
        let at = |x, y| around_middle(h, Vec2::new(x, y)).1;
        (at(x, y), at(x + 2.0, y + 2.0))
    };
    let (a, b) = corners(&h, -4.0, 0.0);
    drag(&mut h, a, b);
    let level = current_level(&h);
    assert_eq!(Some(level.tiles[0].color), rgb([0x5b, 0x79, 0x7a]));
    assert_eq!(Some(level.walls[0].color), rgb([0x60, 0x5f, 0x58]));

    h.state_mut().set_tool(Tool::Pattern);
    let acid = "res://packs/FA35TX01/textures/patterns/colorable/Acid_A_Colorable.webp";
    h.state_mut().patterns.tileset = acid.into();
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    h.run_steps(2);
    let (a, b) = corners(&h, -1.0, 0.0);
    drag(&mut h, a, b);
    assert_eq!(Some(current_level(&h).patterns[0].color), rgb([255, 0, 0]));
    // The selected one's colour, not the next one's.
    h.state_mut().set_tool(Tool::Select);
    h.run_steps(2);
    pick_color(&mut h, tint::COLOUR, green);
    assert_eq!(Some(current_level(&h).patterns[0].color), to_green);
    h.run_steps(3);
    shot(&mut h, "colour-4-surfaces");
    // Small as it all is on screen, what took a colour has none of its art's
    // red left.
    let (a, b) = (corners(&h, -2.0, -2.0).0, corners(&h, -2.0, -2.0).1);
    let (sack, acid) = (egui::Rect::from_two_pos(a, b), corners(&h, -1.0, 0.0));
    let acid = egui::Rect::from_two_pos(acid.0, acid.1).shrink(6.0);
    let image = h.render().expect("render");
    let reds = |r: egui::Rect| {
        let inside = |x: f32, y: f32| image.get_pixel(x as u32, y as u32).0;
        let (w, h) = (r.width() as usize, r.height() as usize);
        (0..w * h)
            .map(|i| inside(r.left() + (i % w) as f32, r.top() + (i / w) as f32))
            .filter(|[r, g, b, _]| *r > 60 && r / 2 > *g.max(b))
            .count()
    };
    assert_eq!((reds(sack), reds(acid)), (0, 0));

    h.state_mut().set_tool(Tool::Wall);
    h.state_mut().walls.texture = stone.into();
    h.state_mut().doc.as_mut().unwrap().selection.clear();
    h.run_steps(2);
    pick_color(&mut h, tint::TINT, blue);
    assert_eq!(h.state().walls.tint, rgb(blue));
    shot(&mut h, "colour-5-wall-tool");
    let (middle, _) = around_middle(&h, Vec2::new(-1.0, 0.0));
    h.state_mut().doc.as_mut().unwrap().doc.lighting.enabled = false;
    h.state_mut().viewport.zoom_by(5.0);
    h.state_mut().viewport.camera.center = middle;
    h.run_steps(3);
    shot(&mut h, "colour-6-close");
}
