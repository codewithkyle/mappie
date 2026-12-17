//! The tools a model has, and what it's told about its job.

use serde_json::{Value, json};

use crate::provider::Tool;

const SYSTEM: &str = "\
You furnish rooms on battle maps for tabletop games, inside a map editor called Mappie. The map is seen from straight above, north up, and one cell is 5 feet.

Each request comes with a description of the one room you're working in. You say what goes in it and how things relate, and Mappie works out the exact positions, so never think in coordinates.

How to work:
1. Plan the room as a person would live or work in it. Think about what is against which wall, what people sit at, and where the light comes from.
2. Find assets with search_assets, all the searches you need in one call.
3. Look at the ones you're considering with see_assets, again in one call. Names mislead: a \"bed\" can be a bare mattress that needs a blanket and pillow, and a \"wardrobe\" can be just its door.
4. Place things with place, in a few large batches: big furniture first, then what goes on and around it.
5. Read the results. If something important didn't fit, try it elsewhere or something smaller. Let small extras go.
6. Finish with one or two short sentences to the user about what you made. No lists, ids or tool names. What the results say was placed is there and fits, so don't suggest checking it.

Taste:
- \"Furnish this room\" means the main furniture and a few small touches. Only make it crowded or messy if asked.
- Match the style on the level: its woods, and the maker of its assets.
- Broken, fallen or gory things only if asked.
- Leave people room to walk.
- Put light where a flame is: a candle, lantern, torch or fireplace gets its light too, as its picture alone doesn't glow. Don't add lights nothing explains.
- If a request leaves things open, choose something sensible and say what you chose. Don't ask.

What's marked as yours you can change freely. Everything else is the user's: change it only if they ask for that.";

const LOOK: &str = "\
3. Look at the ones you're considering with see_assets, again in one call. Names mislead: a \"bed\" can be a bare mattress that needs a blanket and pillow, and a \"wardrobe\" can be just its door.";
const GUESS: &str = "\
3. Choose by name, folder and size, as you can't see pictures here. Prefer plain names. Leave the variant out of an id, and Mappie picks it.";

/// What the model is told about its job.
pub fn system(sees: bool) -> String {
    match sees {
        true => SYSTEM.into(),
        false => SYSTEM.replace(LOOK, GUESS),
    }
}

/// The tools for a model, without the pictures unless it `sees` them.
pub fn tools(sees: bool) -> Vec<Tool> {
    let mut all = all();
    all.retain(|t| sees || t.name != "see_assets");
    all
}

fn all() -> Vec<Tool> {
    let reference = "a name you gave earlier, or \"#12\" from the room's description";
    let at = "A part of the floor, or which end of the wall or thing to go by: \"middle\", N, NE, E, SE, S, SW, W or NW";
    let relations = json!({
        "on": {"type": "string", "description": format!("Stand it on this: {reference}. A candle on a table, a table on a rug, a blanket on a bed")},
        "around": {"type": "string", "description": format!("Spread `count` of it around this, facing it: {reference}. Chairs around a table")},
        "beside": {"type": "string", "description": format!("Next to this, facing the same way: {reference}. A nightstand beside a bed")},
        "in_front_of": {"type": "string", "description": format!("Before this: {reference}. A chair at a desk, a chest at the foot of a bed. In front of chairs that are at a table means on the table at each seat, for plates and mugs")},
        "against": {"type": "string", "description": "With its back to this wall, by its name such as \"N\" or \"NE2\", or \"any\""},
        "corner": {"type": "string", "enum": ["NE", "SE", "SW", "NW"]},
        "at": {"type": "string", "description": at},
    });
    let with = |own: Value| {
        let mut all = own.as_object().cloned().unwrap_or_default();
        all.extend(relations.as_object().cloned().unwrap_or_default());
        Value::Object(all)
    };
    let light = json!({
        "type": "string",
        "enum": ["candle", "torch", "hearth"],
        "description": "Its glow, from small and dim to large and bright. With an asset it goes on that, so give a candle, lantern, torch or fireplace its light here. Without one it's only a glow, which goes `on` something",
    });
    vec![
        Tool {
            name: "search_assets",
            description: "Finds furniture and objects by what they are. Each result is one kind of thing: its id, name, size in cells, folder, and the colours it comes in with how many variants of each. Ids work everywhere an asset is asked for: \"812\" lets Mappie pick the colour that matches the level, \"812/walnut\" picks the colour, and \"812/walnut/2\" one variant. Use plain words, a colour or wood if it matters, and one kind of thing per query. Results also name the tags packs give that have the words, with how many kinds each has: a tag can gather a theme from all over a pack, so list one with `tags` to see more to choose from.",
            input: json!({
                "type": "object",
                "properties": {
                    "queries": {"type": "array", "items": {"type": "string"}, "description": "Such as [\"walnut bed\", \"nightstand\", \"red rug\"]"},
                    "tags": {"type": "array", "items": {"type": "string"}, "description": "Tags as results named them, to list what's in them. Such as [\"[FA] Nursery\"]"},
                },
            }),
        },
        Tool {
            name: "see_assets",
            description: "Shows a numbered sheet of pictures, up to 24, shared out between the ids given. Use it before placing anything whose name doesn't make plain what it looks like, and to choose between variants.",
            input: json!({
                "type": "object",
                "properties": {
                    "ids": {"type": "array", "items": {"type": "string"}, "description": "Such as [\"812/walnut\", \"90\"]"},
                },
                "required": ["ids"],
            }),
        },
        Tool {
            name: "place",
            description: "Adds things to the room, in order, so later ones can refer to earlier ones by name. Say where with one of on, around, beside, in_front_of, against or corner, or with only `at` for a part of the floor. Mappie turns things the right way, tucks chairs under tables, puts rugs beneath furniture and keeps doorways clear. What fits is kept, and for the rest it says why and what would work. Example: {\"things\": [{\"name\": \"table\", \"asset\": \"812/walnut\", \"at\": \"middle\"}, {\"name\": \"chairs\", \"asset\": \"90\", \"around\": \"table\", \"count\": 4}, {\"name\": \"candle\", \"asset\": \"31\", \"on\": \"table\", \"light\": \"candle\"}]}",
            input: json!({
                "type": "object",
                "properties": {
                    "things": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": with(json!({
                                "name": {"type": "string", "description": "What to call it later, unique in this room"},
                                "asset": {"type": "string", "description": "Its id from a search"},
                                "light": light,
                                "count": {"type": "integer", "description": "How many, 1 if left out"},
                            })),
                            "required": ["name"],
                        },
                    },
                },
                "required": ["things"],
            }),
        },
        Tool {
            name: "change",
            description: "Moves, swaps or removes things already in the room. Say where to move it in the same words as place. What's on a thing, the chairs at it and their lights go along when it moves. Removing it takes what's on it too. Example: {\"changes\": [{\"what\": \"table\", \"corner\": \"NE\"}, {\"what\": \"#14\", \"remove\": true}]}",
            input: json!({
                "type": "object",
                "properties": {
                    "changes": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": with(json!({
                                "what": {"type": "string", "description": reference},
                                "remove": {"type": "boolean"},
                                "asset": {"type": "string", "description": "Swap it for this asset"},
                                "light": light,
                                "users": {"type": "boolean", "description": "True only if this is the user's own thing and they asked for it to be changed"},
                            })),
                            "required": ["what"],
                        },
                    },
                },
                "required": ["changes"],
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_that_cant_see_arent_told_to_look() {
        assert!(system(true).contains("see_assets"));
        assert!(!system(false).contains("see_assets"));
        assert!(system(false).contains("3. Choose by name"));
        assert_eq!((tools(true).len(), tools(false).len()), (4, 3));
    }
}
