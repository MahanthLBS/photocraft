//! Questions asked before a video layer's frames, or the timeline, would be lost: a merge that
//! keeps only the frame at the playhead, Delete Timeline, and a save to a format that keeps
//! neither the timeline nor the frames.
//!
//! Each is a `StandardPrompt` on the dialog host (`ui.inspect` shows it, `ui.dialog.confirm` and
//! `ui.dialog.cancel` answer it). Scripts running engine commands directly aren't asked: the merge
//! commands refuse unless told, and Delete Timeline can be undone.

use craft::ui::dialog::{PromptAnswer, PromptChoice, StandardPrompt};
use photocraft_doc::DocId;
use serde_json::{Value, json};

use super::alerts;
use crate::PhotocraftApp;

/// The preference that skips the Delete Timeline question.
const DELETE_PREF: &str = "timeline.delete.confirmation";

/// What the prompt asked about.
pub(crate) enum Question {
    /// Merge command `id` would keep only the current frame of some video layers of `doc`.
    Merge { id: String, params: Value, doc: DocId, active: Option<u64>, revision: u64 },
    /// Delete Timeline.
    Delete { doc: DocId },
    /// A save to `path`, which can't hold the timeline.
    Save { doc: DocId, path: String, choices: crate::FormatChoices },
}

/// Opens `prompt`; the reply says a question is waiting.
fn open(app: &mut PhotocraftApp, prompt: StandardPrompt) -> Result<Value, String> {
    let id = alerts::open_prompt(app, prompt).unwrap_or_else(|open| open);
    Ok(json!({"dialog": id.value().to_string(), "confirmationPending": true}))
}

/// A menu command, key or panel button that would lose frames: asks instead, and returns its
/// answer to the caller. `None` runs it.
pub fn intercept(app: &mut PhotocraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == "timeline.delete" {
        let doc = app.session.active().filter(|st| st.doc.timeline.is_some())?.doc.id;
        if alerts::dismissed(app, DELETE_PREF) {
            return None;
        }
        let prompt = StandardPrompt::custom(tl!("Delete the timeline? The video layers keep their frames. You can undo this.").to_owned())
            .title(tl!("Delete Timeline").to_owned())
            .button(PromptChoice::Proceed, tl!("Delete").to_owned())
            .button(PromptChoice::Cancel, tl!("Cancel").to_owned())
            .dont_show_again()
            .tag(Question::Delete { doc });
        return Some(open(app, prompt));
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
    let question = Question::Merge {
        id: id.to_owned(),
        params: params.clone(),
        doc: state.doc.id,
        active: state.active_layer.map(|l| l.0),
        revision: state.revision,
    };
    // Enter cancels: losing frames takes a click on Keep Current Frame Only.
    let prompt = StandardPrompt::custom(message)
        .title(tl!("PhotoCraft").to_owned())
        .button(PromptChoice::Alternate, tl!("Keep Current Frame Only").to_owned())
        .button(PromptChoice::Cancel, tl!("Cancel").to_owned())
        .default_choice(PromptChoice::Cancel)
        .tag(question);
    Some(open(app, prompt))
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
    let doc = state.doc.id;
    let name = crate::file_open::display_name(path);
    let message = crate::i18n::fmt(
        tl!("{name} can't hold the timeline. Saved there, each video layer would keep only its current frame, and the other frames and the paint on them would be lost."),
        &[("name", name.as_str())],
    );
    let prompt = StandardPrompt::custom(message)
        .title(tl!("Save").to_owned())
        .button(PromptChoice::Proceed, tl!("Save as .pcraft").to_owned())
        .button(PromptChoice::Alternate, tl!("Save a Flattened Copy").to_owned())
        .button(PromptChoice::Cancel, tl!("Cancel").to_owned())
        .tag(Question::Save { doc, path: path.to_owned(), choices });
    Some(open(app, prompt))
}

/// The `PROMPTS` entry. `false` for another family's answer.
pub(crate) fn answer(app: &mut PhotocraftApp, _ctx: &egui::Context, answer: &mut PromptAnswer) -> bool {
    let Some(question) = answer.take_tag::<Question>() else { return false };
    let result = match (question, answer.choice) {
        (Question::Merge { id, params, doc, active, revision }, PromptChoice::Alternate) => merge(app, &id, params, doc, active, revision),
        (Question::Delete { doc }, PromptChoice::Proceed) => {
            let deleted = app.with_document(doc, |app| app.run("timeline.delete", json!({})));
            app.ui.timeline.playing = false;
            if deleted.is_ok() && answer.skip {
                alerts::remember_skip_or(app, DELETE_PREF, tl!("Timeline deleted, but the preference could not be saved: {error}"));
            }
            deleted
        }
        (Question::Save { doc, path, .. }, PromptChoice::Proceed) => app.with_document(doc, |app| app.save_native_instead(&path)),
        (Question::Save { doc, path, choices }, PromptChoice::Alternate) => app.with_document(doc, |app| app.save_flattened_copy(path, choices)),
        _ => return true,
    };
    alerts::report(app, result);
    true
}

/// The merge, keeping only the current frame. Answered for what was selected when it was asked.
fn merge(app: &mut PhotocraftApp, id: &str, params: Value, doc: DocId, active: Option<u64>, revision: u64) -> Result<Value, String> {
    let state = app.session.active().filter(|st| st.doc.id == doc).ok_or(tl!("The document is closed"))?;
    if active != state.active_layer.map(|l| l.0) || revision != state.revision {
        return Err(tl!("The document or selected layers changed. Please try again.").into());
    }
    let mut params = params.as_object().cloned().unwrap_or_default();
    params.insert("videoLayers".into(), json!(photocraft_engine::video_merge::CURRENT_FRAME));
    app.run(id, Value::Object(params))
}

#[cfg(test)]
mod tests;
