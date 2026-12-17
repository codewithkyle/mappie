//! Dragging a number box past the window's edge.
//!
//! A number box goes by how far the mouse moves, right and up for more, left
//! and down for less. Against the edge of the screen the mouse can't move any
//! further, so the value stops, or worse: pushing right, only the hand's slight
//! drift downwards still counts, and the value runs all the way down. So the
//! pointer comes back in on the window's other side, as in Blender, and the
//! drag goes on.
//!
//! egui is told the pointer kept going, so the number box sees no jump. This
//! covers every number box there is, those beside the sliders included, without
//! any of them having to know. A slider's handle stays with the pointer and has
//! an end at each side, so it's left alone.

use std::time::{Duration, Instant};

use eframe::egui::{self, CursorGrab, Event, Pos2, RawInput, Rect, Vec2, ViewportCommand};

/// How near the window's edge the pointer is taken to the other side, in points.
const EDGE: f32 = 2.0;
/// How far in from the other edge it's put, so it isn't taken straight back.
const INSET: f32 = 12.0;
/// The smallest window side worth crossing.
const MIN_SIDE: f32 = 200.0;
/// How long the pointer gets to turn up on the other side. Not every desktop
/// lets a program move it.
const PATIENCE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct EndlessDrag {
    /// From where the pointer is to where it would be, had it kept going.
    offset: Vec2,
    crossing: Option<Crossing>,
    /// The pointer is locked in place, to be let go next frame.
    locked: bool,
    /// The pointer didn't turn up on the other side, so this drag goes without.
    refused: bool,
}

/// The pointer is on its way from one side to the other.
struct Crossing {
    from: Pos2,
    to: Pos2,
    since: Instant,
}

impl Crossing {
    /// Whether the pointer being `at` means it has crossed.
    fn arrived(&self, at: Pos2) -> bool {
        at.distance_sq(self.to) < at.distance_sq(self.from)
    }
}

impl EndlessDrag {
    /// Moves the pointer events to where the pointer would be without the edges.
    /// Goes before egui sees the input.
    pub fn input(&mut self, raw: &mut RawInput) {
        for event in &mut raw.events {
            match event {
                Event::PointerMoved(pos) => {
                    if let Some(c) = self.crossing.take_if(|c| c.arrived(*pos)) {
                        self.offset += c.from - c.to;
                    }
                    *pos += self.offset;
                }
                // Any button let go ends a drag, where the pointer really is.
                Event::PointerButton { pressed: false, .. } => self.stop(),
                _ => {}
            }
        }
    }

    /// Takes the pointer to the window's other side if it's dragging a number
    /// box and has reached the edge. Goes once a frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.locked) {
            // Letting go is what moves the pointer on Wayland.
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(CursorGrab::None));
        }
        if !dragging_number(ctx) {
            self.stop();
            return;
        }
        if let Some(c) = &self.crossing {
            if c.since.elapsed() > PATIENCE {
                self.crossing = None;
                self.refused = true;
            }
            return;
        }
        if self.refused {
            return;
        }
        let Some(at) = ctx.pointer_latest_pos() else {
            return;
        };
        let from = at - self.offset;
        let Some(to) = other_side(from, ctx.content_rect()) else {
            return;
        };
        self.crossing = Some(Crossing {
            from,
            to,
            since: Instant::now(),
        });
        // Wayland only moves a pointer that's locked, and only once it's let go.
        // X11 can't lock it but moves it right away, like Windows and macOS.
        if cfg!(target_os = "linux") {
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(CursorGrab::Locked));
            self.locked = true;
        }
        ctx.send_viewport_cmd(ViewportCommand::CursorPosition(to));
        ctx.request_repaint();
    }

    fn stop(&mut self) {
        self.offset = Vec2::ZERO;
        self.crossing = None;
        self.refused = false;
    }
}

/// Whether a number box is being dragged. While one is, egui keeps its unrounded
/// value under its id, which nothing else that's dragged does.
fn dragging_number(ctx: &egui::Context) -> bool {
    ctx.dragged_id()
        .is_some_and(|id| ctx.data(|d| d.get_temp::<f64>(id)).is_some())
}

/// Where a pointer at (or past) the edge of `window` comes back in. None if it
/// isn't at the edge.
fn other_side(at: Pos2, window: Rect) -> Option<Pos2> {
    let cross = |at: f32, min: f32, max: f32| {
        if max - min < MIN_SIDE {
            at
        } else if at <= min + EDGE {
            max - INSET
        } else if at >= max - EDGE {
            min + INSET
        } else {
            at
        }
    };
    let to = egui::pos2(
        cross(at.x, window.min.x, window.max.x),
        cross(at.y, window.min.y, window.max.y),
    );
    (to != at).then(|| to.clamp(window.min, window.max))
}

#[cfg(test)]
mod tests {
    use egui::{PointerButton, ViewportId, pos2, vec2};

    use super::*;

    const WINDOW: Rect = Rect::from_min_max(Pos2::ZERO, pos2(800.0, 600.0));

    /// A window with a number box and a slider near its right edge.
    struct Window {
        ctx: egui::Context,
        endless: EndlessDrag,
        number: f32,
        slider: f32,
    }

    impl Window {
        fn new() -> Self {
            let mut w = Self {
                ctx: egui::Context::default(),
                endless: EndlessDrag::default(),
                number: 50.0,
                slider: 50.0,
            };
            w.frame(vec![]);
            w
        }

        /// Draws a frame and returns where it sent the pointer, if anywhere.
        fn frame(&mut self, events: Vec<Event>) -> Option<Pos2> {
            let mut raw = RawInput {
                screen_rect: Some(WINDOW),
                events,
                ..Default::default()
            };
            self.endless.input(&mut raw);
            let out = self.ctx.clone().run_ui(raw, |ui| {
                self.endless.update(ui.ctx());
                let at = |y| Rect::from_min_size(pos2(680.0, y), vec2(100.0, 20.0));
                let number = egui::DragValue::new(&mut self.number).range(0.0..=1e6);
                ui.put(at(100.0), number);
                let slider = egui::Slider::new(&mut self.slider, 0.0..=100.0);
                ui.put(at(200.0), slider.show_value(false));
            });
            (out.viewport_output[&ViewportId::ROOT].commands.iter()).find_map(|c| match c {
                ViewportCommand::CursorPosition(to) => Some(*to),
                _ => None,
            })
        }

        fn move_to(&mut self, x: f32, y: f32) -> Option<Pos2> {
            self.frame(vec![Event::PointerMoved(pos2(x, y))])
        }

        fn button(&mut self, x: f32, y: f32, pressed: bool) {
            self.frame(vec![Event::PointerButton {
                pos: pos2(x, y),
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }

        fn press(&mut self, x: f32, y: f32) {
            self.move_to(x, y);
            self.button(x, y, true);
        }
    }

    #[test]
    fn a_number_keeps_counting_past_the_edge() {
        let mut w = Window::new();
        w.press(730.0, 110.0);
        w.move_to(760.0, 110.0);
        assert_eq!(w.number, 80.0);
        let to = w.move_to(800.0, 110.0).expect("goes to the other side");
        assert!(to.x < 100.0 && to.y == 110.0, "{to:?}");
        assert_eq!(w.number, 120.0);
        // Still at the edge for a frame, then across: neither is a jump.
        assert_eq!(w.move_to(800.0, 110.0), None);
        assert_eq!(w.number, 120.0);
        w.move_to(to.x + 5.0, 110.0);
        assert_eq!(w.number, 125.0);
        w.move_to(to.x + 105.0, 110.0);
        assert_eq!(w.number, 225.0);
        // And round again.
        assert!(w.move_to(799.0, 110.0).is_some());

        // Let go, the pointer is where it looks to be.
        let number = w.number;
        w.button(400.0, 300.0, false);
        w.move_to(410.0, 300.0);
        assert_eq!(w.number, number);
        assert_eq!(w.ctx.pointer_latest_pos(), Some(pos2(410.0, 300.0)));
    }

    /// Some desktops don't let a program move the pointer.
    #[test]
    fn a_pointer_that_wont_move_is_asked_once() {
        let mut w = Window::new();
        w.press(730.0, 110.0);
        w.move_to(760.0, 110.0);
        assert!(w.move_to(800.0, 110.0).is_some());
        std::thread::sleep(PATIENCE + Duration::from_millis(50));
        for y in 0..5 {
            assert_eq!(w.move_to(800.0, 110.0 + y as f32), None);
        }
        // The next drag gets to try.
        w.button(800.0, 110.0, false);
        w.press(730.0, 110.0);
        w.move_to(760.0, 110.0);
        assert!(w.move_to(800.0, 110.0).is_some());
    }

    #[test]
    fn only_numbers_go_round() {
        let mut w = Window::new();
        w.press(730.0, 210.0);
        w.move_to(760.0, 210.0);
        assert_eq!(w.move_to(800.0, 210.0), None);
        assert_eq!(w.slider, 100.0, "a slider stops at its end");
        w.button(800.0, 210.0, false);

        w.press(400.0, 400.0);
        w.move_to(200.0, 400.0);
        assert_eq!(w.move_to(0.0, 400.0), None);
    }
}
