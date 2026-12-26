//! The window's look, taken from zapros: a sheet the text lies on, its
//! outline running up round the chosen workspace's tab, cards on a darker
//! ground, tinted buttons with icons.

use egui::{Color32, FontId, Pos2, Rect, Response, RichText, Sense, Stroke, Ui, Vec2, vec2};

use crate::django::testing::St;
use crate::icons::{self, Ic};
use crate::t;
use crate::themes::{Rgb, Scheme, c, mix};

/// The row of workspaces (and of the icons beside it).
pub const ROW_H: f32 = 32.0;
pub const GAP: f32 = 6.0;
pub const SHEET_R: f32 = 8.0;
pub const RADIUS: u8 = 6;
pub const TAB_R: f32 = 6.0;
pub const FILLET: f32 = 6.0;
/// A square of the icons' row: the row less the gap above it.
pub const ICON: f32 = ROW_H - GAP;

pub const GREEN: Color32 = Color32::from_rgb(76, 175, 80);
pub const TEAL: Color32 = Color32::from_rgb(38, 166, 154);
pub const RED: Color32 = Color32::from_rgb(229, 57, 53);
pub const BLUE: Color32 = Color32::from_rgb(66, 133, 244);
pub const VIOLET: Color32 = Color32::from_rgb(171, 71, 188);
pub const ORANGE: Color32 = Color32::from_rgb(239, 128, 30);
pub const GRAY: Color32 = Color32::from_rgb(130, 144, 156);

/// The workspaces' colours.
pub const COLORS: &[Rgb] = &[[92, 140, 230], [76, 175, 80], [239, 108, 0], [229, 57, 53], [171, 71, 188], [0, 172, 193], [253, 216, 53], [141, 110, 99], [120, 144, 156], [236, 64, 122]];

pub fn standard(s: &mut egui::Style) {
    s.spacing.interact_size.y = 24.0;
    s.spacing.button_padding = vec2(8.0, 3.0);
    s.spacing.item_spacing = vec2(6.0, 4.0);
    s.spacing.menu_margin = egui::Margin::same(6);
    s.spacing.window_margin = egui::Margin::same(12);
    // (Thin and quiet, wider under the pointer, in room of their own.)
    s.spacing.scroll = egui::style::ScrollStyle {
        floating: true,
        bar_width: 8.0,
        floating_width: 3.0,
        floating_allocated_width: 11.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 1.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.25,
        dormant_handle_opacity: 0.22,
        active_handle_opacity: 0.32,
        interact_handle_opacity: 0.55,
        ..egui::style::ScrollStyle::solid()
    };
    let v = &mut s.visuals;
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(RADIUS);
    }
    v.window_corner_radius = egui::CornerRadius::same(10);
    v.menu_corner_radius = egui::CornerRadius::same(8);
}

/// The side panel's card: between the backdrop and the sheet.
pub fn card(s: &Scheme) -> Color32 {
    mix(c(s.back), c(s.bg), 0.5)
}

/// A shade off the sheet: under code, tables.
pub fn ground(s: &Scheme) -> Color32 {
    mix(c(s.bg), c(s.text), if s.dark { 0.045 } else { 0.035 })
}

fn arc(pts: &mut Vec<Pos2>, c: Pos2, r: f32, a0: f32, a1: f32) {
    const N: usize = 8;
    for k in 0..=N {
        let a = (a0 + (a1 - a0) * k as f32 / N as f32).to_radians();
        pts.push(c + r * vec2(a.cos(), a.sin()));
    }
}

/// The sheet's outline, running up round the chosen tab. (Never a step back,
/// be it half a pixel: the line would grow a spike there.)
fn outline(sheet: Rect, tab: Option<Rect>) -> Vec<Pos2> {
    let (l, top, r, b) = (sheet.left(), sheet.top(), sheet.right(), sheet.bottom());
    let mut p = Vec::new();
    arc(&mut p, Pos2::new(l + SHEET_R, top + SHEET_R), SHEET_R, 180.0, 270.0);
    if let Some(tb) = tab {
        let (a, z, y) = (tb.left().max(l + SHEET_R + FILLET), tb.right().min(r - SHEET_R - FILLET), tb.top());
        arc(&mut p, Pos2::new(a - FILLET, top - FILLET), FILLET, 90.0, 0.0);
        arc(&mut p, Pos2::new(a + TAB_R, y + TAB_R), TAB_R, 180.0, 270.0);
        arc(&mut p, Pos2::new(z - TAB_R, y + TAB_R), TAB_R, 270.0, 360.0);
        arc(&mut p, Pos2::new(z + FILLET, top - FILLET), FILLET, 180.0, 90.0);
    }
    arc(&mut p, Pos2::new(r - SHEET_R, top + SHEET_R), SHEET_R, 270.0, 360.0);
    arc(&mut p, Pos2::new(r - SHEET_R, b - SHEET_R), SHEET_R, 0.0, 90.0);
    arc(&mut p, Pos2::new(l + SHEET_R, b - SHEET_R), SHEET_R, 90.0, 180.0);
    // (Where one curve goes right into another.)
    p.dedup_by(|a, b| a.distance(*b) < 0.01);
    p
}

/// A tab's curved foot: the bit between the curve and the corner.
fn foot(p: &egui::Painter, corner: Pos2, at: Pos2, a0: f32, a1: f32, color: Color32) {
    let mut pts = Vec::new();
    arc(&mut pts, at, FILLET, a0, a1);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(corner, color);
    for q in &pts {
        mesh.colored_vertex(*q, color);
    }
    for k in 0..pts.len() as u32 - 1 {
        mesh.add_triangle(0, k + 1, k + 2);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// The sheet, and the chosen tab growing out of it.
pub fn sheet(p: &egui::Painter, sheet: Rect, tab: Option<Rect>, fill: Color32, edge: Color32) {
    // (On whole pixels, the line along their middles: or it's drawn over two,
    // paler and thicker.)
    let px = p.pixels_per_point();
    let snap = |v: f32| (v * px).round() / px;
    let snapped = |r: Rect| Rect::from_min_max(Pos2::new(snap(r.min.x), snap(r.min.y)), Pos2::new(snap(r.max.x), snap(r.max.y)));
    let wide = px.round().max(1.0) / px;
    let sheet = snapped(sheet);
    let line = sheet.shrink(wide / 2.0);
    let tab = tab.map(|r| snapped(Rect::from_min_max(r.min, Pos2::new(r.max.x, sheet.top()))));
    p.rect_filled(sheet, SHEET_R, fill);
    let tab = tab.map(|tb| {
        p.rect_filled(Rect::from_min_max(tb.min, Pos2::new(tb.right(), sheet.top() + 1.0)), egui::CornerRadius { nw: TAB_R as u8, ne: TAB_R as u8, sw: 0, se: 0 }, fill);
        let (a, z, top) = (tb.left() + wide / 2.0, tb.right() - wide / 2.0, line.top());
        foot(p, Pos2::new(a, top), Pos2::new(a - FILLET, top - FILLET), 90.0, 0.0, fill);
        foot(p, Pos2::new(z, top), Pos2::new(z + FILLET, top - FILLET), 180.0, 90.0, fill);
        Rect::from_min_max(Pos2::new(a, tb.top() + wide / 2.0), Pos2::new(z, top))
    });
    // (Twice, so the thin rounded corners hold the colour.)
    for _ in 0..2 {
        p.add(egui::Shape::closed_line(outline(line, tab), Stroke::new(wide, edge)));
    }
}

/// Rows stacked into one shape: its outer corners rounded, and where a
/// row sticks out past the next, the inner corner filled round too.
pub fn rounded_rows(rows: &[Rect], radius: f32, color: Color32) -> egui::Mesh {
    use std::f32::consts::FRAC_PI_2;
    const STEPS: usize = 6;
    let mut mesh = egui::Mesh::default();
    // A fan from `c` through `pts`.
    let fan = |mesh: &mut egui::Mesh, c: Pos2, pts: &[Pos2], closed: bool| {
        let i0 = mesh.vertices.len() as u32;
        mesh.colored_vertex(c, color);
        for p in pts {
            mesh.colored_vertex(*p, color);
        }
        let n = pts.len() as u32;
        for k in 0..n {
            if k + 1 == n && !closed {
                break;
            }
            mesh.add_triangle(i0, i0 + 1 + k, i0 + 1 + (k + 1) % n);
        }
    };
    // Touching and overlapping: the same shape.
    let joined = |a: &Rect, b: &Rect| (a.bottom() - b.top()).abs() < 1.0 && a.right() > b.left() + 0.5 && a.left() < b.right() - 0.5;
    for (i, r) in rows.iter().enumerate() {
        let up = i.checked_sub(1).map(|j| rows[j]).filter(|u| joined(u, r));
        let down = rows.get(i + 1).copied().filter(|d| joined(r, d));
        let h = r.height();
        let lim = |d: f32| radius.min(h / 2.0).min(r.width() / 2.0).min(d / 2.0);
        // Outer radius of a corner, given the neighbour's edge there
        // (None: no neighbour) and on which side being further out rounds it.
        let outer = |n: Option<f32>, mine: f32, out_is_less: bool| match n {
            None => lim(f32::INFINITY),
            Some(x) if (out_is_less && x > mine + 0.5) || (!out_is_less && x < mine - 0.5) => lim((x - mine).abs()),
            _ => 0.0,
        };
        let nw = outer(up.map(|u| u.left()), r.left(), true);
        let ne = outer(up.map(|u| u.right()), r.right(), false);
        let sw = outer(down.map(|d| d.left()), r.left(), true);
        let se = outer(down.map(|d| d.right()), r.right(), false);
        // The row: a convex outline, clockwise.
        let mut pts: Vec<Pos2> = Vec::new();
        let mut corner = |c: Pos2, ix: f32, iy: f32, rr: f32, rev: bool| {
            if rr <= 0.1 {
                pts.push(c);
                return;
            }
            let center = c + vec2(ix * rr, iy * rr);
            let mut arc: Vec<Pos2> = (0..=STEPS)
                .map(|k| {
                    let f = k as f32 / STEPS as f32 * FRAC_PI_2;
                    center + vec2(-ix * f.cos(), -iy * f.sin()) * rr
                })
                .collect();
            if rev {
                arc.reverse();
            }
            pts.extend(arc);
        };
        corner(r.left_top(), 1.0, 1.0, nw, false);
        corner(r.right_top(), -1.0, 1.0, ne, true);
        corner(r.right_bottom(), -1.0, -1.0, se, false);
        corner(r.left_bottom(), 1.0, -1.0, sw, true);
        fan(&mut mesh, r.center(), &pts, true);
        // Inner corners: where the neighbour sticks out past this row, the
        // angle between them filled round.
        let mut inner = |c: Pos2, dx: f32, dy: f32, d: f32| {
            let rr = lim(d);
            if rr <= 0.1 {
                return;
            }
            let center = c + vec2(dx * rr, dy * rr);
            let arc: Vec<Pos2> = (0..=STEPS)
                .map(|k| {
                    let f = k as f32 / STEPS as f32 * FRAC_PI_2;
                    center + vec2(-dx * f.sin(), -dy * f.cos()) * rr
                })
                .collect();
            fan(&mut mesh, c, &arc, false);
        };
        if let Some(u) = up {
            if u.left() < r.left() - 0.5 {
                inner(r.left_top(), -1.0, 1.0, r.left() - u.left());
            }
            if u.right() > r.right() + 0.5 {
                inner(r.right_top(), 1.0, 1.0, u.right() - r.right());
            }
        }
        if let Some(d) = down {
            if d.left() < r.left() - 0.5 {
                inner(r.left_bottom(), -1.0, -1.0, r.left() - d.left());
            }
            if d.right() > r.right() + 0.5 {
                inner(r.right_bottom(), 1.0, -1.0, d.right() - r.right());
            }
        }
    }
    mesh
}

/// How wide each may be at most for all to fit (None: as they are).
pub fn cap(wide: &[f32], room: f32, least: f32) -> Option<f32> {
    if wide.iter().sum::<f32>() <= room {
        return None;
    }
    let (mut a, mut b) = (least, wide.iter().copied().fold(least, f32::max));
    for _ in 0..20 {
        let m = (a + b) / 2.0;
        if wide.iter().map(|w| w.min(m)).sum::<f32>() <= room { a = m } else { b = m }
    }
    Some(a)
}

pub fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat { font_id: font, color, ..Default::default() });
    job.wrap = egui::text::TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.painter().layout_job(job)
}

/// A square button of the icons' row; `on`: shown pressed.
pub fn icon(ui: &mut Ui, ic: Ic, on: bool, tip: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(ICON), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    let v = ui.visuals();
    let fill = if on {
        v.selection.bg_fill.gamma_multiply(if v.dark_mode { 0.55 } else { 0.8 })
    } else if r.hovered() || r.has_focus() {
        v.widgets.hovered.weak_bg_fill
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    icons::paint(ui, rect, ic, 17.0, if on || r.hovered() { v.strong_text_color() } else { v.text_color() });
    r.on_hover_text(crate::os::keys(tip))
}

/// The side panel's own button: a window with its left strip, filled while
/// the panel's out.
pub fn side_button(ui: &mut Ui, out: bool, tip: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(ICON), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tip));
    let v = ui.visuals();
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, RADIUS, v.widgets.hovered.weak_bg_fill);
    }
    let color = if resp.hovered() { v.strong_text_color() } else { v.text_color() };
    let fr = Rect::from_center_size(r.center(), vec2(16.0, 13.0));
    let strip = Rect::from_min_max(fr.min, Pos2::new(fr.left() + 5.5, fr.bottom()));
    if out {
        ui.painter().rect_filled(strip, egui::CornerRadius { nw: 2, sw: 2, ne: 0, se: 0 }, color.gamma_multiply(0.55));
    }
    ui.painter().rect_stroke(fr, 2.0, Stroke::new(1.4, color), egui::StrokeKind::Middle);
    ui.painter().vline(strip.right(), fr.y_range(), Stroke::new(1.4, color));
    resp.on_hover_text(crate::os::keys(tip))
}

/// A button in its own colour; without a name, the icon only.
pub fn tinted(ic: Ic, name: Option<&str>, col: Color32) -> egui::Button<'static> {
    let img = icons::image(ic, 15.0, col);
    let b = match name {
        Some(n) => egui::Button::image_and_text(img, RichText::new(n.to_string())),
        None => egui::Button::image(img),
    };
    b.fill(col.gamma_multiply(0.16)).stroke(Stroke::new(1.0, col.gamma_multiply(0.55)))
}

/// Several of them in a row, named where there's room: which was clicked.
pub fn buttons(ui: &mut Ui, all: &[(Ic, &'static str, Color32, &str, bool)], narrow: bool) -> Option<usize> {
    let mut hit = None;
    for (i, (ic, name, col, tip, on)) in all.iter().enumerate() {
        let r = ui.add_enabled(*on, tinted(*ic, (!narrow).then_some(name), *col));
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, *on, *name));
        let tip = if tip.is_empty() { name.to_string() } else if narrow { format!("{name}   {tip}") } else { tip.to_string() };
        if r.on_hover_text(crate::os::keys(&tip)).clicked() {
            hit = Some(i);
        }
    }
    hit
}

/// A square to tick in the middle of `rect`; None: partly.
pub fn tick(ui: &mut Ui, rect: Rect, id: egui::Id, on: Option<bool>, name: &str) -> Response {
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on == Some(true), name));
    let v = ui.visuals();
    let sq = Rect::from_center_size(rect.center().round(), Vec2::splat(14.0));
    let hot = r.hovered() || r.has_focus();
    if on == Some(false) {
        ui.painter().rect(sq, 3.0, v.extreme_bg_color, Stroke::new(1.0, if hot { v.strong_text_color() } else { v.weak_text_color().gamma_multiply(0.8) }), egui::StrokeKind::Inside);
    } else {
        ui.painter().rect_filled(sq, 3.0, if hot { GREEN } else { GREEN.gamma_multiply(0.85) });
        let c = sq.center();
        let line = if on.is_none() { vec![c + vec2(-3.5, 0.0), c + vec2(3.5, 0.0)] } else { vec![c + vec2(-3.6, 0.2), c + vec2(-1.0, 2.9), c + vec2(3.8, -2.8)] };
        ui.painter().add(egui::Shape::line(line, Stroke::new(1.8, Color32::WHITE)));
    }
    r
}

/// What became of a test, as a sign: a triangle for one that hasn't been run.
pub fn state(p: &egui::Painter, at: Pos2, size: f32, st: Option<St>, weak: Color32, time: f64) {
    let r = size / 2.0;
    let line = |v: &[(f32, f32)], col: Color32| p.add(egui::Shape::line(v.iter().map(|(x, y)| at + vec2(x * r, y * r)).collect(), Stroke::new((size * 0.14).max(1.5), col)));
    match st {
        None => {
            let v = [(-0.5, -0.75), (0.8, 0.0), (-0.5, 0.75)].map(|(x, y)| at + vec2(x * r, y * r)).to_vec();
            p.add(egui::Shape::convex_polygon(v, GREEN.gamma_multiply(0.9), Stroke::NONE));
        }
        Some(St::Ok) => _ = line(&[(-0.75, 0.05), (-0.2, 0.6), (0.8, -0.6)], GREEN),
        Some(St::Fail | St::Error) => {
            line(&[(-0.6, -0.6), (0.6, 0.6)], RED);
            line(&[(-0.6, 0.6), (0.6, -0.6)], RED);
        }
        Some(St::Skip) => _ = line(&[(-0.6, 0.0), (0.6, 0.0)], weak),
        Some(St::Wait) => _ = p.circle_stroke(at, r * 0.6, Stroke::new(1.2, weak)),
        Some(St::Run) => {
            let from = (time * 6.0) as f32;
            let v = (0..=12).map(|i| from + i as f32 * 0.35).map(|a| at + vec2(a.cos(), a.sin()) * r * 0.7).collect();
            p.add(egui::Shape::line(v, Stroke::new(1.6, BLUE)));
            p.ctx().request_repaint();
        }
    }
}

/// A tab's ✕ on a round ground under the pointer; a dot for `changed`.
pub fn cross(ui: &mut Ui, changed: Option<Color32>) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t("Закрыть", "Close")));
    let v = ui.visuals();
    if r.hovered() {
        ui.painter().circle_filled(rect.center(), 8.5, v.widgets.hovered.weak_bg_fill);
    } else if let Some(col) = changed {
        ui.painter().circle_filled(rect.center(), 4.0, col);
        return r;
    }
    let s = Stroke::new(1.15, if r.hovered() { v.strong_text_color() } else { v.weak_text_color() });
    let (m, k) = (rect.center(), 3.6);
    ui.painter().line_segment([m + vec2(-k, -k), m + vec2(k, k)], s);
    ui.painter().line_segment([m + vec2(-k, k), m + vec2(k, -k)], s);
    r
}

/// A ">", turned down by `t` (0…1).
pub fn chevron(p: &egui::Painter, at: Pos2, size: f32, t: f32, color: Color32) {
    let (w, h) = (size * 0.3, size * 0.5);
    let a = t * std::f32::consts::FRAC_PI_2;
    let rot = |v: Vec2| at + vec2(v.x * a.cos() - v.y * a.sin(), v.x * a.sin() + v.y * a.cos());
    p.add(egui::Shape::line(vec![rot(vec2(-w, -h)), rot(vec2(w, 0.0)), rot(vec2(-w, h))], Stroke::new(1.4, color)));
}

/// A tab being dragged, half see-through, under the pointer.
pub fn ghost(ctx: &egui::Context, rect: Rect, title: &str, color: Color32) {
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tab-ghost")));
    let v = ctx.global_style().visuals.clone();
    p.rect_filled(rect, TAB_R, v.panel_fill.gamma_multiply(0.92));
    p.rect_filled(rect, TAB_R, color.gamma_multiply(0.22));
    p.rect_stroke(rect, TAB_R, Stroke::new(1.0, color), egui::StrokeKind::Inside);
    let g = p.layout_no_wrap(title.to_string(), FontId::proportional(13.5), v.strong_text_color());
    p.with_clip_rect(rect).galley(Pos2::new(rect.left() + 10.0, rect.center().y - g.size().y / 2.0), g, v.strong_text_color());
}

/// Panels inside the sheet: no line at their edges, not even under the
/// pointer (egui takes it from the parent's strokes).
pub fn without_lines<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui, std::sync::Arc<egui::Style>) -> R) -> R {
    let own = ui.style().clone();
    let w = &mut ui.style_mut().visuals.widgets;
    w.hovered.fg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::NONE;
    w.noninteractive.bg_stroke = Stroke::NONE;
    let r = f(ui, own.clone());
    ui.set_style(own);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_has_no_spikes() {
        let sheet = Rect::from_min_max(Pos2::new(270.5, 38.5), Pos2::new(1193.5, 727.5));
        for left in [280.0, 284.0, 284.5, 285.0, 400.3] {
            for right in [500.0, 1179.5, 1185.0] {
                let p = outline(sheet, Some(Rect::from_min_max(Pos2::new(left, 6.5), Pos2::new(right, 38.5))));
                for k in 0..p.len() {
                    let (a, b, c) = (p[k], p[(k + 1) % p.len()], p[(k + 2) % p.len()]);
                    assert!((b - a).normalized().dot((c - b).normalized()) > 0.5, "{left} {right}: {a} {b} {c}");
                }
            }
        }
    }

    #[test]
    fn widths_fit() {
        assert_eq!(super::cap(&[50.0, 60.0], 120.0, 20.0), None);
        let k = super::cap(&[50.0, 200.0, 300.0], 250.0, 20.0).unwrap();
        assert!((k - 100.0).abs() < 0.1, "{k}");
    }
}
