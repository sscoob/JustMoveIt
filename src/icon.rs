use egui::IconData;

/// Generates a crisp 64x64 RGBA icon for the native window titlebar and taskbar.
pub fn build_window_icon() -> IconData {
    let size = 64u32;
    let fsize = size as f32;
    let radius = fsize * 0.22;
    let mut rgba = vec![0u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let fx = (x as f32 + 0.5) / fsize;
            let fy = (y as f32 + 0.5) / fsize;

            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let half = fsize * 0.5 - 1.0;
            let dx = (px - fsize * 0.5).abs() - (half - radius);
            let dy = (py - fsize * 0.5).abs() - (half - radius);
            let dist =
                (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;

            let alpha_bg = (0.5 - dist).clamp(0.0, 1.0);
            if alpha_bg <= 0.0 {
                continue;
            }

            let mut r = 17.0f32;
            let mut g = 17.0f32;
            let mut b = 19.0f32;

            let in_phone_outer = (0.19..=0.45).contains(&fx) && (0.23..=0.77).contains(&fy);
            let in_phone_inner = (0.24..=0.40).contains(&fx) && (0.30..=0.69).contains(&fy);
            if in_phone_outer && !in_phone_inner {
                r = 250.0;
                g = 250.0;
                b = 252.0;
            }

            let in_shaft = (0.49..=0.75).contains(&fx) && (0.45..=0.55).contains(&fy);
            let head_dy = (fy - 0.50).abs();
            let in_head = (0.63..=0.83).contains(&fx) && head_dy <= (0.83 - fx) * 0.95;
            if in_shaft || in_head {
                r = 59.0;
                g = 130.0;
                b = 246.0;
            }

            let idx = ((y * size + x) * 4) as usize;
            rgba[idx] = r as u8;
            rgba[idx + 1] = g as u8;
            rgba[idx + 2] = b as u8;
            rgba[idx + 3] = (alpha_bg * 255.0) as u8;
        }
    }

    IconData {
        rgba,
        width: size,
        height: size,
    }
}
