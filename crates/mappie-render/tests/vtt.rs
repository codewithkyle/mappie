//! The tabletop export against Dungeondraft's own exports of the sample
//! maps. Skipped without `samples/`.

use std::path::Path;

use mappie_doc::vtt::{Line, Point, Uvtt};
use mappie_render::vtt::{self, Options};

/// Dungeondraft writes positions to six places and we round slightly
/// differently, so allow a little.
const CLOSE: f64 = 1e-4;

fn close(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < CLOSE && (a.y - b.y).abs() < CLOSE
}

fn same_line(a: &Line, b: &Line) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&p, &q)| close(p, q))
}

/// Exports `map` as Dungeondraft did for `export`, and checks they agree.
/// `unsaved_lines` are lines Dungeondraft's export has at the end that
/// aren't in the saved map.
fn compare(map: &str, export: &str, unsaved_lines: usize) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
    let (map, export) = (root.join(map), root.join(export));
    if !map.exists() || !export.exists() {
        eprintln!("skipped: no {}", export.display());
        return;
    }
    let dd = Uvtt::read(&std::fs::read_to_string(&export).unwrap()).unwrap();
    let (doc, _) =
        mappie_doc::import_dungeondraft(&dd_format::DdMap::open(&map).unwrap(), "map").unwrap();
    let options = Options {
        pixels_per_grid: dd.resolution.pixels_per_grid,
        baked_lighting: dd.environment.baked_lighting,
        ..Default::default()
    };
    let out = vtt::build(
        &doc.levels[0],
        &doc.grid,
        &doc.lighting,
        &doc.object_shadows,
        &options,
        |_| None,
    );
    // Dungeondraft's walls all meet where they should.
    assert_eq!(out.sealed, 0);
    let ours = out.file;

    assert_eq!(ours.resolution, dd.resolution);
    // Dungeondraft's keys; the rest are our own.
    assert_eq!(
        (
            &ours.environment.baked_lighting,
            &ours.environment.ambient_light
        ),
        (
            &dd.environment.baked_lighting,
            &dd.environment.ambient_light
        )
    );
    assert!(ours.environment.lighting.is_some());

    // The same walls, cut at the same doors, in the same order.
    let walls = dd.line_of_sight.len() - unsaved_lines;
    assert_eq!(ours.line_of_sight.len(), walls);
    for (a, b) in ours.line_of_sight.iter().zip(&dd.line_of_sight) {
        assert!(same_line(a, b), "{a:?}\nvs Dungeondraft's\n{b:?}");
    }

    assert_eq!(ours.portals.len(), dd.portals.len());
    for p in &ours.portals {
        let theirs = dd
            .portals
            .iter()
            .find(|q| close(p.position, q.position))
            .unwrap_or_else(|| panic!("no door at {:?}", p.position));
        assert!(close(p.bounds[0], theirs.bounds[0]) && close(p.bounds[1], theirs.bounds[1]));
        assert!((p.rotation - theirs.rotation).abs() < 1e-5);
        assert_eq!(
            (p.closed, p.freestanding),
            (theirs.closed, theirs.freestanding)
        );
    }

    assert_eq!(ours.lights.len(), dd.lights.len());
    for (a, b) in ours.lights.iter().zip(&dd.lights) {
        assert!(close(a.position, b.position));
        assert_eq!((a.range, a.intensity), (b.range, b.intensity));
        assert_eq!((&a.color, a.shadows), (&b.color, b.shadows));
    }
}

#[test]
fn matches_dungeondrafts_hideout_export() {
    compare("Dune Reavers Hideout.dungeondraft_map", "test.dd2vtt", 0);
}

#[test]
fn matches_dungeondrafts_outpost_export() {
    // The export was made after adding a light-blocking path that wasn't
    // saved.
    compare(
        "Dune Reavers Outpost - 328.dungeondraft_map",
        "test-2.dd2vtt",
        1,
    );
}
