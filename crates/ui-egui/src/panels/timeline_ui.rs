//! Window › Timeline: the document timeline, laid out like Photoshop's Timeline panel for paint and
//! cleanup work. A frame ruler numbered from the timeline's start number (1001 for a plate) with a
//! playhead to click or drag, zoom and scroll; the work area's brackets; transport (first,
//! previous, play/pause, next, last, loop); one track per video layer, with a tick on each painted
//! frame; a panel menu; and, with Enable Timeline Shortcut Keys, Space, the arrows, Home and End.
//! Docked full width along the bottom of the window by default, or floating.
//!
//! Every action runs an engine `timeline.*` (or layer) command, so the control channel drives the
//! timeline the same way. Render Video… runs File › Export › Render Video… in the range and format
//! chosen next to it.

use egui::{Align2, Color32, FontId, PointerButton, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};
use photocraft_doc::{DocId, LayerId, Timeline};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::theme::Tokens;

mod clips;
pub mod onion;
pub mod render_ui;

pub use onion::{OnionSkin, PlaybackResolution};

/// The image format Render Video writes each frame in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RenderFormat {
    #[default]
    Png,
    Jpg,
    Exr,
}

impl RenderFormat {
    /// Every format, with the name the Timeline's format dropdown shows.
    pub const OPTIONS: [(RenderFormat, &'static str); 3] = [(RenderFormat::Png, "PNG"), (RenderFormat::Jpg, "JPG"), (RenderFormat::Exr, "OpenEXR")];

    /// The `format` param of `file.export.renderVideo`, which is also the frames' extension.
    pub fn ext(self) -> &'static str {
        match self {
            RenderFormat::Png => "png",
            RenderFormat::Jpg => "jpg",
            RenderFormat::Exr => "exr",
        }
    }
}

/// The frames Render Video writes from the panel and from File › Export › Render Video….
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderRange {
    /// The work area.
    #[default]
    WorkArea,
    /// Every frame of the timeline.
    All,
    /// From one frame number to another, set in Render Video's settings.
    Custom,
}

impl RenderRange {
    pub const OPTIONS: [(RenderRange, &'static str); 3] =
        [(RenderRange::WorkArea, "Work Area"), (RenderRange::All, "All Frames"), (RenderRange::Custom, "Custom")];

    /// The `range` param of `file.export.renderVideo` (a custom range is its `from` and `to`).
    pub fn param(self) -> &'static str {
        match self {
            RenderRange::WorkArea | RenderRange::Custom => "workArea",
            RenderRange::All => "all",
        }
    }
}

/// How the ruler and the frame field count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Numbers {
    /// From the timeline's start number (1001 for a plate).
    #[default]
    Plate,
    /// From 1.
    OneBased,
    /// Hours, minutes, seconds and frames.
    Timecode,
}

impl Numbers {
    pub const OPTIONS: [(Numbers, &'static str); 3] =
        [(Numbers::Plate, "Plate Numbers"), (Numbers::OneBased, "Frames from 1"), (Numbers::Timecode, "Timecode")];

    /// The number frame 0 has.
    fn base(self, tl: &Timeline) -> i64 {
        match self {
            Numbers::Plate => tl.start_number,
            Numbers::OneBased => 1,
            Numbers::Timecode => 0,
        }
    }

    /// Number `n` (counted from [`Self::base`]) as shown.
    fn text(self, n: i64, tl: &Timeline) -> String {
        match self {
            Numbers::Timecode => timecode(n, tl.fps),
            _ => n.to_string(),
        }
    }

    /// A typed number, or `None` for text that isn't one.
    fn parse(self, text: &str, tl: &Timeline) -> Option<i64> {
        match self {
            Numbers::Timecode => parse_timecode(text, tl.fps),
            _ => text.trim().parse().ok(),
        }
    }
}

/// The whole frames a second counts in timecode: 24 for 23.976.
fn timecode_rate(fps: f32) -> i64 {
    if fps.is_finite() { (fps.round() as i64).max(1) } else { 30 }
}

/// Frame `n` as hh:mm:ss:ff.
fn timecode(n: i64, fps: f32) -> String {
    let rate = timecode_rate(fps);
    let (sign, n) = if n < 0 { ("-", n.saturating_neg()) } else { ("", n) };
    let (s, f) = (n / rate, n % rate);
    format!("{sign}{:02}:{:02}:{:02}:{f:02}", s / 3600, s / 60 % 60, s % 60)
}

/// The frame a timecode names; fewer fields leave the larger ones out (`12:05` is 12 s 5 frames),
/// and a bare number is a frame.
fn parse_timecode(text: &str, fps: f32) -> Option<i64> {
    let rate = timecode_rate(fps);
    let parts = text.trim().split(':').map(|p| p.trim().parse::<u32>().ok()).collect::<Option<Vec<u32>>>()?;
    let (frames, rest) = parts.split_last()?;
    if rest.len() > 3 {
        return None;
    }
    let seconds = rest.iter().try_fold(0i64, |acc, p| acc.checked_mul(60)?.checked_add(i64::from(*p)))?;
    seconds.checked_mul(rate)?.checked_add(i64::from(*frames))
}

/// Play/Pause: the panel's play button, and a command keys can be bound to.
pub const PLAY_PAUSE: &str = "timeline.playPause";
/// Go to Frame…: the frame field takes the keyboard.
pub const GO_TO_FRAME: &str = "timeline.goToFrame";
/// Onion Skin on and off.
pub const ONION_SKIN: &str = "timeline.toggleOnionSkin";

/// The commands Edit › Keyboard Shortcuts lists under Timeline. None has a key of its own: any can
/// be bound there, and Enable Timeline Shortcut Keys gives the panel Photoshop's keys
/// ([`TIMELINE_KEYS`]).
pub const SHORTCUT_COMMANDS: [(&str, &str); 14] = [
    (PLAY_PAUSE, "Play/Pause"),
    (GO_TO_FRAME, "Go to Frame…"),
    (ONION_SKIN, "Onion Skin"),
    ("layer.videoLayers.splitAtPlayhead", "Split at Playhead"),
    ("timeline.previousFrame", "Previous Frame"),
    ("timeline.nextFrame", "Next Frame"),
    ("timeline.back10Frames", "Back 10 Frames"),
    ("timeline.forward10Frames", "Forward 10 Frames"),
    ("timeline.firstFrame", "First Frame"),
    ("timeline.lastFrame", "Last Frame"),
    ("timeline.setWorkAreaStart", "Set Start of Work Area"),
    ("timeline.setWorkAreaEnd", "Set End of Work Area"),
    ("timeline.resetWorkArea", "Reset Work Area"),
    ("timeline.toggleLoop", "Loop Playback"),
];

/// The keys Enable Timeline Shortcut Keys gives the timeline, as in Photoshop. ⇧ first:
/// `consume_key` ignores an extra ⇧. A tap of Space plays and pauses ([`space`]).
const TIMELINE_KEYS: [(egui::Modifiers, egui::Key, &str); 6] = [
    (egui::Modifiers::SHIFT, egui::Key::ArrowLeft, "timeline.back10Frames"),
    (egui::Modifiers::SHIFT, egui::Key::ArrowRight, "timeline.forward10Frames"),
    (egui::Modifiers::NONE, egui::Key::ArrowLeft, "timeline.previousFrame"),
    (egui::Modifiers::NONE, egui::Key::ArrowRight, "timeline.nextFrame"),
    (egui::Modifiers::NONE, egui::Key::Home, "timeline.firstFrame"),
    (egui::Modifiers::NONE, egui::Key::End, "timeline.lastFrame"),
];

// Layout, in points.
const HEADER_W: f32 = 190.0;
const RULER_H: f32 = 22.0;
const WORK_H: f32 = 10.0;
const ROW_H: f32 = 34.0;
const FOOTER_H: f32 = 28.0;
/// Width of the floating panel.
const FLOAT_W: f32 = 780.0;
/// Most points a frame gets zoomed in.
const MAX_ZOOM: f32 = 96.0;
/// A video layer's clip.
const CLIP: Color32 = Color32::from_rgb(104, 90, 178);
/// The playhead.
const PLAYHEAD: Color32 = Color32::from_rgb(232, 72, 72);

/// Timeline Settings… while its dialog is open.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsDraft {
    pub fps: f32,
    pub start_number: i64,
}

/// A layer's row in the panel: a video layer's clip, or a still layer's frame range.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub layer: u64,
    pub name: String,
    pub visible: bool,
    /// A video layer, else a still one.
    pub video: bool,
    /// Footage frames.
    pub frames: usize,
    /// The timeline frames it shows on, `first..end`; a clip may begin before the timeline.
    pub span: (i64, i64),
    /// The timeline frames its footage would cover untrimmed.
    pub footage: (i64, i64),
    /// Timeline frames painted over: those Restore Frame would change.
    pub altered: Vec<usize>,
    /// Show Altered Video is off: it shows its original footage.
    pub original: bool,
    /// The clip's start and trims, as `layer.videoLayers.setClip` takes them.
    pub start: i64,
    pub trim_in: i64,
    pub trim_out: Option<i64>,
    /// Footage frames per timeline frame.
    pub speed: f32,
    /// A still layer limited to some frames.
    pub ranged: bool,
}

/// Timeline panel view state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineUi {
    pub open: bool,
    /// Playing back (the playhead follows the clock at the frame rate).
    #[serde(default)]
    pub playing: bool,
    /// Where playback counts from: the egui time (seconds) and the frame shown then. Cleared when
    /// playback starts; set again whenever something else moves the playhead.
    #[serde(default, skip)]
    pub play_anchor: Option<(f64, usize)>,
    /// The frame playback last asked for, to notice when something else moved the playhead.
    #[serde(default, skip)]
    pub play_frame: Option<usize>,
    /// The format Render Video writes, from the panel's Render button and from File › Export ›
    /// Render Video… alike, unless the caller names one.
    #[serde(default)]
    pub render_format: RenderFormat,
    /// The frames Render Video writes, likewise.
    #[serde(default)]
    pub render_range: RenderRange,
    /// Docked full width along the bottom of the window (the default), else a floating panel.
    #[serde(default = "on")]
    pub docked: bool,
    /// Panel menu › Enable Timeline Shortcut Keys: Space, ← / →, ⇧← / ⇧→, Home and End drive the
    /// timeline while the panel is open ([`TIMELINE_KEYS`]). On by default, as in Photoshop.
    #[serde(default = "on")]
    pub shortcut_keys: bool,
    /// Points per frame on the ruler; `None` fits every frame in the panel.
    #[serde(default)]
    pub zoom: Option<f32>,
    /// The frame at the ruler's left edge (fractional while zoomed in).
    #[serde(default)]
    pub scroll: f32,
    /// Timeline Settings… while its dialog is open.
    #[serde(default, skip)]
    pub settings: Option<SettingsDraft>,
    /// Go To › Frame…: the frame field takes the keyboard on the next frame.
    #[serde(default, skip)]
    pub focus_frame: bool,
    /// How the ruler and the frame field count.
    #[serde(default)]
    pub numbers: Numbers,
    /// The resolution playback shows frames at.
    #[serde(default)]
    pub playback_resolution: PlaybackResolution,
    #[serde(default)]
    pub onion: OnionSkin,
    /// A row for every still layer too, not only those limited to some frames.
    #[serde(default)]
    pub all_layers: bool,
    /// Render Video…'s settings while their window is open.
    #[serde(default, skip)]
    pub render: Option<render_ui::RenderSettings>,
    /// A press of Space that may be a tap: when it came, and whether something used it since.
    #[serde(default, skip)]
    space: Option<(f64, bool)>,
    /// Each track's painted frames, and the document revision they were found at.
    #[serde(default, skip)]
    altered: Vec<(u64, Vec<usize>)>,
    #[serde(default, skip)]
    altered_at: Option<(DocId, u64)>,
}

fn on() -> bool {
    true
}

impl Default for TimelineUi {
    fn default() -> Self {
        TimelineUi {
            open: false,
            playing: false,
            play_anchor: None,
            play_frame: None,
            render_format: RenderFormat::default(),
            render_range: RenderRange::default(),
            docked: true,
            shortcut_keys: true,
            zoom: None,
            scroll: 0.0,
            settings: None,
            focus_frame: false,
            numbers: Numbers::default(),
            playback_resolution: PlaybackResolution::default(),
            onion: OnionSkin::default(),
            all_layers: false,
            render: None,
            space: None,
            altered: Vec::new(),
            altered_at: None,
        }
    }
}

/// Menu checkmark for Window › Timeline.
pub fn checked(app: &PhotocraftApp, id: &str) -> Option<bool> {
    match id {
        "window.panel.timeline" => Some(app.ui.timeline.open),
        ONION_SKIN => Some(app.ui.timeline.onion.on),
        _ => None,
    }
}

/// Ids this module owns (for parity / enablement).
pub fn handles(id: &str) -> bool {
    matches!(id, "window.panel.timeline" | PLAY_PAUSE | GO_TO_FRAME | ONION_SKIN)
}

/// Toggle the Timeline panel; Play/Pause, Go to Frame…, Onion Skin and Render Video…'s settings.
pub fn menu(app: &mut PhotocraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    match id {
        "window.panel.timeline" => {
            app.ui.timeline.open = !app.ui.timeline.open;
            Some(Ok(json!({ "open": app.ui.timeline.open })))
        }
        PLAY_PAUSE => Some(play_pause(app)),
        GO_TO_FRAME => Some(match app.session.active() {
            Some(d) if d.doc.timeline.is_some() => {
                app.ui.timeline.open = true;
                app.ui.timeline.playing = false;
                app.ui.timeline.focus_frame = true;
                Ok(json!({ "open": true }))
            }
            _ => Err("the document has no timeline".into()),
        }),
        ONION_SKIN => {
            app.ui.timeline.onion.on = !app.ui.timeline.onion.on;
            Some(Ok(json!({ "onionSkin": app.ui.timeline.onion })))
        }
        // Without params Render Video… asks for its settings first.
        "file.export.renderVideo" if cfg!(not(target_arch = "wasm32")) && params.as_object().is_none_or(serde_json::Map::is_empty) => Some(render_ui::open(app)),
        _ => None,
    }
}

/// The panel's playback state with the engine's timeline: `{playing, open, docked, shortcutKeys,
/// renderFormat, renderRange, timeline}` (`timeline` is null without a document timeline).
pub fn state(app: &PhotocraftApp) -> Value {
    let timeline = app.session.active().map_or(Value::Null, |d| photocraft_engine::timeline_json(&d.doc, false));
    json!({
        "playing": app.ui.timeline.playing,
        "open": app.ui.timeline.open,
        "docked": app.ui.timeline.docked,
        "shortcutKeys": app.ui.timeline.shortcut_keys,
        "renderFormat": app.ui.timeline.render_format,
        "renderRange": app.ui.timeline.render_range,
        "timeline": timeline,
    })
}

/// Adds the panel's `playing` to an engine reply's `timeline` (`timeline.info` and the other
/// `timeline.*` commands over the control channel): the engine has the timeline, the panel plays it.
pub fn with_playing(app: &PhotocraftApp, mut reply: Value) -> Value {
    if let Some(t) = reply.get_mut("timeline").and_then(Value::as_object_mut) {
        t.insert("playing".into(), json!(app.ui.timeline.playing));
    }
    reply
}

/// The control method `timeline.play`: the Timeline panel's Play. Opens the panel, whose frame
/// loop moves the playhead, and starts from the current frame; with Loop Playback off and the
/// playhead on the work area's last frame, from the work area's first.
pub fn play(app: &mut PhotocraftApp) -> Result<Value, String> {
    let document = app.session.active().ok_or("no document")?;
    let Some(t) = document.doc.timeline.clone() else {
        return Err("the document has no timeline (Create Video Timeline, or load footage)".into());
    };
    let work = t.work_frames();
    if !t.loop_playback && t.current + 1 >= work.end {
        app.run("timeline.setFrame", json!({ "frame": work.start }))?;
    }
    app.ui.timeline.open = true;
    app.ui.timeline.playing = true;
    app.ui.timeline.play_anchor = None;
    Ok(state(app))
}

/// Play/Pause: pause while playing, else [`play`].
pub fn play_pause(app: &mut PhotocraftApp) -> Result<Value, String> {
    if app.ui.timeline.playing {
        app.ui.timeline.playing = false;
        return Ok(state(app));
    }
    play(app)
}

/// The control method `timeline.stop {rewind?}`: pauses at the current frame; `rewind: true`
/// also goes back to the first frame.
pub fn stop(app: &mut PhotocraftApp, p: &Value) -> Result<Value, String> {
    let rewind = match p.get("rewind") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("`rewind` must be true or false".into()),
    };
    app.ui.timeline.playing = false;
    if rewind {
        app.run("timeline.setFrame", json!({ "frame": 0 }))?;
    }
    Ok(state(app))
}

/// The frame playback shows at `now`, and whether playback goes on: counted at the timeline's
/// rate from where playback started, or from where the playhead was moved to since, inside the
/// work area. It loops there, or with Loop Playback off stops on its last frame. A frame that
/// takes longer to show than the rate allows (a large float plate) makes playback skip frames,
/// not slow down.
fn playback_frame(ui: &mut TimelineUi, t: &Timeline, now: f64) -> (usize, bool) {
    let work = t.work_frames();
    let (start, from) = match ui.play_anchor {
        Some(anchor) if ui.play_frame == Some(t.current) => anchor,
        // Just started, or Next Frame, a command or the channel moved the playhead. Outside the
        // work area playback starts at its first frame.
        _ => {
            let from = if work.contains(&t.current) { t.current } else { work.start };
            let anchor = (now, from);
            ui.play_anchor = Some(anchor);
            anchor
        }
    };
    let elapsed = now - start;
    let elapsed = if elapsed.is_finite() { elapsed.max(0.0) } else { 0.0 };
    // `as` saturates, so a clock running for days cannot wrap.
    let advanced = (elapsed * f64::from(t.fps.max(1.0))).floor() as usize;
    let offset = from.saturating_sub(work.start).saturating_add(advanced);
    let len = work.len().max(1);
    let (next, more) = if t.loop_playback {
        (work.start + offset % len, true)
    } else if offset >= len - 1 {
        (work.end - 1, false)
    } else {
        (work.start + offset, true)
    };
    ui.play_frame = Some(next);
    (next, more)
}

/// Why the playhead waits while a canvas gesture changes the frame it shows.
pub const PINNED: &str = "a stroke is being drawn on this frame; finish it first";

/// Keeps the playhead on its frame while a gesture that edits its pixels is under way, so the edit
/// lands where it started whatever asks for another frame. Run after every canvas event, each
/// frame and before each control request: a gesture can also end by Esc or a tool switch.
pub fn pin_playhead(app: &mut PhotocraftApp) {
    use crate::state::Tool;
    let edits = |t: Tool| t.is_brushlike() || matches!(t, Tool::Gradient | Tool::Patch | Tool::ContentAwareMove | Tool::Move);
    let busy = app.live_stroke.is_some() || app.drag.as_ref().is_some_and(|d| edits(d.tool));
    app.session.playhead_pinned = busy.then_some(PINNED);
}

/// Playback: the playhead follows the clock at the frame rate ([`playback_frame`]).
fn tick(app: &mut PhotocraftApp, ctx: &egui::Context) {
    pin_playhead(app);
    if !app.ui.timeline.playing {
        return;
    }
    let Some(t) = app.session.active().and_then(|d| d.doc.timeline.clone()) else {
        app.ui.timeline.playing = false;
        return;
    };
    let now = ctx.input(|i| i.time);
    let (next, more) = playback_frame(&mut app.ui.timeline, &t, now);
    if next != t.current
        && let Err(e) = app.run("timeline.setFrame", json!({ "frame": next as u64 }))
    {
        // Say why instead of playing silently on one frame.
        app.ui.timeline.playing = false;
        report(app, e);
        return;
    }
    if more {
        ctx.request_repaint();
    } else {
        app.ui.timeline.playing = false;
    }
}

fn report(app: &mut PhotocraftApp, e: String) {
    app.ui.status = e;
    app.ui.status_error = true;
}

/// Whether Enable Timeline Shortcut Keys has the keys now: on, a timeline in the active document,
/// and nobody typing: not in a field, not on the canvas, no Type tool.
pub fn keys_active(app: &PhotocraftApp, ctx: &egui::Context) -> bool {
    app.ui.timeline.shortcut_keys
        && !ctx.text_edit_focused()
        && app.ui.text_edit.is_none()
        && !app.ui.tool.is_type()
        && app.session.active().is_some_and(|d| d.doc.timeline.is_some())
}

/// Enable Timeline Shortcut Keys: a tap of Space plays and pauses, ← / → step a frame (⇧ ten),
/// Home / End go to the first / last frame, ahead of the Move tool's nudge; Free Transform keeps
/// its arrows. Page Up and Page Down do nothing rather than scroll the canvas out of view.
/// Returns true when a key was used.
pub fn keys(app: &mut PhotocraftApp, ctx: &egui::Context) -> bool {
    if !keys_active(app, ctx) || app.ui.transform.is_some() {
        app.ui.timeline.space = None;
        return false;
    }
    if space(app, ctx) {
        return true;
    }
    for (mods, key, id) in TIMELINE_KEYS {
        // ⌘ and ⌥ with these keys are other commands (⌥ duplicates with the Move tool).
        if ctx.input(|i| i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt) {
            break;
        }
        if ctx.input_mut(|i| i.consume_key(mods, key)) {
            app.ui.timeline.playing = false;
            if let Err(e) = app.run(id, json!({})) {
                report(app, e);
            }
            return true;
        }
    }
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::PageUp) | i.consume_key(egui::Modifiers::NONE, egui::Key::PageDown))
}

/// Longest a press of Space is a tap, in seconds.
const TAP: f64 = 0.4;

/// A tap of Space plays and pauses; held, Space is the Hand tool, and a drag with it (or any other
/// press meanwhile) means it wasn't a tap. Returns true when Space did something.
fn space(app: &mut PhotocraftApp, ctx: &egui::Context) -> bool {
    use egui::{Event, Key, Modifiers};
    let now = ctx.input(|i| i.time);
    let (pressed, released, busy) = ctx.input(|i| {
        let mut pressed = false;
        let mut released = false;
        let mut busy = i.pointer.any_down() || !i.modifiers.is_none();
        for e in &i.events {
            match e {
                Event::Key { key: Key::Space, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none() => pressed = true,
                Event::Key { key: Key::Space, pressed: false, .. } => released = true,
                Event::Key { pressed: true, repeat: false, .. } | Event::PointerButton { pressed: true, .. } => busy = true,
                _ => {}
            }
        }
        (pressed, released, busy)
    });
    let mut used = false;
    if pressed {
        // Not for a button that has the keyboard focus.
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space));
        app.ui.timeline.space = Some((now, false));
        used = true;
    }
    if let Some((since, other)) = &mut app.ui.timeline.space {
        *other |= busy;
        if released {
            let tap = !*other && now - *since <= TAP;
            app.ui.timeline.space = None;
            if tap {
                if let Err(e) = play_pause(app) {
                    report(app, e);
                }
                return true;
            }
        }
    }
    used
}

/// Whether the arrow keys may move the layers the Move tool would: never a video layer, where a
/// stray press shifted the whole plate by a pixel. With a timeline the arrows step frames.
pub fn may_nudge(app: &PhotocraftApp) -> bool {
    fn video(l: &photocraft_doc::Layer) -> bool {
        l.video.is_some() || l.children().is_some_and(|c| c.iter().any(video))
    }
    let Some(st) = app.session.active() else { return true };
    if st.doc.selection.is_some() || app.ui.transform.is_some() {
        return true;
    }
    !photocraft_engine::layer_multi_cmds::move_targets(&st.doc, &st.selected_layers()).iter().any(|id| st.doc.layer(*id).is_some_and(video))
}

/// The active document's video layers and the still ones limited to some frames (every still one
/// with Show All Layers), top first, with their painted frames. Those are compared with the
/// footage again once the document has changed and settled: not while playback or a drag
/// (scrubbing, painting) changes it every frame.
fn tracks(app: &mut PhotocraftApp, ctx: &egui::Context) -> Vec<Track> {
    let Some(st) = app.session.active() else { return Vec::new() };
    let at = (st.doc.id, st.revision);
    let settled = !app.ui.timeline.playing && !ctx.input(|i| i.pointer.any_down());
    let fresh = settled && app.ui.timeline.altered_at != Some(at);
    let (fps, duration) = st.doc.timeline.as_ref().map_or((30.0, 1), |t| (t.fps, i64::try_from(t.duration).unwrap_or(i64::MAX)));
    let all = app.ui.timeline.all_layers;
    let known = &app.ui.timeline.altered;
    let tracks: Vec<Track> = st
        .doc
        .walk()
        .into_iter()
        .rev()
        .filter_map(|(_, _, l)| {
            let Some(v) = l.video.as_ref() else {
                let r = l.frame_range;
                if r.is_none() && (!all || l.is_group()) {
                    return None;
                }
                let clip = |f: usize| i64::try_from(f).unwrap_or(i64::MAX).min(duration - 1);
                let span = r.map_or((0, duration), |r| (clip(r.first), clip(r.last) + 1));
                return Some(Track {
                    layer: l.id.0,
                    name: l.name.clone(),
                    visible: l.visible,
                    video: false,
                    frames: 1,
                    span,
                    footage: span,
                    altered: Vec::new(),
                    original: false,
                    start: 0,
                    trim_in: 0,
                    trim_out: None,
                    speed: 1.0,
                    ranged: r.is_some(),
                });
            };
            let altered = if fresh {
                photocraft_engine::altered_timeline_frames(&st.doc, l)
            } else {
                known.iter().find(|(id, _)| *id == l.id.0).map(|(_, a)| a.clone()).unwrap_or_default()
            };
            let span = v.span(fps);
            let mut whole = v.clone();
            (whole.trim_in, whole.trim_out) = (0, None);
            let footage = whole.span(fps);
            let small = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
            Some(Track {
                layer: l.id.0,
                name: l.name.clone(),
                visible: l.visible,
                video: true,
                frames: v.len(),
                span: (span.start, span.end),
                footage: (footage.start, footage.end),
                altered,
                original: !v.show_altered && v.original_frames.is_some(),
                start: v.start,
                trim_in: small(v.trim_in),
                trim_out: v.trim_out.map(small),
                speed: v.interpret_fps.filter(|f| *f > 0.0 && fps > 0.0).map_or(1.0, |f| f / fps),
                ranged: false,
            })
        })
        .collect();
    if fresh {
        app.ui.timeline.altered = tracks.iter().map(|t| (t.layer, t.altered.clone())).collect();
        app.ui.timeline.altered_at = Some(at);
    }
    tracks
}

/// What the panel shows this frame, gathered first: it can't borrow the app while it draws.
struct View {
    have_doc: bool,
    timeline: Option<Timeline>,
    /// Each track with its thumbnail, and whether its layer is the active one.
    tracks: Vec<(Track, Option<egui::TextureId>, bool)>,
    playing: bool,
    state: TimelineUi,
}

impl View {
    fn of(app: &mut PhotocraftApp, ctx: &egui::Context) -> View {
        let tracks = tracks(app, ctx);
        let doc = app.session.active().map(|d| (d.doc.clone(), d.active_layer));
        let mut rows = Vec::new();
        if let Some((doc, active)) = &doc {
            for track in tracks {
                let thumb = doc.layer(LayerId(track.layer)).map(|l| app.layer_thumb(ctx, doc, l).0);
                let is_active = active.is_some_and(|a| a.0 == track.layer);
                rows.push((track, thumb, is_active));
            }
        }
        View {
            have_doc: doc.is_some(),
            timeline: doc.as_ref().and_then(|(d, _)| d.timeline.clone()),
            tracks: rows,
            playing: app.ui.timeline.playing,
            state: app.ui.timeline.clone(),
        }
    }
}

/// What the panel asked for this frame, applied once it's drawn.
#[derive(Default)]
struct Out {
    /// Commands to run, in order (the first error stops the rest).
    run: Vec<(&'static str, Value)>,
    /// Then menu commands, which may ask something first.
    invoke: Vec<(&'static str, Value)>,
    pause: bool,
    numbers: Option<Numbers>,
    playback_resolution: Option<PlaybackResolution>,
    onion: Option<OnionSkin>,
    all_layers: Option<bool>,
    toggle_play: bool,
    /// `Some(None)` fits every frame.
    zoom: Option<Option<f32>>,
    scroll: Option<f32>,
    render: bool,
    render_format: Option<RenderFormat>,
    render_range: Option<RenderRange>,
    close: bool,
    docked: Option<bool>,
    shortcut_keys: Option<bool>,
    open_settings: bool,
    focus_frame: Option<bool>,
}

impl Out {
    /// A transport command: pauses playback, then runs `id`.
    fn step(&mut self, id: &'static str) {
        self.pause = true;
        self.run.push((id, json!({})));
    }
}

fn apply(app: &mut PhotocraftApp, ctx: &egui::Context, out: Out) {
    let ui = &mut app.ui.timeline;
    if let Some(f) = out.render_format {
        ui.render_format = f;
    }
    if let Some(r) = out.render_range {
        ui.render_range = r;
    }
    if let Some(z) = out.zoom {
        ui.zoom = z;
    }
    if let Some(s) = out.scroll {
        ui.scroll = s;
    }
    if let Some(d) = out.docked {
        ui.docked = d;
    }
    if let Some(k) = out.shortcut_keys {
        ui.shortcut_keys = k;
    }
    if let Some(f) = out.focus_frame {
        ui.focus_frame = f;
    }
    if let Some(n) = out.numbers {
        ui.numbers = n;
    }
    if let Some(r) = out.playback_resolution {
        ui.playback_resolution = r;
    }
    if let Some(o) = out.onion {
        ui.onion = o;
    }
    if let Some(a) = out.all_layers {
        ui.all_layers = a;
    }
    if out.close {
        ui.open = false;
        ui.playing = false;
    }
    if out.pause {
        ui.playing = false;
    }
    for (cmd, p) in out.run {
        if let Err(e) = app.run(cmd, p) {
            report(app, e);
            break;
        }
    }
    for (cmd, p) in out.invoke {
        if let Err(e) = crate::menus::invoke(app, ctx, cmd, p) {
            report(app, e);
            break;
        }
    }
    if out.toggle_play
        && !out.pause
        && let Err(e) = play_pause(app)
    {
        report(app, e);
    }
    if out.open_settings
        && let Some(t) = app.session.active().and_then(|d| d.doc.timeline.as_ref())
    {
        app.ui.timeline.settings = Some(SettingsDraft { fps: t.fps, start_number: t.start_number });
    }
    if out.render
        && let Err(e) = render_ui::open(app)
    {
        report(app, e);
    }
}

/// The floating panel, Timeline Settings…, Render Video…'s settings and playback. Call every frame.
pub fn windows(app: &mut PhotocraftApp, ctx: &egui::Context) {
    pin_playhead(app);
    render_ui::window(app, ctx);
    onion::stopped(app);
    if !app.ui.timeline.open {
        return;
    }
    if !app.ui.timeline.docked {
        let view = View::of(app, ctx);
        let mut out = Out::default();
        crate::analysis_ui::panel_window(app, ctx, "timeline", tl!("Timeline"), vec2(0.0, 520.0), FLOAT_W, |ui| body(ui, &view, &mut out, true));
        apply(app, ctx, out);
    }
    settings_window(app, ctx);
    tick(app, ctx);
}

/// The docked panel: full width along the bottom of the window, above the status bar, sized with
/// its top edge. Call before the side panels and the canvas take their room.
pub fn dock(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    if !app.ui.timeline.open || !app.ui.timeline.docked {
        return;
    }
    let ctx = ui.ctx().clone();
    let view = View::of(app, &ctx);
    let mut out = Out::default();
    let t = Tokens::get(&ctx);
    let rows = view.tracks.len().clamp(1, 4) as f32;
    let height = 36.0 + RULER_H + WORK_H + rows * ROW_H + FOOTER_H + 40.0;
    egui::Panel::bottom("timeline-dock")
        .resizable(true)
        .default_size(height)
        .size_range(150.0..=640.0)
        .frame(egui::Frame::NONE.fill(t.dock).inner_margin(egui::Margin::symmetric(8, 4)))
        .show(ui, |ui| body(ui, &view, &mut out, false));
    apply(app, &ctx, out);
}

/// Timeline Settings…: frame rate and start number.
fn settings_window(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let Some(mut draft) = app.ui.timeline.settings.clone() else { return };
    let (mut ok, mut cancel) = (false, false);
    egui::Window::new(tl!("Timeline Settings")).id(egui::Id::unique("timeline-settings")).collapsible(false).resizable(false).show(ctx, |ui| {
        egui::Grid::new("timeline-settings-grid").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            ui.label(tl!("Frame Rate"));
            ui.add(egui::DragValue::new(&mut draft.fps).range(0.01..=1000.0).speed(0.05).max_decimals(3).suffix(" fps"));
            ui.end_row();
            ui.label(tl!("Start Number"));
            ui.add(egui::DragValue::new(&mut draft.start_number).range(-photocraft_doc::MAX_START_NUMBER..=photocraft_doc::MAX_START_NUMBER).speed(1.0));
            ui.end_row();
        });
        ui.weak(tl!("The number the first frame shows: 1001 for most plates."));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ok = crate::widgets::primary_button(ui, tl!("OK"), 80.0).clicked();
            cancel = crate::widgets::secondary_button(ui, tl!("Cancel"), 80.0).clicked();
        });
    });
    if ok {
        if let Err(e) = app.run("timeline.setProps", json!({ "fps": draft.fps, "startNumber": draft.start_number })) {
            report(app, e);
        }
        app.ui.timeline.settings = None;
    } else if cancel || app.session.active().is_none_or(|d| d.doc.timeline.is_none()) {
        app.ui.timeline.settings = None;
    } else {
        app.ui.timeline.settings = Some(draft);
    }
}

/// The ruler's geometry: frame `f` spans `x(f)..x(f + 1)`.
#[derive(Clone, Copy)]
struct Geo {
    left: f32,
    width: f32,
    /// Points per frame.
    ppf: f32,
    /// The frame at the left edge.
    scroll: f32,
    duration: usize,
}

impl Geo {
    fn new(left: f32, width: f32, tl: &Timeline, state: &TimelineUi) -> Geo {
        let duration = tl.duration.max(1);
        let fit = width / duration as f32;
        let ppf = state.zoom.map_or(fit, |z| z.clamp(fit.min(MAX_ZOOM), MAX_ZOOM.max(fit)));
        let mut geo = Geo { left, width, ppf, scroll: 0.0, duration };
        geo.scroll = if state.scroll.is_finite() { state.scroll.clamp(0.0, geo.max_scroll()) } else { 0.0 };
        geo
    }

    fn right(&self) -> f32 {
        self.left + self.width
    }

    /// Points per frame with every frame shown.
    fn fit(&self) -> f32 {
        self.width / self.duration as f32
    }

    fn max_scroll(&self) -> f32 {
        (self.duration as f32 - self.width / self.ppf).max(0.0)
    }

    /// Screen x of frame position `frame` (`f + 0.5` is the middle of frame `f`).
    fn x(&self, frame: f32) -> f32 {
        self.left + (frame - self.scroll) * self.ppf
    }

    /// The frame under screen x, kept in the timeline.
    fn frame_at(&self, x: f32) -> usize {
        let f = ((x - self.left) / self.ppf + self.scroll).floor();
        if f.is_finite() { (f.max(0.0) as usize).min(self.duration - 1) } else { 0 }
    }

    /// The frame boundary nearest screen x, `0..=duration` (the work area's brackets sit on them).
    fn boundary_at(&self, x: f32) -> usize {
        let b = ((x - self.left) / self.ppf + self.scroll).round();
        if b.is_finite() { (b.max(0.0) as usize).min(self.duration) } else { 0 }
    }

    /// The timeline columns of a row.
    fn area(&self, y: egui::Rangef) -> Rect {
        Rect::from_x_y_ranges(self.left..=self.right(), y)
    }

    /// Zoom to `ppf` keeping frame position `anchor` where it is on screen: the new zoom (`None`
    /// once every frame fits) and scroll.
    fn zoomed(&self, ppf: f32, anchor: f32) -> (Option<f32>, f32) {
        let fit = self.fit();
        let ppf = ppf.clamp(fit.min(MAX_ZOOM), MAX_ZOOM.max(fit));
        if ppf <= fit * 1.001 {
            return (None, 0.0);
        }
        let offset = (anchor - self.scroll) * self.ppf;
        let scroll = (anchor - offset / ppf).clamp(0.0, (self.duration as f32 - self.width / ppf).max(0.0));
        (Some(ppf), scroll)
    }

    /// Where zooming with the buttons and slider keeps still: the playhead when it's in view,
    /// else the middle of the ruler.
    fn zoom_anchor(&self, current: usize) -> f32 {
        let x = self.x(current as f32 + 0.5);
        if (self.left..=self.right()).contains(&x) { current as f32 + 0.5 } else { self.scroll + self.width / self.ppf / 2.0 }
    }
}

/// Frame numbers apart between ruler labels: 1, 2 or 5 times a power of ten, at least `min_px`
/// points apart.
fn label_step(ppf: f32, min_px: f32) -> i64 {
    let mut decade: i64 = 1;
    loop {
        for m in [1, 2, 5] {
            let step = decade * m;
            if step as f32 * ppf >= min_px || decade >= 1_000_000_000 {
                return step;
            }
        }
        decade *= 10;
    }
}

/// The ruler's ticks between labels: the finest of a tenth, fifth or half of `step` that stays
/// 4 points apart, else none between.
fn minor_step(step: i64, ppf: f32) -> i64 {
    for d in [10, 5, 2] {
        if step % d == 0 && (step / d) as f32 * ppf >= 4.0 {
            return step / d;
        }
    }
    step
}

/// A frame rate as people write it: 24, 23.976, 29.97.
fn fps_text(fps: f32) -> String {
    let s = format!("{fps:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn body(ui: &mut egui::Ui, v: &View, out: &mut Out, floating: bool) {
    let t = Tokens::get(ui.ctx());
    if !floating {
        // A docked panel keeps the size its contents take: fill it exactly, so it neither grows
        // nor shrinks from one frame to the next (the tracks take what the rest leaves).
        ui.set_min_height(ui.available_height());
    }
    transport_row(ui, v, out, &t);
    ui.add_space(2.0);
    if !v.have_doc {
        ui.add_space(6.0);
        ui.weak(tl!("Open a document to use the timeline."));
        return;
    }
    let Some(tl) = &v.timeline else {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            if crate::widgets::primary_button(ui, tl!("Create Video Timeline"), 200.0).clicked() {
                out.run.push(("timeline.create", json!({})));
            }
            ui.add_space(4.0);
            let hint = if v.tracks.iter().any(|(t, ..)| t.video) { tl!("As long and as fast as the video layers") } else { tl!("30 frames @ 30 fps") };
            ui.weak(hint);
        });
        return;
    };
    let full = ui.available_width();
    let left = ui.available_rect_before_wrap().left();
    let header_w = HEADER_W.min(full * 0.35);
    let geo = Geo::new(left + header_w, (full - header_w - 4.0).max(40.0), tl, &v.state);
    // Playing past the edge of a zoomed-in ruler pages it along.
    if v.playing && v.state.zoom.is_some() {
        let x = geo.x(tl.current as f32 + 0.5);
        if !(geo.left..=geo.right()).contains(&x) {
            out.scroll = Some((tl.current as f32).min(geo.max_scroll()));
        }
    }
    let ruler = ruler(ui, v, &geo, tl, out, &t, full);
    work_bar(ui, &geo, tl, out, &t, full);
    let rows = if floating {
        v.tracks.len().clamp(1, 4) as f32 * ROW_H
    } else {
        // The footer and the spacing around it, with room to spare: taking more than the panel
        // has would grow it every frame.
        let footer = FOOTER_H + 3.0 + 2.0 * ui.spacing().item_spacing.y + 12.0;
        (ui.available_height() - footer).max(ROW_H)
    };
    let lanes = track_rows(ui, v, &geo, tl, out, &t, full, rows);
    overlays(ui, &geo, tl, ruler.top(), lanes.bottom());
    wheel(ui, &geo, out, Rect::from_min_max(ruler.min, lanes.max), ruler);
    footer(ui, v, &geo, tl, out);
}

fn transport_row(ui: &mut egui::Ui, v: &View, out: &mut Out, t: &Tokens) {
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        // Not selectable: a drag on the title moves the floating panel.
        ui.add(egui::Label::new(RichText::new(tl!("Timeline")).strong().color(t.text)).selectable(false));
        ui.add_space(6.0);
        let tl = v.timeline.as_ref();
        ui.add_enabled_ui(tl.is_some(), |ui| {
            if crate::icons::button(ui, "chevrons-left", 22.0, false, tl!("First Frame")).clicked() {
                out.step("timeline.firstFrame");
            }
            if crate::icons::button(ui, "chevron-left", 22.0, false, tl!("Previous Frame")).clicked() {
                out.step("timeline.previousFrame");
            }
            let (icon, tip) = if v.playing { ("pause", tl!("Pause")) } else { ("play", tl!("Play")) };
            if crate::icons::button(ui, icon, 24.0, v.playing, tip).clicked() {
                out.toggle_play = true;
            }
            if crate::icons::button(ui, "chevron-right", 22.0, false, tl!("Next Frame")).clicked() {
                out.step("timeline.nextFrame");
            }
            if crate::icons::button(ui, "chevrons-right", 22.0, false, tl!("Last Frame")).clicked() {
                out.step("timeline.lastFrame");
            }
            let looping = tl.is_some_and(|t| t.loop_playback);
            if crate::icons::button(ui, "rotate-cw", 22.0, looping, tl!("Loop Playback")).clicked() {
                out.run.push(("timeline.toggleLoop", json!({})));
            }
            let mut onion = v.state.onion;
            if crate::icons::button(ui, "layers", 22.0, onion.on, tl!("Onion Skin")).clicked() {
                onion.on = !onion.on;
                out.onion = Some(onion);
            }
            let here = tl.map_or(0, |t| i64::try_from(t.current).unwrap_or(0));
            let split = v.tracks.iter().find(|(t, _, active)| *active && t.video && here > t.span.0 && here < t.span.1);
            let split_button = ui.add_enabled_ui(split.is_some(), |ui| crate::icons::button(ui, "scissors", 22.0, false, tl!("Split at Playhead"))).inner;
            if split_button.clicked()
                && let Some((track, ..)) = split
            {
                out.pause = true;
                out.run.push(("layer.videoLayers.splitAtPlayhead", json!({ "layer": track.layer })));
            }
        });
        if v.have_doc && crate::icons::button(ui, "plus", 22.0, false, tl!("Add Footage…")).clicked() {
            out.pause = true;
            out.invoke.push(("layer.videoLayers.newVideoLayerFromFile", json!({})));
        }
        if let Some(tl) = tl {
            ui.separator();
            // The current frame's number: type one and press Enter to go there, or drag.
            let numbers = v.state.numbers;
            let base = numbers.base(tl);
            let shown = |f: usize| base.saturating_add(i64::try_from(f).unwrap_or(i64::MAX));
            let last = shown(tl.duration.saturating_sub(1));
            let mut number = shown(tl.current);
            let field = ui
                .add(
                    egui::DragValue::new(&mut number)
                        .range(base..=last)
                        .speed(0.25)
                        .update_while_editing(false)
                        .custom_formatter(|n, _| numbers.text(n as i64, tl))
                        .custom_parser(|s| numbers.parse(s, tl).map(|n| n as f64)),
                )
                .on_hover_text(tl!("Current frame: type a frame number and press Enter"));
            if v.state.focus_frame {
                field.request_focus();
                out.focus_frame = Some(false);
            }
            if field.changed() && number != shown(tl.current) {
                out.pause = true;
                out.run.push(("timeline.setFrame", json!({ "frame": number.saturating_sub(base).max(0) })));
            }
            ui.label(RichText::new(format!("/ {}", numbers.text(last, tl))).color(t.text_dim).monospace());
            ui.separator();
            ui.label(RichText::new(format!("{:.2}s", tl.time())).color(t.text_dim).monospace());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::icons::button(ui, "x", 20.0, false, tl!("Close")).clicked() {
                out.close = true;
            }
            let menu = crate::widgets::panel_menu_button(ui);
            egui::Popup::menu(&menu).show(|ui| {
                crate::widgets::style_spectrum_popup_menu(ui);
                ui.set_min_width(230.0);
                panel_menu(ui, v, out);
            });
            if let Some(tl) = tl {
                let fps = egui::Button::new(RichText::new(format!("{} fps", fps_text(tl.fps))).color(t.text_dim)).frame(false);
                if ui.add(fps).on_hover_text(tl!("Set Timeline Frame Rate…")).clicked() {
                    out.open_settings = true;
                }
            }
        });
    });
}

/// The panel menu (≡).
fn panel_menu(ui: &mut egui::Ui, v: &View, out: &mut Out) {
    let tl = v.timeline.as_ref();
    let has = tl.is_some();
    if ui.add_enabled(has, egui::Button::new(tl!("Set Timeline Frame Rate…"))).clicked() {
        out.open_settings = true;
        ui.close();
    }
    if ui.button(tl!("Add Footage…")).clicked() {
        out.pause = true;
        out.invoke.push(("layer.videoLayers.newVideoLayerFromFile", json!({})));
        ui.close();
    }
    let mut looping = tl.is_some_and(|t| t.loop_playback);
    if ui.add_enabled(has, egui::Checkbox::new(&mut looping, tl!("Loop Playback"))).clicked() {
        out.run.push(("timeline.toggleLoop", json!({})));
        ui.close();
    }
    let mut keys = v.state.shortcut_keys;
    if ui.checkbox(&mut keys, tl!("Enable Timeline Shortcut Keys")).clicked() {
        out.shortcut_keys = Some(keys);
        ui.close();
    }
    ui.separator();
    ui.add_enabled_ui(has, |ui| {
        ui.menu_button(tl!("Numbers"), |ui| {
            for (n, label) in Numbers::OPTIONS {
                if ui.radio(v.state.numbers == n, tl!(label)).clicked() {
                    out.numbers = Some(n);
                    ui.close();
                }
            }
        });
        ui.menu_button(tl!("Playback Resolution"), |ui| {
            for (r, label) in PlaybackResolution::OPTIONS {
                if ui.radio(v.state.playback_resolution == r, label).clicked() {
                    out.playback_resolution = Some(r);
                    ui.close();
                }
            }
        });
        ui.menu_button(tl!("Onion Skin"), |ui| {
            let mut o = v.state.onion;
            ui.checkbox(&mut o.on, tl!("Show Onion Skin"));
            ui.horizontal(|ui| {
                ui.label(tl!("Frames Before"));
                ui.add(egui::DragValue::new(&mut o.before).range(0..=onion::MAX_FRAMES));
            });
            ui.horizontal(|ui| {
                ui.label(tl!("Frames After"));
                ui.add(egui::DragValue::new(&mut o.after).range(0..=onion::MAX_FRAMES));
            });
            let mut percent = o.opacity * 100.0;
            ui.horizontal(|ui| {
                ui.label(tl!("Opacity"));
                if ui.add(egui::DragValue::new(&mut percent).range(1.0..=100.0).max_decimals(0).suffix("%")).changed() {
                    o.opacity = percent / 100.0;
                }
            });
            if o != v.state.onion {
                out.onion = Some(o);
            }
        });
        let mut all = v.state.all_layers;
        if ui.checkbox(&mut all, tl!("Show All Layers")).clicked() {
            out.all_layers = Some(all);
            ui.close();
        }
        ui.menu_button(tl!("Go To"), |ui| {
            if ui.button(tl!("First Frame")).clicked() {
                out.step("timeline.firstFrame");
                ui.close();
            }
            if ui.button(tl!("Last Frame")).clicked() {
                out.step("timeline.lastFrame");
                ui.close();
            }
            if ui.button(tl!("Frame…")).clicked() {
                out.pause = true;
                out.focus_frame = Some(true);
                ui.close();
            }
        });
        ui.menu_button(tl!("Work Area"), |ui| {
            for (id, label) in [
                ("timeline.setWorkAreaStart", tl!("Set Start of Work Area")),
                ("timeline.setWorkAreaEnd", tl!("Set End of Work Area")),
                ("timeline.resetWorkArea", tl!("Reset Work Area")),
            ] {
                if ui.button(label).clicked() {
                    out.run.push((id, json!({})));
                    ui.close();
                }
            }
        });
    });
    ui.separator();
    if ui.add_enabled(has, egui::Button::new(tl!("Render Video…"))).clicked() {
        out.pause = true;
        out.render = true;
        ui.close();
    }
    let dock_label = if v.state.docked { tl!("Float Panel") } else { tl!("Dock at Bottom") };
    if ui.button(dock_label).clicked() {
        out.docked = Some(!v.state.docked);
        ui.close();
    }
    if ui.add_enabled(has, egui::Button::new(tl!("Delete Timeline"))).clicked() {
        out.pause = true;
        out.invoke.push(("timeline.delete", json!({})));
        ui.close();
    }
    ui.separator();
    if ui.button(tl!("Close")).clicked() {
        out.close = true;
        ui.close();
    }
}

/// The frame ruler: numbers spaced for the zoom, ticks between. Click or drag to move the playhead;
/// right-click for the panel menu.
fn ruler(ui: &mut egui::Ui, v: &View, geo: &Geo, tl: &Timeline, out: &mut Out, t: &Tokens, full: f32) -> Rect {
    let (row, _) = ui.allocate_exact_size(vec2(full, RULER_H), Sense::hover());
    let area = geo.area(row.y_range());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, t.field);
    let last = tl.duration.saturating_sub(1);
    let numbers = v.state.numbers;
    let base = numbers.base(tl);
    let number = |f: usize| base.saturating_add(i64::try_from(f).unwrap_or(i64::MAX));
    let digits = numbers.text(number(0), tl).len().max(numbers.text(number(last), tl).len());
    let step = label_step(geo.ppf, digits as f32 * 7.0 + 12.0);
    let minor = minor_step(step, geo.ppf);
    let first_shown = geo.scroll.floor().max(0.0) as usize;
    let last_shown = ((geo.scroll + geo.width / geo.ppf).ceil().max(0.0) as usize).min(last);
    let (n0, n1) = (number(first_shown), number(last_shown));
    let mut n = n0.div_euclid(minor) * minor;
    if n < n0 {
        n += minor;
    }
    while n <= n1 {
        let x = geo.x((n - base) as f32 + 0.5);
        let major = n.rem_euclid(step) == 0;
        let h = if major { 7.0 } else { 4.0 };
        painter.line_segment([pos2(x, area.bottom() - h), pos2(x, area.bottom())], Stroke::new(1.0, if major { t.text_dim } else { t.text_faint }));
        if major {
            painter.text(pos2(x, area.top() + 2.0), Align2::CENTER_TOP, numbers.text(n, tl), FontId::monospace(10.0), t.text_dim);
        }
        n += minor;
    }
    painter.line_segment([area.left_bottom(), area.right_bottom()], Stroke::new(1.0, t.separator));
    let r = ui.interact(area, ui.scope_id().with("timeline-ruler"), Sense::click_and_drag()).on_hover_text(tl!("Click or drag to move the playhead"));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, tl!("Timeline ruler")));
    if r.clicked() || r.dragged_by(PointerButton::Primary) || r.drag_started_by(PointerButton::Primary) {
        out.pause = true;
        if let Some(p) = r.interact_pointer_pos() {
            let f = geo.frame_at(p.x);
            if f != tl.current {
                out.run.push(("timeline.setFrame", json!({ "frame": f })));
            }
        }
    }
    r.context_menu(|ui| {
        crate::widgets::style_spectrum_popup_menu(ui);
        ui.set_min_width(230.0);
        panel_menu(ui, v, out);
    });
    area
}

/// The work area: a bar between two brackets under the ruler. Drag a bracket to move that end;
/// double-click to reset it to the whole timeline.
fn work_bar(ui: &mut egui::Ui, geo: &Geo, tl: &Timeline, out: &mut Out, t: &Tokens, full: f32) {
    let (row, _) = ui.allocate_exact_size(vec2(full, WORK_H), Sense::hover());
    let area = geo.area(row.y_range());
    let work = tl.work_frames();
    let (x0, x1) = (geo.x(work.start as f32), geo.x(work.end as f32));
    let painter = ui.painter_at(area);
    painter.rect_filled(Rect::from_x_y_ranges(x0..=x1, row.y_range().shrink(2.0)), 2.0, t.accent_soft);
    for x in [x0, x1] {
        painter.rect_filled(Rect::from_center_size(pos2(x, area.center().y), vec2(5.0, WORK_H)), 1.0, t.accent);
    }
    // The work area's numbers in the header column.
    let label = format!("{} {}–{}", tl!("Work"), tl.number(work.start), tl.number(work.end.saturating_sub(1)));
    ui.painter_at(Rect::from_min_max(row.min, pos2(geo.left - 4.0, row.max.y))).text(
        pos2(row.left() + 4.0, row.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::monospace(9.5),
        t.text_dim,
    );
    let id = ui.scope_id().with("timeline-work-area");
    let r = ui.interact(area, id, Sense::click_and_drag()).on_hover_text(tl!("Work area: drag either end; double-click to reset it"));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, tl!("Work area")));
    if r.double_clicked() {
        out.run.push(("timeline.resetWorkArea", json!({})));
        return;
    }
    if r.drag_started_by(PointerButton::Primary)
        && let Some(p) = ui.input(|i| i.pointer.press_origin())
    {
        let end = (p.x - x1).abs() < (p.x - x0).abs();
        ui.data_mut(|d| d.insert_temp(id, end));
    }
    if r.dragged_by(PointerButton::Primary)
        && let Some(p) = r.interact_pointer_pos()
    {
        let end = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let b = geo.boundary_at(p.x);
        if end {
            let we = b.max(work.start + 1);
            if we != work.end {
                out.run.push(("timeline.setProps", json!({ "workEnd": we })));
            }
        } else {
            let ws = b.min(work.end - 1);
            if ws != work.start {
                out.run.push(("timeline.setProps", json!({ "workStart": ws })));
            }
        }
    }
}

/// One row per video layer, scrolling when there are more than fit.
#[allow(clippy::too_many_arguments)]
fn track_rows(ui: &mut egui::Ui, v: &View, geo: &Geo, tl: &Timeline, out: &mut Out, t: &Tokens, full: f32, height: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(full, height), Sense::hover());
    ui.painter().rect_filled(geo.area(rect.y_range()), 0.0, t.canvas);
    if v.tracks.is_empty() {
        ui.painter_at(rect).text(
            pos2(rect.left() + 6.0, rect.top() + ROW_H / 2.0),
            Align2::LEFT_CENTER,
            tl!("No video layers: load footage, or Layer › Video Layers › New Blank Video Layer"),
            FontId::proportional(11.5),
            t.text_faint,
        );
        return rect;
    }
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        egui::ScrollArea::vertical().id_salt("timeline-tracks").auto_shrink([false, false]).max_height(height).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (track, thumb, active) in &v.tracks {
                track_row(ui, track, *thumb, *active, geo, tl, out, t);
            }
        });
    });
    rect
}

#[allow(clippy::too_many_arguments)]
fn track_row(ui: &mut egui::Ui, track: &Track, thumb: Option<egui::TextureId>, active: bool, geo: &Geo, tl: &Timeline, out: &mut Out, t: &Tokens) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let head = Rect::from_min_max(row.min, pos2(geo.left - 4.0, row.max.y));
    let id = ui.scope_id().with(("timeline-track", track.layer));
    let painter = ui.painter_at(head);
    if active {
        painter.rect_filled(head, 0.0, t.accent_soft);
    }
    ui.painter_at(row).line_segment([row.left_bottom(), row.right_bottom()], Stroke::new(1.0, t.separator));
    // Eye.
    let eye = Rect::from_center_size(pos2(head.left() + 13.0, row.center().y), vec2(20.0, 20.0));
    crate::icons::paint(ui, eye, if track.visible { "eye" } else { "eye-off" }, 14.0, if track.visible { t.icon } else { t.text_faint });
    let eye_tip = if track.visible { tl!("Hide Layer") } else { tl!("Show Layer") };
    let eye_r = ui.interact(eye, id.with("eye"), Sense::click()).on_hover_text(eye_tip);
    eye_r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{eye_tip}: {}", track.name)));
    if eye_r.clicked() {
        out.run.push(("layer.setProps", json!({ "layer": track.layer, "visible": !track.visible })));
    }
    // Thumbnail and name; a click selects the layer.
    let th = Rect::from_min_size(pos2(eye.right() + 3.0, row.center().y - 13.0), vec2(26.0, 26.0));
    if let Some(tex) = thumb {
        painter.image(tex, th, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    painter.rect_stroke(th, 2.0, Stroke::new(1.0, t.card_border), StrokeKind::Inside);
    painter.text(pos2(th.right() + 6.0, row.center().y), Align2::LEFT_CENTER, &track.name, FontId::proportional(12.0), if active { t.text } else { t.text_dim });
    let name = ui.interact(Rect::from_min_max(pos2(eye.right(), row.top()), head.max), id.with("head"), Sense::click()).on_hover_text(track.name.as_str());
    name.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, track.name.clone()));
    if name.clicked() {
        out.run.push(("layer.select", json!({ "layer": track.layer })));
    }
    clips::lane(ui, track, active, row, geo, tl, out, t);
}

/// Shading outside the work area, and the playhead through the ruler and the tracks.
fn overlays(ui: &egui::Ui, geo: &Geo, tl: &Timeline, top: f32, bottom: f32) {
    let area = Rect::from_x_y_ranges(geo.left..=geo.right(), top..=bottom);
    let painter = ui.painter().with_clip_rect(area);
    let work = tl.work_frames();
    let shade = Color32::from_black_alpha(90);
    let (x0, x1) = (geo.x(work.start as f32), geo.x(work.end as f32));
    let below = (top + RULER_H)..=bottom;
    if x0 > area.left() {
        painter.rect_filled(Rect::from_x_y_ranges(area.left()..=x0, below.clone()), 0.0, shade);
    }
    if x1 < area.right() {
        painter.rect_filled(Rect::from_x_y_ranges(x1..=area.right(), below), 0.0, shade);
    }
    let x = geo.x(tl.current as f32 + 0.5);
    painter.line_segment([pos2(x, top), pos2(x, bottom)], Stroke::new(1.5, PLAYHEAD));
    painter.add(egui::Shape::convex_polygon(
        vec![pos2(x - 5.0, top), pos2(x + 5.0, top), pos2(x + 5.0, top + 7.0), pos2(x, top + 12.0), pos2(x - 5.0, top + 7.0)],
        PLAYHEAD,
        Stroke::NONE,
    ));
}

/// ⌘ / Ctrl + wheel over the ruler or the tracks zooms around the pointer; the wheel over the
/// ruler, or a sideways wheel (⇧ + wheel) over the tracks, scrolls the frames.
fn wheel(ui: &egui::Ui, geo: &Geo, out: &mut Out, rect: Rect, ruler: Rect) {
    let lanes = Rect::from_x_y_ranges(geo.left..=geo.right(), rect.y_range());
    let Some(p) = ui.ctx().pointer_hover_pos() else { return };
    if !lanes.contains(p) || !ui.rect_contains_pointer(lanes) {
        return;
    }
    let (zoom, delta) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
    if (zoom - 1.0).abs() > 1e-4 {
        let (z, scroll) = geo.zoomed(geo.ppf * zoom, (p.x - geo.left) / geo.ppf + geo.scroll);
        out.zoom = Some(z);
        out.scroll = Some(scroll);
        return;
    }
    let dx = delta.x + if ruler.contains(p) { delta.y } else { 0.0 };
    if dx != 0.0 && geo.max_scroll() > 0.0 {
        out.zoom = Some(Some(geo.ppf));
        out.scroll = Some((geo.scroll - dx / geo.ppf).clamp(0.0, geo.max_scroll()));
    }
}

fn footer(ui: &mut egui::Ui, v: &View, geo: &Geo, tl: &Timeline, out: &mut Out) {
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        ui.set_min_height(FOOTER_H - 4.0);
        let anchor = geo.zoom_anchor(tl.current);
        if crate::icons::button(ui, "minus", 20.0, false, tl!("Zoom Out")).clicked() {
            let (z, s) = geo.zoomed(geo.ppf / 1.5, anchor);
            (out.zoom, out.scroll) = (Some(z), Some(s));
        }
        let (lo, hi) = (geo.fit().clamp(1e-3, MAX_ZOOM).ln(), MAX_ZOOM.max(geo.fit()).ln());
        let mut level = geo.ppf.max(1e-3).ln();
        if ui.add(egui::Slider::new(&mut level, lo..=hi).show_value(false)).on_hover_text(tl!("Zoom")).changed() {
            let (z, s) = geo.zoomed(level.exp(), anchor);
            (out.zoom, out.scroll) = (Some(z), Some(s));
        }
        if crate::icons::button(ui, "plus", 20.0, false, tl!("Zoom In")).clicked() {
            let (z, s) = geo.zoomed(geo.ppf * 1.5, anchor);
            (out.zoom, out.scroll) = (Some(z), Some(s));
        }
        if crate::widgets::secondary_button(ui, tl!("Fit"), 0.0).on_hover_text(tl!("Show every frame")).clicked() {
            out.zoom = Some(None);
            out.scroll = Some(0.0);
        }
        let max = geo.max_scroll();
        if max > 0.0 {
            let mut s = geo.scroll;
            if ui.add(egui::Slider::new(&mut s, 0.0..=max).show_value(false)).on_hover_text(tl!("Scroll the timeline")).changed() {
                out.zoom = Some(Some(geo.ppf));
                out.scroll = Some(s);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::widgets::primary_button(ui, tl!("Render Video…"), 120.0).clicked() {
                out.pause = true;
                out.render = true;
            }
            let mut format = v.state.render_format;
            crate::widgets::dropdown(ui, "timeline-render-format", tl!("Format"), &mut format, &RenderFormat::OPTIONS, 96.0);
            if format != v.state.render_format {
                out.render_format = Some(format);
            }
            let mut range = v.state.render_range;
            crate::widgets::dropdown(ui, "timeline-render-range", tl!("Range"), &mut range, &RenderRange::OPTIONS, 110.0);
            if range != v.state.render_range {
                out.render_range = Some(range);
            }
        });
    });
}

#[cfg(test)]
mod tests;
