//! The logo, drawn at any size.

// Accumulate the exact horizontal overlap of a span with each pixel.
fn add_span(row: &mut [f32], left: f32, right: f32) {
    let scale = row.len() as f32 / 64.0;
    let (left, right) = (left * scale, right * scale);
    let start = left.floor() as usize;
    for (i, coverage) in row[start..right.ceil() as usize].iter_mut().enumerate() {
        let x = (start + i) as f32;
        *coverage += right.min(x + 1.0) - left.max(x);
    }
}

// Cross sections of assets/logo/rewarp-mark.svg in its 64-unit viewBox.
fn add_mark(row: &mut [f32], y: f32) {
    if !(12.0..52.0).contains(&y) {
        return;
    }
    let shift = (y - 32.0).abs() * 0.75;
    add_span(row, 4.0 + shift, 16.0 + shift);

    // The second chevron shares its upper stroke with the bowl of the R.
    // The outer arc meets the diagonal leg at x = 48.
    let dy = y - 26.0;
    let join = (14.0_f32.powi(2) - 4.0_f32.powi(2)).sqrt();
    let right = if dy <= join {
        44.0 + (14.0 * 14.0 - dy * dy).sqrt()
    } else {
        48.0 + (dy - join) * 0.75
    };
    if dy.abs() < 5.0 {
        add_span(row, 22.0 + shift, 33.25 + (31.0 - y) * 0.75);
        add_span(row, 44.0 + (25.0 - dy * dy).sqrt(), right);
    } else {
        add_span(row, 22.0 + shift, right);
    }
}

/// The logo on its dark tile, `size` pixels wide, as RGBA.
pub fn render_icon_rgba(size: u32) -> Vec<u8> {
    render([236.0, 239.0], size)
}

/// The same in grey, for when nothing is recorded.
pub fn render_grey_icon_rgba(size: u32) -> Vec<u8> {
    render([102.0, 110.0], size)
}

/// `ink`: red and green of the logo, and blue.
fn render(ink: [f32; 2], size: u32) -> Vec<u8> {
    const SAMPLES: usize = 16;
    let size = size.max(1) as usize;
    let mut rgba = Vec::with_capacity(size * size * 4);
    let mut tile = vec![0.0; size];
    let mut mark = vec![0.0; size];
    for row in 0..size {
        tile.fill(0.0);
        mark.fill(0.0);
        for sample in 0..SAMPLES {
            let y = (row as f32 + (sample as f32 + 0.5) / SAMPLES as f32) * 64.0 / size as f32;
            let dy = ((y - 32.0).abs() - 18.0).max(0.0);
            let inset = 14.0 - (14.0 * 14.0 - dy * dy).sqrt();
            add_span(&mut tile, inset, 64.0 - inset);
            add_mark(&mut mark, y);
        }
        for (&alpha, &mark) in tile.iter().zip(&mark) {
            let t = if alpha > 0.0 { mark / alpha } else { 0.0 };
            let rg = (12.0 + (ink[0] - 12.0) * t).round() as u8;
            let b = (13.0 + (ink[1] - 13.0) * t).round() as u8;
            let a = (255.0 * alpha / SAMPLES as f32).round() as u8;
            rgba.extend_from_slice(&[rg, rg, b, a]);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, RgbaImage};

    /// The icon of the programs and of Setup.
    const ICON_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icon.ico");

    /// The way Windows has always kept small icons: rows from the bottom up,
    /// blue first, and then a mask that no longer counts.
    fn bitmap(size: u32) -> Vec<u8> {
        let header = [40, size, size * 2, 32 << 16 | 1, 0, 0, 0, 0, 0, 0];
        let mut bitmap: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
        for row in render_icon_rgba(size).chunks(size as usize * 4).rev() {
            bitmap.extend(row.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
        }
        bitmap.resize(bitmap.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
        bitmap
    }

    fn png(size: u32) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_raw(size, size, render_icon_rgba(size)).unwrap().write_to(&mut png, ImageFormat::Png).unwrap();
        png.into_inner()
    }

    fn ico_bytes() -> Vec<u8> {
        let mut pictures = vec![(256, png(256))];
        pictures.extend([64, 48, 40, 32, 24, 20, 16].map(|size| (size, bitmap(size))));
        let mut ico = vec![0, 0, 1, 0];
        ico.extend((pictures.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * pictures.len() as u32;
        for (size, picture) in &pictures {
            // 256 is written as 0; then one plane of 32 bits per pixel.
            ico.extend([*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
            ico.extend((picture.len() as u32).to_le_bytes());
            ico.extend(offset.to_le_bytes());
            offset += picture.len() as u32;
        }
        pictures.iter().for_each(|(_, picture)| ico.extend(picture));
        ico
    }

    // After a change of the logo:
    // cargo test --lib app_icon::tests::write_the_icon_file -- --ignored
    #[test]
    #[ignore = "writes assets/icon.ico"]
    fn write_the_icon_file() {
        std::fs::write(ICON_FILE, ico_bytes()).unwrap();
    }

    #[test]
    fn the_icon_file_is_the_logo() {
        assert!(std::fs::read(ICON_FILE).unwrap() == ico_bytes(), "write it again");
    }

    #[test]
    fn small_icon_preserves_the_chevrons_and_counter() {
        let icon = RgbaImage::from_raw(16, 16, render_icon_rgba(16)).unwrap();
        assert_eq!(icon[(0, 0)][3], 0);
        assert_eq!(icon[(2, 7)].0, [236, 236, 239, 255]);
        // The narrow diagonal gap includes partial coverage at 16px.
        assert!(icon[(5, 7)][0] < 64);
        assert_eq!(icon[(7, 7)].0, [236, 236, 239, 255]);
        assert_eq!(icon[(10, 6)].0, [12, 12, 13, 255]);
        let grey = RgbaImage::from_raw(16, 16, render_grey_icon_rgba(16)).unwrap();
        assert_eq!([grey[(2, 7)].0, grey[(10, 6)].0], [[102, 102, 110, 255], [12, 12, 13, 255]]);
    }

    // cargo test --lib app_icon::tests::write_logo_previews -- --ignored
    #[test]
    #[ignore = "writes PNGs to target"]
    fn write_logo_previews() {
        std::fs::create_dir_all("target").unwrap();
        for (size, path) in [
            (256, "target/logo-preview.png"),
            (32, "target/logo-preview-32.png"),
        ] {
            let rgba = render_icon_rgba(size);
            RgbaImage::from_raw(size, size, rgba)
                .unwrap()
                .save(path)
                .unwrap();
        }
    }
}
