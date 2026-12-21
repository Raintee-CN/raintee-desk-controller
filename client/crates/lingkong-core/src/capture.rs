use anyhow::{Context, Result, bail};
use base64::Engine;
use image::{ImageFormat, RgbaImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SRCCOPY, SelectObject,
};

use crate::dpi::{
    CaptureTransform, MonitorInfo, enumerate_monitors, get_cursor_pos, list_monitors,
};
use crate::renderer::{
    draw_coordinate_grid, draw_custom_ai_cursor, draw_pointer, draw_som_elements, fill_rect_alpha,
    redact_privacy_regions,
};
use crate::state::{LingKongState, SomElement};
use crate::uia::extract_som_elements;
use crate::window_mgr::{RedactedRegion, SharedWindows, find_redacted_regions, shared_windows};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayAnnotation {
    None,
    Grid,
    Som,
}

impl Default for OverlayAnnotation {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CaptureRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotOptions {
    #[serde(default)]
    pub monitor: usize,
    #[serde(default = "default_format")]
    pub format: String,
    pub max_width: Option<u32>,
    /// JPEG lossy quality (30..=95, default 75; remote auto-adapts to 70)
    pub quality: Option<u8>,
    #[serde(default = "default_true")]
    pub draw_cursor: bool,
    #[serde(default)]
    pub overlay: OverlayAnnotation,
    /// Optional 1:1 native-resolution crop region (in physical desktop coordinates)
    pub region: Option<CaptureRegion>,
}

fn default_format() -> String {
    "jpeg".into()
}
fn default_true() -> bool {
    true
}

impl Default for ScreenshotOptions {
    fn default() -> Self {
        Self {
            monitor: 0,
            format: "jpeg".into(),
            max_width: Some(1280),
            quality: Some(75),
            draw_cursor: true,
            overlay: OverlayAnnotation::None,
            region: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotResult {
    pub mime_type: String,
    pub base64_data: String,
    pub encoded_bytes: usize,
    pub monitor_index: usize,
    pub physical_width: u32,
    pub physical_height: u32,
    pub image_width: u32,
    pub image_height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub redacted_windows: Vec<String>,
    pub som_elements: Vec<SomElement>,
    pub saved_frame_path: Option<String>,
}

fn capture_raw_gdi(x: i32, y: i32, width: u32, height: u32) -> Result<RgbaImage> {
    if width == 0 || height == 0 {
        bail!("Invalid capture dimensions");
    }
    unsafe {
        let hdc_screen = GetDC(None);
        if hdc_screen.is_invalid() {
            bail!("GetDC(None) failed");
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem.is_invalid() {
            let _ = ReleaseDC(None, hdc_screen);
            bail!("CreateCompatibleDC failed");
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm = match CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
            Ok(bitmap) => bitmap,
            Err(e) => {
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(None, hdc_screen);
                return Err(e).context("CreateDIBSection failed");
            }
        };

        let old_obj = SelectObject(hdc_mem, hbm);
        let blt_ok = BitBlt(
            hdc_mem,
            0,
            0,
            width as i32,
            height as i32,
            hdc_screen,
            x,
            y,
            SRCCOPY,
        );

        let result = if !old_obj.is_invalid()
            && blt_ok.is_ok()
            && GdiFlush().as_bool()
            && !bits_ptr.is_null()
        {
            let byte_len = (width as usize) * (height as usize) * 4;
            let src = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len);
            let mut rgba = vec![0u8; byte_len];
            for (dst_px, src_px) in rgba.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                dst_px[0] = src_px[2];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[0];
                dst_px[3] = 255;
            }
            RgbaImage::from_raw(width, height, rgba).context("Failed to construct RgbaImage")
        } else {
            let err = windows::Win32::Foundation::GetLastError();
            Err(anyhow::anyhow!(
                "BitBlt 屏幕捕获被系统限制 ({:?})：请确认 lingkong.exe 直接运行在交互式桌面会话而非 UI 隔离沙箱中",
                err
            ))
        };

        let _ = SelectObject(hdc_mem, old_obj);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(hdc_mem);
        let _ = ReleaseDC(None, hdc_screen);

        result
    }
}

fn scale_to_width(img: RgbaImage, max_width: u32, filter: FilterType) -> RgbaImage {
    if img.width() <= max_width {
        return img;
    }
    let ratio = max_width as f64 / img.width() as f64;
    let new_h = (img.height() as f64 * ratio).round().max(1.0) as u32;
    image::imageops::resize(&img, max_width, new_h, filter)
}

fn encode_jpeg(img: &RgbaImage, quality: u8, output: &mut Vec<u8>) -> Result<()> {
    let mut rgb = Vec::with_capacity(img.as_raw().len() / 4 * 3);
    for px in img.as_raw().chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    JpegEncoder::new_with_quality(output, quality)
        .encode(
            &rgb,
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .context("Failed to encode JPEG screenshot")
}

fn selected_monitor(monitors: &[MonitorInfo], monitor: usize) -> Result<&MonitorInfo> {
    monitors
        .get(monitor)
        .context("所选显示器不可用，请重新选择")
}

fn shared_snapshot(state: &LingKongState) -> Result<SharedWindows> {
    let rules = if state.config.read().privacy_shield_enabled {
        state.privacy_rules.read().clone()
    } else {
        Vec::new()
    };
    shared_windows(&rules)
}

struct SharedPixels {
    image: RgbaImage,
    cursor: (i32, i32),
    masks: Vec<RedactedRegion>,
    foreground: Option<isize>,
}

fn shared_pixels(
    state: &LingKongState,
    mon: &MonitorInfo,
    bounds: CaptureRegion,
) -> Result<SharedPixels> {
    // A protected window may move or close during BitBlt. Mask both observations.
    let before = shared_snapshot(state)?;
    let image = capture_raw_gdi(bounds.x, bounds.y, bounds.width, bounds.height)?;
    let cursor = get_cursor_pos()?;
    let after = shared_snapshot(state)?;
    let foreground = before.foreground.filter(|&id| after.foreground == Some(id));
    let mut masks = before.masks;
    masks.extend(after.masks);
    masks.sort_by_key(|r| (r.x, r.y, r.width, r.height));
    masks.dedup_by_key(|r| (r.x, r.y, r.width, r.height));
    let current = enumerate_monitors()?;
    let after = selected_monitor(&current, mon.index)?;
    if (mon.x, mon.y, mon.width, mon.height, &mon.name)
        != (after.x, after.y, after.width, after.height, &after.name)
    {
        bail!("显示器布局已变更，请重新确认共享画面");
    }
    Ok(SharedPixels {
        image,
        cursor,
        masks,
        foreground,
    })
}

fn mask_shared(img: &mut RgbaImage, x: i32, y: i32, masks: &[RedactedRegion]) {
    // Cover every pixel (including narrow slices at display boundaries) before resampling.
    for region in masks {
        fill_rect_alpha(
            img,
            region.x - x,
            region.y - y,
            region.width,
            region.height,
            [25, 33, 47, 255],
        );
    }
}

/// The caller must check consent both before capturing and before delivering the frame.
/// Preview never updates AI coordinates, enumerates SoM controls, or writes recordings.
pub fn capture_preview_sync(
    state: &LingKongState,
    monitor: usize,
    max_width: u32,
) -> Result<(ScreenshotResult, Vec<u8>)> {
    let monitors = enumerate_monitors()?;
    let mon = selected_monitor(&monitors, monitor)?;
    let frame = shared_pixels(state, mon, capture_bounds(mon, None))?;
    render_preview(mon, frame.image, frame.cursor, &frame.masks, max_width)
}

fn render_preview(
    mon: &MonitorInfo,
    mut img: RgbaImage,
    (cursor_x, cursor_y): (i32, i32),
    masks: &[RedactedRegion],
    max_width: u32,
) -> Result<(ScreenshotResult, Vec<u8>)> {
    mask_shared(&mut img, mon.x, mon.y, masks);
    let mut img = scale_to_width(img, max_width.clamp(240, 1920), FilterType::Nearest);
    let (image_width, image_height) = img.dimensions();
    let dx = i64::from(cursor_x) - i64::from(mon.x);
    let dy = i64::from(cursor_y) - i64::from(mon.y);
    if (0..i64::from(mon.width)).contains(&dx) && (0..i64::from(mon.height)).contains(&dy) {
        let x = dx * i64::from(image_width) / i64::from(mon.width);
        let y = dy * i64::from(image_height) / i64::from(mon.height);
        draw_pointer(&mut img, x as i32, y as i32);
    }
    let mut encoded = Vec::with_capacity(96 * 1024);
    encode_jpeg(&img, 70, &mut encoded)?;
    Ok((
        ScreenshotResult {
            mime_type: "image/jpeg".into(),
            base64_data: String::new(),
            encoded_bytes: encoded.len(),
            monitor_index: mon.index,
            physical_width: mon.width,
            physical_height: mon.height,
            image_width,
            image_height,
            origin_x: mon.x,
            origin_y: mon.y,
            cursor_x,
            cursor_y,
            // Titles, matching rules, and local recording paths must not be sent to viewers.
            redacted_windows: Vec::new(),
            som_elements: Vec::new(),
            saved_frame_path: None,
        },
        encoded,
    ))
}

pub fn capture_annotated_sync(
    state: &LingKongState,
    opts: &ScreenshotOptions,
) -> Result<ScreenshotResult> {
    capture_ai(state, opts, false)
}

/// Authorized remote AI screenshots retain their own transform and optional SoM labels.
pub fn capture_shared_ai_sync(
    state: &LingKongState,
    opts: &ScreenshotOptions,
) -> Result<ScreenshotResult> {
    // Never leave labels from a previous frame usable after a failed capture
    // or a switch to an unlabelled screenshot. Preview never enters this path.
    state.last_som_elements.write().clear();
    capture_ai(state, opts, true)
}

fn capture_bounds(mon: &MonitorInfo, region: Option<CaptureRegion>) -> CaptureRegion {
    if let Some(reg) = region {
        // Clamp the minimum crop size as well as the origin to the selected monitor.
        let dx = (reg.x.saturating_sub(mon.x).max(0) as u32).min(mon.width.saturating_sub(32));
        let dy = (reg.y.saturating_sub(mon.y).max(0) as u32).min(mon.height.saturating_sub(32));
        CaptureRegion {
            x: mon.x + dx as i32,
            y: mon.y + dy as i32,
            width: reg.width.max(32).min(mon.width - dx),
            height: reg.height.max(32).min(mon.height - dy),
        }
    } else {
        CaptureRegion {
            x: mon.x,
            y: mon.y,
            width: mon.width,
            height: mon.height,
        }
    }
}

fn capture_ai(
    state: &LingKongState,
    opts: &ScreenshotOptions,
    shared: bool,
) -> Result<ScreenshotResult> {
    let monitors = if shared {
        enumerate_monitors()?
    } else {
        list_monitors()?
    };
    let mon = if shared {
        selected_monitor(&monitors, opts.monitor)?
    } else {
        monitors
            .get(opts.monitor)
            .or_else(|| monitors.first())
            .context("No monitor available")?
    };
    let bounds = capture_bounds(mon, opts.region);
    let CaptureRegion {
        x: cap_x,
        y: cap_y,
        width: cap_w,
        height: cap_h,
    } = bounds;

    let (shield_enabled, record_frame) = {
        let cfg = state.config.read();
        (
            cfg.privacy_shield_enabled,
            !shared && cfg.flight_recorder_enabled,
        )
    };
    let (mut img, (cursor_x, cursor_y), redacted_regions, foreground) = if shared {
        let mut frame = shared_pixels(state, mon, bounds)?;
        mask_shared(&mut frame.image, cap_x, cap_y, &frame.masks);
        (frame.image, frame.cursor, frame.masks, frame.foreground)
    } else {
        let mut pixels = capture_raw_gdi(cap_x, cap_y, cap_w, cap_h)?;
        let cursor = get_cursor_pos().unwrap_or((cap_x + 100, cap_y + 100));
        let rules = state.privacy_rules.read().clone();
        let regions = find_redacted_regions(&rules, shield_enabled);
        redact_privacy_regions(&mut pixels, cap_x, cap_y, &regions);
        (pixels, cursor, regions, None)
    };

    let max_w = opts.max_width.unwrap_or(cap_w).max(240);
    img = scale_to_width(img, max_w, FilterType::Triangle);

    let mut som_elements = Vec::new();
    match opts.overlay {
        OverlayAnnotation::None => {}
        OverlayAnnotation::Grid => {
            draw_coordinate_grid(&mut img, cap_x, cap_y, cap_w, cap_h);
        }
        OverlayAnnotation::Som if shared && foreground.is_none() => {}
        OverlayAnnotation::Som => {
            som_elements = extract_som_elements(cap_x, cap_y, cap_w, cap_h, &redacted_regions, 65)
                .unwrap_or_default();
            if shared {
                // A partially obscured control can still expose text via UI Automation.
                let latest = shared_snapshot(state)?;
                if foreground != latest.foreground {
                    som_elements.clear();
                } else {
                    som_elements.retain(|e| {
                        !redacted_regions
                            .iter()
                            .chain(&latest.masks)
                            .any(|r| overlaps_mask(e, r))
                    });
                }
            }
            draw_som_elements(&mut img, cap_x, cap_y, cap_w, cap_h, &som_elements);
        }
    }

    if opts.draw_cursor {
        draw_custom_ai_cursor(&mut img, cursor_x, cursor_y, cap_x, cap_y, cap_w, cap_h);
    }

    let image_width = img.width();
    let image_height = img.height();

    let transform = CaptureTransform {
        monitor_index: mon.index,
        origin_x: cap_x,
        origin_y: cap_y,
        physical_width: cap_w,
        physical_height: cap_h,
        image_width,
        image_height,
    };

    let fmt_lower = opts.format.to_ascii_lowercase();
    let quality = opts.quality.unwrap_or(75).clamp(30, 95);
    let mut encoded = Vec::with_capacity(96 * 1024);

    let (mime_type, ext) = match fmt_lower.as_str() {
        "png" => {
            img.write_to(&mut Cursor::new(&mut encoded), ImageFormat::Png)
                .context("Failed to encode PNG screenshot")?;
            ("image/png".to_string(), "png")
        }
        "webp" => {
            img.write_to(&mut Cursor::new(&mut encoded), ImageFormat::WebP)
                .context("Failed to encode WebP screenshot")?;
            ("image/webp".to_string(), "webp")
        }
        _ => {
            encode_jpeg(&img, quality, &mut encoded)?;
            ("image/jpeg".to_string(), "jpg")
        }
    };
    let encoded_bytes = encoded.len();

    // Publish target metadata only once the corresponding capture was successful.
    *state.last_capture_transform.write() = Some(transform);
    if opts.overlay == OverlayAnnotation::Som {
        *state.last_som_elements.write() = som_elements.clone();
    }
    let mut saved_frame_path = None;
    if let Some(snap) = record_frame.then(|| state.snapshot()).filter(|s| s.active) {
        if let Ok(path) = state.recorder.save_frame_and_event(
            &snap.session_id,
            "screenshot",
            serde_json::json!({
                "monitor": mon.index,
                "origin": [cap_x, cap_y],
                "image_size": [image_width, image_height],
                "cursor": [cursor_x, cursor_y],
                "overlay": opts.overlay,
                "som_count": som_elements.len(),
                "is_region_crop": opts.region.is_some(),
            }),
            &encoded,
            ext,
        ) {
            saved_frame_path = Some(path.to_string_lossy().to_string());
        }
    }

    let base64_data = base64::engine::general_purpose::STANDARD.encode(&encoded);
    let redacted_windows = redacted_regions
        .into_iter()
        .map(|r| {
            if shared {
                "已遮挡".to_owned()
            } else {
                format!("{} ({})", r.title, r.matched_rule)
            }
        })
        .collect();

    Ok(ScreenshotResult {
        mime_type,
        base64_data,
        encoded_bytes,
        monitor_index: mon.index,
        physical_width: cap_w,
        physical_height: cap_h,
        image_width,
        image_height,
        origin_x: cap_x,
        origin_y: cap_y,
        cursor_x,
        cursor_y,
        redacted_windows,
        som_elements,
        saved_frame_path,
    })
}

fn overlaps_mask(e: &SomElement, r: &RedactedRegion) -> bool {
    e.x < r.x.saturating_add(r.width)
        && e.x.saturating_add(e.width) > r.x
        && e.y < r.y.saturating_add(r.height)
        && e.y.saturating_add(e.height) > r.y
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn display() -> MonitorInfo {
        MonitorInfo {
            index: 1,
            name: "test".into(),
            x: -640,
            y: 48,
            width: 640,
            height: 320,
            dpi_x: 144,
            scale_factor: 1.5,
            is_primary: false,
        }
    }

    fn decode(frame: &ScreenshotResult) -> image::RgbImage {
        let data = base64::engine::general_purpose::STANDARD
            .decode(&frame.base64_data)
            .unwrap();
        assert_eq!(data.len(), frame.encoded_bytes);
        image::load_from_memory_with_format(&data, ImageFormat::Jpeg)
            .unwrap()
            .to_rgb8()
    }

    #[test]
    fn preview_never_substitutes_a_missing_monitor() {
        assert!(selected_monitor(&[], 0).is_err());
        assert!(selected_monitor(&[display()], 1).is_err());
    }

    #[test]
    fn shared_som_hides_control_even_if_only_one_pixel_is_masked() {
        let element = SomElement {
            tag_id: 1,
            role: "Button".into(),
            name: "sample".into(),
            x: -100,
            y: 8,
            width: 100,
            height: 20,
            center_x: -50,
            center_y: 18,
        };
        let mut mask = RedactedRegion {
            title: String::new(),
            process_name: String::new(),
            matched_rule: String::new(),
            x: -1,
            y: 27,
            width: 30,
            height: 40,
        };
        assert!(overlaps_mask(&element, &mask));
        mask.x = 0;
        assert!(!overlaps_mask(&element, &mask));
    }

    #[test]
    fn shared_region_near_monitor_edge_stays_on_selected_display() {
        let mon = display();
        let bounds = capture_bounds(
            &mon,
            Some(CaptureRegion {
                x: -1,
                y: 366,
                width: u32::MAX,
                height: 1,
            }),
        );
        assert_eq!((bounds.x, bounds.y), (-32, 336));
        assert_eq!((bounds.width, bounds.height), (32, 32));
        let mut img = RgbaImage::from_pixel(32, 32, Rgba([255; 4]));
        mask_shared(
            &mut img,
            bounds.x,
            bounds.y,
            &[RedactedRegion {
                title: String::new(),
                process_name: String::new(),
                matched_rule: String::new(),
                x: -1,
                y: 367,
                width: 100,
                height: 100,
            }],
        );
        assert_eq!(img.get_pixel(31, 31).0, [25, 33, 47, 255]);
        assert_eq!(img.get_pixel(30, 31).0, [255; 4]);
    }

    #[test]
    fn preview_masks_before_resizing_and_sends_no_metadata_about_protected_windows() {
        let mon = display();
        let mask = RedactedRegion {
            title: "private test title".into(),
            process_name: "test".into(),
            matched_rule: "private test rule".into(),
            x: mon.x - 24,
            y: mon.y,
            width: 344,
            height: mon.height as i32,
        };
        let pixels = RgbaImage::from_pixel(mon.width, mon.height, Rgba([255; 4]));
        let (mut frame, pixels) = render_preview(&mon, pixels, (0, 64), &[mask], 320).unwrap();
        frame.base64_data = base64::engine::general_purpose::STANDARD.encode(pixels);
        assert_eq!(frame.monitor_index, 1);
        assert_eq!((frame.origin_x, frame.origin_y), (-640, 48));
        assert_eq!((frame.physical_width, frame.physical_height), (640, 320));
        assert_eq!((frame.image_width, frame.image_height), (320, 160));
        assert!(frame.redacted_windows.is_empty());
        assert!(frame.som_elements.is_empty());
        assert!(frame.saved_frame_path.is_none());
        assert_eq!(frame.mime_type, "image/jpeg");
        let pixels = decode(&frame);
        assert!(pixels.get_pixel(32, 50)[0] < 50);
        assert!(pixels.get_pixel(240, 50)[0] > 240);
    }

    #[test]
    fn preview_uses_its_own_display_transform_and_does_not_draw_a_phantom_cursor() {
        let mon = display();
        let pixels = RgbaImage::from_pixel(mon.width, mon.height, Rgba([0, 0, 0, 255]));
        let (_, local) = render_preview(&mon, pixels.clone(), (-320, 208), &[], 320).unwrap();
        let (_, outside) = render_preview(&mon, pixels, (0, 208), &[], 320).unwrap();
        let img = image::load_from_memory(&local).unwrap().to_rgb8();
        assert!(img.get_pixel(161, 85)[0] > 128);
        assert!(
            image::load_from_memory(&outside)
                .unwrap()
                .to_rgb8()
                .pixels()
                .all(|px| px[0] < 10)
        );
    }
}
