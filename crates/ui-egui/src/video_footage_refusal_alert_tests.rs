//! Painting on a video layer that shows its original footage is refused with one alert, whatever
//! the painting tool: no frame would keep the paint. With the altered frames shown it paints.

use serde_json::json;

use super::Tool;
use super::brush_refusal_alert_tests::{alerts, app, refused, steps, stroke};

#[test]
fn a_press_on_original_footage_opens_one_alert_and_paints_nothing() {
    for tool in [Tool::Brush, Tool::Eraser, Tool::Pencil] {
        let mut a = app(tool);
        a.run("timeline.create", json!({"duration": 3, "fps": 24.0})).unwrap();
        let id = a.run("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
        a.session
            .edit("footage", |doc, _| {
                let v = doc.layer_mut(photocraft_doc::LayerId(id)).unwrap().video.as_mut().unwrap();
                v.original_frames = Some(v.frames.clone());
                Ok(())
            })
            .unwrap();
        // Show Altered Video toggles: now the original footage shows.
        a.run("layer.videoLayers.showAlteredVideo", json!({})).unwrap();
        a.sync_views();
        refused(&mut a, photocraft_engine::video_cmds::ALTERED_OFF);
        if tool == Tool::Brush {
            a.run("layer.videoLayers.showAlteredVideo", json!({})).unwrap();
            a.sync_views();
            let before = steps(&a);
            stroke(&mut a);
            assert!(alerts(&a).is_empty(), "{:?}", alerts(&a));
            assert!(steps(&a) > before, "the altered frames take the paint");
        }
    }
}
