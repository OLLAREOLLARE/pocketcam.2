pub fn fill_standby_nv12(buf: &mut Vec<u8>, width: u32, height: u32, tick: u64) {
    let y_len = (width * height) as usize;
    let uv_len = y_len / 2;
    let total = y_len + uv_len;
    if buf.len() != total {
        buf.resize(total, 0);
    }

    // Dark slate background in BT.601 YUV (Y=24, U=130, V=126)
    buf[..y_len].fill(24);
    for uv in buf[y_len..].chunks_exact_mut(2) {
        uv[0] = 130;
        uv[1] = 126;
    }

    // Draw a subtle animated horizontal scan pulse & centered camera reticle
    let pulse_y = ((tick * 3) % height as u64) as u32;
    for dy in 0..4u32 {
        let py = (pulse_y + dy).min(height.saturating_sub(1));
        let row = (py * width) as usize;
        buf[row..row + width as usize].fill(38);
    }

    // Center box outline
    let cx = width / 2;
    let cy = height / 2;
    let bw = (width / 6).max(40);
    let bh = (height / 6).max(30);
    let x0 = cx.saturating_sub(bw);
    let x1 = (cx + bw).min(width - 1);
    let y0 = cy.saturating_sub(bh);
    let y1 = (cy + bh).min(height - 1);

    for x in x0..=x1 {
        buf[(y0 * width + x) as usize] = 160;
        buf[(y1 * width + x) as usize] = 160;
    }
    for y in y0..=y1 {
        buf[(y * width + x0) as usize] = 160;
        buf[(y * width + x1) as usize] = 160;
    }
}

/// Fast nearest-neighbor resize for NV12 images when iPhone capture resolution differs
/// from the virtual camera's negotiated stream resolution.
pub fn resize_nv12(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst: &mut Vec<u8>,
    dst_w: u32,
    dst_h: u32,
) {
    if src_w == dst_w && src_h == dst_h && src.len() >= (src_w * src_h * 3 / 2) as usize {
        dst.resize(src.len(), 0);
        dst.copy_from_slice(src);
        return;
    }

    let dst_y_len = (dst_w * dst_h) as usize;
    let dst_total = dst_y_len + dst_y_len / 2;
    if dst.len() != dst_total {
        dst.resize(dst_total, 0);
    }

    let src_y_len = (src_w * src_h) as usize;
    if src.len() < src_y_len + src_y_len / 2 || src_w == 0 || src_h == 0 {
        return;
    }

    // Preserve aspect ratio with letterboxing/pillarboxing so portrait iPhone video
    // never looks stretched on a 16:9 webcam stream.
    let scale_x = dst_w as f32 / src_w as f32;
    let scale_y = dst_h as f32 / src_h as f32;
    let scale = scale_x.min(scale_y);
    let fit_w = ((src_w as f32 * scale) as u32).clamp(2, dst_w) & !1;
    let fit_h = ((src_h as f32 * scale) as u32).clamp(2, dst_h) & !1;
    let off_x = ((dst_w - fit_w) / 2) & !1;
    let off_y = ((dst_h - fit_h) / 2) & !1;

    dst[..dst_y_len].fill(16);
    dst[dst_y_len..].fill(128);

    for dy in 0..fit_h {
        let sy = (dy * src_h) / fit_h;
        let dst_row = ((off_y + dy) * dst_w + off_x) as usize;
        let src_row = (sy * src_w) as usize;
        for dx in 0..fit_w {
            let sx = (dx * src_w) / fit_w;
            dst[dst_row + dx as usize] = src[src_row + sx as usize];
        }
    }

    let src_uv = &src[src_y_len..];
    let dst_uv = &mut dst[dst_y_len..];
    let fit_uv_h = fit_h / 2;
    let fit_uv_w = fit_w / 2;
    let off_uv_x = off_x / 2;
    let off_uv_y = off_y / 2;
    let src_uv_h = src_h / 2;
    let src_uv_w = src_w / 2;

    for dy in 0..fit_uv_h {
        let sy = (dy * src_uv_h) / fit_uv_h;
        let dst_row = ((off_uv_y + dy) * dst_w + off_uv_x * 2) as usize;
        let src_row = (sy * src_uv_w * 2) as usize;
        for dx in 0..fit_uv_w {
            let sx = ((dx * src_uv_w) / fit_uv_w) * 2;
            let d = dst_row + (dx * 2) as usize;
            let s = src_row + sx as usize;
            dst_uv[d] = src_uv[s];
            dst_uv[d + 1] = src_uv[s + 1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standby_frame_has_exact_nv12_size() {
        let mut buf = Vec::new();
        fill_standby_nv12(&mut buf, 1920, 1080, 10);
        assert_eq!(buf.len(), 1920 * 1080 * 3 / 2);
    }

    #[test]
    fn resize_portrait_to_landscape_preserves_size() {
        let mut src = Vec::new();
        fill_standby_nv12(&mut src, 1080, 1920, 1);
        let mut dst = Vec::new();
        resize_nv12(&src, 1080, 1920, &mut dst, 1920, 1080);
        assert_eq!(dst.len(), 1920 * 1080 * 3 / 2);
    }
}
