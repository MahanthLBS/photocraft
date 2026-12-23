//! Layer › Video Layers (and Rasterize › Video). A video layer holds a stack of frames; the
//! layer's displayed raster content is the frame at the timeline playhead, kept in sync by [`sync`]
//! after any edit or navigation. Paint, fills and filters edit that displayed content, so [`store`]
//! writes it back into the playhead's frame before anything re-syncs. Headless and scriptable.
//!
//! A clip covers part of the timeline (its start and trims, [`VideoData::source_at`]); outside it
//! the layer is empty. An edit there, or while Show Altered Video is off, has no frame to go into
//! and is refused ([`refuse_lost_edit`]).

use photocraft_doc::{Document, Layer, LayerContent, LayerId, Timeline, VideoData};
use photocraft_raster::Surface;
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// Maximum dense RGBA staging pixels in one animated GIF frame. A GIF also keeps the
/// quantised frame and palette while rendering, so the document canvas limit is not enough.
const MAX_GIF_FRAME_PIXELS: u64 = 64 << 20;
/// Largest total an animated GIF render keeps staged before encoding: one index byte per pixel plus
/// a 768-byte palette for every frame, 2 GiB (imported footage had the same bound until its limit
/// became a preference, [`footage_limit`]; this one stays fixed).
/// The per-frame cap alone lets `frames × pixels` reach terabytes (a 4000 × 4000 canvas over a
/// 1,000,000-frame timeline). 1920 × 1080 holds about 2,145 frames and 4096 × 2160 about 242.
/// This bounds the staged frames only (indices and palettes). It does not bound the encoder's output
/// buffer (LZW data, roughly 1.3-1.5 times the raw size, growing by doubling) or the per-frame
/// transients (RGBA f32, 16 bytes per pixel), so it is not a bound on peak memory.
const MAX_GIF_STAGED_BYTES: u64 = 2 << 30;
/// The GIF format stores each side as 16 bits.
const MAX_GIF_SIDE: u64 = 65_535;

/// Reject a GIF render whose canvas or frames-times-canvas staging would be unreasonable, before any
/// frame is rendered. All sums are checked in `u64`.
fn check_gif_budget(w: u64, h: u64, frames: u64) -> std::result::Result<(), String> {
    if w > MAX_GIF_SIDE || h > MAX_GIF_SIDE {
        return Err(format!("{w} × {h} is too large to render as an animated GIF (the GIF format allows {MAX_GIF_SIDE} pixels per side)"));
    }
    let pixels = w.checked_mul(h).filter(|p| *p <= MAX_GIF_FRAME_PIXELS);
    let Some(pixels) = pixels else {
        return Err(format!("{w} × {h} is too large to render as an animated GIF (limit {MAX_GIF_FRAME_PIXELS} pixels per frame)"));
    };
    let per_frame = pixels + 768;
    if frames.checked_mul(per_frame).is_none_or(|total| total > MAX_GIF_STAGED_BYTES) {
        return Err(format!(
            "{frames} frames of {w} × {h} are too large to render as an animated GIF (limit {} MiB staged in total); shorten the timeline or reduce the canvas",
            MAX_GIF_STAGED_BYTES >> 20
        ));
    }
    Ok(())
}

/// The playhead and the rate it moves at; `None` in a document without a timeline.
pub(crate) type Clock = Option<(usize, f32)>;

pub(crate) fn clock(doc: &Document) -> Clock {
    doc.timeline.as_ref().map(|t| (t.current, t.fps))
}

/// The footage frame a video layer shows: the one at the playhead, `None` with the playhead
/// outside the clip. Without a timeline, the clip's first.
pub(crate) fn source_frame(v: &VideoData, clock: Clock) -> Option<usize> {
    match clock {
        Some((at, fps)) => v.source_at(at, fps),
        None => Some(v.shown()).filter(|r| !r.is_empty()).map(|r| r.start),
    }
}

/// Whether the layer's displayed content is the original footage rather than its painted frames.
pub(crate) fn shows_original(v: &VideoData) -> bool {
    !v.show_altered && v.original_frames.is_some()
}

/// Set every video layer's displayed content to its frame at the playhead (empty outside its
/// clip), and mark the still layers the playhead is outside the frame range of.
pub fn sync(doc: &mut Document) {
    let clock = clock(doc);
    sync_layers(&mut doc.layers, clock);
    doc.sync_frame_ranges();
}

pub(crate) fn sync_layers(layers: &mut [Layer], clock: Clock) {
    for l in layers.iter_mut() {
        if let (Some(v), LayerContent::Raster(s)) = (&l.video, &mut l.content)
            && !v.is_empty()
        {
            let visible = if v.show_altered { &v.frames } else { v.original_frames.as_ref().unwrap_or(&v.frames) };
            *s = match source_frame(v, clock).and_then(|at| visible.get(at)) {
                Some(frame) => frame.clone(),
                None => Surface::with_default(s.format(), &s.default_pixel()),
            };
        }
        if let Some(ch) = l.children_mut() {
            sync_layers(ch, clock);
        }
    }
}

/// Keep edits made to every video layer's displayed content (paint, fills, filters) by writing it
/// back into its frame at the playhead. Call before moving the playhead or re-syncing.
pub fn store(doc: &mut Document) {
    let clock = clock(doc);
    store_layers(&mut doc.layers, clock);
}

pub(crate) fn store_layers(layers: &mut [Layer], clock: Clock) {
    for l in layers.iter_mut() {
        if let (Some(v), LayerContent::Raster(s)) = (&mut l.video, &l.content) {
            // When showing the original, the layer's displayed surface is a preview,
            // not an edit to write over the altered frame (#3060).
            if !shows_original(v)
                && let Some(at) = source_frame(v, clock)
                && let Some(f) = v.frames.get_mut(at)
            {
                *f = s.clone();
            }
        }
        if let Some(ch) = l.children_mut() {
            store_layers(ch, clock);
        }
    }
}

/// Why an edit of a video layer showing its original footage is refused.
pub const ALTERED_OFF: &str = "Could not complete your request because the video layer is showing its original footage. Turn on Layer > Video Layers > Show Altered Video to edit it.";
/// Why an edit with the playhead outside the layer's clip is refused.
pub const OUTSIDE_CLIP: &str = "Could not complete your request because the playhead is outside the video layer's clip.";

/// Why the pixels `l` shows can't be edited: they are a video layer's original footage, or the
/// playhead is outside its clip, so nothing would keep the edit. `None` for any other layer.
pub fn edit_refusal(doc: &Document, l: &Layer) -> Option<&'static str> {
    let v = l.video.as_ref().filter(|v| !v.is_empty())?;
    if source_frame(v, clock(doc)).is_none() {
        return Some(OUTSIDE_CLIP);
    }
    shows_original(v).then_some(ALTERED_OFF)
}

fn same_tiles(a: &Surface, b: &Surface) -> bool {
    a.tile_count() == b.tile_count() && a.tiles().zip(b.tiles()).all(|((ca, ta), (cb, tb))| ca == cb && std::sync::Arc::ptr_eq(ta, tb))
}

/// Refuses an edit that changed the pixels a video layer shows where nothing keeps them
/// ([`edit_refusal`]): the next frame change would throw it away without a word.
pub(crate) fn refuse_lost_edit(before: &Document, after: &Document) -> Result<()> {
    if before.timeline != after.timeline {
        return Ok(());
    }
    for (_, _, l) in after.walk() {
        let Some(v) = &l.video else { continue };
        let Some(why) = edit_refusal(after, l) else { continue };
        let Some(was) = before.layer(l.id) else { continue };
        let (Some(old), LayerContent::Raster(shown), LayerContent::Raster(old_shown)) = (&was.video, &l.content, &was.content) else { continue };
        // An edit of the whole clip (moving it, turning the canvas) changes its frames too.
        let frames_kept = old == v && old.frames.iter().zip(&v.frames).all(|(a, b)| same_tiles(a, b));
        if frames_kept && !same_tiles(shown, old_shown) {
            return Err(EngineError::Other(why.into()));
        }
    }
    Ok(())
}

/// Applies `op` to every frame of a video layer, painted and original, keeping unpainted frames
/// sharing their original's tiles. The displayed content must hold the same pixels as its frame
/// ([`store`]) and gets the same `op` from the caller.
pub(crate) fn map_frames(v: &mut VideoData, mut op: impl FnMut(&Surface) -> Result<Surface>) -> Result<()> {
    let VideoData { frames, original_frames, .. } = v;
    for (i, frame) in frames.iter_mut().enumerate() {
        let original = original_frames.as_mut().and_then(|o| o.get_mut(i));
        match original {
            Some(original) if same_tiles(frame, original) => {
                *frame = op(frame)?;
                *original = frame.clone();
            }
            Some(original) => {
                *frame = op(frame)?;
                *original = op(original)?;
            }
            None => *frame = op(frame)?,
        }
    }
    v.share_unpainted_tiles();
    Ok(())
}

/// The active layer, if it's a video layer.
fn active_video(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document")?;
    match st.active_layer.and_then(|id| st.doc.layer(id)) {
        Some(l) if l.video.is_some() => Ok(()),
        _ => Err("select a video layer".into()),
    }
}

fn has_doc(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document".into())
}

/// The timeline length a clip needs: the frame it ends before, 1 at least.
pub(crate) fn clip_end(v: &VideoData, timeline_fps: f32) -> usize {
    usize::try_from(v.span(timeline_fps).end).unwrap_or(1).max(1)
}

/// Render Video needs a layer other than the Background, in any mode and depth (#18258).
fn render_video_enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document")?;
    if d.doc.layers.iter().any(|l| !d.doc.is_background(l.id)) { Ok(()) } else { Err(crate::layer_menu_cmds::GLOBAL_LIGHT_BACKGROUND_ONLY.into()) }
}

/// Grow the timeline to at least `frames` frames (never shrink it). Only a work area that reached
/// the old end follows the new end; a narrowed one stays where the user put it (#4170).
fn grow_duration(t: &mut Timeline, frames: usize) {
    let old = t.duration;
    t.duration = t.duration.max(frames.max(1));
    if t.work_end >= old {
        t.work_end = t.duration;
    }
    t.clamp();
}

/// Edit the active video layer's [`VideoData`], then re-sync the displayed frame. `f` gets the
/// footage frame at the playhead, `None` with the playhead outside the clip.
fn edit_video(s: &mut Session, label: &str, f: impl FnOnce(&mut VideoData, Option<usize>) -> Result<()>) -> Result<Value> {
    let count = s.edit(label, |doc, active| {
        store(doc);
        let clock = clock(doc);
        let id = active.ok_or(EngineError::NoDocument)?;
        let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
        let v = l.video.as_mut().ok_or_else(|| EngineError::BadParams { cmd: label.into(), msg: "the active layer is not a video layer".into() })?;
        f(v, source_frame(v, clock))?;
        let n = v.frames.len();
        if let Some((_, fps)) = clock {
            let end = clip_end(v, fps);
            if let Some(t) = &mut doc.timeline {
                grow_duration(t, end);
            }
        }
        sync(doc);
        Ok(n)
    })?;
    Ok(json!({"frames": count}))
}

/// [`edit_video`] for a command about the frame at the playhead.
fn edit_frame(s: &mut Session, label: &str, f: impl FnOnce(&mut VideoData, usize) -> Result<()>) -> Result<Value> {
    edit_video(s, label, |v, at| f(v, at.ok_or_else(|| EngineError::Other(OUTSIDE_CLIP.into()))?))
}

/// Adds (`1`) or removes (`-1`) a frame's worth of the trimmed end when one is inserted or
/// deleted before it, so the clip keeps showing the same footage.
fn shift_trim_out(v: &mut VideoData, at: usize, by: isize) {
    if let Some(end) = v.trim_out.filter(|end| at < *end) {
        v.trim_out = Some(end.saturating_add_signed(by));
    }
}

fn blank_of(fmt: photocraft_color::PixelFormat) -> Surface {
    Surface::new(fmt)
}

/// Both the altered and original footage stacks must have room for an added frame.
fn check_frame_growth(frames: usize, original_frames: Option<usize>) -> Result<()> {
    let limit = crate::timeline_cmds::MAX_DURATION;
    if frames.max(original_frames.unwrap_or(0)) >= limit {
        return Err(EngineError::Other(format!("a video layer is limited to {limit} frames")));
    }
    Ok(())
}

fn new_blank(s: &mut Session, _p: &Value) -> Result<Value> {
    let id = s.edit("Add Blank Video Layer", |doc, active| {
        store(doc);
        let fmt = doc.pixel_format();
        if doc.timeline.is_none() {
            doc.timeline = Some(Timeline::new(1, 30.0));
        }
        let fps = doc.timeline.as_ref().map_or(30.0, |t| t.fps);
        let n = doc.timeline.as_ref().map_or(1, |t| t.duration).max(1);
        // A loaded timeline's duration bypasses the validation of timeline.create / setProps.
        if n > crate::timeline_cmds::MAX_DURATION {
            return Err(EngineError::Other(format!("the timeline is {n} frames; a video layer is limited to {} frames", crate::timeline_cmds::MAX_DURATION)));
        }
        let frames: Vec<Surface> = (0..n).map(|_| Surface::new(fmt)).collect();
        let name = doc.next_layer_name("Video Layer");
        let mut l = Layer::raster(name, fmt);
        l.video = Some(VideoData::new(frames, fps));
        let id = crate::layer_place::insert_new(doc, *active, l, crate::layer_place::Place::AutoEditable);
        *active = Some(id);
        sync(doc);
        Ok(id)
    })?;
    Ok(json!({"layer": id.0}))
}

fn insert_blank(s: &mut Session, _p: &Value) -> Result<Value> {
    let fmt = s.active().ok_or(EngineError::NoDocument)?.doc.pixel_format();
    edit_frame(s, "Insert Blank Frame", move |v, cur| {
        check_frame_growth(v.frames.len(), v.original_frames.as_ref().map(Vec::len))?;
        let at = cur.saturating_add(1).min(v.frames.len());
        shift_trim_out(v, cur, 1);
        v.frames.insert(at, blank_of(fmt));
        if let Some(original) = &mut v.original_frames {
            // The stacks stay aligned, but never index past a shorter one.
            original.insert(at.min(original.len()), blank_of(fmt));
        }
        Ok(())
    })
}

fn duplicate_frame(s: &mut Session, _p: &Value) -> Result<Value> {
    edit_frame(s, "Duplicate Frame", |v, cur| {
        if let Some(f) = v.frames.get(cur) {
            check_frame_growth(v.frames.len(), v.original_frames.as_ref().map(Vec::len))?;
            let f = f.clone();
            shift_trim_out(v, cur, 1);
            if let Some(original) = &mut v.original_frames {
                let orig = original.get(cur).cloned().unwrap_or_else(|| blank_of(f.format()));
                original.insert((cur + 1).min(original.len()), orig);
            }
            v.frames.insert(cur + 1, f);
        }
        Ok(())
    })
}

fn delete_frame(s: &mut Session, _p: &Value) -> Result<Value> {
    edit_frame(s, "Delete Frame", |v, cur| {
        if v.frames.len() > 1 && cur < v.frames.len() {
            shift_trim_out(v, cur, -1);
            v.frames.remove(cur);
            if let Some(original) = &mut v.original_frames
                && cur < original.len()
            {
                original.remove(cur);
            }
        }
        Ok(())
    })
}

fn restore_frame(s: &mut Session, _p: &Value) -> Result<Value> {
    let fmt = s.active().ok_or(EngineError::NoDocument)?.doc.pixel_format();
    edit_frame(s, "Restore Frame", move |v, cur| {
        let original = v.original_frames.as_ref().and_then(|frames| frames.get(cur)).cloned();
        if let Some(f) = v.frames.get_mut(cur) {
            *f = original.unwrap_or_else(|| blank_of(fmt));
        }
        Ok(())
    })
}

fn restore_all(s: &mut Session, _p: &Value) -> Result<Value> {
    let fmt = s.active().ok_or(EngineError::NoDocument)?.doc.pixel_format();
    edit_video(s, "Restore All Frames", move |v, _| {
        for (i, f) in v.frames.iter_mut().enumerate() {
            *f = v.original_frames.as_ref().and_then(|frames| frames.get(i)).cloned().unwrap_or_else(|| blank_of(fmt));
        }
        Ok(())
    })
}

fn show_altered(s: &mut Session, _p: &Value) -> Result<Value> {
    edit_video(s, "Show Altered Video", |v, _| {
        v.show_altered = !v.show_altered;
        Ok(())
    })
}

/// Rasterize: drop the frame stack, keeping the current frame as a normal pixel layer.
fn rasterize(s: &mut Session, _p: &Value) -> Result<Value> {
    s.edit("Rasterize Video", |doc, active| {
        let id = active.ok_or(EngineError::NoDocument)?;
        let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
        // The content already shows the current frame (kept in sync); just drop the stack.
        l.video = None;
        Ok(())
    })?;
    Ok(json!({"rasterized": true}))
}

// ------------------------------------------------------------------ file-based footage

/// Frames loaded from a file or an image sequence.
struct Footage {
    frames: Vec<Surface>,
    /// The frame rate the footage itself implies (a single animated GIF's or WebP's delays); `None` for
    /// stills and sequences, which carry none.
    fps: Option<f32>,
    /// Decoder warnings that survived salvaging, e.g. a GIF or WebP truncated mid-animation
    /// (#11113): the frames are real but incomplete, and the caller must disclose that.
    warnings: Vec<String>,
}

/// The frame rate for a GIF's frame delays (milliseconds): that of the most common delay, the
/// first one seen on a tie. GIF has a delay per frame but the timeline one rate. Delays under
/// 20 ms, which includes the 0 and 10 ms many encoders write, are shown at 100 ms, as browsers
/// do, since they would otherwise play at an unintended 50-100 fps.
fn fps_from_delays(delays: &[u32]) -> Option<f32> {
    let clean = |d: u32| if d < 20 { 100 } else { d };
    // Count delays with a map keyed on the cleaned delay, recording first-seen order
    // separately. A linear scan per frame (iter_mut().find) was O(n^2) for a GIF with many
    // distinct delays. order[] preserves the tie-break: the earliest-seen delay wins.
    let mut counts: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    let mut order: Vec<u32> = Vec::new();
    for d in delays.iter().copied().map(clean) {
        let n = counts.entry(d).or_insert_with(|| {
            order.push(d);
            0
        });
        *n += 1;
    }
    let best = order.iter().fold(None::<(u32, usize)>, |best, &d| {
        let n = counts[&d];
        match best {
            Some((_, bn)) if bn >= n => best,
            _ => Some((d, n)),
        }
    });
    best.map(|(d, _)| 1000.0 / d as f32)
}

/// `photocraft_io::import_gif_frames` / `import_webp_frames`.
type ImportFrames = fn(
    &str,
    &[u8],
    &mut dyn FnMut(photocraft_doc::Document, u32) -> std::result::Result<(), photocraft_io::IoError>,
) -> std::result::Result<photocraft_io::FramesImport, photocraft_io::IoError>;

/// Most a footage import may be allowed to keep, in MiB (100 GiB): the frames of one import, whole
/// tiles, all frames together. Frames beyond the tile budget go to the scratch disk like any tile
/// (`photocraft_raster::spill`), so the limit can pass the machine's RAM.
pub const MAX_FOOTAGE_LIMIT_MB: u64 = 102_400;
/// Environment variable overriding the footage limit (MiB) for one launch, so a pipeline (the
/// AYON integration) can set it without touching the user's preferences.
pub const FOOTAGE_BUDGET_ENV: &str = "PHOTOCRAFT_FOOTAGE_BUDGET_MB";
/// Smallest automatic footage limit, in MiB: the fixed limit of earlier builds.
const MIN_AUTOMATIC_FOOTAGE_MB: u64 = 2048;

/// Where the footage limit of an import came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootageLimitSource {
    /// The command's `memoryLimitMB`.
    Param,
    /// [`FOOTAGE_BUDGET_ENV`].
    Env,
    /// Preferences › Performance › Footage Memory Limit.
    Pref,
    /// Neither set: the share of RAM Memory Usage allows ([`automatic_footage_limit_mb`]).
    Automatic,
}

impl FootageLimitSource {
    pub fn name(self) -> &'static str {
        match self {
            Self::Param => "param",
            Self::Env => "env",
            Self::Pref => "pref",
            Self::Automatic => "automatic",
        }
    }
}

/// The automatic footage limit, in MiB: physical RAM (`PHOTOCRAFT_RAM_MB` overrides it) times
/// Memory Usage's percent (70 % when it is the legacy MB setting), at least the 2048 MiB earlier
/// builds allowed and at most [`MAX_FOOTAGE_LIMIT_MB`]. 2048 MiB where RAM is unknown (the web).
pub fn automatic_footage_limit_mb(physical_bytes: Option<u64>, memory_usage_percent: Option<u8>) -> u64 {
    let percent = u64::from(memory_usage_percent.unwrap_or(70).clamp(1, 95));
    physical_bytes.map_or(MIN_AUTOMATIC_FOOTAGE_MB, |bytes| ((bytes >> 20) / 100).saturating_mul(percent).clamp(MIN_AUTOMATIC_FOOTAGE_MB, MAX_FOOTAGE_LIMIT_MB))
}

/// A footage limit in MiB from text (the environment variable): a whole number from 1, capped at
/// [`MAX_FOOTAGE_LIMIT_MB`]; anything else is ignored.
fn parse_limit_mb(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok().filter(|mb| *mb > 0).map(|mb| mb.min(MAX_FOOTAGE_LIMIT_MB))
}

/// The footage limit in MiB and where it came from: the command's `memoryLimitMB`, else
/// [`FOOTAGE_BUDGET_ENV`], else the preference (0 is automatic), else
/// [`automatic_footage_limit_mb`]. Pure, for tests.
pub fn resolve_footage_limit_mb(param_mb: Option<u64>, env: Option<&str>, pref_mb: u32, automatic_mb: u64) -> (u64, FootageLimitSource) {
    if let Some(mb) = param_mb.filter(|mb| *mb > 0) {
        return (mb.min(MAX_FOOTAGE_LIMIT_MB), FootageLimitSource::Param);
    }
    if let Some(mb) = env.and_then(parse_limit_mb) {
        return (mb, FootageLimitSource::Env);
    }
    if pref_mb > 0 {
        return (u64::from(pref_mb).min(MAX_FOOTAGE_LIMIT_MB), FootageLimitSource::Pref);
    }
    (automatic_mb, FootageLimitSource::Automatic)
}

/// The footage limit this session applies, in MiB, and its source. `PHOTOCRAFT_TILE_BUDGET_MB`
/// does not change it: that sets how much of the footage stays in RAM before tiles spill.
pub fn footage_limit(s: &Session, param_mb: Option<u64>) -> (u64, FootageLimitSource) {
    let performance = &s.prefs().performance;
    let automatic = automatic_footage_limit_mb(crate::memory::physical_memory(), performance.memory_usage_percent);
    let env = std::env::var(FOOTAGE_BUDGET_ENV).ok();
    resolve_footage_limit_mb(param_mb, env.as_deref(), performance.footage_memory_limit_mb, automatic)
}

/// The footage frame limit this import applies, in bytes: the session's ([`footage_limit`]), or a
/// test scope's lowered cap so a regression can reach the refusal without keeping gibibytes of
/// frames.
fn footage_byte_limit(s: &Session, param_mb: Option<u64>) -> u64 {
    #[cfg(test)]
    if let Some(limit) = limits::max_footage_bytes() {
        return limit;
    }
    footage_limit(s, param_mb).0.saturating_mul(1 << 20)
}

/// What `app.footageBudget` reports: the limit footage imports get now (`limitMB`, MiB) and where
/// it comes from (`source`: param, env, pref or automatic), the automatic value (`automaticMB`),
/// the most it may be (`maxMB`), the environment variable that sets it (`env`), whether frames
/// past the tile budget go to the scratch disk (`spill`), and the RAM free now (`availableRamMB`,
/// null when unknown).
pub fn footage_budget_info(s: &Session) -> Value {
    let (limit, source) = footage_limit(s, None);
    let automatic = automatic_footage_limit_mb(crate::memory::physical_memory(), s.prefs().performance.memory_usage_percent);
    let available = photocraft_raster::memory::system::current().available_ram.map(|b| b >> 20);
    json!({
        "limitMB": limit,
        "source": source.name(),
        "automaticMB": automatic,
        "maxMB": MAX_FOOTAGE_LIMIT_MB,
        "env": FOOTAGE_BUDGET_ENV,
        "spill": photocraft_raster::spill::enabled(),
        "availableRamMB": available,
    })
}

/// Refuse footage that needs more than the RAM free now plus the scratch disk's room, before it
/// is decoded: past the tile budget frames go to the scratch disk, and with that full (or spilling
/// off) the process would run out of memory. The scratch room is measured only when RAM alone is
/// short (it can take up to 2 s).
fn check_footage_room(frames: usize, need: u64) -> std::result::Result<(), String> {
    let Some(ram) = photocraft_raster::memory::system::current().available_ram else { return Ok(()) };
    if need <= ram {
        return Ok(());
    }
    if !photocraft_raster::spill::enabled() {
        return Err(format!(
            "{frames} frames need {} MiB, only {} MiB of RAM is free and the scratch disk is off (Preferences › Scratch Disks)",
            need >> 20,
            ram >> 20
        ));
    }
    match photocraft_raster::spill::scratch_capacity() {
        Some(disk) if need > ram.saturating_add(disk) => Err(format!(
            "{frames} frames need {} MiB, only {} MiB of RAM and {} MiB of scratch disk are free",
            need >> 20,
            ram >> 20,
            disk >> 20
        )),
        _ => Ok(()),
    }
}

/// The refusal for footage over the limit, with what to change.
fn over_limit(frames: usize, need: u64, limit: u64) -> String {
    format!(
        "{frames} frames need {} MiB, the limit is {} MiB (load fewer frames, or raise Preferences › Performance › Footage Memory Limit, {FOOTAGE_BUDGET_ENV} or `memoryLimitMB`, up to {MAX_FOOTAGE_LIMIT_MB} MiB)",
        need.div_ceil(1 << 20),
        limit >> 20
    )
}

/// What decoded footage becomes in the active document: its pixel format, and its colour profile.
/// Frames are converted into the document's profile (an EXR's linear light becomes an sRGB
/// document's encoding), as a layer copied from another document is, so exporting the document
/// to EXR gives the source values back and JPG/PNG are display-encoded.
pub(crate) struct FootageTarget {
    fmt: photocraft_color::PixelFormat,
    mode: photocraft_color::ColorMode,
    icc: Option<std::sync::Arc<Vec<u8>>>,
    profile: std::sync::Arc<craft_cms::Profile>,
    intent: craft_cms::Intent,
    bpc: bool,
    /// The colour space an EXR frame is read in.
    exr: crate::file_cmds::ExrColor,
    /// Bytes of frames the import may keep.
    max_bytes: u64,
}

impl FootageTarget {
    /// The active document's target, with the limit `param_mb` (else the session's).
    fn of(s: &Session, param_mb: Option<u64>) -> Result<Self> {
        Self::reading(s, param_mb, None)
    }

    /// [`of`](Self::of), with EXR frames read in the colour space a command named (its
    /// `colorspace`, see [`crate::file_cmds::ExrColor`]).
    fn reading(s: &Session, param_mb: Option<u64>, colorspace: Option<crate::file_cmds::ExrSpace>) -> Result<Self> {
        let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
        Ok(Self {
            fmt: doc.pixel_format(),
            mode: doc.mode,
            icc: doc.icc_profile.clone(),
            profile: crate::color_cmds::document_profile(doc),
            intent: crate::color_cmds::ColorExt::color(s).settings.intent(),
            bpc: crate::color_cmds::ColorExt::color(s).settings.bpc,
            exr: crate::file_cmds::ExrColor::of(s, colorspace),
            max_bytes: footage_byte_limit(s, param_mb),
        })
    }

    /// A target that keeps the decoded values (no conversion), for tests of the frame stacking.
    #[cfg(test)]
    fn raw(fmt: photocraft_color::PixelFormat) -> Self {
        Self {
            fmt,
            mode: fmt.mode,
            icc: None,
            profile: crate::color_cmds::working_profile(fmt.mode),
            intent: craft_cms::Intent::RelativeColorimetric,
            bpc: false,
            exr: crate::file_cmds::ExrColor::none(),
            max_bytes: u64::MAX,
        }
    }

    /// Converts a decoded footage document into this target's colour space. `name` is the file
    /// (an EXR is tagged with its colour space as File › Open does, or the one the command
    /// named). Only footage
    /// that states its profile is converted (EXR always does: io tags it linear); untagged frames
    /// keep their values, as before, so a gray matte or mask sequence stays exact.
    fn adopt(&self, name: &str, doc: &mut Document) -> Result<()> {
        self.exr.tag(name, doc);
        if doc.icc_profile.is_none() || (doc.mode, &doc.icc_profile) == (self.mode, &self.icc) {
            return Ok(());
        }
        if doc.mode == self.mode && crate::color_cmds::document_profile(doc).same_colors(&self.profile) {
            return Ok(());
        }
        crate::color_cmds::convert_document(doc, &self.profile, self.intent, self.bpc)
    }

    /// `doc` converted into this target and flattened to one frame.
    fn frame(&self, name: &str, mut doc: Document) -> Result<Surface> {
        self.adopt(name, &mut doc)?;
        Ok(crate::file_cmds::flattened(&doc, self.fmt))
    }
}

/// Import options for footage files. A test scope may lower the PSD/layered-TIFF memory limit,
/// which the user's preferences do not expose, to reach an admission refusal on a small file.
fn footage_import_options(s: &Session) -> photocraft_io::ImportOptions {
    #[cfg(test)]
    if let Some(limit) = limits::psd_max_pixel_bytes() {
        return photocraft_io::ImportOptions { psd_max_pixel_bytes: limit, ..crate::jobs::import_options(s.prefs()) };
    }
    crate::jobs::import_options(s.prefs())
}

/// Per-thread test overrides for the footage import limits. A scope restores the previous values
/// on drop, and the thread-local keeps parallel tests from lowering each other's limits.
#[cfg(test)]
mod limits {
    use std::cell::Cell;

    #[derive(Clone, Copy, Default)]
    struct Overrides {
        psd_max_pixel_bytes: Option<u64>,
        max_footage_bytes: Option<u64>,
    }

    thread_local! {
        static CURRENT: Cell<Overrides> = const { Cell::new(Overrides { psd_max_pixel_bytes: None, max_footage_bytes: None }) };
    }

    /// Restores the previous overrides when dropped.
    pub(crate) struct Scoped(Overrides);

    impl Scoped {
        /// Lowers the PSD/layered-TIFF memory admission limit for the current thread.
        pub(crate) fn psd_max_pixel_bytes(limit: u64) -> Self {
            Self::set(Overrides { psd_max_pixel_bytes: Some(limit), ..Default::default() })
        }

        /// Lowers the retained footage-frame limit for the current thread.
        pub(crate) fn max_footage_bytes(limit: u64) -> Self {
            Self::set(Overrides { max_footage_bytes: Some(limit), ..Default::default() })
        }

        fn set(next: Overrides) -> Self {
            Self(CURRENT.with(|current| current.replace(next)))
        }
    }

    impl Drop for Scoped {
        fn drop(&mut self) {
            CURRENT.with(|current| current.set(self.0));
        }
    }

    pub(super) fn psd_max_pixel_bytes() -> Option<u64> {
        CURRENT.with(|current| current.get().psd_max_pixel_bytes)
    }

    pub(super) fn max_footage_bytes() -> Option<u64> {
        CURRENT.with(|current| current.get().max_footage_bytes)
    }
}

/// The engine error for a failed page of a multi-page TIFF. A memory refusal keeps its typed form,
/// so the UI, control channel and agents still get the required and limit fields they need to
/// offer approval or explain the hard limit; any other failure keeps the page's text.
fn tiff_page_error(display: &std::path::Path, name: &str, page: usize, error: photocraft_io::IoError) -> EngineError {
    match error {
        photocraft_io::IoError::PsdApprovalRequired { .. } | photocraft_io::IoError::PsdImportBudget { .. } => crate::error::io_open_error(name, error),
        error => EngineError::Other(format!("`{}` page {}: {error}", display.display(), page + 1)),
    }
}

/// Footage being decoded: the frames kept so far, the frame delays of animated files and the
/// storage the frames take, checked against the frame and memory limits as each frame arrives.
struct FootageBuilder<'a> {
    target: &'a FootageTarget,
    frames: Vec<Surface>,
    delays: Vec<u32>,
    /// Each frame stores whole tiles however little it draws, so count the tiles kept so far.
    kept_bytes: u64,
    max_bytes: u64,
    /// Files added; only a lone GIF or WebP says how fast it plays.
    files: usize,
    /// Frames the import is known to bring (one per file of a sequence), so the first frame's size
    /// can refuse it at once: "54 frames need 3159 MiB, the limit is 2048 MiB". 0 when unknown.
    expected: usize,
    warnings: Vec<String>,
}

impl<'a> FootageBuilder<'a> {
    fn new(target: &'a FootageTarget, expected: usize) -> Self {
        Self { target, frames: Vec::new(), delays: Vec::new(), kept_bytes: 0, max_bytes: target.max_bytes, files: 0, expected, warnings: Vec::new() }
    }

    /// Keep one decoded frame, or say which limit it would pass.
    fn keep(&mut self, surface: Surface) -> std::result::Result<(), String> {
        // A frame of fully transparent pixels stores no tiles, so the count needs its own limit.
        if self.frames.len() >= crate::timeline_cmds::MAX_DURATION {
            return Err(format!("the footage has more than {} frames", crate::timeline_cmds::MAX_DURATION));
        }
        let tile = u64::from(photocraft_geom::TILE_SIZE.unsigned_abs()).pow(2) * surface.format().bytes_per_pixel() as u64;
        let bytes = tile.saturating_mul(surface.tile_count() as u64);
        if self.frames.is_empty() && self.expected > 1 {
            // The whole sequence, from its first frame: refused before the rest is decoded.
            let need = bytes.saturating_mul(self.expected as u64);
            if need > self.max_bytes {
                return Err(over_limit(self.expected, need, self.max_bytes));
            }
            check_footage_room(self.expected, need)?;
        }
        self.kept_bytes = self.kept_bytes.saturating_add(bytes);
        if self.kept_bytes > self.max_bytes {
            return Err(format!(
                "the footage needs more than {} MiB of frames: {}",
                self.max_bytes >> 20,
                over_limit(self.frames.len() + 1, self.kept_bytes, self.max_bytes)
            ));
        }
        self.frames.push(surface);
        Ok(())
    }

    /// Decode one footage file into frames: every frame of an animated GIF or WebP, every
    /// full-resolution page of a multi-page TIFF, else the image itself. `display` names the
    /// file in errors and its extension picks the Targa handling; `name` is what the importers
    /// see.
    fn add_file(&mut self, display: &std::path::Path, name: &str, bytes: &[u8], opts: &photocraft_io::ImportOptions) -> Result<()> {
        let target = self.target;
        self.files += 1;
        // A GIF (a still one is its only frame) or an animated WebP brings every frame.
        let animation = match photocraft_formats::detect(name, bytes) {
            Some(photocraft_formats::Format::Gif) => Some(photocraft_io::import_gif_frames as ImportFrames),
            Some(photocraft_formats::Format::WebP) if photocraft_codecs::webp_is_animated(bytes) => Some(photocraft_io::import_webp_frames as ImportFrames),
            _ => None,
        };
        if let Some(import) = animation {
            let mut over = None;
            let done = import(name, bytes, &mut |doc, delay_ms| {
                let frame = match target.frame(name, doc) {
                    Ok(frame) => frame,
                    Err(e) => {
                        over = Some(e.to_string());
                        return Err(photocraft_io::IoError::Cancelled);
                    }
                };
                if let Err(msg) = self.keep(frame) {
                    over = Some(msg);
                    return Err(photocraft_io::IoError::Cancelled);
                }
                self.delays.push(delay_ms);
                Ok(())
            });
            if let Some(msg) = over {
                return Err(EngineError::Other(format!("`{}`: {msg}", display.display())));
            }
            let done = done.map_err(|e| EngineError::Other(format!("`{}`: {e}", display.display())))?;
            // A file that decoded with salvage (a truncation warning, #11113) must still be
            // disclosed even though the frames themselves came through.
            for w in done.warnings {
                let w = format!("`{}`: {w}", display.display());
                if !self.warnings.contains(&w) {
                    self.warnings.push(w);
                }
            }
            return Ok(());
        }
        // A multi-page TIFF: every full-resolution page of the main chain, in order, as the
        // GIF's frames are (#6379). Thumbnails, reduced-resolution copies and masks are left out.
        if photocraft_formats::detect(name, bytes) == Some(photocraft_formats::Format::Tiff) {
            let (pages, complete) = tiff_pages(bytes);
            if pages.len() > 1 {
                // A damaged or looping page chain, or one past the 10,000-directory limit, lists
                // only its first pages: refuse it rather than silently import part of the file.
                if !complete {
                    return Err(EngineError::Other(format!(
                        "`{}`: only the first {} pages could be read (its page list is damaged or too long), so not every page would be imported",
                        display.display(),
                        pages.len()
                    )));
                }
                for page in pages {
                    // Same admission policy, caller limit and import settings as any other TIFF
                    // page import: a multi-page TIFF is not a way around the memory budget.
                    let doc = photocraft_io::import_tiff_page_with_options(name, bytes, Some(page), opts, &photocraft_raster::Interrupt::NONE)
                        .map_err(|e| tiff_page_error(display, name, page, e))?
                        .document;
                    // The page is flattened before admission of the next one, so the retained
                    // frames of every page count against the footage limit, as GIF and WebP
                    // frames do.
                    let frame = target.frame(name, doc)?;
                    self.keep(frame).map_err(|msg| EngineError::Other(format!("`{}`: {msg}", display.display())))?;
                }
                return Ok(());
            }
        }
        let mut doc = crate::file_cmds::import_with_options(name, bytes, opts)?;
        // A Targa's alpha opens as a channel (as in Photoshop); a frame's alpha is transparency.
        if display.extension().is_some_and(|e| e.eq_ignore_ascii_case("tga")) {
            photocraft_io::tga_alpha_channel_to_transparency(&mut doc);
        }
        target.adopt(name, &mut doc)?;
        self.keep(crate::file_cmds::flattened_checked(&doc, target.fmt, "layer.videoLayers.newVideoLayerFromFile")?)
            .map_err(|msg| EngineError::Other(format!("`{}`: {msg}", display.display())))
    }

    fn finish(self) -> Footage {
        // Only a lone GIF or WebP says how fast it plays; a sequence mixing files has no single rate.
        let fps = if self.files == 1 { fps_from_delays(&self.delays) } else { None };
        Footage { frames: self.frames, fps, warnings: self.warnings }
    }
}

/// Load frames from `files` in order: one per image of a sequence, or every frame of a lone
/// animated GIF or WebP or multi-page TIFF. Each becomes a full raster frame in the target
/// document's format and colour profile.
fn load_frames(files: &[std::path::PathBuf], target: &FootageTarget, opts: &photocraft_io::ImportOptions) -> Result<Footage> {
    let mut footage = FootageBuilder::new(target, files.len());
    for f in files {
        let bytes = std::fs::read(f).map_err(|e| EngineError::Other(format!("read `{}`: {e}", f.display())))?;
        footage.add_file(f, &f.to_string_lossy(), &bytes, opts)?;
    }
    Ok(footage.finish())
}

/// Whether a directory entry is one of the image kinds a footage folder is read for.
fn is_footage_image(f: &std::path::Path) -> bool {
    matches!(
        f.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "tif" | "tiff" | "webp" | "bmp" | "gif" | "tga" | "exr" | "pcraft" | "psd")
    )
}

/// Put loaded footage into the active document as a new video layer named after `name` above
/// the active layer, creating or growing the timeline to hold it. `fps` (the caller's) wins,
/// then the rate the footage implies, then 30.
///
/// `first_number` is the footage's first frame number (`plate.1011.exr`): a timeline without
/// footage starts counting there, and footage added to a numbered timeline goes where its
/// numbers say ([`align_footage`]).
fn insert_video_layer(s: &mut Session, footage: Footage, fps: Option<f32>, name: &str, source: String, first_number: Option<i64>) -> Result<Value> {
    let Footage { frames, fps: footage_fps, warnings } = footage;
    let named_fps = fps;
    let fps = named_fps.or(footage_fps).unwrap_or(30.0);
    let fmt = s.active().ok_or(EngineError::NoDocument)?.doc.pixel_format();
    let n = frames.len();
    let id = s.edit("New Video Layer from File", |doc, active| {
        store(doc);
        let first_footage = !doc.walk().iter().any(|(_, _, l)| l.video.is_some());
        if doc.timeline.is_none() {
            doc.timeline = Some(Timeline::new(n, fps));
        } else if let Some(t) = &mut doc.timeline
            // A rate the caller names is the footage's real one: the timeline plays at it, rather
            // than keeping the rate an earlier layer or Create Video Timeline gave it.
            && let Some(rate) = named_fps
        {
            t.fps = rate;
        }
        let start = align_footage(doc, first_number, n, first_footage);
        let name = doc.next_layer_name(name);
        let mut l = Layer::raster(name, fmt);
        let mut v = VideoData::new(frames, fps);
        v.start = start;
        if let Some(t) = &mut doc.timeline {
            let end = clip_end(&v, t.fps);
            grow_duration(t, end);
        }
        v.original_frames = Some(v.frames.clone());
        v.source = photocraft_doc::VideoSource::File { path: source };
        // The first frame is the layer's content before it is placed: an active artboard takes
        // the layer only when its content is on the board, as `frames_to_layers` does.
        if let (Some(first), LayerContent::Raster(surf)) = (v.frames.first(), &mut l.content) {
            *surf = first.clone();
        }
        l.video = Some(v);
        let id = crate::layer_place::insert_new(doc, *active, l, crate::layer_place::Place::AutoEditable);
        *active = Some(id);
        sync(doc);
        Ok(id)
    })?;
    Ok(json!({"layer": id.0, "frames": n, "warnings": warnings}))
}

/// Most frames a timeline grows by to line footage up by its frame numbers. Past it the numbers
/// don't belong together (a timecode-numbered clip beside a plate) and the footage starts on the
/// timeline's first frame.
const MAX_ALIGN_GAP: i64 = 10_000;

/// Where footage whose first frame is number `first_number` starts on the document's timeline,
/// which counts from it when this is its `first_footage`. Footage numbered before the timeline's
/// start moves the start there, keeping everything else on the numbers it had.
fn align_footage(doc: &mut Document, first_number: Option<i64>, frames: usize, first_footage: bool) -> i64 {
    let (Some(number), Some(t)) = (first_number, &mut doc.timeline) else { return 0 };
    if first_footage {
        if t.start_number == 0 {
            t.start_number = number.clamp(-photocraft_doc::MAX_START_NUMBER, photocraft_doc::MAX_START_NUMBER);
            return 0;
        }
    } else if t.start_number == 0 {
        // Nobody numbered this timeline.
        return 0;
    }
    let start = number.saturating_sub(t.start_number);
    let end = start.saturating_add(i64::try_from(frames).unwrap_or(i64::MAX));
    let beyond = end.saturating_sub(i64::try_from(t.duration).unwrap_or(i64::MAX));
    if start < -MAX_ALIGN_GAP || beyond > MAX_ALIGN_GAP.saturating_add(i64::try_from(frames).unwrap_or(0)) {
        return 0;
    }
    if start < 0 {
        shift_timeline(doc, start.unsigned_abs() as usize);
        return 0;
    }
    start
}

/// Adds `by` frames before the timeline's first: its start number goes down by that and every
/// clip, frame range, the work area and the playhead keep the numbers they had.
fn shift_timeline(doc: &mut Document, by: usize) {
    fn rec(layers: &mut [Layer], by: usize) {
        for l in layers {
            if let Some(v) = &mut l.video {
                v.start = v.start.saturating_add(i64::try_from(by).unwrap_or(0));
            }
            if let Some(r) = &mut l.frame_range {
                *r = photocraft_doc::FrameRange { first: r.first.saturating_add(by), last: r.last.saturating_add(by) };
            }
            if let Some(ch) = l.children_mut() {
                rec(ch, by);
            }
        }
    }
    rec(&mut doc.layers, by);
    if let Some(t) = &mut doc.timeline {
        let whole = t.work_start == 0 && t.work_end >= t.duration;
        t.start_number = t.start_number.saturating_sub(i64::try_from(by).unwrap_or(0));
        t.duration = t.duration.saturating_add(by).min(crate::timeline_cmds::MAX_DURATION);
        t.current = t.current.saturating_add(by);
        t.work_end = t.work_end.saturating_add(by);
        t.work_start = if whole { 0 } else { t.work_start.saturating_add(by) };
        t.clamp();
    }
}

/// The frame number in a footage file's name: its last run of digits (`plate.1001.exr` is 1001),
/// `None` without one. A minus sign belongs to it only after a dot or an underscore.
pub fn frame_number(path: &str) -> Option<i64> {
    let stem = std::path::Path::new(path).file_stem()?.to_str()?;
    let end = stem.rfind(|c: char| c.is_ascii_digit())? + 1;
    let head = stem.get(..end)?.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = stem.get(head.len()..end)?;
    if digits.len() > 9 {
        return None;
    }
    let n = digits.parse::<i64>().ok()?;
    Some(if head.ends_with(".-") || head.ends_with("_-") { -n } else { n })
}

fn new_from_file(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "layer.videoLayers.newVideoLayerFromFile";
    let path = p.get("path").and_then(Value::as_str).ok_or_else(|| EngineError::BadParams { cmd: cmd.into(), msg: "need `path`".into() })?.to_string();
    let files = footage_files(&path, sequence_param(cmd, p)?)?;
    let target = FootageTarget::reading(s, None, crate::file_cmds::colorspace_param(cmd, p)?)?;
    let footage = load_frames(&files, &target, &footage_import_options(s))?;
    let fps = crate::timeline_cmds::fps_param(cmd, p)?;
    let name = footage_name(&files, &path);
    let number = if files.len() > 1 { files.first().and_then(|f| frame_number(&f.to_string_lossy())) } else { None };
    insert_video_layer(s, footage, fps, &name, footage_source(&files, path), number)
}

/// The optional `sequence` param of a footage command: whether a numbered file brings its whole
/// image sequence.
fn sequence_param(cmd: &str, p: &Value) -> Result<bool> {
    match p.get("sequence") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(v) => Err(EngineError::BadParams { cmd: cmd.into(), msg: format!("`sequence` must be true or false, got {v}") }),
    }
}

/// A video layer's name for the footage `files`: a sequence's name without its frame number.
fn footage_name(files: &[std::path::PathBuf], path: &str) -> String {
    let stem = std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("Video");
    let name = if files.len() > 1 { stem.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches(['.', '_', '-', ' ']) } else { stem };
    if name.is_empty() { stem.to_string() } else { name.to_string() }
}

/// Open Image Sequence: a new document of the first file's size, depth and profile with the whole
/// sequence as its video layer, on a timeline numbered as the files are. With `sequence: false`
/// (File › Open of one numbered frame, answered "just this frame") the file (or each of `paths`)
/// opens as an ordinary document instead.
fn open_sequence(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "file.openImageSequence";
    let path = p.get("path").and_then(Value::as_str).ok_or_else(|| EngineError::BadParams { cmd: cmd.into(), msg: "need `path`".into() })?.to_string();
    let fps = crate::timeline_cmds::fps_param(cmd, p)?;
    let colorspace = crate::file_cmds::colorspace_param(cmd, p)?;
    if !matches!(p.get("sequence"), None | Some(Value::Null)) && !sequence_param(cmd, p)? {
        return open_frames_as_stills(s, p, &path, colorspace);
    }
    let files = footage_files(&path, true)?;
    let first = files.first().ok_or_else(|| EngineError::Other(format!("no images in `{path}`")))?;
    let bytes = std::fs::read(first).map_err(|e| EngineError::Other(format!("read `{}`: {e}", first.display())))?;
    let first_name = first.to_string_lossy().into_owned();
    let mut doc = crate::file_cmds::import_with_options(&first_name, &bytes, &footage_import_options(s))?;
    crate::file_cmds::ExrColor::of(s, colorspace.clone()).tag(&first_name, &mut doc);
    doc.layers.clear();
    doc.channels.clear();
    doc.selection = None;
    doc.timeline = None;
    let name = footage_name(&files, &first_name);
    doc.name = name.clone();
    let before = s.active_index();
    s.add_document(doc, None);
    let loaded = FootageTarget::reading(s, None, colorspace).and_then(|target| load_frames(&files, &target, &footage_import_options(s)));
    let number = if files.len() > 1 { frame_number(&first_name) } else { None };
    let made = loaded.and_then(|footage| insert_video_layer(s, footage, fps, &name, footage_source(&files, path), number));
    match made {
        Ok(r) => {
            // Opening isn't an edit: the document starts its history here.
            let index = s.active_index().ok_or(EngineError::NoDocument)?;
            if let Some(st) = s.active_mut() {
                let layer = st.active_layer;
                *st = crate::DocState::new((*st.doc).clone(), None);
                st.set_active_layer(layer);
                *st.selection_mut() = layer.into_iter().collect();
                // Nothing has saved it yet.
                st.saved_revision = 0;
            }
            Ok(json!({"document": index, "layer": r["layer"], "frames": r["frames"]}))
        }
        Err(e) => {
            if let Some(i) = s.active_index() {
                s.close(i);
            }
            if let Some(i) = before {
                s.set_active(i);
            }
            Err(e)
        }
    }
}

/// `file.openImageSequence` with `sequence: false`: each of `paths` (else `path`) opens as File ›
/// Open opens it, its EXR values read in `colorspace` when one is named.
fn open_frames_as_stills(s: &mut Session, p: &Value, path: &str, colorspace: Option<crate::file_cmds::ExrSpace>) -> Result<Value> {
    let cmd = "file.openImageSequence";
    let bad = |msg: &str| EngineError::BadParams { cmd: cmd.into(), msg: msg.into() };
    let paths: Vec<String> = match p.get("paths") {
        None | Some(Value::Null) => vec![path.to_string()],
        Some(Value::Array(list)) if !list.is_empty() && list.len() <= MAX_STILLS => {
            list.iter().map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string)).collect::<Option<_>>().ok_or_else(|| bad("every entry of `paths` must be a non-empty string"))?
        }
        Some(_) => return Err(bad(&format!("`paths` must list 1 to {MAX_STILLS} files"))),
    };
    let mut opened = Vec::with_capacity(paths.len());
    for file in &paths {
        let bytes = crate::file_cmds::read_file(file)?;
        let r = crate::file_cmds::reading_as(colorspace.clone(), || {
            crate::file_cmds::open_bytes_as_with_options(s, file, &bytes, None, Some(file.clone()), false)
        })?;
        opened.push(r);
    }
    Ok(json!({"opened": opened}))
}

/// Most files `file.openImageSequence` with `sequence: false` opens at once.
const MAX_STILLS: usize = 64;

/// What a video layer remembers as its footage: the folder or the first file of a sequence.
fn footage_source(files: &[std::path::PathBuf], path: String) -> String {
    match files.first() {
        Some(first) if files.len() > 1 && !std::path::Path::new(&path).is_dir() => first.to_string_lossy().into_owned(),
        _ => path,
    }
}

/// The files of the numbered image sequence `path` belongs to, in frame order: those in its folder
/// that differ from it only in their last run of digits. Just `path` when it isn't numbered or has
/// no siblings.
pub fn sequence_files(path: &std::path::Path) -> Vec<std::path::PathBuf> {
    /// A name as (before the number, the number, after it, its digit count).
    fn split(name: &str) -> Option<(&str, u64, &str, usize)> {
        let stem_end = name.rfind('.').unwrap_or(name.len());
        let stem = name.get(..stem_end)?;
        let end = stem.rfind(|c: char| c.is_ascii_digit())? + 1;
        let head = stem.get(..end)?.trim_end_matches(|c: char| c.is_ascii_digit());
        let digits = stem.get(head.len()..end)?;
        Some((head, digits.parse().ok()?, name.get(end..)?, digits.len()))
    }
    let alone = || vec![path.to_path_buf()];
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return alone() };
    let Some((head, _, tail, digits)) = split(name) else { return alone() };
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let Ok(entries) = std::fs::read_dir(folder) else { return alone() };
    let mut found: Vec<(u64, std::path::PathBuf)> = entries
        .filter_map(|e| {
            let e = e.ok()?;
            let other = e.file_name();
            let (h, n, t, d) = split(other.to_str()?)?;
            // The same padding: `f.1001` and `f.01001` are different sequences, but `f.9` is
            // followed by `f.10`.
            let padded = d == digits || (n.to_string().len() == d && d > digits) || (d < digits && n.to_string().len() == d && digits_unpadded(name));
            (h == head && t.eq_ignore_ascii_case(tail) && padded).then(|| (n, folder.join(&other)))
        })
        .collect();
    found.sort();
    found.dedup_by_key(|(n, _)| *n);
    if found.len() < 2 { alone() } else { found.into_iter().map(|(_, p)| p).collect() }
}

/// Whether a file name's frame number has no leading zeros.
fn digits_unpadded(name: &str) -> bool {
    let stem = name.rfind('.').and_then(|i| name.get(..i)).unwrap_or(name);
    let Some(end) = stem.rfind(|c: char| c.is_ascii_digit()) else { return false };
    let head = stem.get(..=end).unwrap_or("").trim_end_matches(|c: char| c.is_ascii_digit()).len();
    stem.get(head..=end).is_some_and(|d| d == "0" || !d.starts_with('0'))
}

/// The footage files of a command's `path`: a folder's images in name order, the numbered sequence
/// the file belongs to with `sequence`, else the file itself.
fn footage_files(path: &str, sequence: bool) -> Result<Vec<std::path::PathBuf>> {
    let p = std::path::Path::new(path);
    if p.is_dir() {
        let mut v: Vec<_> = std::fs::read_dir(p)
            .map_err(|e| EngineError::Other(format!("read dir `{path}`: {e}")))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|f| is_footage_image(f))
            .collect();
        v.sort();
        if v.is_empty() {
            return Err(EngineError::Other(format!("no images in `{path}`")));
        }
        return Ok(v);
    }
    Ok(if sequence { sequence_files(p) } else { vec![p.to_path_buf()] })
}

/// The control channel's capability-scoped New Video Layer from File (`app.newVideoLayer`):
/// `p` is `{"paths": [str, …], "fps": number?, "name": str?, "memoryLimitMB": int?, "colorspace":
/// str?}`, one
/// footage file per path in the order given (the caller sorts a sequence); an animated GIF or
/// WebP or a multi-page TIFF brings all its frames. Every file is read with `read`, which resolves
/// the path beneath the automation read roots, never an ambient path. Same layer, timeline and
/// limits as `layer.videoLayers.newVideoLayerFromFile`, except that `memoryLimitMB` (1 to
/// [`MAX_FOOTAGE_LIMIT_MB`]) replaces the footage limit for this import and `colorspace` names
/// the colour space EXR frames are in (an OpenColorIO name such as `ACES - ACEScg`, see
/// [`crate::file_cmds::ExrColor`]); the reply is `{layer, frames}`.
pub fn new_video_layer_from_reader(
    s: &mut Session,
    p: &Value,
    read: &mut dyn FnMut(&str) -> std::result::Result<Vec<u8>, String>,
) -> Result<Value> {
    const CMD: &str = "app.newVideoLayer";
    let bad = |msg: &str| EngineError::BadParams { cmd: CMD.into(), msg: msg.into() };
    let request = FootageRequest::parse(CMD, p)?;
    let name = match p.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(n)) if !n.trim().is_empty() => Some(n.trim().to_string()),
        Some(_) => return Err(bad("`name` must be a non-empty string")),
    };
    let first = request.paths.first().map_or("", String::as_str);
    let name = name.unwrap_or_else(|| std::path::Path::new(first).file_stem().and_then(|s| s.to_str()).unwrap_or("Video").to_string());
    // A sequence says which frame each file is; `startFrame` names the first one's number instead.
    let number = match p.get("startFrame") {
        None | Some(Value::Null) if request.paths.len() > 1 => frame_number(first),
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .filter(|n| (-photocraft_doc::MAX_START_NUMBER..=photocraft_doc::MAX_START_NUMBER).contains(n))
                .ok_or_else(|| bad("`startFrame` must be the whole frame number of the first frame"))?,
        ),
    };
    let source = request.source();
    let (footage, fps) = request.load(s, p, read)?;
    insert_video_layer(s, footage, fps, &name, source, number)
}

/// The footage files an automation request names (`app.newVideoLayer`, `app.replaceFootage`).
struct FootageRequest {
    cmd: &'static str,
    paths: Vec<String>,
}

impl FootageRequest {
    fn parse(cmd: &'static str, p: &Value) -> Result<Self> {
        let bad = |msg: &str| EngineError::BadParams { cmd: cmd.into(), msg: msg.into() };
        let list = p.get("paths").and_then(Value::as_array).ok_or_else(|| bad("need `paths`, a list of frame file paths"))?;
        if list.is_empty() {
            return Err(bad("`paths` is empty"));
        }
        if list.len() > crate::timeline_cmds::MAX_DURATION {
            return Err(bad(&format!("`paths` lists more than {} frames", crate::timeline_cmds::MAX_DURATION)));
        }
        let paths = list
            .iter()
            .map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string))
            .collect::<Option<Vec<String>>>()
            .ok_or_else(|| bad("every entry of `paths` must be a non-empty string"))?;
        Ok(Self { cmd, paths })
    }

    fn flag(&self, p: &Value, key: &str, default: bool) -> Result<bool> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(EngineError::BadParams { cmd: self.cmd.into(), msg: format!("`{key}` must be true or false") }),
        }
    }

    /// What the layer remembers as its footage: a sequence's folder (what Replace Footage and
    /// Reload Frame read), a single file itself.
    fn source(&self) -> String {
        let first = self.paths.first().map_or("", String::as_str);
        match std::path::Path::new(first).parent() {
            Some(dir) if self.paths.len() > 1 && !dir.as_os_str().is_empty() => dir.to_string_lossy().into_owned(),
            _ => first.to_string(),
        }
    }

    /// Reads, decodes and places the frames as `p` says (`center`, `fit`, `memoryLimitMB`), with
    /// the rate the caller named.
    fn load(&self, s: &Session, p: &Value, read: &mut dyn FnMut(&str) -> std::result::Result<Vec<u8>, String>) -> Result<(Footage, Option<f32>)> {
        let fps = crate::timeline_cmds::fps_param(self.cmd, p)?;
        let (center, fit) = (self.flag(p, "center", true)?, self.flag(p, "fit", false)?);
        let limit_mb = match p.get("memoryLimitMB") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().filter(|mb| (1..=MAX_FOOTAGE_LIMIT_MB).contains(mb)).ok_or_else(|| EngineError::BadParams {
                cmd: self.cmd.into(),
                msg: format!("`memoryLimitMB` must be a whole number of MiB from 1 to {MAX_FOOTAGE_LIMIT_MB}"),
            })?),
        };
        let canvas = s.active().ok_or(EngineError::NoDocument)?.doc.bounds();
        let target = FootageTarget::reading(s, limit_mb, crate::file_cmds::colorspace_param(self.cmd, p)?)?;
        let opts = footage_import_options(s);
        let mut builder = FootageBuilder::new(&target, self.paths.len());
        for path in &self.paths {
            let bytes = read(path).map_err(|e| EngineError::Other(format!("read `{path}`: {e}")))?;
            builder.add_file(std::path::Path::new(path), path, &bytes, &opts)?;
        }
        let mut footage = builder.finish();
        place_footage(&mut footage.frames, canvas, center, fit);
        Ok((footage, fps))
    }
}

/// Where `app.newVideoLayer` puts its footage, as Place does: `fit` scales every frame, keeping
/// its aspect, to fit inside `canvas`; `center` (or `fit`) then centres the first frame's pixels
/// on it. Every frame moves and scales the same way, so a sequence stays registered.
fn place_footage(frames: &mut [Surface], canvas: photocraft_geom::Rect, center: bool, fit: bool) {
    use photocraft_algo::resample::{Resample, resize_surface, scaled_rect};
    let Some(mut bounds) = frames.first().map(Surface::content_bounds) else { return };
    if bounds.is_empty() || canvas.is_empty() {
        return;
    }
    if fit {
        let scale = (f64::from(canvas.width()) / f64::from(bounds.width())).min(f64::from(canvas.height()) / f64::from(bounds.height()));
        if scale.is_finite() && scale > 0.0 && (scale - 1.0).abs() > 1e-6 {
            for frame in frames.iter_mut() {
                *frame = resize_surface(frame, scale, scale, Resample::BicubicAutomatic);
            }
            bounds = scaled_rect(bounds, scale, scale);
        }
    }
    if !(center || fit) {
        return;
    }
    // Widened: canvas and footage edges can be anywhere in i32.
    let offset = |lo: i32, size: u32, at: i32, own: u32| {
        let d = i64::from(lo) + (i64::from(size) - i64::from(own)) / 2 - i64::from(at);
        i32::try_from(d).unwrap_or(0)
    };
    let dx = offset(canvas.x0, canvas.width(), bounds.x0, bounds.width());
    let dy = offset(canvas.y0, canvas.height(), bounds.y0, bounds.height());
    if dx != 0 || dy != 0 {
        for frame in frames.iter_mut() {
            *frame = frame.translated(dx, dy, frame.content_bounds());
        }
    }
}

/// A video layer's painted pixels kept for new footage: each painted frame's changed pixels over
/// the new frame at the same place in the clip. Returns the frames with the paint, and the painted
/// frames `(kept, dropped)`; those past the new footage's end have nowhere to go.
fn carry_paint(v: &VideoData, fresh: &[Surface]) -> (Vec<Surface>, Vec<usize>, Vec<usize>) {
    let mut frames = fresh.to_vec();
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    for (i, painted) in v.frames.iter().enumerate() {
        let original = v.original_frames.as_ref().and_then(|o| o.get(i));
        let blank = original.is_none().then(|| Surface::with_default(painted.format(), &painted.default_pixel()));
        let Some(base) = original.or(blank.as_ref()) else { continue };
        if same_tiles(painted, base) {
            continue;
        }
        let Some(changed) = painted.changed_rect(base).filter(|r| !r.is_empty()) else { continue };
        let Some(frame) = frames.get_mut(i) else {
            dropped.push(i);
            continue;
        };
        let n = painted.channels();
        if base.channels() != n || frame.channels() != n {
            dropped.push(i);
            continue;
        }
        // In bands, so a whole-frame change never holds three full float copies.
        let mut any = false;
        let mut y = changed.y0;
        while y < changed.y1 {
            let band = photocraft_geom::Rect::new(changed.x0, y, changed.x1, y.saturating_add(photocraft_geom::TILE_SIZE).min(changed.y1));
            let (new, old) = (painted.read_region(band), base.read_region(band));
            let mut out = frame.read_region(band);
            let mut touched = false;
            for ((o, a), b) in out.chunks_exact_mut(n).zip(new.chunks_exact(n)).zip(old.chunks_exact(n)) {
                if a != b {
                    o.copy_from_slice(a);
                    touched = true;
                }
            }
            if touched {
                frame.write_region(band, &out);
                any = true;
            }
            y = band.y1;
        }
        if any {
            kept.push(i);
        }
    }
    (frames, kept, dropped)
}

/// Swaps the active (or `layer`'s) footage for `fresh`, keeping the layer, its place on the
/// timeline and, with `keep_altered`, its painted frames.
fn swap_footage(s: &mut Session, id: LayerId, footage: Footage, source: Option<String>, fps: Option<f32>, keep_altered: bool, label: &str) -> Result<Value> {
    let Footage { frames: fresh, warnings, .. } = footage;
    let n = fresh.len();
    let (kept, dropped) = s.edit(label, |doc, _| {
        store(doc);
        let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
        let v = l.video.as_mut().ok_or_else(|| EngineError::Other("the layer is not a video layer".into()))?;
        let (frames, kept, dropped) = if keep_altered {
            carry_paint(v, &fresh)
        } else {
            (fresh.clone(), Vec::new(), crate::timeline_cmds::altered_frames(v))
        };
        v.frames = frames;
        v.original_frames = Some(fresh);
        v.share_unpainted_tiles();
        if let Some(path) = source {
            v.source = photocraft_doc::VideoSource::File { path };
        }
        if let Some(f) = fps {
            v.fps = f;
        }
        let v = v.clone();
        if let Some(t) = &mut doc.timeline {
            if let Some(f) = fps {
                t.fps = f;
            }
            let end = clip_end(&v, t.fps);
            grow_duration(t, end);
        }
        sync(doc);
        Ok((kept, dropped))
    })?;
    Ok(json!({"layer": id.0, "frames": n, "alteredKept": kept, "alteredDropped": dropped, "warnings": warnings}))
}

fn replace_footage(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "layer.videoLayers.replaceFootage";
    let path = p.get("path").and_then(Value::as_str).ok_or_else(|| EngineError::BadParams { cmd: cmd.into(), msg: "need `path`".into() })?.to_string();
    let keep = match p.get("keepAltered") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(v) => return Err(EngineError::BadParams { cmd: cmd.into(), msg: format!("`keepAltered` must be true or false, got {v}") }),
    };
    let files = footage_files(&path, sequence_param(cmd, p)?)?;
    let id = s.active().and_then(|st| st.active_layer).ok_or(EngineError::NoDocument)?;
    let target = FootageTarget::reading(s, None, crate::file_cmds::colorspace_param(cmd, p)?)?;
    let footage = load_frames(&files, &target, &footage_import_options(s))?;
    swap_footage(s, id, footage, Some(footage_source(&files, path)), None, keep, "Replace Footage")
}

/// The control channel's `app.replaceFootage {layer, paths, keepAltered?: true, fps?, center?,
/// fit?, memoryLimitMB?, colorspace?}`: Replace Footage on a named video layer, its frame files read beneath
/// the automation read roots like [`new_video_layer_from_reader`]'s. The layer keeps its id, name,
/// place and clip timing. With `keepAltered` the pixels painted on each frame go onto the new
/// footage's same frame. Replies `{layer, frames, alteredKept, alteredDropped}` (footage frames
/// from 0).
pub fn replace_footage_from_reader(
    s: &mut Session,
    p: &Value,
    read: &mut dyn FnMut(&str) -> std::result::Result<Vec<u8>, String>,
) -> Result<Value> {
    const CMD: &str = "app.replaceFootage";
    let bad = |msg: &str| EngineError::BadParams { cmd: CMD.into(), msg: msg.into() };
    let id = p.get("layer").and_then(Value::as_u64).map(LayerId).ok_or_else(|| bad("need `layer`, a video layer's id"))?;
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    if doc.layer(id).ok_or(EngineError::NoLayer(id))?.video.is_none() {
        return Err(bad(&format!("layer {} is not a video layer", id.0)));
    }
    let request = FootageRequest::parse(CMD, p)?;
    let keep = request.flag(p, "keepAltered", true)?;
    let source = request.source();
    let (footage, fps) = request.load(s, p, read)?;
    swap_footage(s, id, footage, Some(source), fps, keep, "Replace Footage")
}

/// Interpret Footage: the rate the footage plays at. The clip is retimed from it to the timeline's
/// rate, so 12 fps footage on a 24 fps timeline shows each frame twice. `retime: false` takes the
/// retiming off again (one footage frame per timeline frame).
fn interpret_footage(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "layer.videoLayers.interpretFootage";
    let fps = crate::timeline_cmds::fps_param(cmd, p)?;
    let retime = match p.get("retime") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(v) => return Err(EngineError::BadParams { cmd: cmd.into(), msg: format!("`retime` must be true or false, got {v}") }),
    };
    edit_video(s, "Interpret Footage", move |v, _| {
        if let Some(f) = fps {
            v.fps = f;
        }
        if !retime {
            v.interpret_fps = None;
        } else if let Some(f) = fps {
            v.interpret_fps = Some(f);
        }
        Ok(())
    })
}

/// Layer › Video Layers › Reload Frame: re-read the frame at the playhead from the layer's file
/// source, after the footage changed on disk. As in Photoshop, only that frame is reloaded: its
/// footage becomes the file's frame, and so does the frame shown unless it was painted on (only
/// Restore Frame and Restore All Frames discard paint). On a layer saved before footage frames
/// were stored, the frame shown stays, as it may be painted. Every other frame keeps its footage and
/// its edits. A file that no longer reaches the frame is an error and changes nothing.
fn reload_frame(s: &mut Session, _p: &Value) -> Result<Value> {
    let src = {
        let st = s.active().ok_or(EngineError::NoDocument)?;
        let id = st.active_layer.ok_or(EngineError::NoDocument)?;
        let v = st
            .doc
            .layer(id)
            .and_then(|l| l.video.as_ref())
            .ok_or_else(|| EngineError::BadParams { cmd: "layer.videoLayers.reloadFrame".into(), msg: "not a video layer".into() })?;
        v.source.clone()
    };
    let target = FootageTarget::of(s, None)?;
    let photocraft_doc::VideoSource::File { path } = src else {
        return Err(EngineError::BadParams { cmd: "layer.videoLayers.reloadFrame".into(), msg: "this layer has no file source to reload".into() });
    };
    // The footage path is stored in the document.
    let file = crate::doc_path::resolve(&path).map_err(|why| crate::doc_path::refusal("the footage", &path, why))?;
    // A layer loaded from one numbered file of a sequence remembers that file.
    let many = s.active().and_then(|st| st.doc.layer(st.active_layer?)?.video.as_ref().map(VideoData::len)).unwrap_or(1) > 1;
    let files = footage_files(&file.to_string_lossy(), many)?;
    let fmt = target.fmt;
    let Footage { mut frames, warnings, .. } = load_frames(&files, &target, &footage_import_options(s))?;
    let mut out = edit_frame(s, "Reload Frame", move |v, at| {
        if at >= frames.len() {
            return Err(EngineError::BadParams {
                cmd: "layer.videoLayers.reloadFrame".into(),
                msg: format!("the footage now has {} frames, so it has no frame {} to reload", frames.len(), at + 1),
            });
        }
        // A layer saved before footage frames were stored has no footage stack, and what it shows
        // may be painted. Its footage is the file's frames, not its painted ones, so Restore Frame
        // can still discard paint on the other frames. Nothing says what its frame at the
        // playhead was before, so that one may be painted: it stays as shown, and Restore Frame
        // brings the new footage.
        let legacy = v.original_frames.is_none();
        let n = v.frames.len();
        let original = v.original_frames.get_or_insert_with(|| (0..n).map(|i| frames.get(i).cloned().unwrap_or_else(|| blank_of(fmt))).collect());
        let fresh = frames.swap_remove(at);
        // Paint on the frame stays: the shown frame follows the file only while it is still the
        // footage. Restore Frame and Show Altered Video off then show the new file frame.
        let unpainted = !legacy && original.get(at).is_none_or(|footage| v.frames.get(at) == Some(footage));
        if let Some(footage) = original.get_mut(at) {
            *footage = fresh.clone();
        }
        if unpainted && let Some(shown) = v.frames.get_mut(at) {
            *shown = fresh;
        }
        Ok(())
    })?;
    if !warnings.is_empty() {
        out["warnings"] = Value::from(warnings);
    }
    Ok(out)
}

/// The pages of a TIFF that are pages of the document: full-resolution directories of the main
/// chain (not SubIFDs, thumbnails or masks), by index into [`photocraft_codecs::tiff_info`]'s
/// pages, and whether the walk listed every directory. Empty when the file can't be listed.
fn tiff_pages(bytes: &[u8]) -> (Vec<usize>, bool) {
    let Ok(info) = photocraft_codecs::tiff_info(bytes) else { return (Vec::new(), true) };
    let pages = info.pages.iter().enumerate().filter(|(_, p)| p.parent.is_none() && p.kind == photocraft_codecs::TiffPageKind::Page).map(|(i, _)| i).collect();
    (pages, info.complete)
}

/// Import › Video Frames to Layers: load frames from a file/sequence and add each as its own layer.
fn frames_to_layers(s: &mut Session, p: &Value) -> Result<Value> {
    let path = p
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| EngineError::BadParams { cmd: "file.import.videoFramesToLayers".into(), msg: "need `path`".into() })?
        .to_string();
    let target = FootageTarget::reading(s, None, crate::file_cmds::colorspace_param("file.import.videoFramesToLayers", p)?)?;
    let fmt = target.fmt;
    let Footage { frames, warnings, .. } = load_frames(&footage_files(&path, false)?, &target, &footage_import_options(s))?;
    let n = frames.len();
    s.edit("Video Frames to Layers", |doc, active| {
        let mut above = *active;
        let mut place = crate::layer_place::Place::AutoEditable;
        for (i, f) in frames.into_iter().enumerate() {
            let mut l = Layer::raster(format!("Frame {}", i + 1), fmt);
            if let LayerContent::Raster(surf) = &mut l.content {
                *surf = f;
            }
            above = Some(crate::layer_place::insert_new(doc, above, l, place));
            place = crate::layer_place::Place::AboveNew;
        }
        *active = above;
        Ok(())
    })?;
    Ok(json!({"layers": n, "warnings": warnings}))
}

/// The document's name without its extension, as a file name: a native document keeps whatever
/// name its file declares, parent-directory components included, and the frames are written
/// beside the chosen folder, not wherever the name leads.
fn safe_stem(name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = leaf.rsplit_once('.').map_or(leaf, |(a, _)| a).trim();
    if stem.is_empty() || stem.chars().all(|c| c == '.') { "video".to_string() } else { stem.to_string() }
}

/// The frames Render Video writes and the first one's number: the work area (`range`
/// `"workArea"`, the default), every frame (`"all"`), `{"start": N, "end": M}` for the frame
/// indices N to M, both included, or `from`..=`to`, frame numbers counted from
/// the timeline's `startNumber`. A document without a timeline renders its one frame.
fn render_frames(t: Option<&Timeline>, p: &Value) -> Result<std::ops::Range<usize>> {
    let cmd = "file.export.renderVideo";
    let bad = |msg: String| EngineError::BadParams { cmd: cmd.into(), msg };
    let last = t.map_or(1, |t| t.duration).max(1) - 1;
    let work = || t.map_or(0..1, Timeline::work_frames);
    let mut frames = match p.get("range").filter(|v| !v.is_null()) {
        None => work(),
        Some(Value::Object(o)) => {
            if let Some(key) = o.keys().find(|k| !matches!(k.as_str(), "start" | "end")) {
                return Err(bad(format!("`range` takes `start` and `end`, not `{key}`")));
            }
            let frame = |key: &str| -> Result<usize> {
                o.get(key)
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n <= last)
                    .ok_or_else(|| bad(format!("`{key}`: An integer between 0 and {last} is required.")))
            };
            let (start, end) = (frame("start")?, frame("end")?);
            if end < start {
                return Err(bad("The range of frames is incorrect.".into()));
            }
            start..end + 1
        }
        Some(v) => match v.as_str() {
            Some("workArea") => work(),
            Some("all") => 0..last + 1,
            _ => return Err(bad(format!("`range` must be \"workArea\", \"all\" or {{\"start\": N, \"end\": M}} (or give `from` and `to`), got {v}"))),
        },
    };
    let Some(t) = t else { return Ok(frames) };
    let number = |key: &str| -> Result<Option<i64>> {
        match p.get(key).filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(v) => v.as_i64().map(Some).ok_or_else(|| bad(format!("`{key}` must be a whole frame number, got {v}"))),
        }
    };
    if let Some(from) = number("from")? {
        frames.start = t.frame_of(from);
    }
    if let Some(to) = number("to")? {
        frames.end = t.frame_of(to) + 1;
    }
    if frames.start >= frames.end {
        return Err(bad(format!("`from` {} comes after `to` {}", t.number(frames.start), t.number(frames.end.saturating_sub(1)))));
    }
    Ok(frames)
}

/// How Render Video writes each frame.
struct RenderFormat {
    encode: photocraft_codecs::EncodeOptions,
    /// The frames' bit depth when it isn't the document's.
    sample: Option<photocraft_color::SampleType>,
    /// Keep the transparency; off, the frames are composited over black. A PNG's alpha is
    /// [`RenderAlpha`]'s.
    alpha: bool,
    /// OpenEXR: write half float.
    exr_half: bool,
}

/// A float OpenEXR file with its samples as half float.
fn half_exr(bytes: &[u8], opts: &photocraft_codecs::EncodeOptions) -> Result<Vec<u8>> {
    let failed = |e: photocraft_codecs::CodecError| EngineError::Other(format!("render frame: {e}"));
    let image = photocraft_codecs::decode(bytes).map_err(failed)?;
    let half = image.converted(image.layout(), photocraft_codecs::SampleType::F16);
    photocraft_codecs::encode(&half, photocraft_codecs::Format::OpenExr, opts).map_err(failed)
}

impl RenderFormat {
    /// `depth` (8 or 16 for PNG and TIFF, 16 = half or 32 = float for OpenEXR), `exrCompression`,
    /// `quality` (JPEG) and `alpha`.
    fn parse(format: &str, p: &Value) -> Result<Self> {
        use photocraft_color::SampleType;
        use photocraft_codecs::ExrCompression as C;
        let bad = |msg: String| EngineError::BadParams { cmd: "file.export.renderVideo".into(), msg };
        let given = |key: &str| p.get(key).filter(|v| !v.is_null());
        let mut encode = photocraft_codecs::EncodeOptions::default();
        let exr = format.eq_ignore_ascii_case("exr");
        let mut exr_half = false;
        let sample = match given("depth") {
            None => None,
            Some(v) => match (v.as_u64(), exr) {
                (Some(16), true) => {
                    exr_half = true;
                    Some(SampleType::F32)
                }
                (Some(32), true) => Some(SampleType::F32),
                (Some(8), false) => Some(SampleType::U8),
                (Some(16), false) => Some(SampleType::U16),
                _ => {
                    let allowed = if exr { "16 (half) or 32 (float)" } else { "8 or 16" };
                    return Err(bad(format!("`depth` must be {allowed} for {format}, got {v}")));
                }
            },
        };
        if let Some(v) = given("exrCompression") {
            encode.exr_compression = match v.as_str() {
                Some("none") => C::None,
                Some("rle") => C::Rle,
                Some("zips") => C::Zip1,
                Some("zip") => C::Zip16,
                Some("piz") => C::Piz,
                _ => return Err(bad(format!("`exrCompression` must be none, rle, zips, zip or piz, got {v}"))),
            };
        }
        if let Some(v) = given("quality") {
            let q = v.as_u64().filter(|q| (1..=100).contains(q)).ok_or_else(|| bad(format!("`quality` must be 1 to 100, got {v}")))?;
            encode.jpeg_quality = u8::try_from(q).unwrap_or(100);
        }
        // Checked by `render_alpha`.
        let png = format.eq_ignore_ascii_case("png");
        let off = given("alpha").is_some_and(|v| v.as_str() == Some("none"));
        Ok(Self { encode, sample, alpha: png || !off, exr_half })
    }

    /// The document a frame is written from: itself, or its composite in the depth asked for.
    fn frame(&self, doc: Document) -> Result<Document> {
        if self.sample.is_none() && self.alpha {
            return Ok(doc);
        }
        let own = doc.pixel_format();
        let fmt = photocraft_color::PixelFormat::new(own.mode, self.sample.unwrap_or(own.sample), self.alpha);
        let surface = photocraft_compose::flatten_to_surface(&doc, fmt, (!self.alpha).then_some([0.0; 3]));
        let mut out = Document::new(doc.name.clone(), doc.size, fmt.mode, fmt.sample);
        out.icc_profile = doc.icc_profile.clone();
        out.resolution_dpi = doc.resolution_dpi;
        out.layers = vec![Layer::new("Frame", LayerContent::Raster(surface))].into();
        Ok(out)
    }
}

/// A rendered frame's file name: `pattern` with its last run of `#` replaced by `number`, padded
/// with zeros to the run's length (`plate.####` → `plate.1009`), then `.{format}`. A pattern
/// without `#` gets `_####` added.
fn frame_file_name(pattern: &str, number: i64, format: &str) -> String {
    let (head, run, tail) = match pattern.rfind('#') {
        Some(last) => {
            let first = pattern[..=last].trim_end_matches('#').len();
            (&pattern[..first], last + 1 - first, &pattern[last + 1..])
        }
        None => (pattern, 0, ""),
    };
    if run == 0 {
        return format!("{head}_{number:04}.{format}");
    }
    format!("{head}{number:0run$}{tail}.{format}")
}

/// Export › Render Video: composite the whole document at each frame of the work area (or
/// `range`, `from`/`to`) and write an image sequence numbered from the timeline's `startNumber`
/// (`{dir}/{stem}_NNNN.{format}`, or the `name` pattern's `####`). Clean-room; no proprietary codec.
fn render_video(s: &mut Session, p: &Value) -> Result<Value> {
    let dir = p.get("dir").and_then(Value::as_str).ok_or_else(|| EngineError::BadParams { cmd: "file.export.renderVideo".into(), msg: "need `dir`".into() })?;
    std::fs::create_dir_all(dir).map_err(|e| EngineError::Other(format!("mkdir `{dir}`: {e}")))?;
    render_video_with(s, p, |name, bytes| crate::file_cmds::write_file(&format!("{dir}/{name}"), bytes), |_, _| true)
}

/// Render through a caller-owned writer. The writer receives one filename, never an ambient
/// directory. Returning false from progress stops at a frame boundary; the caller owns cleanup.
pub fn render_video_with(
    s: &Session,
    p: &Value,
    mut write: impl FnMut(&str, &[u8]) -> Result<()>,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Value> {
    let dir = p.get("dir").and_then(Value::as_str).unwrap_or("");
    let format = p.get("format").and_then(Value::as_str).unwrap_or("png");
    let alpha = render_alpha(p)?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let mut base = (*st.doc).clone();
    store(&mut base);
    let duration = base.timeline.as_ref().map_or(1, |t| t.duration).max(1);
    // Loaded timelines bypass the duration validation used by timeline.create/setProps.
    if duration > crate::timeline_cmds::MAX_DURATION {
        return Err(EngineError::Other(format!("the timeline is {duration} frames; Render Video is limited to {} frames", crate::timeline_cmds::MAX_DURATION)));
    }
    let range = render_frames(base.timeline.as_ref(), p)?;
    let frames = range.len();
    let bad = |msg: String| EngineError::BadParams { cmd: "file.export.renderVideo".into(), msg };
    // The frames' own numbers, or counted from `startingNumber`; a `{start, end}` range counts from 0.
    let first_number = match p.get("startingNumber").filter(|v| !v.is_null()) {
        None => p.get("range").is_some_and(Value::is_object).then_some(0),
        Some(v) => Some(v.as_i64().filter(|n| n.unsigned_abs() <= 1_000_000_000).ok_or_else(|| bad(format!("`startingNumber` must be a whole number, got {v}")))?),
    };
    let first_frame = range.start;
    let number = |f: usize| match first_number {
        Some(n) => n.saturating_add(i64::try_from(f - first_frame.min(f)).unwrap_or(0)),
        None => base.timeline.as_ref().map_or(0, |t| t.number(f)),
    };
    let digits = match p.get("digits").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(v.as_u64().filter(|n| (1..=10).contains(n)).ok_or_else(|| bad(format!("`digits` must be 1 to 10, got {v}")))? as usize),
    };
    let frame_format = RenderFormat::parse(format, p)?;
    // Only the GIF delay reads the rate (frames come from the duration); rates under 1 fps are
    // valid timelines, so only an unusable loaded rate falls back to 30.
    let fps = base.timeline.as_ref().map(|t| t.fps).filter(|f| f.is_finite() && *f > 0.0).unwrap_or(30.0);
    let stem = safe_stem(&base.name);
    // A `name` pattern is a file name, never a path: only its last component is used.
    let pattern = match p.get("name").and_then(Value::as_str).map(|n| n.rsplit(['/', '\\']).next().unwrap_or(n).trim()) {
        Some(n) if !n.is_empty() && !n.chars().all(|c| c == '.') => n.replace("<name>", &stem),
        _ => format!("{stem}_####"),
    };
    // `digits` sets the padding whatever the pattern's own run of # says.
    let pattern = match (digits, pattern.rfind('#')) {
        (None, _) => pattern,
        (Some(d), Some(last)) => {
            let first = pattern[..=last].trim_end_matches('#').len();
            format!("{}{}{}", &pattern[..first], "#".repeat(d), &pattern[last + 1..])
        }
        (Some(d), None) => format!("{pattern}_{}", "#".repeat(d)),
    };
    let fmt = base.pixel_format();
    let bounds = base.bounds();
    let (w, h) = (bounds.width() as usize, bounds.height() as usize);

    let cancelled = || EngineError::Other("render cancelled".into());
    if !progress(0, frames) {
        return Err(cancelled());
    }

    // The format is resolved as the encoder resolves it, so ".gif" and "GIF" are GIF and ".png"
    // and "PNG" are PNG too.
    let ext = format.rsplit(['.', '/', '\\']).next().unwrap_or(format);
    let codec = photocraft_formats::from_extension(ext).and_then(photocraft_formats::Format::raster_codec);

    // Animated GIF: one file, every frame quantised to its own palette.
    if codec == Some(photocraft_codecs::Format::Gif) {
        // Each frame is staged as f32 RGBA and every encoded frame is kept until the file is written;
        // reject over-budget sizes before an infallible allocation can abort the process.
        check_gif_budget(w as u64, h as u64, frames as u64).map_err(EngineError::Other)?;
        let delay = (100.0 / fps).round().clamp(1.0, 65535.0) as u16;
        let mut gframes = Vec::with_capacity(frames);
        for (done, f) in range.clone().enumerate() {
            let mut doc = base.clone();
            if let Some(t) = &mut doc.timeline {
                t.current = f;
            }
            sync(&mut doc);
            // The frames never reach the export pipeline's scratch check: refuse the placeholder
            // pixels of a failed read before they are encoded as real ones.
            let guard = crate::artboard_cmds::ScratchGuard::new(&doc)?;
            let surf = crate::file_cmds::flattened(&doc, fmt);
            let mut px = vec![[0.0f32; 4]; w * h];
            surf.read_rgba_into(bounds, &mut px);
            guard.check()?;
            gframes.push(gif_frame(px, w, delay)?);
            // The final report follows encoding/writing, so total means the output exists.
            if !progress((done + 1).min(frames.saturating_sub(1)), frames) {
                return Err(cancelled());
            }
        }
        let gif = photocraft_codecs::web::encode_gif_animated(w as u32, h as u32, &gframes, true).map_err(|e| EngineError::Other(e.to_string()))?;
        let name = format!("{stem}.gif");
        write(&name, &gif)?;
        if !progress(frames, frames) {
            return Err(cancelled());
        }
        let path = format!("{dir}/{name}");
        return Ok(json!({"frames": frames, "file": path}));
    }

    // Image sequence.
    // PSD / PSB frames would embed the files linked smart objects name: not for a restricted session.
    let opts = photocraft_io::ExportOptions { read_linked_files: s.authorize.is_none(), encode: frame_format.encode.clone(), ..Default::default() };
    // Only a PNG sequence can hold the alpha the option chooses; other formats ignore it.
    let alpha = (codec == Some(photocraft_codecs::Format::Png)).then_some(alpha);
    let mut files = Vec::new();
    for (done, f) in range.clone().enumerate() {
        let mut doc = base.clone();
        if let Some(t) = &mut doc.timeline {
            t.current = f;
        }
        sync(&mut doc);
        let mut doc = frame_format.frame(doc)?;
        if let Some(alpha) = alpha {
            // The frame is flattened here, before the export pipeline's scratch check, which then
            // sees only the matted copy: refuse placeholder pixels from a failed read ourselves.
            let guard = crate::artboard_cmds::ScratchGuard::new(&doc)?;
            let matted = matted_frame(&doc, alpha)?;
            guard.check()?;
            doc = matted;
        }
        let n = number(f);
        let path = frame_file_name(&pattern, n, format);
        let bytes = photocraft_io::export(&doc, format, &opts).map(|r| r.bytes).map_err(|e| EngineError::Other(format!("render frame {n}: {e}")))?;
        let bytes = if frame_format.exr_half { half_exr(&bytes, &frame_format.encode)? } else { bytes };
        write(&path, &bytes)?;
        files.push(path);
        if !progress(done + 1, frames) {
            return Err(cancelled());
        }
    }
    Ok(json!({"frames": files.len(), "dir": dir, "first": number(range.start), "last": number(range.end - 1)}))
}

/// Render Video's Alpha Channel choice for a sequence frame (#14163).
#[derive(Clone, Copy, Debug, PartialEq)]
enum RenderAlpha {
    /// No alpha in the file: the colours are composited over black, so transparent areas are black.
    None,
    /// The alpha is kept and fully transparent pixels take this colour: white for Straight, the
    /// matte for the premultiplied choices. Partly transparent pixels keep their colour and alpha
    /// (the issue measured only fully transparent ones).
    Kept([f32; 3]),
}

/// `alpha` and `matte` of `file.export.renderVideo`; a wrong type or name is an error.
fn render_alpha(p: &Value) -> Result<RenderAlpha> {
    let bad = |msg: &str| EngineError::BadParams { cmd: "file.export.renderVideo".into(), msg: msg.into() };
    let matte = match p.get("matte") {
        None | Some(Value::Null) => [0.0; 3],
        // `parse_hex` also reads "rrggbb" and "#rrggbbaa"; the matte is "#rrggbb" only.
        Some(Value::String(c)) => crate::commands::parse_hex(c)
            .filter(|_| c.len() == 7 && c.starts_with('#'))
            .map(|c| [c[0], c[1], c[2]])
            .ok_or_else(|| bad("`matte` must be \"#rrggbb\" or [r, g, b] in 0..1"))?,
        Some(Value::Array(a)) if a.len() == 3 => {
            let mut c = [0.0; 3];
            for (slot, v) in c.iter_mut().zip(a) {
                *slot = v.as_f64().filter(|x| (0.0..=1.0).contains(x)).ok_or_else(|| bad("`matte` as an array must hold 3 numbers in 0..1"))? as f32;
            }
            c
        }
        Some(_) => return Err(bad("`matte` must be \"#rrggbb\" or [r, g, b] in 0..1")),
    };
    match p.get("alpha") {
        None | Some(Value::Null) => Ok(RenderAlpha::None),
        Some(Value::String(a)) => match a.as_str() {
            "none" => Ok(RenderAlpha::None),
            "straight" | "premultipliedWhite" => Ok(RenderAlpha::Kept([1.0; 3])),
            "premultipliedBlack" => Ok(RenderAlpha::Kept([0.0; 3])),
            "premultipliedColor" => Ok(RenderAlpha::Kept(matte)),
            _ => Err(bad("`alpha` must be \"none\", \"straight\", \"premultipliedBlack\", \"premultipliedWhite\" or \"premultipliedColor\"")),
        },
        Some(_) => Err(bad("`alpha` must be a string")),
    }
}

/// `doc` as one layer holding its composite with `alpha` applied, at the document's own depth.
/// A frame left fully opaque is written without alpha, as any opaque export is.
fn matted_frame(doc: &Document, alpha: RenderAlpha) -> Result<Document> {
    let fmt = doc.pixel_format();
    let bounds = doc.bounds();
    let mut surf = crate::file_cmds::flattened_checked(doc, fmt, "file.export.renderVideo")?;
    let n = fmt.channels();
    let color = fmt.mode.color_channels();
    let paint = |rgb: [f32; 3]| photocraft_raster::from_rgba(&fmt, [rgb[0], rgb[1], rgb[2], 1.0]);
    let black = paint([0.0; 3]);
    let clear = paint(if let RenderAlpha::Kept(c) = alpha { c } else { [0.0; 3] });
    let mut band = Vec::new();
    // A band of tile rows at a time, so no frame-sized float buffer is held.
    for y in (bounds.y0..bounds.y1).step_by(photocraft_geom::TILE_SIZE as usize) {
        let rows = photocraft_geom::Rect::new(bounds.x0, y, bounds.x1, (y + photocraft_geom::TILE_SIZE).min(bounds.y1));
        surf.read_region_into(rows, &mut band);
        for px in band.chunks_exact_mut(n) {
            let a = px[color].clamp(0.0, 1.0);
            match alpha {
                RenderAlpha::None => {
                    for (c, k) in px[..color].iter_mut().zip(&black) {
                        *c = *c * a + k * (1.0 - a);
                    }
                    px[color] = 1.0;
                }
                RenderAlpha::Kept(_) if a <= 0.0 => px[..color].copy_from_slice(&clear[..color]),
                RenderAlpha::Kept(_) => {}
            }
        }
        surf.write_region(rows, &band);
    }
    let mut out = doc.clone();
    out.layers = vec![Layer::new("Layer 0", LayerContent::Raster(surf))].into();
    Ok(out)
}

/// One animated GIF frame from straight RGBA pixels, as Save for Web's GIF does (#3061): pixels
/// under 50 % opacity get the frame's transparent index, the rest are drawn opaque, and the
/// palette is built from the visible pixels with one entry kept for transparency.
fn gif_frame(mut px: Vec<[f32; 4]>, w: usize, delay_cs: u16) -> Result<photocraft_codecs::web::GifFrame> {
    use photocraft_algo::quantize::{self, Dither, Forced, PaletteKind};
    let transparent = px.iter().any(|p| p[3] < 0.5);
    let visible: Vec<[f32; 4]> = px.iter().filter(|p| p[3] >= 0.5).map(|p| [p[0], p[1], p[2], 1.0]).collect();
    // A fully transparent frame still needs a palette.
    let src = if visible.is_empty() { &px } else { &visible };
    let mut pal = quantize::build_palette(src, PaletteKind::Adaptive, if transparent { 255 } else { 256 }, Forced::None).map_err(EngineError::Other)?;
    let t = transparent.then(|| {
        pal.truncate(255);
        pal.push(pal.first().copied().unwrap_or([0, 0, 0]));
        pal.len() - 1
    });
    let indices = quantize::quantize(&mut px, w, &pal, Dither::None, 1.0, t);
    Ok(photocraft_codecs::web::GifFrame { indices, palette: pal, transparent: t.map(|i| i as u8), delay_cs })
}

macro_rules! spec {
    ($id:expr, $label:expr, $menu:expr, $en:expr, $run:expr) => {
        CommandSpec { id: $id, label: $label, menu: $menu, shortcut: None, params: "{} → {}", enabled: $en, journal: true, run: $run }
    };
}

pub fn specs() -> Vec<CommandSpec> {
    let vl = &["Layer", "Video Layers"] as &[&str];
    vec![
        spec!("layer.videoLayers.newBlankVideoLayer", "New Blank Video Layer", vl, has_doc, |s, p| new_blank(s, p)),
        spec!("layer.videoLayers.insertBlankFrame", "Insert Blank Frame", vl, active_video, |s, p| insert_blank(s, p)),
        spec!("layer.videoLayers.duplicateFrame", "Duplicate Frame", vl, active_video, |s, p| duplicate_frame(s, p)),
        spec!("layer.videoLayers.deleteFrame", "Delete Frame", vl, active_video, |s, p| delete_frame(s, p)),
        spec!("layer.videoLayers.restoreFrame", "Restore Frame", vl, active_video, |s, p| restore_frame(s, p)),
        spec!("layer.videoLayers.restoreAllFrames", "Restore All Frames", vl, active_video, |s, p| restore_all(s, p)),
        spec!("layer.videoLayers.showAlteredVideo", "Show Altered Video", vl, active_video, |s, p| show_altered(s, p)),
        spec!("layer.videoLayers.rasterize", "Rasterize", vl, active_video, |s, p| rasterize(s, p)),
        spec!("layer.rasterize.video", "Video", &["Layer", "Rasterize"], active_video, |s, p| rasterize(s, p)),
        spec!("layer.videoLayers.newVideoLayerFromFile", "New Video Layer from File…", vl, has_doc, |s, p| new_from_file(s, p)),
        CommandSpec {
            params: r#"{"path":file} → {frames, warnings?}"#,
            ..spec!("layer.videoLayers.replaceFootage", "Replace Footage…", vl, active_video, |s, p| replace_footage(s, p))
        },
        CommandSpec {
            params: r#"{"fps":number? (omitted or null keeps the current frame rate)} → {frames}"#,
            ..spec!("layer.videoLayers.interpretFootage", "Interpret Footage…", vl, active_video, |s, p| interpret_footage(s, p))
        },
        spec!("layer.videoLayers.reloadFrame", "Reload Frame", vl, active_video, |s, p| reload_frame(s, p)),
        CommandSpec {
            params: r#"{"path":str (media file or image sequence folder)} → {layers,warnings}"#,
            ..spec!("file.import.videoFramesToLayers", "Video Frames to Layers…", &["File", "Import"], has_doc, |s, p| frames_to_layers(s, p))
        },
        CommandSpec {
            id: "file.openImageSequence",
            label: "Open Image Sequence…",
            menu: &["File"],
            shortcut: None,
            params: r#"{"path":file (one of the numbered files, or their folder), "fps":number?, "sequence":bool=true (false: open `path`, or each of `paths` (1 to 64), as File › Open does, no timeline), "paths":[file]?, "colorspace":str? (what EXR files hold: an OpenColorIO colour space such as "ACES - ACEScg" or a PhotoCraft profile id; "auto" or absent: the pipeline's rules, the files' chromaticities, then preferences)} → {document, layer, frames}"#,
            enabled: |_| Ok(()),
            journal: false,
            run: open_sequence,
        },
        CommandSpec {
            params: r##"{"dir":folder,"format":"png|jpg|psd|tiff|exr|…|gif"="png","alpha":"none|straight|premultipliedBlack|premultipliedWhite|premultipliedColor"="none" (png sequences: none writes no alpha, transparent areas black; other formats keep their transparency unless it is "none"),"matte":"#rrggbb"|[r,g,b]=black,"range":"workArea|all"="workArea" (or an object with start and end, frame indices from 0, both included: files then count from 0),"from":frameNumber?,"to":frameNumber?,"name":"<name>.####"?,"startingNumber":int?,"digits":1..10?,"depth":8|16? (EXR: 16 half, 32 float),"exrCompression":"none|rle|zips|zip|piz"="zip","quality":1..100?} → {frames, dir, first, last}"##,
            ..spec!("file.export.renderVideo", "Render Video…", &["File", "Export"], render_video_enabled, |s, p| render_video(s, p))
        },
    ]
}

#[cfg(test)]
mod render_video_range_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "video_cmds/render_video_alpha_tests.rs"]
mod render_video_alpha_tests;

#[cfg(test)]
#[path = "video_cmds/render_video_enabled_tests.rs"]
mod render_video_enabled_tests;
