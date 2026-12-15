use dd_format::DdMap;
use mappie_doc::{Color, Document, import_dungeondraft};

const MINI: &str = r#"{
    "header": {"creation_build": "1.2.0.1", "asset_manifest": [{"id": "AB12", "name": "Pack"}]},
    "world": {
        "format": 3, "width": 2, "height": 1, "next_node_id": "1f",
        "grid": {"color": "7f000000", "texture": "res://textures/grid/dotted_line.png"},
        "levels": {"0": {
            "label": "Ground",
            "environment": {"baked_lighting": true, "ambient_light": "ff434343"},
            "layers": {"100": "User Layer 1", "-400": "Below Ground"},
            "terrain": {"enabled": true, "texture_1": "res://t/a.png", "texture_2": "res://t/b.png",
                        "splat": "PoolByteArray( 255 )"},
            "walls": [{"points": "PoolVector2Array( 0, 0, 512, 0 )", "texture": "res://w.png",
                       "node_id": "11", "portals": [{"position": "Vector2( 256, 0 )",
                       "texture": "res://door.png", "point_index": 0, "wall_distance": 0.5, "node_id": "1d"}]}],
            "objects": [{"position": "Vector2( 10, 20 )", "texture": "res://o.png", "layer": 100},
                        {"position": "Vector2( 1, 2 )", "texture": "res://o.png", "node_id": "104"}],
            "roofs": {"shade": true, "roofs": []},
            "texts": [{"text": "hello"}]
        }}
    },
    "mod": {"EdgeBlurPatterns": {"data": {}, "palette": ["ffffffff"]}}
}"#;

#[test]
fn imports_mini_map() {
    // 4 slots x 2 cells x 16 samples of terrain weights.
    let json = MINI.replace(
        "PoolByteArray( 255 )",
        &format!("PoolByteArray( {} )", vec!["7"; 128].join(", ")),
    );
    let dd = DdMap::from_slice(json.as_bytes()).unwrap();
    let (doc, warnings) = import_dungeondraft(&dd, "mini.dungeondraft_map").unwrap();

    assert_eq!(doc.grid.world_size(), glam::Vec2::new(512.0, 256.0));
    assert_eq!(doc.grid.color, Color::rgba(0, 0, 0, 127));
    let level = &doc.levels[0];
    assert_eq!(level.ambient_light, Color::rgba(0x43, 0x43, 0x43, 255));
    assert_eq!(
        level.layers.iter().map(|l| l.z).collect::<Vec<_>>(),
        [-400, 100]
    );

    let terrain = level.terrain.as_ref().unwrap();
    assert_eq!(terrain.slots.len(), 4);
    assert_eq!(terrain.slots[0].as_deref(), Some("res://t/a.png"));
    assert_eq!(terrain.weights.len(), 128);

    // Wall portal is pulled into the level's portal list with its attachment.
    assert_eq!(level.walls[0].id, 0x11);
    let portal = &level.portals[0];
    assert_eq!(portal.id, 0x1d);
    let attach = portal.wall.unwrap();
    assert_eq!((attach.wall, attach.segment, attach.t), (0x11, 0, 0.5));

    // Missing node id gets a fresh one above every existing id.
    assert_eq!(level.objects[1].id, 0x104);
    assert_eq!(level.objects[0].id, 0x105);
    assert_eq!(doc.next_id, 0x106);

    // Text has content -> warned and kept; empty roofs and mod palette -> silent.
    assert!(warnings.iter().any(|w| w.contains("texts")), "{warnings:?}");
    assert!(
        !warnings
            .iter()
            .any(|w| w.contains("roofs") || w.contains("EdgeBlur")),
        "{warnings:?}"
    );
    assert!(level.unmodeled.contains_key("texts"));
}

#[test]
fn portals_snap_to_their_wall_position() {
    // `wall_distance` is stale for the first portal (the wall was split after
    // it was placed); the second sits exactly on a corner.
    let json = r#"{"header": {}, "world": {"format": 3, "width": 2, "height": 1, "levels": {"0": {
        "walls": [{"points": "PoolVector2Array( 0, 0, 256, 0, 512, 0, 512, 256 )",
                   "texture": "res://w.png", "node_id": "11", "portals": [
            {"position": "Vector2( 384, 0 )", "texture": "res://d.png",
             "point_index": 0, "wall_distance": 0.75, "node_id": "12"},
            {"position": "Vector2( 512, 0 )", "texture": "res://d.png",
             "point_index": 2, "wall_distance": 2.0, "node_id": "13"}]}]
    }}}}"#;
    let dd = DdMap::from_slice(json.as_bytes()).unwrap();
    let (doc, _) = import_dungeondraft(&dd, "portals.dungeondraft_map").unwrap();
    let attach: Vec<_> = doc.levels[0]
        .portals
        .iter()
        .map(|p| p.wall.map(|a| (a.wall, a.segment, a.t)))
        .collect();
    assert_eq!(attach, [Some((0x11, 1, 0.5)), Some((0x11, 2, 0.0))]);
}

#[test]
fn bad_terrain_size_is_dropped_with_warning() {
    let dd = DdMap::from_slice(MINI.as_bytes()).unwrap();
    let (doc, warnings) = import_dungeondraft(&dd, "mini").unwrap();
    assert!(doc.levels[0].terrain.is_none());
    assert!(warnings.iter().any(|w| w.contains("terrain weights")));
}

#[test]
fn unused_empty_terrain_slots_are_left_out() {
    // Slot 3 has no texture and isn't painted; slot 4 has none but is.
    let json = MINI.replace(
        "PoolByteArray( 255 )",
        &format!("PoolByteArray( {} )", vec!["200, 50, 0, 5"; 32].join(", ")),
    );
    let (doc, _) =
        import_dungeondraft(&DdMap::from_slice(json.as_bytes()).unwrap(), "mini").unwrap();
    let terrain = doc.levels[0].terrain.as_ref().unwrap();
    assert_eq!(
        terrain.slots,
        [
            Some("res://t/a.png".to_owned()),
            Some("res://t/b.png".to_owned()),
            None
        ]
    );
    assert_eq!(terrain.weights[..6], [200, 50, 5, 200, 50, 5]);
}

#[test]
fn save_load_round_trip() {
    let json = MINI.replace(
        "PoolByteArray( 255 )",
        &format!("PoolByteArray( {} )", vec!["9"; 128].join(", ")),
    );
    let (doc, _) =
        import_dungeondraft(&DdMap::from_slice(json.as_bytes()).unwrap(), "mini").unwrap();
    let bytes = doc.to_json().unwrap();
    let back = Document::from_json(&bytes).unwrap();
    assert_eq!(back.to_json().unwrap(), bytes);
    assert_eq!(
        back.levels[0].terrain.as_ref().unwrap().weights,
        vec![9u8; 128]
    );
}

#[test]
fn rejects_non_mappie_and_future_versions() {
    assert!(matches!(
        Document::from_json(MINI.as_bytes()),
        Err(mappie_doc::Error::NotMappie)
    ));
    let future = br#"{"format": "mappie", "version": 999}"#;
    assert!(matches!(
        Document::from_json(future),
        Err(mappie_doc::Error::TooNew(999))
    ));
}

/// Imports every map in `samples/` (skipped if the folder is absent).
#[test]
fn imports_sample_maps() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "dungeondraft_map") {
            continue;
        }
        let dd = DdMap::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let (doc, _) = import_dungeondraft(&dd, "sample").unwrap();
        let back = Document::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(back.levels.len(), dd.world.levels.len());
        assert_eq!(
            back.levels[0].objects.len(),
            dd.world.levels.values().next().unwrap().objects.len()
        );
    }
}
