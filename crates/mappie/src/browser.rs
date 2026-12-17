//! Pieces the asset browsers share: thumbnail grids and rows of strips.

use std::time::Duration;

use eframe::egui::{
    self, Color32, Id, Key, Modifiers, Pos2, Rect, Response, ScrollArea, Sense, TextStyle,
    TextWrapMode, TextureHandle, TextureId, Ui, Vec2, WidgetText,
};

use crate::theme::icon;
use crate::thumbs::{Form, Thumbnails};

/// Thumbnail cells, in points, until Ctrl+scroll over a grid changes them.
pub const CELL: f32 = 64.0;
/// The smallest and biggest cells Ctrl+scroll makes.
const MIN_CELL: f32 = 40.0;
const MAX_CELL: f32 = 128.0;
/// Pictures needing more pixels than this are made from the whole texture:
/// packs' own thumbnails are 64 pixels.
const SHARP_FROM: f32 = 72.0;
/// How long the pointer rests on a cell before it's shown up close.
const PEEK_DELAY: f64 = 0.5;
/// Leaving the cells for this long means the next one waits again.
const PEEK_GRACE: f64 = 0.3;
/// The biggest side of a picture shown up close, in points.
const PEEK_SIZE: f32 = 320.0;
/// How wide long ones, such as walls, may be instead: they're thin.
const PEEK_LONG: f32 = 640.0;
/// Texture pixels in a map cell, for saying how big objects are.
const PIXELS_PER_CELL: f32 = 256.0;
pub const GAP: f32 = 4.0;
/// Rows with a picture and a name, in points.
pub const ROW: f32 = 28.0;
const PADDING: f32 = 2.0;
/// Room for the caret at the end of a row that opens a menu.
const CARET: f32 = 22.0;

fn cell_size_id() -> Id {
    Id::unique("browser cell size")
}

/// How big the cells of grids are now, in points.
pub fn cell_size(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp(cell_size_id())).unwrap_or(CELL)
}

/// Makes the cells of grids `size` points, within limits.
pub fn set_cell_size(ctx: &egui::Context, size: f32) {
    let size = size.clamp(MIN_CELL, MAX_CELL);
    ctx.data_mut(|d| d.insert_temp(cell_size_id(), size));
}

/// How many cells fit across `ui`.
pub fn columns(ui: &Ui) -> usize {
    ((ui.available_width() + GAP) / (cell_size(ui.ctx()) + GAP))
        .floor()
        .max(1.0) as usize
}

/// `items` as a grid, building only the rows in view. Ctrl+scroll over it
/// makes the cells bigger or smaller.
pub fn grid<T>(
    ui: &mut Ui,
    scroll: ScrollArea,
    items: &[T],
    columns: usize,
    mut add: impl FnMut(&mut Ui, &T),
) {
    if nothing_matches(ui, items) {
        return;
    }
    let rows = items.len().div_ceil(columns);
    let size = cell_size(ui.ctx());
    let shown = ui.scope(|ui| {
        // show_rows works out what's in view from the spacing it finds here.
        ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
        scroll.show_rows(ui, size, rows, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    for item in items.iter().skip(row * columns).take(columns) {
                        add(ui, item);
                    }
                });
            }
        })
    });
    let zoom = ui.input(|i| i.zoom_delta());
    if zoom != 1.0 && ui.rect_contains_pointer(shown.inner.inner_rect) {
        set_cell_size(ui.ctx(), size * zoom);
        ui.ctx().request_repaint();
    }
}

/// `items` as a list, building only the rows in view.
pub fn list<T>(ui: &mut Ui, scroll: ScrollArea, items: &[T], mut add: impl FnMut(&mut Ui, &T)) {
    if nothing_matches(ui, items) {
        return;
    }
    scroll.show_rows(ui, ROW, items.len(), |ui, range| {
        for item in &items[range] {
            add(ui, item);
        }
    });
}

/// Says so if there's nothing to show. Returns whether there was.
fn nothing_matches<T>(ui: &mut Ui, items: &[T]) -> bool {
    if items.is_empty() {
        ui.weak("Nothing matches.");
    }
    items.is_empty()
}

/// One thumbnail in a grid.
pub fn cell(
    ui: &mut Ui,
    path: &str,
    name: &str,
    form: Form,
    thumbs: &mut Thumbnails,
    on: bool,
) -> Response {
    let response = cell_response(ui);
    let rect = response.rect;
    describe(&response, name, on, egui::Role::Button);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, fill(ui, &response, on));
    picture(ui, rect.shrink(4.0), path, form, thumbs);
    response
}

/// Room for a cell, which can be clicked. Holding Space on a cell that has
/// the keyboard shows it up close (see [`peek`]) rather than choosing it.
pub fn cell_response(ui: &mut Ui) -> Response {
    let size = cell_size(ui.ctx());
    peekable(ui, egui::vec2(size, size), Sense::click())
}

/// Room for something [`peek`] shows up close, so Space doesn't click it.
fn peekable(ui: &mut Ui, size: Vec2, sense: Sense) -> Response {
    let (id, rect) = ui.allocate_space(size);
    if ui.memory(|m| m.has_focus(id)) {
        ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space));
    }
    ui.interact(rect, id, sense)
}

/// A cell showing `mark` instead of a picture, for choosing nothing.
pub fn blank_cell(ui: &mut Ui, mark: &str, name: &str, on: bool) -> Response {
    let response = cell_response(ui);
    let rect = response.rect;
    describe(&response, name, on, egui::Role::Button);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, fill(ui, &response, on));
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        mark,
        egui::FontId::proportional(24.0),
        ui.visuals().weak_text_color(),
    );
    response
}

/// A picture of `path` as `form`, with its name beside it. Unless it can be
/// dragged, holding Space on it is for [`peek`], as with [`cell_response`].
pub fn row(
    ui: &mut Ui,
    path: &str,
    name: &str,
    form: Form,
    thumbs: &mut Thumbnails,
    on: bool,
    sense: Sense,
) -> Response {
    let size = egui::vec2(ui.available_width(), ROW);
    let response = if sense.senses_drag() {
        ui.allocate_exact_size(size, sense).1
    } else {
        peekable(ui, size, sense)
    };
    let rect = response.rect;
    let role = if sense.senses_click() {
        egui::Role::Button
    } else {
        egui::Role::Label
    };
    describe(&response, name, on, role);
    ui.painter_at(rect)
        .rect_filled(rect, 3.0, fill(ui, &response, on));
    contents(ui, rect, path, name, form, thumbs, on);
    response
}

/// A row that opens a menu: like [`row`], with a caret at its end.
pub fn choice(
    ui: &mut Ui,
    path: &str,
    name: &str,
    form: Form,
    thumbs: &mut Thumbnails,
) -> Response {
    let size = egui::vec2(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    describe(
        &response,
        &format!("Artwork: {name}"),
        false,
        egui::Role::Button,
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, fill(ui, &response, false));
    let (content, caret) = rect.split_left_right_at_x(rect.right() - CARET);
    contents(ui, content, path, name, form, thumbs, false);
    painter.text(
        caret.center(),
        egui::Align2::CENTER_CENTER,
        icon::CARET_DOWN,
        egui::FontId::proportional(14.0),
        ui.visuals().weak_text_color(),
    );
    response
}

/// Where a row in `rect` shows its picture.
pub fn picture_rect(rect: Rect, form: Form) -> Rect {
    let inner = rect.shrink(PADDING);
    let width = match form {
        Form::Strip => inner.height() * crate::thumbs::STRIP_ASPECT as f32,
        _ => inner.height(),
    };
    inner.with_max_x(inner.left() + width)
}

/// Draws a row's picture, if it has one, and its name.
fn contents(
    ui: &Ui,
    rect: Rect,
    path: &str,
    name: &str,
    form: Form,
    thumbs: &mut Thumbnails,
    on: bool,
) {
    let image = picture_rect(rect, form);
    let text = rect.shrink(PADDING).with_min_x(image.right());
    if !path.is_empty() {
        picture(ui, image, path, form, thumbs);
    }
    let visuals = ui.visuals();
    let color = if on {
        visuals.selection.stroke.color
    } else {
        visuals.text_color()
    };
    let text = text.with_min_x(text.left() + 2.0 * GAP);
    let galley = WidgetText::from(name).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        text.width(),
        TextStyle::Body,
    );
    let at = Pos2::new(text.left(), text.center().y - galley.size().y * 0.5);
    ui.painter_at(rect).galley(at, galley, color);
}

fn describe(response: &Response, name: &str, on: bool, role: egui::Role) {
    response.widget_info(|| egui::WidgetInfo::selected(role, true, on, name));
}

fn fill(ui: &Ui, response: &Response, on: bool) -> Color32 {
    let visuals = ui.visuals();
    if on {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.extreme_bg_color
    }
}

/// Fits the picture of `path` in `rect`, or marks it if it can't be loaded.
fn picture(ui: &Ui, rect: Rect, path: &str, form: Form, thumbs: &mut Thumbnails) {
    let painter = ui.painter_at(rect);
    let sharp = form == Form::Thumb && rect.size().max_elem() * ui.pixels_per_point() > SHARP_FROM;
    let texture = if sharp {
        thumbs.picture_or(path, Form::Sharp, form)
    } else {
        thumbs.picture(path, form)
    };
    if let Some(texture) = texture {
        let size = texture.size_vec2();
        let fit = (rect.width() / size.x).min(rect.height() / size.y);
        painter.image(
            texture.id(),
            Rect::from_center_size(rect.center(), size * fit),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else if thumbs.failed(path, form) {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "?",
            egui::FontId::proportional(18.0),
            ui.visuals().weak_text_color(),
        );
    }
}

/// What [`peek`] shows.
pub enum Picture<'a> {
    /// An asset's texture, shown small as `form`. `measure` says how many
    /// map cells it covers.
    Asset {
        path: &'a str,
        thumbs: &'a mut Thumbnails,
        form: Form,
        measure: bool,
    },
    /// A picture already made.
    Texture(Option<&'a TextureHandle>),
}

/// Where the pointer is in the browsers, for [`peek`].
#[derive(Clone, Copy, Default)]
struct Peeking {
    /// The cell last pointed at.
    cell: Option<Id>,
    /// When the wait for `cell` began.
    since: f64,
    /// When a cell was last pointed at.
    last: f64,
    /// The pass a cell was last pointed at in.
    pointed: u64,
    /// Whether a cell is shown: the next shows straight away.
    open: bool,
    /// The pass it was last shown in, so only one cell shows at a time.
    pass: u64,
}

fn peeking_id() -> Id {
    Id::unique("browser peek")
}

/// Keeps the wait for [`peek`] going while nothing is drawn. Call before
/// drawing.
///
/// Nothing is drawn while nothing changes, which can be for longer than
/// [`PEEK_GRACE`]. A cell pointed at in the last pass was pointed at until
/// now: the pointer leaving it would have been drawn.
pub fn begin_frame(ctx: &egui::Context) {
    let (now, pass) = (ctx.input(|i| i.time), ctx.cumulative_pass_nr());
    ctx.data_mut(|d| {
        if let Some(mut state) = d.get_temp::<Peeking>(peeking_id())
            && state.pointed + 1 == pass
        {
            state.last = now;
            d.insert_temp(peeking_id(), state);
        }
    });
}

/// Shows the picture of a cell or row up close beside its grid or list, with
/// `details` under it, once the pointer has rested on it a moment, or while
/// Space is held on it. Moving on to others then shows them straight away.
pub fn peek(ui: &Ui, response: &Response, picture: Picture<'_>, details: impl FnOnce(&mut Ui)) {
    let ctx = ui.ctx();
    let (now, space, pressed) =
        ui.input(|i| (i.time, i.key_down(Key::Space), i.pointer.any_down()));
    let held = space && (response.hovered() || response.has_focus());
    // A menu over the browser is in the way; one the browser is in isn't.
    let covered = ctx.any_popup_open() && ui.layer_id().order < egui::Order::Foreground;
    if !(response.hovered() || held) || pressed || covered {
        return;
    }
    let id = peeking_id();
    let pass = ctx.cumulative_pass_nr();
    let mut state: Peeking = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if state.pass == pass {
        return;
    }
    if now - state.last > PEEK_GRACE {
        state = Peeking {
            since: now,
            ..Default::default()
        };
    }
    if state.cell != Some(response.id) {
        state.cell = Some(response.id);
        if !state.open {
            state.since = now;
        }
    }
    state.last = now;
    state.pointed = pass;
    state.open |= held || now - state.since >= PEEK_DELAY;
    if state.open {
        state.pass = pass;
    }
    ctx.data_mut(|d| d.insert_temp(id, state));
    // Start loading the big picture while waiting.
    let shown = big_picture(picture);
    if !state.open {
        let wait = (PEEK_DELAY - (now - state.since)).max(0.0);
        ctx.request_repaint_after(Duration::from_secs_f64(wait));
        return;
    }

    // Beside the grid, on whichever side has room.
    // A browser in a menu isn't clipped to it, so go by what's in it too.
    let edge = egui::vec2(2.0 * GAP, 0.0);
    let column = ui.clip_rect().intersect(ui.max_rect().expand2(edge));
    let screen = ctx.content_rect();
    let margin = 2.0 * ui.spacing().window_margin.sum().x;
    let (left, right) = (column.left() - 2.0 * GAP, column.right() + 2.0 * GAP);
    let room = (screen.right() - right).max(left - screen.left()) - margin;
    let size = match &shown {
        Some(s) => s.fit(room),
        None => Vec2::new(PEEK_SIZE, 0.0),
    };
    let width = size.x.max(PEEK_SIZE);
    let (at, pivot) = if right + width + margin <= screen.right() {
        (
            Pos2::new(right, response.rect.center().y),
            egui::Align2::LEFT_CENTER,
        )
    } else {
        (
            Pos2::new(left, response.rect.center().y),
            egui::Align2::RIGHT_CENTER,
        )
    };
    let before = egui::AreaState::load(ctx, id).and_then(|a| a.size);
    let area = egui::Area::new(id)
        .order(egui::Order::Tooltip)
        .fixed_pos(at)
        .pivot(pivot)
        .constrain(true)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(width);
                if let Some(shown) = &shown {
                    big_picture_ui(ui, shown, size);
                }
                details(ui);
                if let Some(cells) = shown.and_then(|s| s.cells) {
                    ui.weak(format!(
                        "{} × {} cells",
                        cells_text(cells.x),
                        cells_text(cells.y)
                    ));
                }
            });
        });
    // It was placed by the size it had before, so a picture of another
    // shape needs placing again.
    if before != Some(area.response.rect.size()) {
        ctx.request_repaint();
    }
}

/// A picture to show up close: its texture, its shape, whether it may be
/// see-through and how many map cells it covers, if that's known.
struct BigPicture {
    texture: TextureId,
    size: Vec2,
    solid: bool,
    long: bool,
    cells: Option<Vec2>,
}

impl BigPicture {
    /// How big to show it, in points, with `room` across.
    fn fit(&self, room: f32) -> Vec2 {
        let widest = if self.long {
            PEEK_LONG.min(room).max(PEEK_SIZE)
        } else {
            PEEK_SIZE
        };
        let size = self.size.max(Vec2::splat(1.0));
        size * (widest / size.x).min(PEEK_SIZE / size.y)
    }
}

/// The picture to show for `picture`: the big one once it's loaded, the
/// cell's own meanwhile.
fn big_picture(picture: Picture<'_>) -> Option<BigPicture> {
    match picture {
        Picture::Asset {
            path,
            thumbs,
            form,
            measure,
        } => {
            let (solid, long) = (form == Form::Swatch, form == Form::Strip);
            if let Some((texture, source)) = thumbs.peek(path, form) {
                return Some(BigPicture {
                    texture: texture.id(),
                    size: texture.size_vec2(),
                    solid,
                    long,
                    cells: measure.then(|| Vec2::new(source.x, source.y) / PIXELS_PER_CELL),
                });
            }
            let texture = thumbs.picture(path, form)?;
            Some(BigPicture {
                texture: texture.id(),
                size: texture.size_vec2(),
                solid,
                long,
                cells: None,
            })
        }
        Picture::Texture(texture) => texture.map(|t| BigPicture {
            texture: t.id(),
            size: t.size_vec2(),
            solid: false,
            long: false,
            cells: None,
        }),
    }
}

fn big_picture_ui(ui: &mut Ui, shown: &BigPicture, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    if !shown.solid {
        checkerboard(&painter, rect);
    }
    painter.image(
        shown.texture,
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// Light and dark squares, so see-through parts of a picture show as such.
fn checkerboard(painter: &egui::Painter, rect: Rect) {
    const SQUARE: f32 = 12.0;
    painter.rect_filled(rect, 0.0, Color32::from_gray(70));
    let (columns, rows) = (
        (rect.width() / SQUARE).ceil() as i32,
        (rect.height() / SQUARE).ceil() as i32,
    );
    for row in 0..rows {
        for column in (row % 2..columns).step_by(2) {
            let min = rect.min + egui::vec2(column as f32, row as f32) * SQUARE;
            let square = Rect::from_min_size(min, egui::vec2(SQUARE, SQUARE)).intersect(rect);
            painter.rect_filled(square, 0.0, Color32::from_gray(95));
        }
    }
}

/// A number of cells to a tenth, without a needless ".0".
fn cells_text(cells: f32) -> String {
    let tenths = (cells * 10.0).round() / 10.0;
    if tenths.fract() == 0.0 {
        format!("{tenths:.0}")
    } else {
        format!("{tenths:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_said_to_a_tenth() {
        assert_eq!(cells_text(2.0), "2");
        assert_eq!(cells_text(1.96), "2");
        assert_eq!(cells_text(0.53), "0.5");
        assert_eq!(cells_text(3.25), "3.3");
    }
}
