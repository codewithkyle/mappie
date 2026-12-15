# Mappie: handoff notes

Status, decisions and roadmap for whoever picks this up next. Last updated 2026-12-13: tabletop export and vision-only blocking (item 30), not yet committed. v0.3.0 (`7110d5f`) has the water tool (item 29, `6d64bb5`), copy/paste and prefabs (item 28, `3522f9c`) and the cave tool (item 27, `81fc135`).

## What this is

Mappie is a private map editor that works with Dungeondraft's files. Dungeondraft (DD) is abandoned, and the user owns it plus hundreds of dollars of asset packs. Mappie is for the user's own non-commercial maps and will **never be published or redistributed**.

- **Map files:** Mappie saves its own `.mappie` format (JSON). It's based on DD's map format but free to diverge.
- **DD maps are import-only.** Never write `.dungeondraft_map` files.
- **DD asset packs (`.dungeondraft_pack`) must always load directly**, with no conversion step. This is non-negotiable; the packs are the user's investment.
- **Stack:** Rust with eframe/egui 0.37 and wgpu 30. Fully native, no webview. Tauri was dropped (WebKitGTK has weak GPU support and no compute), and Odin/raylib was considered. The user prefers native.
- **Platform:** Arch Linux on an AMD Phoenix iGPU (Vulkan).

## Ground rules (from the user, or agreed with them)

- **Commit only when the user asks.** End commit messages with the Co-Authored-By line from the system reminder.
- **Clean-room rule:** do not read or copy the `.cs` or `.shader` files inside `dd/Dungeondraft.pck`, and do not decompile `Dungeondraft.dll`. Work from file formats, assets (textures are fine) and observed behavior, such as DD's exports and maps saved by DD.
- **Pack flag:** many packs (Forgotten Adventures, 2-Minute Tabletop) set `allow_3rd_party_mapping_software_to_read: false`. The user decided to ignore it: private use, perpetual licences they paid for. Read those packs normally and **don't raise it again**.
- **DD mods won't carry over.** Mod data in maps is kept but not interpreted.
- **Reporting:** the user wants plain-language progress reports describing what changed and how it compares to DD, and wants to be asked before commits.

## Repository layout

```
Cargo.toml              workspace (resolver 3, edition 2024, publish = false)
dd/                     the user's Dungeondraft install (gitignored): Dungeondraft.pck = built-in assets
samples/                test data (gitignored): packs, 2 maps, DD reference exports (pictures and Universal VTT)
crates/
  dd-format/            Godot PCK v1 reader, .stex/GDIM texture decoding, DD map JSON (typed + `extra` passthrough)
  ddtool/               CLI: info, ls, cat, texture, verify, map, import, render, export-vtt
  mappie-doc/           the .mappie Document model, DD import, Color ("#rrggbbaa")
  mappie-assets/        AssetLibrary: DD built-ins + packs; first pack added wins on duplicate paths
  mappie-render/        wgpu renderer: meshes, texture cache, lighting, headless rendering
  mappie/               the egui app: panels, tools, undo/redo
```

### Sample data in `samples/`

- **Maps:**
  - `Dune Reavers Outpost - 328.dungeondraft_map`: the main benchmark, with lights, walls, portals and terrain.
  - `Dune Reavers Hideout.dungeondraft_map`: has simple tiles and a white ambient light.
- **Packs:** FA Objects A/B, FA Textures A/B, BB-118 City, BB-63 Dwarven, BW Baileywiki Shadows.
- **DD reference exports** (5120×2560, 128 px per cell):
  - `outpost-no-lighting.webp`: no grid, no lighting.
  - `outpost-lighting.webp`: DD's lighting, i.e. what we're replacing.
  - `dune-reavers-hideout-no-lighting.webp` (5120×3840): no grid, no lighting.
- **DD Universal VTT exports** (128 px per cell, lighting baked):
  - `test.dd2vtt`: the Hideout as saved.
  - `test-2.dd2vtt`: the Outpost plus a light-blocking looped path and a light-blocking object, both added before exporting and **not saved** in the map file. Its 16th wall line is that path.

## Build, run, verify

```sh
cargo test                       # ~300 tests; includes naga validation of every WGSL shader
#   and ui_tests.rs, which drives the real App via egui_kittest (skips without samples/dd)
MAPPIE_SHOT_DIR=<dir> cargo test --release -p mappie ui_tests   # also saves screenshots to look at
cargo clippy --all-targets       # kept clean
cargo fmt
cargo run --release -p mappie -- "samples/Dune Reavers Outpost - 328.dungeondraft_map"
#   run from the repo, dd/Dungeondraft.pck and samples/ are used unless --dd / --packs say otherwise
#   --settings <file> keeps settings somewhere other than ~/.config/mappie/settings.json (%APPDATA%\mappie\settings.json on Windows)
cargo run --release -p ddtool -- render "samples/Dune Reavers Outpost - 328.dungeondraft_map" -o out.png --width 5120 --no-grid
#   also: --cells x,y,w,h (crop in grid cells), --no-light, --light-size, --bounce, --bounce-reach, --brightness
cargo run -p ddtool -- texture <pack> <path> -o out.png   # -o is required
```

**Verification workflow:**
1. Render headless with `ddtool render`.
2. Compare against the reference exports with ImageMagick: `magick` for crops, side-by-side images (`-alpha off +append`) and PSNR.
3. Look at the images.

Unlit PSNR against the DD exports: Outpost about 26.4, Hideout about 27.5 (after item 9; 25.5 / 27.4 before it). Lit Outpost against `outpost-lighting.webp`: about 21.4 (20.8 before item 9).

**Windows build:** `.github/workflows/windows.yml`, run by hand from the Actions tab on `master` (other branches are skipped). It builds `mappie.exe` and attaches it to the run as the `mappie-windows` artifact for 30 days. The workflow doesn't run the tests.

## Done so far (by commit)

1. **`1478428`: dd-format and ddtool.**
   - The PCK reader uses positioned reads, so loading is thread-safe.
   - Texture decoding covers `.stex` and GDIM, with `.import` remapping.
   - All 2,149 built-in textures and every sample pack decode.
2. **`4b3dc64`: document model, asset library, renderer, map viewer.**
   - `.mappie` saves are atomic (temp file plus rename).
   - The app has a menu (Open, Save As, Quit, Fit, Grid), pan and zoom, a missing-texture report grouped by pack, and import notes.
3. **`48e7f3a`: fidelity fixes.**
   - Terrain uses height blending.
   - Wall textures no longer shear at mitered joints.
   - Doors and windows cut openings in their walls.
4. **`a67899d`: soft object drop shadows and simple tilesets.**
   - Drop shadows: settings for colour, opacity, softness, distance and angle, editable live in the side panel and saved in `.mappie`.
   - Simple tilesets draw. Smart tilesets are skipped with an import note.
5. **`85bbf04`: new lighting.**
   - Soft shadows that depend on light size.
   - Bounce light using radiance cascades.
   - Closed doors block light.
   - A Lighting panel with on/off, ambient colour, brightness, shadow softness, bounce and bounce reach.
   - A relight takes about 15 ms on Outpost and runs only when something changes.
6. **`31920fd`: editing foundation and the select tool.** See "Editing" below.
7. **`3363869`: Hideout rendering fixes.**
   - WebP alpha: many FA WebPs (e.g. shadow paths) are extended WebPs whose header omits the alpha flag; `image-webp` then drops alpha (solid black bands). `dd_format::texture::with_webp_alpha_flag` sets the flag when a `VP8L`/`ALPH` chunk exists.
   - Tiles only show inside room outlines (`level.shapes` → `Level::rooms`), clipped exactly to the polygon.
   - Object `custom_color` recolors reddish pixels per the pack's `custom_color_overrides` (`AssetLibrary::recolor_rule`; shader `recolor` in `sprite.wgsl`).
   - Wall `joint: 1` draws beveled corners.
8. **`4121acb`: path corners.** The Hideout building's `BW_Half_Shadow` loop has short 45° chamfer points between long sides; uniform Catmull-Rom overshot them into loops outside the building (stacked dark blobs). DD rounds such corners tightly, inside the turn (user-confirmed).
   - `smooth_curve`: cubic Béziers with handles along (next − prev), each handle `segment length × smoothness / 3` (equals uniform Catmull-Rom for even spacing). Centripetal Catmull-Rom was tried and still bowed out ~16 units.
   - Strips now have a centerline vertex (v = 0.5) per cross-section, and `trim_edge_loops` collapses an edge that doubles back on itself (crossing within `EDGE_LOOP_WINDOW` segments, or a backwards run). Only strict interior crossings count, so a closed wall's seam isn't mistaken for one.
   - PSNR unchanged (Hideout 27.41, Outpost 25.51); the building corners now match DD's shape.
9. **`0b96954`: sRGB-space blending, like DD (Godot 3 2D).** We used to blend in linear light, so a 25% black shadow gave ×0.87 where DD gives ×0.75; every translucent layer was too light.
   - Textures upload as `Rgba8Unorm` (premultiplied on encoded bytes, as before) so sampling returns encoded values. Tints, grid colour and the background are used as sRGB values. The recolour shader no longer converts.
   - The offscreen scene (Rgba16Float) holds encoded values. The blit decodes to linear before multiplying by light and re-encodes for the target. Bounce passes decode albedo with `albedo_to_linear` (light_common.wgsl). Light summing in sRGB terms is unchanged.
   - Building shadow now fades like DD's (0.77/0.78/0.80 vs DD 0.77/0.79/0.81). Unlit PSNR Outpost 25.51 → 26.39, Hideout 27.41 → 27.53; lit Outpost 20.78 → 21.36.
10. **`030ebe2`: walls are selectable; groups share toggles.** The user wants light blocking toggleable per path/wall/object (DD can't block light with paths, and FA's paths are richer than its walls). Paths and objects already had `block_light` (paths default off, as the user wants).
   - `Wall.block_light` (serde default true; DD walls always block). `build_occluders` skips walls without it.
   - `Kind::Wall` / `Element::Wall` (sorted between Object and Portal). Pick shape is the polyline at the texture's thickness, order (600, 4). The "Walls" pick filter is on by default.
   - `Target::selected()` adds the portals set in selected walls, so move/rotate/scale/delete/duplicate carry doors along (duplicates re-point at the new wall). Wall-attached portals don't scale (their opening doesn't), and `prune`/undo keep them out of the selection set.
   - Inspector: one wall shows "Blocks light". A same-kind group shows shared toggles (objects: Flipped/Shadow/Blocks light; paths and walls: Blocks light) as tri-state checkboxes; clicking sets all, as one undo step. Mixed kinds show only counts (the user said that's fine).
   - Investigated "a light-blocking path darkens its own top": mostly the other fence's legitimate shadow. The rest (~5%) is that occluder texels get no bounce. Giving occluder probes bounce (skip out of their own occluder in `light_cascade.wgsl`) brightened all wall tops and lowered lit Outpost PSNR 21.36 → 21.12 (our walls are already brighter than DD's), so it was reverted. A "leaving occluder" penumbra skip in `light_direct.wgsl` made no difference and was reverted too.

11. **`20d8f4f`: floor tiles are elements.** The user's big DD complaint: tiles from DD's building tool can't be selected, moved, resized or deleted, and deleted rooms leave hidden tiles behind forever.
   - `Tiles` element (`Level.tiles: Vec<Tiles>`, `Kind::Tiles`, first in `Kind` order, drawn under every layer): world-space `outline` + `holes`, `tileset`, `color` (tint), `origin`/`rotation` (where the tile pattern starts, so tiles move with the area), `wall` (the wall built around it).
   - Moving/rotating moves the origin too; scaling spreads the corners but tiles keep their size (that's "resize"). Selecting tiles brings their wall (and its doors) along for move/delete/duplicate; the wall alone can still be moved/edited without the floor.
   - Import (`mappie-doc/src/tiles.rs`, uses `i_overlay` for polygon booleans): each DD room (`level.shapes`) becomes one `Tiles` per (tileset, colour) painted in it, cut exactly to the room; a one-look room keeps its own outline points. A split room's wall goes to its biggest part. Painted cells outside every room (hidden in DD) are dropped with an import note (Hideout: 50). `.mappie` FORMAT_VERSION is 2; v1 files (cell grid + `rooms`) upgrade on open (`tiles::upgrade_v1`).
   - Picking: "Tiles" filter on by default (patterns were off until item 26). Dragging *unselected* ground (tiles or patterns) box-selects instead of moving it; click first to move it.
   - Unlit PSNR unchanged (Hideout 27.53, Outpost 26.39).

12. **`3c2d61a`: point editing, and tiles that stay on the grid.**
   - The user reported moving the Hideout room left it "½ a tile short" and suspected the grid. **The grid is right.** In the DD file the room is 4.5 × 4.5 cells, and its x edges sit at cells 11.29 and 15.79, off the grid (y edges are on half cells). DD's own export puts it there too. Snapping put one edge on the grid, so the other fell half a cell short, and the tile pattern (which moves with the room) drifted off the grid.
   - User chose: when a move includes tiles, snap the **tile origin to whole cells** (`GestureKind::Move { anchor, step }`, set in `grab`). Off-grid rooms keep their offset; tiles stay aligned. Duplicates of tiles offset a whole cell (`Target::duplicate_offset`).
   - **Point editing** (`mappie-doc/src/points.rs`, select tool): double-click a tile area or wall (or the inspector's "Edit points" toggle) to show its points instead of the transform box. Drag a point (snaps to half cells), double-click an edge to add one, Delete removes the picked point (never the element in this mode), Esc stops editing. A room's floor and wall share corners (matched by position within 0.01), so editing either moves both. Portals in an edited wall keep their `t` along their segment (and turn with it); when points are added or removed they re-attach to the nearest segment. Tile origin doesn't move, so tiles stay put.
   - kittest: `with_step_dt(1/30)` so two clicks count as a double-click (default step is 0.25 s, and each queued event is its own frame).

13. **`cdca127`: room tool.** Tools: Select (V) / Room (B), chosen in the side panel or the Tools menu; Esc with nothing in progress returns to Select.
   - Drawing (`mappie/src/room.rs`): drag for a rectangle, or click corners and finish on the first corner, by double-clicking the last one, or with Enter. Backspace drops the last corner. Corners snap to half cells (Ctrl inverts). Holding Alt when finishing cuts the shape out. egui counts *any* two quick clicks as a double-click, so only a double-click on the corner just placed finishes.
   - Side panel: searchable name lists of simple tilesets and wall textures from every loaded pack (`AssetLibrary::textures`, `room_assets`; `_end` wall caps and smart tilesets left out). Thumbnails came later (item 15). Defaults: the level's last walled room (`rooms::last_style`), else the first of each. A "Walls" checkbox; off = floor only, and walls are left alone.
   - Geometry (`mappie-doc/src/rooms.rs`, i_overlay): `add` joins every closed wall that overlaps the new shape into one wall around the union. The first old wall keeps its id; the others are removed. Floor with the same tileset and colour (and the same origin/rotation as the first one found) joins the new floor; other floor under it is cut away. Tiles that pointed at a joined wall point at the new one. `cut` takes the shape out of floors and closed walls; a room cut in two gets two walls, and each floor goes with the wall piece it overlaps most. Doors: re-attached to the nearest new segment if within 1 unit, otherwise removed; they turn only if the wall's *line* turns (not when a segment merely runs the other way). Only positive-area overlaps count (rooms that just touch stay separate). Hole contours become extra closed walls that no floor owns.
   - New walls: kind 0, joint 1 (bevel), normalize_uv, no shadow, blocks light (or copied from the first joined wall).

14. **`70d1ca0`: object tool and asset browser.** Tools: Select (V) / Room (B) / Object (O) (`app.rs` `TOOLS`).
   - Browser (`mappie/src/objects.rs`): every `/textures/objects/` asset in every pack (171k with the samples), in pack order then path. The search box needs every word to appear in the name, folder, pack name or tags. A tag combo narrows it. Shown as a virtualized 64-pt thumbnail grid (`show_rows`); hover shows name, folder and pack. The `Catalog` is built on a background thread at startup (about 0.3 s), with a spinner if the tool opens first.
   - Placing: click places the chosen asset at the cursor (snap off by default; Ctrl inverts), scale 1, layer 100 ("User Layer 1"), shadow on, block_light off (the most common values in the sample maps), and selects it. R / Shift+R turn ±90°, F flips; the panel has scale, rotation, layer (named layers combo), shadow/flipped/snap. Alt+click pick-up was **removed at the user's request**: in the Object tool, Alt only turns the object being placed (Alt+wheel), and Alt+click places like a plain click. The Portal, Light and Terrain tools still pick up with Alt+click. A see-through preview at real size, turn and flip follows the cursor; it was checked against the placed object.
   - **Wheel over the map** (added after item 24): Ctrl/Cmd+wheel scales the next object ±0.1 a notch (kept to hundredths, 0.1-8), Alt+wheel turns it ±5° (up = bigger / clockwise). It only applies with an object chosen. `ObjectTool::claim_wheel` reads the raw `MouseWheel` events (a trackpad counts 50 pt as a notch) before `Viewport::ui` runs, and the map doesn't zoom (`wheel_zooms`) from a claimed notch until egui's scroll settles or a plain notch comes. That's needed because egui spreads a notch over frames and its wheel state is private. `raw_input_hook` would be cleaner, but egui_kittest doesn't call it.
   - Thumbnails (`mappie/src/thumbs.rs`): worker threads (half the cores, 1–4) decode only what's on screen this frame. Requests for things scrolled away are dropped, and about 3000 are kept. Previews (≤512 px, plus the texture's real size) come first.
   - `AssetLibrary::thumbnail`: **packs ship their own thumbnails at `res://packs/<id>/thumbnails/<md5 of the full res:// path>.png`** (≤64 px; FA has them, BB/BW packs and DD's built-ins don't). Without one, the texture is shrunk with premultiplied averaging (`mappie_assets::shrink`).
   - `AssetLibrary::tags`: `data/default.dungeondraft_tags` is `{"tags": {name: [paths]}, "sets": {set: [tag names]}}`. Pack paths are relative to `res://packs/<id>/`; built-in ones are full `res://` paths. **FA Objects A's file has trailing commas**, so they're stripped before parsing. Tags merge across packs by name (952 tags). Sets are not used yet.
   - `AssetLibrary::textures()` now yields `(path, pack index)`.

15. **Room picker thumbnails.** `mappie/src/browser.rs` holds what the browsers share: `grid`, `list`, `cell`, `row`. The object browser now uses it too.
   - Floors are a 64-pt thumbnail grid. Walls are rows with a picture and name, because wall textures are about 25:1 (e.g. 2112×85): whole, they'd be a 2-pixel line in a cell, and packs' own thumbnails are as thin.
   - `thumbs::Form` = Thumb / Preview / Strip. A strip is the first part of the full texture, cut to 4:1 at full height (`mappie_assets::strip`) and shrunk to 128 px wide.
   - Each picker shows the current choice in a highlighted row above its search box, so it's visible even when scrolled away.

16. **Door tool.** Tools: Select (V) / Room (B) / Object (O) / Door (D).
   - Browser: `objects::AssetBrowser` (search, tag combo, grid) over `Catalog::new(lib, "portals")` (698 items with the samples); the object tool uses the same one. Both catalogs come from one background job.
   - Placing (`mappie/src/doors.rs`, `mappie-doc/src/portals.rs`): the preview snaps to the nearest wall within 1 cell, turns with it, and snaps along it to half cells (Ctrl inverts) by world position on the axis the wall mostly runs along. Red preview = doesn't fit. Openings stay on one segment and can't overlap (touching is fine), and stay 32 units back from corners if the segment has room. F flips; Alt+click picks up a door.
   - **Width:** `radius` = texture width / 2. Holds for every door in both sample maps (e.g. 369 px → 184.5), so it's taken as what DD does.
   - **Closed by default** only for files named door (not frames); windows, frames, portcullises and thresholds start open, matching the samples. Choosing an asset sets it; the panel's "Closed" checkbox overrides.
   - Wall-set doors are now selectable (`pick::selectable` is gone). A door in a selected wall or room is pruned from the selection, since it goes along anyway. `Target::rigid()` = what moves as a group, leaving out doors whose wall isn't moving. Dragging a lone door is `GestureKind::Slide` (can hop to another wall within 1 cell; stays at its last good spot otherwise); arrows nudge it along the wall; F turns it around (selected doors only, not doors that came with a wall); Delete takes only the door. No transform box for lone doors. Inspector: wall-set doors show only "Closed"; groups of portals share "Closed".

17. **Light tool.** Tools now include Light (L). `mappie/src/lights.rs`.
   - Browser: `Catalog::new(lib, "lights")` (75 shapes with the samples). Light textures are opaque white glows on black, and only the red channel is used as falloff.
   - Click places at the cursor; drag places at the press point with the range set by how far you drag (a drag under 0.5 cell keeps the range). Snap is off by default (Ctrl inverts), since the samples' lights aren't on the grid. R / Shift+R turn it; Alt+click on a light's icon picks up its settings. Light icons are drawn in this tool too (`select::paint_light_icons`).
   - Defaults: DD's `point.png`, range 5 cells, intensity 1, warm `#ffad58` (the samples' commonest colour), shadows on.
   - Preview: range circle plus the light's own texture tinted by its colour. Drawn with vertex alpha 0 so egui adds it instead of painting a black square. It's only an approximation; the real lighting updates on placing.

18. **Terrain tool.** Tools now include Terrain (T). `mappie/src/terrain.rs` (tool) and `mappie-doc/src/terrain.rs` (brush, undo).
   - Panel: the level's textures as rows (click or keys 1-4 chooses which to paint), Smooth blending, then Radius (cells), Strength, Softness, then a browser (`Catalog::new(lib, "terrain")`, 2,381 with the samples). Clicking in the browser replaces the chosen slot's texture everywhere it's painted, unless that texture is already in a slot, which just selects that slot. "Terrain on" turns terrain off, or adds it to a level without any. **Superseded by item 25** (layers).
   - Painting: press paints at once (not after a drag threshold). `[` / `]` resize, Alt+click picks the strongest texture under the cursor, Esc takes back a stroke in progress. Press and drag don't work while terrain is off or the slot is empty.
   - **`Stroke`:** each sample keeps the most coverage the brush has given it and blends from a snapshot taken when the stroke began, so overlap and frame rate don't change the result; a new stroke is what builds up. The brush runs along the segment between frames, so fast drags leave no gaps. Sample weights in the samples total about 254-255, so no normalising.
   - **Undo:** `Edit` has an optional `TerrainChange`: `Painted` keeps only the bounding box of the stroke, `Replaced` keeps the whole terrain (for the rare settings/texture changes).
   - **Renderer:** `Changed.painted` uploads just the touched samples each frame (`paint_terrain`), `Changed.terrain` rebuilds (`update_terrain`). Bounce light depends on the terrain, so lighting recomputes at the end of a stroke, not during.
   - `Form::Swatch`: a pack's own thumbnail with alpha forced opaque, because terrain alpha is height. `AssetBrowser::showing` picks the form. New searches now start at the top of the results.

19. **Object scatter.** `mappie/src/scatter.rs`, used by the object tool (`objects.rs`).
   - Click still places one; **dragging scatters** (dragging did nothing before, so there's no separate mode). The panel's Variation section (Turn Off / 90° steps / Any, Size ±%, random Flip) applies to clicks and drags; all off by default, so placing is unchanged until it's set. Scatter section: Spacing (default 1 cell) and Spread (0.5 cell).
   - Each object's dice (`Roll`) are rolled ahead and kept in the tool, so the preview shows exactly what lands next. Variation is applied on top of the panel's Scale, Rotation and Flipped. **Re-roll** (button under Variation, greyed out while all variation is off; key **Q**, not while dragging) rolls new dice for the preview. Shift+R was taken (turn −90°) and Space pans, hence Q.
   - `Trail` marks even steps along the drag whatever the frame rate. Each lands up to Spread from the drag, is dropped if off the map or within 0.7 spacings of another from this stroke (so scribbling doesn't pile them up), and snaps if Snap is on.
   - One drag is one undo step (`Edit::extend` builds it up across frames) and selects what it placed. Esc mid-drag takes it back (`Edit::undo`). `App::is_busy` blocks undo and tool changes during a drag.

20. **Export to an image.** File → Export Image… (Ctrl+E); `mappie/src/export.rs`.
   - Dialog: pixels per cell (16-512, presets 70/100/128/200/256, default 128 like the DD samples), PNG or WebP (both lossless), Grid (off by default), Lighting. It shows the resulting size and refuses over 500 MP or WebP over 16384 px a side. An extension typed in the file dialog overrides the format; a name without one gets it added. The level showing is what's exported; maps with several levels get the level's name in the suggested file name.
   - `Renderer::render_image` (in `headless.rs`, also behind `ddtool render`) draws pieces of at most 4096 px and joins them, because eframe's device stops at 8192 px. Tiling is pixel-identical to one big render (checked on Outpost at 5120 wide). The app and `ddtool` differ by at most 3/255 per channel, from the display format's sRGB encoding. BGRA display formats are swapped on readback.
   - Drawing happens on the UI thread (162 ms for 10240×5120). Encoding runs on a thread, and the status bar shows a spinner, then "Exported name". Saves go through `<name>.tmp` plus rename. `on_exit` waits for an unfinished export.
   - `ViewOptions.show_lighting` leaves lighting out without touching the map. Selection boxes and light icons are egui overlays, so they're never in an export.
   - Grid lines are about 1 px at any export size.
   - Tools now ignore keys while `panning` is set, which is also true under a dialog, so Delete can't reach the map behind one.

21. **UI pass: the sidebar is gone.** The user asked for this ("slamming everything into the sidebar is not something we can continue to tolerate") and chose the layout from three mockups. `mappie/src/panels.rs` (everything around the map), `theme.rs` (look, `section`, `form`, `icon_button`, `rail_button`), `help.rs` (shortcuts window, F1).
   - **Layout:** top bar (menus, undo/redo, level picker, grid and lighting switches, zoom). Left rail of tools (`app.rs` `TOOLS`, fixed place, icon over name). Asset column beside it, full height, only for tools that place assets. Right panel with two tabs: **Properties** (how the tool is set up, then "Selected" in *every* tool, so what was just placed can be changed without switching tools) and **Map** (lighting, shadows, level contents, problems, packs). Status bar: a one-line hint for what the tool can do right now (`App::hint`), errors (click to dismiss), missing-texture warning (click opens Map).
   - Each tool now has `assets_ui` (asset column) and `options_ui` (Properties). Picking a tool switches back to Properties.
   - **The map doesn't jump when panels open** (`Viewport`): a map still fitted re-fits so it stays whole; one the user has panned or zoomed stays still on screen.
   - The top-bar lighting switch is the map's own `lighting.enabled` (saved, marks the map changed), the same one as on the Map tab. One setting, on purpose.
   - **Wording:** the user knows DD's words. Room floors are "Floors", DD patterns are "Patterns", portals are "Doors" in anything the user reads.
   - Icons: Phosphor through `egui-pop-phosphor` 0.15 (fork of `egui-phosphor` for egui 0.37; font and constants only, no build script). Swap to upstream when it supports the egui in use.
   - `browser::grid` must set its spacing *before* `show_rows`, which works out the visible rows from it; otherwise jumping to an asset far down a long list misses.

22. **New Map, recent maps, adding packs in the app.**
   - **New Map** (`mappie/src/new_map.rs`, Ctrl+N, File menu, welcome screen): size in cells (default 20×20, typed in, 1-1000 a side, no presets by the user's request) and a starting ground (DD's grass, dirt, gravel, sand, or none). `Document::new` gives one "Ground" level with DD's eight named layers and white ambient. The map is "Untitled" (`OpenDoc.path` is `None`) and not dirty until edited; the first save asks where.
   - **Settings** (`mappie/src/settings.rs`): `~/.config/mappie/settings.json` (`$XDG_CONFIG_HOME` honoured) holds the DD path, pack folders/files, the last 10 maps and the prefab folder if it's been changed (item 28). A file that can't be read is left alone and nothing is saved over it that run. Under `cfg!(test)` there's no default path, so tests can't touch the real settings.
   - **Recent maps:** File > Open Recent and the welcome screen. Opening or saving puts a map on top. One that's gone is dropped from the list when clicked.
   - **Asset Packs window** (`mappie/src/packs.rs`; File menu, Map tab "Manage…", welcome screen): add folders (searched through subfolders, `find_packs`) or single packs, remove them (no files touched), set where DD's own assets are. Each folder says how many packs it held. Packs from `--packs` show as "this run only", are always on, and can't be removed.
   - **Packs are opt-in** (the user's requirement: never load every pack). The window is a searchable list of every pack found, one line each (tick, name, author, version), with Turn All On/Off and folder paths tucked under a collapsed "Locations". `settings.turned_on` holds pack ids; only those load, plus DD's own assets. `packs::load(&Wanted)` scans folders with `pack_meta` (header only), then loads what's on. A tick applies straight away in the background; changes made during a load set `packs_stale` and the load is redone, so the window never locks. Opening a map whose packs are found but off asks once ("Turn on this map's packs?", `map_packs`, `Document::used_packs`). Run from the repo with no `--packs`, `samples` is added as a location but its packs still start off.
   - **No restart:** `App::reload_packs` reads everything on a thread (`packs_job`), then `use_library` swaps library, catalogs, thumbnails, and clears the renderer's textures before reloading the level, so newly found textures appear and removed ones show as missing. It waits for any drag on the map to end. Tools drop chosen assets that are gone (`assets_changed`), and browsers forget index-based results (`forget_results`).
   - **Same pack twice:** `add_pack` leaves out a second copy with the same id.
   - **`Document::note_packs`** on save records the packs a map uses, so a missing one can still be named under Problems.
   - The panic-on-missing-glyph behaviour is kittest's only; the real app draws a box. Don't put characters Ubuntu-Light lacks (such as →) in UI text or tests fail.

23. **Resizing the map.** Edit > Resize Map… or "Resize…" on the Map tab; `mappie/src/resize.rs` (dialog), `mappie-doc/src/resize.rs` (`Margins`).
   - The dialog gives each side a number with − and + (negative takes cells off), a picture of what's kept, added and cut, the resulting size, and what will be removed. Each side is limited so the map stays 1-1000 cells.
   - Applies to every level. The map's top left is the world origin, so adding to the top or left moves everything; whole-cell moves keep tiles on the grid.
   - **Shrinking removes only what has nothing left on the map**, and the dialog says how much first. Objects, lights and freestanding doors count by their centre; floors, walls, paths and patterns by their bounds. Anything partly on stays whole, so it overhangs the edge in the editor and is cut off by exports. Doors in walls go with the wall.
   - **New terrain** is all the one texture most of the old edge was, so a repainted or imported base carries on. Painted ground running off the old edge meets it with a hard line.
   - **Undo:** `Edit.resize` keeps every level whole (a resize touches everything) and redo recomputes it. `App::undo` does a full `load_level` and re-fits the view.
   - Not moved: `unmodeled` DD data (roofs, DD's water, text), which aren't drawn yet. Mappie's own water (item 29) is resized with the map. When those get implemented, resized maps will need handling.
24. **Wall and path tools; "Doors" became "Portals" in the UI** (doors and windows; the code still says `Tool::Door`/`DoorTool`). `mappie/src/line.rs` is the point-by-point drawing they share (drag = a finished straight run, clicks = any shape, Enter or double-click on the last point finishes, click the first point closes; a sloppy drag mid-line counts as a click). `walls.rs` (W, snaps to half cells, walls not owned by a room) and `paths.rs` (P, no snapping by default).
   - **Path defaults:** width is the art's own height until changed (matches the sample maps: 256 and 1024 wide on art that tall), smoothness 1.0 as DD's paths have, layer 100 like objects. Choosing another texture resets the width.
   - **Sides matter** (a cliff has a top and a bottom): the v = 0 edge is on the left of the drawing direction, so left to right puts the art's top up. F flips while drawing, and F in Select swaps a finished path's sides, both by reversing the points. The preview is a see-through ribbon of the real art, cut at each repeat because egui previews clamp.
   - A path's `transform.position` is its first point, with the points relative to it, so the inspector shows something sensible.
   - **Change artwork:** a button in the Selected section showing the current art, for walls or paths (one or many, all of one kind), in any tool. It opens a floating menu (`panels::art_menu`, an egui `Popup`) with the shared `room::picker`; **the user rejected a list inside the Properties panel**. Choosing applies and closes; Esc or clicking away only closes (`art_was_open` makes that frame count as modal so the map doesn't react). A path whose width equals its old art's height takes the new art's height; a custom width stays (`inspector::with_art`). **Floors** (`Tiles`) offer it too, as a thumbnail grid of simple tilesets (the room tool's list); only the tileset changes, so outline, origin, tint and the room's wall stay. Portals and objects don't offer it yet (patterns do since item 26).
   - **Point editing covers paths** (`points.rs`). `rings` gives world-space points, converting through the path's transform; writes go back through `stored`. Adding a point follows the drawn curve (`select.rs::curve_of`), not the straight line between points. Path points move freely and only snap with Ctrl, unlike walls and floors, because paths are drawn freehand.

25. **Terrain layers** (the user's rework of item 18). Terrain is any number of layers (`MAX_SLOTS` = 64 in `mappie-doc/src/terrain.rs`), not DD's 4 or 8. Mappie only saves `.mappie`, so nothing has to fit DD.
   - **Starts with one untextured layer** (`None` slot, drawn mid-gray, shown in the list with a gray swatch): "Terrain on" for a level without terrain, and New Map's default ground. New Map's Ground choices are Untextured (default, works without DD), Grass/Dirt/Gravel/Sand (one layer of it, only with DD's assets), None (no terrain).
   - **Asset column:** "Layers" with + (adds an untextured layer at the end and chooses it) and trash (removes the chosen layer; disabled at one layer; also right-click a row). Rows are click to choose, **drag to reorder** (egui DnD payload `LayerDrag`, a drop line in the nearest gap, the list scrolls near its edges). The list scrolls past 45% of the column. Below it the browser: "Swap X for" or "Pick a texture for this layer". Keys 1-9 choose the first nine. Untextured layers can be painted.
   - **Model:** `Terrain::add_slot` / `remove_slot` / `move_slot` re-interleave the weights. Moving carries the paint with the layer. Removing gives its weight to the layers it was mixed with, in proportion, and where nothing else was, to the first layer left. Order doesn't change how terrain looks (weights are normalized; painting replaces), it's for the user's organizing. Each change is one `TerrainChange::Replaced` undo step.
   - **Import** drops DD slots with no texture and no weight, so a 4-slot map using two shows two layers. 8-slot maps now draw all eight.
   - **Renderer** (`mappie-render/src/terrain.rs`, `shaders/terrain.wgsl`): all slot textures in one `texture_2d_array`, each resampled (bilinear, wrapping round the edges so it still tiles) to one square side = the biggest texture's, max 2048, halved until all layers fit in 512 MB. The uniform holds each slot's real size, which is its repeat in world units. Weights are a `texture_2d_array` of RGBA8 layers, four slots each (`Terrain::rgba(grid, region, group)`). The shader loops over the slots and skips zero-weight ones with `textureSampleGrad`. `LayerCache` keeps decoded images and built layers so a change doesn't redo them. Outpost renders as before except ~1,200 pixels along the lava edge (its 584×574 texture is resampled now).

26. **Pattern tool** (A, after Room on the rail; `mappie/src/patterns.rs`). Fills any shape with floor tiles as a `Pattern` element, apart from rooms (no wall, no joining).
   - **Drawing** is the room tool's, now shared in `mappie/src/polygon.rs` (`Polygon::update` returns the finished corners, `paint` draws in a given colour): drag for a rectangle, click corners and finish on the first, double-click the last or Enter; Backspace, Esc. Snaps to half cells (Ctrl inverts). Shapes without area are ignored. The room tool keeps Alt to cut.
   - **Asset column:** the packs' `/textures/patterns/` art (normal and colorable) **plus** the floor tilesets (`/tilesets/simple/`), one list sorted by name with one search (`App::pattern_textures`, `room::LineAssets::patterns`). Patterns were left out at first; GitHub #4 added them (FA ships ~2,600, incl. 25 cobblestones the user thought were missing). **Terrain textures are deliberately not offered** (user: "just the patterns folder"); their alpha is a height map, so they'd need opaque drawing first. Colorable patterns draw untinted (no colour control yet). Default: the level's last pattern's art if it's on offer, else the first floor tileset. Properties: Layer (default 100 like DD's patterns), Snap.
   - **New patterns** have `transform` at the world origin and world-space points, like DD's (all 15 Outpost patterns have position 0), so their tiles line up with room floors.
   - **Tiles move with the pattern:** the texture is laid from `transform.position`, turned by `transform.rotation` (`mesh::pattern`). DD imports have position 0, so they draw as before. Moves snap the position to whole cells (`grab`), and copies go a whole cell (`duplicate_offset`, any ground), so tiles stay on the grid. Scaling spreads the shape and the tiles keep their size.
   - `Pattern::shape()` / `outline()` (mappie-doc) give the world polygon; `Transform::apply_all` is public.
   - **Selected:** "Change artwork" offers the same list as the tool (`inspector::art` / `with_art`); floors keep the tileset-only list. Point editing (`points.rs`) covers patterns: the outline is one closed ring through `shape()`, snapping to half cells like floors.
   - **Picking:** the Patterns filter is now **on by default**, so the user can select what they draw. That also makes imported DD patterns clickable.

27. **Cave tool** (C, after Terrain on the rail; Part A of `specs/02-caves-and-water.md`). `mappie/src/caves.rs` (tool), `mappie-doc/src/area.rs` (painted areas), `mappie-doc/src/cave.rs` (cave model, undo, DD reading), `mesh::build_cave` / `build_cave_occluders`.
   - **Painted areas** (`area::Mask`, the shared foundation water will reuse): 8 samples per cell, a byte each (0 out, 255 in), saved run-length encoded plus base64. `Stroke` paints/erases/smooths like the terrain brush (max coverage per sample, blends from the start of the stroke); `fill` fills or empties a polygon, anti-aliased so the outline follows it exactly. `outlines` is marching squares at 127.5 then Douglas-Peucker (0.2 sample): closed loops with the **inside on the right** (y down), so outer edges and holes go opposite ways. Square corners round off by about half a sample. Outlines are rebuilt whole on every change (no 16×16 tiling yet); fine on sample-sized maps.
   - **`Cave`**: `area` and `entrances` masks, `texture` (floor), `wall_texture`, `ground_color`, `wall_color`, `shading`, `block_light` (default on), `fill_outside`. A mask that doesn't fit the grid isn't drawn; the tool fits it (as an undo step) before painting.
   - **Drawing** (all in the scene mesh, before tiles, so under floors, patterns and everything else): optional solid rock quad (wall colour), floor polygons with holes (earcut, one texel per unit, tinted), an edge-shade strip (built-in `mappie:edge-shade` texture, black at the edge fading inward over ¾ cell, alpha = `shading`), then the wall strip: **DD's own cave wall art** (`res://textures/caves/{rocky,colorable}/wall.png`) at its native height, v = 0 outside, so the art's pebbles and shadow face into the cave. No wall texture = plain band of wall colour (`mappie:white`). Built-in textures live in `TextureCache` under the `mappie:` prefix. The spec's procedural jagged band was replaced by the wall art.
   - **Entrances**: the outline is resampled every ⅛ cell; points where the entrance mask is ≥ half are open, and the wall, shading and light blocking skip them (runs end square).
   - **Light**: `build_cave_occluders` is a white strip half the wall's width (at least ¼ cell) along the non-entrance edge. Headless test `mappie-render/tests/caves.rs`: inside brightness 99 unblocked, 0 walled, 98 with an entrance facing the light.
   - **Tool**: modes Paint / Erase / Smooth / Shape (the room tool's polygon drawing; Alt when finishing cuts) / Entrance. Right-drag or Alt does the opposite. `[ ]` size, Esc takes back a stroke. Asset column: Floor (DD cave floors, then every simple tileset) and Walls (DD cave walls); default rocky. Properties: brush, then the cave's colours, shading, Blocks light, Solid rock outside, Remove cave. Colour and slider drags merge into one undo step (`History::push_merging` now also merges `CaveChange::Replaced`).
   - **Undo**: `Edit::cave` with `CaveChange::Painted { part, MaskChange }` (only the touched samples) or `Replaced` (settings, creating the cave on the first stroke, removing it).
   - **Resize** moves both masks with the map and drops the raw DD bitmaps.
   - **DD import is a guess, unverified**: the bitmap is 1 bit per sample on a (4w+3)×(4h+3) grid (the only fit for both sample maps' byte counts, 1692 and 2507), read as quarter-cell corner samples with a 1-sample border, LSB first like Godot's `BitMap`. Both sample maps' caves are empty, so it's never been seen working. Imports warn and keep the raw bitmaps. **Needs a DD map with a known cave shape and entrance to check.** DD floors `…/floor.png` get the matching `…/wall.png`.
   - Decisions on the spec's open questions (made without the user, revisit if wanted): 8 samples per cell; caves cover terrain rather than cutting it.
   - Not done from Part A: selecting the cave with the Select tool (its settings are in the Cave tool's Properties), "fill room", per-tile outline caching, tapered wall ends at entrances, a texture for "solid rock outside" (it's a flat colour).

28. **Copy/paste and prefabs** (`specs/03-copy-paste-and-prefabs.md`, both parts). `mappie-doc/src/clip.rs` (model), `mappie/src/place.rs` (placing under the mouse), `mappie/src/prefabs.rs` (library, tool, save window, pictures).
   - **`Clip`**: elements by kind, relative to `anchor` (middle of the copied bounds, snapped to whole cells if there's floor or pattern, else half cells), plus `cell_size`, the `packs` used (id and name) and the named `layers` used. Plain JSON (`"mappie_clip": 1`). `from_selection` brings along a floor's wall and a wall's doors, like the select tool does. `paste` gives new ids and remaps wall references; a door whose wall wasn't copied is **set into a wall within ¼ cell of where it lands, if one has room** (`portals::find_spot`), otherwise it stands free (the spec said always free; seating it makes "a door with a torch either side" prefabs work). A floor whose wall wasn't copied has none. Missing layers are added to the level (not undone by undo: a leftover layer name is harmless). A different cell size scales positions and sizes by the ratio; light ranges are already in cells, door openings follow the cells but not the user's scale.
   - **Clipboard**: Ctrl+C / Ctrl+X / Ctrl+V / Ctrl+Shift+V, also in the Edit menu. eframe now has its `clipboard` feature on (it was off, so text fields couldn't reach the system clipboard either). winit turns those keys into `Event::Copy/Cut/Paste(text)`, not key presses; `App::clipboard_shortcuts` handles both (keys paste `clip_text`, the last copy made here, which is also what the menu's Paste uses since egui can't read the clipboard on demand). Text that isn't a clip is ignored. Ctrl+V with the mouse over the map follows the mouse (`App::pasting`, a `place::Pasting`) until clicked; off the map, or with Shift, it goes back where it was copied from. While pasting, the tool's own map handling doesn't run; Properties shows a Pasting section. Esc drops it.
   - **Placing** (`place::Placer`, shared by paste and the Prefab tool): see-through preview (objects and doors as their pictures, floors, patterns and walls as outlines, paths as a band, lights as their reach), R / Shift+R turn 90°, Ctrl+wheel scale and Alt+wheel turn like the object tool (the wheel code is now `objects::Wheel`), snapping to whole cells with floor else half cells, Ctrl inverts. One click is one undo step and selects what was placed, leaving out a room's wall and doors in walls (they go along anyway).
   - **Prefabs**: one `<name>.mappie_prefab` per prefab, a clip plus `name`, `created` (Unix seconds) and `thumbnail` (base64 PNG). Library folder: `settings.prefab_folder`, else `~/.local/share/mappie/prefabs` (`$XDG_DATA_HOME`) or `%APPDATA%\mappie\prefabs`; subfolders are categories. Read on a thread (`App::scan_prefabs`) at startup, when the Prefab tool is chosen, after Mappie changes the library, and with the Refresh button. **Not watched**: files added from outside show on the next of those.
   - **Saving**: Edit > Save Selection as Prefab…, or the button under Selected in Properties (any tool). Name (one object suggests its asset's name) and folder (typed, or picked from the folders already there); an existing name warns and the button says Replace. Names and folders are made safe for file names and can't leave the library.
   - **Pictures** (`prefabs::thumbnail`): a second `Renderer` (`App::thumb_renderer`, dropped when packs change) draws the clip alone on a little map framed on its pieces (sprite sizes from the main renderer), 256 px on the long side. Without lights it's drawn over black and over white and matted into a see-through PNG (`Renderer::set_background`); with lights it's lit over the source level's ambient, opaque.
   - **Prefab tool** (K, after Object): asset column with search (name, folder, asset file names, pack names), a folder filter, a count and Refresh, and a grid of pictures with the name along the bottom. Right-click: Rename…, Move to Folder…, Show in File Manager, Delete… (asks). Properties: what's chosen, its packs, Scale / Rotation / Snap, and the Library folder with Change Folder… and Open. Each click places another.
   - **Packs**: choosing a prefab or pasting checks the packs it uses (`prefabs::pack_state`). Ones found but off bring up the existing pack question, worded for the prefab or paste (`packs_question`); "Leave Off" isn't asked again this run (`declined_packs`, only for prefabs and pastes, maps still ask). Ones not installed are named in the status bar (`App::notice`, a dismissable warning line) and listed in Properties as "(not installed)". Pieces from missing packs still paste and show as missing.
   - Decisions on the spec's open questions, made without the user (revisit if wanted): K for the tool; prefabs keep each piece's layer; the library is in the data folder. Ctrl+D still has its own duplicate code (not rebuilt on clips).

29. **Water tool** (H, after Cave on the rail; Part B of `specs/02-caves-and-water.md`). The user asked for **our own water and shaders, not DD's assets**: it's all drawn by `mappie-render/src/shaders/water.wgsl` from the painted area. `mappie-doc/src/water.rs` (styles, undo), `mappie-render/src/water.rs` (GPU side), `mappie/src/water.rs` (tool).
   - **`Water`** (`Level.water`): `area` (an `area::Mask`, like caves), `deep_color` / `shallow_color` (sRGB; **alpha is how much it hides what's beneath**), `depth` (cells from the shore to fully deep), `wet_edge` + `wet_color` + `wet_width` (darker ground just outside), `foam` + `foam_color` + `foam_width`, `ripples` 0..1, `shine` 0..1. `water::Style` is a ready-made look (colours only): Pond (the default), Deep lake, Tropical, Swamp, Sewer, Icy.
   - **Distance to the shore**: `Mask::signed_distance` (exact Felzenszwalb–Huttenlocher distance transform on the CPU, in samples, positive inside; samples next to the edge use their own value so soft edges stay smooth; capped). The renderer uploads it in cells as an `R16Float` texture (`water::REACH` = 16 cells), rebuilt whole in `build_geometry` on every change (a few ms on sample maps). The spec said a GPU jump flood; the CPU transform is exact, simpler and testable.
   - **Shader** (`fs_water`, a map-sized quad like terrain, premultiplied blend): edge anti-aliased on the distance; colour from shallow to deep over `depth` (wobbled a little by noise); ripples are gradient noise: a fake surface slope shades the water and adds small glints, and "caustic" light lines (where two noise fields cross zero) brighten the bottom, mostly where shallow; foam is a broken band just inside the shore; the wet edge fades out over `wet_width` outside. Detail fades when a pixel is more than ~0.04 cells, so zoomed-out water doesn't shimmer. No textures at all.
   - **Draw order**: `mesh::build_level_parts` splits the level: cave, floors (`Tiles`) and every layer up to "Below Water" (−100, `mesh::BELOW_WATER`) draw under the water; everything above (patterns at 100, objects, walls) over it. **Floors are under water, not over it as the spec said**, so a flooded room works (DD also floods floors). Things on "Below Water" show through, tinted.
   - **Lighting**: water isn't an occluder. The albedo bake draws the scene with `Globals::bake` = 1, where water skips ripples and multiplies its colour by `1 + 1.5 × shine`, so bounce light near water picks up its colour. Headless tests `mappie-render/tests/water.rs`: deeper is darker, wet edge darker than ground, an object on "Below Water" is tinted but one on layer 100 isn't, light crosses the pond unchanged.
   - **Moving water**: `Globals::time` (from `ViewOptions::time`). Off by default; View > Moving Water (`settings.moving_water`, remembered) sets the time each frame and asks for constant redraws while the level has water with ripples. Exports and prefab pictures are always still (time 0).
   - **Tool**: modes Paint / Erase / Smooth / Shape (Alt when finishing cuts), right-drag or Alt does the opposite, `[ ]` size, Esc takes back a stroke. Asset column: the looks as swatches (shallow to deep over sand); choosing one changes the level's water (one undo step) or sets the look for new water. Properties: brush, then Deep, Shallow (with opacity), Depth, Ripples, Shine, Foam (colour, width), Wet shore (colour, width), Remove water. Undo: `Edit::water` with `WaterChange::Painted(MaskChange)` or `Replaced`; slider and colour drags merge.
   - **Shortcuts window** (`help.rs`): rows now wrap within their column (they used to overlap the next one); new "Cave and Water" group; "Prefab and pasting" moved to the first column.
   - Not done: reading DD's water (neither sample map has any; it stays in `unmodeled`, **needs a DD map with a pond and a river**); selecting water with the Select tool (its settings are in the Water tool); refraction (bending what's beneath would need a copy of the scene so far); more than one water style per level; water in clips and prefabs (like terrain and caves).

30. **Tabletop export (Universal VTT) and vision-only blocking** (`specs/01-vtt-export.md`, with the user's decisions written in).
   - **`Blocks`** (`mappie-doc`): `None` / `Vision` / `LightAndVision` replaces `block_light: bool` on `Wall`, `PathElement`, `Object` and `Cave` (field `blocks`). It reads the old `block_light` true/false (serde alias plus `BlocksRepr`), so older `.mappie` files and prefabs load; DD's `block_light` imports the same way. Only `LightAndVision` is an occluder (`build_occluders`, `build_cave_occluders`). Vision only is for hedges, curtains and smoke: light passes, players can't see past it at the table.
   - **UI:** a "Blocks" dropdown (`inspector::blocks_ui`) in Properties for walls, paths and objects (groups show "Mixed"), and "Rock blocks" in the cave panel. Undo label `inspector::BLOCKS_UNDO`. Vision-only blockers are drawn dashed teal (`select::paint_vision_only`, `VISION_ONLY`) when selected or hovered with the Select tool (`SelectTool::hovered`), and all of them while Export for Tabletop is open.
   - **File** (`mappie-doc/src/vtt.rs`, `Uvtt`): serde structs in DD's key order; points in cells rounded to 6 places (`Point::cells`, used for everything, so the same spot is always written the same); colours `aarrggbb` (`vtt::hex`); `format` stays 0.3. **Our own top-level keys `vision_only_line_of_sight` (walls, paths) and `vision_only_objects_line_of_sight` (object outlines)** (the user chose top-level keys, not a `"mappie"` section; objects got their own key at Tabletopper's request so "leave out" mode still tells objects from walls) are always written, empty if none. With "as full walls" (default) those lines are *also* in `line_of_sight` / `objects_line_of_sight` respectively with identical points; the user's own tabletop treats a line equal to one in our matching key as vision only.
   - **Geometry** (`mappie-render/src/vtt.rs`, `vtt::build`): walls cut at **every** portal (open or closed) via the shared `mesh::wall_gaps` / `wall_distances` / `subtract_gaps`; a looped wall with openings comes out with the wrapped run first (from the last opening round to the first), exactly as DD; without openings it repeats its first point. Portal bounds are `center ∓ radius·direction` along the wall segment, rotation = that direction; portals in walls set to Nothing are skipped; freestanding ones use their transform (radius × scale.x). Light-blocking paths go in `line_of_sight` (as DD), looped ones closed (DD leaves them one step open). Objects: the sprite's `AlphaMask` traced with `area::Mask::outlines` (outer loops only, specks dropped), simplified to ≤ 24 points with `area::simplify_ring`, then mirrored/rotated/scaled like `pick::Quad`; no mask → its rectangle. Caves set to block export their rock edges (`mesh::cave_edges`, thinned) with the walls. Lights: intensity × `Lighting::brightness`.
   - **Picture:** always **lossless WebP** (user decision: apps that can't read WebP aren't supported), `vtt::encode_webp`; 16384 px limit checked in the dialog. `image-webp`'s lossless encoder is simple: Outpost 24.7 MB vs DD's 30 MB PNG, Hideout 27.7 vs 40 MB.
   - **App:** File > Export for Tabletop… (Ctrl+Shift+E) opens the export dialog with "Universal VTT" as a third format (`export::Format::Vtt`; saves as `.uvtt` by default, as the user asked; `.dd2vtt` also accepted): own pixels per cell (default 140, `Tabletop`), Bake lighting (default off), Include (walls and cave rock, doors and windows, lights, blocking paths and objects), "Vision-only blockers in other apps: As full walls / Leave out". The geometry is built on the main thread (needs the renderer's masks), WebP + JSON + write on the export thread; the status bar says e.g. "Exported map.uvtt: 15 sight lines, 7 doors, 10 lights". **Export settings are now remembered between runs** (`settings.export`).
   - **ddtool export-vtt** `<map> -o out.uvtt [--ppc 140] [--baked] [--grid] [--leave-out-vision-only] [--level N]`.
   - **Checked against DD:** `mappie-render/tests/vtt.rs` imports both sample maps and matches DD's exports: every wall line (same order, within 1e-4), door and light, plus resolution and environment.
   - Not done: one file per level for multi-level maps (exports the current level, like images); not yet tried in Foundry's importer.
31. **Tabletop export, round 2** (feedback from the user's own tabletop app, Tabletopper, which imports our `.uvtt`; the user picked items 1–5 plus the lighting-off fix and **parked lossy WebP**, which would need libwebp).
   - **Portal kind:** `mappie_doc::PortalKind` (Door / Window / Archway) in `Portal::kind: Option<PortalKind>` (None = guess, not saved); `Portal::kind()` falls back to `PortalKind::guess(texture)` on the path after `/portals/`. A "Kind" dropdown in Properties (undo "Edit kind"). Written as the portal's `kind`; `closed` unchanged.
   - **Ids:** each exported portal and light carries its element `id` (stable across edits), so the tabletop can keep door state.
   - **`software: "Mappie"`, `software_version`** at the top of the file (after `format`). `image` stays last (a test checks key order).
   - **Sealing** (`mappie-render/src/vtt/seal.rs`): `vtt::build` now returns `vtt::Export { file, sealed, gaps }`. Loose ends under `SNAP` = 0.1 cells from a line (or their own line once ≥ 1 cell and 3× the distance round) move onto it (onto a vertex if about as near, else 0.002 cells across). Ends at door bounds, and ends whose last segment already crosses a line, stay put. Loose ends inside the map 0.1–`NEAR` (2) cells short are `Gap`s unless the line meets something within 2 cells of the end. The Hideout's rock-island cliff (an open DD path) is sealed; its left cliff's 1.48-cell hole at (9.79, 24) is reported. DD's sample walls need no sealing (the comparison test asserts `sealed == 0`).
   - **App:** `App::tabletop_check` (`export::Check`) is rebuilt while the tabletop dialog is open when its options change; it says how many slits it closes and lists gaps in orange, ringed on the map (`select::paint_gaps`). ddtool prints them too.
   - **Lighting off** → ambient `ffffffff`, no lights, `baked_lighting` false; the dialog's Lights box is greyed.
   - Answers given to Tabletopper: `range` = radius where light ends; `intensity` scales brightness only; falloff is the light's texture (default `point`: ~1.00, .88, .55, .44, .38, .31, .25, .19, .13, .07, 0 at each tenth of the radius; `soft` linear); lights add to ambient in sRGB, ^2.2, multiply the map; light alpha ignored by Mappie.
32. **One-way blocking** (the user's request, also asked for by Tabletopper; walls and paths only, and the direction applies to light as well as sight).
   - **Model:** `mappie_doc::BlockedSide` (`Both` / `Left` / `Right`) in `Wall::blocked_side` and `PathElement::blocked_side`, saved as `blocked_side` only when not Both. Relative to the order the points were drawn: walking first to last with y down, `Left` stops what's on your left (viewers there can't see across, lights there don't shine across). Stored as a flag rather than reversing the points, as a path's point order is also its texture's side; the select tool's Flip (F) reverses a path's points, so its direction turns with its texture. `rooms::keep_side` flips it when a room edit rebuilds a wall whose points now go round the other way. `mesh::blocked_on_right` reverses a line so the stopped side is on the right; everything downstream uses that convention.
   - **UI:** Properties → "Direction": Both ways / One way, plus a Flip button (one element or a same-kind group; greyed when it blocks nothing; One way starts as `Right`). Undo labels `inspector::SIDE_UNDO` / `FLIP_SIDE_UNDO`. White arrows across selected or hovered one-way lines (all of them while the tabletop dialog is open), every 44 points, pointing the way sight and light get through (`select::paint_one_way`, lines from `vtt::one_way_lines`).
   - **Lighting:** one-way walls and paths are left out of the occluder mask; `lighting::one_way_segments` uploads their centre lines (`mesh::one_way_occluders`, walls cut at open doors) in texels, with each segment's joined neighbours. `light_one_way.wgsl`: direct light is 0 when a segment with the light on its right and the texel on its left lies between them, softened only at loose ends and silhouette corners; the cascades cut a ray where it crosses a segment left to right (checked from the probe, not just the interval start) and skip upper probes across one in the merge. Without that last pair bounce light leaked a cell into a lit plateau. Headless test `mappie-render/tests/one_way.rs` (open 75, both ways 0, stopping the light's side 0, the other side 73–75).
   - **File:** `one_way_line_of_sight`, after `vision_only_objects_line_of_sight`, always written. Each line is also in `line_of_sight` or `vision_only_line_of_sight` with identical points in the same order (other apps see a two-way wall); points run so the stopped side is on the right. ddtool prints the count.
33. **Lighting and drop-shadow settings in the tabletop file** (GitHub #3: the user's tabletop lit maps badly without bounce light). Our own keys inside `environment`: `lighting` (`vtt::LightingSettings`: `light_size` and `bounce_reach` in cells, `bounce`), written whenever the map's lighting is on, baked or not; `object_shadows` (`vtt::ShadowSettings`: `aarrggbb` colour, offset and blur in cells), written when `mesh::casts_shadows`. Brightness stays folded into each light's intensity. The doc comments on those structs spell out Mappie's light model (sRGB-encoded sum then gamma 2.2, disk-sized soft shadows, bounce = linear albedo × direct light × `bounce`, fading `exp(-d / bounce_reach)`) for apps that relight. `vtt::build` takes the map's `DropShadow`. The DD comparison test checks only DD's two environment keys.
34. **Object and path heights** (GitHub #2: a couch should block some light, not throw a shadow to the end of the light's range). The user chose a dropdown, not free heights, and Full by default so nothing changes until they opt in.
   - **Model:** `mappie_doc::Height` (`Full` / `ThreeQuarters` / `Half` / `Quarter`) in `Object::height` and `PathElement::height`, saved as `height` only when not Full. ¾/½/¼ are **fixed** shares of `STANDARD_LIGHT_HEIGHT` (1.5 cells): 1.125 / 0.75 / 0.375 cells (`Height::cells`). `Lighting::light_height` (default 1.5 cells) is how high lights hang; `Light::height: Option<f32>` (cells) overrides it per light (`Lighting::height_of`). They were first shares of the map's light height, which made the map slider do nothing (shadows scale with both); fixed before committing.
   - **Lighting:** the occluder mask's red is the height share (`mesh::occluder_color`, 1 = full; walls, doors, caves always 1), blended with Max. Four jump-flood SDFs in one buffer (`SDF_CLASSES`): class 0 = full occluders (as before; bounce, emit and `blocked()` use only this, so **bounce passes over low occluders**), class k = low occluders at least (1 − k/4) × standard height, **walls excluded** (including them made the skip below useless: +20 ms). Classes 1–3 are only built when `mesh::has_low_occluders`. `light_direct.wgsl`: a ray from the floor (or a low occluder's top + `LIFT`) climbs linearly to the light's height; per class the 3D distance is `length(max(vec2(across, z − h), 0))`, min'd into the cone-trace distance, so the shadow end gets the same penumbra. Rays from inside full occluders (wall tops) ignore low ones. Skipped where class 3 is further than the current distance. One-way lines ignore height (they're lines); the Height dropdown is greyed for them.
   - **Cost:** Outpost relight ~21 ms → ~34 ms with 20 low blockers, ~45 ms with all 198 objects low; unchanged without any.
   - **UI:** Properties → "Height" dropdown (Full, ¾, ½, ¼) after Blocks, for objects and paths, one or a same-kind group; greyed unless it blocks light both ways. Undo `inspector::HEIGHT_UNDO`. Lights: "Height" drag value (cells) showing the map's height until changed, plus Reset (`LIGHT_HEIGHT_UNDO`). Map → Lighting → "Light height" slider (no " cells" suffix: it widened the panel and broke `panels_follow_the_tool`).
   - **Tabletop file:** low blockers stay in `line_of_sight` / `objects_line_of_sight` as full walls (the user wanted them included), and also in our `low_line_of_sight` (`vtt::LowLine { height (cells), line }`, same points, always written). `LightingSettings::light_height`, and each light's `height` (always written when lights are). The doc comment on `LightingSettings` gives the shadow formula `d × h / (light − h)`.
   - **Tests:** headless `mappie-render/tests/heights.rs` (shadow lengths for each height, a light higher or lower, the map's lights higher); `vtt::tests::lower_blockers_are_walls_with_their_heights_alongside`; `heights_are_written_only_when_changed`; UI `heights_are_set_on_what_blocks_light_and_on_lights` (small map with a crate and a light; shots height-full / -half / -half-close / -half-high-light).

35. **Sun and shadows** (GitHub #6). The user chose: no roofs for now; a direction dial plus angle, intensity and colour; wall height 2.5 cells; build order settings → lit sun → drop shadows → export.
   - **Model:** `mappie_doc::Sun` (`sun.rs`) per level (`Level::sun`, like ambient; saved only when not default): `enabled`, `direction` (compass bearing the sun is at, 0 = top of map, clockwise), `angle` (10°–90°, `MIN_ANGLE`), `intensity`, `color`, `softness` (apparent radius in degrees, default 1.5). `Lighting::wall_height` (cells, `DEFAULT_WALL_HEIGHT` 2.5) is now how tall walls and Full-height paths/objects are; **point lights hung above it see over walls** (only then is class 0 treated in 3D, `sdf_full_3d`).
   - **New maps start in daylight; old ones don't** (user decision): `Sun::default()` is off, so DD imports and older `.mappie` files load unchanged; the New Map dialog has a "Time of day" dropdown (`sun::TimeOfDay`: Day (default), Golden hour, Moonlight, Night no moon) that sets the level's sun and ambient (`TimeOfDay::apply`). The user didn't want presets in the panel. `Document::new` itself stays sun-off (tests rely on it). The panel section is "Sun, moon and sky" (was "Sun and moon"), checkbox "Sun or moon on this level": moonlight is the same sun, faint and blue. ddtool `--time-of-day day|golden-hour|moonlight|night`.
   - **Covered areas** (`sun::covered`): light-blocking walls' centre lines rasterised at 4, 2 or 1 samples per cell (about 1536 across the map at most, like the lighting grid; skipped with no walls or cave: 0.3 ms Outpost, 15 ms 200×200, 23 ms 1000×1000), thickened by half of `CLOSED_GAP` (1.5 cells) so doorless gaps close, flood-filled from the map edge, then the open area grown back by the same amount; plus the cave floor. Needed because DD rooms are several open wall pieces meeting end to end (the Outpost hall is walls 20 and 11). Built lazily in `Renderer::relight` when the sun is on and cached until `build_geometry` runs again (`Scene::covered`). Drawn into the occluder mask's **green** by `fs_covered` (`mesh::build_covered`, `COVERED`); occluders now write red only. Outdoor notches narrower than 1.5 cells count as covered. The painted override brush discussed with the user is **not built yet**.
   - **Lighting:** `sun_visibility` in `light_direct.wgsl` marches towards the sun, climbing `tan(angle)` per texel, stepping by the 3D distance × cos(angle), stopping once above the tallest occluder; penumbra `tan(softness) × t`. Wall tops get full sun; occluder faces only on the sun's side (so sun doesn't glow through walls into rooms); covered texels get `grid.sun_covered` (0, or 1 for tabletop pictures). Sunlight is added like a light (sRGB terms), not scaled by Brightness, and feeds the bounce through `surface`, so sunlit ground lights rooms through doorways.
   - **Cost (Outpost relight):** 22 ms without sun, ~23.5 ms at 35°–60°, ~29 ms at 10°.
   - **Drop shadows follow the sun** when it's on: `mesh::sun_shadow_offset` (away from the sun, the shadow Distance counts as the 45° length, ÷ tan(angle)); `SceneMesh::smeared_shadow` stretches the quad over the whole smear and puts the smear (texture coords) in `Vertex::rule` with `rule.w = 1`; `fs_main` takes the max of 17 taps along it, fading 30% to the tip. The Object shadows Angle slider is greyed while the sun is on. Light-blocking objects outdoors get both their sun shadow and their drop shadow.
   - **UI:** Map → Lighting → "Wall height"; Map → Sun: "Sun on this level", Direction (`theme::dial` plus a degrees spin), Angle, Intensity, Color, Softness. Settings, not undoable. Changing enabled/direction/angle rebuilds geometry (shadows), the rest only relights.
   - **Tabletop file:** `LightingSettings::wall_height` and `sun` (`vtt::SunSettings`: direction, angle, colour, intensity). Not baked, the sun is still baked into the picture (`vtt::picture_lighting`: lights removed, ambient and sun scaled per channel to sum to white) with **covered areas fully bright** (`Renderer::relight_with(.., covered: false)`), since tabletop lights can only reveal the picture; the file's ambient is then ambient + sun. `object_shadows.offset` is the sun-cast offset. ddtool `render` and `export-vtt` take `--sun bearing,angle`, `--sun-intensity`, `--ambient '#rrggbb'`, `--wall-height`.
   - **Tests:** headless `tests/sun.rs` (shadow ends at 45°/60°, taller walls, the half-height fence, the covered room, tabletop mode); `sun::tests` (bearings, covered with a doorway, wide gap, non-blocking walls); `mesh::tests::shadows_smear_away_from_the_sun`; `vtt::tests::the_sun_is_in_the_picture_and_described_alongside`; save/load; UI `the_sun_is_set_on_the_map_page` (shots sun-off / -on / -east-low / -east-low-tall-walls).

36. **Sky light** (GI list item 1 of the user's chosen order 1 → 2 → 7 → 3: sky light, sun through doors/windows (done, item 37), draft-while-editing/full-on-export (deferred by the user 2026-12-14 until they see perf on a real project), real heights instead of 4 classes (done, item 38)).
   - **Model:** `mappie_doc::Sky { intensity, color }` per level (`Level::sky`, saved only when not default; intensity 0 = off, default colour (170,200,255)). Independent of the sun (a moonless night can have starlight). `sun::needs_covered(level)` = sun on or sky on; the covered mask is drawn when either needs it. `TimeOfDay` presets now set sky too and lower the ambient (Day: sky 0.35, ambient (70,70,72)): open shade ≈ ambient + sky, roofed areas get ambient alone, so unlit interiors are darker than before.
   - **Lighting:** `light_sky.wgsl`. `heights` writes a height per texel (walls and covered/roofed texels = wall height, low classes their tops) into a full max-mip chain (`light_mip.wgsl` `max_main`). `main` runs per 2×2 texels: 16 azimuths (rotated by a 2×2 pattern so blended neighbours see 64), geometric steps (×1.25) reading the max-mip at a footprint as wide as the gap between directions, tracking the steepest slope; open = mean of cos²(horizon) = 1/(1+slope²). Early out when nothing further could be steeper, or below ~3.5°. Covered spots get `sun_covered` (0, or 1 for tabletop pictures). The direct pass samples it bilinearly and adds `sky_color × open` to shown and surface (so it bounces); wall texels show full sky on top and add none to the bounce.
   - **Cached:** `LightBaker::sky_cache` keyed by `SkyKey` (Renderer's `geometry_generation`, bumped in `build_geometry`; grid size/texel; wall height; covered flag). Light/sun edits reuse it. Cost when recomputed: Outpost +~1.5 ms, 200×200 with 40 houses +~3 ms; cached ~0.
   - **Covered-area fix:** `sun::covered` now floods over a margin around the map, so a wall near the map's edge no longer closes off the strip between them (was a black blob in sun and sky).
   - **Tabletop:** `picture_lighting` normalises ambient + sun + sky per channel (`light_parts`), needed when the sun or the sky is on; `LightingSettings::sky` (`vtt::SkySettings`).
   - **UI:** Map → "Sun, moon and sky": after the sun rows, "Sky light" (0–2) and "Sky color", always enabled with lighting. ddtool `--sky <intensity>` and `--no-lights` (drops the level's lights, for looking at sun/sky alone).
   - **Tests:** `tests/sun.rs::sky_light_fills_open_ground_less_by_walls_and_not_in_rooms`; `sun::tests` edge-strip case; UI `the_sun_is_set_on_the_map_page` sets Sky light.
37. **Sun and sky through doors and windows** (GI list item 2). Covered (roofed) areas have a roof at wall height; openings are the gaps open portals cut in walls (DD windows import open; closed doors block). The covered mask's edge at a doorway is about the wall's centre line (`sun::covered` closes gaps with the walls' centre lines, portals ignored).
   - **Sun:** `light_direct.wgsl` `sun_visibility` no longer returns 0 for covered texels. Every ray (indoors or out, wall faces too) gets `roof_visibility`: where it climbs to wall height (`t_roof = (wall_height − start)/sun_slope`), if that's over covered ground it met the roof from below → blocked. 8 samples along the ray ±penumbra width (`sun_soft × t_roof`, ≤16 texels) give a soft edge. Walls along the way are still the SDF march's job. Skipped when `sun_covered > 0` (tabletop picture: covered texels get it all, as before). Side effects (all fixes): interior wall faces no longer catch sun through the roof and bounce it into rooms; the thin covered strip just outside walls isn't dark any more; light through two aligned windows reaches outside only as far as the roof allows.
   - **Sky:** `light_sky.wgsl` `main`: a covered spot looks 64 ways (`COVERED_DIRECTIONS`); `way_out` sphere-traces the walls' SDF (so never crosses a wall) until it leaves cover, then halves 4× for the edge; the roof's edge there has slope `edge = (wall_height − z)/out`; outside `horizon(…, start = out, cap = edge, cone = TAU/64)` (footprint widens from the opening, not from the spot, so jambs beside the ray don't close it); contribution `1/(1+s²) − 1/(1+edge²)`. Gives up past edge slope 0.15. Faint by nature (a doorway is a small bit of sky; a cell-thick wall makes it a tunnel), and the bounce carries more.
   - **Cost:** none measurable (Outpost cached 14.6 → 14.1–14.7 ms; 200×200 with 40 doorway houses 16.9 → 17.3–18.1 cached, uncached sky 36.8–38.1 → 37.3–38.1).
   - **Tests:** `tests/sun.rs::the_sun_comes_into_rooms_through_doorways_as_far_as_the_roof_lets_it` (lit just inside and 1.5 cells in, dark behind a jamb and past the roof's reach, all dark with the door shut; sky glow fades with distance from the door).
   - Sample maps: the Outpost's two windows face its roofed corridor (no daylight, correctly); the Hideout's windowed house shows beams.

38. **Real heights** (GI list item 3; replaces item 34's four fixed heights).
   - **Model:** `mappie_doc::Height` is `Full` (as tall as the walls, following `Lighting::wall_height`) or `Cells(f32)` (`Height::MIN` 0.1 to `MAX` 15 cells; can be taller than the walls). Saved as a number; old files' `"three_quarters"` / `"half"` / `"quarter"` load as 1.125 / 0.75 / 0.375 cells (shares of 1.5, as before).
   - **Mask:** `fs_mask` writes red = full (walls, closed doors, caves, Full objects/paths; walls now always white in the mask, whatever their tint), blue = own height in sixteenths of a cell (`mesh::height_step`, `HEIGHT_STEPS`), both Max-blended. Shader `mask_height` decodes; within half a step of the walls counts as full.
   - **Distance fields:** `mesh::HeightClasses::of(level, wall_height)` picks the distinct heights in use: up to `MAX_LOW_HEIGHTS` 6 below the walls (tallest first) and `MAX_TALL_HEIGHTS` 3 above (lowest first); past that the higher of the closest pair is dropped (its blockers count as the next height down). One jump-flood field each after field 0 (≥ wall height; bounce/cascades still use only field 0). Uniform: `cell`, `low_count`, `tall_count`, `class_heights` (texels). Extra fields flood with jumps ≤ `HEIGHT_REACH` 128 (only near distances matter). `low_distance` checks only the lowest field above the ray plus lower ones while they could be nearer; `sdf_full_3d` adds the tall fields above wall height (sun, lights hung over walls); `full_top`, `tallest()`; sky heights use `full_top` for blocked texels.
   - **Cost (Outpost, no textures, best of 12):** no blockers 12.5 → 12.3 ms; 20 low at 3 heights 19.6 → 19.0; all low 23.6 → 22.3; sun 10°/45° 20.5/20.2 → 19.6/19.2. Each extra distinct height ≈ 0.9 ms (20 objects at 9 heights incl. 3 taller: 26.7 ms, sun 27.9–28.3).
   - **UI:** Properties → Height is a drag value in cells showing "Full" until changed (or "Mixed" for a group), plus a "Full" button; drags fold into one undo step (`group_ui` now returns a merge flag; `inspector::ui` takes `&Lighting`).
   - **Tabletop:** `low_line_of_sight` now also carries taller-than-wall lines (key name kept; docs say so); heights exact (rounded to 6 places).
   - **Tests:** `tests/heights.rs::any_height_casts_a_shadow_as_long_as_it_is_tall` (1-cell fence with 8 other heights on the map, 5-cell fence in the sun vs full, light at 4 cells over full vs 6-cell); `mesh::tests::heights_are_told_apart_up_to_a_few_each_side_of_the_walls`; save/load of old names; vtt test with 1.3 and 5 cells; UI test sets 0.75, 4, then Full.
   - Not done: tops of walls next to something taller still get full sun.
39. **Glowing materials** (unscheduled GI item, built 2026-12-14; trees/canopies were proposed and skipped by the user "for now").
   - **Model:** `mappie_doc::Glow { color, strength, matching }` (saved with key `"match"`), `Glow::of(color)` = strength 1, match 0.5 (`DEFAULT_MATCH`), `MAX_STRENGTH` 10. `glow: Option<Glow>` on `Object`, `PathElement`, `Pattern` (saved only when set); `Terrain::glow: BTreeMap<AssetPath, Glow>` keyed by texture, so it survives slot reordering. Mappie-only; DD has nothing like it.
   - **Which pixels glow:** `mappie_render::glow::weight` (CPU) = `glow_weight` (common.wgsl), keep them in step. Hue (colour scaled to its brightest channel) near the key's hue, or on the way from it to white (hot cores are paler); must be bright enough next to the key, more so the paler it is (so gray/brown stone doesn't pass). Match 1 = everything. Tuned on FA Lava_G (only cracks glow at 0.5), FA ember pyres (only embers), DD lava_tile/BB lava (all of it). `glow::color_of` (sprites, alpha = coverage) / `color_of_ground` (terrain, alpha = height) pick the starting colour: mean of the top 2% by saturation×value, or brightest if colourless. `inspector::glow_start`: tinted patterns multiply by tint; a recoloured object with red art starts with its custom colour; built-in art (`mappie:white`) gives the tint.
   - **Rendering:** every map pipeline now has two colour targets (`MAP_TARGETS`: colour + `GLOW_FORMAT` Rgba16Float; shaders return `MapOut`). Glow = linear art colour × weight × strength, premultiplied; non-glowing things draw black with their coverage so they hide glows under them; drop shadows and the grid write nothing. Screen: the blit adds the glow after multiplying by light (`shoulder(rgb·l + glow)`), only when lit, so it's crisp at art resolution. Bake: the albedo pass also fills a grid-sized glow target; `light_emit` adds it to the bounce emission (haze), `light_cascade` adds it at occluder hits (glowing blockers glow at their faces). So glow light fades over `bounce_reach` like bounced light and is stopped by walls. Over the grid, sprites/terrain average `GLOW_TAPS` 2×2 taps per texel (thin cracks keep ~89% of their light; 3×3 cost ~9 ms when everything glowed). Terrain uniform: `glows[]` (rgb, strength), match in `sizes[i].z`.
   - **Cost (Outpost, no textures, 20 bakes queued then one wait):** bake 13.4–14.2 → 14.1–14.2 ms; sun 14.0–14.4 → 14.8–15.0; every object and pattern glowing 14.6–15.1; 1080p frame with readback 3.0–3.3 → 3.5–3.8. Note: `Headless::relight` waits in ~10 ms steps on this machine, so single-bake timings jump 13/23/33; queue several before waiting to time.
   - **UI:** Properties → Glow (checkbox; for groups mixed shows indeterminate), then Glow colour (+ "From art"), Brightness (log slider 0–10), Glow match (0–1). Terrain tool → "Layer N glow" for the chosen layer's texture. `Target::set_terrain` takes a merge flag and `History::push_merging` merges terrain replacements, so slider drags are one undo step.
   - **Tests:** `tests/glow.rs` (shows in its own colours in the dark, light fades and is orange, brighter with strength, a wall stops it, gray stone set to orange doesn't glow, a rug over it hides it); `glow::tests`; doc `glows_are_written_only_when_set`; UI `glow_is_set_on_objects_and_terrain_textures` (FA ember pyre).
   - Small glowing bits (embers) light little around them at strength 1, as their glowing area is small; raise Brightness. Glow light isn't exported to tabletop apps (only baked into pictures).

40. **Look (exposure, grading, bloom), dithering and cloud shade** (built 2026-12-14 from the user's pick of post effects 1+2, then 3 and 4: tone mapping/exposure/grading, dithering, bloom, cloud shadows; vignette, haze, grain/paper and sharpening were offered as later optional extras, and lens effects advised against).
   - **Model:** `mappie_doc::Look` (`look.rs`) per level (`Level::look`, saved only when not default; the default changes nothing): `exposure` (stops), `contrast`, `saturation`, `warmth` (−1..1), `shadow_tint` / `light_tint` (white = none), `bloom` (0..1), `bloom_size` (cells, default 1.5), `bloom_threshold` (1 = the art in full light, default 0.9). **New maps start with `Look::new_map()`** (bloom 0.3); DD imports and old files load unchanged. `look::Preset` (Neutral = default, Warm interior, Cold crypt, Night, Golden, Vivid) sets everything at once. Clouds are on `Sun`: `clouds` (share of ground shaded, 0..1), `cloud_size` (cells, default 12), `cloud_seed`; `TimeOfDay::apply` keeps them.
   - **Tone curve (blit.wgsl `tone`):** AgX was tried on paper and rejected: it maps white art to ~0.59 linear (≈80% encoded), and map art is authored to show as drawn. Instead: identity up to knee 0.8 (max channel), then a hue-keeping rolloff, blended towards the old per-channel shoulder by `(log2(max)/4)²` so very bright orange glares yellow then white. Lit Outpost vs DD's lit export 21.18 → 21.35 dB; old vs new plain render 41.3 dB.
   - **Blit order (lit only; unlit draws as before):** (map·light + glow)·2^exposure + bloom·strength → white balance (`white_balance`, ±0.25 red/blue, luminance kept) → contrast about 0.18 on luminance → tone → saturation → tints (`tint`: hue at `TINT_STRENGTH` 0.6, never brightens; picked by `smoothstep(0.05, 0.4, encoded luma)` so firelit ground counts as light) → **dither**: triangular ±1 level in encoded values, hashed from the whole picture's pixel (`floor(world·zoom)`), so export pieces match.
   - **Bloom (`bloom.rs`, `bloom.wgsl`):** in **map space over the lighting grid**, not on screen, so it's identical at any zoom/export size and export pieces join without seams. `bright` (half grid size; (albedo·light + glow)·exposure, soft knee 0.5·threshold) → `down` halvings → `up` blends back (`SPREAD` 0.6 of the wider each step; the number of halvings from `bloom_size`, the last partly, so size changes smoothly). `LightMap` keeps the bake's albedo and glow targets; the bloom is made lazily in `Renderer::render` and cached by `BloomKey` (exposure, threshold, size) until the next relight. Relighting takes the level's look; `Renderer::set_look` / `App::update_look` show edits without relighting. Dim night lights barely bloom at the default threshold (by design; the Night preset uses 0.3); glowing materials bloom strongly.
   - **Clouds:** `cloud_light` in light_direct.wgsl multiplies the sun's visibility (shown and bounced): 5 octaves of value noise (pcg hash), shade above `Sun::cloud_threshold` (a logistic fit of the pattern's spread, mean 0.5, sd 0.135; measured 30% → 33%, 60% → 61%), soft edge ±0.035, at most `CLOUD_SHADE` 0.75. Object drop shadows don't know about clouds.
   - **UI:** Map → "Look" section after "Sun, moon and sky" (Preset dropdown "Choose…", Exposure, Contrast, Saturation, Warmth, Shadow tint, Light tint, Bloom, Bloom size, Bloom threshold; greyed with lighting off; size/threshold greyed without bloom). Sun form: Clouds, Cloud size (log), Cloud pattern. Settings, not undoable. ddtool `render`/`export-vtt`: `--look <preset>`, `--exposure`, `--contrast`, `--saturation`, `--warmth`, `--bloom`, `--bloom-size`, `--bloom-threshold`, `--clouds`, `--cloud-size`, `--cloud-seed`.
   - **Cost (Outpost, no textures, 20 bakes queued, 3 runs, old vs new):** bake 14.7–15.6 → 14.7–15.8 ms; sun 45° 14.0–15.8 → 15.3–15.7; clouds on 15.7–17.7; 1080p frame 1.5–1.7 → 1.9–2.2 ms (finishing pass); bloom remade every frame ~+1 ms (normally only after a relight or a bloom/exposure change). 5120-wide export: seam at the 4096 tile join measures the same as the old build's (content, not a seam).
   - **Tests:** `mappie-render/tests/look.rs` (bloom spills orange and fades; bloom and grain shift with the map, not the screen; exposure/contrast/saturation/warmth/tint; orange keeps its hue at ~4× white and glares at 32×; cloud cover matches); `bloom::tests`, `look::tests` (presets differ, saved only when set), `sun::tests::more_clouds_shade_more_of_the_map`; UI `the_look_and_clouds_are_set_on_the_map_page` (shots look-exposure / -bloom / -warm / -clouds).
   - The tabletop picture (unbaked) gets the look too, as it's drawn lit.

41. **Asset close-ups and resizable cells** (built 2026-12-14; the user asked for a bigger look at tiny previews and chose all of: hover close-up, placed beside the column, trimmed pictures, Ctrl+scroll cell size, Space to peek).
   - **Finding:** packs' own thumbnails are 64 px and already cut to the object (long-side fill ~1.0), so trimming them changes little; the full textures have real empty borders (FA objects: median fill 0.73, p10 0.31). So trimming matters for the close-up and the sharp cells, both made from the full texture. Long objects stay thin in a square cell, which the close-up is for.
   - **`browser::peek`** (all grids: objects, doors, lights, terrain swatches, room/pattern/cave pickers, prefabs; not the wall/path strip rows, which keep their tooltip): shows after `PEEK_DELAY` 0.5 s resting on a cell, then instantly on other cells until the pointer leaves the grids for `PEEK_GRACE` 0.3 s; holding Space on a hovered or keyboard-focused cell shows it at once (`cell_response` consumes Space on a focused cell so it doesn't choose it). Hidden while a button is down or a popup is open. An `Area` beside the scroll area's clip rect (left side if no room), up to `PEEK_SIZE` 320 pt, checkerboard behind see-through art, then the caller's details and, for objects/doors (`AssetBrowser::measured`), the visible size in cells (trimmed px / 256). The big picture starts loading on hover and the cell's own thumbnail stands in meanwhile.
   - **Thumbnail forms:** `Thumb` is now trimmed; `Sharp` (whole texture, trimmed, 128 px) replaces it via `Thumbnails::picture_or` when a cell needs more than `SHARP_FROM` 72 px; `Peek` (trimmed, 768 px, size = visible source px) and `PeekSwatch` (solid, untrimmed) are queued first like previews. `mappie_assets::trim` cuts to alpha ≥ 8.
   - **Cell size:** `browser::cell_size(ctx)` (egui temp data; 40–128, default `CELL` 64), Ctrl+scroll over any `browser::grid`; kept in `Settings::cell_size` once Ctrl is released (`App::keep_cell_size`).

## Format knowledge (learned the hard way)

### Godot containers

- **PCK v1:** `GDPC` header, engine 3.4.2.
- **`.stex`:**
  - The header is **20 bytes**, not 24.
  - Format bits: PNG = `1<<20`, WEBP = `1<<21`. These are followed by a u32 mip count, then for each mip a u32 size, a `"WEBP"` or `"PNG "` tag and the data.
  - Otherwise the file holds raw pixels: L8 = 0, LA8 = 1, RGB8 = 4, RGBA8 = 5.
- **GDIM `.image`:** `"GDIM"`, then a u32 extension length, the extension and the original file bytes. `soft_circle.png` uses this wrapper.
- **`.import` remap:** the `path=` key in `[remap]`, or `path.*` for VRAM imports.
- **Packs:**
  - `res://packs/<id>/...` holds raw png/webp files.
  - `pack.json` holds id, name, author, version and `custom_color_overrides`.
  - Tags live in `data/default.dungeondraft_tags`.

### DD map JSON (format 3)

- **Encoding:**
  - Values are Godot text variants: `"Vector2( x, y )"`, `PoolVector2Array`, `PoolIntArray`, `PoolByteArray`.
  - Colours are ARGB hex `"aarrggbb"`.
  - Node ids are hex strings.
- **Units:** a cell is **256 world units**.
- **Terrain:**
  - The splat map is one global RGBA image of (w·4)×(h·4), one channel per slot.
  - **Terrain textures store height in alpha.** `smooth_blending: false` means height blending.
  - 8-slot terrain (`expand_slots`) imports with all eight.
- **Portals:**
  - Portals in walls are nested inside the wall, with `position`, `direction`, `radius`, `point_index`, `wall_id` and `wall_distance`.
  - `wall_distance` is a fractional *segment index*: the integer part is the segment, the fraction is the position within it.
  - **`wall_distance` and `point_index` can be stale after wall edits, so `position` is authoritative.** The importer snaps each portal to the nearest wall segment, and `wall_distance` only breaks ties.
  - Freestanding portals are in `level.portals`.
- **Shadows:** world-level `object_shadow` and `wall_shadow` toggles, plus a per-object `shadow` flag.
- **Tiles:**
  - `cells` is a row-major PoolIntArray; -1 means empty. `colors` holds one colour per cell.
  - `lookup` maps an index to a tileset path and is a full palette: Outpost has 343 entries but no painted cells.
  - `tilesets/simple/...` is a seamless texture. `tilesets/smart/...` and `smart_double/...` are edge-aware sheets whose **layout is still unknown**.
- **Caves:** `bitmap` and `entrance_bitmap` are PoolByteArrays sized for (4w+3)×(4h+3) bits. How they're laid out is a guess (item 27); the raw bytes are kept.
- **Light blocking:** paths and objects can have `block_light`, and portals have a closed or open state.
- **Rooms (`level.shapes`):** `polygons` (PoolVector2Array strings) plus `walls` (decimal wall node ids). DD draws tiles **only inside these polygons**, cut exactly along them; painted cells outside any room (left over from deleted rooms) stay hidden. Imported as `Tiles` elements (item 11).
- **Wall `joint`:** 1 = bevel (outer corner cut, each segment ends square on the outside, inner side mitered). Both sample maps use 1. Other values draw mitered.
- **Custom colors:** `pack.json` `custom_color_overrides {enabled, min_redness, min_saturation, red_tolerance}`. FA packs: enabled, 0.001 / 1 / 0 (only pure red pixels). Packs with `enabled: false` list 0.1 / 0 / 0.04, taken as DD's defaults (also used for built-ins). Our rule (sRGB): pixel qualifies if r − max(g,b) ≥ min_redness, saturation ≥ min_saturation, hue within red_tolerance turns of red; then rgb = min(g,b) + (r − min(g,b))·custom. Verified on the Hideout's colorable magic circle; the non-FA defaults are unverified.
- **WebP quirk:** FA files can have a VP8X header without the alpha flag but alpha in the data; libwebp (DD) ignores the flag, `image-webp` honours it. Handled in `with_webp_alpha_flag`.

## Renderer architecture (`crates/mappie-render`)

- **Frame:**
  - The map renders to an offscreen Rgba16Float target, then `blit.wgsl` draws it into egui's pass.
  - The app hooks in through an `egui_wgpu` callback (`mappie/src/viewport.rs`), and the `Renderer` lives in `callback_resources`.
- **Textures:**
  - Sprites use premultiplied alpha, CPU-generated mips and `Rgba8Unorm` (sRGB-encoded values; the scene blends in sRGB terms like DD).
  - `TextureKind::{Color, Data, Shadow(blur)}`. `Data` keeps straight alpha and is used for terrain heights.
- **Mesh** (`mesh.rs`):
  - Draws sort by (layer, kind): Pattern 0, Path 1, Shadow 2, Object 3, then Wall 4 and Portal 5 at layer 600. Tiles draw right after terrain.
  - Paths are smoothed with chord-scaled Bézier curves (`smooth_curve`). Walls and paths are mitered strips with per-segment vertices, and u is projected along each segment.
  - Portals cut gaps out of their walls (`subtract_gaps`). Patterns are triangulated with earcut.
- **Drop shadows:** each object's alpha silhouette is baked into a padded, Gaussian-blurred white texture (max 256 px), drawn offset and tinted. Defaults: rgba(0,0,0,140), offset (12, 18), blur 48.
- **Headless rendering:** `headless.rs` backs `ddtool render`.

### Lighting (`lighting.rs` plus `shaders/light_*.wgsl`)

- **Lighting grid:**
  - The grid is laid over the map: texel = max(8, maxdim/1536) world units.
  - Its size is padded to a multiple of 2^cascades. Outpost gives 1280×640 with 5 cascades.
  - The grid is rebaked only when something changes (`Renderer::relight`).
- **Occluder mask** (`mesh::build_occluders`; red = height share since item 34, green = covered from the sky since item 35):
  - Walls are drawn with only their *open* portals cut out. Closed freestanding portals, `block_light` paths and objects, and cave edges (minus entrances) are added.
  - A texel is covered where alpha > 0.5 (`fs_mask` in `sprite.wgsl`).
  - A jump-flood pass turns the mask into a distance field (SDF).
- **Direct light:**
  - Each light's falloff texture spans 2·range·cell and is rotated by the light's rotation.
  - Each light is a disk of radius `light_size`, and the SDF cone trace measures how much of it a texel sees. Penumbra half-width = r·t/dist.
  - Texels inside occluders skip up to 64 texels, so wall tops get lit. Lights placed inside walls shine out.
- **Light summing (important):**
  - Lights are summed **in sRGB-encoded terms, like DD**: `linear = pow(ambient + Σ I·f·c·vis, 2.2) − pow(ambient, 2.2)`.
  - Physically correct linear summing made the Outpost much more saturated and darker than the author intended, so don't "fix" this.
- **Bounce:**
  - Emission = map-space albedo × light reaching the surface × bounce. Occluder faces use only a 1.5-texel skip, so light doesn't leak through walls.
  - Radiance cascades:
    - Cascade i has probes every 2^(i+1) texels with 4^(i+1) directions each.
    - Intervals start at 2·(4^i − 1)/3.
    - The floor acts as a glowing haze with extinction = texel/bounce_reach.
    - Rays hitting an occluder return its surface emission.
    - Each cascade merges bilinearly with the one above.
  - One bounce only.
- **Composite:** the blit samples the light texture by world position, multiplies, adds glow and bloom, then finishes with the level's look and a hue-keeping tone curve (knee 0.8) and dithers (item 40). With lighting off, the map draws unlit.
- **Compared with DD's lit export:** brightness, colour and light shapes match closely, with softer shadows and fill light added. DD's dark wedge past the Outpost entrance alcove's short walls is wider than ours; DD's wall occluders probably extend past the visible wall ends. This was left as is on purpose.

## Editing (`mappie-doc/src/edit.rs`, `mappie/src/{select,pick,inspector}.rs`)

- **User decisions (2026-11-02):** first tool = select/move/rotate/scale. The DD selection bug they mean is **"hard to deselect"**. Controls are **our own scheme** (Figma/Inkscape-like), not DD's.
- **Model:** `ElementRef { kind, id }` (ids are unique per document). `Kind` = Tiles, Pattern, Path, Object, Wall, Portal, Light. Wall-attached portals belong to their wall (`pick::selectable`) and follow it via `Target::selected()`.
- **Undo:** an `Edit` is a list of element-level changes (add/remove/replace at an index) on one level, applied in order and undone in reverse. `EditBuilder` applies and records. Live drags write via `Level::replace`, then record with `modified_from(start)`. `History::push_merging` folds inspector drags into one step. `History::state()` is compared with `OpenDoc::saved_state` for dirty tracking; settings sliders set `settings_changed` (they aren't undoable).
- **After undo/redo**, the touched elements become the selection, which shows what changed. The selection clears on level switch and document open, and is pruned each frame against the filter and existing ids.
- **Picking (`pick.rs`):** sprites hit-test against a CPU alpha mask (`GpuTexture::alpha`, first mip ≤128 px, threshold 64), so transparent margins click through. Order = renderer draw order (layer, kind, index), with light icons on top. Box-select needs the whole element inside (lights: their icon). The filter defaults to everything (patterns were off until item 26). Dragging unselected ground (floors, patterns) box-selects, so it doesn't get in the way.
- **Renderer during edits:** `Renderer::update_level` rebuilds meshes and occluders only (no terrain re-upload). Lighting relights live while lights are dragged, otherwise on release.
- **Controls:** listed in `app.rs` `CONTROLS` (Help menu). Click selects, Shift toggles, Alt+click cycles down the stack, dragging empty map box-selects, dragging moves (snaps to half cells by default; Ctrl inverts), Alt+drag moves a copy, corner handles scale uniformly (Alt: about the center), the round knob rotates (Shift: 15°). Esc cancels a drag or deselects; arrows nudge ⅛ cell (Shift: 1); R/Shift+R rotate 90°; F flips; Ctrl+D/Del/Ctrl+A. Panning is middle-drag or Space+drag (left-drag no longer pans); the wheel zooms.
- **App:** Save (Ctrl+S) writes in place only for `.mappie`; otherwise it acts as Save As, never writing DD files. The window title shows • when dirty, and Open/Quit prompt about unsaved changes. The inspector (side panel) edits position/rotation/scale/layer/flags of one element, plus light range/intensity/colour/shadows.

## Known gaps and differences from DD

- **Not drawn yet:**
  - Smart tilesets.
  - DD's water (Mappie's own is drawn, item 29), roofs, text, shapes. (Caves are drawn since item 27, but DD's cave data is read by a guess.)
  - Wall end caps.
  - `wall_shadow`.
- **Cosmetic:**
  - Wall texture u-phase: DD's `normalize_uv` behaviour is unknown. DD starts each corner with a whole block.
  - DD darkens the floor near walls and objects.
  - DD's object shadows are a uniform dark halo; ours are a directional soft silhouette. This difference is intentional.
- **Lighting limits:**
  - Shadow softness is one global setting, not per light.
  - One bounce only.
- **Paths around tight bends:** where a bend's radius is smaller than the half-width (e.g. Hideout cliff-top paths, width 768), ours looks a little smeared compared with DD. Tried centerline `u` and unmitered cross-sections; both looked worse (fan stretching), so the per-segment projected `u` stays. DD's exact method is unknown.
- **Minor:** `ddtool ls | head` panics on the broken pipe. Colorable strokes come out ~10% dimmer than DD at thin lines (filtering).
- **Terrain limits:** at most 64 layers. Different-sized textures are resampled to one layer size, so ones smaller than the biggest are slightly softened. The brush is limited by the 4-samples-per-cell weights, as in DD.
- **Copy/paste and prefabs:** no flip while placing; prefabs aren't linked (editing one doesn't change placed copies); the library isn't watched for outside changes; terrain, caves, water and map settings aren't copied.
- **Editing limits:** no tool yet for placing freestanding doors. Doors set in walls can't be scaled, or copied with Ctrl+D / Alt+drag (place another, or Alt+click to pick one up). Object scatter uses one asset at a time. Points of tiles, patterns, walls and paths can be edited; there's no non-uniform resize. Rotating a room by a non-90° angle (or nudging it) can still take its tiles off the grid. Wall `shadow` isn't drawn, so it isn't in the inspector. Scaling is uniform only. Settings changes aren't undoable.

## Next up

**Specs for the next features are in `specs/`** (2026-12-13, ranked): tabletop export (Universal VTT), caves and water, copy/paste and prefabs. Each has open questions to settle with the user before building. Caves and water (spec 2) are built (items 27 and 29); reading DD's caves and water still needs sample maps that have them. Copy/paste and prefabs (spec 3) are built (item 28). Tabletop export (spec 1) is built (item 30). All three specs are done.

**Spec 4, levels, roofs and shadows from above (`specs/04-levels-and-roofs.md`, written 2026-12-14, not built; to pick up later).** The user's goal scene: a house with a roofed porch, a skylight, and a second floor whose shadow shows on the grassy yard. Decisions:
- Roofs affect lighting only for now; roof art comes later.
- Each level has a height above ground (`Level::elevation`). A level affects only lower levels; levels at the same height are alternates and don't interact. Dungeondraft imports are all at 0.
- This also covers the "roofed areas / open to the sky" exceptions brush (Roof and Opening shapes).
- Parts: A = manage levels plus show the level below, B = Roof tool, C = shadows and cover from the levels above (the only lighting change; time it).

The room tool (item 13), object tool (item 14), picker thumbnails (item 15), door tool (item 16), light tool (item 17), terrain tool (item 18), object scatter (item 19) and image export (item 20) are done. The UI pass (item 21) and New Map, recent maps and adding packs (item 22) are done too. Candidates (ask): "Blocks movement" (windows you can see through but not walk through, a later key in the tabletop file); scattering a mix of several assets at once. Select-tool follow-ups if wanted: layer up/down commands, selection lock/hide, per-layer filter.

## Original editor plan (kept for reference)

The approved plan order was shadows, then tilesets, then lighting (all done), then **editor features**. The two features the user named:

1. **Search in the asset panels:** textures, portals, floors and walls. DD has no search, which is one of the user's main complaints.
2. **Fix selection.** In DD, selected objects stay selected (partly mod-related).

The editing foundation below is now built (see "Editing"); the asset browser and other tools are still to do:

- **Selection model:**
  - A selection set of `ElementId`s on the open document.
  - Hit testing in world space using `Camera::screen_to_world`.
  - Clear selection explicitly when tools switch, levels change or an undo runs.
  - Draw a selection highlight.
- **Undo/redo:** a command or snapshot history over `Document`.
- **Asset browser panels:**
  - A virtualized thumbnail grid with a search box, filtering by path, name and the pack's tags (`data/default.dungeondraft_tags`).
  - Thumbnails need an async or lazy texture-loading path, separate from the level's `TextureCache`.
- **Tools, in roughly the order the user uses them** (ask the user): select/move/rotate/scale objects, place objects, draw walls with portals, paint terrain, place lights.
- **Relighting during edits:** after each edit that touches walls, portals or lights, call `Renderer::relight` (about 15 ms). Mesh rebuilds currently go through `load_level`. Incremental updates are only worth doing if that gets slow.

Ask the user which tools matter most before going deep. The original plan was "editor tools one at a time, in the order you use them."

## Roadmap after that

- Fidelity: smart tilesets (work out the sheet layout from pack assets and DD behaviour), reading DD's caves and water, wall end caps, `normalize_uv` phase, `wall_shadow`.
- Lighting extras: per-light softness, multiple bounces.
- Export: Universal VTT is probably wanted; ask first.
- Performance on big maps: more objects, lazy texture loading, texture memory limits.

## API gotchas (egui 0.37, eframe 0.37, wgpu 30, glam 0.34)

- **egui/eframe:**
  - `App::ui(&mut self, ui, frame)` replaces `update`.
  - Panels are `egui::Panel::top/bottom/left(id).show(ui, …)`; use `CentralPanel::no_frame()` and `MenuBar::new().ui`.
  - The keyboard check is `egui_wants_keyboard_input`.
- **wgpu:**
  - Pipeline layouts take `&[Option<&BindGroupLayout>]`, plus `immediate_size`.
  - Pipelines need `multiview_mask`, and `VertexState.buffers` is `&[Option<VertexBufferLayout>]`.
  - Samplers use `MipmapFilterMode`; colour attachments need `depth_slice`.
  - Instances come from `InstanceDescriptor::new_without_display_handle_from_env()`; wait with `PollType::wait_indefinitely()`.
  - `get_mapped_range` returns a `Result`.
- **Waiting in UI tests:** use `wait_until` for anything finishing on a thread (catalogs, thumbnails, packs). Fixed loop counts let a slow run carry on with the work undone.
- **egui_kittest 0.37** (dev-dep, features eframe+wgpu): `Harness::builder().wgpu().build_eframe(..)` runs the real app headless with paint callbacks; the accessibility check must be off (unlabelled sliders). `consume_key` ignores extra Shift/Alt, so check Shift variants first.
- **glam 0.34** has no `Mat4::orthographic_rh`, so the 2D projection is built by hand in `Camera`.
- **naga `=30.0.1`** is pinned as a dev-dependency to validate shaders offline. Add new WGSL files to the validation test (`lighting::shader_sources()` chains the lighting shaders).
- **clap:** use `value_delimiter = ','` for `--cells`; `num_args` breaks comma parsing.
