//! A file reopens on the layers that were selected when it was saved, not on its top layer (after
//! a publish that is a group, which the brush refuses). The selection is not an edit: it neither
//! marks the document modified nor enters its history.

use photocraft_doc::LayerId;
use photocraft_engine::{Session, file_cmds};
use serde_json::{Value, json};

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// Background, "lower", "upper" and a group on top of them.
fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 8, "height": 8}));
    for name in ["lower", "upper"] {
        run(&mut s, "layer.new.layer", json!({"name": name}));
    }
    run(&mut s, "layer.new.group", json!({"name": "group"}));
    s
}

fn id(s: &Session, name: &str) -> u64 {
    let doc = &s.active().unwrap().doc;
    doc.walk().into_iter().find(|(_, _, l)| l.name == name).map(|(_, _, l)| l.id.0).unwrap_or_else(|| panic!("no layer {name}"))
}

fn name(s: &Session, id: LayerId) -> String {
    s.active().unwrap().doc.layer(id).unwrap().name.clone()
}

fn active(s: &Session) -> String {
    name(s, s.active().unwrap().active_layer.unwrap())
}

fn selected(s: &Session) -> Vec<String> {
    s.active().unwrap().selected_layers().into_iter().map(|id| name(s, id)).collect()
}

fn dir(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("photocraft-active-layer-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Save a copy of the active document as `file` and open it in a new session.
fn reopened(s: &mut Session, dir: &std::path::Path, file: &str) -> Session {
    let path = dir.join(file).to_string_lossy().into_owned();
    run(s, "file.saveACopy", json!({"path": path, "overwrite": true}));
    let mut t = Session::new();
    file_cmds::open_bytes_as(&mut t, file, &std::fs::read(&path).unwrap(), None, Some(path)).unwrap();
    t
}

#[test]
fn a_file_reopens_on_the_layers_it_was_saved_with() {
    let dir = dir("reopen");
    for file in ["a.pcraft", "a.psd", "a.psb"] {
        let mut s = session();
        let layer = id(&s, "lower");
        run(&mut s, "layer.select", json!({"layer": layer}));
        let t = reopened(&mut s, &dir, file);
        assert_eq!((active(&t), selected(&t)), ("lower".to_string(), vec!["lower".to_string()]), "{file}");
        assert!(!t.active().unwrap().is_dirty(), "{file}: opened clean");
        assert!(t.active().unwrap().doc.metadata.saved_layers.is_empty(), "{file}: kept by the session, not the document");

        let layer = id(&s, "upper");
        run(&mut s, "layer.select", json!({"layer": layer, "mode": "add"}));
        let t = reopened(&mut s, &dir, file);
        assert_eq!((active(&t), selected(&t)), ("upper".to_string(), vec!["lower".to_string(), "upper".to_string()]), "{file}");

        // Reopened, changed and saved again: the layer active at that save.
        let mut t = t;
        let layer = id(&t, "Background");
        run(&mut t, "layer.select", json!({"layer": layer}));
        assert_eq!(active(&reopened(&mut t, &dir, file)), "Background", "{file}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn selecting_a_layer_is_no_edit() {
    let dir = dir("edit");
    let mut s = session();
    let mut t = reopened(&mut s, &dir, "a.pcraft");
    let (doc, steps) = (t.active().unwrap().doc.clone(), t.active().unwrap().history.past_len());
    let layer = id(&t, "lower");
    run(&mut t, "layer.select", json!({"layer": layer}));
    let st = t.active().unwrap();
    assert!(!st.is_dirty());
    assert_eq!(st.history.past_len(), steps);
    assert_eq!(st.doc, doc);
    // Undo and redo go on restoring the layers each state targeted.
    run(&mut t, "edit.fill", json!({"color": "#ff0000"}));
    let layer = id(&t, "upper");
    run(&mut t, "layer.select", json!({"layer": layer}));
    run(&mut t, "edit.undo", json!({}));
    assert_eq!(active(&t), "lower");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn revert_goes_back_to_the_layers_the_file_has() {
    let dir = dir("revert");
    for file in ["a.pcraft", "a.psd"] {
        let mut s = session();
        let layer = id(&s, "lower");
        run(&mut s, "layer.select", json!({"layer": layer}));
        let layer = id(&s, "upper");
        run(&mut s, "layer.select", json!({"layer": layer, "mode": "add"}));
        let mut t = reopened(&mut s, &dir, file);
        let layer = id(&t, "group");
        run(&mut t, "layer.select", json!({"layer": layer}));
        run(&mut t, "layer.delete", json!({}));
        run(&mut t, "file.revert", json!({}));
        assert_eq!((active(&t), selected(&t)), ("upper".to_string(), vec!["lower".to_string(), "upper".to_string()]), "{file}");
        assert!(!t.active().unwrap().is_dirty(), "{file}");
        // Reverting is a step like any other.
        run(&mut t, "edit.undo", json!({}));
        assert!(t.active().unwrap().doc.walk().iter().all(|(_, _, l)| l.name != "group"), "{file}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file that says nothing (every file saved before this), or names a layer that is gone, opens
/// on its top layer.
#[test]
fn other_files_open_on_the_top_layer() {
    let mut s = session();
    let top = active(&s);
    let layer = id(&s, "lower");
    run(&mut s, "layer.select", json!({"layer": layer}));
    let mut doc = (*s.active().unwrap().doc).clone();
    let bytes = photocraft_format::save_to_bytes(&doc, &Default::default()).unwrap();
    let mut t = Session::new();
    file_cmds::open_bytes_as(&mut t, "old.pcraft", &bytes, None, None).unwrap();
    assert_eq!(active(&t), top);
    doc.metadata.saved_layers = photocraft_doc::SavedLayers { active: Some(LayerId(u64::MAX)), selected: vec![LayerId(u64::MAX)] };
    let bytes = photocraft_format::save_to_bytes(&doc, &Default::default()).unwrap();
    let mut t = Session::new();
    file_cmds::open_bytes_as(&mut t, "gone.pcraft", &bytes, None, None).unwrap();
    assert_eq!((active(&t), selected(&t)), (top.clone(), vec![top]));
}
