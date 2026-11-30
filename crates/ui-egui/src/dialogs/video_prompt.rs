//! Questions asked before a video layer's frames, or the timeline, would be lost: a merge that
//! keeps only the frame at the playhead, Delete Timeline, and a save to a format that keeps
//! neither the timeline nor the frames.
//!
//! Each is an ordinary dialog in the UI state (`ui.inspect` shows it). `ui.dialog.set` with
//! `"choice"` and `ui.dialog.confirm` answer it; confirming a merge or a save without a choice does
//! what the default button does. Scripts running engine commands directly aren't asked: the merge
//! commands refuse unless told, and Delete Timeline can be undone.

use photocraft_doc::DocId;
use serde_json::{Map, Value, json};

use crate::PhotocraftApp;
use crate::state::DialogKind;
use crate::widgets::{ButtonRole, DialogButton};

const MARK: &str = "__video";
const MERGE: &str = "merge";
const DELETE: &str = "deleteTimeline";
const SAVE: &str = "save";
/// The preference that skips the Delete Timeline question.
const DELETE_PREF: &str = "timeline.delete.confirmation";

/// The answer of the button that isn't the default one.
pub const PROCEED: &str = "proceed";
/// Save a Flattened Copy.
pub const FLATTENED: &str = "flattened";

pub fn owns(fields: &Map<String, Value>) -> bool {
    fields.contains_key(MARK)
}

fn is(fields: &Map<String, Value>, kind: &str) -> bool {
    fields.get(MARK).and_then(Value::as_str) == Some(kind)
}

fn open(app: &mut PhotocraftApp, kind: &str, fields: Value) -> Result<Value, String> {
    // Asked already: a held key or a second click doesn't stack a copy.
    if let Some(d) = app.ui.dialogs.iter().find(|d| is(&d.fields, kind)) {
        return Ok(json!({"dialog": d.id, "confirmationPending": true}));
    }
    let mut fields = fields.as_object().cloned().unwrap_or_default();
    fields.insert(MARK.into(), json!(kind));
    let id = app.ui.open_dialog(DialogKind::Command, fields);
    Ok(json!({"dialog": id, "confirmationPending": true}))
}

/// A menu command, key or panel button that would lose frames: asks instead, and returns its
/// answer to the caller. `None` runs it.
pub fn intercept(app: &mut PhotocraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == "timeline.delete" {
        let skip = app.session.prefs().dialogs.get(DELETE_PREF).and_then(|v| v.get("skip")).and_then(Value::as_bool) == Some(true);
        let state = app.session.active().filter(|st| st.doc.timeline.is_some())?;
        if skip {
            return None;
        }
        let fields = json!({"__label": "Delete Timeline", "document": state.doc.id.0, "skip": false,
            "message": tl!("Delete the timeline? The video layers keep their frames. You can undo this.")});
        return Some(open(app, DELETE, fields));
    }
    let names = photocraft_engine::video_merge::at_risk(&app.session, id, params);
    let first = names.first()?;
    let state = app.session.active()?;
    let message = if names.len() == 1 {
        crate::i18n::fmt(tl!("This would keep only the current frame of the video layer “{name}”. Its other frames would be lost."), &[("name", first)])
    } else {
        crate::i18n::fmt(
            tl!("This would keep only the current frame of {count} video layers. Their other frames would be lost."),
            &[("count", &names.len().to_string())],
        )
    };
    let fields = json!({"__label": "PhotoCraft", "message": message, "command": id, "params": params, "document": state.doc.id.0,
        "active": state.active_layer.map(|l| l.0), "revision": state.revision});
    Some(open(app, MERGE, fields))
}

/// Whether a save to `path` would lose the document's timeline or video frames in a format that
/// is otherwise saved in place. An export to a flat format is a copy anyway.
pub(crate) fn loses_frames(doc: &photocraft_doc::Document, path: &str) -> bool {
    let layered = matches!(photocraft_engine::file_cmds::extension(path).as_deref(), Some("psd" | "psb" | "psdt" | "tif" | "tiff" | "ora"));
    layered && doc.has_animation()
}

/// A save by the user to `path` that would lose the timeline: asks where to save instead.
pub(crate) fn intercept_save(app: &mut PhotocraftApp, path: &str, choices: crate::FormatChoices) -> Option<Result<Value, String>> {
    let state = app.session.active()?;
    if !loses_frames(&state.doc, path) || app.flattening_save {
        return None;
    }
    let name = crate::file_open::display_name(path);
    let message = crate::i18n::fmt(
        tl!("{name} can't hold the timeline. Saved there, each video layer would keep only its current frame, and the other frames and the paint on them would be lost."),
        &[("name", name.as_str())],
    );
    let mut fields = json!({"__label": "Save", "message": message, "document": state.doc.id.0, "path": path});
    choices.record(&mut fields);
    Some(open(app, SAVE, fields))
}

/// The prompt's body: the question, with a caution mark.
pub fn body(ui: &mut egui::Ui, f: &mut Map<String, Value>) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let text = f.get("message").and_then(Value::as_str).unwrap_or_default().to_string();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (r, _) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::hover());
        crate::icons::paint(ui, r, "triangle-alert", 30.0, t.warning);
        ui.add(egui::Label::new(egui::RichText::new(text).color(t.text).size(13.0)).wrap());
    });
    if is(f, DELETE) {
        ui.add_space(8.0);
        let mut skip = f.get("skip").and_then(Value::as_bool).unwrap_or(false);
        ui.checkbox(&mut skip, tl!("Don't show again"));
        f.insert("skip".into(), json!(skip));
    }
}

/// The prompt's buttons: which one was hit, with its choice stored in the fields.
pub fn buttons(ui: &mut egui::Ui, f: &mut Map<String, Value>) -> Option<ButtonRole> {
    let cancel = DialogButton::new(ButtonRole::Cancel, tl!("Cancel"), 84.0);
    if is(f, MERGE) {
        // Cancel is the default: Enter must not throw frames away.
        let keep = DialogButton::new(ButtonRole::Default, tl!("Cancel"), 84.0);
        let merge = DialogButton::new(ButtonRole::Alternate, tl!("Keep Current Frame Only"), 170.0);
        let hit = crate::widgets::dialog_buttons(ui, &[keep, merge]);
        if hit == Some(ButtonRole::Alternate) {
            f.insert("choice".into(), json!(PROCEED));
        }
        return hit;
    }
    if is(f, SAVE) {
        let native = DialogButton::new(ButtonRole::Default, tl!("Save as .pcraft"), 130.0);
        let copy = DialogButton::new(ButtonRole::Alternate, tl!("Save a Flattened Copy"), 160.0);
        let hit = crate::widgets::dialog_buttons(ui, &[native, cancel, copy]);
        if hit == Some(ButtonRole::Alternate) {
            f.insert("choice".into(), json!(FLATTENED));
        }
        return hit;
    }
    crate::widgets::dialog_buttons(ui, &[DialogButton::new(ButtonRole::Default, tl!("Delete"), 84.0), cancel])
}

/// The prompt's answer.
pub fn confirm(app: &mut PhotocraftApp, f: &Map<String, Value>) -> Result<Value, String> {
    let doc = f.get("document").and_then(Value::as_u64).map(DocId).ok_or(tl!("The document is closed"))?;
    let choice = f.get("choice").and_then(Value::as_str);
    if is(f, MERGE) {
        if choice != Some(PROCEED) {
            return Ok(json!({"cancelled": true}));
        }
        let state = app.session.active().filter(|st| st.doc.id == doc).ok_or(tl!("The document is closed"))?;
        // Answered for what was selected then.
        if f.get("active").and_then(Value::as_u64) != state.active_layer.map(|l| l.0) || f.get("revision").and_then(Value::as_u64) != Some(state.revision) {
            return Err(tl!("The document or selected layers changed. Please try again.").into());
        }
        let id = f.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
        let mut params = f.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
        params.insert("videoLayers".into(), json!(photocraft_engine::video_merge::CURRENT_FRAME));
        return app.run(&id, Value::Object(params));
    }
    if is(f, SAVE) {
        let path = f.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
        let choices = crate::FormatChoices::from_step(&Value::Object(f.clone()), "file.save")?;
        return app.with_document(doc, |app| if choice == Some(FLATTENED) { app.save_flattened_copy(path, choices) } else { app.save_native_instead(&path) });
    }
    let reply = app.with_document(doc, |app| app.run("timeline.delete", json!({})))?;
    app.ui.timeline.playing = false;
    if f.get("skip").and_then(Value::as_bool) == Some(true) {
        app.session.edit_prefs(|prefs| {
            prefs.dialogs.insert(DELETE_PREF.into(), json!({"skip": true}));
        });
        if let Err(error) = crate::prefs_ui::save_preferences(app) {
            app.ui.status = error;
            app.ui.status_error = true;
        }
    }
    Ok(reply)
}

#[cfg(test)]
mod tests;
