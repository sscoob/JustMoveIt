use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, RichText,
    Stroke, StrokeKind, Ui, Vec2,
};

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
/// and right-aligned `•••` hardware dots or badge.
pub fn card_header(
    ui: &mut Ui,
    pal: &Palette,
    dot_color: Option<Color32>,
    title: &str,
    right_badge: Option<(&str, Color32)>,
) {
    let rim = ui.next_widget_position() - Vec2::new(0.0, 11.5);
    let p = ui.painter();
    p.hline(
        rim.x..=rim.x + ui.available_width(),
        rim.y,
        Stroke::new(1.0_f32, pal.border_hi),
    );
    p.line_segment(
        [rim, rim + Vec2::new(28.0, 0.0)],
        Stroke::new(2.0_f32, dot_color.unwrap_or(pal.border_hi)),
    );
    ui.horizontal(|ui| {
        if let Some(col) = dot_color {
            paint_led_dot(ui, col, pal.dark);
            ui.add_space(4.0);
        }
        ui.label(
            RichText::new(title.to_ascii_uppercase())
                .size(11.5)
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
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 7, pal.well);
        let plot = rect.shrink(5.0);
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
                if pal.dark {
                    p.add(egui::Shape::line(
                        points.clone(),
                        Stroke::new(5.0_f32, pal.accent_soft),
                    ));
                }
                p.add(egui::Shape::line(points, Stroke::new(1.6_f32, pal.accent)));
            }
            p.circle_filled(latest, 3.0, pal.accent);
        }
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
