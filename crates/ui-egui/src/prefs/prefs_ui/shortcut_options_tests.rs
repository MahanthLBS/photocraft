//! Edit › Keyboard Shortcuts: punctuation and zoom keys captured as keys, Shortcuts For, the legacy
//! options, the Menus tab's keys, and the panels' commands.

use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};

use crate::PhotocraftApp;

fn app() -> PhotocraftApp {
    PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default())
}

fn with_document() -> PhotocraftApp {
    let mut app = app();
    app.run("file.new", json!({"width": 64, "height": 48})).unwrap();
    app.run("layer.new.layer", json!({})).unwrap();
    app.sync_views();
    app
}

/// The dialog on tab `tab` over a document.
fn dialog(tab: u64) -> (Harness<'static, PhotocraftApp>, u64) {
    let mut h = Harness::builder().with_size(egui::vec2(1100.0, 900.0)).with_max_steps(64).build_eframe(|cc| {
        PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
        with_document()
    });
    h.run_steps(3);
    let id = crate::prefs_ui::open_shortcuts(h.state_mut(), tab);
    h.run_steps(4);
    (h, id)
}

fn field(h: &Harness<'_, PhotocraftApp>, id: u64, name: &str) -> Value {
    h.state().ui.dialogs.iter().find(|d| d.id == id).unwrap().fields.get(name).cloned().unwrap_or(Value::Null)
}

fn set(h: &mut Harness<'_, PhotocraftApp>, id: u64, name: &str, v: Value) {
    h.state_mut().ui.dialog_mut(id).unwrap().fields.insert(name.into(), v);
    h.run_steps(2);
}

fn press(h: &mut Harness<'_, PhotocraftApp>, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.event(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
        h.run_steps(2);
    }
}

/// Wait for a key for `command` and press `key`.
fn capture(h: &mut Harness<'_, PhotocraftApp>, id: u64, command: &str, key: Key, modifiers: Modifiers) {
    capture_as(h, id, command, false, key, modifiers);
}

/// [`capture`]; `alternate`: one more key for it (Add Shortcut).
fn capture_as(h: &mut Harness<'_, PhotocraftApp>, id: u64, command: &str, alternate: bool, key: Key, modifiers: Modifiers) {
    let f = &mut h.state_mut().ui.dialog_mut(id).unwrap().fields;
    f.insert("selected".into(), json!(command));
    f.insert("capture".into(), json!(true));
    f.insert("captureAlt".into(), json!(alternate));
    h.run_steps(2);
    press(h, key, modifiers);
    assert_eq!(field(h, id, "capture"), json!(false), "{key:?} was taken");
}

/// Keys are stored as the dispatcher and the defaults spell them, whatever egui calls them.
#[test]
fn every_key_a_press_can_have_is_stored_as_one_that_fires() {
    for key in Key::ALL.iter().copied().filter(|k| !crate::prefs_ui::is_modifier_key(*k)) {
        for m in [Modifiers::NONE, Modifiers::COMMAND, Modifiers::ALT, Modifiers::COMMAND | Modifiers::SHIFT] {
            let text = crate::prefs_ui::shortcut_text(key, m).unwrap_or_else(|| panic!("{key:?} {m:?} can't be captured"));
            let sc = crate::shortcuts::parse(&text).unwrap_or_else(|| panic!("{text} is no binding"));
            assert!(crate::shortcuts::key_matches(&sc, key, m), "{key:?} {m:?} stored as {text} doesn't fire");
            assert_eq!(photocraft_engine::prefs::normalize_shortcut(&text).as_deref(), Some(text.as_str()), "stored spelling");
        }
    }
    let text = |k, m| crate::prefs_ui::shortcut_text(k, m).unwrap();
    for (key, symbol) in [(Key::Comma, ","), (Key::Period, "."), (Key::Slash, "/"), (Key::Backslash, "\\"), (Key::Backtick, "`")] {
        assert_eq!(text(key, Modifiers::NONE), symbol);
        assert_eq!(text(key, Modifiers::COMMAND), format!("Cmd+{symbol}"));
        assert_eq!(text(key, Modifiers::ALT), format!("Alt+{symbol}"));
        assert_eq!(text(key, Modifiers::SHIFT), format!("Shift+{symbol}"));
    }
    // With ⇧ the OS reports the shifted character: the same key as the unshifted one.
    assert_eq!(text(Key::Questionmark, Modifiers::COMMAND | Modifiers::SHIFT), "Cmd+Shift+/");
    assert_eq!(text(Key::Plus, Modifiers::COMMAND | Modifiers::SHIFT), "Cmd+Shift+=");
    assert_eq!(text(Key::Plus, Modifiers::COMMAND), "Cmd++");
    assert_eq!(text(Key::ArrowRight, Modifiers::NONE), "ArrowRight");
}

/// Ctrl+, on Group Layers: Hide Layers holds it, and OK moves it (it used to run Group Layers while
/// the menu still showed it on Hide Layers).
#[test]
fn a_captured_comma_conflicts_with_hide_layers() {
    let (mut h, id) = dialog(0);
    capture(&mut h, id, "layer.groupLayers", Key::Comma, Modifiers::COMMAND);
    assert_eq!(field(&h, id, "overrides")["layer.groupLayers"], json!("Cmd+,"));
    let message = field(&h, id, "message");
    assert!(message.as_str().is_some_and(|m| m.contains("already in use by Layer › Hide Layers")), "{message}");
    assert_eq!(field(&h, id, "conflict")["with"], json!("layer.hideLayers"));
    // Add Shortcut likewise.
    capture_as(&mut h, id, "layer.groupLayers", true, Key::Slash, Modifiers::COMMAND);
    assert_eq!(field(&h, id, "conflict")["with"], json!("layer.lockLayers"));
    crate::dialogs::confirm(h.state_mut(), id).unwrap();
    let app = h.state();
    let key = |id: &str| crate::shortcuts::effective_shortcut(app, id, crate::shortcuts::default_shortcut(id).as_deref());
    assert_eq!((key("layer.hideLayers"), key("layer.lockLayers"), key("layer.groupLayers")), (None, None, Some("Cmd+,".into())));
    let comma = crate::shortcuts::parse("Cmd+,").unwrap();
    let owners: Vec<String> = crate::shortcut_dispatch::bindings(app).into_iter().filter(|(_, sc)| *sc == comma).map(|b| b.0).collect();
    assert_eq!(owners, ["layer.groupLayers"]);
    let items = crate::menus::menu_items(app);
    assert_eq!(items.iter().find(|i| i.id == "layer.hideLayers").unwrap().shortcut, None, "the menu shows it once");
}

/// The zoom keys stay live under a dialog, but while this one waits for a key they are the key.
#[test]
fn the_zoom_keys_can_be_captured() {
    for (key, text) in [(Key::Num0, "Cmd+0"), (Key::Num1, "Cmd+1"), (Key::Equals, "Cmd+="), (Key::Minus, "Cmd+-"), (Key::Plus, "Cmd++")] {
        let (mut h, id) = dialog(0);
        let v = &mut h.state_mut().ui.views[0];
        v.zoom = 0.37;
        v.fit_pending = false;
        h.run_steps(2);
        capture(&mut h, id, "layer.groupLayers", key, Modifiers::COMMAND);
        assert_eq!(field(&h, id, "overrides")["layer.groupLayers"], json!(text), "{key:?}");
        assert_eq!(h.state().ui.views[0].zoom, 0.37, "{text} didn't zoom the document");
        // Not waiting: they zoom again.
        press(&mut h, Key::Num1, Modifiers::COMMAND);
        h.run_steps(30);
        assert_eq!(h.state().ui.views[0].zoom, 1.0, "after {text}");
    }
}

/// Shortcuts For: Panel Menus lists the panels' commands, which have no menu and no key.
#[test]
fn the_panels_commands_can_be_bound() {
    let items = crate::prefs_ui::shortcut_items(&app());
    for (id, panel) in [
        ("history.stepForward", "History"),
        ("history.stepBackward", "History"),
        ("channel.split", "Channels"),
        ("timeline.nextFrame", "Timeline"),
        ("timeline.setFrame", "Timeline"),
        ("timeline.create", "Timeline"),
    ] {
        let item = items.iter().find(|i| i.0 == id).unwrap_or_else(|| panic!("{id} is not listed"));
        assert_eq!((item.2.as_slice(), &item.3), ([panel.to_string()].as_slice(), &None), "{id}");
        assert_eq!(items.iter().filter(|i| i.0 == id).count(), 1, "{id}");
    }
    let (mut h, id) = dialog(0);
    set(&mut h, id, "filter", json!("step"));
    set(&mut h, id, "shortcutsFor", json!("panels"));
    h.get_by_label("   Step Backward");
    set(&mut h, id, "shortcutsFor", json!("menus"));
    assert!(h.query_by_label("   Step Backward").is_none());
    set(&mut h, id, "shortcutsFor", json!("tools"));
    set(&mut h, id, "filter", json!("Pencil Tool"));
    h.get_by_label("   Pencil Tool");
    set(&mut h, id, "shortcutsFor", json!("all"));
    capture(&mut h, id, "history.stepBackward", Key::F9, Modifiers::NONE);
    crate::dialogs::confirm(h.state_mut(), id).unwrap();
    let past = h.state().session.active().unwrap().history.past_len();
    h.run_steps(2);
    press(&mut h, Key::F9, Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().history.past_len(), past - 1, "F9 steps back");
    // The panel menu's action shows in Edit › Search too, with its key.
    let found = crate::menus::panel_command_items(h.state());
    let step = found.iter().find(|i| i.id == "history.stepBackward").unwrap();
    assert_eq!((step.label.as_str(), step.path.as_slice(), step.shortcut.as_deref()), ("Step Backward", ["History".to_string()].as_slice(), Some("F9")));
    assert!(found.iter().any(|i| i.id == "timeline.nextFrame") && found.iter().any(|i| i.id == "timeline.playPause"));
}

/// A key given to Go to Frame opens the Timeline on its frame field.
#[test]
fn go_to_frame_needs_no_params_from_a_key() {
    let mut app = with_document();
    app.run("timeline.create", json!({"duration": 10, "fps": 24.0})).unwrap();
    app.ui.timeline.open = false;
    let ctx = egui::Context::default();
    crate::menus::invoke(&mut app, &ctx, "timeline.setFrame", json!({})).unwrap();
    assert!(app.ui.timeline.open && app.ui.timeline.focus_frame);
    crate::menus::invoke(&mut app, &ctx, "timeline.setFrame", json!({"frame": 4})).unwrap();
    assert_eq!(app.session.active().unwrap().doc.timeline.as_ref().unwrap().current, 4);
}

/// The two options apply with OK and change the keys menus show and presses run.
#[test]
fn the_legacy_options_change_the_keys_on_ok() {
    let (mut h, id) = dialog(0);
    set(&mut h, id, "filter", json!("toggle last"));
    for label in ["Use Legacy Undo Shortcuts", "Use Legacy Channel Shortcuts"] {
        h.get_by_label(label).click();
        h.run_steps(2);
    }
    assert_eq!((field(&h, id, "legacyUndo"), field(&h, id, "legacyChannels")), (json!(true), json!(true)));
    h.get_by_role_and_label(egui::accesskit::Role::Button, &crate::shortcuts::pretty("Cmd+Z"));
    let shown = |app: &PhotocraftApp, id: &str| crate::menus::menu_items(app).into_iter().find(|i| i.id == id).unwrap().shortcut;
    assert_eq!(shown(h.state(), "edit.undo").as_deref(), Some("Cmd+Z"), "not before OK");
    crate::dialogs::confirm(h.state_mut(), id).unwrap();
    h.run_steps(2);
    assert_eq!(shown(h.state(), "edit.undo").as_deref(), Some("Cmd+Alt+Z"));
    assert_eq!(shown(h.state(), "edit.toggleLastState").as_deref(), Some("Cmd+Z"));
    assert_eq!(shown(h.state(), "view.actualPixels"), None);
    assert!(h.state().session.prefs().shortcuts.is_empty(), "defaults, not overrides");
    let ctx = h.ctx.clone();
    crate::shortcut_dispatch::set_dry_run(&ctx, true);
    crate::shortcut_dispatch::take_log(&ctx);
    for (key, m, id) in [
        (Key::Z, Modifiers::COMMAND, "edit.toggleLastState"),
        (Key::Z, Modifiers::COMMAND | Modifiers::ALT, "edit.undo"),
        (Key::Z, Modifiers::COMMAND | Modifiers::SHIFT, "edit.redo"),
        (Key::Num1, Modifiers::COMMAND, "channel.target.slot3"),
        (Key::Num2, Modifiers::COMMAND, "channel.target.slot4"),
        (Key::Num3, Modifiers::COMMAND, "channel.target.slot5"),
        (Key::Backtick, Modifiers::COMMAND, "channel.target.composite"),
    ] {
        press(&mut h, key, m);
        let log = crate::shortcut_dispatch::take_log(&ctx);
        assert_eq!(log.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), [id], "{key:?} {m:?}");
    }
    // They are kept, and shown as they are.
    let id = crate::prefs_ui::open_shortcuts(h.state_mut(), 0);
    h.run_steps(2);
    assert_eq!(field(&h, id, "legacyUndo"), json!(true));
    let saved = h.state().session.prefs_to_json();
    let mut session = photocraft_engine::Session::new();
    session.load_prefs_json(&saved).unwrap();
    assert!(session.prefs().shortcut_options.legacy_undo && session.prefs().shortcut_options.legacy_channels);
}

/// The Menus tab shows the keys, to read, and says where they are changed.
#[test]
fn the_menus_tab_shows_the_keys() {
    let (mut h, id) = dialog(1);
    h.get_by_label("Shortcuts are changed on the Keyboard Shortcuts tab");
    set(&mut h, id, "filter", json!("Hide Layers"));
    let label = crate::shortcuts::pretty("Cmd+,");
    let key = h.get_by_label(&label);
    assert_eq!(key.accesskit_node().role(), egui::accesskit::Role::Label, "to read, not a button");
    // The commands of the panels are in no menu: nothing to hide there.
    set(&mut h, id, "filter", json!("Step Backward"));
    assert!(h.query_by_label("   Step Backward").is_none());
    set(&mut h, id, "tab", json!(0));
    assert!(h.query_by_label("Shortcuts are changed on the Keyboard Shortcuts tab").is_none());
}

/// Layer › Hide Layers reads Show Layers when every selected layer is hidden; the command and its
/// key stay, and the dialog lists it by its own name.
#[test]
fn hide_layers_reads_show_layers_over_hidden_layers() {
    let mut app = with_document();
    let label = |app: &PhotocraftApp| crate::menus::menu_items(app).into_iter().find(|i| i.id == "layer.hideLayers").map(|i| (i.label, i.shortcut)).unwrap();
    let key = Some("Cmd+,".to_string());
    assert_eq!(label(&app), ("Hide Layers".into(), key.clone()));
    let hidden = app.session.active().unwrap().active_layer.unwrap().0;
    app.run("layer.hideLayers", json!({})).unwrap();
    assert_eq!(label(&app), ("Show Layers".into(), key.clone()));
    let items = crate::prefs_ui::shortcut_items(&app);
    assert_eq!(items.iter().find(|i| i.0 == "layer.hideLayers").unwrap().1, "Hide Layers");
    // One of two selected layers hidden: the command hides both, so it reads Hide Layers.
    app.run("layer.new.layer", json!({})).unwrap();
    app.run("layer.select", json!({"layer": hidden, "mode": "add"})).unwrap();
    assert_eq!(app.session.active().unwrap().selected_layers().len(), 2);
    assert_eq!(label(&app).0, "Hide Layers");
    app.run("layer.hideLayers", json!({})).unwrap();
    assert_eq!(label(&app).0, "Show Layers");
    let ctx = egui::Context::default();
    crate::menus::invoke(&mut app, &ctx, "layer.hideLayers", json!({})).unwrap();
    assert_eq!(label(&app), ("Hide Layers".into(), key), "the same item shows them");
}

/// An arrow given a command runs it, also where arrows nudge (Move) or turn the tip (Brush).
#[test]
fn a_bound_arrow_runs_its_command() {
    use crate::state::Tool;
    let mut app = with_document();
    app.run("edit.fill", json!({"color": "#ff0000"})).unwrap();
    app.run("edit.keyboardShortcuts", json!({"set": {"edit.fill": "ArrowRight", "edit.transform.flipHorizontal": "Shift+ArrowUp"}})).unwrap();
    let ctx = egui::Context::default();
    crate::shortcut_dispatch::set_dry_run(&ctx, true);
    let press = |app: &mut PhotocraftApp, key: Key, modifiers: Modifiers| -> Vec<String> {
        let event = Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        ctx.begin_pass(egui::RawInput { events: vec![Event::ModifiersChanged(modifiers), event], ..Default::default() });
        crate::shortcuts::handle(app, &ctx);
        ctx.end_pass().textures_delta.clear();
        crate::shortcut_dispatch::take_log(&ctx).into_iter().map(|l| l.0).collect()
    };
    for tool in [Tool::Move, Tool::Brush] {
        app.ui.tool = tool;
        let steps = app.session.journal.len();
        assert_eq!(press(&mut app, Key::ArrowRight, Modifiers::NONE), ["edit.fill"], "{tool:?}");
        assert_eq!(press(&mut app, Key::ArrowUp, Modifiers::SHIFT), ["edit.transform.flipHorizontal"], "{tool:?}");
        assert_eq!(app.session.journal.len(), steps, "{tool:?}: nothing nudged or turned");
        // The other arrows still do.
        assert!(press(&mut app, Key::ArrowLeft, Modifiers::NONE).is_empty(), "{tool:?}");
        assert!(tool != Tool::Move || app.session.journal.len() > steps, "the Move tool nudges");
    }
}

/// The dialog's import and the automation command name the same rows.
#[test]
fn automation_imports_match_the_dialogs_rows() {
    let panels = ["Timeline", "Channels", "Info", "Actions", "Clone Source"];
    let names = panels.into_iter().chain(["Camera Raw Filter...", "Step Forward", "Step Backward", "Merge Down", "Nobody's Command"]);
    let row = |(n, key): (&str, char)| format!("<command name=\"{n}\"><shortcut>Shift+Alt+{key}</shortcut></command>");
    let rows: String = names.zip('A'..='Z').map(row).collect();
    let set = format!("<photoshop-keyboard-shortcuts filename=\"$$$/FileName/Presets/KeyboardCustomization/Mine=Mine\">{rows}</photoshop-keyboard-shortcuts>");
    let mut shown = app();
    let dialog = crate::kys_import::import_text(&mut shown, "mine.kys", &set).unwrap();
    let mut driven = app();
    let reply = driven.run("edit.keyboardShortcuts", json!({"importKys": set})).unwrap();
    assert_eq!(reply["import"]["set"], dialog["set"]);
    assert_eq!(reply["import"]["unknown"], json!(["Nobody's Command"]));
    assert_eq!(dialog["unknown"], reply["import"]["unknown"]);
    for id in ["window.panel.timeline", "window.panel.channels", "window.panel.info", "filter.cameraRaw", "history.stepForward", "layer.mergeLayers"] {
        assert!(dialog["set"].get(id).is_some(), "{id}: {}", dialog["set"]);
    }
    // Both leave the same set in use.
    let id = dialog["dialog"].as_u64().unwrap();
    let d = shown.ui.dialog_mut(id).unwrap();
    assert_eq!((d.fields["activeSet"].clone(), dialog["setName"].clone()), (json!("Mine"), json!("Mine")));
    crate::dialogs::confirm(&mut shown, id).unwrap();
    assert_eq!(shown.session.prefs().shortcuts, driven.session.prefs().shortcuts);
    for app in [&shown, &driven] {
        assert_eq!(app.session.prefs().shortcut_set, "Mine");
        assert!(!photocraft_engine::shortcut_sets::modified(app.session.prefs()), "a saved set, not \"(modified)\"");
    }
}

/// Importing a key another command holds takes it on OK; the set still isn't "(modified)".
#[test]
fn an_imported_set_is_not_modified_by_ok() {
    let mut app = app();
    let set = "<photoshop-keyboard-shortcuts><command name=\"Last Filter\"><shortcut>Cmd+F</shortcut></command></photoshop-keyboard-shortcuts>";
    let r = crate::kys_import::import_text(&mut app, "/sets/Paint Keys.kys", set).unwrap();
    crate::dialogs::confirm(&mut app, r["dialog"].as_u64().unwrap()).unwrap();
    let p = app.session.prefs();
    assert_eq!((p.shortcut_set.as_str(), p.shortcuts.get("edit.search").map(String::as_str)), ("Paint Keys", Some("")));
    assert!(!photocraft_engine::shortcut_sets::modified(p));
    assert_eq!(p.shortcut_sets["Paint Keys"].shortcuts, p.shortcuts);
}

/// Settings saved with "Cmd+Comma" load as "Cmd+," and are written that way by the next save.
#[test]
fn saved_word_names_are_migrated_in_the_settings_file() {
    let store: std::sync::Arc<std::sync::Mutex<Option<String>>> = Default::default();
    let written = store.clone();
    let saved = r#"{"version": 2, "shortcuts": {"layer.groupLayers": "Cmd+Comma"}, "shortcutSets": {"Mine": {"shortcuts": {"layer.groupLayers": "Cmd+Comma"}}}}"#;
    let services = crate::Services {
        load_prefs: Some(Box::new(move || Some(saved.to_string()))),
        save_prefs: Some(Box::new(move |text: &str| {
            *written.lock().unwrap() = Some(text.to_string());
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), services);
    assert_eq!(app.session.prefs().shortcuts["layer.groupLayers"], "Cmd+,");
    assert!(app.ui.notices.is_empty(), "nothing was lost");
    app.session.edit_prefs(|p| p.tools.show_tooltips = !p.tools.show_tooltips);
    crate::prefs_ui::tick(&mut app, &egui::Context::default());
    let text = store.lock().unwrap().clone().unwrap();
    let file: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(file["shortcuts"]["layer.groupLayers"], "Cmd+,");
    assert_eq!(file["shortcutSets"]["Mine"]["shortcuts"]["layer.groupLayers"], "Cmd+,");
    assert!(!text.contains("Cmd+Comma"), "{text}");
}
