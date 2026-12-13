//! Command-line tool for inspecting Dungeondraft packs.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use dd_format::{DdMap, Pck, map, texture};

#[derive(Parser)]
#[command(about = "Inspect Dungeondraft .pck / .dungeondraft_pack files")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the pack header.
    Info { pack: PathBuf },
    /// List entries, optionally filtered by substring.
    Ls {
        pack: PathBuf,
        filter: Option<String>,
        /// List logical texture paths instead of raw entries.
        #[arg(long)]
        textures: bool,
    },
    /// Print an entry's raw bytes to stdout.
    Cat { pack: PathBuf, path: String },
    /// Decode a texture and save it as PNG.
    Texture {
        pack: PathBuf,
        path: String,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Decode every texture in the pack and report failures.
    Verify { pack: PathBuf },
    /// Parse a .dungeondraft_map, summarize it, and check its textures resolve.
    Map {
        map: PathBuf,
        /// Packs to resolve textures against (Dungeondraft.pck and/or asset packs).
        #[arg(short, long)]
        pack: Vec<PathBuf>,
    },
    /// Render a map (.dungeondraft_map or .mappie) to a PNG without a window.
    Render {
        map: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Output width in pixels; height follows the map's aspect ratio.
        #[arg(long, default_value_t = 2048)]
        width: u32,
        /// Crop to a region instead of the whole map: x,y,w,h in grid cells.
        #[arg(long, value_delimiter = ',')]
        cells: Option<Vec<f32>>,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
        #[arg(long)]
        no_grid: bool,
        #[command(flatten)]
        lighting: LightingArgs,
    },
    /// Convert a .dungeondraft_map to a .mappie file.
    Import {
        map: PathBuf,
        /// Output path (defaults to the input with a .mappie extension).
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
}

fn open(path: &PathBuf) -> Result<Pck> {
    Pck::open(path).with_context(|| format!("opening {}", path.display()))
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Info { pack } => {
            let pck = open(&pack)?;
            println!("pack version: {}", pck.pack_version);
            println!("engine:       Godot {}", pck.engine);
            println!("entries:      {}", pck.entries().len());
            println!("textures:     {}", texture::texture_paths(&pck).count());
        }
        Command::Ls {
            pack,
            filter,
            textures,
        } => {
            let pck = open(&pack)?;
            let keep = |p: &str| filter.as_deref().is_none_or(|f| p.contains(f));
            if textures {
                texture::texture_paths(&pck)
                    .filter(|p| keep(p))
                    .for_each(|p| println!("{p}"));
            } else {
                for e in pck.entries().iter().filter(|e| keep(&e.path)) {
                    println!("{:>10}  {}", e.size, e.path);
                }
            }
        }
        Command::Cat { pack, path } => {
            use std::io::Write;
            let data = open(&pack)?.read(&path)?;
            std::io::stdout().write_all(&data)?;
        }
        Command::Texture { pack, path, out } => {
            let img = texture::load(&open(&pack)?, &path)?;
            img.save(&out)
                .with_context(|| format!("writing {}", out.display()))?;
            println!("{}x{} -> {}", img.width(), img.height(), out.display());
        }
        Command::Verify { pack } => verify(&open(&pack)?)?,
        Command::Map { map, pack } => check_map(&map, &pack)?,
        Command::Render {
            map,
            out,
            width,
            cells,
            dd,
            packs,
            no_grid,
            lighting,
        } => render(
            &map,
            &out,
            width,
            cells.as_deref(),
            &dd,
            &packs,
            !no_grid,
            &lighting,
        )?,
        Command::Import { map, out } => {
            let dd = DdMap::open(&map).with_context(|| format!("parsing {}", map.display()))?;
            let name = map
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let (doc, warnings) = mappie_doc::import_dungeondraft(&dd, &name);
            for w in &warnings {
                eprintln!("warning: {w}");
            }
            let out = out.unwrap_or_else(|| map.with_extension("mappie"));
            doc.save(&out)
                .with_context(|| format!("writing {}", out.display()))?;
            println!("wrote {}", out.display());
        }
    }
    Ok(())
}

fn verify(pck: &Pck) -> Result<()> {
    let paths: Vec<&str> = texture::texture_paths(pck).collect();
    let failures = Mutex::new(Vec::new());
    let pixels = Mutex::new(0u64);
    let start = Instant::now();

    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let (failures_ref, pixels_ref) = (&failures, &pixels);
    std::thread::scope(|s| {
        for chunk in paths.chunks(paths.len().div_ceil(threads).max(1)) {
            s.spawn(move || {
                for &path in chunk {
                    match texture::load(pck, path) {
                        Ok(img) => {
                            *pixels_ref.lock().unwrap() += img.width() as u64 * img.height() as u64
                        }
                        Err(e) => failures_ref.lock().unwrap().push(format!("{path}: {e}")),
                    }
                }
            });
        }
    });

    let failures = failures.into_inner().unwrap();
    for f in &failures {
        eprintln!("FAIL {f}");
    }
    println!(
        "{} textures, {} failed, {:.1} Mpx decoded in {:.2?}",
        paths.len(),
        failures.len(),
        pixels.into_inner().unwrap() as f64 / 1e6,
        start.elapsed()
    );
    if !failures.is_empty() {
        anyhow::bail!("{} textures failed to decode", failures.len());
    }
    Ok(())
}

fn check_map(path: &PathBuf, packs: &[PathBuf]) -> Result<()> {
    let m = DdMap::open(path).with_context(|| format!("parsing {}", path.display()))?;
    let w = &m.world;
    println!(
        "build {}, {}x{} cells, {} level(s)",
        m.header.creation_build,
        w.width,
        w.height,
        w.levels.len()
    );
    for (id, l) in &w.levels {
        println!(
            "  level {id} {:?}: {} objects, {} walls, {} paths, {} patterns, {} lights, {} portals",
            l.label,
            l.objects.len(),
            l.walls.len(),
            l.paths.len(),
            l.patterns.len(),
            l.lights.len(),
            l.portals.len() + l.walls.iter().map(|w| w.portals.len()).sum::<usize>(),
        );
    }

    // Unmodeled fields, so we know what the importer still ignores.
    let mut unknown = std::collections::BTreeSet::new();
    let mut note = |what: &str, extra: &map::Extra| {
        unknown.extend(extra.keys().map(|k| format!("{what}.{k}")));
    };
    note("map", &m.extra);
    note("world", &w.extra);
    for l in w.levels.values() {
        note("level", &l.extra);
        l.objects.iter().for_each(|o| note("object", &o.extra));
        l.walls.iter().for_each(|o| note("wall", &o.extra));
        l.paths.iter().for_each(|o| note("path", &o.extra));
        l.patterns.iter().for_each(|o| note("pattern", &o.extra));
        l.lights.iter().for_each(|o| note("light", &o.extra));
    }
    println!(
        "unmodeled fields: {}",
        unknown.into_iter().collect::<Vec<_>>().join(", ")
    );
    println!("mod data: {:?}", m.mod_data.keys().collect::<Vec<_>>());

    if packs.is_empty() {
        return Ok(());
    }
    let pcks = packs.iter().map(open).collect::<Result<Vec<_>>>()?;
    let textures = m.referenced_textures();
    let missing: Vec<&str> = textures
        .iter()
        .copied()
        .filter(|t| !pcks.iter().any(|p| texture::exists(p, t)))
        .collect();
    println!(
        "textures: {} referenced, {} missing",
        textures.len(),
        missing.len()
    );

    let mut by_pack = std::collections::BTreeMap::<&str, usize>::new();
    for t in &missing {
        *by_pack
            .entry(map::pack_id(t).unwrap_or("<built-in>"))
            .or_default() += 1;
    }
    for (id, n) in by_pack {
        let name = m
            .header
            .asset_manifest
            .iter()
            .find(|p| p.id == id)
            .map_or("", |p| p.name.as_str());
        println!("  missing {n:>4} from {id} {name}");
    }
    Ok(())
}

fn load_doc(path: &PathBuf) -> Result<mappie_doc::Document> {
    if path.extension().is_some_and(|e| e == "dungeondraft_map") {
        let dd = DdMap::open(path).with_context(|| format!("parsing {}", path.display()))?;
        Ok(mappie_doc::import_dungeondraft(&dd, "").0)
    } else {
        Ok(mappie_doc::Document::open(path)?)
    }
}

/// Overrides for the document's lighting settings.
#[derive(clap::Args)]
struct LightingArgs {
    /// Render without lighting.
    #[arg(long)]
    no_light: bool,
    /// Light core radius in world units (bigger = softer shadows).
    #[arg(long)]
    light_size: Option<f32>,
    /// Strength of bounced light (0 = none).
    #[arg(long)]
    bounce: Option<f32>,
    /// How far bounced light carries, in world units.
    #[arg(long)]
    bounce_reach: Option<f32>,
    /// Multiplier on every light's intensity.
    #[arg(long)]
    brightness: Option<f32>,
}

impl LightingArgs {
    fn apply(&self, l: &mut mappie_doc::Lighting) {
        l.enabled &= !self.no_light;
        l.light_size = self.light_size.unwrap_or(l.light_size);
        l.bounce = self.bounce.unwrap_or(l.bounce);
        l.bounce_reach = self.bounce_reach.unwrap_or(l.bounce_reach);
        l.brightness = self.brightness.unwrap_or(l.brightness);
    }
}

#[allow(clippy::too_many_arguments)]
fn render(
    map: &PathBuf,
    out: &PathBuf,
    width: u32,
    cells: Option<&[f32]>,
    dd: &PathBuf,
    packs: &PathBuf,
    grid: bool,
    lighting: &LightingArgs,
) -> Result<()> {
    use glam::Vec2;
    let mut doc = load_doc(map)?;
    lighting.apply(&mut doc.lighting);
    let mut assets = mappie_assets::AssetLibrary::new();
    assets.add_pack(dd)?;
    for (path, e) in assets.add_pack_dir(packs)? {
        eprintln!("warning: {}: {e}", path.display());
    }

    let cell = doc.grid.cell_size;
    let (origin, size) = match cells {
        Some([x, y, w, h]) => (Vec2::new(*x, *y) * cell, Vec2::new(*w, *h) * cell),
        _ => (Vec2::ZERO, doc.grid.world_size()),
    };
    let zoom = width as f32 / size.x;
    let px = glam::UVec2::new(width, (size.y * zoom).round().max(1.0) as u32);
    let camera = mappie_render::Camera {
        center: origin + size * 0.5,
        zoom,
    };

    let mut headless = mappie_render::headless::Headless::new().map_err(anyhow::Error::msg)?;
    let report = headless.load_level(&doc, 0, &assets);
    println!(
        "{} textures ({} failed) loaded in {:.2?}",
        report.textures,
        report.failed.len(),
        report.elapsed
    );
    let options = mappie_render::ViewOptions {
        show_grid: grid,
        show_lighting: true,
        time: 0.0,
    };
    let img = headless.render(&camera, px, &options);
    img.save(out)
        .with_context(|| format!("writing {}", out.display()))?;
    println!("{}x{} -> {}", img.width(), img.height(), out.display());
    Ok(())
}
