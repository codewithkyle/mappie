//! How the app looks, and the small pieces every panel is built from.

use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Response, RichText, Sense, Stroke, TextStyle,
    Theme, Ui, Vec2,
};

pub use egui_phosphor::regular as icon;

/// As far from 0 as a number box with no limits of its own goes. Without
/// one a box takes "inf", "nan" or forty digits as typed, and the map can
/// then be neither drawn nor saved.
pub const FAR: f64 = 1.0e6;

/// Width of the label column in panels, so settings line up between sections.
const LABEL_WIDTH: f32 = 84.0;

const TEXT: Color32 = Color32::from_rgb(214, 217, 224);
const PANEL: Color32 = Color32::from_rgb(32, 34, 39);
const WELL: Color32 = Color32::from_rgb(21, 22, 26);
const LINE: Color32 = Color32::from_rgb(52, 55, 63);
const SELECTED: Color32 = Color32::from_rgb(40, 104, 178);

/// Gives the app its fonts and colors.
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        use FontFamily::{Monospace, Proportional};
        style.text_styles = [
            (TextStyle::Small, FontId::new(11.0, Proportional)),
            (TextStyle::Body, FontId::new(13.5, Proportional)),
            (TextStyle::Button, FontId::new(13.5, Proportional)),
            (TextStyle::Heading, FontId::new(20.0, Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, Monospace)),
        ]
        .into();

        let spacing = &mut style.spacing;
        spacing.item_spacing = egui::vec2(6.0, 5.0);
        spacing.button_padding = egui::vec2(7.0, 3.0);
        spacing.interact_size.y = 22.0;
        spacing.slider_width = 104.0;
        spacing.window_margin = egui::Margin::same(14);

        let v = &mut style.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = WELL;
        v.faint_bg_color = Color32::from_rgb(38, 40, 46);
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(6);
        v.slider_trailing_fill = true;
        // Pure red, which it'd be, is hard to read on grey.
        v.error_fg_color = Color32::from_rgb(255, 122, 112);
        v.selection.bg_fill = SELECTED;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);

        let radius = CornerRadius::same(4);
        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        w.inactive.weak_bg_fill = Color32::from_rgb(46, 49, 56);
        w.inactive.bg_fill = Color32::from_rgb(58, 62, 71);
        w.hovered.weak_bg_fill = Color32::from_rgb(60, 64, 73);
        w.hovered.bg_fill = Color32::from_rgb(74, 79, 90);
        w.active.weak_bg_fill = Color32::from_rgb(70, 75, 86);
        w.active.bg_fill = Color32::from_rgb(84, 90, 102);
        for state in [
            &mut w.noninteractive,
            &mut w.inactive,
            &mut w.hovered,
            &mut w.active,
            &mut w.open,
        ] {
            state.corner_radius = radius;
        }
    });
}

/// A heading that starts a group of settings.
/// A colour picker for an opaque colour, keeping its alpha.
pub fn color_button(ui: &mut Ui, c: &mut mappie_doc::Color) -> egui::Response {
    let mut rgb = [c.r, c.g, c.b];
    let response = ui.color_edit_button_srgb(&mut rgb);
    if response.changed() {
        *c = mappie_doc::Color::rgba(rgb[0], rgb[1], rgb[2], c.a);
    }
    response
}

pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).size(12.5).strong());
    ui.add_space(1.0);
}

fn fold_id(title: &str) -> egui::Id {
    egui::Id::unique(("fold", title))
}

fn folds_changed_id() -> egui::Id {
    egui::Id::unique("folds changed")
}

/// Opens or closes the [`fold`] called `title`.
pub fn set_fold(ctx: &egui::Context, title: &str, open: bool) {
    let mut state = CollapsingState::load_with_default_open(ctx, fold_id(title), open);
    state.set_open(open);
    state.store(ctx);
}

/// The folds opened or closed by hand since this was last asked, and which
/// way each went.
pub fn take_fold_changes(ctx: &egui::Context) -> Vec<(String, bool)> {
    ctx.data_mut(|d| d.remove_temp(folds_changed_id()))
        .unwrap_or_default()
}

/// A group of settings that folds away under its title: click the title to
/// open or close it. `note` is shown faintly at the title's far end, to say
/// something about what's inside while it's closed. `title` names the fold,
/// so no two may share one.
pub fn fold(ui: &mut Ui, title: &str, note: &str, starts_open: bool, body: impl FnOnce(&mut Ui)) {
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), fold_id(title), starts_open);
    ui.add_space(2.0);
    let size = egui::vec2(ui.available_width(), 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::DisclosureTriangle, true, title));
    if response.clicked() {
        state.toggle(ui);
        let change = (title.to_owned(), state.is_open());
        ui.data_mut(|d| {
            d.get_temp_mut_or_default::<Vec<(String, bool)>>(folds_changed_id())
                .push(change);
        });
    }
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            WELL
        };
        ui.painter().rect_filled(rect, 3.0, fill);
        let mut arrow = response.clone();
        arrow.rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 12.0, rect.center().y),
            Vec2::splat(11.0),
        );
        egui::collapsing_header::paint_default_icon(ui, state.openness(ui.ctx()), &arrow);
        ui.painter().text(
            egui::pos2(rect.left() + 24.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            FontId::proportional(12.5),
            ui.visuals().strong_text_color(),
        );
        ui.painter().text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            note,
            FontId::proportional(11.5),
            ui.visuals().weak_text_color(),
        );
    }
    state.show_body_unindented(ui, |ui| {
        ui.add_space(2.0);
        body(ui);
        ui.add_space(6.0);
    });
}

/// Label-and-control rows whose columns line up with other panels'.
pub fn form<R>(ui: &mut Ui, id: &str, rows: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Grid::new(id)
        .num_columns(2)
        .min_col_width(LABEL_WIDTH)
        .show(ui, rows)
        .inner
}

/// A square button showing an icon, named `label` for assistive tools.
pub fn icon_button(ui: &mut Ui, glyph: &str, on: bool, enabled: bool, label: &str) -> Response {
    let button = egui::Button::selectable(on, RichText::new(glyph).size(17.0))
        .min_size(egui::vec2(28.0, 24.0));
    let response = ui.add_enabled(enabled, button);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, label));
    response
}

/// A tile in the tool rail: an icon over its name.
pub fn rail_button(ui: &mut Ui, size: Vec2, glyph: &str, name: &str, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
    let (fill, color) = if on {
        (SELECTED, Color32::WHITE)
    } else if response.hovered() {
        (ui.visuals().widgets.hovered.weak_bg_fill, Color32::WHITE)
    } else {
        (Color32::TRANSPARENT, TEXT)
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, fill);
    painter.text(
        rect.center() - egui::vec2(0.0, 7.0),
        egui::Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(21.0),
        color,
    );
    painter.text(
        rect.center() + egui::vec2(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        name,
        FontId::proportional(10.5),
        color,
    );
    response
}

/// A round dial for a compass bearing in degrees (0 = up, clockwise):
/// click or drag to point it, Shift to snap to 15°. A dot marks the
/// bearing and a tick marks up. Named `label` for assistive tools.
pub fn dial(ui: &mut Ui, bearing: &mut f32, label: &str) -> Response {
    let size = Vec2::splat(44.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, label));
    let center = rect.center();
    if let Some(pos) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        let d = pos - center;
        if d.length() > 2.0 {
            let mut b = d.x.atan2(-d.y).to_degrees().rem_euclid(360.0);
            if ui.input(|i| i.modifiers.shift) {
                b = ((b / 15.0).round() * 15.0).rem_euclid(360.0);
            } else {
                b = b.round().rem_euclid(360.0);
            }
            if b != *bearing {
                *bearing = b;
                response.mark_changed();
            }
        }
    }
    let visuals = ui.style().interact(&response);
    let radius = size.x * 0.5 - 1.0;
    let painter = ui.painter_at(rect.expand(1.0));
    painter.circle(center, radius, WELL, Stroke::new(1.0, LINE));
    // A tick for the top of the map.
    painter.line_segment(
        [
            center - egui::vec2(0.0, radius),
            center - egui::vec2(0.0, radius - 5.0),
        ],
        Stroke::new(1.5, TEXT),
    );
    let b = bearing.to_radians();
    let toward = egui::vec2(b.sin(), -b.cos());
    let dot = center + toward * (radius - 7.0);
    painter.line_segment([center, dot], Stroke::new(1.5, visuals.fg_stroke.color));
    painter.circle_filled(dot, 5.0, Color32::from_rgb(255, 200, 90));
    response
}
