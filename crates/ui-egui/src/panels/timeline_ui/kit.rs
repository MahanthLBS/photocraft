//! The controls the Timeline panel places between what it draws itself.

use craft::behavior::IconId;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{Props as _, Show as _, clicked};
use egui::{Color32, Painter, Rect, Stroke, pos2, vec2};

/// An icon button named `tip`, shown on while `on`; whether it was clicked.
pub(super) fn icon(ui: &mut egui::Ui, name: &'static str, on: bool, tip: &str) -> bool {
    clicked(&IconButton::new(IconId::new(name)).label(tip.to_owned()).tooltip(tip.to_owned()).selected(on).show(ui))
}

/// A push button; whether it was clicked.
pub(super) fn button(ui: &mut egui::Ui, label: &str) -> bool {
    clicked(&Button::new(label.to_owned()).show(ui))
}

/// A dropdown of `options` (a value and its English label); whether another was picked.
pub(super) fn dropdown<T: Copy + PartialEq>(ui: &mut egui::Ui, id: &str, name: &str, value: &mut T, options: &[(T, &'static str)], width: f32) -> bool {
    let before = *value;
    let shown = options.iter().find(|(v, _)| *v == before).map_or("", |(_, label)| tl!(*label));
    let combo = egui::ComboBox::from_id_salt(id).width(width).selected_text(shown).show_ui(ui, |ui| {
        for (v, label) in options {
            ui.selectable_value(value, *v, tl!(*label));
        }
    });
    combo.response.on_hover_text(name.to_owned());
    *value != before
}

/// The eye of a track's layer, struck through while it is hidden.
pub(super) fn eye(painter: &Painter, rect: Rect, open: bool, color: Color32) {
    let c = rect.center();
    let stroke = Stroke::new(1.2, color);
    let (w, h) = (7.0, 4.0);
    let arc = |up: f32| -> Vec<egui::Pos2> {
        (0..=12u8)
            .map(|k| {
                let x = f32::from(k) / 6.0 - 1.0;
                pos2(c.x + x * w, c.y - up * h * (1.0 - x * x))
            })
            .collect()
    };
    painter.add(egui::Shape::line(arc(1.0), stroke));
    painter.add(egui::Shape::line(arc(-1.0), stroke));
    if open {
        painter.circle_filled(c, 2.0, color);
    } else {
        painter.line_segment([c - vec2(w, h), c + vec2(w, h)], stroke);
    }
}
