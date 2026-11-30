//! The Timeline's clips: drag a clip to move it, its ends to trim it, right-click for the rest.
//! One drag is one history step.

use egui::{Color32, PointerButton, Pos2, Rect, Stroke, StrokeKind, pos2};
use photocraft_doc::Timeline;
use serde_json::json;

use super::{CLIP, Geo, Out, Track};
use crate::theme::Tokens;

/// How close to a clip's end the pointer grabs it, in points.
const GRAB: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Move,
    Start,
    End,
}

/// A drag of a clip, as it was when it started.
#[derive(Clone, Debug)]
struct Drag {
    part: Part,
    from_x: f32,
    was: Track,
    /// The history key all its steps share.
    key: String,
    /// Frames moved so far.
    by: i64,
}

fn clip_rect(geo: &Geo, span: (i64, i64), row: egui::Rangef) -> Rect {
    Rect::from_x_y_ranges(geo.x(span.0 as f32)..=geo.x(span.1 as f32), row.shrink(6.0))
}

/// The part of a clip at `p`; `None` beside it.
fn part_at(clip: Rect, p: Pos2) -> Option<Part> {
    if p.x < clip.left() - GRAB || p.x > clip.right() + GRAB {
        return None;
    }
    // A short clip keeps a middle to move it by.
    let grab = GRAB.min(clip.width() / 3.0);
    if p.x <= clip.left() + grab {
        Some(Part::Start)
    } else if p.x >= clip.right() - grab {
        Some(Part::End)
    } else {
        Some(Part::Move)
    }
}

/// The command that puts a dragged clip `by` frames from where it was.
fn dragged(drag: &Drag, by: i64, duration: usize) -> Option<(&'static str, serde_json::Value)> {
    let t = &drag.was;
    let key = &drag.key;
    if !t.video {
        // A still layer's range, kept inside the timeline.
        let last = i64::try_from(duration.saturating_sub(1)).unwrap_or(i64::MAX);
        let (first, end) = (t.span.0, t.span.1 - 1);
        let (first, end) = match drag.part {
            Part::Move => {
                let by = by.clamp(-first, (last - end).max(-first));
                (first + by, end + by)
            }
            Part::Start => ((first + by).clamp(0, end), end),
            Part::End => (first, (end + by).clamp(first, last)),
        };
        return Some(("layer.setProps", json!({"layer": t.layer, "inFrame": first, "outFrame": end, "coalesce": key})));
    }
    let frames = i64::try_from(t.frames).ok()?;
    let trim_out = t.trim_out.unwrap_or(frames);
    // Footage frames, which a retimed clip shows more or less often than once.
    let source = (by as f64 * f64::from(t.speed)).round() as i64;
    let mut p = match drag.part {
        Part::Move => json!({"start": t.start + by}),
        Part::Start => json!({"trimIn": (t.trim_in + source).clamp(0, (trim_out - 1).max(0))}),
        Part::End => {
            let end = (trim_out + source).clamp(t.trim_in + 1, frames.max(t.trim_in + 1));
            if end >= frames { json!({"trimOut": null}) } else { json!({"trimOut": end}) }
        }
    };
    p["layer"] = json!(t.layer);
    p["coalesce"] = json!(key);
    Some(("layer.videoLayers.setClip", p))
}

/// A track's lane: the clip with a tick on each painted frame, its drags and its menu.
pub(super) fn lane(ui: &mut egui::Ui, track: &Track, active: bool, row: Rect, geo: &Geo, tl: &Timeline, out: &mut Out, t: &Tokens) {
    let id = ui.scope_id().with(("timeline-track", track.layer));
    let lane = geo.area(row.y_range());
    let painter = ui.painter_at(lane);
    // The footage the trims hide, faintly.
    if track.footage != track.span {
        painter.rect_stroke(clip_rect(geo, track.footage, row.y_range()), 3.0, Stroke::new(1.0, t.card_border), StrokeKind::Inside);
    }
    let clip = clip_rect(geo, track.span, row.y_range());
    let color = if track.video { CLIP } else { Color32::from_rgb(76, 124, 108) };
    painter.rect_filled(clip, 3.0, if track.visible { color } else { color.gamma_multiply(0.45) });
    if active {
        painter.rect_stroke(clip, 3.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    if track.original {
        painter.text(pos2(clip.left().max(lane.left()) + 6.0, clip.center().y), egui::Align2::LEFT_CENTER, tl!("Original footage"), egui::FontId::proportional(10.5), t.warning);
    }
    for &f in &track.altered {
        let x = geo.x(f as f32 + 0.5);
        if (lane.left() - 2.0..=lane.right() + 2.0).contains(&x) {
            painter.line_segment([pos2(x, clip.top() + 2.0), pos2(x, clip.center().y + 2.0)], Stroke::new(2.0, t.warning));
        }
    }
    let r = ui.interact(lane, id.with("clip"), egui::Sense::click_and_drag());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {}", tl!("Clip"), track.name)));
    if let Some(p) = r.hover_pos() {
        match part_at(clip, p) {
            Some(Part::Move) => ui.ctx().set_cursor_icon(egui::CursorIcon::Grab),
            Some(_) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal),
            None => {}
        }
    }
    if r.clicked() {
        out.run.push(("layer.select", json!({ "layer": track.layer })));
    }
    drags(ui, &r, id.with("clip-drag"), track, clip, geo, tl, out);
    menu(ui, &r, id.with("menu-frame"), track, geo, tl, out);
}

#[allow(clippy::too_many_arguments)]
fn drags(ui: &egui::Ui, r: &egui::Response, id: egui::Id, track: &Track, clip: Rect, geo: &Geo, tl: &Timeline, out: &mut Out) {
    if r.drag_started_by(PointerButton::Primary)
        && let Some(p) = ui.input(|i| i.pointer.press_origin())
        && let Some(part) = part_at(clip, p)
    {
        let key = format!("timeline-clip-{}-{}", track.layer, ui.input(|i| i.time).to_bits());
        out.pause = true;
        out.run.push(("layer.select", json!({ "layer": track.layer })));
        ui.data_mut(|d| d.insert_temp(id, Drag { part, from_x: p.x, was: track.clone(), key, by: 0 }));
    }
    let Some(mut drag) = ui.data(|d| d.get_temp::<Drag>(id)) else { return };
    if r.dragged_by(PointerButton::Primary)
        && let Some(p) = r.interact_pointer_pos()
    {
        let by = ((p.x - drag.from_x) / geo.ppf).round();
        let by = if by.is_finite() { by as i64 } else { 0 };
        if by != drag.by {
            drag.by = by;
            out.run.extend(dragged(&drag, by, tl.duration));
            ui.data_mut(|d| d.insert_temp(id, drag));
        }
    } else if !r.dragged() {
        ui.data_mut(|d| d.remove::<Drag>(id));
    }
}

fn menu(ui: &egui::Ui, r: &egui::Response, menu_frame: egui::Id, track: &Track, geo: &Geo, tl: &Timeline, out: &mut Out) {
    if r.secondary_clicked()
        && let Some(p) = r.interact_pointer_pos()
    {
        // The painted frame nearest the pointer within a few points, else the frame under it.
        let reach = geo.ppf.max(8.0) / 2.0;
        let distance = |f: usize| (geo.x(f as f32 + 0.5) - p.x).abs();
        let near = track.altered.iter().copied().filter(|&f| distance(f) <= reach).min_by(|&a, &b| distance(a).total_cmp(&distance(b)));
        let frame = near.unwrap_or_else(|| geo.frame_at(p.x));
        ui.data_mut(|d| d.insert_temp(menu_frame, frame));
    }
    r.context_menu(|ui| {
        let f = ui.data(|d| d.get_temp::<usize>(menu_frame)).unwrap_or(tl.current).min(tl.duration.saturating_sub(1));
        let n = tl.number(f);
        if ui.button(format!("{} {n}", tl!("Go to Frame"))).clicked() {
            out.pause = true;
            out.run.push(("timeline.setFrame", json!({ "frame": f })));
            ui.close();
        }
        if !track.video {
            let clear = ui.add_enabled(track.ranged, egui::Button::new(tl!("Show on Every Frame")));
            if clear.clicked() {
                out.run.push(("layer.setProps", json!({ "layer": track.layer, "inFrame": null, "outFrame": null })));
                ui.close();
            }
            return;
        }
        let painted = track.altered.contains(&f);
        let restore = ui.add_enabled(painted, egui::Button::new(format!("{} {n}", tl!("Restore Frame")))).on_disabled_hover_text(tl!("Nothing is painted on this frame"));
        if restore.clicked() {
            out.pause = true;
            out.run.push(("layer.select", json!({ "layer": track.layer })));
            out.run.push(("timeline.setFrame", json!({ "frame": f })));
            out.run.push(("layer.videoLayers.restoreFrame", json!({})));
            ui.close();
        }
        ui.separator();
        let here = i64::try_from(tl.current).unwrap_or(0);
        let inside = here > track.span.0 && here < track.span.1;
        if ui.add_enabled(inside, egui::Button::new(tl!("Split at Playhead"))).clicked() {
            out.pause = true;
            out.run.push(("layer.videoLayers.splitAtPlayhead", json!({ "layer": track.layer })));
            ui.close();
        }
        let source = |frame: i64| track.trim_in + ((frame - track.span.0) as f64 * f64::from(track.speed)).round() as i64;
        if ui.add_enabled(inside, egui::Button::new(tl!("Trim Start to Playhead"))).clicked() {
            out.run.push(("layer.videoLayers.setClip", json!({ "layer": track.layer, "trimIn": source(here) })));
            ui.close();
        }
        if ui.add_enabled(inside, egui::Button::new(tl!("Trim End to Playhead"))).clicked() {
            out.run.push(("layer.videoLayers.setClip", json!({ "layer": track.layer, "trimOut": source(here + 1) })));
            ui.close();
        }
        let trimmed = track.trim_in > 0 || track.trim_out.is_some();
        if ui.add_enabled(trimmed, egui::Button::new(tl!("Show All Footage"))).clicked() {
            out.run.push(("layer.videoLayers.setClip", json!({ "layer": track.layer, "trimIn": 0, "trimOut": null })));
            ui.close();
        }
        ui.separator();
        let mut altered = !track.original;
        if ui.checkbox(&mut altered, tl!("Show Altered Video")).clicked() {
            out.run.push(("layer.select", json!({ "layer": track.layer })));
            out.run.push(("layer.videoLayers.showAlteredVideo", json!({})));
            ui.close();
        }
        for (id, label) in [("layer.videoLayers.replaceFootage", tl!("Replace Footage…")), ("layer.videoLayers.interpretFootage", tl!("Interpret Footage…"))] {
            if ui.button(label).clicked() {
                out.run.push(("layer.select", json!({ "layer": track.layer })));
                out.invoke.push((id, json!({})));
                ui.close();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(part: Part, video: bool) -> Drag {
        let was = Track {
            layer: 7,
            name: "plate".into(),
            visible: true,
            video,
            frames: 20,
            span: (4, 14),
            footage: (2, 22),
            altered: vec![],
            original: false,
            start: 2,
            trim_in: 2,
            trim_out: Some(12),
            speed: 1.0,
            ranged: !video,
        };
        Drag { part, from_x: 0.0, was, key: "k".into(), by: 0 }
    }

    #[test]
    fn a_clip_drag_moves_or_trims_within_the_footage() {
        let p = |part, by| dragged(&drag(part, true), by, 30).unwrap().1;
        assert_eq!(p(Part::Move, 5)["start"], 7);
        assert_eq!(p(Part::Move, -9)["start"], -7);
        assert_eq!((p(Part::Start, 3)["trimIn"].clone(), p(Part::Start, -9)["trimIn"].clone(), p(Part::Start, 99)["trimIn"].clone()), (json!(5), json!(0), json!(11)));
        assert_eq!((p(Part::End, -4)["trimOut"].clone(), p(Part::End, -99)["trimOut"].clone(), p(Part::End, 8)["trimOut"].clone()), (json!(8), json!(3), json!(null)));
        assert_eq!(p(Part::Move, 1)["coalesce"], "k", "one drag, one history step");
        // A still layer's range stays on the timeline.
        let s = |part, by| dragged(&drag(part, false), by, 30).unwrap().1;
        let range = |v: serde_json::Value| (v["inFrame"].as_i64().unwrap(), v["outFrame"].as_i64().unwrap());
        assert_eq!((range(s(Part::Move, 3)), range(s(Part::Move, -99)), range(s(Part::Move, 99))), ((7, 16), (0, 9), (20, 29)));
        assert_eq!((range(s(Part::Start, 99)), range(s(Part::End, -99)), range(s(Part::End, 99))), ((13, 13), (4, 4), (4, 29)));
    }

    #[test]
    fn a_short_clip_can_still_be_moved() {
        let clip = Rect::from_min_max(pos2(100.0, 0.0), pos2(109.0, 20.0));
        assert_eq!(part_at(clip, pos2(104.5, 5.0)), Some(Part::Move));
        assert_eq!((part_at(clip, pos2(100.5, 5.0)), part_at(clip, pos2(108.5, 5.0)), part_at(clip, pos2(140.0, 5.0))), (Some(Part::Start), Some(Part::End), None));
    }
}
