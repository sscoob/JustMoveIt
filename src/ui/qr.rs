use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use qrcode::{Color, QrCode};

/// Renders a crisp vector QR code directly with egui::Painter (always high-contrast black on white quiet zone).
pub fn paint_qr(ui: &mut Ui, data: &str, size_px: f32) {
    let Ok(code) = QrCode::new(data.as_bytes()) else {
        ui.label("Could not generate QR code");
        return;
    };

    let width = code.width();
    let quiet = 3usize;
    let total_modules = width + quiet * 2;

    let (rect, _resp) = ui.allocate_exact_size(Vec2::splat(size_px), Sense::hover());
    let painter = ui.painter();

    // Always draw crisp white background card with subtle border so iPhone Camera scans cleanly in dark or light mode
    painter.rect_filled(rect, CornerRadius::same(12), Color32::WHITE);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0_f32, Color32::from_gray(220)),
        egui::StrokeKind::Inside,
    );

    let cell = size_px / total_modules as f32;
    let dark = Color32::from_rgb(17, 17, 19);

    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == Color::Dark {
                let min = Pos2::new(
                    rect.min.x + (x + quiet) as f32 * cell,
                    rect.min.y + (y + quiet) as f32 * cell,
                );
                let max = Pos2::new(min.x + cell + 0.35, min.y + cell + 0.35);
                painter.rect_filled(Rect::from_min_max(min, max), 0.0, dark);
            }
        }
    }
}
