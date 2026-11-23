// SPDX-License-Identifier: AGPL-3.0-or-later
//! CPU reference of the compute shader (`shaders/yuv444_to_rgb.comp`): the same BT.709 full-range matrix. Used by
//! the tests to check the GPU output and the decoded test streams. Keep it in step with the shader.

use crate::PlaneData;

/// One pixel: 8-bit Y, Cb, Cr (full range) to 8-bit R, G, B (sRGB-encoded values, as the shader writes them).
pub fn ycbcr_to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    // The shader samples R8_UNORM: value / 255.
    // Neutral chroma is code 128 (128/255 after sampling), not 0.5.
    let y = y as f32 / 255.0;
    let cb = (cb as f32 - 128.0) / 255.0;
    let cr = (cr as f32 - 128.0) / 255.0;
    let rgb = [y + 1.5748 * cr, y - 0.187324 * cb - 0.468124 * cr, y + 1.8556 * cb];
    // The GPU stores to rgba8 with round-to-nearest.
    rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Converts one tile (three planes of the same size) to RGBA bytes, row by row.
pub fn tile_to_rgba(planes: &[PlaneData<'_>; 3]) -> Vec<u8> {
    let (w, h) = (planes[0].width as usize, planes[0].height as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        for x in 0..w {
            let s = |p: &PlaneData<'_>| p.data[row * p.stride + x];
            let [r, g, b] = ycbcr_to_rgb(s(&planes[0]), s(&planes[1]), s(&planes[2]));
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_stays_grey_and_extremes_clamp() {
        assert_eq!(ycbcr_to_rgb(0, 128, 128), [0, 0, 0]);
        assert_eq!(ycbcr_to_rgb(255, 128, 128), [255, 255, 255]);
        let [r, g, b] = ycbcr_to_rgb(128, 128, 128);
        assert!(r == g && g == b && (127..=129).contains(&r));
        assert_eq!(ycbcr_to_rgb(255, 255, 255)[0], 255); // clamped, not wrapped
    }

    #[test]
    fn bt709_red() {
        // Pure red in BT.709 full range: Y = 0.2126, Cb = 0.5 - 0.1146, Cr = 1.0 (8-bit: 54, 99, 255).
        let [r, g, b] = ycbcr_to_rgb(54, 99, 255);
        assert!(r >= 250 && g <= 4 && b <= 4, "{r} {g} {b}");
    }
}
