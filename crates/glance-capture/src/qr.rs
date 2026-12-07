//! QR code reading for the selected region (rqrr, runs off the UI thread).

use crate::geometry::Rect;

/// Greyscale copy of `region` from a top-down BGRA buffer `width` pixels wide.
pub fn grey(pixels: &[u8], width: i32, region: Rect) -> (usize, usize, Vec<u8>) {
    let (w, h) = (region.width().max(0) as usize, region.height().max(0) as usize);
    let mut out = Vec::with_capacity(w * h);
    for y in region.top..region.bottom {
        let row = (y * width + region.left) as usize * 4;
        for px in pixels[row..row + w * 4].chunks_exact(4) {
            // Rec. 601 luma from B, G, R.
            out.push(((px[0] as u32 * 29 + px[1] as u32 * 150 + px[2] as u32 * 77) >> 8) as u8);
        }
    }
    (w, h, out)
}

/// Text of the first QR code found; also tries the inverted image (light code on a dark background).
pub fn decode(w: usize, h: usize, grey: &[u8]) -> Option<String> {
    if w < 21 || h < 21 {
        return None;
    }
    for invert in [false, true] {
        let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
            let v = grey[y * w + x];
            if invert { 255 - v } else { v }
        });
        for grid in img.detect_grids() {
            if let Ok((_, text)) = grid.decode() {
                let text = text.trim_end_matches('\0').to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "https://example.com/glance?q=1";

    fn render(invert: bool) -> (usize, usize, Vec<u8>) {
        let code = qrcode::QrCode::new(TEXT.as_bytes()).unwrap();
        let n = code.width();
        let colors = code.to_colors();
        let (scale, quiet) = (5, 4);
        let side = (n + 2 * quiet) * scale;
        let (light, dark) = if invert { (20, 230) } else { (245, 15) };
        let mut out = vec![light; side * side];
        for my in 0..n {
            for mx in 0..n {
                if colors[my * n + mx] == qrcode::Color::Dark {
                    for y in 0..scale {
                        for x in 0..scale {
                            out[((my + quiet) * scale + y) * side + (mx + quiet) * scale + x] = dark;
                        }
                    }
                }
            }
        }
        (side, side, out)
    }

    #[test]
    fn reads_dark_and_light_codes() {
        for invert in [false, true] {
            let (w, h, g) = render(invert);
            assert_eq!(decode(w, h, &g).as_deref(), Some(TEXT), "invert {invert}");
        }
        assert_eq!(decode(100, 100, &vec![255; 10_000]), None);
    }

    #[test]
    fn grey_crops_bgra() {
        let mut px = vec![0u8; 4 * 4 * 4];
        px[(1 * 4 + 2) * 4..(1 * 4 + 2) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
        let (w, h, g) = grey(&px, 4, Rect::new(2, 1, 4, 3));
        assert_eq!((w, h), (2, 2));
        assert_eq!(g[0], 255);
        assert_eq!(g[1..], [0, 0, 0]);
    }
}
