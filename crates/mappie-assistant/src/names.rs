//! What assets are, from their paths.

use glam::Vec2;

/// What a model can call an asset: its file's name without the size and the
/// letters and numbers telling variants apart, e.g. "table rectangle wood
/// walnut" for `Table_Rectangle_Wood_Walnut_C_3x2.webp`.
pub fn plain(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut words: Vec<&str> = stem.split(['_', ' ']).filter(|w| !w.is_empty()).collect();
    while words.len() > 1 && words.last().is_some_and(|w| is_variant(w)) {
        words.pop();
    }
    words.join(" ").to_lowercase()
}

/// Whether a word of a file's name is a size ("3x2") or tells variants
/// apart ("C", "A12", "07", "40%").
pub(crate) fn is_variant(word: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let letters = word.bytes().take_while(u8::is_ascii_uppercase).count();
    let rest = &word[letters..];
    word.split_once('x')
        .is_some_and(|(w, h)| digits(w) && digits(h))
        || digits(word.trim_end_matches('%'))
        || (1..=2).contains(&letters) && (rest.is_empty() || digits(rest))
}

/// The words of the folders an asset is in, in lowercase.
fn folders(path: &str) -> impl Iterator<Item = String> + '_ {
    let path = path.split_once("/textures/").map_or(path, |(_, p)| p);
    let folders = path.rsplit_once('/').map_or("", |(f, _)| f);
    folders
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

fn in_folder(path: &str, named: &[&str]) -> bool {
    folders(path).any(|w| named.contains(&w.as_str()))
}

/// Shading and the like, which isn't a thing in the room.
pub fn is_effect(path: &str) -> bool {
    in_folder(path, &["overlays", "shadow", "shadows"])
}

/// Dirt, rubble and such, strewn over the floor rather than placed. It's
/// no obstacle.
pub fn is_strewn(path: &str) -> bool {
    in_folder(
        path,
        &["rubble", "sand", "pebbles", "blood", "leaves", "dust"],
    )
}

pub fn is_seat(path: &str) -> bool {
    in_folder(path, &["seating"])
}

pub fn is_table(path: &str) -> bool {
    in_folder(path, &["tables"])
}

/// Rugs and the like, which things stand on and which are no obstacle.
pub fn is_flat(path: &str) -> bool {
    in_folder(path, &["rugs", "carpets"])
}

/// Whether it's round seen from above, going by its name.
pub fn is_round(path: &str) -> bool {
    let round = ["round", "circle", "circular", "circles"];
    plain(path).split(' ').any(|w| round.contains(&w)) || in_folder(path, &round)
}

/// Which way an asset faces in its image, given the size of its art. In
/// these packs that's down, with its back at the top. Fireplaces and weapon
/// racks, though, are drawn taller than wide with their backs to the left.
/// Beds and toilets are just as tall, but do have theirs at the top.
pub fn front(path: &str, size: Vec2) -> Vec2 {
    let long = [
        "bathroom",
        "bathtubs",
        "bed",
        "bedding",
        "bedrolls",
        "beds",
        "coffins",
        "sarcophagi",
        "seating",
        "toilets",
    ];
    if size.y > size.x * 1.2 && !in_folder(path, &long) {
        Vec2::X
    } else {
        Vec2::Y
    }
}

/// The wood something's made of, when its name says.
pub fn wood(path: &str) -> Option<String> {
    let name = plain(path);
    let mut words = name.split(' ').skip_while(|w| *w != "wood");
    words.nth(1).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2Swizzles;

    #[test]
    fn names_lose_their_sizes_and_variants() {
        for (path, name) in [
            (
                "res://packs/a/textures/objects/Table_Rectangle_Wood_Walnut_C_3x2.webp",
                "table rectangle wood walnut",
            ),
            ("Chair_Wood_Walnut_A12_1x1.webp", "chair wood walnut"),
            ("Shadow_B_40%_Circle_Full.webp", "shadow b 40% circle full"),
            ("res://textures/objects/bed_07.png", "bed"),
            (
                "Treasure_Chest_Wood_Dark_A1_Coins.webp",
                "treasure chest wood dark a1 coins",
            ),
            // All there is to go by.
            ("A1.png", "a1"),
        ] {
            assert_eq!(plain(path), name);
        }
    }

    #[test]
    fn tall_art_has_its_back_to_the_left_unless_its_for_lying_on() {
        let o = "res://packs/a/textures/objects/";
        let tall = Vec2::new(1.0, 2.0);
        assert_eq!(front(&format!("{o}Fireplaces/A.webp"), tall), Vec2::X);
        assert_eq!(
            front(&format!("{o}Furniture/Bedding/A.webp"), tall),
            Vec2::Y
        );
        assert_eq!(front(&format!("{o}Fireplaces/A.webp"), tall.yx()), Vec2::Y);
    }

    #[test]
    fn folders_say_what_things_are() {
        let o = "res://packs/a/textures/objects/";
        assert!(is_seat(&format!("{o}Furniture/Seating/Chairs/A.webp")));
        assert!(is_table(&format!(
            "{o}Furniture/Tables/Round_Tables/A.webp"
        )));
        assert!(is_strewn(&format!("{o}Rubble/Rubble_Pieces/A.webp")));
        assert!(is_effect(&format!("{o}Overlays_and_Effects/Magic/A.webp")));
        assert!(!is_strewn(&format!("{o}Furniture/Tables/Sand.webp")));
        assert_eq!(
            wood("Chair_Wood_Walnut_A_1x1.webp").as_deref(),
            Some("walnut")
        );
        assert_eq!(wood("Chair_Stone_A_1x1.webp"), None);
    }
}
