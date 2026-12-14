use std::fs;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");

    let ico_path = Path::new("assets/icon.ico");
    if !ico_path.exists() {
        if let Some(parent) = ico_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let ico_bytes = generate_ico();
        fs::write(ico_path, ico_bytes).expect("failed to generate assets/icon.ico");
    }

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "JustMoveIt");
        res.set("FileDescription", "JustMoveIt - One-Click iPhone Sync & Backup");
        res.set("CompanyName", "JustMoveIt");
        res.set("LegalCopyright", "JustMoveIt");
        res.set_manifest(
            r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.1.1.0" processorArchitecture="*" name="JustMoveIt.App" type="win32"/>
  <description>JustMoveIt - One-Click iPhone Sync and Backup</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#,
        );
        res.compile().expect("failed to compile Windows resources");
    }
}

/// Generates a crisp multi-size ICO (16, 32, 48, 64) with a minimal B&W + electric-blue arrow mark.
fn generate_ico() -> Vec<u8> {
    let sizes: &[u32] = &[16, 32, 48, 64];
    let mut images: Vec<(u32, Vec<u8>)> = Vec::new();
    for &sz in sizes {
        images.push((sz, render_bmp_dib(sz)));
    }

    let count = images.len() as u16;
    let mut out = Vec::new();
    // ICONDIR
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = icon
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset: u32 = 6 + (images.len() as u32) * 16;
    for (sz, data) in &images {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.push(dim); // width
        out.push(dim); // height
        out.push(0); // palette
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in images {
        out.extend_from_slice(&data);
    }
    out
}

fn render_bmp_dib(size: u32) -> Vec<u8> {
    let s = size as i32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let fsize = size as f32;
    let radius = fsize * 0.22;

    for y in 0..size {
        for x in 0..size {
            let fx = (x as f32 + 0.5) / fsize;
            let fy = (y as f32 + 0.5) / fsize;

            // Rounded square SDF in pixel space
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let half = fsize * 0.5 - 1.0;
            let dx = (px - fsize * 0.5).abs() - (half - radius);
            let dy = (py - fsize * 0.5).abs() - (half - radius);
            let dist = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;

            let alpha_bg = (0.5 - dist).clamp(0.0, 1.0);
            if alpha_bg <= 0.0 {
                continue;
            }

            // Deep obsidian background (#111113)
            let mut r = 17.0f32;
            let mut g = 17.0f32;
            let mut b = 19.0f32;
            let mut a = alpha_bg;

            // Minimal white phone frame on left (x: 0.20..0.44, y: 0.24..0.76)
            let in_phone_outer = (0.19..=0.45).contains(&fx) && (0.23..=0.77).contains(&fy);
            let in_phone_inner = (0.24..=0.40).contains(&fx) && (0.30..=0.69).contains(&fy);
            if in_phone_outer && !in_phone_inner {
                r = 250.0;
                g = 250.0;
                b = 252.0;
                a = alpha_bg;
            }

            // Electric blue forward arrow on right (#2563EB -> bright #3B82F6 for crisp contrast on dark)
            let in_shaft = (0.49..=0.75).contains(&fx) && (0.45..=0.55).contains(&fy);
            let head_dx = fx - 0.63;
            let head_dy = (fy - 0.50).abs();
            let in_head = (0.63..=0.83).contains(&fx) && head_dy <= (0.83 - fx) * 0.95 && head_dx >= 0.0;
            if in_shaft || in_head {
                r = 59.0;
                g = 130.0;
                b = 246.0;
                a = alpha_bg;
            }

            let idx = ((y * size + x) * 4) as usize;
            rgba[idx] = r as u8;
            rgba[idx + 1] = g as u8;
            rgba[idx + 2] = b as u8;
            rgba[idx + 3] = (a * 255.0) as u8;
        }
    }

    // BITMAPINFOHEADER (40 bytes) + bottom-up BGRA pixels + AND mask
    let mask_row_bytes = (size.div_ceil(32) * 4) as usize;
    let mask_size = mask_row_bytes * size as usize;
    let mut dib = Vec::with_capacity(40 + rgba.len() + mask_size);

    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&s.to_le_bytes()); // biWidth
    dib.extend_from_slice(&(s * 2).to_le_bytes()); // biHeight (color + mask)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&((rgba.len() + mask_size) as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // Bottom-up BGRA
    for y in (0..size).rev() {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            dib.push(rgba[idx + 2]); // B
            dib.push(rgba[idx + 1]); // G
            dib.push(rgba[idx]); // R
            dib.push(rgba[idx + 3]); // A
        }
    }

    // AND mask (all 0 since alpha channel handles transparency)
    dib.resize(dib.len() + mask_size, 0u8);
    dib
}
