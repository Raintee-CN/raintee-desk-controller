use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
    pub dpi_x: u32,
    pub scale_factor: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct VirtualDesktopBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CaptureTransform {
    pub monitor_index: usize,
    pub origin_x: i32,
    pub origin_y: i32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub image_width: u32,
    pub image_height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordSpace {
    Screen,
    Image,
    #[serde(rename = "normalized_1000", alias = "normalized1000")]
    Normalized1000,
}

impl Default for CoordSpace {
    fn default() -> Self {
        Self::Screen
    }
}

pub fn enable_per_monitor_dpi_v2() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn get_cursor_pos() -> Result<(i32, i32)> {
    let mut pt = POINT::default();
    unsafe {
        GetCursorPos(&mut pt).context("GetCursorPos failed")?;
    }
    Ok((pt.x, pt.y))
}

pub fn get_virtual_desktop_bounds() -> VirtualDesktopBounds {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        VirtualDesktopBounds {
            x,
            y,
            width: w,
            height: h,
        }
    }
}

pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let mut monitors = enumerate_monitors()?;
    if monitors.is_empty() {
        let vb = get_virtual_desktop_bounds();
        monitors.push(MonitorInfo {
            index: 0,
            name: "Primary".into(),
            x: vb.x,
            y: vb.y,
            width: vb.width as u32,
            height: vb.height as u32,
            is_primary: true,
            dpi_x: 96,
            scale_factor: 1.0,
        });
    }
    Ok(monitors)
}

/// Preview must never substitute the full virtual desktop for a missing display.
pub(crate) fn enumerate_monitors() -> Result<Vec<MonitorInfo>> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();

    unsafe extern "system" fn enum_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _lprc: *mut RECT,
        dwdata: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(dwdata.0 as *mut Vec<MonitorInfo>) };
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;

        if unsafe { GetMonitorInfoW(hmonitor, &mut mi.monitorInfo as *mut _) }.as_bool() {
            let rc = mi.monitorInfo.rcMonitor;
            let width = (rc.right - rc.left).max(1) as u32;
            let height = (rc.bottom - rc.top).max(1) as u32;
            let is_primary = (mi.monitorInfo.dwFlags & 1) != 0;

            let mut dpi_x: u32 = 96;
            let mut dpi_y: u32 = 96;
            let _ =
                unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };

            let nul_pos = mi
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(mi.szDevice.len());
            let name = String::from_utf16_lossy(&mi.szDevice[..nul_pos]);

            list.push(MonitorInfo {
                index: list.len(),
                name,
                x: rc.left,
                y: rc.top,
                width,
                height,
                is_primary,
                dpi_x,
                scale_factor: (dpi_x as f64) / 96.0,
            });
        } else {
            // An incomplete list would renumber the user's selected display.
            return BOOL(0);
        }
        BOOL(1)
    }

    unsafe {
        let ptr = &mut monitors as *mut Vec<MonitorInfo>;
        if !EnumDisplayMonitors(HDC::default(), None, Some(enum_proc), LPARAM(ptr as isize))
            .as_bool()
        {
            anyhow::bail!("无法确认显示器列表，请重新选择显示器");
        }
    }

    monitors.sort_by_key(|m| (!m.is_primary, m.x, m.y));
    for (idx, m) in monitors.iter_mut().enumerate() {
        m.index = idx;
    }

    Ok(monitors)
}

pub fn monitor_index_for_point(x: i32, y: i32) -> usize {
    if let Ok(mons) = list_monitors() {
        for m in &mons {
            if x >= m.x && x < m.x + m.width as i32 && y >= m.y && y < m.y + m.height as i32 {
                return m.index;
            }
        }
    }
    0
}

pub fn resolve_coordinates(
    x: f64,
    y: f64,
    space: CoordSpace,
    monitor_index: usize,
    last_transform: Option<CaptureTransform>,
) -> Result<(i32, i32)> {
    match space {
        CoordSpace::Screen => Ok((x.round() as i32, y.round() as i32)),
        CoordSpace::Image => {
            if let Some(tf) = last_transform {
                let scale_x = (tf.physical_width as f64) / (tf.image_width.max(1) as f64);
                let scale_y = (tf.physical_height as f64) / (tf.image_height.max(1) as f64);
                let px = tf.origin_x + (x * scale_x).round() as i32;
                let py = tf.origin_y + (y * scale_y).round() as i32;
                Ok((px, py))
            } else {
                Ok((x.round() as i32, y.round() as i32))
            }
        }
        CoordSpace::Normalized1000 => {
            let monitors = list_monitors()?;
            let mon = monitors
                .get(monitor_index)
                .or_else(|| monitors.first())
                .context("No monitor available")?;
            let clamped_x = x.clamp(0.0, 1000.0) / 1000.0;
            let clamped_y = y.clamp(0.0, 1000.0) / 1000.0;
            let px = mon.x + (clamped_x * (mon.width.saturating_sub(1) as f64)).round() as i32;
            let py = mon.y + (clamped_y * (mon.height.saturating_sub(1) as f64)).round() as i32;
            Ok((px, py))
        }
    }
}

pub fn screen_to_virtual_normalized(x: i32, y: i32) -> (i32, i32) {
    let vb = get_virtual_desktop_bounds();
    let nx = (((x - vb.x) as f64) * 65535.0 / ((vb.width - 1).max(1) as f64)).round() as i32;
    let ny = (((y - vb.y) as f64) * 65535.0 / ((vb.height - 1).max(1) as f64)).round() as i32;
    (nx.clamp(0, 65535), ny.clamp(0, 65535))
}
