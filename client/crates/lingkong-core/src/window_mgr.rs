use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SetForegroundWindow, ShowWindow,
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
    if p_low.contains("lingkong") || t_low.contains("lingkong") || t_low.contains("灵控") {
        return None;
    }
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
    struct Ctx<'a> {
        fg: HWND,
        rules: &'a [PrivacyRule],
        out: Vec<WindowEntry>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx<'_>) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || is_window_cloaked(hwnd) {
            return BOOL(1);
        }
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let read = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if read <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..read as usize]);
        if title == "Program Manager" || title == "LingKong Overlay" {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        let _ = unsafe { GetWindowRect(hwnd, &mut rc) };
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        let is_min = unsafe { IsIconic(hwnd) }.as_bool();
        if !is_min && (w < 20 || h < 20) {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        let proc_name = get_process_name(pid);
        let matched = match_privacy_rule(&title, &proc_name, ctx.rules);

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
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx<'_> as isize));
    }
    ctx.out
}

pub fn find_redacted_regions(rules: &[PrivacyRule], shield_enabled: bool) -> Vec<RedactedRegion> {
    if !shield_enabled {
        return Vec::new();
    }
    list_windows(rules)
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
