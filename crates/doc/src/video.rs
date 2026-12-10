//! Window › Timeline. A document-level playhead over a fixed number of frames at a frame rate.
//! Video layers (Layer › Video Layers) show their content for the current frame; this type is the
//! shared clock. Frame-animation and video-timeline modes both reduce to "which frame is current".

use serde::{Deserialize, Serialize};

use photocraft_raster::Surface;

use crate::{Document, Layer, LayerId};

/// Where a video layer's footage came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub enum VideoSource {
    /// Created blank (Layer › Video Layers › New Blank Video Layer).
    Blank,
    /// Loaded from a file or image sequence.
    File { path: String },
}

/// A video layer's frame stack (Layer › Video Layers). The layer's displayed content surface is a
/// cache of `frames[timeline.current]`, which the engine keeps in sync as the playhead moves.
///
/// Frames are full raster surfaces held in memory and saved in native documents. The
/// optional original footage is kept separately from painted frames for comparison/restore.
#[derive(Clone, Debug, craft_ui_macros::PlainData)]
pub struct VideoData {
    pub frames: Vec<Surface>,
    /// Immutable original footage of a file-backed sequence. COW surfaces share unchanged
    /// pixel tiles with edited frames; blank video layers have no original source.
    pub original_frames: Option<Vec<Surface>>,
    pub source: VideoSource,
    pub fps: f32,
    /// Show the altered (painted) frames rather than the original footage.
    pub show_altered: bool,
    /// The timeline frame footage frame 0 lines up with (a clip moved along the timeline, a plate
    /// numbered 1011 on a timeline that starts at 1001). Negative: it starts before the timeline.
    pub start: i64,
    /// The first footage frame shown (the clip's trimmed start).
    pub trim_in: usize,
    /// The footage frame the clip ends before; `None` shows it to its end.
    pub trim_out: Option<usize>,
    /// The rate Interpret Footage said the footage plays at: the clip is retimed from it to the
    /// timeline's rate. `None` (footage nobody interpreted) shows one footage frame per timeline
    /// frame whatever `fps` says, so a plate stays frame-accurate when the timeline's rate changes.
    pub interpret_fps: Option<f32>,
}

/// Furthest a clip's `start` goes either way: far beyond any timeline, small enough that
/// `start + frame` never overflows.
pub const MAX_CLIP_START: i64 = 1_000_000_000;

impl VideoData {
    pub fn new(frames: Vec<Surface>, fps: f32) -> Self {
        VideoData {
            frames,
            original_frames: None,
            source: VideoSource::Blank,
            fps,
            show_altered: true,
            start: 0,
            trim_in: 0,
            trim_out: None,
            interpret_fps: None,
        }
    }
    pub fn len(&self) -> usize {
        self.frames.len()
    }
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The footage frames the clip shows (its trims), kept inside the footage.
    pub fn shown(&self) -> std::ops::Range<usize> {
        let end = self.trim_out.unwrap_or(self.frames.len()).min(self.frames.len());
        self.trim_in.min(end)..end
    }

    /// Footage frames per timeline frame: 1 unless Interpret Footage gave the footage a rate.
    fn speed(&self, timeline_fps: f32) -> f64 {
        match self.interpret_fps {
            Some(f) if f.is_finite() && f > 0.0 && timeline_fps.is_finite() && timeline_fps > 0.0 => f64::from(f) / f64::from(timeline_fps),
            _ => 1.0,
        }
    }

    fn clip_start(&self) -> i64 {
        self.start.clamp(-MAX_CLIP_START, MAX_CLIP_START)
    }

    /// The timeline frame footage frame `source` is first shown at.
    fn frame_showing(&self, source: usize, timeline_fps: f32) -> i64 {
        let speed = self.speed(timeline_fps);
        let at = if speed == 1.0 { i64::try_from(source).unwrap_or(MAX_CLIP_START) } else { ((source as f64 / speed) - 1e-6).ceil() as i64 };
        self.clip_start().saturating_add(at.clamp(0, MAX_CLIP_START))
    }

    /// The timeline frames the clip covers, `first..end`; it may start before the timeline.
    pub fn span(&self, timeline_fps: f32) -> std::ops::Range<i64> {
        let shown = self.shown();
        let first = self.frame_showing(shown.start, timeline_fps);
        first..self.frame_showing(shown.end, timeline_fps).max(first)
    }

    /// The footage frame shown at timeline frame `at`; `None` outside the clip.
    pub fn source_at(&self, at: usize, timeline_fps: f32) -> Option<usize> {
        let at = i64::try_from(at).ok()?.checked_sub(self.clip_start())?;
        let at = u64::try_from(at).ok()?;
        let speed = self.speed(timeline_fps);
        let source = if speed == 1.0 { usize::try_from(at).ok()? } else { (at as f64 * speed + 1e-6).floor() as usize };
        self.shown().contains(&source).then_some(source)
    }

    /// The timeline frames of `0..duration` that show footage frame `source`.
    pub fn frames_showing(&self, source: usize, timeline_fps: f32, duration: usize) -> std::ops::Range<usize> {
        if !self.shown().contains(&source) {
            return 0..0;
        }
        let cap = |v: i64| usize::try_from(v.max(0)).unwrap_or(usize::MAX).min(duration);
        let (first, end) = (cap(self.frame_showing(source, timeline_fps)), cap(self.frame_showing(source.saturating_add(1), timeline_fps)));
        first..end.max(first)
    }

    /// Makes painted frames share the tiles they have in common with their original footage again.
    /// Moving or resampling every frame writes new tiles for both; without this a moved plate
    /// would take twice the memory.
    pub fn share_unpainted_tiles(&mut self) {
        let Some(originals) = &self.original_frames else { return };
        for (frame, original) in self.frames.iter_mut().zip(originals) {
            if frame.format() != original.format() || frame.default_pixel() != original.default_pixel() {
                continue;
            }
            let shared: Vec<_> = frame
                .tiles()
                .filter_map(|(c, tile)| original.tile(*c).filter(|o| !std::sync::Arc::ptr_eq(o, tile) && ***o == **tile).map(|o| (*c, o.clone())))
                .collect();
            frame.put_tiles(shared);
        }
    }
}

/// The timeline frames a still layer shows on (`layer.setProps {inFrame, outFrame}`), both
/// included: a paint fix limited to a few frames of a plate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct FrameRange {
    pub first: usize,
    pub last: usize,
}

impl FrameRange {
    pub fn contains(&self, frame: usize) -> bool {
        (self.first..=self.last).contains(&frame)
    }
}

// Surfaces aren't `PartialEq` (and pixel comparison would be pointless here), so compare the stack
// by shape, not contents — enough for change detection.
impl PartialEq for VideoData {
    fn eq(&self, o: &Self) -> bool {
        self.frames.len() == o.frames.len()
            && self.original_frames.as_ref().map(Vec::len) == o.original_frames.as_ref().map(Vec::len)
            && self.source == o.source
            && self.fps == o.fps
            && self.show_altered == o.show_altered
            && self.start == o.start
            && self.trim_in == o.trim_in
            && self.trim_out == o.trim_out
            && self.interpret_fps == o.interpret_fps
    }
}

/// The document timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct Timeline {
    /// Frames per second.
    pub fps: f32,
    /// Total number of frames (>= 1).
    pub duration: usize,
    /// The playhead (0-based frame index).
    pub current: usize,
    /// Work-area start frame (inclusive).
    #[serde(default)]
    pub work_start: usize,
    /// Work-area end frame (exclusive).
    pub work_end: usize,
    /// The number shown for frame 0: VFX plates start at 1001 and artists talk in plate frames.
    /// The ruler, the frame field and Render Video's file numbers count from it. Files saved
    /// before it existed open with 0.
    #[serde(default)]
    pub start_number: i64,
    /// Playback loops inside the work area; off, it stops at the work area's last frame. On in
    /// files saved before it existed (playback always looped).
    #[serde(default = "loops_by_default")]
    pub loop_playback: bool,
}

/// Largest `start_number` either way: far beyond any frame number, small enough that
/// `start_number + frame` never overflows.
pub const MAX_START_NUMBER: i64 = 1_000_000_000;

fn loops_by_default() -> bool {
    true
}

impl Timeline {
    pub fn new(duration: usize, fps: f32) -> Self {
        let d = duration.max(1);
        Timeline { fps: valid_fps(fps), duration: d, current: 0, work_start: 0, work_end: d, start_number: 0, loop_playback: true }
    }

    /// Keep every index inside `0..duration` and the work area non-empty.
    pub fn clamp(&mut self) {
        self.duration = self.duration.max(1);
        self.fps = valid_fps(self.fps);
        self.current = self.current.min(self.duration - 1);
        self.work_start = self.work_start.min(self.duration - 1);
        self.work_end = self.work_end.clamp(self.work_start + 1, self.duration);
        self.start_number = self.start_number.clamp(-MAX_START_NUMBER, MAX_START_NUMBER);
    }

    /// The frame number shown for timeline frame `frame` (`start_number + frame`).
    pub fn number(&self, frame: usize) -> i64 {
        self.start_number.saturating_add(i64::try_from(frame).unwrap_or(i64::MAX))
    }

    /// The timeline frame showing frame number `number`, kept inside the timeline.
    pub fn frame_of(&self, number: i64) -> usize {
        let index = number.saturating_sub(self.start_number).max(0);
        usize::try_from(index).unwrap_or(usize::MAX).min(self.duration.saturating_sub(1))
    }

    /// The work area as timeline frames, `work_start..work_end`, kept inside the timeline and
    /// never empty, whatever was stored.
    pub fn work_frames(&self) -> std::ops::Range<usize> {
        let d = self.duration.max(1);
        let start = self.work_start.min(d - 1);
        start..self.work_end.clamp(start + 1, d)
    }

    /// The work area covers the whole timeline again.
    pub fn reset_work_area(&mut self) {
        self.work_start = 0;
        self.work_end = self.duration.max(1);
    }

    /// Move the playhead `delta` frames, stopping at the first and last frame. Saturating, so it's
    /// safe on any stored timeline, even one loaded with `duration` 0 or `usize::MAX` (#1009).
    pub fn step(&mut self, delta: i64) {
        let n = usize::try_from(delta.unsigned_abs()).unwrap_or(usize::MAX);
        let moved = if delta < 0 { self.current.saturating_sub(n) } else { self.current.saturating_add(n) };
        self.current = moved.min(self.duration.saturating_sub(1));
    }

    /// Playhead time in seconds.
    pub fn time(&self) -> f32 {
        self.current as f32 / self.fps.max(1e-3)
    }
}

/// One video track of the timeline: a layer and its clip, in frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTrack {
    pub layer: LayerId,
    /// The layer's name, which the track shows.
    pub name: String,
    /// First frame of the layer's clip.
    pub clip_start: usize,
    /// Length of the clip in frames (>= 1).
    pub clip_len: usize,
}

/// The video tracks of `doc`'s timeline, top of the stack first: one per layer except the
/// Background, each with one clip from frame 0. A video layer's clip is as long as its footage, any
/// other layer's spans the whole timeline. Empty without a timeline.
///
/// The list is read from the layer stack rather than kept beside it, so every layer change, Undo
/// included, updates the tracks in the same step: Layer from Background adds one, Background from
/// Layer removes one. Groups get no track of their own; their layers do.
pub fn layer_tracks(doc: &Document) -> Vec<VideoTrack> {
    fn rec(layers: &[Layer], duration: usize, background: Option<LayerId>, out: &mut Vec<VideoTrack>) {
        for l in layers.iter().rev() {
            if let Some(children) = l.children() {
                rec(children, duration, background, out);
            } else if Some(l.id) != background {
                let clip_len = l.video.as_ref().map_or(duration, |v| v.len().clamp(1, duration));
                out.push(VideoTrack { layer: l.id, name: l.name.clone(), clip_start: 0, clip_len });
            }
        }
    }
    let mut out = Vec::new();
    if let Some(t) = &doc.timeline {
        rec(&doc.layers, t.duration.max(1), doc.background().map(|b| b.id), &mut out);
    }
    out
}

/// A usable frame rate: positive and finite, else the 30 fps default.
fn valid_fps(fps: f32) -> f32 {
    if fps.is_finite() && fps > 0.0 { fps } else { 30.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(n: usize) -> VideoData {
        VideoData::new((0..n).map(|_| Surface::new(photocraft_color::PixelFormat::RGBA8)).collect(), 24.0)
    }

    #[test]
    fn a_clip_shows_nothing_outside_its_range() {
        let mut v = clip(10);
        assert_eq!((v.source_at(0, 24.0), v.source_at(9, 24.0), v.source_at(10, 24.0)), (Some(0), Some(9), None));
        v.start = 5;
        assert_eq!((v.source_at(4, 24.0), v.source_at(5, 24.0), v.source_at(14, 24.0), v.source_at(15, 24.0)), (None, Some(0), Some(9), None));
        assert_eq!(v.span(24.0), 5..15);
        v.trim_in = 2;
        v.trim_out = Some(8);
        assert_eq!((v.source_at(6, 24.0), v.source_at(7, 24.0), v.source_at(12, 24.0), v.source_at(13, 24.0)), (None, Some(2), Some(7), None));
        assert_eq!(v.span(24.0), 7..13);
        v.start = -4;
        assert_eq!((v.source_at(0, 24.0), v.span(24.0)), (Some(4), -2..4));
        assert_eq!(v.frames_showing(1, 24.0, 30), 0..0, "trimmed away");
        assert_eq!(v.frames_showing(5, 24.0, 30), 1..2);
        // Whatever was stored, nothing overflows.
        for (start, trim_in, trim_out) in [(i64::MAX, usize::MAX, Some(0)), (i64::MIN, 3, Some(usize::MAX)), (0, 99, None)] {
            (v.start, v.trim_in, v.trim_out) = (start, trim_in, trim_out);
            let _ = (v.source_at(usize::MAX, 24.0), v.span(f32::NAN), v.frames_showing(usize::MAX, 0.0, usize::MAX), v.source_at(0, f32::INFINITY));
        }
    }

    /// Only Interpret Footage retimes: `fps` alone keeps one footage frame per timeline frame.
    #[test]
    fn interpreted_footage_is_retimed_to_the_timeline() {
        let mut v = clip(12);
        v.fps = 12.0;
        assert_eq!(v.source_at(7, 24.0), Some(7));
        v.interpret_fps = Some(12.0);
        assert_eq!(
            (v.source_at(0, 24.0), v.source_at(1, 24.0), v.source_at(2, 24.0), v.source_at(23, 24.0), v.source_at(24, 24.0)),
            (Some(0), Some(0), Some(1), Some(11), None)
        );
        assert_eq!((v.span(24.0), v.frames_showing(3, 24.0, 99)), (0..24, 6..8));
        v.interpret_fps = Some(48.0);
        assert_eq!((v.source_at(1, 24.0), v.source_at(5, 24.0), v.source_at(6, 24.0), v.span(24.0)), (Some(2), Some(10), None, 0..6));
        v.interpret_fps = Some(24.0);
        assert_eq!((v.source_at(11, 24.0), v.span(24.0)), (Some(11), 0..12));
        // 23.976 footage on a 24 fps timeline never shows a frame that isn't there.
        v.interpret_fps = Some(23.976);
        assert!((0..40).all(|t| v.source_at(t, 24.0).is_none_or(|f| f < 12)));
    }

    #[test]
    fn new_and_clamp() {
        let t = Timeline::new(0, 0.0);
        assert_eq!(t.duration, 1);
        assert_eq!(t.fps, 30.0);
        let mut t = Timeline::new(24, 24.0);
        t.current = 100;
        t.work_end = 999;
        t.clamp();
        assert_eq!(t.current, 23);
        assert_eq!(t.work_end, 24);
        assert!((t.time() - 23.0 / 24.0).abs() < 1e-6);
    }

    /// #1009: stepping never panics or leaves the timeline, whatever was stored.
    #[test]
    fn step_saturates_at_both_ends() {
        let mut t = Timeline::new(3, 24.0);
        t.step(-1);
        assert_eq!(t.current, 0);
        t.step(1);
        t.step(i64::MAX);
        assert_eq!(t.current, 2);
        t.step(i64::MIN);
        assert_eq!(t.current, 0);
        for duration in [0, usize::MAX] {
            let mut t = Timeline { fps: f32::INFINITY, duration, current: usize::MAX, work_start: 0, work_end: 0, start_number: i64::MIN, loop_playback: true };
            t.step(1);
            assert_eq!(t.current, duration.saturating_sub(1));
            t.clamp();
            assert_eq!(t.fps, 30.0);
            assert!(t.current < t.duration);
        }
    }

    #[test]
    fn round_trips() {
        let mut t = Timeline::new(48, 25.0);
        let j = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<Timeline>(&j).unwrap(), t);
        t.start_number = 1001;
        t.loop_playback = false;
        let j = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<Timeline>(&j).unwrap(), t);
    }

    /// A timeline saved before plate numbers and the loop switch counts from 0 and loops.
    #[test]
    fn older_timelines_count_from_zero_and_loop() {
        let t: Timeline = serde_json::from_str(r#"{"fps":24.0,"duration":28,"current":3,"work_start":0,"work_end":28}"#).unwrap();
        assert_eq!((t.start_number, t.loop_playback), (0, true));
    }

    #[test]
    fn frame_numbers_count_from_the_start_number() {
        let mut t = Timeline::new(28, 24.0);
        t.start_number = 1001;
        assert_eq!((t.number(0), t.number(12), t.number(27)), (1001, 1013, 1028));
        assert_eq!((t.frame_of(1020), t.frame_of(1001)), (19, 0));
        assert_eq!((t.frame_of(5), t.frame_of(9999)), (0, 27), "numbers outside the timeline land on its ends");
        t.work_start = 8;
        t.work_end = 25;
        assert_eq!(t.work_frames(), 8..25);
        t.reset_work_area();
        assert_eq!(t.work_frames(), 0..28);
        t.start_number = i64::MAX;
        t.clamp();
        assert_eq!(t.start_number, MAX_START_NUMBER);
        t.start_number = 0;
        assert_eq!(t.number(usize::MAX), i64::MAX, "saturates");
    }
}
