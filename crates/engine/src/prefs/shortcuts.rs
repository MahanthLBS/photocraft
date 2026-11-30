use super::{BTreeMap, Value};

/// Most further keys one command may hold; Photoshop's own defaults use one.
pub const MAX_ALTERNATES: usize = 8;

/// Validate and normalise a command's alternate keys: a list of shortcut strings (a single
/// string is a one-key list, `""` none).
pub fn alternate_keys(v: &Value) -> std::result::Result<Vec<String>, String> {
    let items: Vec<&Value> = match v {
        Value::String(s) if s.is_empty() => Vec::new(),
        Value::String(_) => vec![v],
        Value::Array(a) => a.iter().collect(),
        _ => return Err("alternate shortcuts are a list of shortcuts (e.g. [\"F3\"])".into()),
    };
    if items.len() > MAX_ALTERNATES {
        return Err(format!("at most {MAX_ALTERNATES} alternate shortcuts (got {})", items.len()));
    }
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let s = item.as_str().ok_or_else(|| format!("alternate shortcut `{item}` must be a string"))?;
        let n = normalize_shortcut(s).ok_or_else(|| shortcut_error(s))?;
        if !out.contains(&n) {
            out.push(n);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ shortcuts

/// Canonical spelling of a shortcut: modifiers in `Cmd+Ctrl+Alt+Shift` order, key last in
/// [`canonical_key`]'s spelling (a punctuation key is its symbol, however it was spelled). With
/// Shift, a key that types another character on Shift is the unshifted one (`Shift+?` is
/// `Shift+/`): one press, one spelling. `None` if it has no key, an unknown modifier, or a key
/// name no press matches ([`shortcut_error`] says which).
pub fn normalize_shortcut(s: &str) -> Option<String> {
    let (m, key) = split_shortcut(s)?;
    let key = canonical_key(&key)?;
    let key = if m.shift { unshifted(&key) } else { key };
    let mut out = String::new();
    for (on, name) in [(m.cmd, "Cmd"), (m.ctrl, "Ctrl"), (m.alt, "Alt"), (m.shift, "Shift")] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key);
    Some(out)
}

/// Why `s` is no shortcut ([`normalize_shortcut`] refused it).
pub fn shortcut_error(s: &str) -> String {
    match split_shortcut(s) {
        Some((_, key)) if canonical_key(&key).is_none() => format!(
            "`{s}` is not a valid shortcut: no key is named `{key}` (use a letter, digit, symbol, F1 to F35, or a name such as ArrowRight, PageUp, Home, Enter, Space; e.g. Cmd+Shift+N, F7)"
        ),
        _ => format!("`{s}` is not a valid shortcut (e.g. Cmd+Shift+N, F7)"),
    }
}

#[derive(Clone, Copy, Default)]
struct Mods {
    cmd: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

/// The modifiers of `s` and its key as spelled; `None` without exactly one key.
fn split_shortcut(s: &str) -> Option<(Mods, String)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut m = Mods::default();
    let mut key: Option<String> = None;
    // A trailing "+" key is spelled "Cmd++".
    let (body, plus_key) = if s.ends_with("++") || s == "+" { (s.trim_end_matches('+'), true) } else { (s, false) };
    for part in body.split('+').filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "⌘" | "meta" | "super" => m.cmd = true,
            "ctrl" | "control" | "⌃" => m.ctrl = true,
            "alt" | "option" | "opt" | "⌥" => m.alt = true,
            "shift" | "⇧" => m.shift = true,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(part.to_string());
            }
        }
    }
    if plus_key {
        if key.is_some() {
            return None;
        }
        key = Some("+".into());
    }
    Some((m, key?))
}

/// A key's stored spelling and the names it also goes by.
type KeyNames = (&'static str, &'static [&'static str]);

/// The punctuation keys: the symbol a shortcut stores, and the names they also go by (egui's
/// `Key::name`, which Edit › Keyboard Shortcuts used to store: "Cmd+Comma" never clashed with
/// Hide Layers' "Cmd+,"; and the web's).
const SYMBOL_KEYS: &[KeyNames] = &[
    (",", &["Comma"]),
    (".", &["Period"]),
    ("/", &["Slash"]),
    ("\\", &["Backslash"]),
    ("`", &["Backtick", "Backquote", "Grave"]),
    (";", &["Semicolon"]),
    ("'", &["Quote", "Apostrophe"]),
    ("-", &["Minus", "−"]),
    ("=", &["Equals", "Equal"]),
    ("[", &["OpenBracket", "BracketLeft"]),
    ("]", &["CloseBracket", "BracketRight"]),
    ("+", &["Plus"]),
    (":", &["Colon"]),
    ("|", &["Pipe"]),
    ("?", &["Questionmark"]),
    ("!", &["Exclamationmark"]),
    ("{", &["OpenCurlyBracket"]),
    ("}", &["CloseCurlyBracket"]),
];

/// The named keys as the shell's dispatcher reads them, and their other spellings. Several words
/// in one name keep their capitals: Title case would turn `PageUp` into `Pageup`, which no key
/// matches, so a binding saved that way never fired (#6827).
const NAMED_KEYS: &[KeyNames] = &[
    ("ArrowLeft", &["Left"]),
    ("ArrowRight", &["Right"]),
    ("ArrowUp", &["Up"]),
    ("ArrowDown", &["Down"]),
    ("Escape", &["Esc"]),
    ("Tab", &[]),
    ("Backspace", &[]),
    ("Enter", &["Return"]),
    ("Insert", &["Ins"]),
    ("Delete", &["Del"]),
    ("Home", &[]),
    ("End", &[]),
    ("PageUp", &["PgUp"]),
    ("PageDown", &["PgDn"]),
    ("Copy", &[]),
    ("Cut", &[]),
    ("Paste", &[]),
    ("Space", &[]),
    ("BrowserBack", &[]),
    ("BrowserForward", &[]),
    ("BrowserRefresh", &[]),
    ("BrowserSearch", &[]),
    ("BrowserHome", &[]),
    ("BrowserFavorites", &[]),
    ("BrowserStop", &[]),
    ("MediaPlayPause", &[]),
    ("MediaTrackNext", &[]),
    ("MediaTrackPrevious", &[]),
    ("MediaStop", &[]),
    ("AudioVolumeMute", &[]),
    ("AudioVolumeDown", &[]),
    ("AudioVolumeUp", &[]),
    ("LaunchMail", &[]),
    ("LaunchApp1", &[]),
    ("LaunchApp2", &[]),
    ("IntlBackslash", &[]),
    ("CapsLock", &[]),
    ("NumLock", &[]),
    ("ScrollLock", &[]),
    ("PrintScreen", &[]),
    ("Pause", &[]),
    ("Menu", &["ContextMenu", "Apps"]),
    ("Fn", &[]),
    ("Eject", &[]),
    ("Help", &[]),
    ("Power", &[]),
    ("Sleep", &[]),
    ("Clear", &[]),
];

/// The spelling a shortcut stores for key name `key`: letters upper-case, digits, the symbol of a
/// punctuation key, `F1`…`F35`, or a [`NAMED_KEYS`] name. `None` for a name no key press has
/// (`→`, `Foo`, `F99`): a shortcut stored with one would never fire.
pub fn canonical_key(key: &str) -> Option<String> {
    let find = |table: &[KeyNames]| -> Option<String> {
        let named = |k: &&KeyNames| k.0.eq_ignore_ascii_case(key) || k.1.iter().any(|o| o.eq_ignore_ascii_case(key));
        table.iter().find(named).map(|k| k.0.to_string())
    };
    if let Some(symbol) = find(SYMBOL_KEYS) {
        return Some(symbol);
    }
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return c.is_ascii_alphanumeric().then(|| c.to_ascii_uppercase().to_string());
    }
    if let Some(name) = find(NAMED_KEYS) {
        return Some(name);
    }
    let digits = key.strip_prefix(['F', 'f'])?;
    let n: u8 = digits.parse().ok().filter(|n| (1..=35).contains(n))?;
    (digits == n.to_string()).then(|| format!("F{n}"))
}

/// The key that types `symbol` with Shift held, on the layout the shell matches shortcuts for.
fn unshifted(symbol: &str) -> String {
    let base = match symbol {
        "?" => "/",
        "|" => "\\",
        ":" => ";",
        "{" => "[",
        "}" => "]",
        "!" => "1",
        other => other,
    };
    base.to_string()
}

/// Edit › Keyboard Shortcuts' options, as in Photoshop; both off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShortcutOptions {
    /// Use Legacy Undo Shortcuts: ⌘Z toggles the last state, ⌥⌘Z steps back, ⇧⌘Z steps forward.
    pub legacy_undo: bool,
    /// Use Legacy Channel Shortcuts: ⌘1, ⌘2, ⌘3… target the first, second, third… channel and
    /// ⌘` the composite (100% keeps ⌥⌘0).
    pub legacy_channels: bool,
}

/// A command's default key under an option (`None`: no key).
type LegacyKey = (&'static str, Option<&'static str>);

const LEGACY_UNDO: &[LegacyKey] =
    &[("edit.toggleLastState", Some("Cmd+Z")), ("edit.undo", Some("Cmd+Alt+Z")), ("edit.redo", Some("Cmd+Shift+Z"))];

const LEGACY_CHANNELS: &[LegacyKey] = &[
    ("channel.target.composite", Some("Cmd+`")),
    ("channel.target.slot3", Some("Cmd+1")),
    ("channel.target.slot4", Some("Cmd+2")),
    ("channel.target.slot5", Some("Cmd+3")),
    ("channel.target.slot6", Some("Cmd+4")),
    ("channel.target.slot7", Some("Cmd+5")),
    ("channel.target.slot8", Some("Cmd+6")),
    ("channel.target.slot9", Some("Cmd+7")),
    ("select.loadLuminosity", Some("Cmd+Alt+`")),
    ("view.actualPixels", None),
];

impl ShortcutOptions {
    /// The default keys these options change.
    pub fn changes(self) -> impl Iterator<Item = LegacyKey> {
        let tables = [(self.legacy_undo, LEGACY_UNDO), (self.legacy_channels, LEGACY_CHANNELS)];
        tables.into_iter().filter(|(on, _)| *on).flat_map(|(_, table)| table.iter().copied())
    }

    /// Command `id`'s default key under these options, `default` being its usual one.
    pub fn default_for<'a>(self, id: &str, default: Option<&'a str>) -> Option<&'a str> {
        self.changes().find(|(c, _)| *c == id).map_or(default, |(_, key)| key)
    }
}

/// Rewrite the shortcuts of a settings file as they are stored now: word-named punctuation keys
/// become symbols and the arrows their full names. A key written that way used to be another key
/// than the default it equals, so, as when it is assigned now, the default's owner loses it (the
/// key already ran the command it was moved to). A shortcut no key press matches is dropped; the
/// list returned names those (path from the top of the file, value).
pub(super) fn migrate_stored(p: &mut super::Preferences) -> Vec<(Vec<String>, String)> {
    let mut dropped: Vec<(Vec<String>, String)> = Vec::new();
    let options = p.shortcut_options;
    for (map, id, key) in migrate_bindings(&mut p.shortcuts, &mut p.alternate_shortcuts, options) {
        dropped.push((vec![map.to_string(), id], key));
    }
    for (name, set) in &mut p.shortcut_sets {
        for (map, id, key) in migrate_bindings(&mut set.shortcuts, &mut set.alternate_shortcuts, options) {
            dropped.push((vec!["shortcutSets".to_string(), name.clone(), map.to_string(), id], key));
        }
    }
    dropped
}

/// [`migrate_stored`] for one set of bindings: the (map, command, key) dropped.
fn migrate_bindings(
    shortcuts: &mut BTreeMap<String, String>,
    alternates: &mut BTreeMap<String, Vec<String>>,
    options: ShortcutOptions,
) -> Vec<(&'static str, String, String)> {
    let mut dropped = Vec::new();
    let mut moved: Vec<(String, String)> = Vec::new();
    shortcuts.retain(|id, key| {
        if key.is_empty() {
            return true;
        }
        let Some(n) = normalize_shortcut(key) else {
            dropped.push(("shortcuts", id.clone(), std::mem::take(key)));
            return false;
        };
        if n != *key {
            moved.push((id.clone(), n.clone()));
            *key = n;
        }
        true
    });
    for (id, keys) in alternates.iter_mut() {
        let mut kept: Vec<String> = Vec::with_capacity(keys.len());
        for key in std::mem::take(keys) {
            let Some(n) = normalize_shortcut(&key) else {
                dropped.push(("alternateShortcuts", id.clone(), key));
                continue;
            };
            if n != key {
                moved.push((id.clone(), n.clone()));
            }
            if !kept.contains(&n) {
                kept.push(n);
            }
        }
        *keys = kept;
    }
    for (id, key) in moved {
        for (other, default) in bindable() {
            let default = options.default_for(other, default);
            if other != id && !is_tool(other) && !shortcuts.contains_key(other) && default.and_then(normalize_shortcut).as_deref() == Some(key.as_str()) {
                shortcuts.insert(other.to_string(), String::new());
            }
        }
    }
    dropped
}

/// Hold-and-release gestures (#249): temporary tools that last while their key is held and give
/// the previous tool back on release. They are bound like shortcuts (Edit › Keyboard Shortcuts ›
/// Tools › Temporary, `edit.keyboardShortcuts`) but held rather than pressed, so they are not
/// commands; the UI reads their keys through [`Preferences::shortcut`]. While a selection or
/// shape is being dragged, the Hand key repositions it instead of panning (Photoshop's Space).
/// The erase key keeps the Brush or Pencil and makes its strokes erase (Photoshop's `~`).
pub const TEMPORARY_TOOLS: &[(&str, &str, &str)] = &[
    ("tools.temporary.hand", "Hand Tool (hold)", "Space"),
    ("tools.temporary.zoomIn", "Zoom In (hold, drag to scrub)", "Cmd+Space"),
    ("tools.temporary.zoomOut", "Zoom Out (hold)", "Alt+Space"),
    ("tools.temporary.erase", "Erase with Brush or Pencil (hold)", "`"),
];

/// Photoshop's second default keys (#3665): (command, key). Each command keeps its main key
/// (the one its menu shows) and answers these as well, as in Photoshop's default set: the
/// legacy function keys F2 Cut, F3 Copy, F4 Paste and Shift+F7 Inverse; Shift+Backspace
/// (Shift+Delete on a Mac) for Fill; ⌘+ beside ⌘= for Zoom In; and off the Mac, Ctrl+F4 beside
/// Ctrl+W for Close (Windows' close-document key; macOS keeps Ctrl+F4 for window focus).
/// Also Alt+Ctrl+0 beside Ctrl+1 for 100% and F9 beside Alt+F9 for Window > Actions (#11396;
/// measured on Windows, so the Mac gets the usual Cmd mapping of the first).
pub const ALTERNATE_SHORTCUTS: &[(&str, &str)] = &[
    ("edit.cut", "F2"),
    ("edit.copy", "F3"),
    ("edit.paste", "F4"),
    ("edit.fill", "Shift+Backspace"),
    ("select.inverse", "Shift+F7"),
    ("view.zoomIn", "Cmd++"),
    ("view.actualPixels", "Cmd+Alt+0"),
    ("window.panel.actions", "F9"),
    #[cfg(not(target_os = "macos"))]
    ("file.close", "Cmd+F4"),
];

/// A command's default alternate keys ([`ALTERNATE_SHORTCUTS`]).
pub fn default_alternates(id: &str) -> impl Iterator<Item = &'static str> + '_ {
    ALTERNATE_SHORTCUTS.iter().filter(move |(c, _)| *c == id).map(|(_, sc)| *sc)
}

/// Keys the system takes before the app sees them (switching apps, closing the window, force
/// quit): `edit.keyboardShortcuts` won't bind them, as Photoshop won't. `sc` is in our notation,
/// where `Cmd` is Ctrl off the Mac.
pub fn reserved_shortcut(sc: &str) -> bool {
    let Some(n) = normalize_shortcut(sc) else { return false };
    let reserved: &[&str] = if cfg!(target_os = "macos") {
        &["Cmd+Tab", "Cmd+Shift+Tab", "Cmd+Alt+Escape", "Cmd+`"]
    } else if cfg!(target_os = "windows") {
        &["Alt+Tab", "Alt+Shift+Tab", "Alt+F4", "Cmd+Alt+Delete", "Cmd+Escape", "Cmd+Shift+Escape"]
    } else {
        // Linux and the BSDs: window switching and closing, and the virtual consoles.
        &[
            "Alt+Tab",
            "Alt+Shift+Tab",
            "Alt+F4",
            "Cmd+Alt+Delete",
            "Cmd+Alt+F1",
            "Cmd+Alt+F2",
            "Cmd+Alt+F3",
            "Cmd+Alt+F4",
            "Cmd+Alt+F5",
            "Cmd+Alt+F6",
            "Cmd+Alt+F7",
            "Cmd+Alt+F8",
            "Cmd+Alt+F9",
            "Cmd+Alt+F10",
            "Cmd+Alt+F11",
            "Cmd+Alt+F12",
        ]
    };
    reserved.iter().filter_map(|r| normalize_shortcut(r)).any(|r| r == n)
}

/// What a bindable id is: a command (the engine's or the shell's), a tool, or a held tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindKind {
    Command,
    Tool,
    Hold,
}

/// Every bindable id: (id, label, menu path, default key, kind). The engine's commands, the
/// shell's ([`crate::shell_commands::SHELL_COMMANDS`]), the tools and the held temporary tools,
/// so Edit › Keyboard Shortcuts works the same with or without the app's UI. A command without a
/// menu is listed under its panel ([`crate::panel_commands`]).
pub fn bindable_items() -> impl Iterator<Item = (&'static str, &'static str, &'static [&'static str], Option<&'static str>, BindKind)> {
    let menu = |id: &str, menu: &'static [&'static str]| if menu.is_empty() { crate::panel_commands::panel_menu(id).unwrap_or(menu) } else { menu };
    let engine = crate::command_specs().iter().map(move |c| (c.id, c.label, menu(c.id, c.menu), c.shortcut, BindKind::Command));
    let shell = crate::shell_commands::SHELL_COMMANDS.iter().map(move |c| (c.0, c.1, menu(c.0, c.2), c.3, BindKind::Command));
    let tools = crate::shell_commands::TOOLS.iter().map(|t| (t.0, t.1, &["Tools"][..], t.2, BindKind::Tool));
    let hold = TEMPORARY_TOOLS.iter().map(|t| (t.0, t.1, &["Tools", "Temporary"][..], Some(t.2), BindKind::Hold));
    engine.chain(shell).chain(tools).chain(hold)
}

/// Every bindable id with its default.
pub(super) fn bindable() -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
    let shell = crate::shell_commands::SHELL_COMMANDS.iter().map(|c| (c.0, c.3)).chain(crate::shell_commands::TOOLS.iter().map(|t| (t.0, t.2)));
    crate::command_specs().iter().map(|c| (c.id, c.shortcut)).chain(shell).chain(TEMPORARY_TOOLS.iter().map(|t| (t.0, Some(t.2))))
}

pub(super) fn is_tool(id: &str) -> bool {
    crate::shell_commands::tool_default(id).is_some()
}

/// Shortcuts bound to more than one command: (shortcut, ids). `bindings` are (id, shortcut).
pub fn conflicts<'a>(bindings: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<(String, Vec<String>)> {
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, sc) in bindings {
        if let Some(n) = normalize_shortcut(sc) {
            by.entry(n).or_default().push(id.to_string());
        }
    }
    by.into_iter().filter(|(_, ids)| ids.len() > 1).collect()
}
