//! What the canvas shows for the timeline besides the document: onion skin (the frames around the
//! current one over it) and reduced-resolution playback. Both are display only: saves, renders,
//! publishes and `document.*` read the document, never these.

use std::sync::{Arc, Weak};

use photocraft_doc::{DocId, Document, Layer, LayerContent, LayerId, VideoData};
use serde::{Deserialize, Serialize};

use crate::PhotocraftApp;

/// Onion skin settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OnionSkin {
    pub on: bool,
    /// Frames shown before and after the current one.
    pub before: u32,
    pub after: u32,
    /// Opacity of the nearest frames; farther ones fall off.
    pub opacity: f32,
}

/// Most frames shown on either side.
pub const MAX_FRAMES: u32 = 10;

impl Default for OnionSkin {
    fn default() -> Self {
        OnionSkin { on: false, before: 1, after: 1, opacity: 0.35 }
    }
}

/// The document last shown with ghost frames, the document it was made from and the settings' key.
pub type Memo = Option<(Weak<Document>, u64, Arc<Document>)>;

/// The active layer's frames, when onion skin shows something over document `idx`.
fn target(app: &PhotocraftApp, idx: usize) -> Option<LayerId> {
    let o = &app.ui.timeline.onion;
    if !o.on || app.ui.timeline.playing || app.session.active_index() != Some(idx) || (o.before == 0 && o.after == 0) {
        return None;
    }
    let st = app.session.documents().get(idx)?;
    st.doc.timeline.as_ref()?;
    let id = st.active_layer?;
    st.doc.layer(id)?.video.as_ref().map(|_| id)
}

/// A key that changes with what onion skin adds to a document's canvas, folded into the canvas
/// caches' display keys; 0 when it adds nothing.
pub(crate) fn key(app: &PhotocraftApp, doc: DocId) -> u64 {
    let Some(idx) = app.session.documents().iter().position(|st| st.doc.id == doc) else { return 0 };
    let Some(layer) = target(app, idx) else { return 0 };
    let o = &app.ui.timeline.onion;
    let mix = layer.0 ^ (u64::from(o.before) << 40) ^ (u64::from(o.after) << 48) ^ (u64::from(o.opacity.to_bits()) << 8);
    mix.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1
}

/// `shown` with the active video layer's neighbouring frames over it.
pub(crate) fn over(app: &mut PhotocraftApp, idx: usize, shown: (Arc<Document>, u64)) -> (Arc<Document>, u64) {
    let Some(layer) = target(app, idx) else {
        app.onion_memo = None;
        return shown;
    };
    let (doc, preview_key) = shown;
    let key = key(app, doc.id);
    if let Some((from, k, made)) = &app.onion_memo
        && *k == key
        && from.ptr_eq(&Arc::downgrade(&doc))
    {
        return (made.clone(), preview_key);
    }
    let o = app.ui.timeline.onion;
    let Some(made) = with_ghosts(&doc, layer, &o).map(Arc::new) else { return (doc, preview_key) };
    app.onion_memo = Some((Arc::downgrade(&doc), key, made.clone()));
    (made, preview_key)
}

/// The frame a layer shows `by` frames from the playhead.
fn frame_at(v: &VideoData, doc: &Document, by: i64) -> Option<photocraft_raster::Surface> {
    let t = doc.timeline.as_ref()?;
    let at = i64::try_from(t.current).ok()?.checked_add(by)?;
    let source = v.source_at(usize::try_from(at).ok().filter(|f| *f < t.duration)?, t.fps)?;
    let frames = if v.show_altered { &v.frames } else { v.original_frames.as_ref().unwrap_or(&v.frames) };
    frames.get(source).cloned()
}

fn with_ghosts(doc: &Document, layer: LayerId, o: &OnionSkin) -> Option<Document> {
    let v = doc.layer(layer)?.video.as_ref()?;
    let (before, after) = (o.before.min(MAX_FRAMES), o.after.min(MAX_FRAMES));
    let mut ghosts = Vec::new();
    // The farthest first, so the nearest are on top.
    for k in (1..=before.max(after)).rev() {
        for (by, n) in [(i64::from(k), after), (-i64::from(k), before)] {
            if k > n {
                continue;
            }
            let Some(frame) = frame_at(v, doc, by) else { continue };
            let mut ghost = Layer::new("Onion Skin", LayerContent::Raster(frame));
            // Ids of their own that stay the same from one redraw to the next.
            ghost.id = LayerId(u64::MAX - 2 * u64::from(k) - u64::from(by < 0));
            ghost.opacity = (o.opacity.clamp(0.0, 1.0) * (1.0 - (k - 1) as f32 / n as f32)).clamp(0.0, 1.0);
            ghosts.push(ghost);
        }
    }
    if ghosts.is_empty() {
        return None;
    }
    let path = doc.path_of(layer)?;
    let (&at, parent) = path.split_last()?;
    let mut out = doc.clone();
    let siblings: &mut Vec<Layer> = if parent.is_empty() { &mut out.layers } else { out.layer_at_mut(parent)?.children_mut()? };
    siblings.splice(at + 1..at + 1, ghosts);
    Some(out)
}

/// The resolution playback shows frames at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackResolution {
    #[default]
    Full,
    Half,
    Quarter,
}

impl PlaybackResolution {
    pub const OPTIONS: [(PlaybackResolution, &'static str); 3] =
        [(PlaybackResolution::Full, "100%"), (PlaybackResolution::Half, "50%"), (PlaybackResolution::Quarter, "25%")];

    fn factor(self) -> u32 {
        match self {
            PlaybackResolution::Full => 1,
            PlaybackResolution::Half => 2,
            PlaybackResolution::Quarter => 4,
        }
    }
}

/// How much smaller than the document the canvas draws document `idx` now: 1 but for playback at a
/// reduced resolution.
pub(crate) fn playback_factor(app: &PhotocraftApp, idx: usize) -> u32 {
    let playing = app.ui.timeline.playing && app.session.active_index() == Some(idx);
    if playing { app.ui.timeline.playback_resolution.factor() } else { 1 }
}

/// Reduced frames kept while playback loops over them.
#[derive(Default)]
pub struct PlaybackCache {
    /// (document, factor, frame) with the revision it was reduced at.
    frames: std::collections::HashMap<(DocId, u32, usize), (u64, Arc<Document>)>,
}

/// Most pixels of reduced frames kept.
const MAX_CACHED_PIXELS: u64 = 128 << 20;

/// `doc` (document `idx` at its playhead) reduced by `k`, from the last time round when nothing
/// but the playhead has changed since.
pub(crate) fn reduced(app: &mut PhotocraftApp, idx: usize, doc: &Arc<Document>, k: u32) -> Arc<Document> {
    let make = || Arc::new(photocraft_compose::proxy::proxy_document(doc, k));
    let Some(frame) = doc.timeline.as_ref().map(|t| t.current) else { return make() };
    let Some(st) = app.session.documents().get(idx) else { return make() };
    // A live preview or another document's state isn't the frame itself.
    if !Arc::ptr_eq(&st.doc, doc) {
        return make();
    }
    let key = (doc.id, k, frame);
    if let Some((revision, made)) = app.playback_cache.frames.get(&key)
        && st.only_playhead_moved_since(*revision)
    {
        return made.clone();
    }
    let revision = st.revision;
    let made = make();
    let cache = &mut app.playback_cache.frames;
    let pixels = made.size.area().max(1);
    if (cache.len() as u64 + 1).saturating_mul(pixels) > MAX_CACHED_PIXELS {
        cache.clear();
    }
    cache.insert(key, (revision, made.clone()));
    made
}

/// Playback stopped: free the reduced frames.
pub(crate) fn stopped(app: &mut PhotocraftApp) {
    if !app.ui.timeline.playing && !app.playback_cache.frames.is_empty() {
        app.playback_cache.frames.clear();
    }
}
