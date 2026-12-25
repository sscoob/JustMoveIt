use crate::archive::ArchiveMonthStat;
use crate::model::format_bytes;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Mesh,
    Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
};
use std::path::PathBuf;

/// Font family name registered for real Windows `Segoe UI Semibold` (`seguisb.ttf`).
pub const SEMIBOLD_FAMILY: &str = "semibold";

/// Returns `RichText` styled with real `Segoe UI Semibold` (instead of faux-bold regular).
pub fn semibold(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text)
        .font(FontId::new(size, FontFamily::Name(SEMIBOLD_FAMILY.into())))
        .color(color)
}

/// Returns optically balanced monospace `RichText` (`CascadiaMono` scaled `-0.5pt` to match Segoe UI x-height).
pub fn mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text)
        .font(FontId::monospace((size - 0.5).max(9.5)))
        .color(color)
}

/// Swiss Monochrome Utility palette — calm matte surfaces, crisp 1px hairlines,
/// and ONE refined accent color (Swiss Cobalt) used strictly for primary actions,
/// active indicators, and live progress.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color32,
    pub sidebar: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub well: Color32,
    pub border: Color32,
    pub border_hi: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub dim: Color32,
    /// Single restrained accent color (Swiss Cobalt).
    pub accent: Color32,
    pub accent_ink: Color32,
    pub accent_soft: Color32,
    /// Secondary chart/warning tone (videos / warnings).
    pub caution: Color32,
    pub caution_soft: Color32,
    /// Destructive / error tone.
    pub danger: Color32,
    pub danger_soft: Color32,
    /// Muted silver/slate for 3rd data series (files).
    pub neutral_series: Color32,
}

impl Palette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas: Color32::from_rgb(14, 15, 18),        // #0E0F12
                sidebar: Color32::from_rgb(18, 19, 23),       // #121317
                surface: Color32::from_rgb(22, 24, 29),       // #16181D
                surface_hover: Color32::from_rgb(31, 34, 41), // #1F2229
                well: Color32::from_rgb(28, 30, 36),          // #1C1E24
                border: Color32::from_rgb(38, 41, 50),        // #262932
                border_hi: Color32::from_rgb(56, 61, 74),     // #383D4A
                ink: Color32::from_rgb(243, 244, 246),        // #F3F4F6
                muted: Color32::from_rgb(156, 161, 174),      // #9CA1AE
                dim: Color32::from_rgb(107, 113, 128),        // #6B7180
                accent: Color32::from_rgb(59, 130, 246),      // #3B82F6 Swiss Cobalt
                accent_ink: Color32::WHITE,
                accent_soft: Color32::from_rgba_unmultiplied(59, 130, 246, 30),
                caution: Color32::from_rgb(234, 154, 62),
                caution_soft: Color32::from_rgba_unmultiplied(234, 154, 62, 26),
                danger: Color32::from_rgb(239, 83, 80),
                danger_soft: Color32::from_rgba_unmultiplied(239, 83, 80, 24),
                neutral_series: Color32::from_rgb(138, 146, 162),
            }
        } else {
            Self {
                dark: false,
                canvas: Color32::from_rgb(246, 246, 244),        // #F6F6F4 warm paper
                sidebar: Color32::from_rgb(237, 237, 233),       // #EDEDE9
                surface: Color32::from_rgb(255, 255, 255),       // #FFFFFF
                surface_hover: Color32::from_rgb(241, 241, 237), // #F1F1ED
                well: Color32::from_rgb(232, 232, 227),          // #E8E8E3
                border: Color32::from_rgb(220, 220, 214),        // #DCDCD6
                border_hi: Color32::from_rgb(190, 190, 182),     // #BEBEB6
                ink: Color32::from_rgb(17, 18, 20),              // #111214
                muted: Color32::from_rgb(85, 90, 102),           // #555A66
                dim: Color32::from_rgb(122, 127, 138),           // #7A7F8A
                accent: Color32::from_rgb(37, 99, 235),          // #2563EB Swiss Cobalt
                accent_ink: Color32::WHITE,
                accent_soft: Color32::from_rgba_unmultiplied(37, 99, 235, 22),
                caution: Color32::from_rgb(186, 98, 12),
                caution_soft: Color32::from_rgba_unmultiplied(186, 98, 12, 20),
                danger: Color32::from_rgb(211, 47, 47),
                danger_soft: Color32::from_rgba_unmultiplied(211, 47, 47, 18),
                neutral_series: Color32::from_rgb(107, 114, 128),
            }
        }
    }
}

/// Crisp 1.5px vector icon set drawn directly with `egui::Painter` on a normalized 24×24 grid.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Phone,
    Wifi,
    Folder,
    Activity,
    Settings,
    Sun,
    Moon,
    Check,
    Warning,
    Stop,
    ChevronRight,
    ChevronDown,
}

/// Draws a crisp 1.5px vector icon centered inside `rect`.
pub fn paint_icon_in(p: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height()) / 24.0;
    let ox = rect.center().x - 12.0 * s;
    let oy = rect.center().y - 12.0 * s;
    let pt = |x: f32, y: f32| Pos2::new(ox + x * s, oy + y * s);
    let sw = (1.6 * s).clamp(1.2, 2.2);
    let st = Stroke::new(sw, color);

    match icon {
        Icon::Phone => {
            let body = Rect::from_min_max(pt(6.5, 2.5), pt(17.5, 21.5));
            p.rect_stroke(
                body,
                CornerRadius::same((2.6 * s).round() as u8),
                st,
                StrokeKind::Middle,
            );
            p.line_segment([pt(10.0, 5.2), pt(14.0, 5.2)], st);
            p.circle_filled(pt(12.0, 18.7), (1.0 * s).max(0.9), color);
        }
        Icon::Wifi => {
            let center = pt(12.0, 18.5);
            for rad in [4.2_f32, 7.8, 11.4] {
                let mut pts = Vec::with_capacity(13);
                for i in 0..=12 {
                    let deg = -135.0_f32 + (i as f32) * (90.0 / 12.0);
                    let a = deg.to_radians();
                    pts.push(Pos2::new(
                        center.x + rad * s * a.cos(),
                        center.y + rad * s * a.sin(),
                    ));
                }
                p.add(Shape::line(pts, st));
            }
            p.circle_filled(center, (1.35 * s).max(1.2), color);
        }
        Icon::Folder => {
            let outline = vec![
                pt(3.0, 6.0),
                pt(9.5, 6.0),
                pt(11.5, 8.2),
                pt(21.0, 8.2),
                pt(21.0, 19.0),
                pt(3.0, 19.0),
                pt(3.0, 6.0),
            ];
            p.add(Shape::line(outline, st));
            p.line_segment([pt(7.0, 12.6), pt(14.5, 12.6)], st);
            p.line_segment([pt(7.0, 15.6), pt(12.0, 15.6)], st);
        }
        Icon::Activity => {
            p.line_segment([pt(3.5, 19.5), pt(20.5, 19.5)], st);
            let bars = [(6.5, 13.5), (12.0, 7.0), (17.5, 10.5)];
            for (bx, top_y) in bars {
                p.line_segment([pt(bx, 19.5), pt(bx, top_y)], Stroke::new(sw * 1.45, color));
            }
        }
        Icon::Settings => {
            let c = pt(12.0, 12.0);
            p.circle_stroke(c, 5.4 * s, st);
            p.circle_stroke(c, 2.0 * s, st);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                let p0 = Pos2::new(c.x + 5.6 * s * a.cos(), c.y + 5.6 * s * a.sin());
                let p1 = Pos2::new(c.x + 8.6 * s * a.cos(), c.y + 8.6 * s * a.sin());
                p.line_segment([p0, p1], st);
            }
        }
        Icon::Sun => {
            let c = pt(12.0, 12.0);
            p.circle_stroke(c, 4.2 * s, st);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                let p0 = Pos2::new(c.x + 6.8 * s * a.cos(), c.y + 6.8 * s * a.sin());
                let p1 = Pos2::new(c.x + 9.2 * s * a.cos(), c.y + 9.2 * s * a.sin());
                p.line_segment([p0, p1], st);
            }
        }
        Icon::Moon => {
            let mut pts = Vec::with_capacity(28);
            let c = pt(12.2, 12.0);
            for i in 0..=16 {
                let deg = 35.0_f32 + (i as f32) * (250.0 / 16.0);
                let a = deg.to_radians();
                pts.push(Pos2::new(
                    c.x + 7.2 * s * a.cos(),
                    c.y + 7.2 * s * a.sin(),
                ));
            }
            let c2 = pt(15.2, 9.8);
            for i in (0..=10).rev() {
                let deg = 95.0_f32 + (i as f32) * (155.0 / 10.0);
                let a = deg.to_radians();
                pts.push(Pos2::new(
                    c2.x + 5.4 * s * a.cos(),
                    c2.y + 5.4 * s * a.sin(),
                ));
            }
            if let Some(&first) = pts.first() {
                pts.push(first);
            }
            p.add(Shape::line(pts, st));
        }
        Icon::Check => {
            p.add(Shape::line(
                vec![pt(5.0, 12.5), pt(10.0, 17.2), pt(19.0, 7.0)],
                st,
            ));
        }
        Icon::Warning => {
            let tri = vec![
                pt(12.0, 3.8),
                pt(20.6, 19.2),
                pt(3.4, 19.2),
                pt(12.0, 3.8),
            ];
            p.add(Shape::line(tri, st));
            p.line_segment([pt(12.0, 9.5), pt(12.0, 14.0)], st);
            p.circle_filled(pt(12.0, 16.8), (1.05 * s).max(1.0), color);
        }
        Icon::Stop => {
            let sq = Rect::from_min_max(pt(5.5, 5.5), pt(18.5, 18.5));
            p.rect_stroke(
                sq,
                CornerRadius::same((2.5 * s).round() as u8),
                st,
                StrokeKind::Middle,
            );
            let inner = Rect::from_min_max(pt(9.2, 9.2), pt(14.8, 14.8));
            p.rect_filled(inner, CornerRadius::same(1), color);
        }
        Icon::ChevronRight => {
            p.add(Shape::line(
                vec![pt(9.2, 6.2), pt(15.2, 12.0), pt(9.2, 17.8)],
                st,
            ));
        }
        Icon::ChevronDown => {
            p.add(Shape::line(
                vec![pt(6.2, 9.2), pt(12.0, 15.2), pt(17.8, 9.2)],
                st,
            ));
        }
    }
}

pub fn paint_icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_icon_in(ui.painter(), rect, icon, color);
}

/// Primary elevated surface container (One Surface Rule: NEVER nest `surface_panel` inside `surface_panel`).
pub fn surface_panel(pal: &Palette) -> Frame {
    Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(18, 14))
}

/// Clean 1px horizontal divider inside a surface.
pub fn hairline_divider(ui: &mut Ui, pal: &Palette) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().hline(
        rect.min.x..=rect.max.x,
        rect.center().y,
        Stroke::new(1.0_f32, pal.border),
    );
}

/// Calm status dot.
pub fn paint_status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.6, color);
}

/// Clean quiet pill tag (subtle monochrome or single semantic tint).
pub fn pill_tag(ui: &mut Ui, text: &str, color: Color32, pal: &Palette) {
    let bg = pal
        .surface
        .lerp_to_gamma(color, if pal.dark { 0.14 } else { 0.08 });
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(11.0), color);
    let pad = Vec2::new(8.0, 2.5);
    let size = galley.size() + pad * 2.0;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), bg);
    p.galley(rect.min + pad, galley, color);
}

/// Subtle inline metric column.
pub fn stat_column(
    ui: &mut Ui,
    label: &str,
    value: &str,
    sub: Option<&str>,
    value_color: Option<Color32>,
    pal: &Palette,
) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).size(12.0).color(pal.muted));
        ui.add_space(2.0);
        ui.label(mono(value, 22.0, value_color.unwrap_or(pal.ink)).strong());
        if let Some(s) = sub {
            ui.add_space(1.0);
            ui.label(RichText::new(s).size(11.5).color(pal.dim));
        }
    });
}

/// Responsive 3-metric strip with crisp 1px vertical hairlines on desktop (`>= 560px`)
/// and clean stacked layout on narrow viewports.
pub fn stat_strip_3(
    ui: &mut Ui,
    items: [(&str, &str, Option<&str>, Option<Color32>); 3],
    pal: &Palette,
) {
    if ui.available_width() < 560.0 {
        for (idx, (label, value, sub, col)) in items.into_iter().enumerate() {
            if idx > 0 {
                ui.add_space(8.0);
                hairline_divider(ui, pal);
                ui.add_space(8.0);
            }
            stat_column(ui, label, value, sub, col, pal);
        }
        return;
    }

    let mut col_rects = [Rect::NOTHING; 3];
    ui.columns(3, |cols| {
        for (idx, (label, value, sub, col)) in items.into_iter().enumerate() {
            if idx > 0 {
                cols[idx].horizontal(|ui| {
                    ui.add_space(12.0);
                    stat_column(ui, label, value, sub, col, pal);
                });
            } else {
                stat_column(&mut cols[idx], label, value, sub, col, pal);
            }
            col_rects[idx] = cols[idx].min_rect();
        }
    });
    let top = col_rects.iter().map(|r| r.min.y).fold(f32::INFINITY, f32::min);
    let bot = col_rects.iter().map(|r| r.max.y).fold(f32::NEG_INFINITY, f32::max);
    if top.is_finite() && bot > top + 4.0 {
        for sep_idx in [1usize, 2] {
            let x = col_rects[sep_idx].min.x + 2.0;
            ui.painter()
                .vline(x, (top + 2.0)..=(bot - 2.0), Stroke::new(1.0_f32, pal.border));
        }
    }
}

/// Geometric Standby emblem: crisp hairline iPhone outline + subtle USB-C arrow glyph.
pub fn paint_standby_emblem(ui: &mut Ui, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(64.0, 64.0), Sense::hover());
    let p = ui.painter();
    let c = rect.center();

    p.circle_filled(c, 30.0, pal.well);
    p.circle_stroke(c, 30.0, Stroke::new(1.0_f32, pal.border));

    let phone = Rect::from_center_size(Pos2::new(c.x - 6.0, c.y), Vec2::new(20.0, 34.0));
    p.rect_stroke(
        phone,
        CornerRadius::same(4),
        Stroke::new(1.7_f32, pal.ink),
        StrokeKind::Middle,
    );
    p.line_segment(
        [
            Pos2::new(phone.center().x - 3.0, phone.min.y + 4.5),
            Pos2::new(phone.center().x + 3.0, phone.min.y + 4.5),
        ],
        Stroke::new(1.5_f32, pal.muted),
    );
    p.circle_filled(Pos2::new(phone.center().x, phone.max.y - 4.0), 1.2, pal.muted);

    let ay = c.y;
    let ax0 = c.x + 8.0;
    let ax1 = c.x + 19.0;
    let st = Stroke::new(2.0_f32, pal.accent);
    p.line_segment([Pos2::new(ax0, ay), Pos2::new(ax1, ay)], st);
    p.add(Shape::line(
        vec![
            Pos2::new(ax1 - 4.5, ay - 4.5),
            Pos2::new(ax1, ay),
            Pos2::new(ax1 - 4.5, ay + 4.5),
        ],
        st,
    ));
}

/// Geometric Drop-Folder emblem for empty Organize PC state.
pub fn paint_drop_folder_emblem(ui: &mut Ui, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(56.0, 56.0), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(c, 26.0, pal.well);
    p.circle_stroke(c, 26.0, Stroke::new(1.0_f32, pal.border));
    paint_icon_in(
        p,
        Rect::from_center_size(c, Vec2::splat(26.0)),
        Icon::Folder,
        pal.accent,
    );
}

/// Crisp progress bar (slim 8px capsule track with single calm Swiss Cobalt fill).
#[allow(clippy::too_many_arguments)]
pub fn paint_progress_bar(
    ui: &mut Ui,
    fraction: Option<f32>,
    accent: Color32,
    pal: &Palette,
    left_label: Option<&str>,
    right_label: Option<&str>,
) {
    let w = ui.available_width().max(1.0);
    if left_label.is_some() || right_label.is_some() {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(right) = right_label {
                    ui.label(mono(right, 11.5, pal.ink).strong());
                }
                if let Some(left) = left_label {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(left).size(12.0).color(pal.muted))
                                .truncate(),
                        );
                    });
                }
            });
        });
        ui.add_space(4.0);
    }

    let track_h = 8.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, track_h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let cr = CornerRadius::same(4);
    p.rect_filled(rect, cr, pal.well);

    let fill_rect = match fraction {
        Some(f) => {
            let fw = (rect.width() * f.clamp(0.0, 1.0)).max(if f > 0.0 { 6.0 } else { 0.0 });
            Rect::from_min_size(rect.min, Vec2::new(fw.min(rect.width()), rect.height()))
        }
        None => {
            let t = ui.input(|i| i.time) as f32;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
            let seg_w = (rect.width() * 0.26).min(140.0);
            let travel = (rect.width() - seg_w).max(1.0);
            let phase = (t * 0.9).sin() * 0.5 + 0.5;
            Rect::from_min_size(
                Pos2::new(rect.min.x + travel * phase, rect.min.y),
                Vec2::new(seg_w, rect.height()),
            )
        }
    };

    if fill_rect.width() > 1.0 {
        p.rect_filled(fill_rect, cr, accent);
    }
}

/// Refined segmented iPhone Storage bar with strictly proportional Before -> After reclaim projection
/// and flat inner seam (zero rounded-corner notch, zero artificial inflation of tiny slivers).
pub fn paint_storage_reclaim_bar(
    ui: &mut Ui,
    total_bytes: u64,
    free_bytes: u64,
    reclaim_bytes: u64,
    pal: &Palette,
) {
    if total_bytes == 0 {
        return;
    }
    let used = total_bytes.saturating_sub(free_bytes);
    let reclaim = reclaim_bytes.min(used);
    let after_used = used.saturating_sub(reclaim);
    let after_free = free_bytes.saturating_add(reclaim).min(total_bytes);

    let used_ratio = (used as f32 / total_bytes as f32).clamp(0.0, 1.0);
    let after_ratio = (after_used as f32 / total_bytes as f32).clamp(0.0, 1.0);

    let used_col = if after_ratio > 0.94 {
        pal.danger
    } else if after_ratio > 0.88 {
        pal.caution
    } else if pal.dark {
        Color32::from_rgb(122, 129, 144)
    } else {
        Color32::from_rgb(104, 110, 124)
    };

    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if reclaim > 0 {
                ui.label(mono(format!("+{}", format_bytes(reclaim)), 11.5, pal.accent).strong());
                ui.label(mono(
                    format!("{} → {} free", format_bytes(free_bytes), format_bytes(after_free)),
                    11.5,
                    pal.ink,
                ));
            } else {
                ui.label(mono(format!("{} free", format_bytes(free_bytes)), 11.5, pal.ink).strong());
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(mono(
                        format!("{} / {}", format_bytes(used), format_bytes(total_bytes)),
                        11.5,
                        pal.muted,
                    ))
                    .truncate(),
                );
            });
        });
    });

    ui.add_space(4.0);
    let w = ui.available_width().max(1.0);
    let track_h = 10.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, track_h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let cr_all = CornerRadius::same(5);
    p.rect_filled(rect, cr_all, pal.well);

    let remain_w = rect.width() * after_ratio;
    let used_x = rect.min.x + rect.width() * used_ratio;
    let remain_x = rect.min.x + remain_w;
    let has_reclaim = reclaim > 0 && used_x > rect.min.x + 1.0;

    if remain_w > 1.0 {
        let cr_left = if has_reclaim {
            CornerRadius {
                nw: 5,
                sw: 5,
                ne: 0,
                se: 0,
            }
        } else {
            cr_all
        };
        p.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(remain_w, rect.height())),
            cr_left,
            used_col,
        );
    }

    if has_reclaim {
        let true_reclaim_w = (used_x - remain_x).max(0.0);
        // Keep proportional; only if sub-2.5px draw a crisp 2.5px cobalt tick at the boundary (never inflate to 8px)
        let vis_w = true_reclaim_w.max(2.5);
        let vis_x0 = (used_x - vis_w).max(rect.min.x);
        let reclaim_rect = Rect::from_min_max(
            Pos2::new(vis_x0, rect.min.y),
            Pos2::new(used_x, rect.max.y),
        );
        let cr_reclaim = if remain_w > 1.0 {
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 5,
                se: 5,
            }
        } else {
            cr_all
        };
        p.rect_filled(reclaim_rect, cr_reclaim, pal.accent);

        if vis_w >= 6.0 {
            let clipped = p.with_clip_rect(reclaim_rect.shrink(0.5));
            let hatch_col = Color32::from_rgba_unmultiplied(255, 255, 255, 65);
            let mut hx = reclaim_rect.min.x - rect.height();
            while hx < reclaim_rect.max.x + rect.height() {
                clipped.line_segment(
                    [
                        Pos2::new(hx, reclaim_rect.max.y),
                        Pos2::new(hx + rect.height(), reclaim_rect.min.y),
                    ],
                    Stroke::new(1.1_f32, hatch_col),
                );
                hx += 5.5;
            }
        }

        if remain_w > 2.0 && vis_x0 > rect.min.x + 2.0 {
            p.line_segment(
                [Pos2::new(vis_x0, rect.min.y), Pos2::new(vis_x0, rect.max.y)],
                Stroke::new(1.5_f32, pal.surface),
            );
        }
    }

    if reclaim > 0 {
        resp.on_hover_text(format!(
            "After Move & Free Space:\nUsed: {} → {}\nFree: {} → {} (+{} freed)",
            format_bytes(used),
            format_bytes(after_used),
            format_bytes(free_bytes),
            format_bytes(after_free),
            format_bytes(reclaim)
        ));
    }
}

/// Sleek 6px segmented media proportion bar (Photos cobalt · Videos amber · Files neutral).
pub fn paint_media_mix_bar(
    ui: &mut Ui,
    photo_bytes: u64,
    video_bytes: u64,
    file_bytes: u64,
    max_width: f32,
    pal: &Palette,
) {
    let total = photo_bytes
        .saturating_add(video_bytes)
        .saturating_add(file_bytes);
    if total == 0 {
        return;
    }
    let w = ui.available_width().min(max_width).max(60.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 6.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(3), pal.well);

    let segments = [
        (photo_bytes, pal.accent),
        (video_bytes, pal.caution),
        (file_bytes, pal.neutral_series),
    ];

    let mut x = rect.min.x;
    for (bytes, col) in segments {
        if bytes == 0 {
            continue;
        }
        let seg_w = ((bytes as f32 / total as f32) * rect.width()).max(4.0);
        let x2 = (x + seg_w).min(rect.max.x);
        if x2 > x {
            p.rect_filled(
                Rect::from_min_max(Pos2::new(x, rect.min.y), Pos2::new(x2, rect.max.y)),
                CornerRadius::same(3),
                col,
            );
            x = (x2 + 2.0).min(rect.max.x);
        }
    }

    let mut tips = Vec::new();
    if photo_bytes > 0 {
        tips.push(format!("Photos: {}", format_bytes(photo_bytes)));
    }
    if video_bytes > 0 {
        tips.push(format!("Videos: {}", format_bytes(video_bytes)));
    }
    if file_bytes > 0 {
        tips.push(format!("Files: {}", format_bytes(file_bytes)));
    }
    resp.on_hover_text(tips.join("  ·  "));
}

/// Calm inline step indicator for active transfers (`Copy` -> `Verify SHA-256` -> `Free space` / `Move to archive`).
pub fn paint_stage_pipeline(
    ui: &mut Ui,
    stage: &str,
    move_mode: bool,
    is_pc: bool,
    pal: &Palette,
) {
    let active_idx = if stage.starts_with("Freeing") || stage == "Moving" {
        2
    } else if stage.starts_with("Verif") {
        1
    } else {
        0
    };
    let final_step = if is_pc {
        "Move to archive"
    } else {
        "Free space"
    };
    let steps: Vec<&str> = if move_mode {
        vec!["Copy", "Verify SHA-256", final_step]
    } else {
        vec!["Copy", "Verify SHA-256"]
    };

    ui.horizontal(|ui| {
        for (idx, label) in steps.iter().enumerate() {
            let is_active = idx == active_idx || (!move_mode && active_idx >= 1 && idx == 1);
            let is_done = idx < active_idx;
            let (bg, border, ink) = if is_active {
                (pal.accent_soft, pal.accent, pal.accent)
            } else if is_done {
                (pal.well, pal.border_hi, pal.ink)
            } else {
                (Color32::TRANSPARENT, pal.border, pal.dim)
            };

            let galley = ui
                .painter()
                .layout_no_wrap((*label).to_string(), FontId::proportional(11.5), ink);
            let lead = if is_done { 14.0 } else { 0.0 };
            let pad = Vec2::new(9.0, 3.5);
            let size =
                Vec2::new(galley.size().x + lead + pad.x * 2.0, galley.size().y + pad.y * 2.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(7), bg);
            p.rect_stroke(
                rect,
                CornerRadius::same(7),
                Stroke::new(1.0_f32, border),
                StrokeKind::Inside,
            );
            if is_done {
                let icon_rect = Rect::from_center_size(
                    Pos2::new(rect.min.x + pad.x + 5.0, rect.center().y),
                    Vec2::splat(11.0),
                );
                paint_icon_in(p, icon_rect, Icon::Check, pal.accent);
            }
            p.galley(
                Pos2::new(rect.min.x + pad.x + lead, rect.min.y + pad.y),
                galley,
                ink,
            );

            if idx + 1 < steps.len() {
                let (conn, _) = ui.allocate_exact_size(Vec2::new(14.0, 12.0), Sense::hover());
                ui.painter().line_segment(
                    [
                        Pos2::new(conn.min.x + 2.0, conn.center().y),
                        Pos2::new(conn.max.x - 2.0, conn.center().y),
                    ],
                    Stroke::new(1.0_f32, if is_done { pal.accent } else { pal.border_hi }),
                );
            }
        }
    });
}

/// Interactive Archive Storage Spectrum chart with contextual hover dimming,
/// flat-joined stacked bars (rounded top cap only), and 100% / 50% / 0 Y-axis labels.
pub fn paint_archive_spectrum_chart(
    ui: &mut Ui,
    months: &[ArchiveMonthStat],
    pal: &Palette,
) -> Option<PathBuf> {
    if months.is_empty() {
        return None;
    }

    let visible = if months.len() > 24 {
        &months[months.len() - 24..]
    } else {
        months
    };
    let max_bytes = visible
        .iter()
        .map(|m| m.total_bytes)
        .max()
        .unwrap_or(1)
        .max(1);

    let total_h = 164.0;
    let w = ui.available_width().max(120.0);
    let (outer, resp) = ui.allocate_exact_size(Vec2::new(w, total_h), Sense::click());
    if !ui.is_rect_visible(outer) {
        return None;
    }

    let p = ui.painter();
    let label_band_h = 22.0;
    let top_pad = 16.0;
    let left_pad = 54.0;
    let right_pad = 6.0;
    let plot = Rect::from_min_max(
        Pos2::new(outer.min.x + left_pad, outer.min.y + top_pad),
        Pos2::new(outer.max.x - right_pad, outer.max.y - label_band_h),
    );

    // 3 quiet horizontal hairlines + calibrated Y-axis labels (Peak, 50%, 0)
    for (frac, stroke_col, lbl) in [
        (0.0_f32, pal.border, format_bytes(max_bytes)),
        (0.5_f32, pal.border, format_bytes(max_bytes / 2)),
        (1.0_f32, pal.border_hi, "0".to_string()),
    ] {
        let y = plot.top() + plot.height() * frac;
        p.hline(plot.x_range(), y, Stroke::new(1.0_f32, stroke_col));
        let g = p.layout_no_wrap(lbl, FontId::monospace(9.5), pal.dim);
        p.galley(
            Pos2::new(
                (plot.left() - g.size().x - 8.0).max(outer.min.x),
                y - g.size().y * 0.5,
            ),
            g,
            pal.dim,
        );
    }

    let count = visible.len();
    let slot_w = plot.width() / (count as f32).max(1.0);
    let bar_w = (slot_w * 0.56).clamp(8.0, 28.0);
    let hover_pos = ui.input(|i| i.pointer.hover_pos());

    let mut hovered_idx: Option<usize> = None;
    if let Some(hp) = hover_pos {
        if outer.contains(hp) && hp.x >= plot.left() {
            for idx in 0..count {
                let cx = plot.left() + slot_w * (idx as f32 + 0.5);
                if (hp.x - cx).abs() <= slot_w * 0.5 {
                    hovered_idx = Some(idx);
                    break;
                }
            }
        }
    }

    let max_labels = (plot.width() / 56.0).floor().max(2.0) as usize;
    let label_stride = count.div_ceil(max_labels).max(1);
    let mut clicked_path: Option<PathBuf> = None;

    for (idx, m) in visible.iter().enumerate() {
        let cx = plot.left() + slot_w * (idx as f32 + 0.5);
        let is_hovered = hovered_idx == Some(idx);
        let dim_factor = if hovered_idx.is_some() && !is_hovered {
            0.35_f32
        } else {
            1.0_f32
        };

        if is_hovered {
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(cx - slot_w * 0.42, plot.top()),
                    Pos2::new(cx + slot_w * 0.42, plot.bottom()),
                ),
                CornerRadius::same(6),
                pal.surface_hover,
            );
        }

        let frac = (m.total_bytes as f32 / max_bytes as f32).clamp(0.0, 1.0);
        let bar_h = (plot.height() * frac).max(5.0);
        let bar_rect = Rect::from_min_max(
            Pos2::new(cx - bar_w * 0.5, plot.bottom() - bar_h),
            Pos2::new(cx + bar_w * 0.5, plot.bottom()),
        );

        let total_b = m.total_bytes.max(1) as f32;
        let active_segs: Vec<(f32, Color32)> = [
            (m.photo_bytes, pal.accent),
            (m.video_bytes, pal.caution),
            (m.file_bytes, pal.neutral_series),
        ]
        .into_iter()
        .filter(|(b, _)| *b > 0)
        .map(|(b, col)| ((bar_h * (b as f32 / total_b)).max(2.0), col))
        .collect();

        let sum_h: f32 = active_segs.iter().map(|(h, _)| *h).sum::<f32>().max(1.0);
        let scale = if sum_h > bar_h { bar_h / sum_h } else { 1.0 };

        let mut cur_y = plot.bottom();
        let last_seg = active_segs.len().saturating_sub(1);
        for (sidx, (seg_h, base_col)) in active_segs.into_iter().enumerate() {
            let h = seg_h * scale;
            let top_y = if sidx == last_seg {
                bar_rect.top()
            } else {
                (cur_y - h).max(bar_rect.top())
            };
            let bottom_y = if sidx > 0 && cur_y - top_y > 3.0 {
                cur_y - 1.0
            } else {
                cur_y
            };
            if bottom_y > top_y + 0.5 {
                let cr = if sidx == last_seg {
                    CornerRadius {
                        nw: 3,
                        ne: 3,
                        sw: 0,
                        se: 0,
                    }
                } else {
                    CornerRadius::ZERO
                };
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(bar_rect.left(), top_y),
                        Pos2::new(bar_rect.right(), bottom_y),
                    ),
                    cr,
                    base_col.gamma_multiply(dim_factor),
                );
            }
            cur_y = top_y;
        }

        if idx % label_stride == 0 || idx + 1 == count {
            let lbl_col = if is_hovered { pal.ink } else { pal.dim };
            let g = p.layout_no_wrap(m.short_label.clone(), FontId::monospace(9.5), lbl_col);
            let lx =
                (cx - g.size().x * 0.5).clamp(plot.left(), outer.max.x - g.size().x - 4.0);
            p.galley(Pos2::new(lx, plot.bottom() + 6.0), g, lbl_col);
        }
    }

    if let Some(idx) = hovered_idx {
        let m = &visible[idx];
        let mut details = Vec::new();
        if m.photo_count > 0 {
            details.push(format!("{} photos", m.photo_count));
        }
        if m.video_count > 0 {
            details.push(format!("{} videos", m.video_count));
        }
        if m.file_count > 0 {
            details.push(format!("{} files", m.file_count));
        }
        let tip = format!(
            "{}\n{}  ·  {}\nClick to open folder",
            m.label,
            format_bytes(m.total_bytes),
            details.join(" · ")
        );
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        if resp.clicked() {
            clicked_path = Some(m.primary_folder.clone());
        }
    }

    clicked_path
}

/// Live 40-sample throughput area sparkline.
#[derive(Default)]
pub(super) struct Throughput {
    samples: std::collections::VecDeque<f32>,
}

impl Throughput {
    const CAPACITY: usize = 40;

    pub(super) fn record(&mut self, bytes_per_sec: f64) {
        let mbps = (bytes_per_sec / 1_048_576.0) as f32;
        if !mbps.is_finite() || mbps < 0.0 {
            return;
        }
        if self.samples.len() == Self::CAPACITY {
            self.samples.pop_front();
        }
        self.samples.push_back(mbps);
    }

    pub(super) fn paint(&self, ui: &mut Ui, pal: &Palette) {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(8), pal.well);
        let plot = rect.shrink2(Vec2::new(8.0, 6.0));
        let peak = self.samples.iter().copied().fold(1.0_f32, f32::max);
        for y in [plot.top(), plot.center().y, plot.bottom()] {
            p.hline(plot.x_range(), y, Stroke::new(1.0_f32, pal.border));
        }
        let step = plot.width() / (Self::CAPACITY - 1) as f32;
        let mut points = Vec::with_capacity(self.samples.len());
        for (i, speed) in self.samples.iter().rev().enumerate() {
            points.push(Pos2::new(
                plot.right() - i as f32 * step,
                plot.bottom() - (speed / peak) * plot.height(),
            ));
        }
        if let Some(&latest) = points.first() {
            if points.len() > 1 {
                let top_col = Color32::from_rgba_unmultiplied(
                    pal.accent.r(),
                    pal.accent.g(),
                    pal.accent.b(),
                    if pal.dark { 46 } else { 32 },
                );
                let bot_col = Color32::from_rgba_unmultiplied(
                    pal.accent.r(),
                    pal.accent.g(),
                    pal.accent.b(),
                    0,
                );
                let mut mesh = Mesh::default();
                for seg in points.windows(2) {
                    let (a, b) = (seg[0], seg[1]);
                    let base = mesh.vertices.len() as u32;
                    mesh.colored_vertex(b, top_col);
                    mesh.colored_vertex(a, top_col);
                    mesh.colored_vertex(Pos2::new(a.x, plot.bottom()), bot_col);
                    mesh.colored_vertex(Pos2::new(b.x, plot.bottom()), bot_col);
                    mesh.add_triangle(base, base + 1, base + 2);
                    mesh.add_triangle(base, base + 2, base + 3);
                }
                p.add(Shape::mesh(mesh));
                p.add(Shape::line(points, Stroke::new(1.75_f32, pal.accent)));
            }
            p.circle_filled(latest, 3.0, pal.accent);
        }

        let peak_txt = if self.samples.is_empty() {
            "Speed".to_string()
        } else {
            format!("Peak {peak:.1} MB/s")
        };
        let g = p.layout_no_wrap(peak_txt, FontId::monospace(9.5), pal.dim);
        p.galley(Pos2::new(plot.left() + 2.0, plot.top()), g, pal.dim);
    }
}

pub(super) fn tactile(response: egui::Response, border_col: Color32, radius: u8, ui: &Ui) -> bool {
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(radius),
            Stroke::new(1.0_f32, border_col),
            StrokeKind::Inside,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Calibrated filter/toggle chip: soft cobalt tint + crisp border when active across BOTH Dark & Light modes.
pub fn filter_chip(ui: &mut Ui, label: &str, selected: bool, pal: &Palette) -> bool {
    let (fill, stroke, text) = if selected {
        let border = if pal.dark {
            pal.accent.gamma_multiply(0.75)
        } else {
            pal.accent.gamma_multiply(0.60)
        };
        let ink = if pal.dark { pal.ink } else { pal.accent };
        (
            pal.accent_soft,
            Stroke::new(1.0_f32, border),
            semibold(label, 12.0, ink),
        )
    } else {
        (
            Color32::TRANSPARENT,
            Stroke::new(1.0_f32, pal.border),
            RichText::new(label).size(12.0).color(pal.muted),
        )
    };
    let btn = Button::new(text)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(7))
        .min_size(Vec2::new(0.0, 26.0));
    tactile(ui.add(btn), pal.border_hi, 7, ui)
}

/// Secondary crisp utility button (pure surface fill in Light mode so it never looks washed-out).
pub fn secondary_button(ui: &mut Ui, label: &str, pal: &Palette, min_h: f32) -> bool {
    let fill = if pal.dark {
        pal.surface_hover
    } else {
        pal.surface
    };
    let btn = Button::new(RichText::new(label).size(12.5).color(pal.ink))
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, pal.border_hi))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, min_h));
    tactile(ui.add(btn), pal.accent, 8, ui)
}

/// Compact solid Swiss Cobalt primary button (used for focused standalone CTAs like Standby Scan / Start Wi-Fi).
pub fn compact_primary_button(
    ui: &mut Ui,
    label: &str,
    min_size: Vec2,
    pal: &Palette,
) -> bool {
    let btn = Button::new(semibold(label, 13.5, pal.accent_ink))
        .fill(pal.accent)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(9))
        .min_size(min_size);
    tactile(
        ui.add(btn),
        Color32::from_rgba_unmultiplied(255, 255, 255, 90),
        9,
        ui,
    )
}

/// Destructive confirm button (solid danger red, crisp white semibold text).
pub fn danger_button(ui: &mut Ui, label: &str, pal: &Palette, min_h: f32) -> bool {
    let btn = Button::new(semibold(label, 12.0, Color32::WHITE))
        .fill(pal.danger)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, min_h));
    tactile(
        ui.add(btn),
        Color32::from_rgba_unmultiplied(255, 255, 255, 90),
        8,
        ui,
    )
}

/// Subtle ghost text button (paints hover background BEFORE text — zero double-draw or washout!).
pub fn ghost_button(ui: &mut Ui, label: &str, color: Color32, pal: &Palette, min_h: f32) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(12.5), color);
    let pad = Vec2::new(8.0, 4.0);
    let size = Vec2::new(galley.size().x + pad.x * 2.0, (galley.size().y + pad.y * 2.0).max(min_h));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if resp.hovered() || resp.has_focus() {
        p.rect_filled(rect, CornerRadius::same(7), pal.surface_hover);
    }
    p.galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The ONE unmistakable Primary CTA button on the screen (solid Swiss Cobalt with white semibold ink).
pub fn primary_cta(
    ui: &mut Ui,
    label: &str,
    accent: Color32,
    ink: Color32,
    enabled: bool,
    pal: &Palette,
) -> bool {
    let fill = if enabled { accent } else { pal.well };
    let text_col = if enabled { ink } else { pal.dim };
    let btn = Button::new(semibold(label, 14.5, text_col))
        .fill(fill)
        .stroke(if enabled {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, pal.border)
        })
        .corner_radius(CornerRadius::same(10));
    let response = ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized([ui.available_width(), 44.0], btn)
    });
    if enabled {
        let r = response.inner.rect;
        ui.painter().hline(
            (r.min.x + 8.0)..=(r.max.x - 8.0),
            r.min.y + 1.0,
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
        );
    }
    tactile(
        response.inner,
        if enabled {
            Color32::from_rgba_unmultiplied(255, 255, 255, 90)
        } else {
            pal.border
        },
        10,
        ui,
    )
}

/// Clean alert banner (error / warning / info).
pub fn alert_banner(ui: &mut Ui, text: &str, fill: Color32, ink: Color32) {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), 72),
        ))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(12.5).color(ink));
        });
}

/// Custom geometric JustMoveIt emblem (Swiss monochrome square + crisp Cobalt arrow).
pub fn paint_logo_mark(ui: &mut Ui, size: f32, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let bg = if pal.dark {
        Color32::from_rgb(24, 27, 34)
    } else {
        Color32::from_rgb(17, 18, 20)
    };
    p.rect_filled(rect, CornerRadius::same(7), bg);
    p.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0_f32, pal.border_hi),
        StrokeKind::Inside,
    );

    let cx = rect.center().x;
    let cy = rect.center().y;
    let s = size * 0.25;
    let stroke = Stroke::new(2.0_f32, pal.accent);
    p.line_segment([Pos2::new(cx - s, cy), Pos2::new(cx + s, cy)], stroke);
    p.add(Shape::line(
        vec![
            Pos2::new(cx + s * 0.1, cy - s * 0.85),
            Pos2::new(cx + s, cy),
            Pos2::new(cx + s * 0.1, cy + s * 0.85),
        ],
        stroke,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throughput_keeps_the_last_40_valid_samples_in_order() {
        let mut history = Throughput::default();
        for speed in 0..50 {
            history.record(f64::from(speed) * 1_048_576.0);
        }
        for invalid in [f64::NAN, f64::INFINITY, -1.0] {
            history.record(invalid);
        }
        assert_eq!(history.samples.len(), 40);
        assert_eq!(history.samples[0], 10.0);
        assert_eq!(history.samples[39], 49.0);
    }
}
