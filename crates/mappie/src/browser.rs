//! Pieces the asset browsers share: thumbnail grids and rows of strips.

use eframe::egui::{
    self, Color32, Pos2, Rect, Response, ScrollArea, Sense, TextStyle, TextWrapMode, Ui, WidgetText,
};

use crate::theme::icon;
use crate::thumbs::{Form, Thumbnails};

/// Thumbnail cells, in points.
pub const CELL: f32 = 64.0;
pub const GAP: f32 = 4.0;
/// Rows with a picture and a name, in points.
pub const ROW: f32 = 28.0;
const PADDING: f32 = 2.0;
/// Room for the caret at the end of a row that opens a menu.
const CARET: f32 = 22.0;

/// How many cells fit across `ui`.
pub fn columns(ui: &Ui) -> usize {
    ((ui.available_width() + GAP) / (CELL + GAP))
        .floor()
        .max(1.0) as usize
}

/// `items` as a grid, building only the rows in view.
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
    ui.scope(|ui| {
        // show_rows works out what's in view from the spacing it finds here.
        ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
        scroll.show_rows(ui, CELL, rows, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    for item in items.iter().skip(row * columns).take(columns) {
                        add(ui, item);
                    }
                });
            }
        });
    });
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
    let (rect, response) = ui.allocate_exact_size(egui::vec2(CELL, CELL), Sense::click());
    describe(&response, name, on, egui::Role::Button);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, fill(ui, &response, on));
    picture(ui, rect.shrink(4.0), path, form, thumbs);
    response
}

/// A cell showing `mark` instead of a picture, for choosing nothing.
pub fn blank_cell(ui: &mut Ui, mark: &str, name: &str, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(CELL, CELL), Sense::click());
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

/// A picture of `path` as `form`, with its name beside it.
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
    let (rect, response) = ui.allocate_exact_size(size, sense);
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
    if let Some(texture) = thumbs.picture(path, form) {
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
