//! Finding assets by what they are. The packs hold well over a hundred
//! thousand objects, most of them variants and colours of each other, so
//! those are one kind with one line in the results.
//!
//! Assets go by ids like "812/walnut/2": the kind, its colour and which of
//! those it is. The last parts can be left off.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::{AssetPath, Document};

use crate::drawn::Drawn;
use crate::{names, room};

/// Words of names that only say which colour or material a variant is.
const COLOURS: [&str; 41] = [
    "ashen",
    "beige",
    "black",
    "blue",
    "brass",
    "bronze",
    "brown",
    "colorable",
    "copper",
    "cyan",
    "dark",
    "earthy",
    "gold",
    "gray",
    "green",
    "grey",
    "light",
    "marble",
    "maroon",
    "navy",
    "olive",
    "orange",
    "pink",
    "purple",
    "red",
    "redrock",
    "royal",
    "rusty",
    "sandstone",
    "silver",
    "slate",
    "steel",
    "tan",
    "teal",
    "turquoise",
    "violet",
    "volcanic",
    "walnut",
    "white",
    "yellow",
    "yellowed",
];

/// What's wrecked or grisly comes last unless it's asked for, going by its
/// name or folder.
const WRECKED: [&str; 20] = [
    "blood",
    "bloody",
    "bone",
    "broken",
    "burnt",
    "corpse",
    "damaged",
    "destroyed",
    "fallen",
    "gore",
    "gory",
    "piece",
    "rotten",
    "ruin",
    "ruined",
    "skeleton",
    "spill",
    "spilled",
    "tipped",
    "torn",
];
/// So do parts of things, going by their names.
const PARTS: [&str; 16] = [
    "connector",
    "corner",
    "divider",
    "door",
    "drawer",
    "edge",
    "flame",
    "frame",
    "headboard",
    "leg",
    "lid",
    "path",
    "side",
    "top",
    "wax",
    "rolled",
];
/// Folders for one sort of place or for add-ons, which come after others.
const LESSER: [&str; 9] = [
    "accessory",
    "arctic",
    "desert",
    "horror",
    "industrial",
    "jungle",
    "mountain",
    "themed",
    "underdark",
];

/// Words for the same thing, where packs use one and people the other.
const SAME: [&[&str]; 8] = [
    &["wood", "wooden"],
    &["round", "circle", "circular"],
    &["couch", "sofa", "settee"],
    &["bookcase", "bookshelf"],
    &["wardrobe", "closet", "armoire"],
    &["rug", "carpet"],
    &["gray", "grey"],
    &["trash", "garbage", "rubbish"],
];

/// Words that say nothing about what's looked for.
const FILLER: [&str; 10] = [
    "an", "and", "for", "in", "of", "on", "or", "some", "the", "with",
];

/// How many kinds a search lists, and colours for each.
const LISTED: usize = 10;
const COLOURS_LISTED: usize = 8;

/// Variants of one thing, colours included.
#[derive(Debug)]
struct AssetKind {
    /// Its name, without what tells its variants apart.
    name: Vec<String>,
    folder: String,
    folder_words: Vec<String>,
    /// Who made its pack, by its place in [`Assets::makers`].
    maker: usize,
    /// By colour, "" for those that have none.
    colours: BTreeMap<String, Vec<AssetPath>>,
}

/// Every object in the loaded packs, by kind.
pub struct Assets {
    kinds: Vec<AssetKind>,
    makers: Vec<String>,
    /// Whose each pack is, by its id.
    packs: HashMap<String, usize>,
}

/// What new things should look like, to match what's there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style {
    /// Woods, the most used first.
    pub colours: Vec<String>,
    /// Whose art it is. Makers draw differently enough to clash.
    pub maker: Option<String>,
}

/// One line of a search's results.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub folder: String,
    /// The colours that match, and how many variants of each.
    pub colours: Vec<(String, usize)>,
    /// One of them.
    pub example: AssetPath,
    /// Who made it, if that isn't the style's maker.
    pub maker: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Results {
    pub found: Vec<Found>,
    /// How many kinds matched, listed or not.
    pub matched: usize,
    /// Nothing matched all the words, so these match only some.
    pub partly: bool,
}

impl Assets {
    pub fn new(lib: &AssetLibrary) -> Self {
        let metas = lib.packs().iter().filter_map(|p| p.meta.as_ref());
        let makers = metas.map(|m| (m.id.clone(), m.author.clone()));
        Self::from_paths(lib.textures().map(|(p, _)| p), makers)
    }

    /// `packs` are packs' ids and makers.
    fn from_paths<'a>(
        paths: impl Iterator<Item = &'a str>,
        packs: impl Iterator<Item = (String, String)>,
    ) -> Self {
        // The first is for what's in no known pack: Dungeondraft's own.
        let mut makers = vec![String::new()];
        let packs: HashMap<String, usize> = packs
            .map(|(id, maker)| {
                let known = makers.iter().position(|m| *m == maker);
                let at = known.unwrap_or_else(|| {
                    makers.push(maker);
                    makers.len() - 1
                });
                (id, at)
            })
            .collect();
        // In order, so ids stay the same from one run to the next.
        let mut paths: Vec<&str> = paths
            .filter(|p| p.contains("/textures/objects/") && !names::is_effect(p))
            .collect();
        paths.sort_unstable();
        let mut kinds: Vec<AssetKind> = Vec::new();
        let mut index: HashMap<(&str, Vec<String>), usize> = HashMap::new();
        for path in paths {
            let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
            let (name, colour) = name_and_colour(file);
            let kind = *index.entry((folder, name)).or_insert_with_key(|(_, name)| {
                let (_, shown) = folder
                    .split_once("/textures/objects")
                    .unwrap_or(("", folder));
                kinds.push(AssetKind {
                    name: name.clone(),
                    folder: shown.trim_matches('/').replace('_', " "),
                    folder_words: words(shown),
                    maker: pack_of(folder)
                        .and_then(|p| packs.get(p))
                        .copied()
                        .unwrap_or(0),
                    colours: BTreeMap::new(),
                });
                kinds.len() - 1
            });
            let colours = &mut kinds[kind].colours;
            colours.entry(colour).or_default().push(path.to_owned());
        }
        Self {
            kinds,
            makers,
            packs,
        }
    }

    /// The style of `doc`'s level `level`, or of its others if it has nothing.
    /// On an empty map it's whoever made the most of the assets.
    pub fn style(&self, doc: &Document, level: usize) -> Style {
        let mut counts = vec![0; self.makers.len()];
        let others = (0..doc.levels.len()).filter(|&l| l != level);
        for l in std::iter::once(level).chain(others) {
            let Some(level) = doc.levels.get(l) else {
                continue;
            };
            for o in room::things(level) {
                let pack = pack_of(&o.texture).and_then(|p| self.packs.get(p));
                counts[pack.copied().unwrap_or(0)] += 1;
            }
            if counts.iter().any(|&n| n > 0) {
                let woods = room::woods(level).into_iter();
                return Style {
                    colours: woods.map(|(wood, _)| wood).collect(),
                    maker: self.most(&counts),
                };
            }
        }
        for k in &self.kinds {
            counts[k.maker] += 1;
        }
        Style {
            colours: Vec::new(),
            maker: self.most(&counts),
        }
    }

    fn most(&self, counts: &[usize]) -> Option<String> {
        let (at, _) = counts.iter().enumerate().max_by_key(|&(_, n)| n)?;
        Some(self.makers[at].clone())
    }

    pub fn kinds(&self) -> usize {
        self.kinds.len()
    }

    /// The kinds that best match `query`'s words, those in `style` first.
    pub fn search(&self, query: &str, style: &Style) -> Results {
        let mut query = words(query);
        query.retain(|w| !FILLER.contains(&&**w));
        if query.is_empty() {
            return Results::default();
        }
        let maker = style.maker.as_ref();
        let maker = maker.and_then(|m| self.makers.iter().position(|n| n == m));
        let mut matches: Vec<(Score, usize)> = Vec::new();
        for (i, kind) in self.kinds.iter().enumerate() {
            if let Some(mut score) = kind.score(&query) {
                if maker.is_some_and(|m| m != kind.maker) {
                    score.worth -= 1.5;
                }
                // Art for recolouring is a glaring red as it is.
                if !score.colours.is_empty()
                    && score.colours.iter().all(|c| c.contains("colorable"))
                {
                    score.worth -= 1.5;
                }
                matches.push((score, i));
            }
        }
        let most = matches.iter().map(|(s, _)| s.words).max().unwrap_or(0);
        matches.retain(|(s, _)| s.words == most);
        matches.sort_by(|(a, i), (b, j)| b.worth.total_cmp(&a.worth).then(i.cmp(j)));
        let all = matches.first().is_some_and(|(s, _)| s.all);
        if all {
            matches.retain(|(s, _)| s.all);
        }
        let matched = matches.len();
        let found = matches.into_iter().take(LISTED).map(|(score, i)| {
            let kind = &self.kinds[i];
            let colours = in_style(score.colours, style);
            let counted = |c: &&str| ((*c).to_owned(), kind.colours[*c].len());
            Found {
                id: (i + 1).to_string(),
                name: kind.name.join(" "),
                folder: kind.folder.clone(),
                example: kind.colours[colours[0]][0].clone(),
                colours: colours.iter().map(counted).collect(),
                maker: maker
                    .filter(|&m| m != kind.maker)
                    .map(|_| self.makers[kind.maker].clone()),
            }
        });
        Results {
            found: found.collect(),
            matched,
            partly: !all,
        }
    }

    /// The assets `id` covers, with their own full ids: all of a kind's
    /// colours, all of one colour, or just one.
    pub fn covered(&self, id: &str, style: &Style) -> Result<Vec<(String, &AssetPath)>, String> {
        let unknown =
            || format!("there's no asset \"{id}\"; give its number from a search, such as \"812\"");
        // Some models give the name after it.
        let mut parts = id.split_whitespace().next().unwrap_or_default().split('/');
        let number = parts.next().unwrap_or_default();
        let kind = number.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let kind = kind.and_then(|n| self.kinds.get(n)).ok_or_else(unknown)?;
        // A kind without colours has just its number: "812/2".
        let rest: Vec<&str> = parts.collect();
        let (colour, nth) = match rest[..] {
            [] => (None, None),
            [one] if kind.colours.contains_key(one) => (Some(one), None),
            [n] if kind.colours.contains_key("") => (Some(""), Some(n)),
            [colour, n] => (Some(colour), Some(n)),
            _ => (Some(rest[0]), None),
        };
        let colours = match colour {
            Some(c) if kind.colours.contains_key(c) => vec![c],
            Some(c) => {
                let has: Vec<&str> = kind.colours.keys().map(String::as_str).collect();
                return Err(format!(
                    "{number} doesn't come in \"{c}\", only {}",
                    has.join(", ")
                ));
            }
            None => in_style(kind.colours.keys().map(String::as_str).collect(), style),
        };
        let mut all = Vec::new();
        for c in colours {
            for (i, path) in kind.colours[c].iter().enumerate() {
                let id = match c {
                    "" => format!("{number}/{}", i + 1),
                    _ => format!("{number}/{c}/{}", i + 1),
                };
                all.push((id, path));
            }
        }
        if let Some(n) = nth {
            let n: usize = n.parse().map_err(|_| unknown())?;
            let count = all.len();
            let one = n.checked_sub(1).and_then(|n| all.into_iter().nth(n));
            return one
                .map(|a| vec![a])
                .ok_or_else(|| format!("{id} is past the last, which is {count}"));
        }
        Ok(all)
    }

    /// The one asset `id` means, the level's `style` deciding what it leaves
    /// open.
    pub fn resolve(&self, id: &str, style: &Style) -> Result<AssetPath, String> {
        let all = self.covered(id, style)?;
        Ok(all[0].1.clone())
    }
}

/// How well a kind matches a search.
struct Score<'a> {
    /// How many of the search's words it has, apart from colours.
    words: usize,
    /// It has the colours too, and all the words.
    all: bool,
    worth: f32,
    /// Its colours that were asked for, or all of them.
    colours: Vec<&'a str>,
}

impl AssetKind {
    /// `None` if nothing but a colour matches.
    fn score(&self, query: &[String]) -> Option<Score<'_>> {
        let best = |words: &[String], q: &str| {
            let alike = words.iter().map(|w| alike(w, q));
            alike.fold(0.0, f32::max)
        };
        let mut out = Score {
            words: 0,
            all: true,
            worth: 0.0,
            colours: self.colours.keys().map(String::as_str).collect(),
        };
        for q in query {
            let (name, folder) = (best(&self.name, q), best(&self.folder_words, q));
            if name > 0.0 || folder > 0.0 {
                // In both is best: a rug among the rugs, not a rug beater.
                out.worth += 3.0 * name + if name > 0.0 { 0.5 * folder } else { folder };
                // Gold drapes are no answer to "gold goblet".
                out.words += usize::from(!COLOURS.contains(&&**q));
                continue;
            }
            let has = |c: &&str| c.split('-').any(|c| c == q);
            if out.colours.iter().any(has) {
                out.colours.retain(has);
                out.worth += 3.0;
            } else {
                out.all = false;
            }
        }
        if out.words == 0 {
            return None;
        }
        // Plainer names first: "bed" rather than "bed warmer".
        out.worth -= 0.2 * self.name.len() as f32;
        let has = |words: &[String], list: &[&str]| {
            let unasked = |w: &&String| !query.iter().any(|q| alike(w, q) > 0.0);
            let mut unasked = words.iter().filter(unasked);
            unasked.any(|w| list.contains(&&*singular(w)))
        };
        if has(&self.name, &WRECKED) || has(&self.folder_words, &WRECKED) {
            out.worth -= 3.0;
        }
        if has(&self.name, &PARTS) {
            out.worth -= 2.0;
        }
        if has(&self.folder_words, &LESSER) {
            out.worth -= 1.0;
        }
        Some(out)
    }
}

impl Results {
    /// What the model is told. `drawn` gives the size of assets' art, and
    /// `scale` is what they'd be placed at.
    pub fn describe(&self, drawn: impl Fn(&str) -> Option<Drawn>, scale: f32, cell: f32) -> String {
        if self.found.is_empty() {
            return "Nothing matches. Try other words, or fewer.\n".into();
        }
        let mut out = String::new();
        if self.partly {
            out.push_str("Nothing matches all of those words. The closest:\n");
        }
        for f in &self.found {
            let _ = write!(out, "{} {}", f.id, f.name);
            if let Some(d) = drawn(&f.example) {
                let size: Vec2 = d.size * scale / cell;
                let _ = write!(out, ", {:.1} x {:.1}", size.x, size.y);
            }
            // Their names sound like whole beds.
            if f.name.contains("bed") {
                if f.name.contains("headboard") {
                    out.push_str(" (only a headboard)");
                } else if f.name.contains("frame") {
                    out.push_str(" (bare slats without a mattress)");
                }
            }
            let place: Vec<&str> = f.folder.rsplit('/').take(2).collect();
            let place: Vec<&str> = place.into_iter().rev().collect();
            let _ = write!(out, " [{}]", place.join("/"));
            let colours = f.colours.iter().take(COLOURS_LISTED);
            let colours: Vec<String> = colours
                .map(|(c, n)| {
                    let c = if c.is_empty() { "plain" } else { c };
                    format!("{c} {n}")
                })
                .collect();
            let _ = write!(out, ": {}", colours.join(", "));
            let more = f.colours.len().saturating_sub(COLOURS_LISTED);
            if more > 0 {
                let _ = write!(out, " and {more} more colours");
            }
            if let Some(maker) = &f.maker {
                let maker = if maker.is_empty() {
                    "Dungeondraft"
                } else {
                    maker
                };
                let _ = write!(out, " ({maker}'s, drawn in another style)");
            }
            out.push('\n');
        }
        let more = self.matched - self.found.len();
        if more > 0 {
            let _ = writeln!(out, "{more} more kinds match; add words to narrow it down.");
        }
        out
    }
}

/// `colours` with the style's own first, in its order. Packs' art for
/// recolouring is left out if there's other.
fn in_style<'a>(mut colours: Vec<&'a str>, style: &Style) -> Vec<&'a str> {
    let finished = |c: &&str| !c.contains("colorable");
    if colours.iter().any(finished) {
        colours.retain(finished);
    }
    let first = |c: &&str| {
        let woods = &style.colours;
        let at = woods.iter().position(|s| c.split('-').any(|c| c == s));
        at.unwrap_or(woods.len())
    };
    colours.sort_by_key(first);
    colours
}

/// The pack a path is in, by its id.
fn pack_of(path: &str) -> Option<&str> {
    path.strip_prefix("res://packs/")?.split('/').next()
}

/// The words of a file's name that say what it is, and its colour.
fn name_and_colour(file: &str) -> (Vec<String>, String) {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let (mut name, mut colour) = (Vec::new(), Vec::new());
    let parts = stem.split(['_', ' ', '-']);
    for w in parts.filter(|w| !names::is_variant(w)).flat_map(words) {
        let colour_word = COLOURS.contains(&&*w);
        let to = if colour_word { &mut colour } else { &mut name };
        if !to.contains(&w) {
            to.push(w);
        }
    }
    if name.is_empty() {
        name = words(stem);
    }
    (name, colour.join("-"))
}

/// Lowercase words, "DesignC" and "Bed_07" being split up.
fn words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last = ' ';
    for c in s.chars() {
        let starts = !last.is_alphabetic() || last.is_lowercase() && c.is_uppercase();
        if c.is_alphabetic() {
            if starts {
                out.push(String::new());
            }
            if let Some(w) = out.last_mut() {
                w.extend(c.to_lowercase());
            }
        }
        last = c;
    }
    let mut seen = HashSet::new();
    out.retain(|w| w.len() > 1 && seen.insert(w.clone()));
    out
}

/// A word without its plural ending, near enough.
fn singular(w: &str) -> String {
    let cut = |end: &str, with: &str| w.strip_suffix(end).map(|w| format!("{w}{with}"));
    if w.len() < 4 || w.ends_with("ss") {
        return w.to_owned();
    }
    cut("ies", "y")
        .or_else(|| cut("shelves", "shelf"))
        .or_else(|| cut("ches", "ch"))
        .or_else(|| cut("shes", "sh"))
        .or_else(|| cut("xes", "x"))
        .or_else(|| cut("s", ""))
        .unwrap_or_else(|| w.to_owned())
}

/// How alike two words are: 1 if they're the same, or one's the plural.
fn alike(word: &str, query: &str) -> f32 {
    let (one, other) = (singular(word), singular(query));
    let same = |s: &&[&str]| s.contains(&&*one) && s.contains(&&*other);
    if one == other {
        1.0
    } else if SAME.iter().any(same) {
        0.9
    } else if query.len() >= 4 && word.starts_with(&other) {
        // "candle" for a candlestick.
        0.5
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> Assets {
        let files = [
            "Furniture/Bedding/Beds/Double_Beds/Double_Bed_Dark_A_2x2.webp",
            "Furniture/Bedding/Beds/Double_Beds/Double_Bed_Dark_B_2x2.webp",
            "Furniture/Bedding/Beds/Double_Beds/Double_Bed_Walnut_A1_2x2.webp",
            "Furniture/Bedding/Beds/Double_Beds/Double_Bed_Frame_Walnut_A_2x2.webp",
            "Furniture/Bedding/Pillows/Pillow_Red_A1_1x1.webp",
            "Furniture/Shelves/Bookshelves/Bookcase_Wood_Walnut_A_2x1.webp",
            "Lightsources/Candles/Candle_White_A1_1x1.webp",
            "Lightsources/Candles/Candlestick_Metal_Gold_A1_1x1.webp",
            "Rocks/Bedrock_A_2x2.webp",
            "Decor/Tools/Rug_Beater_Red_A_1x1.webp",
            "Decor/Rugs/Rug_Large_Red_A_4x3.webp",
            "Overlays_and_Effects/Bed_Shadow_A.webp",
            "Decor/Pot_A_1x1.webp",
            "Decor/Pot_B_1x1.webp",
        ];
        let paths: Vec<String> = files
            .iter()
            .map(|f| format!("res://packs/a/textures/objects/{f}"))
            .collect();
        let other = "res://packs/b/textures/objects/beds/bed_01.png";
        let paths = paths.iter().map(String::as_str).chain([other]);
        let packs = [("a", "Ann"), ("b", "Bob")];
        let packs = packs.map(|(id, maker)| (id.to_owned(), maker.to_owned()));
        Assets::from_paths(paths, packs.into_iter())
    }

    fn style(colours: &[&str]) -> Style {
        Style {
            colours: colours.iter().map(|&c| c.into()).collect(),
            maker: Some("Ann".into()),
        }
    }

    fn names(query: &str) -> Vec<String> {
        let found = assets().search(query, &style(&[])).found;
        found.into_iter().map(|f| f.name).collect()
    }

    #[test]
    fn searches_find_whole_things_first() {
        // Whole words: no bedrock. The folder counts, but less.
        assert_eq!(names("bed"), ["double bed", "bed", "double bed frame"]);
        assert_eq!(names("beds")[0], "double bed");
        assert_eq!(names("candle"), ["candle", "candlestick metal"]);
        assert_eq!(names("bookshelf"), ["bookcase wood"]);
        assert_eq!(names("carpet")[0], "rug large");
        assert_eq!(names("red rug")[0], "rug large");
        assert_eq!(names("the wooden bookcase with a"), ["bookcase wood"]);
        assert!(names("gold").is_empty(), "a colour says nothing alone");
        assert!(names("").is_empty());
    }

    #[test]
    fn a_search_narrows_colours_and_says_when_it_falls_short() {
        let a = assets();
        let r = a.search("walnut bed", &style(&[]));
        assert_eq!(r.found[0].colours, [("walnut".to_owned(), 1)]);
        assert!(!r.partly);
        let r = a.search("enormous bed", &style(&["walnut"]));
        assert!(r.partly);
        // The level's colour comes first.
        let colours: Vec<&str> = r.found[0].colours.iter().map(|(c, _)| &**c).collect();
        assert_eq!(colours, ["walnut", "dark"]);
        let text = r.describe(|_| Some(Drawn::whole(Vec2::splat(512.0))), 0.8, 256.0);
        assert!(
            text.contains("double bed, 1.6 x 1.6 [Beds/Double Beds]: walnut 1, dark 2"),
            "{text}"
        );
        assert!(text.contains("(Bob's, drawn in another style)"), "{text}");
        assert!(!text.contains("res://"));
    }

    #[test]
    fn ids_can_leave_the_rest_to_the_levels_style() {
        let a = assets();
        let bed = &a.search("double bed", &style(&[])).found[0].id;
        let ends = |id: &str, style: &Style| -> String {
            let path = a.resolve(id, style).unwrap();
            path.rsplit('/').next().unwrap().to_owned()
        };
        assert_eq!(ends(bed, &style(&[])), "Double_Bed_Dark_A_2x2.webp");
        assert_eq!(
            ends(bed, &style(&["walnut"])),
            "Double_Bed_Walnut_A1_2x2.webp"
        );
        assert_eq!(
            ends(&format!("{bed}/dark/2"), &style(&[])),
            "Double_Bed_Dark_B_2x2.webp"
        );
        let pot = &a.search("pot", &style(&[])).found[0].id;
        assert_eq!(ends(&format!("{pot}/2"), &style(&[])), "Pot_B_1x1.webp");
        // Every asset's full id leads back to it.
        for (id, path) in a
            .covered(bed, &style(&[]))
            .unwrap()
            .into_iter()
            .chain(a.covered(pot, &style(&[])).unwrap())
        {
            assert_eq!(&a.resolve(&id, &style(&[])).unwrap(), path);
        }
        for (id, why) in [
            ("0", "no asset"),
            ("999", "no asset"),
            ("shelf", "no asset"),
            (&*format!("{bed}/pink"), "only dark, walnut"),
            (&*format!("{bed}/dark/3"), "past the last, which is 2"),
        ] {
            let said = a.resolve(id, &style(&[])).unwrap_err();
            assert!(said.contains(why), "{said}");
        }
    }
}
