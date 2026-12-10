//! Clip commands: tests that run paint commands.

use serde_json::json;

use photocraft_doc::LayerId;

use photocraft_engine::Session;

/// A 10-frame blank video layer on a 10-frame timeline, each frame filled with its own grey.
fn session() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 16, "height": 16, "background": "white"})).unwrap();
    s.execute("timeline.create", json!({"duration": 10, "fps": 24.0})).unwrap();
    let id = s.execute("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
    for f in 0..10 {
        s.execute("timeline.setFrame", json!({"frame": f})).unwrap();
        s.execute("edit.fill", json!({"color": format!("#{0:02x}{0:02x}{0:02x}", 10 + f * 10)})).unwrap();
    }
    s.execute("timeline.setFrame", json!({"frame": 0})).unwrap();
    (s, id)
}

/// The layer's own red value at timeline frame `f` (0..255), `None` where it is empty.
fn at(s: &mut Session, id: u64, f: usize) -> Option<i32> {
    s.execute("timeline.setFrame", json!({"frame": f})).unwrap();
    let px = s.active().unwrap().doc.layer(LayerId(id)).unwrap().surface().unwrap().pixel(4, 4);
    (px[3] > 0.0).then(|| (px[0] * 255.0).round() as i32)
}

#[test]
fn a_clip_moves_along_the_timeline_and_is_empty_outside_it() {
    let (mut s, id) = session();
    let r = s.execute("layer.videoLayers.setClip", json!({"layer": id, "start": 5})).unwrap();
    assert_eq!((r["start"].as_i64(), r["end"].as_i64()), (Some(5), Some(15)), "{r}");
    assert_eq!(s.execute("timeline.info", json!({})).unwrap()["timeline"]["duration"], 15, "the timeline reaches the clip's end");
    assert_eq!((at(&mut s, id, 4), at(&mut s, id, 5), at(&mut s, id, 14)), (None, Some(10), Some(100)));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!((at(&mut s, id, 0), at(&mut s, id, 9)), (Some(10), Some(100)));
    // By frame number.
    s.execute("timeline.setProps", json!({"startNumber": 1001})).unwrap();
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "startNumber": 1004})).unwrap();
    assert_eq!((at(&mut s, id, 2), at(&mut s, id, 3)), (None, Some(10)));
    // Before the timeline: the first frames are off its start.
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "start": -2})).unwrap();
    assert_eq!((at(&mut s, id, 0), at(&mut s, id, 7), at(&mut s, id, 8)), (Some(30), Some(100), None));
}

#[test]
fn trims_hide_frames_and_give_them_back() {
    let (mut s, id) = session();
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "trimIn": 2, "trimOut": 8})).unwrap();
    assert_eq!((at(&mut s, id, 1), at(&mut s, id, 2), at(&mut s, id, 7), at(&mut s, id, 8)), (None, Some(30), Some(80), None));
    assert_eq!(s.active().unwrap().doc.layer(LayerId(id)).unwrap().video.as_ref().unwrap().len(), 10, "no frame is lost");
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "trimIn": 0, "trimOut": null})).unwrap();
    assert_eq!((at(&mut s, id, 0), at(&mut s, id, 9)), (Some(10), Some(100)));
    for p in [
        json!({"layer": id}),
        json!({"layer": id, "trimIn": 10}),
        json!({"layer": id, "trimIn": 5, "trimOut": 5}),
        json!({"layer": id, "trimIn": -1}),
        json!({"layer": id, "start": 1.5}),
        json!({"layer": id, "start": 1, "startNumber": 2}),
        json!({"layer": id, "start": 9_000_000_000_i64}),
        json!({"layer": 999_999}),
    ] {
        let steps = s.active().unwrap().history.past_len();
        assert!(s.execute("layer.videoLayers.setClip", p.clone()).is_err(), "{p}");
        assert_eq!(s.active().unwrap().history.past_len(), steps, "{p}: nothing changed");
    }
}

#[test]
fn split_at_playhead_makes_two_clips_of_all_the_footage() {
    let (mut s, id) = session();
    s.execute("timeline.setFrame", json!({"frame": 4})).unwrap();
    let r = s.execute("layer.videoLayers.splitAtPlayhead", json!({"layer": id})).unwrap();
    let rest = r["split"].as_u64().unwrap();
    assert_eq!((at(&mut s, id, 3), at(&mut s, id, 4), at(&mut s, rest, 3), at(&mut s, rest, 4), at(&mut s, rest, 9)), (Some(40), None, None, Some(50), Some(100)));
    s.execute("layer.videoLayers.setClip", json!({"layer": rest, "trimIn": 0})).unwrap();
    assert_eq!(at(&mut s, rest, 0), Some(10), "the hidden frames are still there");
    s.execute("timeline.setFrame", json!({"frame": 0})).unwrap();
    assert!(s.execute("layer.videoLayers.splitAtPlayhead", json!({"layer": id})).is_err(), "nothing before the first frame");
}

/// A still layer limited to some frames shows on those only, and painting on it elsewhere is
/// refused like painting on a hidden layer.
#[test]
fn a_still_layer_shows_only_on_its_frames() {
    let (mut s, _) = session();
    let fix = s.execute("layer.new.layer", json!({})).unwrap()["layer"].as_u64().unwrap();
    s.execute("edit.fill", json!({"color": "#ff0000"})).unwrap();
    s.execute("layer.setProps", json!({"layer": fix, "inFrame": 3, "outFrame": 5})).unwrap();
    let red = |s: &mut Session, f: usize| {
        s.execute("timeline.setFrame", json!({"frame": f})).unwrap();
        let px = s.execute("document.pixel", json!({"x": 4, "y": 4})).unwrap();
        px.to_string().starts_with("[1.0,0.0,0.0")
    };
    assert_eq!([2, 3, 5, 6].map(|f| red(&mut s, f)), [false, true, true, false]);
    let e = s.execute("paint.stroke", json!({"points": [[4, 4], [8, 8]], "layer": fix})).unwrap_err().to_string();
    assert!(e.contains(photocraft_engine::hidden_target::HIDDEN), "{e}");
    s.execute("layer.setProps", json!({"layer": fix, "outFrame": null})).unwrap();
    assert_eq!([2, 3, 9].map(|f| red(&mut s, f)), [false, true, true]);
    s.execute("layer.setProps", json!({"layer": fix, "inFrame": null})).unwrap();
    assert!(red(&mut s, 0));
    assert!(s.execute("layer.setProps", json!({"layer": fix, "inFrame": 6, "outFrame": 2})).is_err());
    assert!(s.execute("layer.setProps", json!({"layer": fix, "inFrame": -1})).is_err());
}
