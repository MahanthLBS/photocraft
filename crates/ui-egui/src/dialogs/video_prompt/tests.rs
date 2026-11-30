use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};

use super::*;

/// A white document with a 4-frame video layer, active.
fn app() -> (PhotocraftApp, u64) {
    let mut s = photocraft_engine::Session::new();
    s.execute("file.new", json!({"width": 32, "height": 32, "background": "white"})).unwrap();
    s.execute("timeline.create", json!({"duration": 4, "fps": 24.0})).unwrap();
    let id = s.execute("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
    (PhotocraftApp::new(s, crate::Services::default()), id)
}

fn invoke(app: &mut PhotocraftApp, id: &str) -> Result<Value, String> {
    crate::menus::invoke(app, &egui::Context::default(), id, json!({}))
}

fn frames(app: &PhotocraftApp, id: u64) -> Option<usize> {
    app.session.active().unwrap().doc.layer(photocraft_doc::LayerId(id))?.video.as_ref().map(photocraft_doc::VideoData::len)
}

fn answer(app: &mut PhotocraftApp, dialog: u64, choice: Option<&str>) -> Result<Value, String> {
    if let Some(c) = choice {
        app.ui.dialog_mut(dialog).unwrap().fields.insert("choice".into(), json!(c));
    }
    crate::dialogs::confirm(app, dialog)
}

#[test]
fn a_merge_that_drops_frames_asks_and_cancel_is_the_default() {
    for cmd in ["layer.mergeLayers", "layer.mergeDown", "layer.mergeVisible", "layer.flattenImage"] {
        let (mut app, id) = app();
        let steps = app.session.active().unwrap().history.past_len();
        let dialog = invoke(&mut app, cmd).unwrap()["dialog"].as_u64().unwrap_or_else(|| panic!("{cmd} asks"));
        assert!(app.ui.dialogs[0].fields["message"].as_str().unwrap().contains("current frame"), "{cmd}");
        assert_eq!(invoke(&mut app, cmd).ok().map(|r| r["dialog"].as_u64()), Some(Some(dialog)), "{cmd}: asked once");
        // Enter, or a confirm without a choice, cancels.
        answer(&mut app, dialog, None).unwrap();
        assert_eq!((frames(&app, id), app.session.active().unwrap().history.past_len(), app.ui.dialogs.len()), (Some(4), steps, 0), "{cmd}");
        let dialog = invoke(&mut app, cmd).unwrap()["dialog"].as_u64().unwrap();
        answer(&mut app, dialog, Some(PROCEED)).unwrap();
        assert_eq!(app.session.active().unwrap().history.past_len(), steps + 1, "{cmd}");
        assert!(app.session.active().unwrap().doc.layers.iter().all(|l| l.video.is_none()), "{cmd}");
    }
}

#[test]
fn a_patch_merges_onto_the_plate_without_a_question() {
    let (mut app, id) = app();
    app.session.execute("timeline.setFrame", json!({"frame": 2})).unwrap();
    app.session.execute("layer.new.layer", json!({})).unwrap();
    app.session.execute("edit.fill", json!({"color": "#ff0000"})).unwrap();
    invoke(&mut app, "layer.mergeLayers").unwrap();
    assert!(app.ui.dialogs.is_empty());
    assert_eq!(frames(&app, id), Some(4));
}

#[test]
fn a_stale_merge_answer_is_refused() {
    let (mut app, id) = app();
    let dialog = invoke(&mut app, "layer.mergeDown").unwrap()["dialog"].as_u64().unwrap();
    app.session.execute("layer.new.layer", json!({})).unwrap();
    assert!(answer(&mut app, dialog, Some(PROCEED)).is_err());
    assert_eq!(frames(&app, id), Some(4));
}

#[test]
fn delete_timeline_asks_can_be_undone_and_remembers_not_to_ask() {
    let (mut app, _) = app();
    let dialog = invoke(&mut app, "timeline.delete").unwrap()["dialog"].as_u64().unwrap();
    assert!(app.session.active().unwrap().doc.timeline.is_some());
    app.ui.close_dialog(dialog);
    assert!(app.session.active().unwrap().doc.timeline.is_some(), "cancelled");
    let dialog = invoke(&mut app, "timeline.delete").unwrap()["dialog"].as_u64().unwrap();
    app.ui.dialog_mut(dialog).unwrap().fields.insert("skip".into(), json!(true));
    answer(&mut app, dialog, None).unwrap();
    assert!(app.session.active().unwrap().doc.timeline.is_none());
    app.session.undo();
    assert_eq!(app.session.active().unwrap().doc.timeline.as_ref().unwrap().duration, 4);
    invoke(&mut app, "timeline.delete").unwrap();
    assert!(app.ui.dialogs.is_empty() && app.session.active().unwrap().doc.timeline.is_none(), "not asked again");
}

/// Saving a document with a timeline as PSD: .pcraft by default, a flattened copy on request,
/// and neither marks a lossy save clean.
#[test]
fn a_psd_save_of_a_timeline_asks_first() {
    type Written = Rc<RefCell<Vec<(String, usize)>>>;
    let setup = || -> (PhotocraftApp, u64, Written) {
        let (mut app, id) = app();
        let written: Written = Rc::default();
        app.services.export = Some(Box::new(|doc, path, _| {
            photocraft_io::export(doc, path, &photocraft_io::ExportOptions::default()).map(|r| (r.bytes, r.warnings)).map_err(|e| e.to_string())
        }));
        let sink = written.clone();
        app.services.write = Some(Box::new(move |path, bytes| {
            sink.borrow_mut().push((path.to_string(), bytes.len()));
            Ok(())
        }));
        app.session.active_mut().unwrap().saved_to("/work/shot_v001.psd".into());
        app.session.execute("layer.new.layer", json!({})).unwrap();
        (app, id, written)
    };
    let names = |w: &Written| w.borrow().iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    for id in ["file.save", "file.saveAs"] {
        let save = |app: &mut PhotocraftApp| {
            if id == "file.save" { invoke(app, id) } else { app.save_as(Some("/work/shot_v001.psd".into())) }.unwrap()["dialog"].as_u64().expect("asks")
        };
        // Nothing is written before the answer; Cancel writes nothing.
        let (mut app, _, written) = setup();
        let dialog = save(&mut app);
        app.ui.close_dialog(dialog);
        assert!(names(&written).is_empty() && app.session.active().unwrap().is_dirty(), "{id}");
        // The default: .pcraft, and the tab follows.
        let dialog = save(&mut app);
        answer(&mut app, dialog, None).unwrap();
        let st = app.session.active().unwrap();
        assert_eq!((names(&written), st.path.as_deref(), st.is_dirty()), (vec!["/work/shot_v001.pcraft".to_string()], Some("/work/shot_v001.pcraft"), false), "{id}");
        // A flattened copy leaves the document dirty and where it was.
        let (mut app, layer, written) = setup();
        let dialog = save(&mut app);
        answer(&mut app, dialog, Some(FLATTENED)).unwrap();
        let st = app.session.active().unwrap();
        assert_eq!((names(&written), st.path.as_deref(), st.is_dirty()), (vec!["/work/shot_v001.psd".to_string()], Some("/work/shot_v001.psd"), true), "{id}");
        assert_eq!(frames(&app, layer), Some(4));
    }
    // Without a timeline nothing asks.
    let (mut app, id, written) = setup();
    app.session.execute("timeline.delete", json!({})).unwrap();
    app.session.execute("layer.delete", json!({"layer": id})).unwrap();
    invoke(&mut app, "file.save").unwrap();
    assert!(app.ui.dialogs.is_empty() && !app.session.active().unwrap().is_dirty());
    assert_eq!(names(&written), ["/work/shot_v001.psd"]);
}

/// An existing .pcraft isn't replaced without asking for its name.
#[test]
fn save_as_pcraft_does_not_overwrite_another_file() {
    let (mut app, _) = app();
    let written: Rc<RefCell<Vec<String>>> = Rc::default();
    let sink = written.clone();
    app.services.write = Some(Box::new(move |path, _| {
        sink.borrow_mut().push(path.to_string());
        Ok(())
    }));
    app.services.file_stamp = Some(Box::new(|p| p.ends_with(".pcraft").then_some(crate::FileStamp { len: 1, modified: None })));
    app.session.active_mut().unwrap().saved_to("/work/shot.psd".into());
    let dialog = invoke(&mut app, "file.save").unwrap()["dialog"].as_u64().unwrap();
    let _ = answer(&mut app, dialog, None);
    assert!(written.borrow().is_empty(), "the save dialog asks for a name");
}
