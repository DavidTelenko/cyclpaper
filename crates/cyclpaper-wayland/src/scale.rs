//! Aspect-fill (cover) nearest-neighbor blitter from `cycl-core` `Argb32` frames to `wl_shm`
//! `Xrgb8888` / `Argb8888` byte buffers (little-endian `[B, G, R, A]`).

/// Copies `src` (`src_w × src_h`, `0xAARRGGBB` `u32` pixels) into `dst` (`dst_w × dst_h × 4`
/// bytes in `wl_shm` `Xrgb8888` little-endian layout), scaling to cover the destination while
/// preserving aspect ratio and centering the crop.
pub fn blit_cover_argb32(
    src: &[u32],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let expected_src = (src_w as usize).saturating_mul(src_h as usize);
    let expected_dst = (dst_w as usize)
        .saturating_mul(dst_h as usize)
        .saturating_mul(4);
    if src.len() < expected_src || dst.len() < expected_dst {
        return;
    }

    // Fast 1:1 path when dimensions match exactly.
    if src_w == dst_w && src_h == dst_h {
        for (chunk, &px) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.iter()) {
            *chunk = px.to_le_bytes();
        }
        return;
    }

    let sw = f64::from(src_w);
    let sh = f64::from(src_h);
    let dw = f64::from(dst_w);
    let dh = f64::from(dst_h);

    // Uniform scale factor that covers the entire destination (no letterboxing).
    let scale = (dw / sw).max(dh / sh);
    let vis_w = dw / scale;
    let vis_h = dh / scale;
    let off_x = (sw - vis_w) * 0.5;
    let off_y = (sh - vis_h) * 0.5;

    let max_sx = (src_w - 1) as usize;
    let max_sy = (src_h - 1) as usize;
    let x_map: Vec<usize> = (0..dst_w)
        .map(|dx| {
            let sx = off_x + (f64::from(dx) + 0.5) / scale;
            (sx.floor().max(0.0) as usize).min(max_sx)
        })
        .collect();

    let row_bytes = dst_w as usize * 4;
    let src_stride = src_w as usize;
    for dy in 0..dst_h as usize {
        let sy = ((off_y + (dy as f64 + 0.5) / scale).floor().max(0.0) as usize).min(max_sy);
        let src_row = &src[sy * src_stride..(sy + 1) * src_stride];
        let dst_row = &mut dst[dy * row_bytes..(dy + 1) * row_bytes];
        for (chunk, &sx) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(&x_map) {
            *chunk = src_row[sx].to_le_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_copies_little_endian_argb32() {
        let src = [0xFF11_2233, 0xFF44_5566];
        let mut dst = [0u8; 8];
        blit_cover_argb32(&src, 2, 1, &mut dst, 2, 1);
        assert_eq!(dst, [0x33, 0x22, 0x11, 0xFF, 0x66, 0x55, 0x44, 0xFF]);
    }

    #[test]
    fn cover_centers_crop_for_wider_destination() {
        // 2x4 source (top half red, middle green, bottom blue) into 4x4 dst:
        // scale = max(4/2, 4/4) = 2.0, so vis_h = 2.0 centered at rows 1..3.
        let red = 0xFFFF_0000;
        let green = 0xFF00_FF00;
        let blue = 0xFF00_00FF;
        let src = [
            red, red, // row 0 (cropped)
            green, green, // row 1 (visible)
            green, green, // row 2 (visible)
            blue, blue, // row 3 (cropped)
        ];
        let mut dst = vec![0u8; 4 * 4 * 4];
        blit_cover_argb32(&src, 2, 4, &mut dst, 4, 4);
        for &chunk in dst.as_chunks::<4>().0 {
            assert_eq!(u32::from_le_bytes(chunk), green);
        }
    }

    #[test]
    fn zero_dimensions_are_noop() {
        let mut dst = [9u8; 4];
        blit_cover_argb32(&[0], 0, 1, &mut dst, 1, 1);
        assert_eq!(dst, [9u8; 4]);
    }
}
