use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG,
    MSLLHOOKSTRUCT, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_MOUSEMOVE, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::config::SYNTHETIC_EXTRA_INFO;
use crate::state::{HudEvent, LingKongState, TakeoverMode};

struct PhysicalTracker {
    last_pos: Option<(i32, i32)>,
    window_start: Instant,
    accum_dist: f64,
    last_esc_press: Option<Instant>,
    esc_is_down: bool,
    last_broadcast: Instant,
}

static GUARD_STATE: OnceLock<Arc<LingKongState>> = OnceLock::new();
static TRACKER: OnceLock<Mutex<PhysicalTracker>> = OnceLock::new();

const HOTKEY_KILL_SWITCH_ID: i32 = 0x4C4B;
const LLMHF_INJECTED_MASK: u32 = 0x03; // LLMHF_INJECTED (0x1) | LLMHF_LOWER_IL_INJECTED (0x2)
const LLKHF_INJECTED_MASK: u32 = 0x12; // LLKHF_INJECTED (0x10) | LLKHF_LOWER_IL_INJECTED (0x02)
const DOUBLE_ESC_WINDOW: Duration = Duration::from_millis(420);

/// Returns true only when mouse auto-yield should be evaluated.
/// During remote sharing, physical mouse movement on the host must never auto-pause AI;
/// the host stops a remote session explicitly by double-pressing Esc (or Ctrl+Alt+Esc).
#[inline]
fn should_check_mouse_yield(st: &LingKongState) -> bool {
    st.mode_fast() == TakeoverMode::Controlling
        && st.is_human_yield_fast()
        && !st.is_remote_share_fast()
        && !st.is_synthetic_busy()
}

/// Returns true when the keyboard guard should listen for double-Esc emergency stop.
#[inline]
fn should_listen_double_esc(st: &LingKongState) -> bool {
    st.is_active_fast() || st.is_remote_share_fast()
}

fn handle_physical_esc_down(tr: &mut PhysicalTracker, now: Instant) -> bool {
    if tr.esc_is_down {
        return false;
    }
    tr.esc_is_down = true;
    if let Some(prev) = tr.last_esc_press {
        if now.duration_since(prev) <= DOUBLE_ESC_WINDOW {
            tr.last_esc_press = None;
            return true;
        }
    }
    tr.last_esc_press = Some(now);
    false
}

pub fn start_hardware_guard(state: Arc<LingKongState>) {
    let _ = GUARD_STATE.set(state);
    let _ = TRACKER.set(Mutex::new(PhysicalTracker {
        last_pos: None,
        window_start: Instant::now(),
        accum_dist: 0.0,
        last_esc_press: None,
        esc_is_down: false,
        last_broadcast: Instant::now(),
    }));

    std::thread::Builder::new()
        .name("lingkong-hardware-guard".into())
        .spawn(move || unsafe {
            let _ = RegisterHotKey(
                None,
                HOTKEY_KILL_SWITCH_ID,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                VK_ESCAPE.0 as u32,
            );

            let mouse_hook =
                SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0).ok();
            let kb_hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_kb_proc), None, 0).ok();

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == HOTKEY_KILL_SWITCH_ID {
                    if let Some(st) = GUARD_STATE.get() {
                        st.trigger_guard(
                            TakeoverMode::Blocked,
                            "🚨 已触发全局物理熔断热键 (Ctrl+Alt+Esc)，灵控接管立即终止！",
                        );
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if let Some(h) = mouse_hook {
                let _ = UnhookWindowsHookEx(h);
            }
            if let Some(h) = kb_hook {
                let _ = UnhookWindowsHookEx(h);
            }
        })
        .expect("Failed to spawn hardware guard thread");
}

unsafe extern "system" fn low_level_mouse_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode == HC_ACTION as i32 && wparam.0 as u32 == WM_MOUSEMOVE {
        // Lock-free fast path: zero locks, zero syscalls, zero allocations while Idle!
        let Some(st) = GUARD_STATE.get() else {
            return unsafe { CallNextHookEx(HHOOK::default(), ncode, wparam, lparam) };
        };
        if !st.is_active_fast() {
            return unsafe { CallNextHookEx(HHOOK::default(), ncode, wparam, lparam) };
        }

        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let is_injected =
            (info.flags & LLMHF_INJECTED_MASK) != 0 || info.dwExtraInfo == SYNTHETIC_EXTRA_INFO;

        if !is_injected {
            if let Some(tr_lock) = TRACKER.get() {
                let mut tr = tr_lock.lock();
                let now = Instant::now();
                let cur = (info.pt.x, info.pt.y);

                // Broadcast live cursor tracking throttled (~60fps)
                if now.duration_since(tr.last_broadcast) >= Duration::from_millis(16) {
                    tr.last_broadcast = now;
                    let _ = st.events_tx.send(HudEvent::CursorMoved {
                        x: cur.0,
                        y: cur.1,
                        smooth: false,
                    });
                }

                if should_check_mouse_yield(st) {
                    let threshold = st.config.read().human_yield_threshold_px;
                    if now.duration_since(tr.window_start) > Duration::from_millis(550) {
                        tr.window_start = now;
                        tr.accum_dist = 0.0;
                    }
                    if let Some((lx, ly)) = tr.last_pos {
                        let step = (((cur.0 - lx) as f64).hypot((cur.1 - ly) as f64)).min(300.0);
                        tr.accum_dist += step;
                        if tr.accum_dist >= threshold {
                            tr.accum_dist = 0.0;
                            tr.last_pos = Some(cur);
                            drop(tr);
                            st.trigger_guard(
                                TakeoverMode::Yielded,
                                "✋ 检测到人工大幅移动鼠标，灵控已自动暂停并礼让控制权",
                            );
                            return unsafe {
                                CallNextHookEx(HHOOK::default(), ncode, wparam, lparam)
                            };
                        }
                    }
                }
                tr.last_pos = Some(cur);
            }
        }
    }
    unsafe { CallNextHookEx(HHOOK::default(), ncode, wparam, lparam) }
}

unsafe extern "system" fn low_level_kb_proc(ncode: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if ncode == HC_ACTION as i32 {
        let msg = wparam.0 as u32;
        if msg == WM_KEYUP || msg == WM_SYSKEYUP {
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            if kb.vkCode == VK_ESCAPE.0 as u32 {
                if let Some(tr_lock) = TRACKER.get() {
                    tr_lock.lock().esc_is_down = false;
                }
            }
        } else if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            let Some(st) = GUARD_STATE.get() else {
                return unsafe { CallNextHookEx(HHOOK::default(), ncode, wparam, lparam) };
            };
            if !should_listen_double_esc(st) {
                return unsafe { CallNextHookEx(HHOOK::default(), ncode, wparam, lparam) };
            }

            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let is_injected =
                (kb.flags.0 & LLKHF_INJECTED_MASK) != 0 || kb.dwExtraInfo == SYNTHETIC_EXTRA_INFO;

            if !is_injected && kb.vkCode == VK_ESCAPE.0 as u32 {
                if let Some(tr_lock) = TRACKER.get() {
                    let triggered = {
                        let mut tr = tr_lock.lock();
                        handle_physical_esc_down(&mut tr, Instant::now())
                    };
                    if triggered {
                        let msg = if st.is_remote_share_fast() {
                            "🚨 检测到本机连按两次 Esc 键，远程桌面连接已停止！"
                        } else {
                            "🚨 检测到连按两次 Esc 键，灵控接管已紧急中止！"
                        };
                        st.trigger_guard(TakeoverMode::Blocked, msg);
                        return unsafe { CallNextHookEx(HHOOK::default(), ncode, wparam, lparam) };
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(HHOOK::default(), ncode, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> LingKongState {
        let dir =
            std::env::temp_dir().join(format!("lingkong-guard-test-{}", uuid::Uuid::new_v4()));
        LingKongState::new(dir)
    }

    #[test]
    fn mouse_yield_is_disabled_during_remote_share_but_active_locally() {
        let st = test_state();
        st.set_session_mode(true, TakeoverMode::Controlling, None, false);
        assert!(st.is_human_yield_fast());
        assert!(should_check_mouse_yield(&st));

        st.set_remote_share_active(true);
        assert!(!should_check_mouse_yield(&st));

        st.set_remote_share_active(false);
        assert!(should_check_mouse_yield(&st));
    }

    #[test]
    fn double_esc_listens_during_remote_share_even_when_idle() {
        let st = test_state();
        assert!(!should_listen_double_esc(&st));

        st.set_remote_share_active(true);
        assert!(should_listen_double_esc(&st));

        let mut tr = PhysicalTracker {
            last_pos: None,
            window_start: Instant::now(),
            accum_dist: 0.0,
            last_esc_press: None,
            esc_is_down: false,
            last_broadcast: Instant::now(),
        };
        let t0 = Instant::now();
        // Single press does not trigger
        assert!(!handle_physical_esc_down(&mut tr, t0));
        // Auto-repeat while held does not trigger
        assert!(!handle_physical_esc_down(
            &mut tr,
            t0 + Duration::from_millis(50)
        ));
        // Key up + second press within 420ms triggers stop
        tr.esc_is_down = false;
        assert!(handle_physical_esc_down(
            &mut tr,
            t0 + Duration::from_millis(200)
        ));
        // Third press starts a fresh window (does not re-trigger immediately)
        tr.esc_is_down = false;
        assert!(!handle_physical_esc_down(
            &mut tr,
            t0 + Duration::from_millis(260)
        ));
    }
}
