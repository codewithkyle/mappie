//! Which AI the assistant uses, and the window where that's set up.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::{self, RichText};
use mappie_assistant::ollama::{self, Model};
use mappie_assistant::provider::Next;
use mappie_assistant::{Anthropic, Ollama, OpenAi, Provider, Stop};
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::keys::{Keys, Maker, Place};
use crate::theme::{self, icon};

/// How hard Claude and GPT think: what they've been tried out with.
const EFFORT: &str = "medium";

/// A model that can be chosen, what it's called, and what it's like.
type Offer = (&'static str, &'static str, &'static str);

/// The first is the one to begin with.
const CLAUDE: [Offer; 2] = [
    (
        "claude-haiku-5-5",
        "Claude Haiku 5.5",
        "Quick, and well under a cent for most requests.",
    ),
    (
        "claude-opus-5-5",
        "Claude Opus 5.5",
        "Better with long or fussy requests. Around 6 cents each.",
    ),
];
const GPT: [Offer; 3] = [
    (
        "gpt-6-luna",
        "GPT-6 Luna",
        "Well under a cent for most requests.",
    ),
    (
        "gpt-6.2-sol",
        "GPT-6.2 Sol",
        "Better with long or fussy requests. Around 3 cents each.",
    ),
    (
        "gpt-6.3-astra",
        "GPT-6.3 Astra",
        "OpenAI's largest. Around 11 cents a request.",
    ),
];

/// What's been chosen, kept in the settings. Keys never are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub maker: Option<Maker>,
    /// The models by their makers' names for them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub claude: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub gpt: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ollama: String,
    /// Where Ollama is, if not on this computer.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub address: String,
}

/// The one of `offers` that's chosen: the first, unless it's another.
fn offered(offers: &[Offer], chosen: &str) -> Offer {
    let found = offers.iter().find(|o| o.0 == chosen);
    *found.unwrap_or(&offers[0])
}

impl Choice {
    /// What the chosen model is called.
    pub fn model_name(&self) -> Option<&str> {
        match self.maker? {
            Maker::Anthropic => Some(offered(&CLAUDE, &self.claude).1),
            Maker::OpenAi => Some(offered(&GPT, &self.gpt).1),
            Maker::Ollama => Some(self.ollama.as_str()).filter(|m| !m.is_empty()),
        }
    }

    fn address(&self) -> &str {
        match self.address.trim() {
            "" => ollama::ADDRESS,
            address => address,
        }
    }

    /// Gets the model ready to talk to. Looks up its key, so it can be slow.
    pub fn provider(&self, keys: &Keys) -> Result<Box<dyn Provider>, String> {
        let maker = self.maker.ok_or("no AI has been chosen yet")?;
        if maker == Maker::Ollama {
            let address = self.address();
            let found = ollama::models(address)?
                .into_iter()
                .find(|m| m.name == self.ollama)
                .ok_or_else(|| format!("Ollama doesn't have {} any more", self.ollama))?;
            return Ok(Box::new(Ollama::new(address, found)));
        }
        let key = keys.find(maker).0.ok_or("there's no API key for it")?;
        Ok(match maker {
            Maker::Anthropic => Box::new(Anthropic::new(
                key,
                offered(&CLAUDE, &self.claude).0,
                EFFORT,
            )),
            _ => Box::new(OpenAi::new(&key, offered(&GPT, &self.gpt).0, EFFORT)),
        })
    }
}

/// Something worked out on another thread.
pub struct Task<T>(Receiver<T>);

impl<T: Send + 'static> Task<T> {
    pub fn start(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Self {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let sent = send.send(f());
            drop(send);
            if sent.is_ok() {
                ctx.request_repaint();
            }
        });
        Self(receive)
    }

    /// Takes what `task` came to, if it's done. A task that crashed is only
    /// cleared away.
    fn take(task: &mut Option<Self>) -> Option<T> {
        let got = task.as_ref()?.0.try_recv();
        if !matches!(got, Err(TryRecvError::Empty)) {
            *task = None;
        }
        got.ok()
    }
}

/// The window's state, and what's known of the makers.
#[derive(Default)]
pub struct Setup {
    pub open: bool,
    /// The choice when the window opened.
    before: Choice,
    pub keys: Keys,
    /// Where each maker's key was found.
    places: BTreeMap<Maker, Place>,
    key_job: Option<Task<(Maker, Result<Place, String>)>>,
    /// Looking for a key failed to finish, so it isn't tried forever.
    key_problem: Option<String>,
    /// A key being typed in.
    typed: String,
    models: Option<Result<Vec<Model>, String>>,
    models_job: Option<Task<Result<Vec<Model>, String>>>,
    /// Where `models` are.
    models_at: String,
    test_job: Option<(Task<Result<(), String>>, Stop)>,
    tested: Option<Result<(), String>>,
}

impl Setup {
    /// Takes in what's been worked out in the background.
    pub fn collect(&mut self) {
        if self.key_job.is_some() {
            if let Some((maker, result)) = Task::take(&mut self.key_job) {
                match result {
                    Ok(place) => {
                        self.places.insert(maker, place);
                        self.key_problem = None;
                    }
                    Err(problem) => self.key_problem = Some(problem),
                }
            } else if self.key_job.is_none() {
                self.key_problem = Some("The system's key store stopped answering.".into());
            }
        }
        if let Some(models) = Task::take(&mut self.models_job) {
            self.models = Some(models);
        }
        if let Some((job, stop)) = self.test_job.take() {
            let mut job = Some(job);
            self.tested = Task::take(&mut job).or(self.tested.take());
            self.test_job = job.map(|j| (j, stop));
        }
    }

    /// Where `maker`'s key is. `None` while that's being looked up.
    pub fn place(&mut self, ctx: &egui::Context, maker: Maker) -> Option<&Place> {
        if !self.places.contains_key(&maker) && self.key_job.is_none() && self.key_problem.is_none()
        {
            self.on_key(ctx, maker, |_| Ok(()));
        }
        self.places.get(&maker)
    }

    /// Does something with `maker`'s key, then sees where it is.
    fn on_key(
        &mut self,
        ctx: &egui::Context,
        maker: Maker,
        f: impl FnOnce(&Keys) -> Result<(), String> + Send + 'static,
    ) {
        let keys = self.keys.clone();
        self.key_job = Some(Task::start(ctx, move || {
            let done = f(&keys).map(|()| keys.find(maker).1);
            (maker, done)
        }));
    }

    /// Whether `choice` has all it needs. Assumed so until it's known.
    pub fn is_ready(&mut self, ctx: &egui::Context, choice: &Choice) -> bool {
        match choice.maker {
            None => false,
            Some(Maker::Ollama) => !choice.ollama.is_empty(),
            Some(maker) => self.place(ctx, maker).is_none_or(Place::has_key),
        }
    }

    fn list_models(&mut self, ctx: &egui::Context, choice: &Choice) {
        let address = choice.address().to_owned();
        self.models_at.clone_from(&address);
        self.models = None;
        self.models_job = Some(Task::start(ctx, move || ollama::models(&address)));
    }

    /// Sends the model a word, which shows that it's there, that the key
    /// works and that the account has credits.
    fn test(&mut self, ctx: &egui::Context, choice: &Choice) {
        let (choice, keys, stop) = (choice.clone(), self.keys.clone(), Stop::default());
        self.tested = None;
        let told = stop.clone();
        let job = Task::start(ctx, move || {
            let mut provider = choice.provider(&keys)?;
            let hello = Next::Prompt("Are you there?".into());
            provider.send("Answer with one word.", &[], hello, &told)?;
            Ok(())
        });
        self.test_job = Some((job, stop));
    }

    fn forget_test(&mut self) {
        self.tested = None;
        if let Some((_, stop)) = self.test_job.take() {
            stop.stop();
        }
    }

    /// The window's contents. Returns whether it's to close.
    fn ui(&mut self, ui: &mut egui::Ui, choice: &mut Choice) -> bool {
        ui.label(
            "Furnishes a room from your description. Choose whose AI does it. You can change \
             this at any time.",
        );
        ui.add_space(6.0);
        let was = choice.clone();
        for maker in Maker::ALL {
            let (name, about) = match maker {
                Maker::Anthropic => ("Claude", "by Anthropic. Needs an API key."),
                Maker::OpenAi => ("GPT", "by OpenAI. Needs an API key."),
                Maker::Ollama => ("Ollama", "on your own computer. Free, but slower."),
            };
            ui.horizontal(|ui| {
                ui.radio_value(&mut choice.maker, Some(maker), name);
                ui.weak(about);
            });
        }
        if choice.maker != was.maker {
            self.typed.clear();
            self.key_problem = None;
        }
        match choice.maker {
            None => {}
            Some(Maker::Ollama) => {
                theme::section(ui, "Ollama");
                self.ollama_ui(ui, choice);
            }
            Some(maker) => {
                theme::section(
                    ui,
                    if maker == Maker::OpenAi {
                        "GPT"
                    } else {
                        "Claude"
                    },
                );
                let (offers, chosen): (&[Offer], _) = match maker {
                    Maker::OpenAi => (&GPT, &mut choice.gpt),
                    _ => (&CLAUDE, &mut choice.claude),
                };
                model_ui(ui, offers, chosen);
                self.key_ui(ui, maker);
            }
        }
        if *choice != was {
            self.forget_test();
        }
        ui.add_space(10.0);
        if let Some(to) = match choice.maker {
            None => None,
            Some(Maker::Anthropic) => Some("Anthropic"),
            Some(Maker::OpenAi) => Some("OpenAI"),
            Some(Maker::Ollama) => Some("Ollama"),
        } {
            ui.weak(format!(
                "{to} is sent what you write, what's in the room you pick, and pictures of \
                 some assets. Nothing is sent until you ask for something."
            ));
            ui.add_space(6.0);
        }
        let mut close = false;
        ui.horizontal(|ui| {
            let testing = self.test_job.is_some();
            let ready = self.is_ready(ui.ctx(), choice) && self.key_job.is_none();
            if ui
                .add_enabled(ready && !testing, egui::Button::new("Test"))
                .on_hover_text("Sends it a word, to see that it answers")
                .on_disabled_hover_text(match testing {
                    true => "Waiting for an answer",
                    false => "Finish the settings above first",
                })
                .clicked()
            {
                self.test(ui.ctx(), choice);
            }
            close = ui.button("Close").clicked();
            if testing {
                ui.spinner();
                ui.weak(match choice.maker {
                    Some(Maker::Ollama) => "Waiting for an answer. Loading the model can be slow.",
                    _ => "Waiting for an answer…",
                });
            }
        });
        match &self.tested {
            Some(Ok(())) => {
                ui.label(format!("{} It works.", icon::CHECK));
            }
            Some(Err(problem)) => problem_label(ui, &sentence(problem)),
            None => {}
        }
        close || ui.input(|i| i.key_pressed(egui::Key::Escape))
    }

    fn key_ui(&mut self, ui: &mut egui::Ui, maker: Maker) {
        let place = self.place(ui.ctx(), maker).cloned();
        let free = self.key_job.is_none();
        ui.horizontal(|ui| {
            ui.label("API key");
            match &place {
                None if free => {}
                None => {
                    ui.spinner();
                }
                Some(Place::Stored) => {
                    ui.label(format!("{} Saved on this computer", icon::CHECK));
                    if ui
                        .add_enabled(free, egui::Button::new("Remove"))
                        .on_hover_text("Forget the key")
                        .clicked()
                    {
                        self.forget_test();
                        self.on_key(ui.ctx(), maker, move |keys| keys.forget(maker));
                    }
                }
                Some(Place::Variable) => {
                    ui.label(format!("{} From {}", icon::CHECK, maker.variable()))
                        .on_hover_text(
                            "That environment variable has a key. Save one here to use it instead.",
                        );
                }
                Some(Place::Nowhere) => {
                    ui.weak("None yet");
                }
                Some(Place::NoStore(_)) => {
                    ui.weak("Can't be saved here");
                }
            }
        });
        if let Some(Place::NoStore(why)) = &place {
            problem_label(
                ui,
                &format!(
                    "This system's secure key store can't be used ({why}). Put the key in the \
                     {} environment variable and start Mappie again.",
                    maker.variable()
                ),
            );
            return;
        }
        ui.horizontal(|ui| {
            let hint = match &place {
                Some(p) if p.has_key() => "Paste another to replace it",
                _ => "Paste your key here",
            };
            let typed = ui.add(
                egui::TextEdit::singleline(&mut self.typed)
                    .password(true)
                    .hint_text(hint)
                    .desired_width(260.0),
            );
            let entered = typed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let can = free && !self.typed.trim().is_empty();
            let save = ui.add_enabled(can, egui::Button::new("Save Key")).clicked();
            if can && (save || entered) {
                self.forget_test();
                let key = std::mem::take(&mut self.typed);
                self.on_key(ui.ctx(), maker, move |keys| keys.store(maker, &key));
            }
        });
        if let Some(problem) = &self.key_problem {
            problem_label(ui, problem);
        }
        ui.weak(match maker {
            Maker::OpenAi => {
                "Make one at platform.openai.com, under API keys. Requests are charged to that \
                 account, apart from any ChatGPT subscription. The key is kept in this system's \
                 secure store."
            }
            _ => {
                "Make one at platform.claude.com, under API keys. Requests are charged to that \
                 account. The key is kept in this system's secure store."
            }
        });
    }

    fn ollama_ui(&mut self, ui: &mut egui::Ui, choice: &mut Choice) {
        let mut look = self.models.is_none() && self.models_job.is_none();
        ui.horizontal(|ui| {
            ui.label("Address");
            let address = ui.add(
                egui::TextEdit::singleline(&mut choice.address)
                    .hint_text(ollama::ADDRESS)
                    .desired_width(220.0),
            );
            look |= address.lost_focus() && choice.address() != self.models_at;
            look |= ui
                .button("Find Models")
                .on_hover_text("Ask Ollama again which models it has")
                .clicked();
        });
        if look {
            self.list_models(ui.ctx(), choice);
        }
        match &self.models {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Asking Ollama which models it has…");
                });
            }
            Some(Err(problem)) => {
                problem_label(ui, &sentence(problem));
                ui.weak(
                    "Is Ollama running there? On another computer, it also has to be set to \
                     accept connections from the network.",
                );
            }
            Some(Ok(models)) if models.is_empty() => {
                ui.weak(
                    "It has no models yet. Download one in Ollama first, such as gemma4:26b for a \
                     graphics card with 16 GB.",
                );
            }
            Some(Ok(models)) => {
                egui::ScrollArea::vertical()
                    .max_height(190.0)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        for m in models {
                            ollama_row(ui, m, &mut choice.ollama);
                        }
                    });
                ui.weak(
                    "Bigger models do better, but one that doesn't fit the graphics card's \
                     memory is slow.",
                );
            }
        }
    }
}

fn ollama_row(ui: &mut egui::Ui, m: &Model, chosen: &mut String) {
    let note = match (&m.remote, m.tools) {
        (_, false) => "can't use tools, which it would need to".to_owned(),
        (Some(at), _) => {
            let at = at.trim_start_matches("https://");
            format!("runs at {at}, not on your computer")
        }
        (None, true) if !m.sees => "can't see pictures, so it goes by assets' names".to_owned(),
        _ => String::new(),
    };
    ui.horizontal(|ui| {
        let radio = egui::RadioButton::new(*chosen == m.name, &m.name);
        if ui.add_enabled(m.tools, radio).clicked() {
            chosen.clone_from(&m.name);
        }
        ui.weak(note);
    });
}

fn model_ui(ui: &mut egui::Ui, offers: &[Offer], chosen: &mut String) {
    let (id, ..) = offered(offers, chosen);
    for (offer, name, about) in offers {
        ui.horizontal(|ui| {
            if ui.radio(id == *offer, *name).clicked() {
                (*chosen) = (*offer).to_owned();
            }
            ui.weak(*about);
        });
    }
    ui.add_space(4.0);
}

pub fn problem_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(ui.visuals().error_fg_color));
}

/// `text` with a capital letter and a full stop, as the assistant's problems
/// come without.
pub fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

impl App {
    pub(crate) fn open_assistant_setup(&mut self) {
        if !self.is_busy() {
            let setup = &mut self.assistant.setup;
            setup.open = true;
            setup.before = self.settings.assistant.clone();
            setup.key_problem = None;
            // What's there can have changed since.
            setup.models = None;
            setup.places.clear();
        }
    }

    pub(crate) fn assistant_setup_dialog(&mut self, ctx: &egui::Context) {
        let setup = &mut self.assistant.setup;
        if !setup.open {
            return;
        }
        let mut close = false;
        egui::Modal::new(egui::Id::unique("assistant setup")).show(ctx, |ui| {
            ui.set_width(500.0);
            ui.heading("AI Assistant");
            ui.add_space(4.0);
            close = setup.ui(ui, &mut self.settings.assistant);
        });
        if !close {
            return;
        }
        setup.open = false;
        setup.typed.clear();
        setup.forget_test();
        if setup.before != self.settings.assistant {
            self.save_settings();
        }
        // It may be for another model, or with another key.
        self.assistant.start_over();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_thats_no_longer_offered_gives_way_to_the_first() {
        let mut choice = Choice {
            maker: Some(Maker::Anthropic),
            claude: "claude-ancient".into(),
            ..Default::default()
        };
        assert_eq!(choice.model_name(), Some("Claude Haiku 5.5"));
        choice.claude = "claude-opus-5-5".into();
        assert_eq!(choice.model_name(), Some("Claude Opus 5.5"));
        choice.maker = Some(Maker::Ollama);
        assert_eq!(choice.model_name(), None);
        assert_eq!(choice.address(), ollama::ADDRESS);
        choice.maker = None;
        assert!(choice.provider(&Keys::default()).is_err());
    }

    #[test]
    fn problems_read_as_sentences() {
        assert_eq!(sentence("it broke"), "It broke.");
        assert_eq!(sentence("Really?"), "Really?");
        assert_eq!(sentence(""), "");
    }
}
