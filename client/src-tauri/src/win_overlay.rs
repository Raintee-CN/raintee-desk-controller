use anyhow::Result;
use tauri::WebviewWindow;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, WINDOW_DISPLAY_AFFINITY,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

use lingkong_core::dpi::{MonitorInfo, list_monitors};
use lingkong_core::state::{HudEvent, LingKongState};

const WDA_EXCLUDE_FROM_CAPTURE_VAL: u32 = 0x00000011;

fn resolve_monitor(monitor_index: usize) -> MonitorInfo {
    let monitors = list_monitors().unwrap_or_default();
    monitors
        .get(monitor_index)
        .or_else(|| monitors.first())
        .cloned()
        .unwrap_or(MonitorInfo {
            index: 0,
            name: "Primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
            dpi_x: 96,
            scale_factor: 1.0,
        })
}

pub fn configure_overlay_window(win: &WebviewWindow, exclude_from_capture: bool) -> Result<()> {
    let raw_hwnd = win.hwnd()?;
    let hwnd = HWND(raw_hwnd.0);
    let primary = resolve_monitor(0);

    let _ = win.set_ignore_cursor_events(true);

    unsafe {
        let cur_ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let new_ex = cur_ex
            | (WS_EX_LAYERED.0 as isize)
            | (WS_EX_TRANSPARENT.0 as isize)
            | (WS_EX_TOPMOST.0 as isize)
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_NOACTIVATE.0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);

        let corner_pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let border_none: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_none as *const _ as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let disable_trans: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disable_trans as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        let affinity = if exclude_from_capture {
            WINDOW_DISPLAY_AFFINITY(WDA_EXCLUDE_FROM_CAPTURE_VAL)
        } else {
            WINDOW_DISPLAY_AFFINITY(0)
        };
        let _ = SetWindowDisplayAffinity(hwnd, affinity);

        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            primary.x,
            primary.y,
            primary.width as i32,
            (primary.height as i32 - 1).max(100),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }

    Ok(())
}

/// Dynamically migrates the transparent GPU HUD overlay to the target monitor on multi-monitor setups.
pub fn move_overlay_to_monitor(
    win: &WebviewWindow,
    state: &LingKongState,
    monitor_index: usize,
) -> Result<()> {
    if !state.set_active_monitor(monitor_index) {
        return Ok(());
    }
    let mon = resolve_monitor(monitor_index);
    let raw_hwnd = win.hwnd()?;
    let hwnd = HWND(raw_hwnd.0);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            mon.x,
            mon.y,
            mon.width as i32,
            (mon.height as i32 - 1).max(100),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    let _ = state.events_tx.send(HudEvent::MonitorChanged {
        monitor_index: mon.index,
        origin_x: mon.x,
        origin_y: mon.y,
        width: mon.width,
        height: mon.height,
    });
    Ok(())
}

pub fn set_overlay_capture_visibility(
    win: &WebviewWindow,
    exclude_from_capture: bool,
) -> Result<()> {
    let raw_hwnd = win.hwnd()?;
    let hwnd = HWND(raw_hwnd.0);
    unsafe {
        let affinity = if exclude_from_capture {
            WINDOW_DISPLAY_AFFINITY(WDA_EXCLUDE_FROM_CAPTURE_VAL)
        } else {
            WINDOW_DISPLAY_AFFINITY(0)
        };
        let _ = SetWindowDisplayAffinity(hwnd, affinity);
    }
    Ok(())
}
