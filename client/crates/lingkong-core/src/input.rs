use anyhow::{Result, bail};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::broadcast;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE,
    VK_F1, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_F10, VK_F11, VK_F12, VK_HOME,
    VK_INSERT, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

use crate::config::SYNTHETIC_EXTRA_INFO;
use crate::dpi::{get_cursor_pos, screen_to_virtual_normalized};
use crate::state::{HudEvent, LingKongState};
use crate::window_mgr::{KeyboardFocus, check_shared_input, check_shared_keyboard, keyboard_focus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButtonKind {
    Left,
    Right,
    Middle,
}

tokio::task_local! {
    // Missing scope means local input. A shared scope with no verified focus
    // still permits a checked mouse action, but never keyboard input.
    static SHARED_FOCUS: Option<KeyboardFocus>;
}

/// Scope one already-authorized dispatch. Keep input futures within this task;
/// spawned tasks do not inherit Tokio task-local data.
pub async fn with_shared_input<F: std::future::Future>(remote: bool, action: F) -> F::Output {
    if remote {
        SHARED_FOCUS.scope(keyboard_focus(), action).await
    } else {
        action.await
    }
}

fn recheck_keyboard(state: &LingKongState) -> Result<()> {
    if let Ok(expected) = SHARED_FOCUS.try_with(|&focus| focus) {
        check_shared_keyboard(&state.privacy_rules.read(), expected)?;
    }
    Ok(())
}

fn require_cursor(target: (i32, i32), actual: (i32, i32)) -> Result<()> {
    // Absolute Win32 mouse normalization may round by one physical pixel.
    if target.0.abs_diff(actual.0) > 1 || target.1.abs_diff(actual.1) > 1 {
        bail!("鼠标位置已改变，已取消操作");
    }
    Ok(())
}

fn recheck_pointer(state: &LingKongState, target: (i32, i32), at_cursor: bool) -> Result<()> {
    if SHARED_FOCUS.try_with(|_| ()).is_ok() {
        let point = if at_cursor {
            let cursor = get_cursor_pos()?;
            require_cursor(target, cursor)?;
            cursor
        } else {
            target
        };
        let rules = state.privacy_rules.read().clone();
        check_shared_input(&rules, Some(point))?;
        if at_cursor && get_cursor_pos()? != point {
            bail!("鼠标位置已改变，已取消操作");
        }
    }
    Ok(())
}

// A cancelled future is dropped at an await, so cleanup must not depend on reaching
// the end of the operation. Register the busy flag first so it is cleared last.
struct Activity<'a> {
    busy: &'a AtomicBool,
    events: &'a broadcast::Sender<HudEvent>,
    drag_end: Option<HudEvent>,
}

impl<'a> Activity<'a> {
    fn begin(state: &'a LingKongState) -> Self {
        Self::track(&state.synthetic_busy, &state.events_tx)
    }

    fn track(busy: &'a AtomicBool, events: &'a broadcast::Sender<HudEvent>) -> Self {
        busy.store(true, Ordering::SeqCst);
        Self {
            busy,
            events,
            drag_end: None,
        }
    }
}

impl Drop for Activity<'_> {
    fn drop(&mut self) {
        if let Some(event) = self.drag_end.take() {
            let _ = self.events.send(event);
        }
        self.busy.store(false, Ordering::SeqCst);
    }
}

/// Tracks only successful downs. Normal release can report errors, while Drop
/// retries an interrupted release and still unwinds every other held key.
struct HeldInputs<T: Copy, F: FnMut(T) -> Result<()>> {
    held: Vec<T>,
    release: F,
}

impl<T: Copy, F: FnMut(T) -> Result<()>> HeldInputs<T, F> {
    fn new(release: F) -> Self {
        Self {
            held: Vec::new(),
            release,
        }
    }

    fn register(&mut self, sent: Result<()>, up: T) -> Result<()> {
        sent?;
        self.held.push(up);
        Ok(())
    }

    fn release_last(&mut self) -> Result<()> {
        if let Some(&up) = self.held.last() {
            (self.release)(up)?;
            self.held.pop();
        }
        Ok(())
    }
}

impl<T: Copy, F: FnMut(T) -> Result<()>> Drop for HeldInputs<T, F> {
    fn drop(&mut self) {
        while let Some(up) = self.held.pop() {
            if (self.release)(up).is_err() {
                tracing::warn!("System could not release a synthetic input");
            }
        }
    }
}

fn move_cursor_os(px: i32, py: i32) -> Result<()> {
    let (nx, ny) = screen_to_virtual_normalized(px, py);
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: nx,
                dy: ny,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: SYNTHETIC_EXTRA_INFO,
            },
        },
    };
    let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        unsafe {
            SetCursorPos(px, py)
                .map_err(|e| anyhow::anyhow!("光标移动失败 (UIPI/SetCursorPos): {}", e))?;
        }
    }
    Ok(())
}

fn send_mouse_input(dx: i32, dy: i32, mouse_data: u32, flags: MOUSE_EVENT_FLAGS) -> Result<()> {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: SYNTHETIC_EXTRA_INFO,
            },
        },
    };
    let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        let err = unsafe { GetLastError() };
        bail!(
            "Win32 SendInput 被系统拦截 (code={:?})：当前焦点窗口可能以管理员身份运行 (UIPI)，如需操控管理员窗口请以管理员身份启动 lingkong.exe",
            err
        );
    }
    Ok(())
}

pub async fn move_mouse(
    state: &LingKongState,
    target_x: i32,
    target_y: i32,
    smooth: bool,
) -> Result<()> {
    let _activity = Activity::begin(state);
    let res = async {
        if !smooth {
            move_cursor_os(target_x, target_y)?;
            let _ = state.events_tx.send(HudEvent::CursorMoved {
                x: target_x,
                y: target_y,
                smooth: false,
            });
            return Ok(());
        }

        let (start_x, start_y) = get_cursor_pos().unwrap_or((target_x, target_y));
        let dist = (((target_x - start_x) as f64).hypot((target_y - start_y) as f64)).max(1.0);
        if dist < 4.0 {
            move_cursor_os(target_x, target_y)?;
            let _ = state.events_tx.send(HudEvent::CursorMoved {
                x: target_x,
                y: target_y,
                smooth: true,
            });
            return Ok(());
        }

        let steps = ((dist / 36.0).ceil() as usize).clamp(8, 22);
        let dx = (target_x - start_x) as f64;
        let dy = (target_y - start_y) as f64;
        let arc_scale = (dist * 0.06).min(38.0);
        let ctrl_x = (start_x as f64) + dx * 0.48 - (dy / dist) * arc_scale;
        let ctrl_y = (start_y as f64) + dy * 0.48 + (dx / dist) * arc_scale;

        for i in 1..=steps {
            let linear_t = (i as f64) / (steps as f64);
            let t = 1.0 - (1.0 - linear_t).powi(3);
            let inv = 1.0 - t;
            let bx =
                inv * inv * (start_x as f64) + 2.0 * inv * t * ctrl_x + t * t * (target_x as f64);
            let by =
                inv * inv * (start_y as f64) + 2.0 * inv * t * ctrl_y + t * t * (target_y as f64);
            let px = bx.round() as i32;
            let py = by.round() as i32;
            if i == steps {
                recheck_pointer(state, (px, py), false)?;
            }
            move_cursor_os(px, py)?;
            let _ = state.events_tx.send(HudEvent::CursorMoved {
                x: px,
                y: py,
                smooth: true,
            });
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
        Ok(())
    }
    .await;
    if smooth {
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
    res
}

pub async fn click_mouse(
    state: &LingKongState,
    x: Option<i32>,
    y: Option<i32>,
    button: MouseButtonKind,
    double: bool,
    smooth: bool,
) -> Result<(i32, i32)> {
    let (tx, ty) = match (x, y) {
        (Some(px), Some(py)) => {
            move_mouse(state, px, py, smooth).await?;
            (px, py)
        }
        _ => get_cursor_pos()?,
    };

    let _activity = Activity::begin(state);
    let mut buttons = HeldInputs::new(|up| send_mouse_input(0, 0, 0, up));
    let (down_flag, up_flag, ripple_kind) = match button {
        MouseButtonKind::Left => (
            MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP,
            if double { "double" } else { "left" },
        ),
        MouseButtonKind::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, "right"),
        MouseButtonKind::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, "middle"),
    };

    let _ = state.events_tx.send(HudEvent::MouseRipple {
        x: tx,
        y: ty,
        kind: ripple_kind.to_string(),
    });

    let clicks = if double { 2 } else { 1 };
    for c in 0..clicks {
        recheck_pointer(state, (tx, ty), true)?;
        buttons.register(send_mouse_input(0, 0, 0, down_flag), up_flag)?;
        tokio::time::sleep(Duration::from_millis(22)).await;
        buttons.release_last()?;
        if c + 1 < clicks {
            tokio::time::sleep(Duration::from_millis(45)).await;
        }
    }
    Ok((tx, ty))
}

pub async fn drag_mouse(
    state: &LingKongState,
    start_x: i32,
    start_y: i32,
    end_x: i32,
    end_y: i32,
) -> Result<()> {
    move_mouse(state, start_x, start_y, true).await?;
    let mut activity = Activity::begin(state);
    let mut buttons = HeldInputs::new(|up| send_mouse_input(0, 0, 0, up));
    recheck_pointer(state, (start_x, start_y), true)?;
    buttons.register(
        send_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTDOWN),
        MOUSEEVENTF_LEFTUP,
    )?;
    activity.drag_end = Some(HudEvent::DragTether {
        active: false,
        start_x,
        start_y,
        cur_x: end_x,
        cur_y: end_y,
    });
    let _ = state.events_tx.send(HudEvent::DragTether {
        active: true,
        start_x,
        start_y,
        cur_x: start_x,
        cur_y: start_y,
    });
    tokio::time::sleep(Duration::from_millis(40)).await;

    let steps = 18usize;
    for i in 1..=steps {
        let t = (i as f64) / (steps as f64);
        let ease = 1.0 - (1.0 - t).powi(2);
        let cx = start_x + (((end_x - start_x) as f64) * ease).round() as i32;
        let cy = start_y + (((end_y - start_y) as f64) * ease).round() as i32;
        recheck_pointer(state, (cx, cy), false)?;
        move_cursor_os(cx, cy)?;
        let _ = state.events_tx.send(HudEvent::CursorMoved {
            x: cx,
            y: cy,
            smooth: true,
        });
        let _ = state.events_tx.send(HudEvent::DragTether {
            active: true,
            start_x,
            start_y,
            cur_x: cx,
            cur_y: cy,
        });
        tokio::time::sleep(Duration::from_millis(12)).await;
    }

    buttons.release_last()?;
    drop(activity);
    let _ = state.events_tx.send(HudEvent::MouseRipple {
        x: end_x,
        y: end_y,
        kind: "left".into(),
    });
    Ok(())
}

pub async fn scroll_mouse(
    state: &LingKongState,
    x: Option<i32>,
    y: Option<i32>,
    delta_notches: i32,
) -> Result<(i32, i32)> {
    let (cx, cy) = match (x, y) {
        (Some(px), Some(py)) => {
            move_mouse(state, px, py, true).await?;
            (px, py)
        }
        _ => get_cursor_pos()?,
    };
    let _activity = Activity::begin(state);
    let wheel_amount = (delta_notches * 120) as u32;
    recheck_pointer(state, (cx, cy), true)?;
    send_mouse_input(0, 0, wheel_amount, MOUSEEVENTF_WHEEL)?;
    let _ = state.events_tx.send(HudEvent::MouseRipple {
        x: cx,
        y: cy,
        kind: if delta_notches >= 0 {
            "scroll_up".into()
        } else {
            "scroll_down".into()
        },
    });
    Ok((cx, cy))
}

pub async fn type_unicode_text(state: &LingKongState, text: &str) -> Result<()> {
    let _activity = Activity::begin(state);
    let mut held = HeldInputs::new(|vk| send_vk(vk, true));
    let _ = state.events_tx.send(HudEvent::KeystrokeToast {
        label: format!("⌨ 输入 {} 个字符", text.chars().count()),
    });

    for ch in text.chars() {
        recheck_keyboard(state)?;
        if ch == '\n' {
            held.register(send_vk(VK_RETURN, false), VK_RETURN)?;
            held.release_last()?;
            tokio::time::sleep(Duration::from_millis(6)).await;
            continue;
        }
        if ch == '\r' {
            continue;
        }
        let mut buf = [0u16; 2];
        let units = ch.encode_utf16(&mut buf);
        let mut inputs = Vec::with_capacity(units.len() * 2);
        for &u in units.iter() {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: u,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: SYNTHETIC_EXTRA_INFO,
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: u,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: SYNTHETIC_EXTRA_INFO,
                    },
                },
            });
        }
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            // A short batch ending on a down event left precisely one UTF-16
            // unit pressed. Attempt only its corresponding up; never replay text.
            if sent % 2 == 1 && (sent as usize) < inputs.len() {
                let up = &inputs[sent as usize..sent as usize + 1];
                let _ = unsafe { SendInput(up, std::mem::size_of::<INPUT>() as i32) };
            }
            bail!("Win32 SendInput (unicode text) failed");
        }
        tokio::time::sleep(Duration::from_millis(4)).await;
    }
    Ok(())
}

fn send_vk(vk: VIRTUAL_KEY, key_up: bool) -> Result<()> {
    let flags = if key_up {
        KEYEVENTF_KEYUP
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: SYNTHETIC_EXTRA_INFO,
            },
        },
    };
    let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        bail!("Win32 SendInput (key) failed");
    }
    Ok(())
}

pub fn parse_virtual_key(name: &str) -> Result<(VIRTUAL_KEY, String)> {
    let lower = name.trim().to_lowercase();
    let res = match lower.as_str() {
        "ctrl" | "control" | "lctrl" => (VK_CONTROL, "Ctrl".into()),
        "alt" | "menu" | "option" => (VK_MENU, "Alt".into()),
        "shift" | "lshift" => (VK_SHIFT, "Shift".into()),
        "win" | "super" | "meta" | "cmd" | "windows" => (VK_LWIN, "Win".into()),
        "enter" | "return" => (VK_RETURN, "Enter".into()),
        "esc" | "escape" => (VK_ESCAPE, "Esc".into()),
        "tab" => (VK_TAB, "Tab".into()),
        "space" | "spacebar" => (VK_SPACE, "Space".into()),
        "backspace" | "bksp" => (VK_BACK, "Backspace".into()),
        "delete" | "del" => (VK_DELETE, "Delete".into()),
        "insert" | "ins" => (VK_INSERT, "Insert".into()),
        "home" => (VK_HOME, "Home".into()),
        "end" => (VK_END, "End".into()),
        "pageup" | "pgup" => (VK_PRIOR, "PageUp".into()),
        "pagedown" | "pgdn" => (VK_NEXT, "PageDown".into()),
        "up" | "arrowup" => (VK_UP, "↑".into()),
        "down" | "arrowdown" => (VK_DOWN, "↓".into()),
        "left" | "arrowleft" => (VK_LEFT, "←".into()),
        "right" | "arrowright" => (VK_RIGHT, "→".into()),
        "f1" => (VK_F1, "F1".into()),
        "f2" => (VK_F2, "F2".into()),
        "f3" => (VK_F3, "F3".into()),
        "f4" => (VK_F4, "F4".into()),
        "f5" => (VK_F5, "F5".into()),
        "f6" => (VK_F6, "F6".into()),
        "f7" => (VK_F7, "F7".into()),
        "f8" => (VK_F8, "F8".into()),
        "f9" => (VK_F9, "F9".into()),
        "f10" => (VK_F10, "F10".into()),
        "f11" => (VK_F11, "F11".into()),
        "f12" => (VK_F12, "F12".into()),
        s if s.len() == 1 => {
            let c = s.chars().next().unwrap().to_ascii_uppercase();
            if c.is_ascii_alphanumeric() {
                (VIRTUAL_KEY(c as u16), c.to_string())
            } else {
                match c {
                    '-' => (VIRTUAL_KEY(0xBD), "-".into()),
                    '=' | '+' => (VIRTUAL_KEY(0xBB), "=".into()),
                    '[' => (VIRTUAL_KEY(0xDB), "[".into()),
                    ']' => (VIRTUAL_KEY(0xDD), "]".into()),
                    '\\' => (VIRTUAL_KEY(0xDC), "\\".into()),
                    ';' => (VIRTUAL_KEY(0xBA), ";".into()),
                    '\'' => (VIRTUAL_KEY(0xDE), "'".into()),
                    ',' => (VIRTUAL_KEY(0xBC), ",".into()),
                    '.' => (VIRTUAL_KEY(0xBE), ".".into()),
                    '/' => (VIRTUAL_KEY(0xBF), "/".into()),
                    '`' => (VIRTUAL_KEY(0xC0), "`".into()),
                    _ => bail!("Unsupported single-char key: {}", name),
                }
            }
        }
        _ => bail!("Unsupported virtual key name: {}", name),
    };
    Ok(res)
}

pub async fn send_hotkey(state: &LingKongState, keys: &[String]) -> Result<String> {
    if keys.is_empty() {
        bail!("keys array must not be empty");
    }
    let mut parsed = Vec::with_capacity(keys.len());
    let mut labels = Vec::with_capacity(keys.len());
    for k in keys {
        let (vk, label) = parse_virtual_key(k)?;
        parsed.push(vk);
        labels.push(label);
    }

    let combo_label = labels.join(" + ");
    let _activity = Activity::begin(state);
    let mut held = HeldInputs::new(|vk| send_vk(vk, true));
    let _ = state.events_tx.send(HudEvent::KeystrokeToast {
        label: format!("⌨ 组合键（{} 键）", parsed.len()),
    });

    for &vk in &parsed {
        recheck_keyboard(state)?;
        held.register(send_vk(vk, false), vk)?;
        tokio::time::sleep(Duration::from_millis(12)).await;
    }
    tokio::time::sleep(Duration::from_millis(24)).await;
    for _ in &parsed {
        held.release_last()?;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    Ok(combo_label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shared_input_scope_preserves_unverified_focus_and_does_not_leak() {
        let no_scope = || SHARED_FOCUS.try_with(|_| ()).is_err();
        assert!(no_scope());
        SHARED_FOCUS
            .scope(None, async {
                tokio::task::yield_now().await;
                assert!(SHARED_FOCUS.try_with(|f| f.is_none()).unwrap());
                assert!(tokio::spawn(async move { no_scope() }).await.unwrap());
            })
            .await;
        assert!(with_shared_input(false, async { no_scope() }).await);
    }

    #[test]
    fn shared_pointer_allows_rounding_but_rejects_displaced_cursor() {
        assert!(require_cursor((-600, 65), (-599, 64)).is_ok());
        assert!(require_cursor((-600, 65), (-599, 63)).is_err());
        assert!(require_cursor((i32::MIN, 65), (i32::MAX, 65)).is_err());
    }

    #[tokio::test]
    async fn cancelled_drag_releases_before_clearing_hud_and_busy_flag() {
        let busy = AtomicBool::new(false);
        let (events, mut receiver) = broadcast::channel(1);
        let mut released = false;
        {
            let mut action = Box::pin(async {
                let mut activity = Activity::track(&busy, &events);
                let mut buttons = HeldInputs::new(|()| {
                    assert!(busy.load(Ordering::SeqCst));
                    released = true;
                    Ok(())
                });
                buttons.register(Ok(()), ()).unwrap();
                activity.drag_end = Some(HudEvent::DragTether {
                    active: false,
                    start_x: 1,
                    start_y: 1,
                    cur_x: 2,
                    cur_y: 2,
                });
                std::future::pending::<()>().await;
            });
            tokio::select! {
                biased;
                _ = &mut action => panic!("drag unexpectedly completed"),
                _ = std::future::ready(()) => {}
            }
        }
        assert!(released);
        assert!(!busy.load(Ordering::SeqCst));
        assert!(matches!(
            receiver.try_recv(),
            Ok(HudEvent::DragTether { active: false, .. })
        ));
    }

    #[tokio::test]
    async fn cancellation_releases_only_outstanding_inputs_in_reverse_order() {
        let mut released = Vec::new();
        {
            let mut action = Box::pin(async {
                let mut keys = HeldInputs::new(|key| {
                    released.push(key);
                    Ok(())
                });
                for key in 1..=3 {
                    keys.register(Ok(()), key).unwrap();
                }
                keys.release_last().unwrap();
                std::future::pending::<()>().await;
            });
            tokio::select! {
                biased;
                _ = &mut action => panic!("action unexpectedly completed"),
                _ = std::future::ready(()) => {}
            }
        }
        assert_eq!(released, [3, 2, 1]);
    }

    #[test]
    fn failed_down_is_never_released_and_failed_up_does_not_skip_other_keys() {
        let mut attempts = Vec::new();
        {
            let mut keys = HeldInputs::new(|key| {
                attempts.push(key);
                if key == 2 {
                    bail!("simulated release failure");
                }
                Ok(())
            });
            keys.register(Ok(()), 1).unwrap();
            keys.register(Ok(()), 2).unwrap();
            keys.register(Err(anyhow::anyhow!("simulated down failure")), 3)
                .unwrap_err();
            keys.release_last().unwrap_err();
        }
        assert_eq!(attempts, [2, 2, 1]);
    }
}
