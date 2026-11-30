//! One press on the canvas opens one refusal alert. A real mouse press reaches the tool as the
//! button goes down and again when egui reports it as a drag or, on release, as a click; every one
//! of them used to open the alert (`ui.pointer` sends one event, so it never showed).

use egui::{Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::Harness;
use serde_json::json;

use super::brush_refusal_alert_tests::{alerts, app};
use super::*;
use crate::canvas::ViewXform;

type App = Harness<'static, PhotocraftApp>;

/// The canvas and the dialogs over it, as a window draws them.
fn harness(app: PhotocraftApp) -> App {
    let mut h = Harness::builder().with_size(vec2(900.0, 600.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, app: &mut PhotocraftApp| {
            let ctx = ui.ctx().clone();
            if !ctx.fonts(|f| f.families().contains(&egui::FontFamily::Name("medium".into()))) {
                return;
            }
            egui::CentralPanel::default().show(ui, |ui| crate::canvas::document_area(app, ui));
            crate::dialogs::show(app, &ctx);
        },
        app,
    );
    PhotocraftApp::setup_context(&h.ctx, crate::theme::ThemeKind::ALL[0]);
    h.run_steps(4);
    let v = &mut h.state_mut().ui.views[0];
    v.zoom = 4.0;
    v.center = [32.0, 32.0];
    v.fit_pending = false;
    h.run_steps(2);
    h
}

fn screen(h: &App, x: f32, y: f32) -> Pos2 {
    ViewXform::active(h.state()).unwrap().to_screen(x, y)
}

fn move_to(h: &mut App, x: f32, y: f32) {
    let p = screen(h, x, y);
    h.event(egui::Event::PointerMoved(p));
    h.run_steps(1);
}

fn button(h: &mut App, x: f32, y: f32, pressed: bool) {
    let p = screen(h, x, y);
    h.event(egui::Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    h.run_steps(1);
}

/// Closes the alerts, as OK does.
fn close(h: &mut App) {
    for id in h.state().ui.dialogs.iter().map(|d| d.id).collect::<Vec<_>>() {
        crate::dialogs::confirm(h.state_mut(), id).unwrap();
    }
    h.run_steps(2);
    assert!(h.state().ui.dialogs.is_empty());
}

const GESTURES: [&str; 5] = ["click", "slow click", "jittery click", "drag", "long press"];

fn gesture(h: &mut App, kind: &str) {
    move_to(h, 10.0, 10.0);
    button(h, 10.0, 10.0, true);
    match kind {
        // A third of a second, as people click: egui reports its drag's end and its click together.
        "slow click" => h.run_steps(20),
        "jittery click" => move_to(h, 10.4, 10.2),
        "drag" => (1..=10).for_each(|i| move_to(h, 10.0 + i as f32 * 2.0, 10.0 + i as f32)),
        // Held past egui's longest click: a drag that never moves.
        "long press" => h.run_steps(90),
        _ => {}
    }
    let (x, y) = if kind == "drag" { (30.0, 20.0) } else { (10.0, 10.0) };
    button(h, x, y, false);
    h.run_steps(4);
}

#[test]
fn every_press_opens_one_alert() {
    let group = "Could not use the brush tool because the pixels in a group cannot be edited without merging the group.";
    for kind in GESTURES {
        let mut a = app(Tool::Brush);
        a.run("layer.new.group", json!({})).unwrap();
        let mut h = harness(a);
        let before = super::brush_refusal_alert_tests::steps(h.state());
        gesture(&mut h, kind);
        assert_eq!(alerts(h.state()), [group], "{kind}");
        assert_eq!(super::brush_refusal_alert_tests::steps(h.state()), before, "{kind}: nothing painted");
        // The next press is refused again, once.
        close(&mut h);
        gesture(&mut h, kind);
        assert_eq!(alerts(h.state()), [group], "{kind}, again");
    }
}

/// Every tool with the alert, whether it starts on the press (Sharpen) or on the drag or click
/// egui reports (the Classic gradient), and every reason.
#[test]
fn every_tool_and_reason_opens_one_alert() {
    for tool in [Tool::Brush, Tool::Sharpen, Tool::Gradient] {
        for reason in ["hidden", "locked", "group"] {
            for kind in GESTURES {
                let mut a = app(tool);
                a.ui.tool_options.gradient_classic = true;
                match reason {
                    "hidden" => {
                        let id = super::brush_refusal_alert_tests::active(&a);
                        a.run("layer.setProps", json!({"layer": id, "visible": false})).unwrap();
                    }
                    "locked" => {
                        a.run("layer.lockLayers", json!({"all": true})).unwrap();
                    }
                    _ => {
                        a.run("layer.new.group", json!({})).unwrap();
                    }
                }
                let mut h = harness(a);
                gesture(&mut h, kind);
                assert_eq!(alerts(h.state()).len(), 1, "{tool:?}, {reason}, {kind}: {:?}", alerts(h.state()));
            }
        }
    }
}

/// The original footage of a video layer is refused with one alert too.
#[test]
fn a_press_on_original_footage_opens_one_alert() {
    for kind in GESTURES {
        let mut a = app(Tool::Brush);
        a.run("timeline.create", json!({"duration": 3, "fps": 24.0})).unwrap();
        let id = a.run("layer.videoLayers.newBlankVideoLayer", json!({})).unwrap()["layer"].as_u64().unwrap();
        a.session
            .edit("footage", |doc, _| {
                let v = doc.layer_mut(photocraft_doc::LayerId(id)).unwrap().video.as_mut().unwrap();
                v.original_frames = Some(v.frames.clone());
                Ok(())
            })
            .unwrap();
        a.run("layer.videoLayers.showAlteredVideo", json!({})).unwrap();
        let mut h = harness(a);
        gesture(&mut h, kind);
        assert_eq!(alerts(h.state()).len(), 1, "{kind}: {:?}", alerts(h.state()));
    }
}

/// Closing the alert while the button is still down (↩ is OK) doesn't bring it back on release,
/// and the stroke after it paints.
#[test]
fn the_refused_press_ends_with_its_release() {
    let mut a = app(Tool::Brush);
    a.run("layer.lockLayers", json!({"all": true})).unwrap();
    let mut h = harness(a);
    move_to(&mut h, 10.0, 10.0);
    button(&mut h, 10.0, 10.0, true);
    assert_eq!(alerts(h.state()).len(), 1);
    close(&mut h);
    for i in 1..=6 {
        move_to(&mut h, 10.0 + i as f32 * 3.0, 10.0);
    }
    button(&mut h, 28.0, 10.0, false);
    h.run_steps(4);
    assert!(alerts(h.state()).is_empty(), "{:?}", alerts(h.state()));
    h.state_mut().run("layer.lockLayers", json!({"all": false})).unwrap();
    let before = super::brush_refusal_alert_tests::steps(h.state());
    gesture(&mut h, "drag");
    assert!(alerts(h.state()).is_empty());
    assert_eq!(super::brush_refusal_alert_tests::steps(h.state()), before + 1, "painted");
}
