//! The Timeline panel's clips: move a video layer's clip along the timeline, trim its ends and
//! split it. Nothing is cut away: the clip's frames stay in the layer and trims only hide them
//! ([`photocraft_doc::VideoData::shown`]).

use photocraft_doc::{Layer, LayerId, MAX_CLIP_START, Timeline};
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

const SET_CLIP: &str = "layer.videoLayers.setClip";
const SPLIT: &str = "layer.videoLayers.splitAtPlayhead";

fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

/// The video layer a command is about: `layer`, else the active one.
fn target(s: &Session, cmd: &str, p: &Value) -> Result<LayerId> {
    let id = match p.get("layer") {
        None | Some(Value::Null) => s.active().ok_or(EngineError::NoDocument)?.active_layer.ok_or_else(|| EngineError::Other("no active layer".into()))?,
        Some(v) => v.as_u64().map(LayerId).ok_or_else(|| bad(cmd, format!("`layer` must be a layer id, got {v}")))?,
    };
    let l = s.active().ok_or(EngineError::NoDocument)?.doc.layer(id).ok_or(EngineError::NoLayer(id))?;
    if l.video.is_none() {
        return Err(EngineError::Other("select a video layer".into()));
    }
    Ok(id)
}

fn video_layer(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document")?;
    if st.doc.walk().iter().any(|(_, _, l)| l.video.is_some()) { Ok(()) } else { Err("the document has no video layer".into()) }
}

/// A whole-number param: `None` when it isn't given.
fn int(cmd: &str, p: &Value, key: &str) -> Result<Option<i64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .filter(|n| (-MAX_CLIP_START..=MAX_CLIP_START).contains(n))
            .map(Some)
            .ok_or_else(|| bad(cmd, format!("`{key}` must be a whole number of frames, got {v}"))),
    }
}

/// `layer.videoLayers.setClip`: where footage frame 0 sits (`start`, a timeline frame that may be
/// negative, or `startNumber`, a frame number), and the footage frames shown (`trimIn`, `trimOut`
/// exclusive; `trimOut: null` shows the clip to its end).
fn set_clip(s: &mut Session, p: &Value) -> Result<Value> {
    let id = target(s, SET_CLIP, p)?;
    let (start, number) = (int(SET_CLIP, p, "start")?, int(SET_CLIP, p, "startNumber")?);
    if start.is_some() && number.is_some() {
        return Err(bad(SET_CLIP, "give `start` (a timeline frame) or `startNumber` (a frame number), not both"));
    }
    let frame = |key: &str| -> Result<Option<usize>> {
        int(SET_CLIP, p, key)?.map(|n| usize::try_from(n).map_err(|_| bad(SET_CLIP, format!("`{key}` must be a footage frame, 0 or more")))).transpose()
    };
    let trim_in = frame("trimIn")?;
    let trim_out = match p.get("trimOut") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(_) => Some(frame("trimOut")?),
    };
    let moving = start.is_some() || number.is_some();
    let label = if trim_in.is_some() || trim_out.is_some() { "Trim Clip" } else { "Move Clip" };
    if !moving && trim_in.is_none() && trim_out.is_none() {
        return Err(bad(SET_CLIP, "need `start`, `startNumber`, `trimIn` or `trimOut`"));
    }
    s.edit(label, |doc, _| {
        crate::video_cmds::store(doc);
        let base = doc.timeline.as_ref().map_or(0, |t| t.start_number);
        let fps = doc.timeline.as_ref().map_or(30.0, |t| t.fps);
        let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
        let v = l.video.as_mut().ok_or(EngineError::NoLayer(id))?;
        let n = v.len();
        if let Some(at) = start.or(number.map(|n| n.saturating_sub(base))) {
            v.start = at.clamp(-MAX_CLIP_START, MAX_CLIP_START);
        }
        let (first, end) = (trim_in.unwrap_or(v.trim_in), trim_out.unwrap_or(v.trim_out));
        if first >= end.unwrap_or(n).min(n).max(1) {
            return Err(bad(SET_CLIP, format!("the clip would show no frame of its {n}")));
        }
        (v.trim_in, v.trim_out) = (first, end.filter(|e| *e < n));
        let end = crate::video_cmds::clip_end(v, fps);
        if let Some(t) = &mut doc.timeline {
            grow(t, end);
        }
        crate::video_cmds::sync(doc);
        Ok(())
    })?;
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let v = st.doc.layer(id).and_then(|l| l.video.as_ref()).ok_or(EngineError::NoLayer(id))?;
    let span = v.span(st.doc.timeline.as_ref().map_or(30.0, |t| t.fps));
    Ok(json!({"layer": id.0, "start": span.start, "end": span.end, "trimIn": v.trim_in, "trimOut": v.trim_out}))
}

/// The timeline reaches the clip's end, as it does for newly loaded footage.
fn grow(t: &mut Timeline, end: usize) {
    let old = t.duration;
    t.duration = t.duration.max(end).min(crate::timeline_cmds::MAX_DURATION);
    if t.work_end >= old {
        t.work_end = t.duration;
    }
    t.clamp();
}

/// Split at Playhead: the clip ends before the playhead and a copy of the layer above it goes on
/// from there. Both hold all the footage, so either end can be dragged out again.
fn split(s: &mut Session, p: &Value) -> Result<Value> {
    let id = target(s, SPLIT, p)?;
    let new = s.edit("Split Clip", |doc, active| {
        crate::video_cmds::store(doc);
        let clock = crate::video_cmds::clock(doc);
        let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
        let v = l.video.as_mut().ok_or(EngineError::NoLayer(id))?;
        let Some(at) = crate::video_cmds::source_frame(v, clock) else { return Err(EngineError::Other(crate::video_cmds::OUTSIDE_CLIP.into())) };
        if at <= v.shown().start {
            return Err(EngineError::Other("the playhead is on the clip's first frame: there is nothing before it to split off".into()));
        }
        let first_end = v.trim_out;
        v.trim_out = Some(at);
        let mut rest: Layer = l.duplicate();
        if let Some(v) = &mut rest.video {
            (v.trim_in, v.trim_out) = (at, first_end);
        }
        rest.name = l.name.clone();
        let new = doc.insert_above(Some(id), rest);
        *active = Some(new);
        crate::video_cmds::sync(doc);
        Ok(new)
    })?;
    crate::layer_multi_cmds::reselect(s, vec![new], Some(new));
    Ok(json!({"layer": id.0, "split": new.0}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: SET_CLIP,
            label: "Set Clip",
            menu: &[],
            shortcut: None,
            params: r##"{"layer":id?,"start":frame? (the timeline frame footage frame 0 sits on; may be negative),"startNumber":int? (the same as a frame number),"trimIn":footageFrame?,"trimOut":footageFrame? (exclusive; null: to the end)} → {layer, start, end, trimIn, trimOut} (the timeline frames it covers, end exclusive)"##,
            enabled: video_layer,
            journal: true,
            run: set_clip,
        },
        CommandSpec {
            id: SPLIT,
            label: "Split at Playhead",
            menu: &[],
            shortcut: None,
            params: r##"{"layer":id?} → {layer, split} (the new layer holding the rest)"##,
            enabled: video_layer,
            journal: true,
            run: split,
        },
    ]
}

#[cfg(test)]
mod tests;
