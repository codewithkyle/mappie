//! Command-line tool for inspecting Dungeondraft packs.

use std::path::{Path, PathBuf};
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
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        /// Show the level below faintly where this one is empty, as the
        /// editor can.
        #[arg(long)]
        show_below: bool,
        /// Show the lower levels lit and blurred this many cells where this
        /// one is empty, as exports can.
        #[arg(long, value_name = "BLUR", conflicts_with = "show_below")]
        lower_levels: Option<f32>,
        /// Seconds into the map's motion: how far smoke and clouds have
        /// drifted and water's ripples have moved.
        #[arg(long, default_value_t = 0.0)]
        time: f32,
        /// Render this many frames from --time on, `--fps` a second, each
        /// to OUT with its number before the extension (`out_0000.png`).
        #[arg(long)]
        frames: Option<u32>,
        #[arg(long, default_value_t = 30.0)]
        fps: f32,
        #[command(flatten)]
        lighting: LightingArgs,
    },
    /// Export a level as Mappie's own tabletop file (.mvtt), for an app that
    /// lights it itself.
    ExportMvtt {
        map: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Pixels per grid cell in the pictures.
        #[arg(long, default_value_t = 140)]
        ppc: u32,
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        /// Put in the lower levels, blurred this many cells, where this one
        /// is empty.
        #[arg(long, value_name = "BLUR")]
        lower_levels: Option<f32>,
        /// Light the file's level from the file alone and compare that with
        /// the map's own picture, with the doors as they are and then with
        /// each the other way. The pictures and their difference (8 times
        /// as strong) go in this folder.
        #[arg(long, value_name = "FOLDER")]
        check: Option<PathBuf>,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
        #[command(flatten)]
        lighting: LightingArgs,
    },
    /// Export a map (.dungeondraft_map or .mappie) for tabletop apps, as a
    /// Universal VTT file: a picture plus walls, doors and lights.
    ExportVtt {
        map: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Pixels per grid cell in the picture.
        #[arg(long, default_value_t = 140)]
        ppc: u32,
        /// Light the picture (the file still lists the lights).
        #[arg(long)]
        baked: bool,
        /// Draw the grid in the picture.
        #[arg(long)]
        grid: bool,
        /// Put the picture in as WebP rather than PNG.
        #[arg(long)]
        webp: bool,
        /// Leave out what blocks only vision, rather than making it walls.
        #[arg(long)]
        leave_out_vision_only: bool,
        /// Write blocking objects as the format's objects, which Roll20 lets
        /// players see past and Foundry leaves out, rather than as walls.
        #[arg(long)]
        as_objects: bool,
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        /// Show the lower levels blurred this many cells where this one is
        /// empty.
        #[arg(long, value_name = "BLUR")]
        lower_levels: Option<f32>,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
        #[command(flatten)]
        lighting: LightingArgs,
    },
    /// Write a map as a black-and-white PDF to print, at its real size.
    Print {
        map: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// How big a cell is on paper, in inches.
        #[arg(long, default_value_t = 1.0)]
        cell: f32,
        /// Pixels in an inch.
        #[arg(long, default_value_t = 200)]
        dpi: u32,
        /// Split onto sheets of this paper (letter or a4), rather than one
        /// page as big as the map.
        #[arg(long)]
        paper: Option<String>,
        #[arg(long)]
        grid: bool,
        /// Light it as the map is, rather than flat.
        #[arg(long)]
        lit: bool,
        /// Print the ground light to save ink, keeping what stands on it
        /// and the grid dark.
        #[arg(long)]
        ink_saver: bool,
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        /// Show the lower levels blurred this many cells where this one is
        /// empty.
        #[arg(long, value_name = "BLUR")]
        lower_levels: Option<f32>,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
    },
    /// Time a map's lighting bake, geometry rebuild and frame, to compare
    /// before and after a change.
    Bench {
        map: PathBuf,
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        /// How many times each is measured; the best and the median are shown.
        #[arg(long, default_value_t = 5)]
        runs: u32,
        /// Don't load textures, so only the map's shapes are timed.
        #[arg(long)]
        no_textures: bool,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
        #[command(flatten)]
        lighting: LightingArgs,
    },
    /// Find the rooms on a level, as the assistant's room picker does, and
    /// draw them over the map.
    Rooms {
        map: PathBuf,
        /// Where to write the picture; without it they're only listed.
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Show only the room at this point, x,y in grid cells, and what the
        /// assistant is told about it. Further pairs join more rooms to it.
        #[arg(long, value_delimiter = ',')]
        at: Option<Vec<f32>>,
        /// Output width in pixels.
        #[arg(long, default_value_t = 2048)]
        width: u32,
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
    },
    /// List the models an Ollama server has, and what they can do.
    Models {
        #[arg(long)]
        ollama: Option<String>,
    },
    /// Ask the AI assistant to furnish a room. Claude and GPT cost money. They
    /// take their keys from ANTHROPIC_API_KEY and OPENAI_API_KEY, in the
    /// environment or ./.env.
    Assist {
        map: PathBuf,
        /// What to ask for. Further ones follow up on it.
        #[arg(required = true)]
        prompts: Vec<String>,
        /// The .mappie file to write; follow-ups' get a number added.
        #[arg(short, long)]
        out: PathBuf,
        /// A point in the room, x,y in grid cells.
        #[arg(long, value_delimiter = ',', required = true)]
        at: Vec<f32>,
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        /// A claude-… or gpt-… model, or else one of Ollama's.
        #[arg(long, default_value = "claude-haiku-5-5")]
        model: String,
        /// Where Ollama is, if not in OLLAMA_HOST.
        #[arg(long)]
        ollama: Option<String>,
        /// How hard it thinks: low, medium or high.
        #[arg(long, default_value = "medium")]
        effort: String,
        /// Show every tool call and its answer.
        #[arg(long)]
        verbose: bool,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
    },
    /// Search for objects as the assistant does.
    Search {
        /// What to look for: "walnut bed".
        query: Vec<String>,
        /// Colours to list first, as a level's style.
        #[arg(long, value_delimiter = ',')]
        style: Vec<String>,
        /// List what's in this tag instead.
        #[arg(long)]
        tag: Option<String>,
        /// Orders results that are as good as each other.
        #[arg(long, default_value_t = 0)]
        seed: u64,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
    },
    /// Draw the numbered sheet of pictures the assistant chooses from.
    Sheet {
        /// Ids from a search: 812, 812/walnut or 812/walnut/2.
        ids: Vec<String>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
    },
    /// Place things in a room as the assistant does, from a JSON list of
    /// placements, and save the result as a .mappie file.
    Place {
        map: PathBuf,
        /// The placements: how each relates to the room and the others.
        plan: PathBuf,
        /// A JSON list of changes to make to them afterwards.
        #[arg(long)]
        then: Option<PathBuf>,
        /// The .mappie file to write.
        #[arg(short, long)]
        out: PathBuf,
        /// A point in the room, x,y in grid cells.
        #[arg(long, value_delimiter = ',', required = true)]
        at: Vec<f32>,
        /// Which level, counting from 0.
        #[arg(long, default_value_t = 0)]
        level: usize,
        #[arg(long, default_value = "dd/Dungeondraft.pck")]
        dd: PathBuf,
        #[arg(long, default_value = "samples")]
        packs: PathBuf,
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
            level,
            show_below,
            lower_levels,
            time,
            frames,
            fps,
            lighting,
        } => render(
            &map,
            &out,
            width,
            cells.as_deref(),
            &dd,
            &packs,
            !no_grid,
            level,
            show_below,
            lower_levels,
            (time, frames, fps),
            &lighting,
        )?,
        Command::ExportMvtt {
            map,
            out,
            ppc,
            level,
            lower_levels,
            check,
            dd,
            packs,
            lighting,
        } => {
            let options = mappie_render::mvtt::Options {
                pixels_per_cell: ppc,
                below: lower_levels,
            };
            let check = check.as_deref();
            export_mvtt(&map, &out, &options, level, check, &dd, &packs, &lighting)?;
        }
        Command::ExportVtt {
            map,
            out,
            ppc,
            baked,
            grid,
            webp,
            leave_out_vision_only,
            as_objects,
            level,
            lower_levels,
            dd,
            packs,
            lighting,
        } => {
            let options = mappie_render::vtt::Options {
                pixels_per_grid: ppc,
                baked_lighting: baked,
                vision_only: !leave_out_vision_only,
                objects_as_walls: !as_objects,
                ..Default::default()
            };
            export_vtt(
                &map,
                &out,
                &options,
                match webp {
                    true => mappie_render::vtt::PictureFormat::WebP,
                    false => mappie_render::vtt::PictureFormat::Png,
                },
                grid,
                level,
                lower_levels,
                &dd,
                &packs,
                &lighting,
            )?
        }
        Command::Print {
            map,
            out,
            cell,
            dpi,
            paper,
            grid,
            lit,
            ink_saver,
            level,
            lower_levels,
            dd,
            packs,
        } => {
            use mappie_doc::print::{self, Paper};
            let paper = match paper.as_deref().map(str::to_ascii_lowercase).as_deref() {
                None => None,
                Some("letter") => Some(Paper::Letter),
                Some("a4") => Some(Paper::A4),
                Some(other) => anyhow::bail!("no paper called {other}: letter or a4"),
            };
            let doc = load_doc(&map)?;
            if level >= doc.levels.len() {
                anyhow::bail!("the map has {} level(s)", doc.levels.len());
            }
            let assets = open_assets(&dd, &packs)?;
            let ppc = ((cell * dpi as f32).round() as u32).max(1);
            let mut headless =
                mappie_render::headless::Headless::new().map_err(anyhow::Error::msg)?;
            headless.load_level(&doc, level, &assets);
            let start = std::time::Instant::now();
            let picture = headless.print(
                &doc,
                level,
                &assets,
                &mappie_render::print::Options {
                    pixels_per_cell: ppc,
                    grid,
                    lighting: lit,
                    below: lower_levels,
                    ink_saver,
                },
            );
            let drawn = start.elapsed();
            let layout = print::Layout::new(
                glam::UVec2::new(doc.grid.width, doc.grid.height),
                &print::Options {
                    cell: cell * print::POINTS_PER_INCH,
                    pixels_per_cell: ppc,
                    paper,
                },
            );
            let grey = print::grey(&picture);
            let file = std::fs::File::create(&out)
                .with_context(|| format!("writing {}", out.display()))?;
            print::write_pdf(&grey, &layout, file)?;
            println!(
                "{}x{} pixels on {} page(s), {} across and {} down -> {} (drawn in {:.1?}, saved in {:.1?})",
                picture.width(),
                picture.height(),
                layout.pages.len(),
                layout.columns,
                layout.rows,
                out.display(),
                drawn,
                start.elapsed() - drawn,
            );
        }
        Command::Bench {
            map,
            level,
            runs,
            no_textures,
            dd,
            packs,
            lighting,
        } => bench(&map, level, runs, no_textures, &dd, &packs, &lighting)?,
        Command::Rooms {
            map,
            out,
            at,
            width,
            level,
            dd,
            packs,
        } => rooms(
            &map,
            out.as_deref(),
            at.as_deref(),
            width,
            level,
            &dd,
            &packs,
        )?,
        Command::Models { ollama } => {
            let models =
                mappie_assistant::ollama::models(&ollama_at(ollama)).map_err(anyhow::Error::msg)?;
            for m in models {
                println!(
                    "{}: {}, {}{}",
                    m.name,
                    if m.tools {
                        "tools"
                    } else {
                        "NO TOOLS, so no use here"
                    },
                    if m.sees {
                        "sees pictures"
                    } else {
                        "no pictures"
                    },
                    m.remote
                        .map_or_else(String::new, |r| format!(", runs on {r}")),
                );
            }
        }
        Command::Assist {
            map,
            prompts,
            out,
            at,
            level,
            model,
            ollama,
            effort,
            verbose,
            dd,
            packs,
        } => {
            let &[x, y] = &at[..] else {
                anyhow::bail!("--at takes one x,y pair");
            };
            anyhow::ensure!(
                out.extension().is_some_and(|e| e == "mappie"),
                "the output has to be a .mappie file"
            );
            let mut doc = load_doc(&map)?;
            anyhow::ensure!(level < doc.levels.len(), "there's no such level");
            let at = glam::Vec2::new(x, y) * doc.grid.cell_size;
            let mut model = Model::new(&model, &effort, &ollama_at(ollama))?;
            let lib = open_assets(&dd, &packs)?;
            assist(
                &mut doc, &prompts, &out, at, level, &mut model, verbose, &lib,
            )?;
        }
        Command::Search {
            query,
            style,
            tag,
            seed,
            dd,
            packs,
        } => {
            use mappie_assistant::{Assets, DrawnSizes, Style};
            let lib = open_assets(&dd, &packs)?;
            let start = Instant::now();
            let assets = Assets::new(&lib);
            let sorted = start.elapsed();
            let start = Instant::now();
            let style = Style {
                colours: style,
                ..assets.style(&mappie_doc::Document::new(1, 1), 0)
            };
            let results = match &tag {
                Some(tag) => assets
                    .in_tag(tag, &style, seed)
                    .map_err(anyhow::Error::msg)?,
                None => assets.search(&query.join(" "), &style, seed),
            };
            let searched = start.elapsed();
            let sizes = DrawnSizes::new(&lib);
            let start = Instant::now();
            print!("{}", results.describe(|p| sizes.get(p), 0.8, 256.0));
            println!(
                "\n{} kinds sorted out in {sorted:.2?}, searched in {searched:.2?}, sizes read in {:.2?}",
                assets.kinds(),
                start.elapsed()
            );
        }
        Command::Sheet {
            ids,
            out,
            dd,
            packs,
        } => {
            use mappie_assistant::{Assets, sheet};
            let lib = open_assets(&dd, &packs)?;
            let assets = Assets::new(&lib);
            let mut pictures = Vec::new();
            for id in &ids {
                let covered = assets
                    .covered(id, &Default::default())
                    .map_err(anyhow::Error::msg)?;
                for (id, path) in covered {
                    if pictures.len() < sheet::MOST {
                        pictures.push(lib.load_image(path)?);
                        println!("{} = {id}", pictures.len());
                    }
                }
            }
            sheet::sheet(&pictures).save(&out)?;
        }
        Command::Place {
            map,
            plan,
            then,
            out,
            at,
            level,
            dd,
            packs,
        } => place(&map, &plan, then.as_deref(), &out, &at, level, &dd, &packs)?,
        Command::Import { map, out } => {
            let dd = DdMap::open(&map).with_context(|| format!("parsing {}", map.display()))?;
            let name = map
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let (doc, warnings) = mappie_doc::import_dungeondraft(&dd, &name)?;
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

/// Times what editing a map costs: the lighting bake, rebuilding its
/// geometry, and drawing a frame.
fn bench(
    map: &PathBuf,
    level: usize,
    runs: u32,
    no_textures: bool,
    dd: &Path,
    packs: &Path,
    lighting: &LightingArgs,
) -> Result<()> {
    let mut doc = load_doc(map)?;
    lighting.apply(&mut doc).map_err(|e| anyhow::anyhow!(e))?;
    if level >= doc.levels.len() {
        anyhow::bail!("the map has {} level(s)", doc.levels.len());
    }
    let assets = if no_textures {
        mappie_assets::AssetLibrary::new()
    } else {
        open_assets(dd, packs)?
    };
    let mut headless = mappie_render::headless::Headless::new().map_err(anyhow::Error::msg)?;
    let report = headless.load_level(&doc, level, &assets);
    println!(
        "{} textures ({} failed) loaded in {:.2?}",
        report.textures,
        report.failed.len(),
        report.elapsed
    );
    let runs = runs.max(1);
    let show = |what: &str, mut times: Vec<std::time::Duration>| {
        times.sort();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
        println!(
            "{what:<18} best {:6.2} ms   median {:6.2} ms",
            ms(times[0]),
            ms(times[times.len() / 2])
        );
    };
    // The first of each warms up pipelines and caches.
    headless.time_relights(&doc, level, &assets, 2);
    show(
        "lighting bake",
        (0..runs)
            .map(|_| headless.time_relights(&doc, level, &assets, 20))
            .collect(),
    );
    show(
        "geometry rebuild",
        (0..runs)
            .map(|_| headless.time_rebuilds(&doc, level, &assets, 20))
            .collect(),
    );
    let camera = mappie_render::Camera {
        center: doc.grid.world_size() * 0.5,
        zoom: 1920.0 / doc.grid.world_size().x.max(1.0),
    };
    let view = mappie_render::ViewOptions {
        show_grid: true,
        show_lighting: true,
        ..Default::default()
    };
    let size = glam::UVec2::new(1920, 1080);
    headless.render(&camera, size, &view);
    // A sixtieth of a second apart, as when the map moves, so what's
    // worked out again only as time passes counts.
    show(
        "1080p frame",
        (1..=runs.max(10))
            .map(|i| {
                let view = mappie_render::ViewOptions {
                    time: i as f32 / 60.0,
                    ..view
                };
                let start = Instant::now();
                headless.render(&camera, size, &view);
                start.elapsed()
            })
            .collect(),
    );
    Ok(())
}

/// Dungeondraft's own assets and every pack in `packs`, warning about
/// packs that can't be read.
fn open_assets(
    dd: &std::path::Path,
    packs: &std::path::Path,
) -> Result<mappie_assets::AssetLibrary> {
    let mut assets = mappie_assets::AssetLibrary::new();
    assets.add_pack(dd)?;
    for (path, e) in assets.add_pack_dir(packs)? {
        eprintln!("warning: {}: {e}", path.display());
    }
    Ok(assets)
}

fn load_doc(path: &PathBuf) -> Result<mappie_doc::Document> {
    if path.extension().is_some_and(|e| e == "dungeondraft_map") {
        let dd = DdMap::open(path).with_context(|| format!("parsing {}", path.display()))?;
        Ok(mappie_doc::import_dungeondraft(&dd, "")?.0)
    } else {
        Ok(mappie_doc::Document::open(path)?)
    }
}

#[allow(clippy::too_many_arguments)]
fn place(
    map: &PathBuf,
    plan: &Path,
    then: Option<&Path>,
    out: &Path,
    at: &[f32],
    level: usize,
    dd: &Path,
    packs: &Path,
) -> Result<()> {
    use mappie_assistant::{Assets, Change, DrawnSizes, Placement, Room};
    use mappie_doc::spaces::Spaces;
    anyhow::ensure!(
        out.extension().is_some_and(|e| e == "mappie"),
        "the output has to be a .mappie file"
    );
    let plan: Vec<Placement> = serde_json::from_slice(&std::fs::read(plan)?)?;
    let then: Vec<Change> = match then {
        Some(p) => serde_json::from_slice(&std::fs::read(p)?)?,
        None => Vec::new(),
    };
    let mut doc = load_doc(map)?;
    let spaces = {
        let lvl = doc.levels.get(level).context("there's no such level")?;
        Spaces::find(lvl, &doc.grid)
    };
    let &[x, y] = at else {
        anyhow::bail!("--at takes one x,y pair");
    };
    let picked = spaces
        .at(glam::Vec2::new(x, y) * doc.grid.cell_size)
        .context("there's no room there")?;
    let assets = open_assets(dd, packs)?;
    let sizes = DrawnSizes::new(&assets);
    let drawn = |p: &str| sizes.get(p);
    let found = Assets::new(&assets);
    let style = found.style(&doc, level);
    // Full paths are handy here; the assistant only gets ids.
    let asset = |id: &str| match assets.contains(id) {
        true => Ok(id.to_owned()),
        false => found.resolve(id, &style),
    };
    let mut room = Room::new(&doc, level, &spaces, &[picked], &Default::default(), drawn)
        .context("the room is empty")?;
    let start = Instant::now();
    let mut names = Default::default();
    let (_, mut reports) = mappie_assistant::place(
        &mut doc, level, &mut room, &mut names, &plan, &asset, &drawn,
    );
    let (_, changed) = mappie_assistant::change(
        &mut doc, level, &mut room, &mut names, &then, &asset, &drawn,
    );
    reports.extend(changed);
    let took = start.elapsed();
    for r in &reports {
        println!("{r}");
    }
    println!(
        "\n{}\nplaced in {took:.2?}",
        room.describe(&doc.levels[level])
    );
    doc.save(out)?;
    Ok(())
}

/// A model, and what it charges.
struct Model {
    provider: Box<dyn mappie_assistant::Provider>,
    /// Dollars for a million tokens: new input, cached input and output.
    prices: Option<[f64; 3]>,
}

impl Model {
    fn new(model: &str, effort: &str, ollama: &str) -> Result<Self> {
        use mappie_assistant::{Anthropic, Ollama, OpenAi};
        // Claude's as of 2026-11-03, GPT's of 2026-12-16. The cheapest ones'
        // are for prompts up to 100,000 tokens, and GPT's up to 272,000.
        let prices = match model {
            "claude-haiku-5-5" | "gpt-6-luna" => Some([0.10, 0.01, 0.50]),
            "claude-sonnet-5-5" | "gpt-6.2-sol" => Some([2.0, 0.10, 10.0]),
            "claude-opus-5-5" => Some([4.0, 0.20, 20.0]),
            "gpt-6.1-terra" => Some([1.0, 0.05, 5.0]),
            "gpt-6.3-astra" => Some([8.0, 0.40, 40.0]),
            _ => None,
        };
        let provider: Box<dyn mappie_assistant::Provider> = if model.starts_with("claude-") {
            let key = api_key(&["ANTHROPIC_API_KEY", "ANT_API_KEY"])?;
            Box::new(Anthropic::new(key, model, effort))
        } else if model.starts_with("gpt-") && !model.contains(':') {
            Box::new(OpenAi::new(&api_key(&["OPENAI_API_KEY"])?, model, effort))
        } else {
            let all = mappie_assistant::ollama::models(ollama).map_err(anyhow::Error::msg)?;
            let found = all.into_iter().find(|m| m.name == model);
            let found = found.with_context(|| format!("Ollama has no {model}; see `models`"))?;
            anyhow::ensure!(found.tools, "{model} can't use tools");
            Box::new(Ollama::new(ollama, found))
        };
        Ok(Self { provider, prices })
    }

    fn cost(&self, u: mappie_assistant::Usage) -> Option<f64> {
        let [input, cached, output] = self.prices?;
        // Writing to the cache costs a quarter more than plain input.
        let new = u.input as f64 + u.cache_write as f64 * 1.25;
        Some((new * input + u.cache_read as f64 * cached + u.output as f64 * output) / 1e6)
    }
}

/// Where Ollama is, if it isn't `given`.
fn ollama_at(given: Option<String>) -> String {
    let set = || setting(&["OLLAMA_HOST"]);
    given
        .or_else(set)
        .unwrap_or_else(|| mappie_assistant::ollama::ADDRESS.into())
}

/// The key by one of `names`. Never print it.
fn api_key(names: &[&str]) -> Result<String> {
    setting(names).with_context(|| format!("there's no {} in the environment or .env", names[0]))
}

/// What the first of `names` is set to, in the environment or .env.
fn setting(names: &[&str]) -> Option<String> {
    if let Some(value) = names.iter().find_map(|n| std::env::var(n).ok()) {
        return Some(value);
    }
    let file = std::fs::read_to_string(".env").unwrap_or_default();
    let value = file.lines().find_map(|l| {
        let (name, value) = l.trim().split_once('=')?;
        let name = name.trim().trim_start_matches("export ");
        names
            .contains(&name)
            .then(|| value.trim().trim_matches(['"', '\'']).to_owned())
    });
    value.filter(|v| !v.is_empty())
}

#[allow(clippy::too_many_arguments)]
fn assist(
    doc: &mut mappie_doc::Document,
    prompts: &[String],
    out: &Path,
    at: glam::Vec2,
    level: usize,
    model: &mut Model,
    verbose: bool,
    lib: &mappie_assets::AssetLibrary,
) -> Result<()> {
    use mappie_assistant::{Assets, Assistant, DrawnSizes, Event, Stop};
    let (assets, sizes) = (Assets::new(lib), DrawnSizes::new(lib));
    let mut assistant = Assistant::new(lib, &assets, &sizes, level, vec![at]);
    let stop = Stop::default();
    for (i, prompt) in prompts.iter().enumerate() {
        println!("> {prompt}");
        let start = Instant::now();
        let done = assistant.run(doc, model.provider.as_mut(), prompt, &stop, |e| match e {
            Event::Said(text) => println!("  {text}"),
            Event::Calling(_) => {}
            Event::Called { call, answer, .. } if verbose => {
                println!("[{}] {}\n{answer}", call.name, call.input);
            }
            Event::Called { call, .. } => println!("  [{}]", call.name),
        });
        let u = done.usage;
        println!(
            "= {} steps, {:.0} s, {} new + {} cached in, {} out{}",
            done.steps,
            start.elapsed().as_secs_f32(),
            u.input + u.cache_write,
            u.cache_read,
            u.output,
            model
                .cost(u)
                .map_or_else(String::new, |c| format!(", ${c:.4}")),
        );
        if let Some(problem) = done.problem {
            println!("! {problem}");
        }
        let file = match i {
            0 => out.to_owned(),
            _ => out.with_extension(format!("{}.mappie", i + 1)),
        };
        doc.save(&file)?;
    }
    Ok(())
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
    /// How tall walls are, in cells.
    #[arg(long)]
    wall_height: Option<f32>,
    /// Sunlight on every level: compass bearing and angle above the
    /// horizon in degrees, e.g. `315,40`.
    #[arg(long, value_delimiter = ',')]
    sun: Option<Vec<f32>>,
    /// The sun's strength (with --sun).
    #[arg(long)]
    sun_intensity: Option<f32>,
    /// Ambient light on every level, as `#rrggbb`.
    #[arg(long)]
    ambient: Option<String>,
    /// Sky light's strength on every level (0 = none).
    #[arg(long)]
    sky: Option<f32>,
    /// Without the level's own lights.
    #[arg(long)]
    no_lights: bool,
    /// Light every level as a new map at this time would be, before the
    /// other options: day, golden-hour, moonlight or no-moon.
    #[arg(long)]
    time_of_day: Option<String>,
    /// Cloud shade on the sun, 0 (clear) to 1 (overcast).
    #[arg(long)]
    clouds: Option<f32>,
    /// How big clouds are, in cells.
    #[arg(long)]
    cloud_size: Option<f32>,
    /// Which pattern of clouds.
    #[arg(long)]
    cloud_seed: Option<u32>,
    /// Move the clouds right and down by this many cells, e.g. `4,-2.5`.
    #[arg(long, value_delimiter = ',', allow_hyphen_values = true)]
    cloud_offset: Option<Vec<f32>>,
    /// Share of the clouds to leave out, 0 to 1: fewer, but about as big.
    #[arg(long)]
    cloud_gaps: Option<f32>,
    /// The bearing the wind blows the clouds towards, in degrees: 0 is the
    /// top of the map, 90 its right.
    #[arg(long)]
    cloud_wind: Option<f32>,
    /// How fast the clouds drift with the wind, in cells a second (see
    /// render's --time).
    #[arg(long)]
    cloud_drift: Option<f32>,
    /// Cover the whole map in smoke: smoke, black-smoke, steam, fog, mist,
    /// haze, dust or poison-gas. `none` takes away what there is.
    #[arg(long)]
    smoke: Option<String>,
    /// How much of it there is, 0 to 1.
    #[arg(long, default_value_t = 1.0)]
    smoke_amount: f32,
    /// How much water's ripples bend what's beneath, 0 to 1.
    #[arg(long)]
    refraction: Option<f32>,
    /// How strong the light water gathers on the bottom is, 0 to 1.
    #[arg(long)]
    caustics: Option<f32>,
    /// How wide that light's meshes are, in cells.
    #[arg(long)]
    caustic_size: Option<f32>,
    /// How brightly water glints, 0 to 1.
    #[arg(long)]
    glints: Option<f32>,
    /// Start every level's look from a preset, before the other look
    /// options: neutral, warm, cold, moonlit, golden or vivid.
    #[arg(long)]
    look: Option<String>,
    /// Brightness in stops (+1 doubles it).
    #[arg(long, allow_hyphen_values = true)]
    exposure: Option<f32>,
    /// Contrast, 1 as lit.
    #[arg(long)]
    contrast: Option<f32>,
    /// Saturation, 1 as lit.
    #[arg(long)]
    saturation: Option<f32>,
    /// White balance, -1 (cool) to 1 (warm).
    #[arg(long, allow_hyphen_values = true)]
    warmth: Option<f32>,
    /// How much bright light blooms, 0 for none.
    #[arg(long)]
    bloom: Option<f32>,
    /// How far bloom spills, in cells.
    #[arg(long)]
    bloom_size: Option<f32>,
    /// How bright light must be to bloom (1 = the art in full light).
    #[arg(long)]
    bloom_threshold: Option<f32>,
    /// A picture of a LUT to put every level's colours through.
    #[arg(long)]
    lut: Option<PathBuf>,
    /// How much of what the LUT does shows, 0 to 1.
    #[arg(long)]
    lut_strength: Option<f32>,
}

impl LightingArgs {
    fn apply(&self, doc: &mut mappie_doc::Document) -> Result<(), String> {
        let l = &mut doc.lighting;
        l.enabled &= !self.no_light;
        l.light_size = self.light_size.unwrap_or(l.light_size);
        l.bounce = self.bounce.unwrap_or(l.bounce);
        l.bounce_reach = self.bounce_reach.unwrap_or(l.bounce_reach);
        l.brightness = self.brightness.unwrap_or(l.brightness);
        l.wall_height = self.wall_height.unwrap_or(l.wall_height);
        let w = &mut doc.water_effects;
        w.refraction = self.refraction.unwrap_or(w.refraction);
        w.caustics = self.caustics.unwrap_or(w.caustics);
        w.caustic_size = self.caustic_size.unwrap_or(w.caustic_size);
        w.glints = self.glints.unwrap_or(w.glints);
        let ambient = match &self.ambient {
            Some(hex) => Some(
                mappie_doc::Color::from_hex(hex)
                    .ok_or(format!("--ambient: not a colour: {hex}"))?,
            ),
            None => None,
        };
        let time = match self.time_of_day.as_deref() {
            None => None,
            Some(name) => Some(
                mappie_doc::sun::TimeOfDay::ALL
                    .into_iter()
                    .find(|t| {
                        t.name()
                            .to_lowercase()
                            .replace([' ', ','], "-")
                            .starts_with(name)
                    })
                    .ok_or(format!("--time-of-day: not one I know: {name}"))?,
            ),
        };
        let preset = match self.look.as_deref() {
            None => None,
            Some(name) => Some(
                mappie_doc::look::Preset::ALL
                    .into_iter()
                    .find(|p| p.name().to_lowercase().starts_with(name))
                    .ok_or(format!("--look: not one I know: {name}"))?,
            ),
        };
        let lut = match &self.lut {
            None => None,
            Some(path) => {
                let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
                let picture = std::fs::read(path).map_err(|e| failed(&e))?;
                let cube = mappie_doc::lut::Cube::from_picture(&picture).map_err(|e| failed(&e))?;
                Some(doc.add_lut(
                    &path.file_stem().unwrap_or_default().to_string_lossy(),
                    cube,
                ))
            }
        };
        use mappie_doc::{Smoke, smoke::Style};
        let smoke = match self.smoke.as_deref() {
            None => None,
            Some("none") => Some(None),
            Some(name) => {
                let style = Style::ALL
                    .into_iter()
                    .find(|s| s.name.to_lowercase().replace(' ', "-") == name)
                    .ok_or(format!("--smoke: not one I know: {name}"))?;
                Some(Some(style.apply(Smoke {
                    everywhere: self.smoke_amount,
                    ..Smoke::new(&doc.grid)
                })))
            }
        };
        for level in &mut doc.levels {
            if let Some(smoke) = &smoke {
                level.smoke = smoke.clone();
            }
            if let Some(t) = time {
                t.apply(level);
            }
            if let Some(p) = preset {
                level.look.start_from(p);
            }
            let look = &mut level.look;
            look.exposure = self.exposure.unwrap_or(look.exposure);
            look.contrast = self.contrast.unwrap_or(look.contrast);
            look.saturation = self.saturation.unwrap_or(look.saturation);
            look.warmth = self.warmth.unwrap_or(look.warmth);
            look.bloom = self.bloom.unwrap_or(look.bloom);
            look.bloom_size = self.bloom_size.unwrap_or(look.bloom_size);
            look.bloom_threshold = self.bloom_threshold.unwrap_or(look.bloom_threshold);
            look.lut = lut.or(look.lut);
            look.lut_strength = self.lut_strength.unwrap_or(look.lut_strength);
            level.sun.clouds = self.clouds.unwrap_or(level.sun.clouds);
            level.sun.cloud_size = self.cloud_size.unwrap_or(level.sun.cloud_size);
            level.sun.cloud_seed = self.cloud_seed.unwrap_or(level.sun.cloud_seed);
            level.sun.cloud_gaps = self.cloud_gaps.unwrap_or(level.sun.cloud_gaps);
            level.sun.cloud_wind = self.cloud_wind.unwrap_or(level.sun.cloud_wind);
            level.sun.cloud_drift = self.cloud_drift.unwrap_or(level.sun.cloud_drift);
            if let Some(by) = &self.cloud_offset {
                let &[x, y] = by.as_slice() else {
                    return Err("--cloud-offset takes two numbers, e.g. 4,-2.5".into());
                };
                level.sun.cloud_offset = glam::Vec2::new(x, y);
            }
            if let Some(a) = ambient {
                level.ambient_light = a;
            }
            if let Some(sun) = &self.sun {
                if sun.len() != 2 {
                    return Err("--sun takes a bearing and an angle, e.g. 315,40".into());
                }
                level.sun.enabled = true;
                level.sun.direction = sun[0];
                level.sun.angle = sun[1];
            }
            level.sun.intensity = self.sun_intensity.unwrap_or(level.sun.intensity);
            level.sky.intensity = self.sky.unwrap_or(level.sky.intensity);
            if self.no_lights {
                level.lights.clear();
            }
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn export_mvtt(
    map: &Path,
    out: &Path,
    options: &mappie_render::mvtt::Options,
    level: usize,
    check: Option<&Path>,
    dd: &Path,
    packs: &Path,
    lighting: &LightingArgs,
) -> Result<()> {
    use mappie_doc::mvtt::File;
    let mut doc = load_doc(&map.to_path_buf())?;
    lighting.apply(&mut doc).map_err(|e| anyhow::anyhow!(e))?;
    if level >= doc.levels.len() {
        anyhow::bail!("the map has {} level(s)", doc.levels.len());
    }
    let assets = open_assets(dd, packs)?;
    let mut headless = mappie_render::headless::Headless::new().map_err(anyhow::Error::msg)?;
    // Not counted: the editor has it loaded already.
    headless.load_level(&doc, level, &assets);
    let start = std::time::Instant::now();
    let file = headless
        .save_mvtt(&doc, level, &assets, options)
        .map_err(anyhow::Error::msg)?;
    let made = start.elapsed();
    let writer = std::io::BufWriter::new(
        std::fs::File::create(out).with_context(|| format!("writing {}", out.display()))?,
    );
    file.write(writer)?;
    println!(
        "{}: {:.1} MB, made in {:.2} s and written in {:.2}: {} lines, {} openings, {} lights",
        out.display(),
        std::fs::metadata(out)?.len() as f64 / 1e6,
        made.as_secs_f64(),
        (start.elapsed() - made).as_secs_f64(),
        file.map.lines.len(),
        file.map.openings.len(),
        file.map.lights.len()
    );
    let mut parts: Vec<(&String, usize)> = file.parts.iter().map(|(n, d)| (n, d.len())).collect();
    parts.sort_by_key(|&(_, size)| std::cmp::Reverse(size));
    for (name, size) in parts.iter().take(8) {
        println!("  {name}: {:.2} MB unpacked", *size as f64 / 1e6);
    }

    let Some(folder) = check else { return Ok(()) };
    std::fs::create_dir_all(folder)?;
    let mut read = File::read(std::io::BufReader::new(std::fs::File::open(out)?))?;
    let size = glam::UVec2::new(doc.grid.width, doc.grid.height) * options.pixels_per_cell;
    let shown = mappie_render::ViewOptions {
        show_grid: false,
        ..Default::default()
    };
    for (name, flip) in [("as-is", false), ("doors-flipped", true)] {
        if flip {
            let flipped: Vec<u64> = read.map.openings.iter().map(|o| o.id).collect();
            if flipped.is_empty() {
                continue;
            }
            for o in &mut read.map.openings {
                o.closed = !o.closed;
            }
            for p in &mut doc.levels[level].portals {
                p.closed ^= flipped.contains(&p.id);
            }
        }
        headless.load_level(&doc, level, &assets);
        let ours = headless.picture(&mappie_render::backdrop::Picture {
            doc: &doc,
            level,
            assets: &assets,
            camera: mappie_render::Camera {
                center: doc.grid.world_size() * 0.5,
                zoom: options.pixels_per_cell as f32 / doc.grid.cell_size,
            },
            size,
            options: shown,
            tabletop: None,
            below: options.below,
        });
        let theirs = headless
            .mvtt_picture(&read, size, &shown)
            .map_err(anyhow::Error::msg)?;
        println!("{name}: {}", difference(&ours, &theirs));
        let mut apart = image::RgbaImage::new(size.x, size.y);
        for (to, (a, b)) in apart.pixels_mut().zip(ours.pixels().zip(theirs.pixels())) {
            let d = |c: usize| a[c].abs_diff(b[c]).saturating_mul(8);
            *to = image::Rgba([d(0), d(1), d(2), 255]);
        }
        for (what, image) in [("mappie", &ours), ("file", &theirs), ("difference", &apart)] {
            image.save(folder.join(format!("{name}-{what}.png")))?;
        }
    }
    Ok(())
}

/// How far apart two pictures of one size are, in steps of 255.
fn difference(a: &image::RgbaImage, b: &image::RgbaImage) -> String {
    let mut counts = [0u64; 256];
    let mut total = 0u64;
    for (a, b) in a.pixels().zip(b.pixels()) {
        let apart = (0..3).map(|c| a[c].abs_diff(b[c]));
        total += apart.clone().map(u64::from).sum::<u64>();
        counts[usize::from(apart.max().unwrap_or(0))] += 1;
    }
    let pixels: u64 = counts.iter().sum();
    let over = |n: usize| 100.0 * counts[n + 1..].iter().sum::<u64>() as f64 / pixels as f64;
    format!(
        "average difference {:.3} of 255, {:.3}% of pixels off by more than 2, {:.3}% by more \
         than 8, {:.4}% by more than 32, most {}",
        total as f64 / (pixels * 3) as f64,
        over(2),
        over(8),
        over(32),
        counts.iter().rposition(|&n| n > 0).unwrap_or(0)
    )
}

#[allow(clippy::too_many_arguments)]
fn export_vtt(
    map: &PathBuf,
    out: &PathBuf,
    options: &mappie_render::vtt::Options,
    format: mappie_render::vtt::PictureFormat,
    grid: bool,
    level: usize,
    lower_levels: Option<f32>,
    dd: &Path,
    packs: &Path,
    lighting: &LightingArgs,
) -> Result<()> {
    use mappie_render::vtt;
    let mut doc = load_doc(map)?;
    lighting.apply(&mut doc).map_err(|e| anyhow::anyhow!(e))?;
    let Some(lvl) = mappie_doc::roofs::as_lit(&doc, level) else {
        anyhow::bail!("the map has {} level(s)", doc.levels.len());
    };
    let assets = open_assets(dd, packs)?;
    let size = glam::UVec2::new(doc.grid.width, doc.grid.height) * options.pixels_per_grid;
    if format == vtt::PictureFormat::WebP && size.max_element() > vtt::MAX_WEBP_SIDE {
        anyhow::bail!(
            "{}×{} pixels is too big for WebP (at most {} across): use PNG, or lower --ppc",
            size.x,
            size.y,
            vtt::MAX_WEBP_SIDE
        );
    }
    let mut headless = mappie_render::headless::Headless::new().map_err(anyhow::Error::msg)?;
    headless.load_level(&doc, level, &assets);
    let r = headless.renderer();
    let vtt::Export {
        mut file,
        sealed,
        gaps,
    } = vtt::build(&lvl, &doc.grid, &doc.lighting, options, |p| r.vtt_sprite(p));
    let camera = mappie_render::Camera {
        center: doc.grid.world_size() * 0.5,
        zoom: options.pixels_per_grid as f32 / doc.grid.cell_size,
    };
    let picture = headless.picture(&mappie_render::backdrop::Picture {
        doc: &doc,
        level,
        assets: &assets,
        camera,
        size,
        options: mappie_render::ViewOptions {
            show_grid: grid,
            ..Default::default()
        },
        tabletop: Some(options),
        below: lower_levels,
    });
    file.set_picture(&vtt::encode_picture(&picture, format).map_err(anyhow::Error::msg)?);
    let writer = std::io::BufWriter::new(
        std::fs::File::create(out).with_context(|| format!("writing {}", out.display()))?,
    );
    file.write(writer)?;
    println!(
        "{}x{} -> {}: {} wall lines, {} objects, {} doors, {} windows, {} lights",
        size.x,
        size.y,
        out.display(),
        file.line_of_sight.len(),
        file.objects_line_of_sight.len(),
        file.portals.iter().filter(|p| p.closed).count(),
        file.portals.iter().filter(|p| !p.closed).count(),
        file.lights.len()
    );
    if sealed > 0 {
        println!(
            "closed {sealed} slit(s) where a line stopped under {} cells short of another",
            vtt::SNAP
        );
    }
    let cell = doc.grid.cell_size;
    for g in &gaps {
        println!(
            "gap: a line ends at ({:.2}, {:.2}), {:.2} cells short of another",
            g.end.x / cell,
            g.end.y / cell,
            g.width(cell)
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render(
    map: &PathBuf,
    out: &Path,
    width: u32,
    cells: Option<&[f32]>,
    dd: &Path,
    packs: &Path,
    grid: bool,
    level: usize,
    show_below: bool,
    lower_levels: Option<f32>,
    (time, frames, fps): (f32, Option<u32>, f32),
    lighting: &LightingArgs,
) -> Result<()> {
    use glam::Vec2;
    let mut doc = load_doc(map)?;
    lighting.apply(&mut doc).map_err(|e| anyhow::anyhow!(e))?;
    let assets = open_assets(dd, packs)?;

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
    if level >= doc.levels.len() {
        anyhow::bail!("the map has {} level(s)", doc.levels.len());
    }
    let report = headless.load_level(&doc, level, &assets);
    if show_below {
        headless.load_below(&doc, level, &assets);
    }
    println!(
        "{} textures ({} failed) loaded in {:.2?}",
        report.textures,
        report.failed.len(),
        report.elapsed
    );
    let count = frames.unwrap_or(1);
    for frame in 0..count {
        let options = mappie_render::ViewOptions {
            show_grid: grid,
            show_lighting: true,
            time: time + frame as f32 / fps,
            show_below,
            ..Default::default()
        };
        let img = headless.picture(&mappie_render::backdrop::Picture {
            doc: &doc,
            level,
            assets: &assets,
            camera,
            size: px,
            options,
            tabletop: None,
            below: lower_levels,
        });
        let path = match frames {
            None => out.to_path_buf(),
            Some(_) => {
                let stem = out.file_stem().unwrap_or_default().to_string_lossy();
                let ext = out
                    .extension()
                    .map_or("png".into(), |e| e.to_string_lossy());
                out.with_file_name(format!("{stem}_{frame:04}.{ext}"))
            }
        };
        img.save(&path)
            .with_context(|| format!("writing {}", path.display()))?;
        if frames.is_none() || frame + 1 == count {
            println!("{}x{} -> {}", img.width(), img.height(), path.display());
        }
    }
    Ok(())
}

fn rooms(
    map: &PathBuf,
    out: Option<&Path>,
    at: Option<&[f32]>,
    width: u32,
    level: usize,
    dd: &Path,
    packs: &Path,
) -> Result<()> {
    use glam::Vec2;
    use mappie_doc::spaces::Spaces;
    let doc = load_doc(map)?;
    let Some(lvl) = doc.levels.get(level) else {
        anyhow::bail!("the map has {} level(s)", doc.levels.len());
    };
    let cell = doc.grid.cell_size;
    let start = Instant::now();
    let spaces = Spaces::find(lvl, &doc.grid);
    println!(
        "{} spaces found in {:.2?}",
        spaces.all().len(),
        start.elapsed()
    );
    for (i, s) in spaces.all().iter().enumerate() {
        let place = if s.outside {
            "reaches the map's edge"
        } else {
            "closed in"
        };
        println!("{:>3}: {:>6.1} cells, {place}", i + 1, s.area);
    }
    let shown: Vec<usize> = match at {
        None => (0..spaces.all().len()).collect(),
        Some(at) if at.len() % 2 != 0 => anyhow::bail!("--at takes pairs of numbers, e.g. 4,2.5"),
        Some(at) => at
            .chunks(2)
            .map(|p| {
                spaces
                    .at(Vec2::new(p[0], p[1]) * cell)
                    .with_context(|| format!("there's no room at {},{}", p[0], p[1]))
            })
            .collect::<Result<_>>()?,
    };
    if at.is_some() {
        let names: Vec<String> = shown.iter().map(|s| (s + 1).to_string()).collect();
        println!("picked: {}\n", names.join(", "));
    }
    if at.is_none() && out.is_none() {
        return Ok(());
    }

    let assets = open_assets(dd, packs)?;
    if at.is_some() {
        use mappie_assistant::{DrawnSizes, Room};
        let sizes = DrawnSizes::new(&assets);
        let start = Instant::now();
        let room = Room::new(&doc, level, &spaces, &shown, &Default::default(), |p| {
            sizes.get(p)
        })
        .context("the room is empty")?;
        print!("{}", room.describe(lvl));
        println!("\nworked out in {:.2?}", start.elapsed());
    }
    let Some(out) = out else {
        return Ok(());
    };
    let size = doc.grid.world_size();
    let zoom = width as f32 / size.x;
    let mut headless = mappie_render::headless::Headless::new().map_err(anyhow::Error::msg)?;
    headless.load_level(&doc, level, &assets);
    let mut img = headless.picture(&mappie_render::backdrop::Picture {
        doc: &doc,
        level,
        assets: &assets,
        camera: mappie_render::Camera {
            center: size * 0.5,
            zoom,
        },
        size: glam::UVec2::new(width, (size.y * zoom).round().max(1.0) as u32),
        options: mappie_render::ViewOptions {
            show_lighting: false,
            ..Default::default()
        },
        tabletop: None,
        below: None,
    });
    for (x, y, px) in img.enumerate_pixels_mut() {
        let p = (Vec2::new(x as f32, y as f32) + 0.5) / zoom;
        let Some(space) = spaces.at(p).filter(|s| shown.contains(s)) else {
            continue;
        };
        for (c, t) in px.0.iter_mut().zip(tint(space)) {
            *c = u8::midpoint(*c, t);
        }
    }
    img.save(out)
        .with_context(|| format!("writing {}", out.display()))?;
    println!("{}x{} -> {}", img.width(), img.height(), out.display());
    Ok(())
}

/// A colour for the `i`th of several things, unlike those just before it.
fn tint(i: usize) -> [u8; 3] {
    let hue = (i as f32 * 0.618_034).fract() * 6.0;
    [5.0, 3.0, 1.0].map(|shift| {
        let k = (shift + hue) % 6.0;
        (255.0 * (1.0 - k.min(4.0 - k).clamp(0.0, 1.0))) as u8
    })
}
