//! `edit.keyboardShortcuts {"importKys": <xml>}`: agents, the CLI and MCP import a Photoshop
//! `.kys` set without the app's dialog (#1163).
use photocraft_engine::Session;
use photocraft_engine::prefs::normalize_shortcut;
use serde_json::json;

const SET: &str = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<photoshop-keyboard-shortcuts version=\"4\" filename=\"$$$/FileName/Presets/KeyboardCustomization/texcuts=texcuts\">
\t<command kind=\"dynamic\" name=\"Gaussian Blur...\"><shortcut>Control+Opt+Cmd+G</shortcut></command>
\t<command kind=\"static\" name=\"Undo\" id=\"101\"><shortcut>Cmd+Z</shortcut></command>
\t<command kind=\"static\" name=\"Layer Via Copy\" id=\"2970\"><shortcut>F7</shortcut></command>
\t<command kind=\"static\" name=\"Hide Photoshop\" id=\"7001\"><shortcut>Cmd+H</shortcut></command>
\t<tool name=\"Move Tool\" type=\"1\">V</tool>
</photoshop-keyboard-shortcuts>
";

#[test]
fn import_kys_applies_the_set_and_reports_it() {
    let mut s = Session::new();
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": SET})).unwrap();
    let import = &r["import"];
    assert_eq!(import["name"], "texcuts");
    assert_eq!(import["imported"], 3);
    assert_eq!(import["unknown"], json!(["Hide Photoshop"]));
    assert_eq!(import["toolKeys"], 1);
    let prefs = s.prefs();
    assert_eq!(prefs.shortcuts.get("filter.blur.gaussianBlur").and_then(|k| normalize_shortcut(k)), normalize_shortcut("Ctrl+Alt+Cmd+G"));
    assert_eq!(prefs.shortcuts.get("layer.new.layerViaCopy").map(String::as_str), Some("F7"));
    // Undo's key is its default, so it gets no override.
    assert!(!prefs.shortcuts.contains_key("edit.undo"), "{:?}", prefs.shortcuts);
}

#[test]
fn import_kys_keys_given_in_set_win_and_bad_input_is_an_error() {
    let mut s = Session::new();
    s.execute("edit.keyboardShortcuts", json!({"importKys": SET, "set": {"layer.new.layerViaCopy": "F8"}})).unwrap();
    assert_eq!(s.prefs().shortcuts.get("layer.new.layerViaCopy").map(String::as_str), Some("F8"));
    let before = s.prefs().shortcuts.clone();
    assert!(s.execute("edit.keyboardShortcuts", json!({"importKys": "<other/>"})).is_err());
    assert!(s.execute("edit.keyboardShortcuts", json!({"importKys": 7})).is_err());
    assert_eq!(s.prefs().shortcuts, before, "a refused set changes nothing");
}

/// The imported bindings are a set of their own, in use, named after the set (else the file):
/// the defaults stay as they are instead of reading "(modified)".
#[test]
fn an_import_makes_and_uses_a_named_set() {
    let mut s = Session::new();
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": SET})).unwrap();
    assert_eq!((r["import"]["setName"].as_str(), r["activeSet"].as_str(), r["modified"].as_bool()), (Some("texcuts"), Some("texcuts"), Some(false)));
    let saved = &s.prefs().shortcut_sets["texcuts"];
    assert_eq!(saved.shortcuts.get("layer.new.layerViaCopy").map(String::as_str), Some("F7"));
    assert_eq!(saved.shortcuts.get("window.toggle.layers").map(String::as_str), Some(""), "its old owner's loss is part of the set");
    // The same file again is the same set; another one with that name is numbered.
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": SET})).unwrap();
    assert_eq!((r["import"]["setName"].as_str(), r["sets"].clone()), (Some("texcuts"), json!(["texcuts"])));
    let other = SET.replace("F7", "F9");
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": other})).unwrap();
    assert_eq!((r["activeSet"].as_str(), r["sets"].clone()), (Some("texcuts 2"), json!(["texcuts", "texcuts 2"])));
    // A caller that names the set itself decides.
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": SET, "saveSet": "Mine"})).unwrap();
    assert_eq!((r["import"].get("setName"), r["activeSet"].as_str()), (None, Some("Mine")));

    // A set without a name takes the file's.
    let path = std::env::temp_dir().join(format!("photocraft kys name {}.kys", std::process::id()));
    std::fs::write(&path, "<photoshop-keyboard-shortcuts><command name=\"Copy\"><shortcut>F9</shortcut></command></photoshop-keyboard-shortcuts>").unwrap();
    let mut s = Session::new();
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": {"path": path.to_str().unwrap()}})).unwrap();
    assert_eq!(r["activeSet"].as_str(), path.file_stem().and_then(|f| f.to_str()));
    std::fs::remove_file(&path).unwrap();
    let r = s.execute("edit.keyboardShortcuts", json!({"reset": true, "importKys": "<photoshop-keyboard-shortcuts filename=\"$$$/FileName/Presets/KeyboardCustomization/PhotoCraft Defaults=PhotoCraft Defaults\"/>"}));
    assert_eq!(r.unwrap()["activeSet"], "Imported Shortcuts", "the built-in set keeps its name to itself");
}

/// What the app's menus list besides the engine's commands (it fills `menu_commands`) is matched
/// and bound by the same call the dialog's import makes.
#[test]
fn the_shells_menu_items_match_and_bind() {
    use photocraft_engine::kys::Candidate;
    let set = "<photoshop-keyboard-shortcuts><command name=\"Timeline\"><shortcut>F9</shortcut></command><command name=\"Info\"><shortcut>F8</shortcut></command></photoshop-keyboard-shortcuts>";
    let mut s = Session::new();
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": set})).unwrap();
    assert_eq!(r["import"]["unknown"], json!(["Timeline", "Info"]), "no app, no panels");
    assert!(s.execute("edit.keyboardShortcuts", json!({"set": {"window.panel.timeline": "F9"}})).is_err());
    let item = |id: &str, label: &str, default: Option<&str>| Candidate { id: id.into(), label: label.into(), default: default.map(str::to_string) };
    s.prefs.menu_commands = vec![item("window.panel.timeline", "Timeline", None), item("window.panel.info", "Info", Some("F8"))];
    let r = s.execute("edit.keyboardShortcuts", json!({"importKys": set})).unwrap();
    assert_eq!((r["import"]["unknown"].clone(), r["overrides"].clone()), (json!([]), json!({"window.panel.timeline": "F9"})), "F8 is Info's own");
    // A key taken from such an item is taken there too.
    let r = s.execute("edit.keyboardShortcuts", json!({"set": {"edit.fill": "F8"}})).unwrap();
    assert_eq!(r["overrides"]["window.panel.info"], "");
}
