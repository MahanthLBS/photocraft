use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::dialog::DialogId;
use serde_json::{Value, json};

use super::*;
use crate::dialogs::testing;

/// A white document with a 4-frame video layer, active.
fn app() -> (Box<PhotocraftApp>, u64) {
    let mut s = photocraft_engine::Session::new();
    s.execute("file.new", json!({"width": 32, "height": 32, "background": "white"})).unwrap();
    s.execute("timeline.create", json!({"duration": 4, "fps": 24.0})).unwrap();
    let id = s.execute("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
    (PhotocraftApp::new(s, crate::Services::default()), id)
}

fn invoke(app: &mut PhotocraftApp, id: &str) -> Result<Value, String> {
    let ctx = app.ctx().clone();
    crate::menus::invoke(app, &ctx, id, json!({}))
}

fn asked(app: &PhotocraftApp) -> bool {
    alerts::prompt_tagged::<Question>(app).is_some()
}

fn frames(app: &PhotocraftApp, id: u64) -> Option<usize> {
    app.session.active().unwrap().doc.layer(photocraft_doc::LayerId(id))?.video.as_ref().map(photocraft_doc::VideoData::len)
}

fn past(app: &PhotocraftApp) -> usize {
    app.session.active().unwrap().history.past_len()
}

/// The open question, after a pass has shown it: a dialog is answered once it has been shown.
fn question(app: &mut PhotocraftApp) -> DialogId {
    let id = alerts::prompt_tagged::<Question>(app).expect("a question is open");
    testing::show(app);
    id
}

/// Answers the question `id` with `choice` ("proceed", "alternate" or "cancel").
fn choose(app: &mut PhotocraftApp, id: DialogId, choice: &str) {
    let ctx = app.ctx().clone();
    app.framework.dialogs.set_json_field(&ctx, id, "choice", json!(choice)).unwrap();
    testing::confirm(app, id).unwrap();
}

/// Enter on the merge question, a confirm that picks nothing, cancels. Asked again while it is
/// open, the same question stays; Keep Current Frame Only merges in one step.
#[test]
fn a_merge_that_drops_frames_asks_and_cancel_is_the_default() {
    for cmd in ["layer.mergeLayers", "layer.mergeDown", "layer.mergeVisible", "layer.flattenImage"] {
        let (mut app, id) = app();
        let steps = past(&app);
        let first = invoke(&mut app, cmd).unwrap()["dialog"].clone();
        assert_eq!(invoke(&mut app, cmd).unwrap()["dialog"], first, "{cmd}: asked once");
        let dialog = question(&mut app);
        testing::confirm(&mut app, dialog).unwrap();
        assert_eq!((frames(&app, id), past(&app), asked(&app)), (Some(4), steps, false), "{cmd}: Enter cancels");
        invoke(&mut app, cmd).unwrap();
        let dialog = question(&mut app);
        choose(&mut app, dialog, "alternate");
        assert_eq!(past(&app), steps + 1, "{cmd}");
        assert!(app.session.active().unwrap().doc.layers.iter().all(|l| l.video.is_none()), "{cmd}");
    }
}

/// An answer given after the layers changed merges nothing.
#[test]
fn a_stale_merge_answer_is_refused() {
    let (mut app, id) = app();
    invoke(&mut app, "layer.mergeDown").unwrap();
    let dialog = question(&mut app);
    app.session.execute("layer.new.layer", json!({})).unwrap();
    choose(&mut app, dialog, "alternate");
    assert_eq!(frames(&app, id), Some(4));
}

/// Cancel keeps the timeline; Delete with Don't show again deletes it as one undoable step, and
/// the next Delete Timeline doesn't ask.
#[test]
fn delete_timeline_asks_can_be_undone_and_remembers_not_to_ask() {
    let (mut app, _) = app();
    let duration = |app: &PhotocraftApp| app.session.active().unwrap().doc.timeline.as_ref().map(|t| t.duration);
    invoke(&mut app, "timeline.delete").unwrap();
    let dialog = question(&mut app);
    testing::cancel(&mut app, dialog).unwrap();
    assert_eq!(duration(&app), Some(4), "cancelled");
    invoke(&mut app, "timeline.delete").unwrap();
    let dialog = question(&mut app);
    let ctx = app.ctx().clone();
    app.framework.dialogs.set_json_field(&ctx, dialog, "skip", json!(true)).unwrap();
    choose(&mut app, dialog, "proceed");
    assert_eq!(duration(&app), None);
    app.session.undo();
    assert_eq!(duration(&app), Some(4));
    invoke(&mut app, "timeline.delete").unwrap();
    assert!(!asked(&app) && duration(&app).is_none(), "not asked again");
}

type Written = Rc<RefCell<Vec<String>>>;

/// The app with its document saved to `/work/shot_v001.psd` and changed since, recording the paths it writes.
fn saved_psd() -> (Box<PhotocraftApp>, u64, Written) {
    let (mut app, id) = app();
    let written: Written = Rc::default();
    app.services.export = Some(Box::new(|_, _, _| Ok((vec![1], Vec::new()))));
    let sink = written.clone();
    app.services.write = Some(Box::new(move |path, _| {
        sink.borrow_mut().push(path.to_string());
        Ok(())
    }));
    app.session.saved_to("/work/shot_v001.psd".into());
    app.session.execute("layer.new.layer", json!({})).unwrap();
    (app, id, written)
}

/// File › Save (`command` "file.save") or Save As to the PSD: it asks first.
fn save_psd(app: &mut PhotocraftApp, command: &str) -> DialogId {
    let r = if command == "file.save" { invoke(app, command) } else { app.save_as(Some("/work/shot_v001.psd".into())) };
    assert_eq!(r.unwrap()["confirmationPending"], true, "{command} asks");
    question(app)
}

fn path_and_dirty(app: &PhotocraftApp) -> (Option<String>, bool) {
    let st = app.session.active().unwrap();
    (st.path.clone(), st.is_dirty())
}

/// Saving a document with a timeline as PSD: nothing is written before the answer and Cancel
/// writes nothing; Save as .pcraft (Enter) writes the .pcraft beside it and the tab follows; a
/// flattened copy writes the PSD and leaves the document dirty where it was. Without a timeline
/// nothing asks.
#[test]
fn a_psd_save_of_a_timeline_asks_first() {
    for command in ["file.save", "file.saveAs"] {
        let (mut app, _, written) = saved_psd();
        let dialog = save_psd(&mut app, command);
        assert!(written.borrow().is_empty(), "{command}: nothing before the answer");
        testing::cancel(&mut app, dialog).unwrap();
        assert!(written.borrow().is_empty() && app.session.active().unwrap().is_dirty(), "{command}: Cancel writes nothing");
        let dialog = save_psd(&mut app, command);
        testing::confirm(&mut app, dialog).unwrap();
        assert_eq!(*written.borrow(), ["/work/shot_v001.pcraft"], "{command}");
        assert_eq!(path_and_dirty(&app), (Some("/work/shot_v001.pcraft".to_string()), false), "{command}: the tab follows");

        let (mut app, layer, written) = saved_psd();
        let dialog = save_psd(&mut app, command);
        choose(&mut app, dialog, "alternate");
        assert_eq!(*written.borrow(), ["/work/shot_v001.psd"], "{command}");
        assert_eq!(path_and_dirty(&app), (Some("/work/shot_v001.psd".to_string()), true), "{command}: a copy");
        assert_eq!(frames(&app, layer), Some(4));
    }
    let (mut app, id, written) = saved_psd();
    app.session.execute("timeline.delete", json!({})).unwrap();
    app.session.execute("layer.delete", json!({"layer": id})).unwrap();
    invoke(&mut app, "file.save").unwrap();
    assert!(!asked(&app) && !app.session.active().unwrap().is_dirty());
    assert_eq!(*written.borrow(), ["/work/shot_v001.psd"]);
}

/// Save as .pcraft doesn't replace another file of that name: the save dialog asks for one.
#[test]
fn save_as_pcraft_does_not_overwrite_another_file() {
    let (mut app, _) = app();
    let written: Written = Rc::default();
    let sink = written.clone();
    app.services.write = Some(Box::new(move |path, _| {
        sink.borrow_mut().push(path.to_string());
        Ok(())
    }));
    app.services.file_stamp = Some(Box::new(|p| p.ends_with(".pcraft").then_some(crate::FileStamp { len: 1, modified: None })));
    app.session.saved_to("/work/shot.psd".into());
    invoke(&mut app, "file.save").unwrap();
    let dialog = question(&mut app);
    let _ = testing::confirm(&mut app, dialog);
    assert!(written.borrow().is_empty(), "the save dialog asks for a name");
}

#[test]
fn a_merge_that_drops_frames_asks() {
    for cmd in ["layer.mergeLayers", "layer.mergeDown", "layer.mergeVisible", "layer.flattenImage"] {
        let (mut app, id) = app();
        let steps = app.session.active().unwrap().history.past_len();
        let r = invoke(&mut app, cmd).unwrap();
        assert_eq!(r["confirmationPending"], true, "{cmd}");
        assert!(asked(&app), "{cmd}");
        assert_eq!((frames(&app, id), app.session.active().unwrap().history.past_len()), (Some(4), steps), "{cmd}: nothing done yet");
    }
}

#[test]
fn the_merge_runs_only_for_what_it_was_asked_about() {
    let (mut app, id) = app();
    let (doc, active, revision) = {
        let st = app.session.active().unwrap();
        (st.doc.id, st.active_layer.map(|l| l.0), st.revision)
    };
    assert!(merge(&mut app, "layer.flattenImage", json!({}), doc, active, revision + 1).is_err(), "the document changed since");
    assert_eq!(frames(&app, id), Some(4));
    merge(&mut app, "layer.flattenImage", json!({}), doc, active, revision).unwrap();
    assert!(app.session.active().unwrap().doc.layers.iter().all(|l| l.video.is_none()));
}

#[test]
fn a_patch_merges_onto_the_plate_without_a_question() {
    let (mut app, id) = app();
    app.session.execute("timeline.setFrame", json!({"frame": 2})).unwrap();
    app.session.execute("layer.new.layer", json!({})).unwrap();
    app.session.execute("edit.fill", json!({"color": "#ff0000"})).unwrap();
    invoke(&mut app, "layer.mergeLayers").unwrap();
    assert!(!asked(&app));
    assert_eq!(frames(&app, id), Some(4));
}

#[test]
fn delete_timeline_asks_and_a_psd_save_offers_pcraft() {
    let (mut app, _) = app();
    invoke(&mut app, "timeline.delete").unwrap();
    assert!(asked(&app));
    assert!(app.session.active().unwrap().doc.timeline.is_some(), "not deleted yet");
    assert!(loses_frames(&app.session.active().unwrap().doc, "/a/b.psd") && !loses_frames(&app.session.active().unwrap().doc, "/a/b.pcraft"));
}
