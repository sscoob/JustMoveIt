use crate::archive::ArchiveMonthStat;
use crate::model::format_bytes;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::path::PathBuf;

/// OLED Hardware-Instrument color palette inspired by tactile telemetry widgets.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color32,
    pub card: Color32,
    pub card_alt: Color32,
    pub well: Color32,
    pub border: Color32,
    pub border_hi: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub accent_ink: Color32,
    pub accent_soft: Color32,
    pub orange: Color32,
    pub orange_soft: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
}

impl Palette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas: Color32::from_rgb(20, 20, 22),
                card: Color32::from_rgb(7, 7, 9),
                card_alt: Color32::from_rgb(15, 15, 19),
                well: Color32::from_rgb(24, 24, 29),
                border: Color32::from_rgb(36, 36, 43),
                border_hi: Color32::from_rgb(58, 58, 68),
                ink: Color32::from_rgb(242, 243, 245),
                muted: Color32::from_rgb(174, 178, 188),
                dim: Color32::from_rgb(137, 141, 153),
                // Signature neon signal-green (from top-left/top-center reference widgets)
                accent: Color32::from_rgb(24, 242, 96),
                accent_ink: Color32::BLACK,
                accent_soft: Color32::from_rgb(24, 242, 96).gamma_multiply(0.12),
                // Signal orange (from bottom-center Recording widget) for Move / Stop / Warnings
                orange: Color32::from_rgb(255, 88, 26),
                orange_soft: Color32::from_rgb(255, 88, 26).gamma_multiply(0.10),
                danger: Color32::from_rgb(255, 59, 78),
                danger_soft: Color32::from_rgb(255, 59, 78).gamma_multiply(0.10),
            }
        } else {
            Self {
                dark: false,
                canvas: Color32::from_rgb(236, 237, 241),
                card: Color32::from_rgb(255, 255, 255),
                card_alt: Color32::from_rgb(245, 246, 249),
                well: Color32::from_rgb(235, 237, 242),
                border: Color32::from_rgb(214, 217, 224),
                border_hi: Color32::from_rgb(184, 188, 198),
                ink: Color32::from_rgb(14, 15, 18),
                muted: Color32::from_rgb(76, 80, 91),
                dim: Color32::from_rgb(94, 98, 110),
                accent: Color32::from_rgb(0, 112, 54),
                accent_ink: Color32::from_rgb(255, 255, 255),
                accent_soft: Color32::from_rgba_unmultiplied(12, 186, 72, 24),
                orange: Color32::from_rgb(175, 53, 5),
                orange_soft: Color32::from_rgba_unmultiplied(234, 78, 18, 24),
                danger: Color32::from_rgb(183, 27, 45),
                danger_soft: Color32::from_rgba_unmultiplied(220, 38, 56, 22),
            }
        }
    }
}

/// Standard OLED hardware widget card (deep pure black with crisp hairline border & 18px corners).
pub fn oled_card(pal: &Palette) -> Frame {
    Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(18))
        .inner_margin(Margin::symmetric(16, 11))
}

/// Recessed sub-panel inside an OLED card.
pub fn inset_panel(pal: &Palette) -> Frame {
    Frame::new()
        .fill(pal.card_alt)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 8))
}

/// Renders the signature OLED card header row with an LED status dot, uppercase micro-label,
/// right-aligned `•••` hardware dots or badge, and a clean inset bottom instrument divider.
pub fn card_header(
    ui: &mut Ui,
    pal: &Palette,
    dot_color: Option<Color32>,
    title: &str,
    right_badge: Option<(&str, Color32)>,
) {
    let start_x = ui.cursor().min.x;
    let width = ui.available_width();
    ui.horizontal(|ui| {
        if let Some(col) = dot_color {
            paint_led_dot(ui, col, pal.dark);
            ui.add_space(4.0);
        }
        ui.label(
            RichText::new(title.to_ascii_uppercase())
                .size(11.0)
                .strong()
                .color(pal.muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Signature 3-dot hardware indicator
            paint_three_dots(ui, pal.dim);
            if let Some((badge, col)) = right_badge {
                ui.add_space(8.0);
                pill_tag(ui, badge, col, pal);
            }
        });
    });
    // Crisp inset instrument hairline right under the header (never touches the 18px outer corners)
    let y = ui.cursor().min.y + 1.0;
    let p = ui.painter();
    p.hline(
        start_x..=(start_x + width),
        y,
        Stroke::new(1.0_f32, pal.border),
    );
    if let Some(col) = dot_color {
        p.line_segment(
            [Pos2::new(start_x, y), Pos2::new(start_x + 34.0, y)],
            Stroke::new(1.8_f32, col),
        );
    }
    ui.add_space(4.0);
}

/// Glowing hardware LED dot (inspired by Recording & Bluetooth indicators).
pub fn paint_led_dot(ui: &mut Ui, color: Color32, glow: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
    let c = rect.center();
    let p = ui.painter();
    if glow {
        let halo = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 55);
        p.circle_filled(c, 5.8, halo);
    }
    p.circle_filled(c, 3.6, color);
}

/// Signature 3 small dots (`•••`) from the reference widget top-right notch.
pub fn paint_three_dots(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(22.0, 12.0), egui::Sense::hover());
    let cy = rect.center().y;
    let p = ui.painter();
    for i in 0..3 {
        let cx = rect.min.x + 4.0 + (i as f32) * 7.0;
        p.circle_filled(Pos2::new(cx, cy), 1.8, color);
    }
}

/// Compact pill badge (e.g. `READY`, `2.4 MB`, `+ NEW`).
pub fn pill_tag(ui: &mut Ui, text: &str, color: Color32, pal: &Palette) {
    let bg = pal
        .card
        .lerp_to_gamma(color, if pal.dark { 0.13 } else { 0.07 });
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), egui::FontId::proportional(10.5), color);
    let pad = Vec2::new(8.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(7), bg);
    p.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(1.0_f32, bg.lerp_to_gamma(color, 0.32)),
        StrokeKind::Inside,
    );
    p.galley(rect.min + pad, galley, color);
}

/// Solid neon badge with dark ink (like the `2.4 MB` orange pill or `+$0,32` yellow pill).
pub fn solid_pill_tag(ui: &mut Ui, text: &str, bg: Color32, ink: Color32) {
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), egui::FontId::proportional(10.5), ink);
    let pad = Vec2::new(8.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(7), bg);
    p.galley(rect.min + pad, galley, ink);
}

/// Signature Neon Ruler-Ticked Progress Bar (inspired by Sleep / Flight / Walking / Radio widgets).
/// - When `fraction` is `Some(f)`, renders a determinate glowing neon fill with ruler ticks & playhead marker.
/// - When `fraction` is `None`, renders a smooth animated neon scanner pulse (indeterminate) with ruler ticks!
#[allow(clippy::too_many_arguments)]
pub fn paint_instrument_bar(
    ui: &mut Ui,
    fraction: Option<f32>,
    height: f32,
    accent: Color32,
    pal: &Palette,
    left_label: Option<&str>,
    right_label: Option<&str>,
) {
    let w = ui.available_width().max(1.0);
    let has_labels = (left_label.is_some() || right_label.is_some()) && height >= 26.0;
    // Reserve the status line before painting the track. The playhead can cross
    // either label without changing its contrast, even with long filenames.
    if has_labels {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(right) = right_label {
                    ui.label(RichText::new(right).size(11.5).color(pal.ink));
                }
                if let Some(left) = left_label {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(left).size(11.5).color(pal.muted))
                                .truncate(),
                        );
                    });
                }
            });
        });
    }
    let actual_height = if has_labels {
        (height - 20.0).max(12.0)
    } else {
        height
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, actual_height), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let cr = CornerRadius::same((actual_height * 0.30).clamp(3.0, 9.0) as u8);

    // Subtle outer ambient glow in dark mode
    if pal.dark {
        let glow_rect = rect.expand(2.5);
        p.rect_filled(
            glow_rect,
            cr,
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 18),
        );
    }

    // Track well
    p.rect_filled(rect, cr, pal.well);
    p.rect_stroke(
        rect,
        cr,
        Stroke::new(1.0_f32, pal.border),
        StrokeKind::Inside,
    );

    // Active fill (determinate or animated scanner pulse)
    let fill_rect = match fraction {
        Some(f) => {
            let f = f.clamp(0.0, 1.0);
            let fw = rect.width() * f;
            Rect::from_min_size(rect.min, Vec2::new(fw, rect.height()))
        }
        None => {
            // Smooth oscillating neon scanner bar
            let t = ui.input(|i| i.time) as f32;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
            let seg_w = (rect.width() * 0.28).min(160.0);
            let travel = (rect.width() - seg_w).max(1.0);
            let phase = (t * 0.85).sin() * 0.5 + 0.5;
            let x = rect.min.x + travel * phase;
            Rect::from_min_size(Pos2::new(x, rect.min.y), Vec2::new(seg_w, rect.height()))
        }
    };

    if fill_rect.width() > 1.0 {
        // Soft glow under filled segment
        if pal.dark {
            p.rect_filled(
                fill_rect.expand(1.5),
                cr,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 36),
            );
        }
        p.rect_filled(fill_rect, cr, accent);
    }

    // Precision ruler ticks: positioned cleanly in the lower band when labels are present so text never collides!
    let tick_spacing = 6.0_f32;
    let count = ((rect.width() - 16.0) / tick_spacing).max(0.0) as usize;
    let base_y = rect.center().y;
    for i in 0..=count {
        let x = rect.min.x + 8.0 + (i as f32) * tick_spacing;
        if x > rect.max.x - 8.0 {
            break;
        }
        let major = i % 5 == 0;
        let half_h = if major {
            (actual_height * 0.22).min(7.5)
        } else {
            (actual_height * 0.11).min(3.5)
        };
        let inside_fill = x >= fill_rect.min.x && x <= fill_rect.max.x;
        let tick_col = if inside_fill {
            pal.accent_ink
                .gamma_multiply(if major { 0.7 } else { 0.38 })
        } else if pal.dark {
            Color32::from_rgba_unmultiplied(242, 243, 245, if major { 70 } else { 30 })
        } else {
            Color32::from_rgba_unmultiplied(14, 15, 18, if major { 75 } else { 32 })
        };
        p.line_segment(
            [Pos2::new(x, base_y - half_h), Pos2::new(x, base_y + half_h)],
            Stroke::new(if major { 1.4_f32 } else { 1.0_f32 }, tick_col),
        );
    }
}

/// Precision ruler-ticked iPhone Storage gauge with live Before -> After reclaim projection.
/// In `Move & Free Space` mode when `reclaim_bytes > 0`, highlights the space about to be freed
/// in glowing neon signal-green with diagonal precision hatching.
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

    let used_col = if after_ratio > 0.88 {
        pal.danger
    } else if after_ratio > 0.72 {
        pal.orange
    } else if reclaim > 0 {
        if pal.dark {
            Color32::from_rgb(122, 128, 142)
        } else {
            Color32::from_rgb(108, 114, 128)
        }
    } else {
        pal.accent
    };

    // Status row above the ruler track (monospace tabular readouts)
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if reclaim > 0 {
                ui.label(
                    RichText::new(format!("(+{} FREED)", format_bytes(reclaim)))
                        .monospace()
                        .size(11.0)
                        .strong()
                        .color(pal.accent),
                );
                ui.label(
                    RichText::new(format!(
                        "{} → {} FREE",
                        format_bytes(free_bytes),
                        format_bytes(after_free)
                    ))
                    .monospace()
                    .size(11.0)
                    .color(pal.ink),
                );
            } else {
                ui.label(
                    RichText::new(format!("{} FREE", format_bytes(free_bytes)))
                        .monospace()
                        .size(11.0)
                        .strong()
                        .color(pal.ink),
                );
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "STORAGE  {} / {}",
                            format_bytes(used),
                            format_bytes(total_bytes)
                        ))
                        .monospace()
                        .size(11.0)
                        .color(pal.muted),
                    )
                    .truncate(),
                );
            });
        });
    });

    let w = ui.available_width().max(1.0);
    let track_h = 12.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, track_h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let cr = CornerRadius::same(4);

    // Track well
    p.rect_filled(rect, cr, pal.well);
    p.rect_stroke(rect, cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);

    // Remaining used segment (stays on iPhone)
    let remain_w = rect.width() * after_ratio;
    if remain_w > 1.0 {
        let remain_rect = Rect::from_min_size(rect.min, Vec2::new(remain_w, rect.height()));
        p.rect_filled(remain_rect, cr, used_col);
    }

    // Reclaimable space segment (glowing neon green + diagonal hatch lines)
    let used_x = rect.min.x + rect.width() * used_ratio;
    let remain_x = rect.min.x + remain_w;
    if reclaim > 0 && used_x > rect.min.x + 2.0 {
        // Ensure even small batches stay visibly highlighted (min 8px tip)
        let vis_x0 = remain_x.min((used_x - 8.0).max(rect.min.x));
        let reclaim_rect = Rect::from_min_max(
            Pos2::new(vis_x0, rect.min.y),
            Pos2::new(used_x, rect.max.y),
        );
        if pal.dark {
            p.rect_filled(
                reclaim_rect.expand(1.5),
                cr,
                Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 44),
            );
        }
        p.rect_filled(reclaim_rect, CornerRadius::same(3), pal.accent);

        // Crisp diagonal hatch stripes across reclaim zone
        let clipped = p.with_clip_rect(reclaim_rect.shrink(0.5));
        let hatch_col = pal.accent_ink.gamma_multiply(0.28);
        let mut hx = reclaim_rect.min.x - rect.height();
        while hx < reclaim_rect.max.x + rect.height() {
            clipped.line_segment(
                [
                    Pos2::new(hx, reclaim_rect.max.y),
                    Pos2::new(hx + rect.height(), reclaim_rect.min.y),
                ],
                Stroke::new(1.2_f32, hatch_col),
            );
            hx += 6.0;
        }

        // Playhead marker separating kept vs freed storage
        p.line_segment(
            [
                Pos2::new(vis_x0, rect.min.y - 1.0),
                Pos2::new(vis_x0, rect.max.y + 1.0),
            ],
            Stroke::new(1.5_f32, pal.ink),
        );
    }

    // Ruler ticks
    let tick_spacing = 6.0_f32;
    let count = ((rect.width() - 16.0) / tick_spacing).max(0.0) as usize;
    let base_y = rect.center().y;
    for i in 0..=count {
        let x = rect.min.x + 8.0 + (i as f32) * tick_spacing;
        if x > rect.max.x - 8.0 {
            break;
        }
        let major = i % 5 == 0;
        let half_h = if major { 3.2 } else { 1.6 };
        let inside_fill = x <= used_x;
        let tick_col = if inside_fill {
            pal.accent_ink.gamma_multiply(if major { 0.55 } else { 0.30 })
        } else if pal.dark {
            Color32::from_rgba_unmultiplied(242, 243, 245, if major { 65 } else { 28 })
        } else {
            Color32::from_rgba_unmultiplied(14, 15, 18, if major { 70 } else { 30 })
        };
        p.line_segment(
            [Pos2::new(x, base_y - half_h), Pos2::new(x, base_y + half_h)],
            Stroke::new(if major { 1.2_f32 } else { 0.9_f32 }, tick_col),
        );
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

/// Compact segmented horizontal media proportion bar (Photos green / Videos orange / Files silver).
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 5.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    let cr = CornerRadius::same(3);
    p.rect_filled(rect, cr, pal.well);

    let file_col = if pal.dark {
        Color32::from_rgb(186, 192, 206)
    } else {
        Color32::from_rgb(90, 96, 112)
    };
    let segments = [
        (photo_bytes, pal.accent),
        (video_bytes, pal.orange),
        (file_bytes, file_col),
    ];

    let mut x = rect.min.x;
    for (bytes, col) in segments {
        if bytes == 0 {
            continue;
        }
        let seg_w = ((bytes as f32 / total as f32) * rect.width()).max(3.0);
        let x2 = (x + seg_w).min(rect.max.x);
        if x2 > x {
            p.rect_filled(
                Rect::from_min_max(Pos2::new(x, rect.min.y), Pos2::new(x2, rect.max.y)),
                CornerRadius::same(2),
                col,
            );
            x = (x2 + 1.5).min(rect.max.x);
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

/// 3-step OLED pipeline indicator for active transfers (`01 COPY` -> `02 SHA-256 VERIFY` -> `03 FREE SPACE`).
pub fn paint_stage_pipeline(ui: &mut Ui, stage: &str, move_mode: bool, pal: &Palette) {
    let active_idx = if stage.starts_with("Freeing") || stage == "Moving" {
        2
    } else if stage.starts_with("Verif") {
        1
    } else {
        0
    };
    let steps: &[(&str, Color32)] = if move_mode {
        &[
            ("01 COPY", pal.accent),
            ("02 SHA-256 VERIFY", pal.accent),
            ("03 FREE SPACE", pal.orange),
        ]
    } else {
        &[("01 COPY", pal.accent), ("02 SHA-256 VERIFY", pal.accent)]
    };

    ui.horizontal(|ui| {
        for (idx, (label, col)) in steps.iter().enumerate() {
            let is_active = idx == active_idx || (!move_mode && active_idx >= 1 && idx == 1);
            let is_done = idx < active_idx;
            let (bg, border, ink) = if is_active {
                (*col, *col, pal.accent_ink)
            } else if is_done {
                (
                    pal.card.lerp_to_gamma(*col, if pal.dark { 0.16 } else { 0.08 }),
                    *col,
                    *col,
                )
            } else {
                (pal.card_alt, pal.border, pal.dim)
            };

            let text = if is_done {
                format!("✓ {label}")
            } else {
                (*label).to_string()
            };
            let galley = ui
                .painter()
                .layout_no_wrap(text, FontId::monospace(10.0), ink);
            let pad = Vec2::new(8.0, 3.5);
            let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0, Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(6), bg);
            p.rect_stroke(
                rect,
                CornerRadius::same(6),
                Stroke::new(1.0_f32, border),
                StrokeKind::Inside,
            );
            p.galley(rect.min + pad, galley, ink);

            if idx + 1 < steps.len() {
                let (conn, _) = ui.allocate_exact_size(Vec2::new(16.0, 12.0), Sense::hover());
                let line_col = if is_done || is_active {
                    *col
                } else {
                    pal.border_hi
                };
                ui.painter().line_segment(
                    [
                        Pos2::new(conn.min.x + 2.0, conn.center().y),
                        Pos2::new(conn.max.x - 2.0, conn.center().y),
                    ],
                    Stroke::new(1.5_f32, line_col),
                );
            }
        }
    });
}

/// Interactive OLED Archive Storage Spectrum vertical bar chart for the Activity tab.
/// Clicking a month bar returns `Some(primary_folder_path)` to open directly in File Explorer.
pub fn paint_archive_spectrum_chart(
    ui: &mut Ui,
    months: &[ArchiveMonthStat],
    pal: &Palette,
) -> Option<PathBuf> {
    if months.is_empty() {
        return None;
    }

    // Show up to the most recent 24 months so bars stay crisp and clickable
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

    let total_h = 148.0;
    let w = ui.available_width().max(120.0);
    let (outer, resp) = ui.allocate_exact_size(Vec2::new(w, total_h), Sense::click());
    if !ui.is_rect_visible(outer) {
        return None;
    }

    let p = ui.painter();
    p.rect_filled(outer, CornerRadius::same(12), pal.well);
    p.rect_stroke(
        outer,
        CornerRadius::same(12),
        Stroke::new(1.0_f32, pal.border),
        StrokeKind::Inside,
    );

    let label_band_h = 22.0;
    let top_pad = 16.0;
    let side_pad = 14.0;
    let plot = Rect::from_min_max(
        Pos2::new(outer.min.x + side_pad, outer.min.y + top_pad),
        Pos2::new(outer.max.x - side_pad, outer.max.y - label_band_h),
    );

    // Subtle horizontal gridlines (100%, 50%, baseline) + peak scale readout
    for (frac, stroke_col) in [
        (0.0_f32, pal.border),
        (0.5_f32, pal.border),
        (1.0_f32, pal.border_hi),
    ] {
        let y = plot.top() + plot.height() * frac;
        p.hline(plot.x_range(), y, Stroke::new(1.0_f32, stroke_col));
    }
    let peak_galley = p.layout_no_wrap(
        format!("PEAK {}", format_bytes(max_bytes)),
        FontId::monospace(9.5),
        pal.dim,
    );
    p.galley(
        Pos2::new(plot.right() - peak_galley.size().x, outer.min.y + 4.0),
        peak_galley,
        pal.dim,
    );

    let count = visible.len();
    let slot_w = plot.width() / (count as f32).max(1.0);
    let bar_w = (slot_w * 0.62).clamp(8.0, 36.0);
    let hover_pos = ui.input(|i| i.pointer.hover_pos());
    let file_col = if pal.dark {
        Color32::from_rgb(186, 192, 206)
    } else {
        Color32::from_rgb(90, 96, 112)
    };

    let mut hovered_idx: Option<usize> = None;
    let mut clicked_path: Option<PathBuf> = None;

    // Decide x-axis label stride so month captions never overlap
    let max_labels = (plot.width() / 56.0).floor().max(2.0) as usize;
    let label_stride = count.div_ceil(max_labels).max(1);

    for (idx, m) in visible.iter().enumerate() {
        let cx = plot.left() + slot_w * (idx as f32 + 0.5);
        let hit_rect = Rect::from_min_max(
            Pos2::new(cx - slot_w * 0.5, plot.top()),
            Pos2::new(cx + slot_w * 0.5, outer.max.y),
        );
        let is_hovered = hover_pos.is_some_and(|hp| hit_rect.contains(hp));
        if is_hovered {
            hovered_idx = Some(idx);
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(cx - slot_w * 0.44, plot.top() - 2.0),
                    Pos2::new(cx + slot_w * 0.44, plot.bottom()),
                ),
                CornerRadius::same(6),
                pal.accent_soft,
            );
        }

        let frac = (m.total_bytes as f32 / max_bytes as f32).clamp(0.0, 1.0);
        let bar_h = (plot.height() * frac).max(6.0);
        let bar_rect = Rect::from_min_max(
            Pos2::new(cx - bar_w * 0.5, plot.bottom() - bar_h),
            Pos2::new(cx + bar_w * 0.5, plot.bottom()),
        );

        // Proportional color split inside the bar by ACTUAL BYTES (photos green / videos orange / files silver)
        let total_b = m.total_bytes.max(1) as f32;
        let photo_h = if m.photo_bytes > 0 {
            (bar_h * (m.photo_bytes as f32 / total_b)).max(3.0)
        } else {
            0.0
        };
        let video_h = if m.video_bytes > 0 {
            (bar_h * (m.video_bytes as f32 / total_b)).max(3.0)
        } else {
            0.0
        };
        let file_h = if m.file_bytes > 0 {
            (bar_h - photo_h - video_h).max(3.0)
        } else {
            0.0
        };
        let sum_h = (photo_h + video_h + file_h).max(1.0);
        let scale = if sum_h > bar_h { bar_h / sum_h } else { 1.0 };
        let photo_h = photo_h * scale;
        let video_h = video_h * scale;
        let file_h = file_h * scale;

        if pal.dark {
            let glow_col = if m.video_bytes >= m.photo_bytes && m.video_bytes > 0 {
                pal.orange
            } else {
                pal.accent
            };
            p.rect_filled(
                bar_rect.expand(1.5),
                CornerRadius::same(4),
                Color32::from_rgba_unmultiplied(
                    glow_col.r(),
                    glow_col.g(),
                    glow_col.b(),
                    if is_hovered { 64 } else { 22 },
                ),
            );
        }

        let gap = 1.2_f32;
        let mut cur_y = plot.bottom();
        let mut drawn_any = false;
        for (seg_h, col) in [(photo_h, pal.accent), (video_h, pal.orange), (file_h, file_col)] {
            if seg_h <= 0.5 {
                continue;
            }
            let bottom_y = if drawn_any {
                (cur_y - gap).max(bar_rect.top())
            } else {
                cur_y
            };
            let top_y = (cur_y - seg_h).max(bar_rect.top());
            if bottom_y - top_y > 0.5 {
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(bar_rect.left(), top_y),
                        Pos2::new(bar_rect.right(), bottom_y),
                    ),
                    CornerRadius::same(3),
                    col,
                );
            }
            cur_y = top_y;
            drawn_any = true;
        }

        if is_hovered {
            p.rect_stroke(
                bar_rect,
                CornerRadius::same(3),
                Stroke::new(1.2_f32, pal.ink),
                StrokeKind::Outside,
            );
        }

        // X-axis short month label
        if idx % label_stride == 0 || idx + 1 == count {
            let lbl_col = if is_hovered { pal.ink } else { pal.dim };
            let g = p.layout_no_wrap(m.short_label.clone(), FontId::monospace(9.5), lbl_col);
            let lx = (cx - g.size().x * 0.5).clamp(outer.min.x + 6.0, outer.max.x - g.size().x - 6.0);
            p.galley(Pos2::new(lx, plot.bottom() + 5.0), g, lbl_col);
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

/// Each sample comes from a progress event, independent of the UI frame rate.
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
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 8, pal.well);
        p.rect_stroke(
            rect,
            8,
            Stroke::new(1.0_f32, pal.border),
            StrokeKind::Inside,
        );
        let plot = rect.shrink2(Vec2::new(6.0, 5.0));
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
                // Per-segment convex trapezoid ribbon fill under the curve (never glitches on peaks/troughs)
                let fill_col = Color32::from_rgba_unmultiplied(
                    pal.accent.r(),
                    pal.accent.g(),
                    pal.accent.b(),
                    if pal.dark { 22 } else { 14 },
                );
                for seg in points.windows(2) {
                    let (a, b) = (seg[0], seg[1]);
                    p.add(egui::Shape::convex_polygon(
                        vec![
                            b,
                            a,
                            Pos2::new(a.x, plot.bottom()),
                            Pos2::new(b.x, plot.bottom()),
                        ],
                        fill_col,
                        Stroke::NONE,
                    ));
                }
                if pal.dark {
                    p.add(egui::Shape::line(
                        points.clone(),
                        Stroke::new(5.0_f32, pal.accent_soft),
                    ));
                }
                p.add(egui::Shape::line(points, Stroke::new(1.8_f32, pal.accent)));
            }
            p.circle_filled(latest, 3.2, pal.accent);
        }

        // Crisp oscilloscope peak label top-left
        let peak_txt = if self.samples.is_empty() {
            "THROUGHPUT".to_string()
        } else {
            format!("PEAK {peak:.1} MB/s")
        };
        let g = p.layout_no_wrap(peak_txt, FontId::monospace(9.5), pal.dim);
        p.galley(Pos2::new(plot.left() + 2.0, plot.top() + 1.0), g, pal.dim);
    }
}

pub(super) fn tactile(response: egui::Response, color: Color32, radius: u8, ui: &Ui) -> bool {
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(radius),
            Stroke::new(1.0_f32, color),
            StrokeKind::Inside,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Tactile hardware filter/option chip.
pub fn filter_chip(ui: &mut Ui, label: &str, selected: bool, pal: &Palette) -> bool {
    let (fill, stroke, text_col) = if selected {
        (pal.accent, Stroke::NONE, pal.accent_ink)
    } else {
        (pal.card_alt, Stroke::new(1.0_f32, pal.border), pal.muted)
    };
    let btn = Button::new(RichText::new(label).size(12.0).strong().color(text_col))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(9))
        .min_size(Vec2::new(0.0, 25.0));
    tactile(
        ui.add(btn),
        if selected { pal.ink } else { pal.accent },
        9,
        ui,
    )
}

/// Secondary recessed hardware button (dark slate pill with crisp rim).
pub fn hardware_button(ui: &mut Ui, label: &str, pal: &Palette, min_h: f32) -> bool {
    let btn = Button::new(RichText::new(label).size(12.5).strong().color(pal.ink))
        .fill(pal.card_alt)
        .stroke(Stroke::new(1.0_f32, pal.border_hi))
        .corner_radius(CornerRadius::same(10))
        .min_size(Vec2::new(0.0, min_h));
    tactile(ui.add(btn), pal.accent, 10, ui)
}

/// Primary Neon CTA button (high contrast black text on glowing neon accent).
pub fn primary_cta(
    ui: &mut Ui,
    label: &str,
    accent: Color32,
    ink: Color32,
    enabled: bool,
    pal: &Palette,
) -> bool {
    let fill = if enabled { accent } else { pal.well };
    let text_col = if enabled { ink } else { pal.ink };
    let btn = Button::new(RichText::new(label).size(16.0).strong().color(text_col))
        .fill(fill)
        .stroke(if enabled {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, pal.border)
        })
        .corner_radius(CornerRadius::same(12));
    let response = ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized([ui.available_width(), 46.0], btn)
    });
    tactile(response.inner, pal.ink, 12, ui)
}

/// Big telemetry stat tile (oversized tabular number + uppercase micro-label).
pub fn telemetry_tile(
    ui: &mut Ui,
    label: &str,
    value: &str,
    sub: Option<&str>,
    accent: Option<Color32>,
    pal: &Palette,
) {
    inset_panel(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(label.to_ascii_uppercase())
                .size(10.0)
                .strong()
                .color(pal.dim),
        );
        ui.add_space(3.0);
        ui.label(
            RichText::new(value)
                .monospace()
                .size(22.0)
                .strong()
                .color(accent.unwrap_or(pal.ink)),
        );
        if let Some(s) = sub {
            ui.add_space(1.0);
            ui.label(RichText::new(s).size(11.0).color(pal.muted));
        }
    });
}

/// Alert banner (error / warning / info).
pub fn alert_banner(ui: &mut Ui, text: &str, fill: Color32, ink: Color32) {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), 90),
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).size(12.5).color(ink));
        });
}

/// Custom geometric JustMoveIt emblem (OLED hardware aesthetic).
pub fn paint_logo_mark(ui: &mut Ui, size: f32, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), pal.accent);

    let cx = rect.center().x;
    let cy = rect.center().y;
    let s = size * 0.25;
    let stroke = Stroke::new(2.2_f32, pal.accent_ink);
    p.line_segment([Pos2::new(cx - s, cy), Pos2::new(cx + s, cy)], stroke);
    p.line_segment(
        [
            Pos2::new(cx + s * 0.15, cy - s * 0.85),
            Pos2::new(cx + s, cy),
        ],
        stroke,
    );
    p.line_segment(
        [
            Pos2::new(cx + s * 0.15, cy + s * 0.85),
            Pos2::new(cx + s, cy),
        ],
        stroke,
    );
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
