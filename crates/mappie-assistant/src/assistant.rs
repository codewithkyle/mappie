//! The assistant itself: takes a request for a room, and lets the model work
//! on it with its tools until it's done.

use std::collections::HashSet;
use std::fmt::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::Edit;
use mappie_doc::spaces::Spaces;
use mappie_doc::{Document, ElementId};
use serde::Deserialize;
use serde_json::Value;

use crate::drawn::DrawnSizes;
use crate::place::{Change, Names, Placement, Report, change, place};
use crate::provider::{Answer, Call, Next, Provider, STOPPED, Stop, Usage};
use crate::room::{Room, usual_scale};
use crate::search::{Assets, Style};
use crate::sheet;
use crate::tools::{system, tools};

/// A request is stopped after this many replies, in case it goes in circles.
const MOST_STEPS: usize = 25;

/// A conversation about one room.
pub struct Assistant<'a> {
    lib: &'a AssetLibrary,
    assets: &'a Assets,
    sizes: &'a DrawnSizes<'a>,
    /// Where the room's level is in the map, which can change as levels
    /// come and go.
    pub level: usize,
    /// Points in the spaces that make up the room.
    pub picked: Vec<Vec2>,
    /// What it has put on the map.
    pub added: HashSet<ElementId>,
    names: Names,
}

/// What came of a request.
#[derive(Default)]
pub struct Outcome {
    /// What the model says it did.
    pub said: String,
    /// All it changed on the map, to undo as one step.
    pub edit: Option<Edit>,
    pub usage: Usage,
    pub steps: usize,
    /// Why it stopped early. What it did until then is in `edit`.
    pub problem: Option<String>,
}

/// Something that happened while it works, to show.
pub enum Event<'e> {
    Said(&'e str),
    Calling(&'e Call),
    Called {
        call: &'e Call,
        answer: &'e str,
        /// What it changed on the map, if anything.
        edit: Option<&'e Edit>,
    },
}

/// What a request works on.
struct Work<'w> {
    doc: &'w mut Document,
    room: Room,
    style: Style,
    edit: Option<Edit>,
    /// Orders search results that are as good as each other, differently
    /// from one request to the next.
    seed: u64,
}

impl<'a> Assistant<'a> {
    pub fn new(
        lib: &'a AssetLibrary,
        assets: &'a Assets,
        sizes: &'a DrawnSizes<'a>,
        level: usize,
        picked: Vec<Vec2>,
    ) -> Self {
        Self {
            lib,
            assets,
            sizes,
            level,
            picked,
            added: HashSet::new(),
            names: Names::new(),
        }
    }

    /// The room as `doc` has it now.
    pub fn room(&self, doc: &Document) -> Result<Room, String> {
        let level = doc.levels.get(self.level).ok_or("that level is gone")?;
        let spaces = Spaces::find(level, &doc.grid);
        let mut picked: Vec<usize> = Vec::new();
        for &p in &self.picked {
            let s = spaces.at(p).ok_or("the room is gone; pick it again")?;
            if !picked.contains(&s) {
                picked.push(s);
            }
        }
        let drawn = |p: &str| self.sizes.get(p);
        Room::new(doc, self.level, &spaces, &picked, &self.added, drawn)
            .ok_or_else(|| "the room is empty; pick it again".into())
    }

    /// Does what `prompt` asks, changing `doc` as it goes, until it's done
    /// or told to stop.
    pub fn run(
        &mut self,
        doc: &mut Document,
        provider: &mut dyn Provider,
        prompt: &str,
        stop: &Stop,
        mut on_event: impl FnMut(Event),
    ) -> Outcome {
        let mut out = Outcome::default();
        let room = match self.room(doc) {
            Ok(room) => room,
            Err(problem) => {
                out.problem = Some(problem);
                return out;
            }
        };
        let told = room.describe(&doc.levels[self.level]);
        let mut next = Next::Prompt(format!("<room>\n{told}</room>\n\n{prompt}"));
        let mut work = Work {
            style: self.assets.style(doc, self.level),
            doc,
            room,
            edit: None,
            seed: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |t| t.as_nanos() as u64),
        };
        let (system, tools) = (system(provider.sees()), tools(provider.sees()));
        loop {
            if out.steps == MOST_STEPS {
                out.problem = Some("it took too many steps, so it was stopped".into());
                break;
            }
            let reply = match provider.send(&system, &tools, next, stop) {
                Ok(reply) => reply,
                Err(problem) => {
                    out.problem = Some(problem);
                    break;
                }
            };
            out.steps += 1;
            out.usage += reply.usage;
            if !reply.text.is_empty() {
                on_event(Event::Said(&reply.text));
            }
            if reply.calls.is_empty() {
                out.said = reply.text;
                break;
            }
            let mut answers = Vec::new();
            for call in &reply.calls {
                if stop.is_stopped() {
                    break;
                }
                on_event(Event::Calling(call));
                let (answer, edit) = self.answer(&mut work, call);
                on_event(Event::Called {
                    call,
                    answer: &answer.text,
                    edit: edit.as_ref(),
                });
                match (&mut work.edit, edit) {
                    (Some(all), Some(edit)) => all.extend(edit),
                    (all @ None, edit) => *all = edit,
                    (_, None) => {}
                }
                answers.push(answer);
            }
            if stop.is_stopped() {
                out.problem = Some(STOPPED.into());
                break;
            }
            next = Next::Answers(answers);
        }
        if out.problem.is_some() {
            // It's been left waiting for answers, so it can't go on from
            // there. The next request tells it how the room is anyway.
            provider.clear();
        }
        out.edit = work.edit;
        out
    }

    /// Does what `call` asks. Also returns what that changed on the map.
    fn answer(&mut self, work: &mut Work, call: &Call) -> (Answer, Option<Edit>) {
        let mut edit = None;
        let mut keep = |(told, made): (String, Edit)| {
            edit = (!made.is_empty()).then_some(made);
            told
        };
        let (result, picture) = match call.name.as_str() {
            "search_assets" => (self.search(work, &call.input), None),
            "see_assets" => match self.see(work, &call.input) {
                Ok((text, picture)) => (Ok(text), Some(picture)),
                Err(e) => (Err(e), None),
            },
            "place" => (self.place(work, &call.input).map(&mut keep), None),
            "change" => (self.change(work, &call.input).map(&mut keep), None),
            other => (Err(format!("there's no tool called {other}")), None),
        };
        let answer = Answer {
            id: call.id.clone(),
            name: call.name.clone(),
            failed: result.is_err(),
            text: result.unwrap_or_else(|e| e),
            picture,
        };
        (answer, edit)
    }

    fn search(&self, work: &Work, input: &Value) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Input {
            #[serde(default)]
            queries: Vec<String>,
            #[serde(default)]
            tags: Vec<String>,
        }
        let Input { queries, tags } = read(input)?;
        let scale = usual_scale(&work.doc.levels[self.level]).unwrap_or(0.8);
        let describe = |found: crate::search::Results| {
            found.describe(|p| self.sizes.get(p), scale, work.doc.grid.cell_size)
        };
        let mut out = String::new();
        for q in &queries {
            let found = self.assets.search(q, &work.style, work.seed);
            let _ = writeln!(out, "\"{q}\":\n{}", describe(found));
        }
        for t in &tags {
            let told = match self.assets.in_tag(t, &work.style, work.seed) {
                Ok(found) => describe(found),
                Err(why) => format!("{why}\n"),
            };
            let _ = writeln!(out, "In tag \"{t}\":\n{told}");
        }
        if out.is_empty() {
            return Err("give queries or tags".into());
        }
        Ok(out)
    }

    fn see(&self, work: &Work, input: &Value) -> Result<(String, image::RgbaImage), String> {
        #[derive(Deserialize)]
        struct Input {
            ids: Vec<String>,
        }
        let Input { ids } = read(input)?;
        let (mut told, mut pictures) = (String::new(), Vec::new());
        let each = (sheet::MOST / ids.len().max(1)).max(1);
        for id in &ids {
            let covered = match self.assets.covered(id, &work.style) {
                Ok(covered) => covered,
                Err(why) => {
                    let _ = writeln!(told, "{why}");
                    continue;
                }
            };
            let of = covered.len();
            for (full, path) in covered.into_iter().take(each) {
                if pictures.len() == sheet::MOST {
                    break;
                }
                if let Ok(picture) = self.lib.load_image(path) {
                    pictures.push(picture);
                    let _ = writeln!(told, "{} = {full}", pictures.len());
                }
            }
            if of > each {
                let _ = writeln!(told, "({id} has {of}, of which {each} are shown)");
            }
        }
        if pictures.is_empty() {
            return Err(format!("{told}There's nothing to show."));
        }
        Ok((told, sheet::sheet(&pictures)))
    }

    fn place(&mut self, work: &mut Work, input: &Value) -> Result<(String, Edit), String> {
        #[derive(Deserialize)]
        struct Input {
            things: Vec<Placement>,
        }
        let Input { things } = read(input)?;
        let (style, assets) = (&work.style, self.assets);
        let asset = |id: &str| assets.resolve(id, style);
        let drawn = |p: &str| self.sizes.get(p);
        let (edit, reports) = place(
            work.doc,
            self.level,
            &mut work.room,
            &mut self.names,
            &things,
            &asset,
            &drawn,
        );
        for r in &reports {
            self.added.extend(r.placed.iter().chain(&r.lit));
        }
        Ok((told(&reports), edit))
    }

    fn change(&mut self, work: &mut Work, input: &Value) -> Result<(String, Edit), String> {
        #[derive(Deserialize)]
        struct Input {
            changes: Vec<Change>,
        }
        let Input { changes } = read(input)?;
        let (style, assets) = (&work.style, self.assets);
        let asset = |id: &str| assets.resolve(id, style);
        let drawn = |p: &str| self.sizes.get(p);
        let (edit, reports) = change(
            work.doc,
            self.level,
            &mut work.room,
            &mut self.names,
            &changes,
            &asset,
            &drawn,
        );
        self.added.extend(reports.iter().flat_map(|r| &r.lit));
        Ok((told(&reports), edit))
    }
}

/// Tells how it went.
fn told(reports: &[Report]) -> String {
    reports.iter().map(|r| format!("{r}\n")).collect()
}

fn read<T: for<'d> Deserialize<'d>>(input: &Value) -> Result<T, String> {
    T::deserialize(input).map_err(|e| format!("that call doesn't make sense: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Reply, Tool};
    use crate::room::tests::{CELL, house};
    use serde_json::json;

    /// A model that says what it was going to, and keeps what it was sent.
    struct Script {
        replies: Vec<Reply>,
        sent: Vec<String>,
    }

    impl Provider for Script {
        fn send(&mut self, _: &str, _: &[Tool], next: Next, _: &Stop) -> Result<Reply, String> {
            self.sent.push(match next {
                Next::Prompt(p) => p,
                Next::Answers(a) => a
                    .iter()
                    .map(|a| format!("{}{}", a.failed, a.text))
                    .collect(),
            });
            match self.replies.is_empty() {
                true => Err("the line went dead".into()),
                false => Ok(self.replies.remove(0)),
            }
        }

        fn clear(&mut self) {
            self.sent.clear();
        }
    }

    fn calls(calls: &[(&str, Value)]) -> Reply {
        Reply {
            calls: calls
                .iter()
                .map(|(name, input)| Call {
                    id: "c".into(),
                    name: (*name).into(),
                    input: input.clone(),
                })
                .collect(),
            usage: Usage {
                output: 10,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn it_works_until_the_model_is_done_and_its_one_step_to_undo() {
        let lib = AssetLibrary::new();
        let (assets, sizes) = (Assets::new(&lib), DrawnSizes::new(&lib));
        let mut doc = house(Vec::new());
        let room = vec![Vec2::new(6.0, 6.0) * CELL];
        let mut a = Assistant::new(&lib, &assets, &sizes, 0, room);
        let glow = |at: &str| json!({"things": [{"name": at, "light": "torch", "at": at}]});
        let mut model = Script {
            replies: vec![
                calls(&[("place", glow("N")), ("place", glow("S"))]),
                calls(&[
                    ("place", json!({"things": "a bed"})),
                    ("search_assets", json!({"queries": ["bed"]})),
                    ("dance", json!({})),
                ]),
                calls(&[(
                    "change",
                    json!({"changes": [{"what": "N", "remove": true}]}),
                )]),
                Reply {
                    text: "Lit the room.".into(),
                    ..Default::default()
                },
            ],
            sent: Vec::new(),
        };
        // What it tells of as it goes does the same to a copy.
        let (stop, mut copy) = (Stop::default(), doc.clone());
        let out = a.run(&mut doc, &mut model, "Light it up", &stop, |e| {
            if let Event::Called { edit: Some(e), .. } = e {
                e.clone().redo(&mut copy);
            }
        });
        assert_eq!(copy.levels[0].lights, doc.levels[0].lights);
        assert_eq!(out.said, "Lit the room.");
        assert_eq!((out.steps, out.usage.output), (4, 30));
        assert!(out.problem.is_none());
        assert!(model.sent[0].contains("Room: 8 x 8 cells"));
        assert!(model.sent[0].ends_with("Light it up"));
        assert_eq!(model.sent[1], "falseN: placed (#1)\nfalseS: placed (#2)\n");
        assert!(model.sent[2].contains("truethat call doesn't make sense"));
        assert!(model.sent[2].contains("Nothing matches"));
        assert!(model.sent[2].contains("no tool called dance"));
        assert_eq!(doc.levels[0].lights.len(), 1);

        // A follow-up knows the light is its own, and what's done is kept
        // when the provider fails.
        let again = calls(&[("place", glow("E"))]);
        let reply = calls(&[(
            "change",
            json!({"changes": [{"what": "S", "remove": true}]}),
        )]);
        model.replies = vec![reply, again];
        let second = a.run(&mut doc, &mut model, "Other side", &stop, |_| {});
        assert_eq!(second.problem.as_deref(), Some("the line went dead"));
        assert!(model.sent.is_empty());
        assert_eq!(doc.levels[0].lights.len(), 1);
        second.edit.unwrap().undo(&mut doc);

        // Told to stop, it does no more.
        model.replies = vec![calls(&[("place", glow("E")), ("place", glow("W"))])];
        let third = a.run(&mut doc, &mut model, "More", &stop, |e| {
            if let Event::Called { .. } = e {
                stop.stop();
            }
        });
        assert_eq!(third.problem.as_deref(), Some(STOPPED));
        assert_eq!(doc.levels[0].lights.len(), 2);
        third.edit.unwrap().undo(&mut doc);
        out.edit.unwrap().undo(&mut doc);
        assert!(doc.levels[0].lights.is_empty());
    }
}
