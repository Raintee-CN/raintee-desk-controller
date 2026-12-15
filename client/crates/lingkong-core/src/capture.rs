use anyhow::{Context, Result, bail};
use base64::Engine;
use image::{ImageFormat, RgbaImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SRCCOPY, SelectObject,
};

use crate::dpi::{CaptureTransform, get_cursor_pos, list_monitors};
use crate::renderer::{
    draw_coordinate_grid, draw_custom_ai_cursor, draw_som_elements, redact_privacy_regions,
};
use crate::state::{LingKongState, SomElement};
use crate::uia::extract_som_elements;
use crate::window_mgr::{RedactedRegion, find_redacted_regions};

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
        let hbm = CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
            .context("CreateDIBSection failed")?;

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

        let result = if blt_ok.is_ok() && !bits_ptr.is_null() {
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

pub fn capture_annotated_sync(
    state: &LingKongState,
    opts: &ScreenshotOptions,
) -> Result<ScreenshotResult> {
    let monitors = list_monitors()?;
    let mon = monitors
        .get(opts.monitor)
        .or_else(|| monitors.first())
        .cloned()
        .context("No monitor available")?;

    // Resolve either full monitor or 1:1 zoomed region bounds
    let (cap_x, cap_y, cap_w, cap_h) = if let Some(reg) = opts.region {
        let rx = reg.x.clamp(mon.x, mon.x + mon.width as i32 - 16);
        let ry = reg.y.clamp(mon.y, mon.y + mon.height as i32 - 16);
        let rw = reg
            .width
            .clamp(32, ((mon.x + mon.width as i32 - rx).max(32)) as u32);
        let rh = reg
            .height
            .clamp(32, ((mon.y + mon.height as i32 - ry).max(32)) as u32);
        (rx, ry, rw, rh)
    } else {
        (mon.x, mon.y, mon.width, mon.height)
    };

    let mut img = capture_raw_gdi(cap_x, cap_y, cap_w, cap_h)?;
    let (cursor_x, cursor_y) = get_cursor_pos().unwrap_or((cap_x + 100, cap_y + 100));

    let cfg = state.config.read().clone();
    let rules = state.privacy_rules.read().clone();
    let redacted_regions: Vec<RedactedRegion> =
        find_redacted_regions(&rules, cfg.privacy_shield_enabled);
    if !redacted_regions.is_empty() {
        redact_privacy_regions(&mut img, cap_x, cap_y, &redacted_regions);
    }

    let max_w = opts.max_width.unwrap_or(cap_w).max(240);
    if img.width() > max_w {
        let ratio = (max_w as f64) / (img.width() as f64);
        let new_h = ((img.height() as f64) * ratio).round().max(120.0) as u32;
        img = image::imageops::resize(&img, max_w, new_h, FilterType::Triangle);
    }

    let mut som_elements = Vec::new();
    match opts.overlay {
        OverlayAnnotation::None => {}
        OverlayAnnotation::Grid => {
            draw_coordinate_grid(&mut img, cap_x, cap_y, cap_w, cap_h);
        }
        OverlayAnnotation::Som => {
            som_elements = extract_som_elements(cap_x, cap_y, cap_w, cap_h, &redacted_regions, 65)
                .unwrap_or_default();
            draw_som_elements(&mut img, cap_x, cap_y, cap_w, cap_h, &som_elements);
            *state.last_som_elements.write() = som_elements.clone();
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
    *state.last_capture_transform.write() = Some(transform);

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
            // Fast direct RGBA -> RGB pack for lossy JPEG (5x-10x smaller & 3x-5x faster than lossless WebP)
            let raw_rgba = img.as_raw();
            let mut rgb = Vec::with_capacity((image_width as usize) * (image_height as usize) * 3);
            for px in raw_rgba.chunks_exact(4) {
                rgb.push(px[0]);
                rgb.push(px[1]);
                rgb.push(px[2]);
            }
            let mut enc = JpegEncoder::new_with_quality(&mut encoded, quality);
            enc.encode(
                &rgb,
                image_width,
                image_height,
                image::ExtendedColorType::Rgb8,
            )
            .context("Failed to encode JPEG screenshot")?;
            ("image/jpeg".to_string(), "jpg")
        }
    };
    let encoded_bytes = encoded.len();

    let snap = state.snapshot();
    let mut saved_frame_path = None;
    if cfg.flight_recorder_enabled && snap.active {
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
        .map(|r| format!("{} ({})", r.title, r.matched_rule))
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
