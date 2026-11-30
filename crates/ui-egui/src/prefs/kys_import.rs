//! Photoshop keyboard shortcut sets (`.kys`, Edit › Keyboard Shortcuts › Save Set) imported
//! into Edit › Keyboard Shortcuts (#1163): the dialog's Import Shortcuts… button, File › Open
//! and a drop on the window. Parsing and matching rows to commands are the engine's
//! ([`photocraft_engine::kys`], also behind `edit.keyboardShortcuts {"importKys": …}`); here
//! the candidates are the app's menus, in Photoshop's menu order, so ties go its way.
//!
//! The import fills the open dialog's overrides, so OK applies them like hand-made changes
//! (a shortcut moved to a command is taken from its old owner) and Cancel discards them.
//!
//! At first launch beside Photoshop, its live set is offered, never applied unasked: a prompt
//! names the set, and Import applies it ([`offer_import`], [`show_offer`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::PhotocraftApp;
pub use photocraft_engine::kys::{KysCommand, KysSet, MAX_BYTES, Plan, parse};
use photocraft_engine::prefs::{self, ShortcutOptions};
use photocraft_engine::shortcut_sets::ShortcutSet;

/// Hand the engine the app's menu items, in menu order: what a `.kys` row may name besides the
/// engine's own commands (Window › Timeline, Channels, Info…). The dialog's import and
/// `edit.keyboardShortcuts {"importKys"}` (agents, the control channel) then match the same rows,
/// and any menu item can be bound by id.
pub fn refresh_menu_commands(app: &mut PhotocraftApp) {
    let items: Vec<photocraft_engine::kys::Candidate> = crate::menus::menu_items(app)
        .into_iter()
        .filter(|i| i.label != "---" && crate::menus::is_live(&i.id))
        .map(|i| photocraft_engine::kys::Candidate { default: crate::shortcuts::default_shortcut(&i.id), id: i.id, label: i.label })
        .collect();
    app.session.prefs.menu_commands = items;
}

/// Match the rows to our commands: the menus' items first, then engine commands the menus list
/// under another label (Preferences › General… is the Settings… item) and the panels' commands.
pub fn plan(app: &mut PhotocraftApp, set: &KysSet) -> Plan {
    let options = app.session.prefs().shortcut_options;
    plan_with(app, options, set)
}

fn plan_with(app: &mut PhotocraftApp, options: ShortcutOptions, set: &KysSet) -> Plan {
    refresh_menu_commands(app);
    photocraft_engine::kys::plan_for(&app.session.prefs, options, set)
}

/// The set's tool keys matched to our tools by name (Photoshop's names are ours): tool
/// shortcut id (`tools.select.move`) → letter, and the tools PhotoCraft doesn't have.
pub fn plan_tools(set: &KysSet) -> (BTreeMap<String, String>, Vec<String>) {
    photocraft_engine::kys::plan_tools(photocraft_engine::shell_commands::TOOLS.iter().map(|t| (t.0, t.1)), set)
}

/// Names listed in a message: all of them, or the first ones and how many more.
fn name_list(names: &[&String]) -> String {
    const MOST: usize = 20;
    let shown = names.iter().take(MOST).map(|n| n.as_str()).collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(MOST) {
        0 => shown,
        more => crate::i18n::fmt(tl!("{names} and {n} more"), &[("names", &shown), ("n", &more.to_string())]),
    }
}

/// What an import did, for the dialog: how many shortcuts, then the rows left out, by name.
fn report(plan: &Plan, tools: usize, unknown_tools: &[String], file: &str, set_name: Option<&str>) -> String {
    let n = plan.set.len() + tools;
    let mut parts = Vec::new();
    parts.push(match (n, set_name) {
        (1, Some(set)) => crate::i18n::fmt(tl!("Imported 1 shortcut from {file} as the set {set}. Click OK to keep it."), &[("file", file), ("set", set)]),
        (_, Some(set)) => crate::i18n::fmt(
            tl!("Imported {n} shortcuts from {file} as the set {set}. Click OK to keep them."),
            &[("n", &n.to_string()), ("file", file), ("set", set)],
        ),
        (1, None) => crate::i18n::fmt(tl!("Imported 1 shortcut from {file}. Click OK to keep it."), &[("file", file)]),
        (_, None) => crate::i18n::fmt(tl!("Imported {n} shortcuts from {file}. Click OK to keep them."), &[("n", &n.to_string()), ("file", file)]),
    });
    let unknown: Vec<&String> = plan.unknown.iter().chain(unknown_tools).collect();
    match unknown.len() {
        0 => {}
        1 => parts.push(crate::i18n::fmt(tl!("1 command is not in PhotoCraft: {names}."), &[("names", &name_list(&unknown))])),
        n => parts.push(crate::i18n::fmt(tl!("{n} commands are not in PhotoCraft: {names}."), &[("n", &n.to_string()), ("names", &name_list(&unknown))])),
    }
    if !plan.unreadable.is_empty() {
        let names: Vec<&String> = plan.unreadable.iter().collect();
        parts.push(crate::i18n::fmt(tl!("These have a key PhotoCraft can't read: {names}."), &[("names", &name_list(&names))]));
    }
    parts.join(" ")
}

/// Put the plan into the open Keyboard Shortcuts dialog (opening one when none is), as
/// overrides the OK button applies: a key equal to the command's default clears its override.
/// Returns the dialog id and the plan as JSON.
pub fn import_text(app: &mut PhotocraftApp, file_name: &str, text: &str) -> Result<Value, String> {
    let set = parse(text).map_err(|e| format!("{file_name}: {e}"))?;
    let id = match app.ui.dialogs.iter().find(|d| d.fields.get("__prefsui").and_then(Value::as_str) == Some("shortcuts")) {
        Some(d) => d.id,
        None => crate::prefs_ui::open_shortcuts(app, 0),
    };
    let options = app.ui.dialog_mut(id).map(|d| crate::prefs_ui::dialog_options(&d.fields)).unwrap_or_default();
    let plan = plan_with(app, options, &set);
    let (tool_keys, unknown_tools) = plan_tools(&set);
    let f = &mut app.ui.dialog_mut(id).ok_or("the Keyboard Shortcuts dialog is gone")?.fields;
    let mut overrides: BTreeMap<String, String> = f.get("overrides").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    // A key the system takes first is left out, as when it is pressed here: OK would refuse it.
    let mut reserved: Vec<String> = Vec::new();
    for (cmd, sc) in &plan.set {
        if prefs::reserved_shortcut(sc) {
            reserved.push(format!("{cmd}: {sc}"));
            continue;
        }
        let default = crate::shortcuts::default_shortcut(cmd);
        let default = options.default_for(cmd, default.as_deref()).and_then(prefs::normalize_shortcut);
        if default.as_deref() == Some(sc.as_str()) {
            overrides.remove(cmd);
        } else {
            overrides.insert(cmd.clone(), sc.clone());
        }
    }
    // Tool keys (#5036): a letter other than the tool's own becomes its override; its own
    // letter clears one, so the tool keeps cycling with the others that share it.
    for tool in crate::state::Tool::ALL {
        let id = crate::tool_shortcuts::id(tool);
        let Some(key) = tool_keys.get(&id) else { continue };
        if crate::tool_shortcuts::default(tool).is_some_and(|d| d.eq_ignore_ascii_case(key)) {
            overrides.remove(&id);
        } else {
            overrides.insert(id, key.clone());
        }
    }
    // A row's other keys are the command's further keys (#3665): Copy's F3 beside ⌘C.
    let mut alternates: BTreeMap<String, Vec<String>> = f.get("alternates").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    for (cmd, keys) in &plan.alternate_keys {
        let keys: Vec<String> = keys.iter().filter(|k| !prefs::reserved_shortcut(k)).cloned().collect();
        let main = plan.set.get(cmd).map(String::as_str);
        if prefs::Preferences::default().alternates(cmd, main) == keys {
            alternates.remove(cmd);
        } else {
            alternates.insert(cmd.clone(), keys);
        }
    }
    // The bindings are a set of their own, in use, under the file's set name (or its file name).
    let shown = std::path::Path::new(file_name).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| file_name.to_string());
    let mut sets: BTreeMap<String, ShortcutSet> = f.get("sets").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let now = ShortcutSet::from_bindings(&overrides, &alternates);
    let set_name = photocraft_engine::shortcut_sets::import_name(&sets, set.name.as_deref(), Some(&shown), &now);
    if let Some(name) = &set_name {
        sets.insert(name.clone(), now);
        f.insert("sets".into(), json!(sets));
        f.insert("activeSet".into(), json!(name));
        f.insert("newSetName".into(), Value::Null);
    }
    let message = report(&plan, tool_keys.len(), &unknown_tools, &shown, set_name.as_deref());
    f.insert("tab".into(), json!(0));
    f.insert("overrides".into(), json!(overrides));
    f.insert("alternates".into(), json!(alternates));
    f.insert("selected".into(), json!(""));
    f.insert("capture".into(), json!(false));
    f.insert("message".into(), json!(message));
    f.insert("messageWarning".into(), json!(false));
    Ok(json!({
        "dialog": id,
        "name": set.name,
        "setName": set_name,
        "imported": plan.set.len(),
        "set": plan.set,
        "unknown": plan.unknown,
        "unreadable": plan.unreadable,
        "alternates": plan.alternates,
        "alternateKeys": plan.alternate_keys,
        "toolKeys": set.tool_keys,
        "tools": tool_keys,
        "unknownTools": unknown_tools,
        "reserved": reserved,
        "windows": set.windows,
    }))
}

/// A `.kys` opened like a document (File › Open, a drop): its bytes are text.
pub fn open_bytes(app: &mut PhotocraftApp, name: &str, bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_BYTES {
        return Err(format!("{name}: not a keyboard shortcut set (.kys): larger than 4 MiB"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{name}: not a keyboard shortcut set (.kys): not UTF-8"))?;
    import_text(app, name, text)
}

/// The dialog's Import Shortcuts… button: ask for the file, then fill the dialog.
pub fn import_dialog(app: &mut PhotocraftApp) -> Result<Value, String> {
    app.pick_file_bytes(|app, name, bytes| open_bytes(app, &name, &bytes))
}

/// Preferences › `dialogs` key that records the first-launch offer (its value names the source
/// and whether it was imported), so it is made once.
pub const IMPORTED_PREF: &str = "photoshopShortcuts";

/// A set found at first launch, waiting for the user's answer ([`show_offer`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// Where the set was found (Photoshop's live `Keyboard Shortcuts.psp`).
    pub source: String,
    /// The set's name, else its file name.
    pub set: String,
    /// Shortcuts the import would change.
    pub changes: usize,
    #[serde(skip)]
    text: String,
}

fn remember(app: &mut PhotocraftApp, source: &str, imported: bool) {
    app.session.prefs.edit(|p| {
        p.dialogs.insert(IMPORTED_PREF.into(), json!({"source": source, "imported": imported}));
    });
}

fn not_imported(app: &mut PhotocraftApp, e: &str) {
    app.ui.status = crate::i18n::fmt(tl!("The keyboard shortcut set was not imported: {error}"), &[("error", e)]);
    app.ui.status_error = true;
}

/// First launch on a machine with Photoshop: its live set ([`crate::Services::photoshop_shortcuts`])
/// is offered once. Someone who already changed a shortcut keeps their own set and is not asked;
/// a set that changes nothing (Photoshop's defaults are ours too) is not offered either. The
/// preference remembers each outcome, so a later launch never asks again.
pub fn offer_import(app: &mut PhotocraftApp) {
    if app.session.prefs().dialogs.contains_key(IMPORTED_PREF) {
        return;
    }
    let Some((source, text)) = app.services.photoshop_shortcuts.as_mut().and_then(|f| f()) else { return };
    if !app.session.prefs().shortcuts.is_empty() {
        return remember(app, &source, false);
    }
    let set = match parse(&text) {
        Ok(set) => set,
        Err(e) => {
            remember(app, &source, false);
            return not_imported(app, &e);
        }
    };
    let plan = plan(app, &set);
    let default = |id: &str| crate::shortcuts::default_shortcut(id).and_then(|d| photocraft_engine::prefs::normalize_shortcut(&d));
    let changes = plan.set.iter().filter(|(id, sc)| default(id).as_deref() != Some(sc.as_str())).count();
    if changes == 0 {
        return remember(app, &source, false);
    }
    let name = set.name.unwrap_or_else(|| std::path::Path::new(&source).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
    app.ui.kys_offer = Some(Offer { source, set: name, changes, text });
}

/// The offer's answer: Import applies the set and says so; either answer is remembered.
pub fn answer_offer(app: &mut PhotocraftApp, import: bool) {
    let Some(offer) = app.ui.kys_offer.take() else { return };
    remember(app, &offer.source, import);
    if !import {
        return;
    }
    let applied = import_text(app, &offer.source, &offer.text).and_then(|r| {
        let id = r["dialog"].as_u64().ok_or("no dialog")?;
        crate::dialogs::confirm(app, id)
    });
    if let Err(e) = applied {
        return not_imported(app, &e);
    }
    let changed = app.session.prefs().shortcuts.len();
    let id = crate::notices::post(
        app,
        "Keyboard shortcuts imported",
        vec!["Your keyboard shortcut set {set} is in use here: {n} shortcuts differ from the defaults. Edit › Keyboard Shortcuts shows them; Reset All to Defaults undoes this.".to_owned()],
        false,
        None,
    );
    if let Some(n) = app.ui.notices.iter_mut().find(|n| n.id == id) {
        n.args = vec![("set".to_owned(), offer.set), ("n".to_owned(), changed.to_string())];
    }
}

/// The first-launch prompt: which set was found, and Import / Don't Import.
pub fn show_offer(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let Some(offer) = &app.ui.kys_offer else { return };
    let n = offer.changes.to_string();
    let line = crate::i18n::fmt(
        tl!(
            "PhotoCraft found your keyboard shortcut set {set} from another image editor on this computer: {n} of its shortcuts differ from PhotoCraft's. Import it?"
        ),
        &[("set", &offer.set), ("n", &n)],
    );
    let mut answer = None;
    egui::Window::new(tl!("Import keyboard shortcuts?"))
        .id(egui::Id::unique("kys-offer"))
        .collapsible(false)
        .resizable(false)
        .default_width(440.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.label(line);
            ui.label(tl!("Edit › Keyboard Shortcuts › Reset All to Defaults undoes an import."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                use crate::widgets::{ButtonRole, DialogButton};
                let buttons =
                    [DialogButton::new(ButtonRole::Default, tl!("Import"), 100.0), DialogButton::new(ButtonRole::Alternate, tl!("Don't Import"), 120.0)];
                if let Some(role) = crate::widgets::dialog_buttons(ui, &buttons) {
                    answer = Some(role == ButtonRole::Default);
                }
            });
        });
    if let Some(import) = answer {
        answer_offer(app, import);
    }
}

#[cfg(test)]
mod tests;
