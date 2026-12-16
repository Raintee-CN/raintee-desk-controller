use image::RgbaImage;

use crate::state::SomElement;
use crate::window_mgr::RedactedRegion;

#[inline]
fn blend_pixel(img: &mut RgbaImage, x: i32, y: i32, r: u8, g: u8, b: u8, alpha: u8) {
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let px = img.get_pixel_mut(x as u32, y as u32);
    if alpha == 255 {
        px.0 = [r, g, b, 255];
        return;
    }
    let a = alpha as u32;
    let inv = 255 - a;
    px.0[0] = ((r as u32 * a + px.0[0] as u32 * inv) / 255) as u8;
    px.0[1] = ((g as u32 * a + px.0[1] as u32 * inv) / 255) as u8;
    px.0[2] = ((b as u32 * a + px.0[2] as u32 * inv) / 255) as u8;
    px.0[3] = 255;
}

pub fn fill_rect_alpha(img: &mut RgbaImage, x0: i32, y0: i32, w: i32, h: i32, color: [u8; 4]) {
    let x_start = x0.max(0);
    let y_start = y0.max(0);
    let x_end = (x0 + w).min(img.width() as i32);
    let y_end = (y0 + h).min(img.height() as i32);
    for y in y_start..y_end {
        for x in x_start..x_end {
            blend_pixel(img, x, y, color[0], color[1], color[2], color[3]);
        }
    }
}

pub fn stroke_rect(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    thickness: i32,
    color: [u8; 4],
) {
    fill_rect_alpha(img, x0, y0, w, thickness, color);
    fill_rect_alpha(img, x0, y0 + h - thickness, w, thickness, color);
    fill_rect_alpha(img, x0, y0, thickness, h, color);
    fill_rect_alpha(img, x0 + w - thickness, y0, thickness, h, color);
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        '(' => [
            0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010,
        ],
        ')' => [
            0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000,
        ],
        '[' => [
            0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110,
        ],
        ']' => [
            0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110,
        ],
        ',' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00110, 0b00100, 0b01000,
        ],
        ':' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        _ => [0; 7],
    }
}

pub fn draw_text_scaled(
    img: &mut RgbaImage,
    x: i32,
    y: i32,
    text: &str,
    scale: i32,
    color: [u8; 4],
) {
    let mut cursor_x = x;
    for ch in text.chars() {
        let rows = glyph_5x7(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 == 1 {
                    fill_rect_alpha(
                        img,
                        cursor_x + rx * scale,
                        y + (ry as i32) * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
        cursor_x += 6 * scale;
    }
}

pub fn draw_badge(
    img: &mut RgbaImage,
    x: i32,
    y: i32,
    text: &str,
    scale: i32,
    bg: [u8; 4],
    border: [u8; 4],
    fg: [u8; 4],
) {
    let pad_x = 4 * scale;
    let pad_y = 3 * scale;
    let text_w = (text.chars().count() as i32) * 6 * scale - scale;
    let text_h = 7 * scale;
    let bw = text_w + pad_x * 2;
    let bh = text_h + pad_y * 2;

    let clamped_x = x.clamp(2, (img.width() as i32 - bw - 2).max(2));
    let clamped_y = y.clamp(2, (img.height() as i32 - bh - 2).max(2));

    fill_rect_alpha(img, clamped_x, clamped_y, bw, bh, bg);
    stroke_rect(img, clamped_x, clamped_y, bw, bh, 1.max(scale / 2), border);
    draw_text_scaled(img, clamped_x + pad_x, clamped_y + pad_y, text, scale, fg);
}

pub fn redact_privacy_regions(
    img: &mut RgbaImage,
    origin_x: i32,
    origin_y: i32,
    regions: &[RedactedRegion],
) {
    let iw = img.width() as i32;
    let ih = img.height() as i32;
    let block = 18i32;

    for reg in regions {
        let rx0 = (reg.x - origin_x).clamp(0, iw);
        let ry0 = (reg.y - origin_y).clamp(0, ih);
        let rx1 = (reg.x + reg.width - origin_x).clamp(0, iw);
        let ry1 = (reg.y + reg.height - origin_y).clamp(0, ih);
        if rx1 - rx0 < 4 || ry1 - ry0 < 4 {
            continue;
        }

        let mut by = ry0;
        while by < ry1 {
            let bh = (by + block).min(ry1) - by;
            let mut bx = rx0;
            while bx < rx1 {
                let bw = (bx + block).min(rx1) - bx;
                let mut sr = 0u64;
                let mut sg = 0u64;
                let mut sb = 0u64;
                let mut cnt = 0u64;
                for yy in (by..by + bh).step_by(3) {
                    for xx in (bx..bx + bw).step_by(3) {
                        let p = img.get_pixel(xx as u32, yy as u32);
                        sr += p.0[0] as u64;
                        sg += p.0[1] as u64;
                        sb += p.0[2] as u64;
                        cnt += 1;
                    }
                }
                let r = ((sr / cnt.max(1)) as u8) / 4 + 18;
                let g = ((sg / cnt.max(1)) as u8) / 4 + 20;
                let b = ((sb / cnt.max(1)) as u8) / 4 + 28;
                let stripe = (((bx + by) / block) & 1) == 0;
                let color = if stripe {
                    [r.saturating_add(16), g.saturating_add(8), b, 255]
                } else {
                    [r, g, b, 255]
                };
                fill_rect_alpha(img, bx, by, bw, bh, color);
                bx += block;
            }
            by += block;
        }

        stroke_rect(img, rx0, ry0, rx1 - rx0, ry1 - ry0, 3, [255, 115, 22, 245]);
        let cx = rx0 + ((rx1 - rx0) / 2) - 95;
        let cy = ry0 + ((ry1 - ry0) / 2) - 12;
        draw_badge(
            img,
            cx,
            cy,
            "[PRIVACY SHIELD]",
            2,
            [20, 14, 12, 238],
            [255, 115, 22, 255],
            [255, 190, 92, 255],
        );
    }
}

pub fn draw_coordinate_grid(
    img: &mut RgbaImage,
    origin_x: i32,
    origin_y: i32,
    phys_w: u32,
    phys_h: u32,
) {
    let iw = img.width() as i32;
    let ih = img.height() as i32;
    let scale_x = (iw as f64) / (phys_w.max(1) as f64);
    let scale_y = (ih as f64) / (phys_h.max(1) as f64);

    let step_phys = if phys_w <= 600 { 100 } else { 200 };
    let mut px = step_phys;
    while px < phys_w as i32 {
        let ix = ((px as f64) * scale_x).round() as i32;
        for y in 0..ih {
            let alpha = if y % 8 < 5 { 95 } else { 30 };
            blend_pixel(img, ix, y, 56, 189, 248, alpha);
        }
        let label = format!("{}", origin_x + px);
        draw_badge(
            img,
            ix - 18,
            4,
            &label,
            1,
            [10, 18, 32, 215],
            [56, 189, 248, 200],
            [186, 230, 253, 255],
        );
        px += step_phys;
    }

    let mut py = step_phys;
    while py < phys_h as i32 {
        let iy = ((py as f64) * scale_y).round() as i32;
        for x in 0..iw {
            let alpha = if x % 8 < 5 { 95 } else { 30 };
            blend_pixel(img, x, iy, 56, 189, 248, alpha);
        }
        let label = format!("{}", origin_y + py);
        draw_badge(
            img,
            4,
            iy - 6,
            &label,
            1,
            [10, 18, 32, 215],
            [56, 189, 248, 200],
            [186, 230, 253, 255],
        );
        py += step_phys;
    }
}

pub fn draw_som_elements(
    img: &mut RgbaImage,
    origin_x: i32,
    origin_y: i32,
    phys_w: u32,
    phys_h: u32,
    elements: &[SomElement],
) {
    let scale_x = (img.width() as f64) / (phys_w.max(1) as f64);
    let scale_y = (img.height() as f64) / (phys_h.max(1) as f64);

    let palette: [[u8; 4]; 4] = [
        [255, 115, 22, 235],
        [16, 185, 129, 235],
        [56, 189, 248, 235],
        [244, 63, 94, 235],
    ];

    for el in elements {
        let c = palette[(el.tag_id as usize) % palette.len()];
        let rx = (((el.x - origin_x) as f64) * scale_x).round() as i32;
        let ry = (((el.y - origin_y) as f64) * scale_y).round() as i32;
        let rw = (((el.width) as f64) * scale_x).round().max(8.0) as i32;
        let rh = (((el.height) as f64) * scale_y).round().max(8.0) as i32;

        stroke_rect(img, rx, ry, rw, rh, 2, c);
        let tag_txt = format!("{}", el.tag_id);
        let badge_y = if ry >= 16 { ry - 14 } else { ry + 1 };
        draw_badge(
            img,
            rx,
            badge_y,
            &tag_txt,
            1,
            [15, 15, 20, 242],
            c,
            [255, 255, 255, 255],
        );
    }
}

pub(crate) fn draw_pointer(img: &mut RgbaImage, cx: i32, cy: i32) {
    for py in 0..20 {
        for px in 0..15 {
            let in_main = px <= (py * 13) / 19 && py <= 15 + (px / 3);
            let notch = py > 13 && px > 5 && (py - 13) > (12 - px);
            if in_main && !notch {
                let is_border =
                    px == 0 || px == (py * 13) / 19 || py == 15 + (px / 3) || (py == 13 && px > 5);
                if is_border {
                    blend_pixel(img, cx + px, cy + py, 255, 255, 255, 255);
                    blend_pixel(img, cx + px + 1, cy + py + 1, 18, 12, 10, 190);
                } else {
                    blend_pixel(img, cx + px, cy + py, 255, 107, 26, 255);
                }
            }
        }
    }
}

pub fn draw_custom_ai_cursor(
    img: &mut RgbaImage,
    cursor_phys_x: i32,
    cursor_phys_y: i32,
    origin_x: i32,
    origin_y: i32,
    phys_w: u32,
    phys_h: u32,
) {
    let rel_x = cursor_phys_x - origin_x;
    let rel_y = cursor_phys_y - origin_y;
    if rel_x < 0 || rel_y < 0 || rel_x >= phys_w as i32 || rel_y >= phys_h as i32 {
        return;
    }

    let cx = (((rel_x as f64) * (img.width() as f64)) / (phys_w.max(1) as f64)).round() as i32;
    let cy = (((rel_y as f64) * (img.height() as f64)) / (phys_h.max(1) as f64)).round() as i32;

    let r_outer = 20i32;
    let r_inner = 9i32;
    for dy in -(r_outer + 3)..=(r_outer + 3) {
        for dx in -(r_outer + 3)..=(r_outer + 3) {
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if (d - r_outer as f64).abs() <= 1.6 {
                if dx.abs() > 3 && dy.abs() > 3 {
                    blend_pixel(img, cx + dx, cy + dy, 255, 115, 22, 235);
                }
            } else if (d - (r_outer as f64 + 2.2)).abs() <= 0.9 {
                if dx.abs() > 3 && dy.abs() > 3 {
                    blend_pixel(img, cx + dx, cy + dy, 12, 12, 16, 175);
                }
            } else if (d - r_inner as f64).abs() <= 1.2 {
                blend_pixel(img, cx + dx, cy + dy, 255, 245, 230, 240);
            } else if (d - (r_inner as f64 + 1.5)).abs() <= 0.8 {
                blend_pixel(img, cx + dx, cy + dy, 20, 12, 8, 200);
            }
        }
    }

    for t in 4..=14 {
        for (ox, oy) in [(t, 0), (-t, 0), (0, t), (0, -t)] {
            blend_pixel(img, cx + ox, cy + oy, 255, 130, 32, 250);
            if ox == 0 {
                blend_pixel(img, cx + ox - 1, cy + oy, 15, 15, 20, 180);
                blend_pixel(img, cx + ox + 1, cy + oy, 15, 15, 20, 180);
            } else {
                blend_pixel(img, cx + ox, cy + oy - 1, 15, 15, 20, 180);
                blend_pixel(img, cx + ox, cy + oy + 1, 15, 15, 20, 180);
            }
        }
    }

    draw_pointer(img, cx, cy);

    let label = format!("AI({}, {})", cursor_phys_x, cursor_phys_y);
    let badge_x = if cx + 145 < img.width() as i32 {
        cx + 22
    } else {
        cx - 140
    };
    let badge_y = if cy + 42 < img.height() as i32 {
        cy + 20
    } else {
        cy - 28
    };
    draw_badge(
        img,
        badge_x,
        badge_y,
        &label,
        1,
        [16, 14, 20, 232],
        [255, 125, 36, 255],
        [255, 232, 205, 255],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dpi::{CaptureTransform, CoordSpace, resolve_coordinates};

    #[test]
    fn test_visual_pipeline_and_region_coord_mapping() {
        let mut canvas = RgbaImage::from_fn(800, 600, |_, _| image::Rgba([24, 28, 38, 255]));
        draw_coordinate_grid(&mut canvas, 400, 300, 800, 600);
        draw_custom_ai_cursor(&mut canvas, 600, 450, 400, 300, 800, 600);

        let tf = CaptureTransform {
            monitor_index: 0,
            origin_x: 400,
            origin_y: 300,
            physical_width: 800,
            physical_height: 600,
            image_width: 800,
            image_height: 600,
        };
        let (px, py) = resolve_coordinates(200.0, 150.0, CoordSpace::Image, 0, Some(tf)).unwrap();
        assert_eq!((px, py), (600, 450));
    }
}
