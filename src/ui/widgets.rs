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
                canvas: Color32::from_rgb(20, 20, 23),
                card: Color32::from_rgb(7, 7, 9),
                card_alt: Color32::from_rgb(15, 15, 19),
                well: Color32::from_rgb(24, 24, 29),
                border: Color32::from_rgb(36, 36, 43),
                border_hi: Color32::from_rgb(58, 58, 68),
                ink: Color32::from_rgb(242, 243, 245),
                muted: Color32::from_rgb(142, 145, 156),
                dim: Color32::from_rgb(92, 95, 106),
                // Signature neon signal-green (from top-left/top-center reference widgets)
                accent: Color32::from_rgb(24, 242, 96),
                accent_ink: Color32::from_rgb(7, 7, 9),
                accent_soft: Color32::from_rgba_unmultiplied(24, 242, 96, 28),
                // Signal orange (from bottom-center Recording widget) for Move / Stop / Warnings
                orange: Color32::from_rgb(255, 88, 26),
                orange_soft: Color32::from_rgba_unmultiplied(255, 88, 26, 28),
                danger: Color32::from_rgb(255, 59, 78),
                danger_soft: Color32::from_rgba_unmultiplied(255, 59, 78, 28),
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
                muted: Color32::from_rgb(94, 98, 110),
                dim: Color32::from_rgb(138, 142, 154),
                accent: Color32::from_rgb(12, 186, 72),
                accent_ink: Color32::from_rgb(255, 255, 255),
                accent_soft: Color32::from_rgba_unmultiplied(12, 186, 72, 24),
                orange: Color32::from_rgb(234, 78, 18),
                orange_soft: Color32::from_rgba_unmultiplied(234, 78, 18, 24),
                danger: Color32::from_rgb(220, 38, 56),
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
        .inner_margin(Margin::symmetric(18, 16))
}

/// Recessed sub-panel inside an OLED card.
pub fn inset_panel(pal: &Palette) -> Frame {
    Frame::new()
        .fill(pal.card_alt)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 12))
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
    let bg = Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        if pal.dark { 34 } else { 26 },
    );
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        egui::FontId::proportional(10.5),
        color,
    );
    let pad = Vec2::new(8.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(7), bg);
    p.rect_stroke(
        rect,
        CornerRadius::same(7),
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 80),
        ),
        StrokeKind::Inside,
    );
    p.galley(rect.min + pad, galley, color);
}

/// Solid neon badge with dark ink (like the `2.4 MB` orange pill or `+$0,32` yellow pill).
pub fn solid_pill_tag(ui: &mut Ui, text: &str, bg: Color32, ink: Color32) {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        egui::FontId::proportional(10.5),
        ink,
    );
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
    let w = ui.available_width().max(80.0);
    let has_labels = (left_label.is_some() || right_label.is_some()) && height >= 26.0;
    let actual_height = if has_labels { height.max(36.0) } else { height };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, actual_height), egui::Sense::hover());
    let p = ui.painter();
    let cr = CornerRadius::same((actual_height * 0.30).clamp(8.0, 12.0) as u8);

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
    p.rect_stroke(rect, cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);

    // Active fill (determinate or animated scanner pulse)
    let fill_rect = match fraction {
        Some(f) => {
            let f = f.clamp(0.0, 1.0);
            let fw = (rect.width() * f).max(if f > 0.0 { 10.0 } else { 0.0 });
            Rect::from_min_size(rect.min, Vec2::new(fw, rect.height()))
        }
        None => {
            // Smooth oscillating neon scanner bar
            let t = ui.input(|i| i.time) as f32;
            ui.ctx().request_repaint();
            let seg_w = (rect.width() * 0.28).clamp(48.0, 160.0);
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
    let base_y = if has_labels {
        rect.max.y - 9.0
    } else {
        rect.center().y
    };
    for i in 0..=count {
        let x = rect.min.x + 8.0 + (i as f32) * tick_spacing;
        if x > rect.max.x - 8.0 {
            break;
        }
        let major = i % 5 == 0;
        let half_h = if has_labels {
            if major { 4.2 } else { 2.2 }
        } else if major {
            (actual_height * 0.22).min(7.5)
        } else {
            (actual_height * 0.11).min(3.5)
        };
        let inside_fill = x >= fill_rect.min.x && x <= fill_rect.max.x;
        let tick_col = if inside_fill {
            Color32::from_rgba_unmultiplied(7, 7, 9, if major { 175 } else { 95 })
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

    // Crisp labels in the upper band of the bar (zero tick overlap!)
    if has_labels {
        let font = egui::FontId::proportional(11.0);
        if let Some(lbl) = left_label {
            let col = if fill_rect.min.x <= rect.min.x + 12.0 && fill_rect.width() > 54.0 {
                pal.accent_ink
            } else {
                pal.ink
            };
            p.text(
                Pos2::new(rect.min.x + 10.0, rect.min.y + 4.5),
                egui::Align2::LEFT_TOP,
                lbl,
                font.clone(),
                col,
            );
        }
        if let Some(lbl) = right_label {
            let col = if fill_rect.max.x >= rect.max.x - 42.0 {
                pal.accent_ink
            } else {
                pal.ink
            };
            p.text(
                Pos2::new(rect.max.x - 10.0, rect.min.y + 4.5),
                egui::Align2::RIGHT_TOP,
                lbl,
                font,
                col,
            );
        }
    }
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
        .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn).clicked()
}

/// Secondary recessed hardware button (dark slate pill with crisp rim).
pub fn hardware_button(ui: &mut Ui, label: &str, pal: &Palette, min_h: f32) -> bool {
    let btn = Button::new(RichText::new(label).size(12.5).strong().color(pal.ink))
        .fill(pal.card_alt)
        .stroke(Stroke::new(1.0_f32, pal.border_hi))
        .corner_radius(CornerRadius::same(10))
        .min_size(Vec2::new(0.0, min_h));
    ui.add(btn).clicked()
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
    let text_col = if enabled { ink } else { pal.dim };
    let btn = Button::new(RichText::new(label).size(14.5).strong().color(text_col))
        .fill(fill)
        .stroke(if enabled {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, pal.border)
        })
        .corner_radius(CornerRadius::same(12))
        .min_size(Vec2::new(ui.available_width(), 46.0));
    ui.add_enabled(enabled, btn).clicked()
}

/// Big telemetry stat tile (oversized tabular number + uppercase micro-label).
pub fn telemetry_tile(ui: &mut Ui, label: &str, value: &str, sub: Option<&str>, accent: Option<Color32>, pal: &Palette) {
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
        [Pos2::new(cx + s * 0.15, cy - s * 0.85), Pos2::new(cx + s, cy)],
        stroke,
    );
    p.line_segment(
        [Pos2::new(cx + s * 0.15, cy + s * 0.85), Pos2::new(cx + s, cy)],
        stroke,
    );
}
