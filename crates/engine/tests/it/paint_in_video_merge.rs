//! Merging onto and into video layers: tests that run paint commands.

use photocraft_doc::{LayerId, VideoData};
use photocraft_raster::Surface;
use serde_json::{Value, json};

use photocraft_engine::Session;

/// A white document with a 6-frame footage layer: frame `f` is a solid grey of level `40 + 20 f`,
/// and the layer has original footage as a loaded plate has.
fn plate() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 300, "height": 300, "background": "white"})).unwrap();
    s.execute("timeline.create", json!({"duration": 6, "fps": 24.0})).unwrap();
    let id = s.execute("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
    for f in 0..6 {
        go(&mut s, f);
        s.execute("edit.fill", json!({"color": grey(f)})).unwrap();
    }
    go(&mut s, 0);
    s.edit("footage", |doc, _| {
        photocraft_engine::video_cmds::store(doc);
        let v = doc.layer_mut(LayerId(id)).unwrap().video.as_mut().unwrap();
        v.original_frames = Some(v.frames.clone());
        Ok(())
    })
    .unwrap();
    (s, id)
}

fn level(f: usize) -> i32 {
    40 + 20 * f as i32
}

fn grey(f: usize) -> String {
    format!("#{0:02x}{0:02x}{0:02x}", level(f))
}

fn go(s: &mut Session, f: usize) {
    s.execute("timeline.setFrame", json!({"frame": f})).unwrap();
}

fn video(s: &Session, id: u64) -> &VideoData {
    s.active().unwrap().doc.layer(LayerId(id)).expect("the layer is still there").video.as_ref().expect("still a video layer")
}

fn rgb(px: &[f32]) -> [i32; 3] {
    [0, 1, 2].map(|c| (px[c] * 255.0).round() as i32)
}

/// The layer's own colour at timeline frame `f`.
fn shown(s: &mut Session, id: u64, f: usize, (x, y): (i32, i32)) -> [i32; 3] {
    go(s, f);
    let surf: &Surface = s.active().unwrap().doc.layer(LayerId(id)).unwrap().surface().unwrap();
    rgb(&surf.pixel(x, y))
}

fn greys(s: &mut Session, id: u64, at: (i32, i32)) -> Vec<[i32; 3]> {
    (0..6).map(|f| shown(s, id, f, at)).collect()
}

fn plain() -> Vec<[i32; 3]> {
    (0..6).map(|f| [level(f); 3]).collect()
}

/// A normal layer above the active one with a red patch in the top left corner.
fn patch(s: &mut Session) -> u64 {
    let id = s.execute("layer.new.layer", json!({})).unwrap()["layer"].as_u64().unwrap();
    s.execute("select.rect", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    s.execute("edit.fill", json!({"color": "#ff0000"})).unwrap();
    s.execute("select.deselect", json!({})).unwrap();
    id
}

const IN: (i32, i32) = (5, 5);
const OUT: (i32, i32) = (200, 200);

/// The plate keeps its frames and the patch is on frame 3 only, for each way to merge down.
#[test]
fn merging_a_patch_onto_a_video_layer_paints_the_current_frame() {
    for (cmd, both, stays) in [("layer.mergeDown", false, false), ("layer.mergeLayers", false, false), ("layer.mergeLayers", true, false), ("layer.stampDown", false, true)] {
        let (mut s, id) = plate();
        go(&mut s, 3);
        let top = patch(&mut s);
        if both {
            s.execute("layer.select", json!({"layer": id})).unwrap();
            s.execute("layer.select", json!({"layer": top, "mode": "add"})).unwrap();
        }
        let steps = s.active().unwrap().history.past_len();
        s.execute(cmd, json!({})).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        assert_eq!(s.active().unwrap().history.past_len(), steps + 1, "{cmd}: one step");
        assert_eq!(s.active().unwrap().doc.layer(LayerId(top)).is_some(), stays, "{cmd}");
        assert_eq!((video(&s, id).len(), video(&s, id).original_frames.as_ref().map(Vec::len)), (6, Some(6)), "{cmd}: no frame is lost");
        let mut want = plain();
        want[3] = [255, 0, 0];
        assert_eq!(greys(&mut s, id, IN), want, "{cmd}");
        assert_eq!(greys(&mut s, id, OUT), plain(), "{cmd}: the rest of the frame is untouched");
        assert_eq!(photocraft_engine::timeline_cmds::altered_frames(video(&s, id)), vec![3], "{cmd}");
        // Restore Frame takes the patch off again.
        go(&mut s, 3);
        s.execute("layer.select", json!({"layer": id})).unwrap();
        s.execute("layer.videoLayers.restoreFrame", json!({})).unwrap();
        assert_eq!(greys(&mut s, id, IN), plain(), "{cmd}");
        // Undo of the merge brings the patch layer back.
        s.execute("edit.undo", json!({})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active().unwrap().doc.layer(LayerId(top)).is_some(), "{cmd}: undo returns the layer");
        assert_eq!(greys(&mut s, id, IN), plain(), "{cmd}");
    }
}

/// Tiles the merge doesn't touch stay the ones the footage holds.
#[test]
fn a_merge_keeps_sharing_the_untouched_footage() {
    let (mut s, id) = plate();
    go(&mut s, 2);
    patch(&mut s);
    s.execute("layer.mergeDown", json!({})).unwrap();
    let v = video(&s, id);
    let originals = v.original_frames.as_ref().unwrap();
    for (f, (frame, original)) in v.frames.iter().zip(originals).enumerate() {
        let own = frame.tiles().filter(|(c, t)| !original.tile(**c).is_some_and(|o| std::sync::Arc::ptr_eq(o, t))).count();
        assert_eq!(own, usize::from(f == 2), "frame {f}: 300 px is four tiles, the patch is in one");
    }
}

/// A clip merged onto a clip goes into every frame it shows on, at its place on the timeline.
#[test]
fn a_video_layer_merges_frame_by_frame() {
    let (mut s, id) = plate();
    go(&mut s, 0);
    let top = s.execute("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
    for f in [1, 2, 4] {
        go(&mut s, f);
        s.execute("select.rect", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        s.execute("edit.fill", json!({"color": format!("#00{:02x}00", 100 + f)})).unwrap();
        s.execute("select.deselect", json!({})).unwrap();
    }
    go(&mut s, 5);
    s.execute("layer.select", json!({"layer": top})).unwrap();
    s.execute("layer.mergeDown", json!({})).unwrap();
    let mut want = plain();
    for f in [1, 2, 4] {
        want[f] = [0, 100 + f as i32, 0];
    }
    assert_eq!(greys(&mut s, id, IN), want);
    assert_eq!(greys(&mut s, id, OUT), plain());
    assert_eq!(photocraft_engine::timeline_cmds::altered_frames(video(&s, id)), vec![1, 2, 4]);
}

/// A clip reaching past the one below makes it longer rather than losing frames.
#[test]
fn a_longer_clip_extends_the_one_below() {
    let (mut s, id) = plate();
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "start": 2})).unwrap();
    s.execute("timeline.setProps", json!({"duration": 10})).unwrap();
    go(&mut s, 0);
    let top = s.execute("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
    for f in 0..10 {
        go(&mut s, f);
        s.execute("select.rect", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        s.execute("edit.fill", json!({"color": "#0000ff"})).unwrap();
        s.execute("select.deselect", json!({})).unwrap();
    }
    s.execute("layer.select", json!({"layer": top})).unwrap();
    s.execute("layer.mergeDown", json!({})).unwrap();
    let v = video(&s, id);
    assert_eq!((v.len(), v.start, v.original_frames.as_ref().map(Vec::len)), (10, 0, Some(10)));
    for f in 0..10 {
        assert_eq!(shown(&mut s, id, f, IN), [0, 0, 255], "frame {f}");
    }
    assert_eq!((shown(&mut s, id, 2, OUT), shown(&mut s, id, 7, OUT)), ([level(0); 3], [level(5); 3]));
    // Over a trimmed end the hidden frames would show: refused.
    let (mut s, id) = plate();
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "trimOut": 3})).unwrap();
    go(&mut s, 0);
    let top = s.execute("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
    s.execute("layer.select", json!({"layer": top})).unwrap();
    assert!(s.execute("layer.mergeDown", json!({})).unwrap_err().to_string().contains("trimmed"));
    assert_eq!(video(&s, id).len(), 6);
}

/// A still layer limited to some frames goes into exactly those.
#[test]
fn a_layer_with_a_frame_range_merges_into_its_frames() {
    let (mut s, id) = plate();
    let top = patch(&mut s);
    s.execute("layer.setProps", json!({"layer": top, "inFrame": 2, "outFrame": 4})).unwrap();
    go(&mut s, 0);
    s.execute("layer.select", json!({"layer": top})).unwrap();
    s.execute("layer.mergeDown", json!({})).unwrap();
    let mut want = plain();
    want[2..=4].fill([255, 0, 0]);
    assert_eq!(greys(&mut s, id, IN), want);
}

/// Nothing is merged where no frame would keep it.
#[test]
fn a_merge_is_refused_while_the_footage_shows_or_outside_the_clip() {
    let (mut s, id) = plate();
    s.execute("layer.select", json!({"layer": id})).unwrap();
    s.execute("layer.videoLayers.showAlteredVideo", json!({})).unwrap();
    let top = patch(&mut s);
    let e = s.execute("layer.mergeDown", json!({})).unwrap_err().to_string();
    assert!(e.contains("Show Altered Video"), "{e}");
    assert!(s.active().unwrap().doc.layer(LayerId(top)).is_some());
    let (mut s, id) = plate();
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "start": 3})).unwrap();
    go(&mut s, 0);
    patch(&mut s);
    assert!(s.execute("layer.mergeDown", json!({})).unwrap_err().to_string().contains("outside"));
}

/// Merges that would leave one still of the sequence need to be asked for.
#[test]
fn no_merge_drops_frames_silently() {
    let risky = |s: &Session, id: &str, p: Value| photocraft_engine::video_merge::at_risk(s, id, &p);
    let (mut s, id) = plate();
    // The plate onto the Background, Merge Visible, Flatten.
    s.execute("layer.select", json!({"layer": id})).unwrap();
    for cmd in ["layer.mergeDown", "layer.mergeLayers", "layer.mergeVisible", "layer.flattenImage"] {
        assert_eq!(risky(&s, cmd, json!({})).len(), 1, "{cmd}");
        let steps = s.active().unwrap().history.past_len();
        let e = s.execute(cmd, json!({})).unwrap_err().to_string();
        assert!(e.contains("Video Layer 1") && e.contains("currentFrame"), "{cmd}: {e}");
        assert_eq!((s.active().unwrap().history.past_len(), video(&s, id).len()), (steps, 6), "{cmd}");
        assert!(s.execute(cmd, json!({"videoLayers": "all"})).is_err(), "{cmd}: an unknown value is refused");
    }
    // A hidden plate would be thrown away by Flatten.
    s.execute("layer.setProps", json!({"layer": id, "visible": false})).unwrap();
    assert_eq!((risky(&s, "layer.flattenImage", json!({})).len(), risky(&s, "layer.mergeVisible", json!({})).len()), (1, 0));
    s.execute("layer.setProps", json!({"layer": id, "visible": true})).unwrap();
    // Asked for, the frame at the playhead stays.
    for cmd in ["layer.mergeDown", "layer.mergeVisible", "layer.flattenImage"] {
        let (mut s, id) = plate();
        go(&mut s, 2);
        s.execute("layer.select", json!({"layer": id})).unwrap();
        assert!(risky(&s, cmd, json!({"videoLayers": "currentFrame"})).is_empty());
        s.execute(cmd, json!({"videoLayers": "currentFrame"})).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        let st = s.active().unwrap();
        assert!(st.doc.layers.iter().all(|l| l.video.is_none()), "{cmd}");
        assert_eq!(rgb(&st.doc.layers[0].surface().unwrap().pixel(5, 5)), [level(2); 3], "{cmd}");
    }
    // Without video layers nothing asks.
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 16, "height": 16, "background": "white"})).unwrap();
    s.execute("layer.new.layer", json!({})).unwrap();
    for cmd in ["layer.mergeDown", "layer.mergeLayers", "layer.mergeVisible", "layer.flattenImage", "layer.mergeGroup", "edit.fill"] {
        assert!(risky(&s, cmd, json!({})).is_empty(), "{cmd}");
    }
    s.execute("layer.mergeDown", json!({})).unwrap();
}

/// A group with a plate in it: the UI asks, and a script's Merge Group on a copy works as before.
#[test]
fn merge_group_reports_the_video_layers_in_it() {
    let (mut s, id) = plate();
    s.execute("layer.select", json!({"layer": id})).unwrap();
    let g = s.execute("layer.groupLayers", json!({})).unwrap()["layer"].as_u64().unwrap();
    assert_eq!(photocraft_engine::video_merge::at_risk(&s, "layer.mergeGroup", &json!({"layer": g})).len(), 1);
    assert_eq!(photocraft_engine::video_merge::at_risk(&s, "layer.mergeLayers", &json!({})).len(), 1, "Ctrl+E on the group");
    s.execute("layer.mergeGroup", json!({"layer": g})).unwrap();
    assert!(s.active().unwrap().doc.layer(LayerId(g)).unwrap().video.is_none());
}
