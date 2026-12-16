use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    BOOL, CloseHandle, ERROR_SUCCESS, GetLastError, HWND, LPARAM, RECT, SetLastError,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GUITHREADINFO, GWL_EXSTYLE, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SetForegroundWindow, ShowWindow, WS_EX_TRANSPARENT,
};
use windows::core::PWSTR;

use crate::state::PrivacyRule;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowEntry {
    pub hwnd: isize,
    pub pid: u32,
    pub process_name: String,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub is_foreground: bool,
    pub is_minimized: bool,
    pub is_privacy_protected: bool,
    pub matched_rule: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedactedRegion {
    pub title: String,
    pub process_name: String,
    pub matched_rule: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

fn get_process_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = [0u16; 512];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            )
            .is_ok();
            let _ = CloseHandle(handle);
            if ok && size > 0 {
                let full = String::from_utf16_lossy(&buf[..size as usize]);
                return full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
            }
        }
    }
    String::new()
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
    };
    res.is_ok() && cloaked != 0
}

pub fn match_privacy_rule(title: &str, proc_name: &str, rules: &[PrivacyRule]) -> Option<String> {
    let t_low = title.to_lowercase();
    let p_low = proc_name.to_lowercase();
    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let pat = rule.pattern.trim().to_lowercase();
        if pat.is_empty() {
            continue;
        }
        if t_low.contains(&pat) || p_low.contains(&pat) {
            return Some(rule.pattern.clone());
        }
    }
    None
}

pub fn list_windows(rules: &[PrivacyRule]) -> Vec<WindowEntry> {
    enumerate_windows(rules, false, None).unwrap_or_default()
}

fn window_title(hwnd: HWND) -> (String, bool) {
    unsafe { SetLastError(ERROR_SUCCESS) };
    let len = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
    let title_error = len == 0 && unsafe { GetLastError() } != ERROR_SUCCESS;
    // One extra character detects a title growing during observation.
    let mut buf = vec![0u16; len + 2];
    unsafe { SetLastError(ERROR_SUCCESS) };
    let read = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    let title_error = title_error
        || read > len
        || (read == 0 && (len > 0 || unsafe { GetLastError() } != ERROR_SUCCESS));
    (String::from_utf16_lossy(&buf[..read]), title_error)
}

fn enumerate_windows(
    rules: &[PrivacyRule],
    shared: bool,
    point: Option<(i32, i32)>,
) -> Result<Vec<WindowEntry>> {
    struct Ctx<'a> {
        fg: HWND,
        rules: &'a [PrivacyRule],
        shared: bool,
        point: Option<(i32, i32)>,
        out: Vec<WindowEntry>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx<'_>) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || is_window_cloaked(hwnd) {
            return BOOL(1);
        }
        let is_min = unsafe { IsIconic(hwnd) }.as_bool();
        if ctx.shared && is_min {
            return BOOL(1);
        }
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL((!ctx.shared) as i32);
        }
        // While dragging, skip title and process lookups for windows outside
        // the point. Still inspect every overlapping window regardless of Z order.
        if let Some((x, y)) = ctx.point {
            if !(rc.left..rc.right).contains(&x) || !(rc.top..rc.bottom).contains(&y) {
                return BOOL(1);
            }
        }
        let w = rc.right.saturating_sub(rc.left);
        let h = rc.bottom.saturating_sub(rc.top);
        if !is_min && (w <= 0 || h <= 0 || (!ctx.shared && (w < 20 || h < 20))) {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        let own_window = pid == std::process::id();
        let (title, title_error) = window_title(hwnd);
        if !ctx.shared && title.is_empty() {
            return BOOL(1);
        }
        if (own_window
            && title == "LingKong Overlay"
            && unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0 != 0)
            || (!ctx.shared && title == "Program Manager")
        {
            return BOOL(1);
        }

        let proc_name = get_process_name(pid);
        // The local console can contain an active PIN and consent prompts.
        // Mask it even with custom rules disabled. Titles alone are not identity.
        let matched = if ctx.shared && (own_window || proc_name.is_empty() || title_error) {
            Some("protected".into())
        } else {
            match_privacy_rule(&title, &proc_name, ctx.rules)
        };

        ctx.out.push(WindowEntry {
            hwnd: hwnd.0 as isize,
            pid,
            process_name: proc_name,
            title,
            x: rc.left,
            y: rc.top,
            width: w,
            height: h,
            is_foreground: hwnd == ctx.fg,
            is_minimized: is_min,
            is_privacy_protected: matched.is_some(),
            matched_rule: matched,
        });
        BOOL(1)
    }

    let fg = unsafe { GetForegroundWindow() };
    let mut ctx = Ctx {
        fg,
        rules,
        shared,
        point,
        out: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx<'_> as isize))
            .context("无法确认窗口隐私区域")?;
    }
    Ok(ctx.out)
}

pub fn find_redacted_regions(rules: &[PrivacyRule], shield_enabled: bool) -> Vec<RedactedRegion> {
    if !shield_enabled {
        return Vec::new();
    }
    redacted_regions(list_windows(rules))
}

pub(crate) struct SharedWindows {
    pub masks: Vec<RedactedRegion>,
    /// Only a stable, unprotected foreground may supply control labels via UI Automation.
    pub foreground: Option<isize>,
}

pub(crate) fn shared_windows(rules: &[PrivacyRule]) -> Result<SharedWindows> {
    let windows = enumerate_windows(rules, true, None)?;
    if windows.is_empty() {
        bail!("无法确认共享桌面");
    }
    let foreground = unsafe { GetForegroundWindow() }.0 as isize;
    Ok(SharedWindows {
        foreground: validate_shared_target(&windows, foreground, None)
            .ok()
            .map(|()| foreground),
        masks: redacted_regions(windows),
    })
}

/// Validate the target of a locally authorized operation immediately before dispatch.
/// A protected rectangle takes priority over every overlapping window, even if obscured.
pub fn check_shared_input(rules: &[PrivacyRule], point: Option<(i32, i32)>) -> Result<()> {
    let windows = enumerate_windows(rules, true, point)?;
    let foreground = unsafe { GetForegroundWindow() }.0 as isize;
    validate_shared_target(&windows, foreground, point)
}

/// Store handle values, never raw pointers, across async yields.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyboardFocus {
    active: isize,
    focus: isize,
    pid: u32,
}

pub(crate) fn keyboard_focus() -> Option<KeyboardFocus> {
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(0, &mut info) }.ok()?;
    if info.hwndActive.0.is_null()
        || info.hwndFocus.0.is_null()
        || info.hwndActive != unsafe { GetForegroundWindow() }
    {
        return None;
    }
    let mut pid = 0;
    let mut focus_pid = 0;
    unsafe {
        GetWindowThreadProcessId(info.hwndActive, Some(&mut pid));
        GetWindowThreadProcessId(info.hwndFocus, Some(&mut focus_pid));
    }
    if [pid, focus_pid]
        .iter()
        .any(|&id| id == 0 || id == std::process::id())
    {
        return None;
    }
    Some(KeyboardFocus {
        active: info.hwndActive.0 as isize,
        focus: info.hwndFocus.0 as isize,
        pid,
    })
}

fn require_focus(
    expected: Option<KeyboardFocus>,
    current: Option<KeyboardFocus>,
) -> Result<KeyboardFocus> {
    expected
        .filter(|&id| Some(id) == current)
        .context("键盘焦点已改变或无法核实，已中断输入")
}

/// Recheck only the keyboard target between characters; never scan the entire desktop per key.
pub(crate) fn check_shared_keyboard(
    rules: &[PrivacyRule],
    expected: Option<KeyboardFocus>,
) -> Result<()> {
    let target = require_focus(expected, keyboard_focus())?;
    let (title, failed) = window_title(HWND(target.active as *mut _));
    let process = get_process_name(target.pid);
    if failed || process.is_empty() || match_privacy_rule(&title, &process, rules).is_some() {
        bail!("键盘目标受保护或无法核实，已中断输入");
    }
    require_focus(expected, keyboard_focus())?;
    Ok(())
}

fn validate_shared_target(
    windows: &[WindowEntry],
    foreground: isize,
    point: Option<(i32, i32)>,
) -> Result<()> {
    if windows.is_empty() {
        bail!("无法确认共享桌面");
    }
    let protected = |w: &WindowEntry| {
        w.is_privacy_protected
            || w.pid == std::process::id()
            || w.pid == 0
            || w.process_name.is_empty()
    };
    if let Some((x, y)) = point {
        if windows.iter().any(|w| {
            protected(w)
                && (w.x..w.x.saturating_add(w.width)).contains(&x)
                && (w.y..w.y.saturating_add(w.height)).contains(&y)
        }) {
            bail!("该位置属于受保护的窗口");
        }
    } else if foreground == 0
        || !windows
            .iter()
            .any(|w| w.hwnd == foreground && w.is_foreground && !protected(w))
    {
        bail!("前台窗口受保护、已切换或无法验证");
    }
    Ok(())
}

fn redacted_regions(windows: Vec<WindowEntry>) -> Vec<RedactedRegion> {
    windows
        .into_iter()
        .filter(|w| !w.is_minimized && w.is_privacy_protected)
        .map(|w| RedactedRegion {
            title: w.title,
            process_name: w.process_name,
            matched_rule: w.matched_rule.unwrap_or_default(),
            x: w.x,
            y: w.y,
            width: w.width,
            height: w.height,
        })
        .collect()
}

pub fn check_point_privacy_blocked(
    x: i32,
    y: i32,
    rules: &[PrivacyRule],
    shield_enabled: bool,
) -> Option<RedactedRegion> {
    if !shield_enabled {
        return None;
    }
    for w in list_windows(rules) {
        if w.is_minimized {
            continue;
        }
        if x >= w.x && x < w.x + w.width && y >= w.y && y < w.y + w.height {
            if w.is_privacy_protected {
                return Some(RedactedRegion {
                    title: w.title,
                    process_name: w.process_name,
                    matched_rule: w.matched_rule.unwrap_or_default(),
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                });
            }
            return None;
        }
    }
    None
}

pub fn control_window(action: &str, query: &str, rules: &[PrivacyRule]) -> Result<WindowEntry> {
    let q = query.trim().to_lowercase();
    let wins = list_windows(rules);
    let target = wins
        .into_iter()
        .find(|w| {
            w.title.to_lowercase().contains(&q)
                || w.process_name.to_lowercase().contains(&q)
                || w.pid.to_string() == q
                || w.hwnd.to_string() == q
        })
        .ok_or_else(|| anyhow::anyhow!("未找到匹配「{}」的可见窗口", query))?;

    if target.is_privacy_protected {
        bail!(
            "窗口「{}」受隐私护盾 (规则: {:?}) 保护，禁止 AI 操纵该窗口",
            target.title,
            target.matched_rule
        );
    }

    let hwnd = HWND(target.hwnd as *mut _);
    unsafe {
        match action {
            "focus" => {
                if target.is_minimized {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            "minimize" => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            "maximize" => {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                let _ = SetForegroundWindow(hwnd);
            }
            "restore" => {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            other => bail!("不支持的窗口操作: {}", other),
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> WindowEntry {
        WindowEntry {
            hwnd: 17,
            pid: std::process::id().saturating_add(1),
            process_name: "sample.exe".into(),
            title: "example".into(),
            x: -60,
            y: 20,
            width: 100,
            height: 80,
            is_foreground: true,
            is_minimized: false,
            is_privacy_protected: false,
            matched_rule: None,
        }
    }

    #[test]
    fn shared_click_rejects_masked_regions_even_under_other_windows() {
        let mut masked = entry();
        masked.x = -30;
        masked.is_foreground = false;
        masked.hwnd = 19;
        masked.is_privacy_protected = true;
        let windows = [entry(), masked];
        assert!(validate_shared_target(&windows, 17, Some((-31, 30))).is_ok());
        assert!(validate_shared_target(&windows, 17, Some((-30, 30))).is_err());
        assert!(validate_shared_target(&windows, 17, Some((15, 30))).is_err());
        assert!(validate_shared_target(&windows, 17, Some((70, 30))).is_ok());
    }

    #[test]
    fn typing_stops_when_focus_switches_even_within_a_single_window() {
        let start = KeyboardFocus {
            active: 1,
            focus: 2,
            pid: 3,
        };
        assert!(require_focus(Some(start), Some(start)).is_ok());
        assert!(require_focus(Some(start), None).is_err());
        assert!(require_focus(None, None).is_err());
        for changed in [
            KeyboardFocus { active: 5, ..start },
            KeyboardFocus { focus: 5, ..start },
            KeyboardFocus { pid: 5, ..start },
        ] {
            assert!(require_focus(Some(start), Some(changed)).is_err());
        }
    }

    #[test]
    fn shared_keyboard_requires_verified_foreground_and_blocks_own_console() {
        assert!(validate_shared_target(&[entry()], 17, None).is_ok());
        assert!(validate_shared_target(&[entry()], 18, None).is_err());
        assert!(validate_shared_target(&[entry()], 0, None).is_err());
        assert!(validate_shared_target(&[], 17, None).is_err());
        let mut own = entry();
        own.pid = std::process::id();
        assert!(validate_shared_target(std::slice::from_ref(&own), 17, None).is_err());
        assert!(validate_shared_target(&[own], 17, Some((5, 25))).is_err());
        let mut private = entry();
        private.is_privacy_protected = true;
        assert!(validate_shared_target(&[private], 17, None).is_err());
        let mut unknown = entry();
        unknown.process_name.clear();
        assert!(validate_shared_target(&[unknown], 17, None).is_err());
    }

    #[test]
    fn privacy_rules_also_match_untitled_processes_and_shared_app_names() {
        let rules = [PrivacyRule {
            id: "test".into(),
            pattern: "private".into(),
            enabled: true,
        }];
        assert!(match_privacy_rule("", "Private.exe", &rules).is_some());
        assert!(match_privacy_rule("LingKong · PRIVATE", "example.exe", &rules).is_some());
        assert!(match_privacy_rule("other", "example.exe", &rules).is_none());
    }
}
