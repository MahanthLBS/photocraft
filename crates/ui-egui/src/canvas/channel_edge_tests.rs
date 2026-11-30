//! A single colour channel viewed below 100 % covers the whole image: no row or column of the
//! colour composite under it shows at an edge.

use super::*;
use egui_kittest::Harness;
use serde_json::json;

/// Saturated colours, so an uncovered pixel of the composite can't look gray.
fn document(app: &mut PhotocraftApp, size: [u32; 2]) {
    app.run("file.new", json!({"width": size[0], "height": size[1], "background": "#ff3000"})).unwrap();
    app.run("paint.gradient", json!({"from": [0, 0], "to": [size[0], size[1]], "colors": ["#ff2000", "#20ff00"]})).unwrap();
    app.sync_views();
    app.run("channel.target", json!({"channel": "red"})).unwrap();
}

fn chroma(p: [u8; 3]) -> u8 {
    p.iter().max().unwrap_or(&0) - p.iter().min().unwrap_or(&0)
}

/// The GPU canvas snaps the image to whole pixels, so the channel view over it is shifted by the
/// same: drawn into pixels by their centres, as the GPU does, every pixel of the image is covered
/// and nothing outside it is, at any zoom, canvas size and display scale.
#[test]
fn the_channel_view_covers_the_snapped_gpu_image_exactly() {
    for size in [[200u32, 150], [201, 151], [97, 64]] {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        document(&mut app, size);
        let st = app.session.active().unwrap();
        let bounds = st.doc.bounds();
        let gray = crate::channel_view::render(&st.doc, &st.channel_view, bounds, 1, Default::default(), st.active_layer).unwrap();
        for ppp in [1.0f32, 1.25, 1.5, 2.0] {
            for canvas in [[300.0f32, 220.0], [301.0, 221.0], [303.5, 222.25]] {
                for zoom in [0.25f32, 0.3333, 0.5, 0.6667, 0.75, 0.9] {
                    for center in [[size[0] as f32 / 2.0, size[1] as f32 / 2.0], [size[0] as f32 / 2.0 + 0.3, size[1] as f32 / 2.0 - 1.7]] {
                        let rect = Rect::from_min_size(pos2(13.0, 47.5), vec2(canvas[0], canvas[1]) / ppp);
                        let xf = ViewXform { rect, zoom: zoom / ppp, center, flip: false, rotation: 0.0, aspect: 1.0 };
                        let params = crate::gpu_canvas::ViewParams {
                            doc: 1,
                            doc_size: size,
                            zoom: zoom / ppp,
                            center,
                            rotation: 0.0,
                            shadow: false,
                            pixel_grid: false,
                            view_key: 0,
                            display: 0,
                            output: 0,
                            hdr: None,
                            offset: [0.0, 0.0],
                        };
                        // Where the shader draws the image: its snapped origin, in device pixels.
                        let origin = [0, 1].map(|i| ([rect.center().x, rect.center().y][i] * ppp - center[i] * zoom).round());
                        let over = over_gpu_image(xf, params.snap_offset(rect, ppp)).doc_rect(bounds);
                        let (w, h) = ((rect.right() * ppp) as i32 + 2, (rect.bottom() * ppp) as i32 + 2);
                        for y in 0..h {
                            for x in 0..w {
                                let c = [x as f32 + 0.5, y as f32 + 0.5];
                                let d = [0, 1].map(|i| (c[i] - origin[i]) / zoom);
                                // A centre within rounding of an edge may go either way on a GPU.
                                let near = |v: f32, edge: f32| (v - edge).abs() < 1e-2;
                                if near(d[0], 0.0) || near(d[1], 0.0) || near(d[0], size[0] as f32) || near(d[1], size[1] as f32) {
                                    continue;
                                }
                                let image = (0.0..size[0] as f32).contains(&d[0]) && (0.0..size[1] as f32).contains(&d[1]);
                                let covered = over.contains(pos2(c[0] / ppp, c[1] / ppp));
                                assert_eq!(covered, image, "pixel {x},{y} of {size:?} at {zoom} × {ppp} in {canvas:?}, centre {center:?}");
                                if covered {
                                    let p = gray[d[1] as usize * size[0] as usize + d[0] as usize];
                                    assert_eq!(chroma([p.r(), p.g(), p.b()]), 0, "pixel {x},{y}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The same on screen, the CPU canvas's window and the GPU canvas's: rendered, no pixel at or
/// inside the image's edges has a colour. Needs a graphics adapter (skipped without one).
#[test]
fn a_single_channel_view_has_no_coloured_line_on_screen() {
    let _guard = photocraft_testkit::gpu_lock();
    let state = || egui_kittest::wgpu::create_render_state(crate::gpu_canvas::wgpu_setup(), Default::default());
    if std::panic::catch_unwind(state).is_err() {
        assert!(std::env::var_os("PHOTOCRAFT_REQUIRE_GPU_TESTS").is_none(), "no GPU adapter");
        eprintln!("skipping the rendered channel view: no GPU adapter");
        return;
    }
    for gpu in [false, true] {
        for (size, zoom) in [([201u32, 151u32], 0.5f32), ([200, 150], 0.5), ([333, 222], 0.75)] {
            let mut h = Harness::builder().with_size(vec2(901.0, 601.0)).with_pixels_per_point(1.0).with_max_steps(64).wgpu().build_eframe(|cc| {
                PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
                let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
                if gpu && let Some(rs) = cc.wgpu_render_state.clone() {
                    app.set_wgpu(rs);
                }
                document(&mut app, size);
                app
            });
            h.run_steps(4);
            let v = &mut h.state_mut().ui.views[0];
            v.zoom = zoom;
            v.center = [size[0] as f32 / 2.0, size[1] as f32 / 2.0];
            v.fit_pending = false;
            h.run_steps(8);
            let app = h.state();
            let shown = ViewXform::active(app).unwrap().doc_rect(app.session.active().unwrap().doc.bounds());
            let image = h.render().expect("rendered");
            let mut grays = 0;
            for y in shown.top() as u32 - 2..=shown.bottom() as u32 + 2 {
                for x in shown.left() as u32 - 2..=shown.right() as u32 + 2 {
                    let p = image.get_pixel(x, y).0;
                    assert!(chroma([p[0], p[1], p[2]]) <= 24, "gpu {gpu}, {size:?} at {zoom}: pixel {x},{y} is {p:?} ({shown:?})");
                    grays += 1;
                }
            }
            assert!(grays > 1000);
        }
    }
}
