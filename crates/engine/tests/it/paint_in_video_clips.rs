//! Video layers as clips: edits of the whole clip, edits nothing would keep, the playhead as view
//! state, footage numbering and replacement.

use photocraft_doc::{Layer, LayerContent, LayerId, VideoData};
use photocraft_engine::Session;
use photocraft_engine::video_cmds::*;
use serde_json::{Value, json};

fn tmpdir(name: &str) -> String {
    // Tests run in parallel: each call gets a folder of its own.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("photocraft-clips-{}-{n}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().into_owned()
}

fn write_png(path: &str, w: u32, h: u32, color: &str) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": w, "height": h, "background": "white"})).unwrap();
    s.execute("edit.fill", json!({"color": color})).unwrap();
    let r = photocraft_io::export(&s.active().unwrap().doc, "png", &photocraft_io::ExportOptions::default()).unwrap();
    std::fs::write(path, r.bytes).unwrap();
}

fn level(f: usize) -> i32 {
    40 + 20 * f as i32
}

/// `n` frames `name.<first + i>.png`, frame `i` grey of level `40 + 20 i`.
fn sequence(dir: &str, name: &str, first: u32, n: usize, (w, h): (u32, u32)) -> Vec<String> {
    (0..n)
        .map(|i| {
            let path = format!("{dir}/{name}.{:04}.png", first + i as u32);
            write_png(&path, w, h, &format!("#{0:02x}{0:02x}{0:02x}", level(i)));
            path
        })
        .collect()
}

fn reader(path: &str) -> std::result::Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| e.to_string())
}

fn load(s: &mut Session, paths: &[String], extra: Value) -> u64 {
    let mut p = json!({"paths": paths});
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    new_video_layer_from_reader(s, &p, &mut |p| reader(p)).unwrap()["layer"].as_u64().unwrap()
}

/// A 64 × 64 document with a 5-frame plate numbered from 1001.
fn plate() -> (Session, u64) {
    let dir = tmpdir("plate");
    let paths = sequence(&dir, "plate", 1001, 5, (64, 64));
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 64, "height": 64, "background": "white"})).unwrap();
    let id = load(&mut s, &paths, json!({"fps": 24}));
    s.execute("layer.select", json!({"layer": id})).unwrap();
    (s, id)
}

fn go(s: &mut Session, f: usize) {
    s.execute("timeline.setFrame", json!({"frame": f})).unwrap();
}

fn layer(s: &Session, id: u64) -> &Layer {
    s.active().unwrap().doc.layer(LayerId(id)).unwrap()
}

fn video(s: &Session, id: u64) -> &VideoData {
    layer(s, id).video.as_ref().unwrap()
}

fn bounds(s: &mut Session, id: u64, f: usize) -> [i32; 4] {
    go(s, f);
    let r = layer(s, id).surface().unwrap().content_bounds();
    [r.x0, r.y0, r.width() as i32, r.height() as i32]
}

fn grey(s: &mut Session, id: u64, f: usize, x: i32, y: i32) -> i32 {
    go(s, f);
    (layer(s, id).surface().unwrap().pixel(x, y)[0] * 255.0).round() as i32
}

fn steps(s: &Session) -> usize {
    s.active().unwrap().history.past_len()
}

#[test]
fn moving_a_video_layer_moves_every_frame_in_one_step() {
    let (mut s, id) = plate();
    go(&mut s, 2);
    s.execute("paint.stroke", json!({"points": [[10, 10], [12, 10]], "color": "#ff0000", "size": 6})).unwrap();
    let before = steps(&s);
    s.execute("layer.translate", json!({"dx": 30, "dy": 0})).unwrap();
    assert_eq!(steps(&s), before + 1);
    for f in 0..5 {
        assert_eq!(bounds(&mut s, id, f), [30, 0, 64, 64], "frame {f}");
        assert_eq!(grey(&mut s, id, f, 90, 60), level(f), "frame {f}");
    }
    // The paint moved with its frame, and Restore Frame still knows the footage there.
    go(&mut s, 2);
    assert!(layer(&s, id).surface().unwrap().pixel(41, 10)[0] > 0.9);
    assert_eq!(photocraft_engine::timeline_cmds::altered_frames(video(&s, id)), vec![2], "only the painted frame is altered");
    let v = video(&s, id);
    assert!(same_tiles(&v.frames[0], &v.original_frames.as_ref().unwrap()[0]), "a moved frame still shares its footage");
    s.execute("layer.videoLayers.restoreFrame", json!({})).unwrap();
    assert_eq!((bounds(&mut s, id, 2), grey(&mut s, id, 2, 41, 10)), ([30, 0, 64, 64], level(2)));
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    for f in 0..5 {
        assert_eq!(bounds(&mut s, id, f), [0, 0, 64, 64], "undo restores frame {f}");
    }
    // One frame only when asked.
    go(&mut s, 1);
    s.execute("layer.translate", json!({"dx": 8, "dy": 0, "currentFrame": true})).unwrap();
    assert_eq!([0, 1, 2].map(|f| bounds(&mut s, id, f)[0]), [0, 8, 0]);
}

#[test]
fn transforming_a_video_layer_transforms_every_frame() {
    let (mut s, id) = plate();
    go(&mut s, 3);
    let before = steps(&s);
    s.execute("edit.transform", json!({"matrix": [0.5, 0, 0, 0.5, 0, 0]})).unwrap();
    assert_eq!(steps(&s), before + 1);
    for f in 0..5 {
        assert_eq!(bounds(&mut s, id, f), [0, 0, 32, 32], "frame {f}");
        assert_eq!(grey(&mut s, id, f, 16, 16), level(f), "frame {f}");
    }
}

#[test]
fn edits_of_the_original_footage_are_refused() {
    let (mut s, id) = plate();
    s.execute("layer.videoLayers.showAlteredVideo", json!({})).unwrap();
    let before = steps(&s);
    for (cmd, p) in [
        ("paint.stroke", json!({"points": [[10, 10], [20, 20]], "color": "#ff0000", "size": 6})),
        ("edit.fill", json!({"color": "#ff0000"})),
        ("image.adjustments.invert", json!({})),
    ] {
        let e = s.execute(cmd, p).unwrap_err().to_string();
        assert!(e.contains("Show Altered Video"), "{cmd}: {e}");
        assert_eq!(steps(&s), before, "{cmd}: nothing changed");
    }
    assert_eq!(grey(&mut s, id, 0, 10, 10), level(0));
    // Back on, painting works.
    s.execute("layer.videoLayers.showAlteredVideo", json!({})).unwrap();
    s.execute("paint.stroke", json!({"points": [[10, 10], [20, 20]], "color": "#ff0000", "size": 6})).unwrap();
}

#[test]
fn edits_outside_the_clip_are_refused() {
    let (mut s, id) = plate();
    s.execute("layer.videoLayers.setClip", json!({"layer": id, "start": 3})).unwrap();
    go(&mut s, 1);
    for (cmd, p) in [("paint.stroke", json!({"points": [[10, 10], [20, 20]], "size": 6})), ("edit.fill", json!({"color": "#ff0000"})), ("layer.videoLayers.restoreFrame", json!({}))] {
        let e = s.execute(cmd, p).unwrap_err().to_string();
        assert!(e.contains("outside the video layer's clip"), "{cmd}: {e}");
    }
    // Moving the clip doesn't need a frame there.
    s.execute("layer.translate", json!({"dx": 4, "dy": 0})).unwrap();
    assert_eq!(bounds(&mut s, id, 5), [4, 0, 64, 64]);
}

/// The playhead is view state: no history step, and a saved document stays saved.
#[test]
fn moving_the_playhead_leaves_a_clean_document_clean() {
    let (mut s, _) = plate();
    s.active_mut().unwrap().saved_to("plate.pcraft".into());
    let before = steps(&s);
    for (cmd, p) in [
        ("timeline.setFrame", json!({"frame": 3})),
        ("timeline.nextFrame", json!({})),
        ("timeline.firstFrame", json!({})),
        ("timeline.forward10Frames", json!({})),
        ("timeline.previousFrame", json!({})),
    ] {
        s.execute(cmd, p).unwrap();
        assert!(!s.active().unwrap().is_dirty(), "{cmd}");
    }
    assert_eq!(steps(&s), before);
    // A real change doesn't.
    s.execute("timeline.setProps", json!({"fps": 25})).unwrap();
    assert!(s.active().unwrap().is_dirty());
}

/// A save started before the playhead moved wrote what the document holds; one started before an
/// edit did not.
#[test]
fn a_save_outlives_playhead_moves_but_not_edits() {
    let (mut s, _) = plate();
    s.execute("paint.stroke", json!({"points": [[10, 10], [20, 20]], "color": "#ff0000", "size": 6})).unwrap();
    let started = s.active().unwrap().revision;
    for f in [1, 2, 3] {
        go(&mut s, f);
    }
    assert!(s.active().unwrap().only_playhead_moved_since(started));
    assert!(!s.active().unwrap().only_playhead_moved_since(started - 1), "the stroke is not in an earlier save");
    s.execute("paint.stroke", json!({"points": [[10, 10], [20, 20]], "color": "#ff0000", "size": 6})).unwrap();
    assert!(!s.active().unwrap().only_playhead_moved_since(started));
    go(&mut s, 0);
    assert!(!s.active().unwrap().only_playhead_moved_since(started), "an edit in between counts whatever follows");
}

/// A save job isn't discarded because Play moved the playhead while it wrote.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_job_is_kept_while_the_timeline_plays() {
    let (mut s, _) = plate();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let started = s
        .start_job(
            photocraft_engine::jobs::SAVE_JOB,
            json!({}),
            "Saving plate.pcraft",
            true,
            move |_| {
                let _ = rx.recv_timeout(std::time::Duration::from_secs(20));
                Ok(7u32)
            },
            |_, n| Ok(json!({"written": n})),
        )
        .unwrap();
    for f in [1, 2, 3, 4, 0] {
        go(&mut s, f);
    }
    tx.send(()).unwrap();
    let photocraft_engine::jobs::Started::Job(job) = started else { panic!("runs in the background") };
    assert_eq!(s.wait_job(job).unwrap()["written"], 7);
    assert!(!s.active().unwrap().is_dirty() || s.active().unwrap().history.past_len() > 0);
}

/// A stroke belongs to the frame it started on: the playhead waits for it.
#[test]
fn the_playhead_stays_while_a_gesture_is_on_the_frame() {
    let (mut s, _) = plate();
    go(&mut s, 2);
    s.playhead_pinned = Some("a brush stroke is being drawn on this frame");
    for (cmd, p) in [("timeline.setFrame", json!({"frame": 0})), ("timeline.nextFrame", json!({})), ("timeline.setProps", json!({"duration": 2}))] {
        assert!(s.execute(cmd, p).unwrap_err().to_string().contains("brush stroke"), "{cmd}");
    }
    assert_eq!(s.active().unwrap().doc.timeline.as_ref().unwrap().current, 2);
    s.playhead_pinned = None;
    go(&mut s, 0);
}

#[test]
fn create_and_delete_timeline_are_history_steps() {
    let (mut s, id) = plate();
    go(&mut s, 4);
    s.execute("paint.stroke", json!({"points": [[10, 10], [20, 20]], "color": "#ff0000", "size": 6})).unwrap();
    let before = steps(&s);
    s.execute("timeline.delete", json!({})).unwrap();
    assert_eq!(steps(&s), before + 1);
    s.execute("edit.undo", json!({})).unwrap();
    let t = s.active().unwrap().doc.timeline.clone().expect("undo brings the timeline back");
    assert_eq!((t.duration, t.fps, t.start_number, t.current), (5, 24.0, 1001, 4));
    assert!(layer(&s, id).surface().unwrap().pixel(15, 15)[0] > 0.9, "the stroke is still there");
    // Made again, it is as long and as fast as the footage.
    s.execute("timeline.delete", json!({})).unwrap();
    let r = s.execute("timeline.create", json!({})).unwrap();
    assert_eq!((r["timeline"]["duration"].as_u64(), r["timeline"]["fps"].as_f64()), (Some(5), Some(24.0)), "{r}");
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.active().unwrap().doc.timeline.is_none());
}

#[test]
fn footage_lines_up_by_its_frame_numbers() {
    let dir = tmpdir("numbers");
    let a = sequence(&dir, "a", 1001, 5, (16, 16));
    let b = sequence(&dir, "b", 1004, 4, (16, 16));
    let c = sequence(&dir, "c", 998, 4, (16, 16));
    let far = sequence(&dir, "far", 86_400, 2, (16, 16));
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 16, "height": 16, "background": "white"})).unwrap();
    let ida = load(&mut s, &a, json!({}));
    let timeline = |s: &Session| s.active().unwrap().doc.timeline.clone().unwrap();
    assert_eq!((timeline(&s).start_number, timeline(&s).duration, video(&s, ida).start), (1001, 5, 0));
    // 1004 lands on 1004, and the timeline reaches its end.
    let idb = load(&mut s, &b, json!({}));
    assert_eq!((video(&s, idb).start, timeline(&s).duration), (3, 7));
    s.execute("timeline.setFrame", json!({"number": 1004})).unwrap();
    assert_eq!((grey(&mut s, ida, 3, 4, 4), grey(&mut s, idb, 3, 4, 4)), (level(3), level(0)));
    // Footage from before the timeline: it starts earlier, everything keeps its number.
    s.execute("timeline.setFrame", json!({"number": 1002})).unwrap();
    let idc = load(&mut s, &c, json!({}));
    let t = timeline(&s);
    assert_eq!((t.start_number, t.duration, t.number(t.current)), (998, 10, 1002));
    assert_eq!((video(&s, ida).start, video(&s, idb).start, video(&s, idc).start), (3, 6, 0));
    assert_eq!((t.work_start, t.work_end), (0, 10));
    // Numbers that can't belong together start on the first frame.
    let idf = load(&mut s, &far, json!({}));
    assert_eq!((video(&s, idf).start, timeline(&s).duration), (0, 10));
    // `startFrame` says it outright.
    let idg = load(&mut s, &far, json!({"startFrame": 1000}));
    assert_eq!(video(&s, idg).start, 2);
    let bad = json!({"paths": far, "startFrame": "1001"});
    assert!(new_video_layer_from_reader(&mut s, &bad, &mut |p| reader(p)).is_err());
}

#[test]
fn frame_numbers_come_from_the_last_digits_of_the_name() {
    for (name, n) in [
        ("plate.1001.exr", Some(1001)),
        ("/a/b2/sh010_comp_v003.0998.png", Some(998)),
        ("frame12.tif", Some(12)),
        ("still.png", None),
        ("plate.-5.exr", Some(-5)),
        ("v003-1001.exr", Some(1001)),
        ("id_20261130120000123.png", None),
        ("", None),
    ] {
        assert_eq!(frame_number(name), n, "{name}");
    }
}

#[test]
fn a_numbered_file_brings_its_sequence() {
    let dir = tmpdir("siblings");
    let plate = sequence(&dir, "plate", 1001, 4, (8, 8));
    sequence(&dir, "other", 1001, 2, (8, 8));
    write_png(&format!("{dir}/still.png"), 8, 8, "#ffffff");
    for n in 8..12 {
        write_png(&format!("{dir}/unpadded_{n}.png"), 8, 8, "#ffffff");
    }
    let names = |p: &str| -> Vec<String> {
        sequence_files(std::path::Path::new(&format!("{dir}/{p}"))).iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect()
    };
    assert_eq!(names("plate.1003.png"), ["plate.1001.png", "plate.1002.png", "plate.1003.png", "plate.1004.png"]);
    assert_eq!(names("unpadded_10.png"), ["unpadded_8.png", "unpadded_9.png", "unpadded_10.png", "unpadded_11.png"]);
    assert_eq!(names("still.png"), ["still.png"]);
    assert_eq!(names("missing.0001.png"), ["missing.0001.png"]);
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 8, "height": 8, "background": "white"})).unwrap();
    let r = s.execute("layer.videoLayers.newVideoLayerFromFile", json!({"path": plate[2], "sequence": true, "fps": 24})).unwrap();
    assert_eq!(r["frames"], 4);
    let id = r["layer"].as_u64().unwrap();
    assert!(layer(&s, id).name.starts_with("plate"), "{}", layer(&s, id).name);
    assert_eq!(s.active().unwrap().doc.timeline.as_ref().unwrap().start_number, 1001);
    // Without it, the one file, as before.
    let r = s.execute("layer.videoLayers.newVideoLayerFromFile", json!({"path": plate[2]})).unwrap();
    assert_eq!(r["frames"], 1);
    assert!(s.execute("layer.videoLayers.newVideoLayerFromFile", json!({"path": plate[2], "sequence": 1})).is_err());
}

/// Clone Source › Frame Offset and Lock Frame: the Clone Stamp and the Healing Brush sample
/// another frame of the plate, the live stroke included.
#[test]
fn the_clone_source_can_be_on_another_frame() {
    let (mut s, id) = plate();
    let stroke = json!({"points": [[30, 30], [34, 30]], "size": 8, "hardness": 100});
    // Locked on frame 4, painted on frame 1.
    go(&mut s, 4);
    s.execute("cloneSource.set", json!({"source": [30, 30], "lockFrame": true})).unwrap();
    go(&mut s, 1);
    s.execute("paint.cloneStamp", stroke.clone()).unwrap();
    assert_eq!((grey(&mut s, id, 1, 32, 30), grey(&mut s, id, 1, 5, 5), grey(&mut s, id, 4, 32, 30)), (level(4), level(1), level(4)));
    // An offset follows the frame painted.
    s.execute("cloneSource.set", json!({"lockFrame": false, "frameOffset": -1})).unwrap();
    go(&mut s, 3);
    s.execute("paint.cloneStamp", stroke.clone()).unwrap();
    assert_eq!(grey(&mut s, id, 3, 32, 30), level(2));
    // Past the timeline's end: its last frame.
    s.execute("cloneSource.set", json!({"frameOffset": 99})).unwrap();
    go(&mut s, 0);
    s.execute("paint.cloneStamp", stroke.clone()).unwrap();
    assert_eq!(grey(&mut s, id, 0, 32, 30), level(4));
    // The live stroke shows what the commit paints, and the preview reads the same frame.
    s.execute("cloneSource.set", json!({"frameOffset": 1})).unwrap();
    go(&mut s, 2);
    let mut p = stroke.clone();
    p["points"] = json!([[12, 50], [16, 50]]);
    let live = photocraft_engine::retouch_cmds::LiveRetouch::begin(&s, "paint.cloneStamp", &p).unwrap();
    let shown = live.doc.layer(LayerId(id)).unwrap().surface().unwrap().pixel(14, 50)[0];
    assert_eq!((shown * 255.0).round() as i32, level(3));
    s.offer_live_retouch(live).unwrap();
    let r = s.execute("paint.cloneStamp", p).unwrap();
    assert_eq!((r["fromLive"].as_bool(), grey(&mut s, id, 2, 14, 50)), (Some(true), level(3)));
    // Sample All Layers reads the composite of that frame.
    s.execute("layer.new.layer", json!({})).unwrap();
    let top = s.active().unwrap().active_layer.unwrap().0;
    go(&mut s, 2);
    s.execute("paint.cloneStamp", json!({"points": [[40, 12], [44, 12]], "size": 8, "hardness": 100, "sampleLayer": "all"})).unwrap();
    assert_eq!(grey(&mut s, top, 2, 42, 12), level(3));
    for bad in [json!({"frameOffset": 1.5}), json!({"lockFrame": "yes"}), json!({"frame": -1})] {
        assert!(s.execute("cloneSource.set", bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn an_image_sequence_opens_as_a_document() {
    let dir = tmpdir("open");
    let plate = sequence(&dir, "sh010", 1001, 3, (20, 10));
    let mut s = Session::new();
    let r = s.execute("file.openImageSequence", json!({"path": plate[1], "fps": 23.976})).unwrap();
    assert_eq!((r["frames"].as_u64(), s.documents().len()), (Some(3), 1));
    let st = s.active().unwrap();
    let t = st.doc.timeline.clone().unwrap();
    assert_eq!((st.doc.size.width, st.doc.size.height, st.doc.layers.len(), st.doc.name.as_str()), (20, 10, 1, "sh010"));
    assert_eq!((t.start_number, t.duration, t.fps, st.history.past_len(), st.path.as_deref()), (1001, 3, 23.976, 0, None));
    let id = r["layer"].as_u64().unwrap();
    assert_eq!([0, 1, 2].map(|f| grey(&mut s, id, f, 4, 4)), [0, 1, 2].map(level));
    assert_eq!(s.active().unwrap().active_layer, Some(LayerId(id)));
    // A failure leaves the session as it was.
    std::fs::write(format!("{dir}/bad.0001.png"), b"no").unwrap();
    std::fs::write(format!("{dir}/bad.0002.png"), b"no").unwrap();
    assert!(s.execute("file.openImageSequence", json!({"path": format!("{dir}/bad.0001.png")})).is_err());
    assert_eq!(s.documents().len(), 1);
    assert!(s.execute("file.openImageSequence", json!({})).is_err());
}

#[test]
fn render_video_options() {
    let (mut s, _) = plate();
    s.active_mut().unwrap().saved_to("sh010.pcraft".into());
    let render = |s: &Session, p: Value| -> Result<Vec<(String, Vec<u8>)>> {
        let mut out = Vec::new();
        render_video_with(
            s,
            &p,
            |name, bytes| {
                out.push((name.to_string(), bytes.to_vec()));
                Ok(())
            },
            |_, _| true,
        )?;
        Ok(out)
    };
    let names = |v: &[(String, Vec<u8>)]| v.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    let r = render(&s, json!({"name": "<name>.####", "from": 1002, "to": 1003})).unwrap();
    assert_eq!(names(&r), ["sh010.1002.png", "sh010.1003.png"]);
    let r = render(&s, json!({"name": "<name>.####", "from": 1002, "to": 1003, "startingNumber": 1, "digits": 6})).unwrap();
    assert_eq!(names(&r), ["sh010.000001.png", "sh010.000002.png"]);
    let depth = |bytes: &[u8]| photocraft_io::import("f.png", bytes).unwrap().document.depth;
    for (d, want) in [(8, photocraft_color::SampleType::U8), (16, photocraft_color::SampleType::U16)] {
        let r = render(&s, json!({"depth": d, "from": 1001, "to": 1001})).unwrap();
        assert_eq!(depth(&r[0].1), want);
    }
    // Half float is written as half, with each compression.
    for c in ["none", "rle", "zips", "zip", "piz"] {
        for (d, sample) in [(16, photocraft_codecs::SampleType::F16), (32, photocraft_codecs::SampleType::F32)] {
            let r = render(&s, json!({"format": "exr", "depth": d, "exrCompression": c, "from": 1001, "to": 1001})).unwrap();
            let img = photocraft_codecs::decode(&r[0].1).unwrap();
            assert_eq!(img.sample_type(), sample, "{c} {d}");
        }
    }
    for bad in [
        json!({"depth": 12}),
        json!({"depth": 8, "format": "exr"}),
        json!({"exrCompression": "dwa", "format": "exr"}),
        json!({"digits": 0}),
        json!({"startingNumber": "1"}),
        json!({"alpha": 1}),
        json!({"quality": 0}),
    ] {
        assert!(render(&s, bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn new_footage_keeps_the_painted_pixels() {
    let dir = tmpdir("replace");
    let v2: Vec<String> = (0..4)
        .map(|i| {
            let p = format!("{dir}/plate_v2.{:04}.png", 1001 + i);
            write_png(&p, 64, 64, &format!("#0000{:02x}", 100 + i));
            p
        })
        .collect();
    for keep in [true, false] {
        let (mut s, id) = plate();
        for f in [1, 4] {
            go(&mut s, f);
            s.execute("paint.stroke", json!({"points": [[10, 10], [20, 10]], "color": "#ff0000", "size": 6})).unwrap();
        }
        let before = steps(&s);
        let r = replace_footage_from_reader(&mut s, &json!({"layer": id, "paths": v2, "keepAltered": keep}), &mut |p| reader(p)).unwrap();
        assert_eq!(steps(&s), before + 1);
        // Frame 4 was painted, but the new version has four frames.
        let (kept, dropped) = if keep { (json!([1]), json!([4])) } else { (json!([]), json!([1, 4])) };
        assert_eq!((r["layer"].as_u64(), r["frames"].as_u64(), &r["alteredKept"], &r["alteredDropped"]), (Some(id), Some(4), &kept, &dropped), "{r}");
        go(&mut s, 1);
        let px = |s: &Session, x, y| layer(s, id).surface().unwrap().pixel(x, y);
        assert_eq!(px(&s, 15, 10)[0] > 0.9, keep, "the paint");
        assert!(px(&s, 50, 50)[0] < 0.01 && px(&s, 50, 50)[2] > 0.3, "the rest is the new footage");
        s.execute("layer.videoLayers.restoreFrame", json!({})).unwrap();
        assert!(px(&s, 15, 10)[0] < 0.01, "Restore Frame gives the new footage");
        s.execute("edit.undo", json!({})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(video(&s, id).len(), 5, "undo brings the old footage back");
        let doc = &s.active().unwrap().doc;
        assert_eq!(photocraft_engine::altered_source_frames(doc, layer(&s, id)), vec![1, 4]);
    }
    let (mut s, id) = plate();
    for p in [json!({"paths": v2}), json!({"layer": 1, "paths": v2}), json!({"layer": id}), json!({"layer": id, "paths": []}), json!({"layer": id, "paths": v2, "keepAltered": 1}), json!({"layer": id, "paths": ["nope.png"]})] {
        let before = steps(&s);
        assert!(replace_footage_from_reader(&mut s, &p, &mut |p| reader(p)).is_err(), "{p}");
        assert_eq!((steps(&s), video(&s, id).len()), (before, 5), "{p}");
    }
}

#[test]
fn interpret_footage_retimes_the_clip() {
    let (mut s, id) = plate();
    s.execute("layer.videoLayers.interpretFootage", json!({"fps": 12})).unwrap();
    assert_eq!(s.active().unwrap().doc.timeline.as_ref().unwrap().duration, 10, "each frame twice");
    assert_eq!([0, 1, 2, 3, 9].map(|f| grey(&mut s, id, f, 4, 4)), [0, 0, 1, 1, 4].map(level));
    // Paint goes into the footage frame, so both timeline frames show it.
    go(&mut s, 3);
    s.execute("paint.stroke", json!({"points": [[10, 10], [20, 10]], "color": "#ff0000", "size": 6})).unwrap();
    go(&mut s, 2);
    assert!(layer(&s, id).surface().unwrap().pixel(15, 10)[0] > 0.9);
    assert_eq!(s.execute("timeline.info", json!({})).unwrap()["timeline"]["tracks"][0]["altered"], json!([2, 3]));
    s.execute("layer.videoLayers.interpretFootage", json!({"retime": false})).unwrap();
    assert_eq!([0, 1, 4].map(|f| grey(&mut s, id, f, 4, 4)), [0, 1, 4].map(level));
    // The timeline's own rate changes nothing about an uninterpreted plate.
    s.execute("timeline.setProps", json!({"fps": 30})).unwrap();
    assert_eq!([0, 1, 4].map(|f| grey(&mut s, id, f, 4, 4)), [0, 1, 4].map(level));
}

#[test]
fn inspect_lists_the_painted_frames() {
    let (mut s, id) = plate();
    go(&mut s, 3);
    s.execute("paint.stroke", json!({"points": [[10, 10], [20, 10]], "color": "#ff0000", "size": 6})).unwrap();
    let r = s.execute("document.inspect", json!({})).unwrap();
    let l = r["layers"].as_array().unwrap().iter().find(|l| l["id"] == id).unwrap();
    assert_eq!((&l["video"]["alteredFrames"], l["video"]["showAltered"].as_bool(), l["video"]["frames"].as_u64()), (&json!([3]), Some(true), Some(5)), "{l}");
    assert_eq!(r["timeline"]["startNumber"], 1001);
}
