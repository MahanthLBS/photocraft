//! Merging layers onto a video layer, and what other merges do to one.
//!
//! Merging onto a video layer (Merge Down, Merge Layers with it lowest, Stamp Down) puts the upper
//! layers' pixels into the frame at the playhead, as painting does: the layer keeps its frames, its
//! original footage (so Restore Frame takes the merge off again), its blending, mask and effects. An
//! upper layer that changes over time (a video layer, or a still one with a frame range) goes into
//! every frame it shows on.
//!
//! Any other merge of a video layer leaves a still of the frame at the playhead. That needs
//! `"videoLayers": "currentFrame"` from the caller, so nothing drops a sequence by accident; the UI
//! asks first ([`at_risk`]).

use photocraft_doc::{Document, Layer, LayerContent, LayerId};
use photocraft_geom::{Rect, TILE_SIZE};
use photocraft_raster::Surface;
use serde_json::Value;

use crate::video_cmds::{self, Clock};
use crate::{EngineError, Result, Session};

/// The `videoLayers` value that lets a merge keep only a video layer's current frame.
pub const CURRENT_FRAME: &str = "currentFrame";


/// Whether what the layer shows changes along the timeline.
fn timed(l: &Layer) -> bool {
    l.video.is_some() || l.frame_range.is_some() || l.children().is_some_and(|c| c.iter().any(timed))
}

/// The timeline frames a timed layer shows something on.
fn span(l: &Layer, fps: f32, duration: usize) -> Option<std::ops::Range<i64>> {
    let union = |a: Option<std::ops::Range<i64>>, b: Option<std::ops::Range<i64>>| match (a, b) {
        (Some(a), Some(b)) => Some(a.start.min(b.start)..a.end.max(b.end)),
        (a, b) => a.or(b),
    };
    let whole = 0..i64::try_from(duration).unwrap_or(i64::MAX);
    let own = match (&l.video, l.children()) {
        (Some(v), _) => Some(v.span(fps)).filter(|r| !r.is_empty()),
        (None, Some(children)) => children.iter().filter(|c| c.visible).fold(None, |acc, c| union(acc, span(c, fps, duration))),
        (None, None) => Some(whole.clone()),
    };
    match (own, l.frame_range) {
        (Some(own), Some(r)) => {
            let frames = own.start.max(i64::try_from(r.first).unwrap_or(i64::MAX))..own.end.min(i64::try_from(r.last).unwrap_or(i64::MAX - 1) + 1);
            (frames.start < frames.end).then_some(frames)
        }
        (own, _) => own,
    }
}

/// The names of the video layers a merge would flatten to their current frame: what the UI names
/// in its question. Empty for any other command, for a merge that keeps every frame, and when
/// `params` already say to go ahead.
pub fn at_risk(s: &Session, id: &str, params: &Value) -> Vec<String> {
    let Some(st) = s.active() else { return Vec::new() };
    if params.get("videoLayers").is_some_and(|v| !v.is_null()) {
        return Vec::new();
    }
    let doc = &st.doc;
    let names = |layers: &[&Layer]| -> Vec<String> {
        fn rec(l: &Layer, out: &mut Vec<String>) {
            if l.video.as_ref().is_some_and(|v| v.len() > 1) {
                out.push(l.name.clone());
            }
            for c in l.children().unwrap_or_default() {
                rec(c, out);
            }
        }
        let mut out = Vec::new();
        for l in layers {
            rec(l, &mut out);
        }
        out
    };
    let target = || params.get("layer").and_then(Value::as_u64).map(LayerId).or(st.active_layer);
    let down = |id: Option<LayerId>| -> Vec<String> {
        let Some(path) = id.and_then(|id| doc.path_of(id)) else { return Vec::new() };
        let Some((&idx, parent)) = path.split_last() else { return Vec::new() };
        let Some(below) = idx.checked_sub(1) else { return Vec::new() };
        let lower = doc.layer_at(&[parent, &[below]].concat());
        match (lower, doc.layer_at(&path)) {
            (Some(lower), Some(upper)) if lower.video.is_none() => names(&[lower, upper]),
            _ => Vec::new(),
        }
    };
    let group = |id: Option<LayerId>| id.and_then(|id| doc.layer(id)).filter(|l| l.is_group()).map_or_else(Vec::new, |l| names(&[l]));
    match id {
        "layer.mergeDown" => down(target()),
        "layer.mergeGroup" => group(target()),
        "layer.mergeLayers" => {
            let sel = crate::layer_multi_cmds::selected(s);
            if sel.len() < 2 {
                let is_group = sel.first().and_then(|id| doc.layer(*id)).is_some_and(Layer::is_group);
                return if is_group { group(sel.first().copied()) } else { down(sel.first().copied()) };
            }
            let ids = crate::layer_multi_cmds::top_level(doc, &sel);
            let layers: Vec<&Layer> = ids.iter().filter_map(|id| doc.layer(*id)).collect();
            match layers.iter().find(|l| l.visible) {
                // Hidden selected layers are discarded whatever the lowest is.
                Some(lowest) if lowest.video.is_some() => names(&layers.iter().copied().filter(|l| !l.visible).collect::<Vec<_>>()),
                _ => names(&layers),
            }
        }
        "layer.mergeVisible" => names(&doc.layers.iter().filter(|l| l.visible).collect::<Vec<_>>()),
        "layer.flattenImage" => names(&doc.layers.iter().collect::<Vec<_>>()),
        _ => Vec::new(),
    }
}

/// Refuses a merge into a still that would drop frames, unless the caller asked for that.
pub(crate) fn check(s: &Session, cmd: &str, p: &Value) -> Result<()> {
    match p.get("videoLayers") {
        None | Some(Value::Null) => {}
        Some(Value::String(v)) if v == CURRENT_FRAME => return Ok(()),
        Some(v) => return Err(EngineError::BadParams { cmd: cmd.into(), msg: format!("`videoLayers` must be \"{CURRENT_FRAME}\", got {v}") }),
    }
    match at_risk(s, cmd, p).first() {
        Some(name) => Err(EngineError::Other(format!(
            "the merge would keep only the current frame of the video layer “{name}” (merge onto the video layer instead, or pass \"videoLayers\":\"{CURRENT_FRAME}\" to keep just that frame)"
        ))),
        None => Ok(()),
    }
}

/// The pixels of `frame` with `uppers` (bottom to top, as they show at the document's playhead)
/// over them; `None` when they draw nothing. Tiles they don't change stay shared with `frame`.
fn over(doc: &Document, frame: &Surface, uppers: &[Layer]) -> Option<Surface> {
    let canvas = doc.bounds();
    let mut tmp = doc.clone();
    let mut layers = vec![Layer::new("frame", LayerContent::Raster(frame.clone()))];
    layers.extend(uppers.iter().cloned());
    tmp.layers = layers;
    video_cmds::sync(&mut tmp);
    let area = tmp
        .layers
        .iter()
        .skip(1)
        .filter(|l| l.shown())
        .map(|l| {
            let bounds = photocraft_compose::layer_bounds(l, canvas);
            let reach = if bounds.is_empty() { canvas } else { canvas.union(&bounds) };
            photocraft_compose::composite_bounds(l, reach).unwrap_or(canvas)
        })
        .filter(|r| !r.is_empty())
        .reduce(|a, b| a.union(&b))?;
    let merged = photocraft_compose::composite_to_surface(&tmp, area, frame.format(), None);
    let mut out = frame.clone();
    // Tile rows, so a whole-frame merge never holds a second float copy of the frame.
    let mut y = area.y0;
    while y < area.y1 {
        let next = y.div_euclid(TILE_SIZE).saturating_add(1).saturating_mul(TILE_SIZE).min(area.y1);
        let band = Rect::new(area.x0, y, area.x1, next.max(y + 1));
        out.write_region(band, &merged.read_region(band));
        y = band.y1;
    }
    let shared: Vec<_> = out
        .tiles()
        .filter_map(|(c, t)| frame.tile(*c).filter(|f| !std::sync::Arc::ptr_eq(f, t) && ***f == **t).map(|f| (*c, f.clone())))
        .collect();
    out.put_tiles(shared);
    Some(out)
}

/// The video layer `lower` with `uppers` (bottom to top) merged into its frames.
pub(crate) fn bake(doc: &Document, lower: &Layer, uppers: &[Layer]) -> Result<Layer> {
    let clock: Clock = video_cmds::clock(doc);
    let fps = clock.map_or(30.0, |(_, fps)| fps);
    let duration = doc.timeline.as_ref().map_or(1, |t| t.duration.max(1));
    let mut out = lower.clone();
    // The layer's content holds paint its frame doesn't have yet.
    video_cmds::store_layers(std::slice::from_mut(&mut out), clock);
    let Some(v) = &mut out.video else { return Err(EngineError::Other("the layer below is not a video layer".into())) };
    if video_cmds::shows_original(v) {
        return Err(EngineError::Other(video_cmds::ALTERED_OFF.into()));
    }
    let mut uppers: Vec<Layer> = uppers.iter().filter(|l| l.visible).cloned().collect();
    if uppers.is_empty() {
        return Ok(out);
    }
    // So does theirs, and each frame below is read from their frames.
    video_cmds::store_layers(&mut uppers, clock);
    let here = clock.map_or(0, |(at, _)| at);
    let still = uppers.iter().any(|l| !timed(l));
    if still && video_cmds::source_frame(v, clock).is_none() {
        return Err(EngineError::Other(video_cmds::OUTSIDE_CLIP.into()));
    }
    // The timeline frames that change: the current one for a still layer, every frame a timed
    // layer shows on.
    let moving = uppers
        .iter()
        .filter(|l| timed(l))
        .filter_map(|l| span(l, fps, duration))
        .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end));
    if let Some(moving) = &moving {
        grow_to(v, moving, fps, lower.surface().map(Surface::format))?;
    }
    let mut at: Vec<i64> = moving.into_iter().flatten().collect();
    let here_i = i64::try_from(here).unwrap_or(i64::MAX);
    if still && !at.contains(&here_i) {
        at.push(here_i);
    }
    let start = v.start;
    for frame in at {
        // Footage frames are found from the clip's start: a clip may begin before the timeline.
        let source = if v.interpret_fps.is_some() { usize::try_from(frame).ok().and_then(|f| v.source_at(f, fps)) } else { usize::try_from(frame.saturating_sub(start)).ok() };
        let Some(source) = source else { continue };
        let Some(pixels) = v.frames.get(source) else { continue };
        let mut now = doc.clone();
        if let Some(t) = &mut now.timeline {
            // Before the timeline's start, the upper clips are read by shifting them instead.
            t.current = usize::try_from(frame).unwrap_or(0);
        }
        let shift = if frame < 0 { frame } else { 0 };
        let showing: Vec<Layer> = uppers
            .iter()
            .filter(|l| timed(l) || frame == here_i)
            .cloned()
            .map(|mut l| {
                if shift != 0 {
                    shift_clips(&mut l, shift);
                }
                l
            })
            .collect();
        if let Some(merged) = over(&now, pixels, &showing)
            && let Some(slot) = v.frames.get_mut(source)
        {
            *slot = merged;
        }
    }
    v.share_unpainted_tiles();
    video_cmds::sync_layers(std::slice::from_mut(&mut out), clock);
    Ok(out)
}

/// Moves every clip in the layer by `-by` frames, so timeline frame `by` reads as frame 0.
fn shift_clips(l: &mut Layer, by: i64) {
    if let Some(v) = &mut l.video {
        v.start = v.start.saturating_sub(by);
    }
    for c in l.children_mut().into_iter().flatten() {
        shift_clips(c, by);
    }
}

/// Adds blank frames so the clip covers `frames` too. Refused where that would show frames the
/// clip's trims hide, or with retimed footage, whose frames don't match the timeline's.
fn grow_to(v: &mut photocraft_doc::VideoData, frames: &std::ops::Range<i64>, fps: f32, fmt: Option<photocraft_color::PixelFormat>) -> Result<()> {
    if v.interpret_fps.is_some() {
        return Err(EngineError::Other("the layer below plays at its own rate (Interpret Footage); turn its retiming off before merging a clip onto it".into()));
    }
    let own = v.span(fps);
    let before = usize::try_from(own.start.saturating_sub(frames.start)).unwrap_or(0);
    let after = usize::try_from(frames.end.saturating_sub(own.end)).unwrap_or(0);
    if before == 0 && after == 0 {
        return Ok(());
    }
    if (before > 0 && v.trim_in > 0) || (after > 0 && v.trim_out.is_some_and(|end| end < v.len())) {
        return Err(EngineError::Other("the upper clip reaches past the trimmed end of the video layer below; move or trim one of them first".into()));
    }
    if v.len().saturating_add(before).saturating_add(after) > crate::timeline_cmds::MAX_DURATION {
        return Err(EngineError::Other(format!("a video layer is limited to {} frames", crate::timeline_cmds::MAX_DURATION)));
    }
    let Some(fmt) = fmt else { return Ok(()) };
    let blank = || Surface::new(fmt);
    let extend = |stack: &mut Vec<Surface>| {
        stack.splice(0..0, std::iter::repeat_with(blank).take(before));
        stack.extend(std::iter::repeat_with(blank).take(after));
    };
    extend(&mut v.frames);
    if let Some(original) = &mut v.original_frames {
        extend(original);
    }
    v.start = v.start.saturating_sub(i64::try_from(before).unwrap_or(0));
    if let Some(end) = &mut v.trim_out {
        *end = end.saturating_add(before).saturating_add(after);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
