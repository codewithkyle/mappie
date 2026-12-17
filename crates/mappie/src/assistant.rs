//! The AI assistant in the app: its tab, the room it works on, and the
//! thread it works in.
//!
//! The model and its tools run on a copy of the map in a thread of their
//! own. Each change comes back as an edit, which is made on the real map
//! here. Nothing else may change that map meanwhile ([`App::is_busy`]), or
//! the edits would land on the wrong things.

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, OnceLock};

use chrono::{DateTime, Local};
use eframe::egui::{
    self, Align, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers, RichText, ScrollArea,
    TextStyle, TextWrapMode, WidgetText,
};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_assistant::{Assets, DrawnSizes, Event, Provider, Stop, Usage};
use mappie_doc::edit::Edit;
use mappie_doc::{Document, ElementId};

use crate::app::{App, OpenDoc};
use crate::assistant_setup::{Setup, problem_label, sentence};
use crate::brand;
use crate::panels::SideTab;
use crate::picker::{Mode, Pick, Picker, Room};
use crate::select::Changed;
use crate::theme::{self, icon};

/// A request for the thread.
struct Job {
    /// The map as it is now.
    doc: Document,
    level: usize,
    spots: Vec<Vec2>,
    added: HashSet<ElementId>,
    prompt: String,
}

/// What the thread has to tell.
enum Told {
    Doing(&'static str),
    /// It changed its copy of the map, whose next id is now this.
    Changed(Box<Edit>, ElementId),
    Done(Box<Done>),
}

struct Done {
    said: String,
    usage: Usage,
    problem: Option<String>,
    added: HashSet<ElementId>,
}

type MakeProvider = Box<dyn FnOnce() -> Result<Box<dyn Provider>, String> + Send>;

/// A conversation, in a thread that waits between requests. It ends once
/// this is dropped.
struct Worker {
    jobs: Sender<Job>,
    told: Receiver<Told>,
    stop: Stop,
}

impl Worker {
    fn start(
        ctx: &egui::Context,
        lib: Arc<AssetLibrary>,
        index: Arc<OnceLock<Assets>>,
        provider: MakeProvider,
    ) -> Self {
        let (jobs, incoming) = channel();
        let (tell, told) = channel();
        let (stop, ctx) = (Stop::default(), ctx.clone());
        let stop_it = stop.clone();
        std::thread::spawn(move || {
            let tell = |t| {
                // No one's listening any more once it's been cancelled.
                let _ = tell.send(t);
                ctx.request_repaint();
            };
            work(&lib, &index, provider, &incoming, &stop_it, tell);
            // However it ended, a request left waiting should hear of it.
            ctx.request_repaint();
        });
        Self { jobs, told, stop }
    }
}

/// What the thread does.
fn work(
    lib: &AssetLibrary,
    index: &OnceLock<Assets>,
    provider: MakeProvider,
    jobs: &Receiver<Job>,
    stop: &Stop,
    tell: impl Fn(Told),
) {
    let Ok(mut job) = jobs.recv() else { return };
    tell(Told::Doing("Getting ready…"));
    let mut provider = match provider() {
        Ok(provider) => provider,
        Err(problem) => {
            return tell(Told::Done(Box::new(Done {
                said: String::new(),
                usage: Usage::default(),
                problem: Some(problem),
                added: job.added,
            })));
        }
    };
    let assets = index.get_or_init(|| Assets::new(lib));
    let sizes = DrawnSizes::new(lib);
    let mut assistant =
        mappie_assistant::Assistant::new(lib, assets, &sizes, job.level, job.spots.clone());
    loop {
        assistant.level = job.level;
        assistant.picked = job.spots;
        assistant.added = job.added;
        let mut doc = job.doc;
        // Ids are given out in the copy, so the map has to skip them too.
        // They only ever grow, so counting what edits add is enough.
        let mut next_id = doc.next_id;
        tell(Told::Doing("Thinking…"));
        let out = assistant.run(
            &mut doc,
            provider.as_mut(),
            &job.prompt,
            stop,
            |e| match e {
                Event::Said(_) => {}
                Event::Calling(call) => tell(Told::Doing(match call.name.as_str() {
                    "search_assets" => "Looking for assets…",
                    "see_assets" => "Looking at pictures of assets…",
                    "place" => "Placing things…",
                    "change" => "Changing things…",
                    _ => "Thinking…",
                })),
                Event::Called { edit, .. } => {
                    if let Some(edit) = edit {
                        let ids = edit.touched(true).into_iter().map(|r| r.id + 1);
                        next_id = ids.fold(next_id, ElementId::max);
                        tell(Told::Changed(Box::new(edit.clone()), next_id));
                    }
                    tell(Told::Doing("Thinking…"));
                }
            },
        );
        tell(Told::Done(Box::new(Done {
            said: out.said,
            usage: out.usage,
            problem: out.problem,
            added: assistant.added.clone(),
        })));
        job = match jobs.recv() {
            Ok(job) => job,
            Err(_) => return,
        };
    }
}

/// A request and what came of it.
struct Exchange {
    prompt: String,
    asked: DateTime<Local>,
    answered: DateTime<Local>,
    said: String,
    problem: Option<String>,
    usage: Usage,
    changed: bool,
}

/// The request it's working on.
struct Working {
    prompt: String,
    asked: DateTime<Local>,
    doing: &'static str,
    /// It's made a change, which is the history's last step.
    recorded: bool,
    /// The history's state as this last left it.
    state: u64,
}

#[derive(Default)]
pub struct AssistantTab {
    pub setup: Setup,
    picker: Picker,
    pub room: Option<Room>,
    /// What it has put on this map.
    added: HashSet<ElementId>,
    pub prompt: String,
    /// Put the cursor in the prompt box.
    focus: bool,
    /// Latest last.
    log: Vec<Exchange>,
    /// Scroll to the end of the chat.
    to_end: bool,
    /// The tab was open in the last frame.
    was_open: bool,
    /// The packs' assets, sorted through once for all conversations.
    index: Arc<OnceLock<Assets>>,
    worker: Option<Worker>,
    working: Option<Working>,
    /// Stands in for a real model in tests.
    #[cfg(test)]
    pub pretend: Option<Arc<dyn Fn() -> Box<dyn Provider> + Send + Sync>>,
}

impl AssistantTab {
    pub fn is_working(&self) -> bool {
        self.working.is_some()
    }

    /// The model forgets what's been said. The room stays.
    pub fn start_over(&mut self) {
        self.worker = None;
    }

    /// Told every frame whether the tab is open. Leaving it lets go of the
    /// room and the conversation, unless a request is still running: then
    /// its answer waits to be seen, and goes the next time the tab is left.
    pub fn tab_is_open(&mut self, open: bool) {
        if std::mem::replace(&mut self.was_open, open) && !open && !self.is_working() {
            self.clear();
        }
    }

    /// Starts afresh with another map, or none.
    pub fn forget_map(&mut self) {
        self.clear();
        self.added.clear();
        self.picker.forget();
    }

    /// Lets go of the room and the conversation.
    fn clear(&mut self) {
        self.start_over();
        self.room = None;
        self.log.clear();
    }

    pub fn assets_changed(&mut self) {
        self.start_over();
        self.index = Arc::default();
    }

    /// What the map's for while the tab is open.
    fn mode(&self, adding: bool) -> Mode {
        match &self.room {
            None => Mode::Picking,
            // Once there's been a request, the room is what it was about.
            Some(_) if adding && self.log.is_empty() && !self.is_working() => Mode::Adding,
            Some(_) => Mode::Showing,
        }
    }

    /// Shows the room on the map, and lets one be picked. Returns whether
    /// that's what the mouse is for, rather than the current tool.
    pub fn on_map(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &crate::viewport::View,
        open: &OpenDoc,
        level: usize,
        blocked: bool,
    ) -> bool {
        let shift = ui.input(|i| i.modifiers.shift);
        let mode = match blocked {
            true => Mode::Showing,
            false => self.mode(shift),
        };
        let pick = self.picker.ui(
            ui,
            response,
            view,
            &open.doc,
            level,
            open.history.state(),
            self.room.as_ref(),
            mode,
            // Faint once there's something in the room to look at.
            if self.log.is_empty() { 0.8 } else { 0.35 },
        );
        let here = open.doc.levels[level].id;
        match pick {
            Pick::Nothing => {}
            Pick::Room(spot) => {
                self.room = Some(Room {
                    level: here,
                    spots: vec![spot],
                });
                self.focus = true;
            }
            Pick::Toggle(spot) => {
                let room = self.room.get_or_insert_with(|| Room {
                    level: here,
                    spots: Vec::new(),
                });
                if room.level != here {
                    *room = Room {
                        level: here,
                        spots: vec![spot],
                    };
                } else if let Some(at) =
                    (room.spots.iter()).position(|&s| self.picker.same_space(s, spot))
                {
                    if room.spots.len() > 1 {
                        room.spots.remove(at);
                    }
                } else {
                    room.spots.push(spot);
                }
                self.focus = true;
            }
        }
        mode != Mode::Showing
    }
}

impl App {
    /// Takes in what the assistant has done since the last frame.
    pub(crate) fn collect_assistant(&mut self, ctx: &egui::Context) {
        self.assistant.setup.collect();
        while let Some(worker) = self.assistant.worker.as_ref() {
            if !self.assistant.is_working() {
                return;
            }
            match worker.told.try_recv() {
                Ok(Told::Doing(what)) => {
                    if let Some(w) = &mut self.assistant.working {
                        w.doing = what;
                    }
                }
                Ok(Told::Changed(edit, next_id)) => self.take_edit(*edit, next_id),
                Ok(Told::Done(done)) => self.finish_request(*done),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    let added = self.assistant.added.clone();
                    self.finish_request(Done {
                        said: String::new(),
                        usage: Usage::default(),
                        problem: Some("the assistant stopped unexpectedly".into()),
                        added,
                    });
                }
            }
            ctx.request_repaint();
        }
    }

    /// Makes a change the assistant made to its copy of the map.
    fn take_edit(&mut self, mut edit: Edit, next_id: ElementId) {
        let (Some(open), Some(working)) = (&mut self.doc, &mut self.assistant.working) else {
            return;
        };
        if open.history.state() != working.state {
            // Nothing should be able to; but if something has, its edits
            // no longer fit.
            self.cancel_request("the map was changed while it worked");
            return;
        }
        edit.redo(&mut open.doc);
        open.doc.next_id = open.doc.next_id.max(next_id);
        if working.recorded {
            open.history.amend(edit);
        } else {
            open.history.push(edit);
        }
        working.recorded = true;
        working.state = open.history.state();
        self.after_request_edit();
    }

    /// Shows what a request did, or that it was taken back.
    fn after_request_edit(&mut self) {
        if let Some(open) = &mut self.doc {
            let level = &open.doc.levels[self.level];
            open.selection.retain(|&r| level.element(r).is_some());
        }
        self.refresh(Changed {
            geometry: true,
            lighting: true,
            ..Changed::default()
        });
    }

    fn finish_request(&mut self, done: Done) {
        let tab = &mut self.assistant;
        let Some(working) = tab.working.take() else {
            return;
        };
        tab.added = done.added;
        if done.problem.is_some() {
            // The model has forgotten the conversation, and the key or
            // address may be about to change.
            tab.start_over();
            if tab.prompt.is_empty() && !working.recorded {
                tab.prompt.clone_from(&working.prompt);
            }
        }
        tab.focus = true;
        tab.log.push(Exchange {
            prompt: working.prompt,
            asked: working.asked,
            answered: Local::now(),
            said: done.said,
            problem: done.problem,
            usage: done.usage,
            changed: working.recorded,
        });
    }

    /// Stops the request and takes back what it did.
    pub(crate) fn cancel_request(&mut self, why: &str) {
        let tab = &mut self.assistant;
        let Some(working) = tab.working.take() else {
            return;
        };
        // The thread ends by itself, once the answer it's waiting for comes.
        if let Some(worker) = tab.worker.take() {
            worker.stop.stop();
        }
        if tab.prompt.is_empty() {
            tab.prompt.clone_from(&working.prompt);
        }
        tab.focus = true;
        let mut changed = working.recorded;
        if let Some(open) = &mut self.doc
            && working.recorded
            && open.history.state() == working.state
        {
            open.history.retract(&mut open.doc);
            changed = false;
        }
        tab.log.push(Exchange {
            prompt: working.prompt,
            asked: working.asked,
            answered: Local::now(),
            said: String::new(),
            problem: Some(why.to_owned()),
            usage: Usage::default(),
            changed,
        });
        if working.recorded {
            self.after_request_edit();
        }
    }

    /// Asks for what's in the prompt box.
    pub(crate) fn send_request(&mut self, ctx: &egui::Context) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &self.doc else { return };
        let tab = &mut self.assistant;
        let prompt = tab.prompt.trim().to_owned();
        let here = open.doc.levels[self.level].id;
        let Some(room) = tab.room.as_ref().filter(|r| r.level == here) else {
            return;
        };
        if prompt.is_empty() {
            return;
        }
        let job = Job {
            doc: open.doc.clone(),
            level: self.level,
            spots: room.spots.clone(),
            added: tab.added.clone(),
            prompt: prompt.clone(),
        };
        let worker = tab.worker.take().unwrap_or_else(|| {
            let (choice, keys) = (self.settings.assistant.clone(), tab.setup.keys.clone());
            #[allow(unused_mut)]
            let mut make: MakeProvider = Box::new(move || choice.provider(&keys));
            #[cfg(test)]
            if let Some(pretend) = tab.pretend.clone() {
                make = Box::new(move || Ok(pretend()));
            }
            Worker::start(ctx, self.assets.clone(), tab.index.clone(), make)
        });
        // If it's gone, so is its end of `told`, which is noticed there.
        let _ = worker.jobs.send(job);
        tab.worker = Some(worker);
        tab.to_end = true;
        tab.working = Some(Working {
            prompt,
            asked: Local::now(),
            doing: "Getting ready…",
            recorded: false,
            state: open.history.state(),
        });
        tab.prompt.clear();
    }

    /// Whether the map is for picking a room just now.
    pub(crate) fn assistant_has_map(&mut self, ctx: &egui::Context) -> bool {
        self.side_tab == SideTab::Assistant
            && self.assistant.setup.is_ready(ctx, &self.settings.assistant)
    }

    pub(crate) fn assistant_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self
            .assistant
            .setup
            .is_ready(&ctx, &self.settings.assistant)
        {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| self.not_set_up_ui(ui));
            return;
        }
        let working = self.assistant.is_working();
        ui.horizontal(|ui| {
            let model = self.settings.assistant.model_name().unwrap_or_default();
            ui.weak(model);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::icon_button(ui, icon::GEAR, false, !working, "Assistant settings")
                    .on_hover_text("Choose another model, or change the key")
                    .clicked()
                {
                    self.open_assistant_setup();
                }
            });
        });
        self.room_ui(ui);
        ui.add_space(4.0);
        ui.separator();
        egui::Panel::bottom("assistant prompt")
            .resizable(false)
            .frame(Frame::NONE.inner_margin(Margin {
                top: 8,
                ..Margin::ZERO
            }))
            .show(ui, |ui| self.prompt_ui(ui));
        ScrollArea::vertical()
            .id_salt("assistant chat")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| self.chat_ui(ui));
    }

    fn not_set_up_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.vertical_centered(|ui| brand::mascot(ui, 120.0));
        theme::section(ui, "AI Assistant");
        ui.label(
            "Describe a room, and the assistant furnishes it with things from your asset packs.",
        );
        ui.add_space(4.0);
        ui.weak(
            "It works with Claude, GPT, or a model on your own computer through Ollama. It's off \
             until you set one up.",
        );
        ui.add_space(8.0);
        if ui.button("Set Up…").clicked() {
            self.open_assistant_setup();
        }
    }

    fn room_ui(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Room");
        let Some(open) = &self.doc else { return };
        let Some(room) = &self.assistant.room else {
            ui.label("Click the room on the map.");
            return;
        };
        let here = open.doc.levels[self.level].id;
        let elsewhere = (open.doc.levels.iter()).position(|l| l.id == room.level);
        let on = elsewhere.map(|i| open.doc.levels[i].name.clone());
        let is_here = room.level == here;
        let spaces = room.spots.len();
        let (mut clear, mut go) = (false, false);
        ui.horizontal(|ui| {
            match (&on, is_here, spaces) {
                (None, ..) => ui.label("Its level is gone"),
                (Some(_), true, 1) => ui.label("Picked"),
                (Some(_), true, n) => ui.label(format!("{n} rooms picked")),
                (Some(name), false, _) => ui.label(format!("Picked on {name}")),
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                clear = ui
                    .add_enabled(!self.assistant.is_working(), egui::Button::new("Clear"))
                    .on_hover_text(
                        "Pick another room and start a new conversation. The map stays as it is.",
                    )
                    .clicked();
                if !is_here && on.is_some() {
                    go = ui.button("Show").clicked();
                }
            });
        });
        if is_here && self.assistant.log.is_empty() && !self.assistant.is_working() {
            ui.weak("Shift+click another room to add it, if they're really one.");
        }
        if clear {
            self.assistant.clear();
        }
        if go && let Some(level) = elsewhere {
            self.switch_level(level);
        }
    }

    fn prompt_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let here = self.doc.as_ref().map(|o| o.doc.levels[self.level].id);
        let tab = &mut self.assistant;
        let working = tab.is_working();
        let picked = tab.room.as_ref().is_some_and(|r| Some(r.level) == here);
        let can = picked && !working;
        let hint = match (picked || working, tab.log.is_empty() && !working) {
            (false, _) => "Pick a room first",
            (true, true) => "A cosy bedroom with a double bed and a writing desk",
            (true, false) => "Ask for changes, or for more",
        };
        // Enter sends, so a new line takes Shift.
        let new_line = KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter);
        // A long request scrolls rather than push the chat away.
        let typed = ScrollArea::vertical()
            .id_salt("assistant request")
            .max_height(160.0)
            .show(ui, |ui| {
                ui.add_enabled(
                    can,
                    egui::TextEdit::multiline(&mut tab.prompt)
                        .hint_text(hint)
                        .return_key(new_line)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                )
            })
            .inner;
        typed.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, can, "Request"));
        if can && std::mem::take(&mut tab.focus) {
            typed.request_focus();
        }
        let entered =
            typed.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
        let ready = can && !tab.prompt.trim().is_empty();
        let mut send = entered && ready;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if working {
                    cancel = ui
                        .button("Cancel")
                        .on_hover_text("Stop, and take back what it has done so far")
                        .clicked();
                } else {
                    send |= ui
                        .add_enabled(ready, egui::Button::new("Send"))
                        .on_hover_text("Enter sends. Shift+Enter starts a new line.")
                        .clicked();
                }
            });
        });
        if send {
            self.send_request(&ctx);
        }
        if cancel {
            self.cancel_request("you cancelled it");
        }
    }

    /// What's been asked and what came of it, the latest last.
    fn chat_ui(&mut self, ui: &mut egui::Ui) {
        let tab = &mut self.assistant;
        for e in &tab.log {
            your_message(ui, &e.prompt, e.asked);
            assistants_message(ui, Some(e.answered), |ui| answer_ui(ui, e));
        }
        if let Some(working) = &tab.working {
            your_message(ui, &working.prompt, working.asked);
            assistants_message(ui, None, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(working.doing);
                });
            });
        }
        ui.add_space(8.0);
        if std::mem::take(&mut tab.to_end) {
            ui.scroll_to_cursor(Some(Align::BOTTOM));
        }
    }
}

/// How much of the chat's width a message leaves free at its far side.
const INDENT: f32 = 28.0;
const BUBBLE_MARGIN: Margin = Margin::symmetric(10, 7);

fn bubble(fill: egui::Color32) -> Frame {
    Frame::NONE
        .fill(fill)
        .corner_radius(8)
        .inner_margin(BUBBLE_MARGIN)
}

/// Who a message is from, and when it came.
fn heading(ui: &mut egui::Ui, who: &str, at: Option<DateTime<Local>>) {
    ui.label(RichText::new(who).small().strong());
    if let Some(at) = at {
        let time = at.format("%-I:%M %p").to_string();
        ui.label(RichText::new(time).small().weak());
    }
}

/// A request, at the right and only as wide as it needs to be.
fn your_message(ui: &mut egui::Ui, text: &str, at: DateTime<Local>) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            heading(ui, "You", Some(at));
        });
    });
    let room = ui.available_width();
    let margin = BUBBLE_MARGIN.sum().x;
    let text = WidgetText::from(text).into_galley(
        ui,
        Some(TextWrapMode::Wrap),
        room - INDENT - margin,
        TextStyle::Body,
    );
    let fill = ui.visuals().selection.bg_fill.gamma_multiply(0.6);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space((room - margin - text.size().x).max(0.0));
        bubble(fill).show(ui, |ui| ui.label(text));
    });
}

/// What the assistant has to say to it, at the left.
fn assistants_message(
    ui: &mut egui::Ui,
    at: Option<DateTime<Local>>,
    body: impl FnOnce(&mut egui::Ui),
) {
    ui.add_space(8.0);
    ui.horizontal(|ui| heading(ui, "Assistant", at));
    let widest = ui.available_width() - INDENT - BUBBLE_MARGIN.sum().x;
    bubble(ui.visuals().widgets.inactive.weak_bg_fill).show(ui, |ui| {
        ui.set_max_width(widest);
        body(ui);
    });
}

/// What came of a request.
fn answer_ui(ui: &mut egui::Ui, e: &Exchange) {
    if !e.said.is_empty() {
        ui.label(&e.said);
    }
    if let Some(problem) = &e.problem {
        problem_label(ui, &sentence(problem));
    }
    match (&e.problem, e.changed) {
        (Some(_), true) => {
            ui.weak("What it did until then is still there. Undo takes it back.");
        }
        (Some(_), false) | (None, true) => {}
        (None, false) => {
            ui.weak("It changed nothing on the map.");
        }
    }
    let u = e.usage;
    let sent = u.input + u.cache_read + u.cache_write;
    if sent + u.output > 0 {
        ui.label(
            RichText::new(format!(
                "{} tokens read, {} written",
                thousands(sent),
                thousands(u.output)
            ))
            .weak()
            .small(),
        )
        .on_hover_text(format!(
            "What the model's maker charges for. {} of those read were read before, which costs \
             much less.",
            thousands(u.cache_read)
        ));
    }
}

/// `n` with commas, as 12,345.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::thousands;

    #[test]
    fn big_numbers_have_commas() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
