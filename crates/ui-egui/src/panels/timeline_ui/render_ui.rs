//! Render Video…: the settings File › Export › Render Video… and the Timeline's Render button ask
//! for before the output folder. The last ones used are remembered in the preferences.

use egui::vec2;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{RenderFormat, RenderRange, kit, report};
use crate::PhotocraftApp;

/// The preferences key the last settings are kept under.
const PREF: &str = "file.export.renderVideo";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RenderSettings {
    /// File name pattern: `<name>` is the document's, `####` the frame number.
    pub name: String,
    pub digits: u32,
    /// Count the files from `starting` instead of using the frames' own numbers.
    pub renumber: bool,
    pub starting: i64,
    pub range: RenderRange,
    /// The custom range, as frame numbers.
    pub from: i64,
    pub to: i64,
    pub format: RenderFormat,
    /// PNG: 8 or 16 bits per channel.
    pub png_depth: u32,
    /// OpenEXR: 16 (half) or 32 (float).
    pub exr_depth: u32,
    pub exr_compression: String,
    /// JPEG quality, 1-100.
    pub quality: u32,
    pub alpha: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        RenderSettings {
            name: "<name>.####".into(),
            digits: 4,
            renumber: false,
            starting: 1001,
            range: RenderRange::WorkArea,
            from: 0,
            to: 0,
            format: RenderFormat::Png,
            png_depth: 8,
            exr_depth: 16,
            exr_compression: "zip".into(),
            quality: 90,
            alpha: true,
        }
    }
}

const COMPRESSIONS: [(&str, &str); 5] = [("none", "None"), ("rle", "RLE"), ("zips", "ZIP (1 line)"), ("zip", "ZIP (16 lines)"), ("piz", "PIZ")];

impl RenderSettings {
    /// The Alpha box as `file.export.renderVideo`'s `alpha`: the frames keep their transparency, or not.
    fn alpha_param(&self) -> &'static str {
        if self.alpha { "straight" } else { "none" }
    }

    /// The params of `file.export.renderVideo`, without the folder.
    pub fn params(&self) -> Value {
        let mut p = Map::new();
        p.insert("format".into(), json!(self.format.ext()));
        p.insert("name".into(), json!(self.name));
        p.insert("digits".into(), json!(self.digits.clamp(1, 10)));
        if self.renumber {
            p.insert("startingNumber".into(), json!(self.starting));
        }
        match self.range {
            RenderRange::Custom => {
                p.insert("from".into(), json!(self.from));
                p.insert("to".into(), json!(self.to));
            }
            range => {
                p.insert("range".into(), json!(range.param()));
            }
        }
        match self.format {
            RenderFormat::Png => {
                p.insert("depth".into(), json!(self.png_depth));
                p.insert("alpha".into(), json!(self.alpha_param()));
            }
            RenderFormat::Exr => {
                p.insert("depth".into(), json!(self.exr_depth));
                p.insert("exrCompression".into(), json!(self.exr_compression));
                p.insert("alpha".into(), json!(self.alpha_param()));
            }
            RenderFormat::Jpg => {
                p.insert("quality".into(), json!(self.quality.clamp(1, 100)));
            }
        }
        Value::Object(p)
    }
}

/// Opens the settings with the last ones used; the format and range start as the panel's own.
pub fn open(app: &mut PhotocraftApp) -> Result<Value, String> {
    let doc = app.session.active().ok_or("no document")?.doc.clone();
    let mut s: RenderSettings = app.session.prefs().dialogs.get(PREF).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    if let Some(t) = &doc.timeline {
        let (first, last) = (t.number(0), t.number(t.duration.saturating_sub(1)));
        // A range or a first number remembered from another plate doesn't fit this one.
        if s.from < first || s.to > last || s.from > s.to {
            (s.from, s.to) = (first, last);
        }
        if !s.renumber {
            s.starting = first;
        }
    }
    s.format = app.ui.timeline.render_format;
    s.range = app.ui.timeline.render_range;
    app.ui.timeline.render = Some(s);
    Ok(json!({"renderSettings": true}))
}

/// The settings window.
pub fn window(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let Some(mut s) = app.ui.timeline.render.clone() else { return };
    let timeline = app.session.active().and_then(|d| d.doc.timeline.clone());
    let name = app.session.active().map(|d| d.doc.name.rsplit_once('.').map_or(d.doc.name.clone(), |(a, _)| a.to_string())).unwrap_or_default();
    let (mut ok, mut cancel) = (false, app.session.active().is_none());
    egui::Window::new(tl!("Render Video")).id(egui::Id::unique("timeline-render")).collapsible(false).resizable(false).show(ctx, |ui| {
        egui::Grid::new("timeline-render-grid").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            ui.label(tl!("Name"));
            ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(240.0)).on_hover_text(tl!("<name> is the document's name, #### the frame number"));
            ui.end_row();
            ui.label(tl!("Digits"));
            ui.add(egui::DragValue::new(&mut s.digits).range(1..=10));
            ui.end_row();
            ui.checkbox(&mut s.renumber, tl!("Starting #"));
            ui.add_enabled(s.renumber, egui::DragValue::new(&mut s.starting).speed(0.25));
            ui.end_row();
            ui.label(tl!("Range"));
            ui.horizontal(|ui| {
                kit::dropdown(ui, "timeline-render-settings-range", tl!("Range"), &mut s.range, &RenderRange::OPTIONS, 110.0);
                if s.range == RenderRange::Custom {
                    let bounds = timeline.as_ref().map_or((0, 0), |t| (t.number(0), t.number(t.duration.saturating_sub(1))));
                    ui.add(egui::DragValue::new(&mut s.from).range(bounds.0..=bounds.1).speed(0.25));
                    ui.label("–");
                    ui.add(egui::DragValue::new(&mut s.to).range(bounds.0..=bounds.1).speed(0.25));
                } else if let Some(t) = &timeline {
                    let r = if s.range == RenderRange::All { 0..t.duration.max(1) } else { t.work_frames() };
                    ui.weak(format!("{}–{}", t.number(r.start), t.number(r.end - 1)));
                }
            });
            ui.end_row();
            ui.label(tl!("Format"));
            kit::dropdown(ui, "timeline-render-settings-format", tl!("Format"), &mut s.format, &RenderFormat::OPTIONS, 110.0);
            ui.end_row();
            match s.format {
                RenderFormat::Png => {
                    ui.label(tl!("Depth"));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut s.png_depth, 8, tl!("8-bit"));
                        ui.radio_value(&mut s.png_depth, 16, tl!("16-bit"));
                    });
                    ui.end_row();
                }
                RenderFormat::Exr => {
                    ui.label(tl!("Depth"));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut s.exr_depth, 16, tl!("Half float"));
                        ui.radio_value(&mut s.exr_depth, 32, tl!("Float"));
                    });
                    ui.end_row();
                    ui.label(tl!("Compression"));
                    let mut c = COMPRESSIONS.iter().find(|(id, _)| *id == s.exr_compression).map_or("zip", |(id, _)| *id);
                    if kit::dropdown(ui, "timeline-render-settings-exr", tl!("Compression"), &mut c, &COMPRESSIONS, 140.0) {
                        s.exr_compression = c.into();
                    }
                    ui.end_row();
                }
                RenderFormat::Jpg => {
                    ui.label(tl!("Quality"));
                    ui.add(egui::DragValue::new(&mut s.quality).range(1..=100));
                    ui.end_row();
                }
            }
            if s.format != RenderFormat::Jpg {
                ui.label("");
                ui.checkbox(&mut s.alpha, tl!("Alpha"));
                ui.end_row();
            }
        });
        let first = match (&timeline, s.renumber, s.range) {
            (_, true, _) => s.starting,
            (Some(_), _, RenderRange::Custom) => s.from,
            (Some(t), _, RenderRange::All) => t.number(0),
            (Some(t), _, RenderRange::WorkArea) => t.number(t.work_frames().start),
            (None, ..) => 0,
        };
        let digits = s.digits.clamp(1, 10) as usize;
        let shown = s.name.replace("<name>", &name);
        let head = shown.trim_end_matches('#');
        let head = if head.len() == shown.len() { format!("{head}_") } else { head.to_string() };
        ui.weak(format!("{head}{first:0digits$}.{}", s.format.ext()));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ok = kit::button(ui, tl!("Render…"));
            cancel |= kit::button(ui, tl!("Cancel"));
        });
    });
    app.ui.timeline.render_format = s.format;
    app.ui.timeline.render_range = s.range;
    if ok {
        app.ui.timeline.render = None;
        render(app, ctx, &s);
    } else {
        app.ui.timeline.render = (!cancel).then_some(s);
    }
}

/// Remembers the settings and asks for the folder; nothing is written if that is cancelled.
pub fn render(app: &mut PhotocraftApp, ctx: &egui::Context, s: &RenderSettings) {
    app.session.edit_prefs(|prefs| {
        prefs.dialogs.insert(PREF.into(), serde_json::to_value(s).unwrap_or_default());
    });
    // Not remembering them is no reason not to render.
    let _ = crate::prefs_ui::save_preferences(app);
    if let Err(e) = crate::menus::invoke(app, ctx, "file.export.renderVideo", s.params()) {
        report(app, e);
    }
}
